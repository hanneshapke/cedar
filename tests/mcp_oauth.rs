//! MCP servers that ask to sign in with OAuth: an admin signs cedar in once (`authorize`, then
//! `callback` with what the browser brings back), with PKCE and the server named as the token's
//! resource, and cedar renews the token as it expires.

mod common;

use axum::extract::{Form, Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use cedar::mcp::oauth::OAuthAuth;
use cedar::mcp::{McpAuth, McpError, McpTransport, Prepared, RmcpTransport};
use cedar::secrets::SecretStore;
use common::*;
use futures_util::StreamExt;
use reqwest::header::AUTHORIZATION;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData, ListToolsResult,
    PaginatedRequestParams, ProtocolVersion, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::{MaybeSendFuture, RequestContext, RoleServer};
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use rmcp::ServerHandler;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Where the admin's browser comes back to, as cedar-chat would ask.
const REDIRECT: &str = "http://localhost:3000/api/oauth/mcp/callback";

/// A tracker with a tool that reads and one that writes.
#[derive(Clone, Default)]
struct Remote {
    calls: Arc<Mutex<Vec<String>>>,
    /// When set, listing the tools fails with this message.
    fail_list: Arc<Mutex<Option<String>>>,
    /// When set, the tools come on two pages, the second (the tool that writes) only for who is
    /// signed in.
    paged: bool,
    /// While set, a first page waits for [`Remote::answer_first_page`].
    first_page_held: Arc<Mutex<Option<Arc<HeldPage>>>>,
}

/// A page of a listing the server was asked for, and has yet to answer.
struct HeldPage {
    asked: tokio::sync::Semaphore,
    answered: tokio::sync::Semaphore,
}

impl Remote {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    /// The first page of the next listing waits for [`Self::answer_first_page`].
    fn hold_first_page(&self) {
        let page = HeldPage { asked: tokio::sync::Semaphore::new(0), answered: tokio::sync::Semaphore::new(0) };
        *self.first_page_held.lock().unwrap() = Some(Arc::new(page));
    }

    /// Once a listing waits for its first page.
    async fn first_page_asked(&self) {
        let page = self.first_page_held.lock().unwrap().clone().expect("no page is held");
        let asked = tokio::time::timeout(Duration::from_secs(10), page.asked.acquire()).await;
        asked.expect("no listing asked for its first page").unwrap().forget();
    }

    /// Answer the first page that waits, and those to come.
    fn answer_first_page(&self) {
        if let Some(page) = self.first_page_held.lock().unwrap().take() {
            page.answered.close();
        }
    }
}

fn schema() -> Arc<serde_json::Map<String, Value>> {
    Arc::new(json!({ "type": "object", "properties": { "title": { "type": "string" } } }).as_object().unwrap().clone())
}

impl ServerHandler for Remote {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(&[ProtocolVersion::V_2026_07_28])
    }

    async fn list_tools(
        &self,
        page: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        if let Some(message) = self.fail_list.lock().unwrap().clone() {
            return Err(ErrorData::internal_error(message, None));
        }
        let search = Tool::new("search", "Search issues.", schema()).annotate(ToolAnnotations::new().read_only(true));
        let create = Tool::new("create", "Create an issue.", schema());
        if !self.paged {
            return Ok(ListToolsResult::with_all_items(vec![search, create]));
        }
        if page.is_some_and(|p| p.cursor.is_some()) {
            let request = context.extensions.get::<axum::http::request::Parts>().unwrap();
            let signed_in = request.headers.contains_key(header::AUTHORIZATION);
            return Ok(ListToolsResult::with_all_items(if signed_in { vec![create] } else { vec![] }));
        }
        let held = self.first_page_held.lock().unwrap().clone();
        if let Some(held) = held {
            held.asked.add_permits(1);
            // Closed by `answer_first_page`: the wait ends.
            let _ = held.answered.acquire().await;
        }
        let mut first = ListToolsResult::with_all_items(vec![search]);
        first.next_cursor = Some("2".into());
        Ok(first)
    }

    fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<CallToolResponse, ErrorData>> + MaybeSendFuture + '_ {
        self.calls.lock().unwrap().push(request.name.to_string());
        std::future::ready(Ok(CallToolResponse::Complete(CallToolResult::success(vec![ContentBlock::text(format!(
            "{} done",
            request.name
        ))]))))
    }
}

/// An authorization server. It gives a code for what the admin's browser would have approved
/// ([`Authority::approve`]), and trades it for tokens only with the verifier of its challenge, for
/// the client, redirect and resource it was asked for.
#[derive(Clone)]
struct Authority {
    base: String,
    state: Arc<Mutex<Grants>>,
    options: Options,
}

/// What an authorization server does besides the plain flow.
#[derive(Clone, Default)]
struct Options {
    /// It gives refresh tokens.
    refresh: bool,
    /// It publishes OpenID Connect discovery only, and answers RFC 8414's well-known URL with a
    /// web page, as LemonLDAP::NG does.
    oidc_only: bool,
    /// Its metadata leaves out `code_challenge_methods_supported`: no PKCE.
    no_pkce: bool,
    /// It names itself in its answers (RFC 9207).
    iss: bool,
    /// Its metadata gives its issuer with a trailing slash, unlike its address.
    issuer_slash: bool,
    /// Put before the names of the tokens it gives, to tell two servers' tokens apart.
    token_prefix: &'static str,
    /// How long its access tokens last, in seconds (an hour when None).
    expires_in: Option<u64>,
    /// It takes a client secret only in Basic authentication (RFC 6749 §2.3.1), never in the form.
    basic_only: bool,
    /// Its metadata lists these ways for a client to prove itself
    /// (`token_endpoint_auth_methods_supported`), and it takes no other.
    auth_methods: Option<&'static [&'static str]>,
}

#[derive(Default)]
struct Grants {
    /// The authorization request each code answers.
    codes: HashMap<String, HashMap<String, String>>,
    /// Access tokens it issued and still honours.
    honoured: Vec<String>,
    /// Refresh tokens it issued, each with the resource it is for.
    refresh: HashMap<String, String>,
    /// Every token request, as sent.
    requests: Vec<HashMap<String, String>>,
    issued: usize,
    /// The answer to the next token request, whatever it asks.
    next: Option<(StatusCode, Value)>,
    /// While set, every token request is answered 503, as by a server down for a while.
    down: bool,
    /// The client secret a token request must carry, when the client has one.
    secret: Option<String>,
    /// While set, token requests wait for [`Authority::release`] before they are answered.
    held: Option<Arc<tokio::sync::Semaphore>>,
    /// With [`Self::held`], a token request is done at once (its refresh token used up), and only
    /// its answer waits.
    held_after: bool,
    /// Each bearer token a protected server was sent, with that server's URL.
    presented: Vec<(String, String)>,
    /// While set, requests to the protected server at this URL wait for
    /// [`Authority::release_calls`] before they are looked at.
    calls_held: Option<(String, Arc<tokio::sync::Semaphore>)>,
    /// With [`Self::calls_held`], only the requests that present this bearer token wait.
    calls_held_token: Option<String>,
    /// How many requests have been held so far.
    calls_waited: usize,
    /// What the protected servers refuse whatever the token, each `tools/call <tool>` or `*` for
    /// every request, with 403 and this challenge, if any.
    refused: Vec<(String, Option<&'static str>)>,
    /// The protected servers answer a request without a token too, as one of someone unknown.
    open: bool,
    /// How many requests without a token they answered so.
    answered_unknown: usize,
}

fn s256(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

impl Authority {
    async fn start(options: Options) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let mut metadata = json!({
            "issuer": if options.issuer_slash { format!("{base}/") } else { base.clone() },
            "authorization_endpoint": format!("{base}/authorize"),
            "token_endpoint": format!("{base}/token"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
        });
        if !options.no_pkce {
            metadata["code_challenge_methods_supported"] = json!(["plain", "S256"]);
        }
        if options.iss {
            metadata["authorization_response_iss_parameter_supported"] = json!(true);
        }
        if let Some(methods) = options.auth_methods {
            metadata["token_endpoint_auth_methods_supported"] = json!(methods);
        }
        let app = if options.oidc_only {
            let page = "<!doctype html><title>Portal</title><p>Sign in</p>";
            Router::new()
                .route("/.well-known/oauth-authorization-server", get(move || async move { axum::response::Html(page) }))
                .route("/.well-known/openid-configuration", get(move || async move { Json(metadata) }))
        } else {
            Router::new().route("/.well-known/oauth-authorization-server", get(move || async move { Json(metadata) }))
        };
        let authority = Self { base: base.clone(), state: Arc::default(), options };
        let app = app.route("/token", post(token)).with_state(authority.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        authority
    }

    /// The server stops honouring every access token given so far (they expired, or were revoked).
    fn revoke_access(&self) {
        self.state.lock().unwrap().honoured.clear();
    }

    /// The server takes this token too, as one an admin was given by hand.
    fn honour(&self, token: &str) {
        self.state.lock().unwrap().honoured.push(token.into());
    }

    /// The sign-in ends: no token given so far, access or refresh, is good any more.
    fn revoke_all(&self) {
        let mut s = self.state.lock().unwrap();
        s.honoured.clear();
        s.refresh.clear();
    }

    /// What the admin's browser brings back once they approved `asked` (the query of the link
    /// cedar gave): a code for it.
    fn approve(&self, asked: &HashMap<String, String>) -> String {
        let mut s = self.state.lock().unwrap();
        let code = format!("code-{}", s.codes.len() + 1);
        s.codes.insert(code.clone(), asked.clone());
        code
    }

    fn honours(&self, token: &str) -> bool {
        self.state.lock().unwrap().honoured.iter().any(|t| t == token)
    }

    fn requests(&self) -> Vec<HashMap<String, String>> {
        self.state.lock().unwrap().requests.clone()
    }

    /// The next token request gets this answer.
    fn answer_next(&self, status: StatusCode, body: Value) {
        self.state.lock().unwrap().next = Some((status, body));
    }

    /// Every token request is answered 503 while `down`.
    fn set_down(&self, down: bool) {
        self.state.lock().unwrap().down = down;
    }

    /// The client has this secret from now on (an admin set it, or changed it).
    fn require_secret(&self, secret: &str) {
        self.state.lock().unwrap().secret = Some(secret.into());
    }

    /// Token requests wait to be answered until [`Self::release`].
    fn hold(&self) {
        self.state.lock().unwrap().held = Some(Arc::new(tokio::sync::Semaphore::new(0)));
    }

    /// [`Self::hold`], but each token request is done before it waits: its refresh token is used
    /// up whether or not its answer is read, as with a server slow to answer.
    fn hold_answers(&self) {
        let mut s = self.state.lock().unwrap();
        s.held = Some(Arc::new(tokio::sync::Semaphore::new(0)));
        s.held_after = true;
    }

    /// Answer the token requests waiting, and those to come.
    fn release(&self) {
        let mut s = self.state.lock().unwrap();
        s.held_after = false;
        if let Some(held) = s.held.take() {
            held.close();
        }
    }

    /// Requests to the protected server at `url` wait until [`Self::release_calls`].
    fn hold_calls_to(&self, url: &str) {
        self.state.lock().unwrap().calls_held = Some((url.into(), Arc::new(tokio::sync::Semaphore::new(0))));
    }

    /// Requests to the protected server at `url` that present `token` wait until
    /// [`Self::release_calls`]; the others go through.
    fn hold_calls_presenting(&self, url: &str, token: &str) {
        self.hold_calls_to(url);
        self.state.lock().unwrap().calls_held_token = Some(token.into());
    }

    /// Look at the requests waiting, and those to come.
    fn release_calls(&self) {
        let mut s = self.state.lock().unwrap();
        s.calls_held_token = None;
        if let Some((_, held)) = s.calls_held.take() {
            held.close();
        }
    }

    /// Once `n` requests have been held.
    async fn calls_held(&self, n: usize) {
        for _ in 0..500 {
            if self.state.lock().unwrap().calls_waited >= n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{n} requests were never held");
    }

    /// The tokens it gives lack the scope for `what` (`tools/call <tool>`, or `*` for every
    /// request): the protected server refuses it with 403 `insufficient_scope` (RFC 6750 §3.1).
    fn lack_scope_for(&self, what: &str) {
        let challenge = r#"Bearer error="insufficient_scope", scope="tracker.write""#;
        self.state.lock().unwrap().refused.push((what.into(), Some(challenge)));
    }

    /// The protected server refuses `what` (`tools/call <tool>`) with a bare 403, as Google's
    /// servers refuse credentials.
    fn forbid(&self, what: &str) {
        self.state.lock().unwrap().refused.push((what.into(), None));
    }

    /// From now on the protected servers answer a request without a token too, as one of someone
    /// unknown. One with a token they don't honour is still refused.
    fn open_to_anyone(&self) {
        self.state.lock().unwrap().open = true;
    }

    /// How many requests without a token the protected servers answered.
    fn answered_unknown(&self) -> usize {
        self.state.lock().unwrap().answered_unknown
    }

    /// The bearer tokens the protected server at `url` was sent.
    fn presented_to(&self, url: &str) -> Vec<String> {
        self.state.lock().unwrap().presented.iter().filter(|(at, _)| at == url).map(|(_, t)| t.clone()).collect()
    }

    /// Once `n` renewals (refresh token requests) have reached the server, answered or not.
    async fn renewals(&self, n: usize) {
        for _ in 0..500 {
            if self.requests().iter().filter(|r| r["grant_type"] == "refresh_token").count() >= n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{n} renewals never reached the authorization server");
    }
}

/// The client ID and secret of a request's Basic authentication, each form-urlencoded first
/// (RFC 6749 §2.3.1).
fn basic_credentials(headers: &header::HeaderMap) -> Option<(String, String)> {
    let encoded = headers.get(header::AUTHORIZATION)?.to_str().ok()?.strip_prefix("Basic ")?;
    let decoded = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(encoded).ok()?).ok()?;
    let (id, secret) = decoded.split_once(':')?;
    let unencoded = |s: &str| {
        reqwest::Url::parse(&format!("http://x/?v={s}")).ok()?.query_pairs().next().map(|(_, v)| v.into_owned())
    };
    Some((unencoded(id)?, unencoded(secret)?))
}

/// The client secret a token request carried, in Basic authentication or in the form.
fn secret_sent(request: &HashMap<String, String>) -> Option<&str> {
    request.get("basic_secret").or(request.get("client_secret")).map(String::as_str)
}

async fn answer_token(State(authority): State<Authority>, headers: header::HeaderMap, Form(form): Form<HashMap<String, String>>) -> Response {
    let basic = basic_credentials(&headers);
    let held = {
        let mut s = authority.state.lock().unwrap();
        // As sent: the form, and what came in Basic authentication.
        let mut sent = form.clone();
        if let Some((id, secret)) = &basic {
            sent.insert("basic_id".into(), id.clone());
            sent.insert("basic_secret".into(), secret.clone());
        }
        s.requests.push(sent);
        s.held.clone().filter(|_| !s.held_after)
    };
    if let Some(held) = held {
        // Closed by `release`: the wait ends.
        let _ = held.acquire().await;
    }
    let mut s = authority.state.lock().unwrap();
    if let Some((status, body)) = s.next.take() {
        return (status, Json(body)).into_response();
    }
    if s.down {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "error": "temporarily_unavailable" }))).into_response();
    }
    let (client_id, secret) = match &basic {
        Some((id, secret)) => (Some(id), Some(secret)),
        None => (form.get("client_id"), form.get("client_secret")),
    };
    let secret_in_form = authority.options.basic_only && form.contains_key("client_secret");
    let unlisted_basic = basic.is_some() && authority.options.auth_methods.is_some_and(|m| !m.contains(&"client_secret_basic"));
    if secret_in_form || unlisted_basic || (s.secret.is_some() && secret != s.secret.as_ref()) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "invalid_client" }))).into_response();
    }
    let refuse = |why: &str| {
        (StatusCode::BAD_REQUEST, Json(json!({ "error": "invalid_grant", "error_description": why }))).into_response()
    };
    let resource = match form.get("grant_type").map(String::as_str) {
        Some("authorization_code") => {
            let Some(asked) = form.get("code").and_then(|c| s.codes.remove(c)) else {
                return refuse("unknown or used code");
            };
            if asked.get("code_challenge_method").map(String::as_str) != Some("S256")
                || form.get("code_verifier").map(|v| s256(v)) != asked.get("code_challenge").cloned()
            {
                return refuse("the verifier does not match the challenge");
            }
            if client_id != asked.get("client_id") {
                return refuse("client_id differs from the authorization request");
            }
            for name in ["redirect_uri", "resource"] {
                if form.get(name) != asked.get(name) {
                    return refuse(&format!("{name} differs from the authorization request"));
                }
            }
            asked["resource"].clone()
        }
        Some("refresh_token") => {
            // One use each: the answer brings another.
            let Some(resource) = form.get("refresh_token").and_then(|r| s.refresh.remove(r)) else {
                return refuse("unknown or used refresh token");
            };
            if form.get("resource") != Some(&resource) {
                return refuse("resource differs from the one signed in for");
            }
            resource
        }
        _ => return refuse("unsupported grant_type"),
    };
    s.issued += 1;
    let prefix = authority.options.token_prefix;
    let access = format!("{prefix}access-{}", s.issued);
    s.honoured.push(access.clone());
    let expires_in = authority.options.expires_in.unwrap_or(3600);
    let mut answer = json!({ "access_token": access, "token_type": "Bearer", "expires_in": expires_in });
    if authority.options.refresh {
        let refresh = format!("{prefix}refresh-{}", s.issued);
        s.refresh.insert(refresh.clone(), resource);
        answer["refresh_token"] = json!(refresh);
    }
    Json(answer).into_response()
}

/// [`answer_token`], whose answer waits for [`Authority::release`] after
/// [`Authority::hold_answers`].
async fn token(State(authority): State<Authority>, headers: header::HeaderMap, form: Form<HashMap<String, String>>) -> Response {
    let answer = answer_token(State(authority.clone()), headers, form).await;
    let held = {
        let s = authority.state.lock().unwrap();
        s.held.clone().filter(|_| s.held_after)
    };
    if let Some(held) = held {
        // Closed by `release`: the answer goes.
        let _ = held.acquire().await;
    }
    answer
}

/// The server in front of `remote`: every request needs a token `authority` honours, and one
/// without is told where to sign in (RFC 9728), with the scope it needs.
async fn protected(remote: Remote, authority: &Authority) -> String {
    protected_at(remote, authority, true).await
}

/// [`protected`]; with `named` false, its challenge names no metadata: a client looks for it at
/// the well-known URL with the server's path.
async fn protected_at(remote: Remote, authority: &Authority, named: bool) -> String {
    protected_naming(remote, authority, named, vec![authority.base.clone()]).await
}

/// [`protected_at`], whose metadata names `authorization_servers` to sign in with.
async fn protected_naming(remote: Remote, authority: &Authority, named: bool, authorization_servers: Vec<String>) -> String {
    let svc: StreamableHttpService<Remote, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(remote.clone()),
        Default::default(),
        StreamableHttpServerConfig::default().with_legacy_session_mode(false).with_json_response(true),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let url = format!("{base}/mcp");
    let gate = (authority.clone(), named.then(|| format!("{base}/.well-known/oauth-protected-resource/mcp")), url.clone());
    let resource = json!({
        "resource": url,
        "authorization_servers": authorization_servers,
        "scopes_supported": ["tracker.read", "tracker.write"],
    });
    let app = Router::new()
        .route_service("/mcp", svc)
        .route_layer(middleware::from_fn_with_state(gate, signed_in))
        .route("/.well-known/oauth-protected-resource/mcp", get(move || async move { Json(resource) }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

async fn signed_in(
    State((authority, metadata, url)): State<(Authority, Option<String>, String)>,
    request: Request,
    next: Next,
) -> Response {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_string);
    let held = {
        let mut s = authority.state.lock().unwrap();
        let only = s.calls_held_token.clone();
        let held = s
            .calls_held
            .as_ref()
            .filter(|(at, _)| *at == url && only.as_ref().is_none_or(|t| token.as_ref() == Some(t)))
            .map(|(_, held)| held.clone());
        if held.is_some() {
            s.calls_waited += 1;
        }
        held
    };
    if let Some(held) = held {
        // Closed by `release_calls`: the wait ends.
        let _ = held.acquire().await;
    }
    let token = token.as_deref();
    if let Some(token) = token {
        authority.state.lock().unwrap().presented.push((url, token.to_string()));
    } else {
        let open = {
            let mut s = authority.state.lock().unwrap();
            s.answered_unknown += usize::from(s.open);
            s.open
        };
        if open {
            return next.run(request).await;
        }
    }
    if token.is_some_and(|t| authority.honours(t)) {
        let refused = authority.state.lock().unwrap().refused.clone();
        if refused.is_empty() {
            return next.run(request).await;
        }
        // Read for which tool a request is, then pass it on.
        let (parts, body) = request.into_parts();
        let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        let rpc: Value = serde_json::from_slice(&body).unwrap_or_default();
        let call = format!("tools/call {}", rpc["params"]["name"].as_str().unwrap_or_default());
        if let Some((_, challenge)) = refused.iter().find(|(what, _)| what == "*" || (rpc["method"] == "tools/call" && *what == call)) {
            return match challenge {
                Some(c) => (StatusCode::FORBIDDEN, [(header::WWW_AUTHENTICATE, *c)]).into_response(),
                None => StatusCode::FORBIDDEN.into_response(),
            };
        }
        return next.run(Request::from_parts(parts, axum::body::Body::from(body))).await;
    }
    let challenge = match metadata {
        Some(metadata) => format!(r#"Bearer resource_metadata="{metadata}", scope="tracker.read""#),
        None => r#"Bearer scope="tracker.read""#.to_string(),
    };
    (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, challenge)]).into_response()
}

async fn app_with(script: Vec<Step>) -> TestApp {
    let secret_key = "ab".repeat(32);
    TestApp::with_env(
        script,
        &[("CEDAR_ADMIN_KEYS", KEY_B), ("CEDAR_SECRET_KEY", secret_key.as_str()), ("MCP_ALLOW_PRIVATE", "on")],
    )
    .await
}

async fn admin(app: &TestApp, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    app.json(method, &format!("/v1/admin/mcp{uri}"), Some(KEY_B), body).await
}

/// The query of the sign-in link cedar gave.
fn query(link: &Value) -> HashMap<String, String> {
    reqwest::Url::parse(link.as_str().unwrap()).unwrap().query_pairs().into_owned().collect()
}

/// Add the server at `url` as `trk`, signed in to with OAuth, and approve its tools.
async fn signed_in_server(app: &TestApp, authority: &Authority, url: &str) {
    signed_in_server_as(app, authority, url, json!({ "client_id": "cedar-test", "issuer": authority.base })).await;
}

/// [`signed_in_server`], as the OAuth client `client`.
async fn signed_in_server_as(app: &TestApp, authority: &Authority, url: &str, client: Value) {
    let body = json!({ "label": "Tracker", "url": url, "oauth": client });
    let (status, server) = admin(app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    let (status, link) = admin(app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    assert_eq!(status, StatusCode::OK, "{link}");
    let asked = query(&link["url"]);
    let code = authority.approve(&asked);
    let (status, server) =
        admin(app, Method::POST, "/trk/callback", Some(json!({ "state": asked["state"], "code": code }))).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    let (_, tools) = admin(app, Method::GET, "/trk/tools", None).await;
    let wanted: Vec<Value> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| json!({ "name": t["remote_name"], "sha": t["sha"] }))
        .collect();
    let (status, body) = admin(app, Method::POST, "/trk/tools/approve", Some(json!({ "tools": wanted }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn run(app: &TestApp, prompt: &str) {
    let run = app.create_run_with(KEY_A, json!({ "prompt": prompt })).await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
}

#[tokio::test]
async fn the_token_goes_with_each_call_and_is_renewed_once_the_server_refuses_it() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![
        Step::Reply(tool_use("t1", "trk__search", json!({ "title": "a" }))),
        Step::Reply(text("one")),
        Step::Reply(tool_use("t2", "trk__search", json!({ "title": "b" }))),
        Step::Reply(text("two")),
    ])
    .await;
    signed_in_server(&app, &authority, &url).await;
    run(&app, "search").await;
    assert_eq!(remote.calls(), ["search"]);

    // The access token is no good any more (it expired early, or was revoked).
    authority.revoke_access();
    run(&app, "search again").await;
    assert_eq!(remote.calls(), ["search", "search"], "called with a renewed token");
    let renewals: Vec<_> = authority.requests().into_iter().filter(|r| r["grant_type"] == "refresh_token").collect();
    assert_eq!(renewals.len(), 1, "{renewals:?}");
    assert_eq!(renewals[0]["resource"], url, "renewed for the same server");
    assert_eq!(renewals[0]["client_id"], "cedar-test");
}

#[tokio::test]
async fn an_authorization_server_that_publishes_only_openid_connect_discovery_is_found() {
    let authority = Authority::start(Options { oidc_only: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![Step::Reply(tool_use("t1", "trk__search", json!({}))), Step::Reply(text("done"))]).await;
    signed_in_server(&app, &authority, &url).await;
    run(&app, "search").await;
    assert_eq!(remote.calls(), ["search"]);
}

#[tokio::test]
async fn a_server_whose_challenge_names_no_metadata_has_it_found_at_the_well_known_url() {
    let authority = Authority::start(Options::default()).await;
    let remote = Remote::default();
    let url = protected_at(remote.clone(), &authority, false).await;
    let app = app_with(vec![Step::Reply(tool_use("t1", "trk__search", json!({}))), Step::Reply(text("done"))]).await;
    signed_in_server(&app, &authority, &url).await;
    run(&app, "search").await;
    assert_eq!(remote.calls(), ["search"]);
}

#[tokio::test]
async fn a_sign_in_the_authorization_server_ended_shows_as_signed_out() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![Step::Reply(tool_use("t1", "trk__search", json!({}))), Step::Reply(text("done"))]).await;
    signed_in_server(&app, &authority, &url).await;
    authority.revoke_all();
    run(&app, "search").await;
    assert!(remote.calls().is_empty());
    let (_, list) = admin(&app, Method::GET, "", None).await;
    assert_eq!(list["servers"][0]["oauth"]["signed_in"], false, "an admin signs in again: {list}");
}

/// The group of server `id` in the tools catalog, as a user's Tools page gets it.
async fn tools_group(app: &TestApp, id: &str) -> Value {
    let (status, catalog) = app.json(Method::GET, "/v1/tools", Some(KEY_A), None).await;
    assert_eq!(status, StatusCode::OK, "{catalog}");
    let groups = catalog["groups"].as_array().unwrap();
    groups.iter().find(|g| g["id"] == format!("mcp:{id}")).cloned().unwrap_or_else(|| panic!("no group for {id}: {catalog}"))
}

#[tokio::test]
async fn the_tools_page_offers_to_sign_in_to_a_server_cedar_is_not_signed_in_to() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    authority.honour("fixed");
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    let g = tools_group(&app, "trk").await;
    assert_eq!((&g["available"], &g["sign_in"]), (&json!(false), &json!(true)), "saved, never signed in: {g}");

    signed_in_server(&app, &authority, &url).await;
    let g = tools_group(&app, "trk").await;
    assert_eq!((&g["available"], g.get("sign_in")), (&json!(true), None), "{g}");

    // A server with a fixed header has nothing to sign in to when it is refused: its header is wrong.
    let body = json!({ "label": "Fixed", "url": url, "headers": { "authorization": "Bearer fixed" } });
    let (status, server) = admin(&app, Method::PUT, "/fixed", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");

    // The authorization server ends the sign-in, and the next listing finds out.
    authority.revoke_all();
    for id in ["trk", "fixed"] {
        let (status, _) = admin(&app, Method::POST, &format!("/{id}/refresh"), None).await;
        assert_ne!(status, StatusCode::OK, "{id}");
    }
    let g = tools_group(&app, "trk").await;
    assert_eq!((&g["available"], &g["sign_in"]), (&json!(false), &json!(true)), "{g}");
    let g = tools_group(&app, "fixed").await;
    assert_eq!((&g["available"], g.get("sign_in")), (&json!(false), None), "{g}");
}

#[tokio::test]
async fn the_tools_page_asks_to_sign_in_again_once_the_client_or_its_issuer_changed() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let other = Authority::start(Options::default()).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    for client in [
        json!({ "client_id": "cedar-other", "issuer": authority.base }),
        json!({ "client_id": "cedar-test", "issuer": other.base }),
    ] {
        signed_in_server(&app, &authority, &url).await;
        let g = tools_group(&app, "trk").await;
        assert_eq!((&g["available"], g.get("sign_in")), (&json!(true), None), "signed in: {g}");
        // The tokens saved were the old client's, and are gone: Cedar signs in again.
        let body = json!({ "label": "Tracker", "url": url, "oauth": client });
        let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{server}");
        assert_eq!(server["oauth"]["signed_in"], false, "{server}");
        let g = tools_group(&app, "trk").await;
        assert_eq!((&g["available"], &g["sign_in"]), (&json!(false), &json!(true)), "{client}: {g}");
    }
}

#[tokio::test]
async fn a_sign_in_that_ends_on_a_call_shows_on_the_tools_page() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![Step::Reply(tool_use("t1", "trk__search", json!({}))), Step::Reply(text("done"))]).await;
    signed_in_server(&app, &authority, &url).await;

    // The authorization server ends the sign-in, and a run's call finds out before any listing.
    authority.revoke_all();
    run(&app, "search").await;
    assert!(remote.calls().is_empty());
    let g = tools_group(&app, "trk").await;
    assert_eq!((&g["available"], &g["sign_in"]), (&json!(false), &json!(true)), "{g}");
}

#[tokio::test]
async fn a_sign_in_that_ends_on_calls_shows_on_the_tools_page_while_the_server_rests() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![
        Step::Reply(tool_use("t1", "trk__search", json!({}))),
        Step::Reply(tool_use("t2", "trk__search", json!({}))),
        Step::Reply(tool_use("t3", "trk__search", json!({}))),
        Step::Reply(text("done")),
    ])
    .await;
    signed_in_server(&app, &authority, &url).await;

    // The sign-in has ended, and three calls refused in a row rest the server (its breaker).
    authority.revoke_all();
    run(&app, "search").await;
    let (_, list) = admin(&app, Method::GET, "", None).await;
    assert_eq!(list["servers"][0]["status"], "open_breaker", "{list}");
    let g = tools_group(&app, "trk").await;
    assert_eq!((&g["available"], &g["sign_in"]), (&json!(false), &json!(true)), "{g}");
}

#[tokio::test]
async fn a_call_that_goes_through_after_a_refusal_shows_the_server_signed_in_again() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![
        Step::Reply(tool_use("t1", "trk__create", json!({ "title": "a" }))),
        Step::Reply(text("refused")),
        Step::Reply(tool_use("t2", "trk__search", json!({}))),
        Step::Reply(text("done")),
    ])
    .await;
    signed_in_server(&app, &authority, &url).await;
    // A bare 403 can't be told from a sign-in refused: the server shows as signed out.
    authority.forbid("tools/call create");
    run(&app, "file it").await;
    let g = tools_group(&app, "trk").await;
    assert_eq!((&g["available"], &g["sign_in"]), (&json!(false), &json!(true)), "{g}");

    // The next run's call goes through while the listing still holds: no listing says so.
    run(&app, "look").await;
    assert_eq!(remote.calls(), ["search"]);
    let g = tools_group(&app, "trk").await;
    assert_eq!((&g["available"], g.get("sign_in")), (&json!(true), None), "{g}");
    let (_, list) = admin(&app, Method::GET, "", None).await;
    assert_eq!(list["servers"][0]["status"], "ready", "{list}");
}

#[tokio::test]
async fn a_tool_refused_for_a_scope_the_token_lacks_leaves_the_server_and_its_other_tools_as_they_were() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![
        Step::Reply(tool_use("t1", "trk__create", json!({ "title": "a" }))),
        Step::Reply(text("not allowed")),
        Step::Reply(tool_use("t2", "trk__create", json!({ "title": "b" }))),
        Step::Reply(text("not allowed")),
        Step::Reply(tool_use("t3", "trk__create", json!({ "title": "c" }))),
        Step::Reply(text("not allowed")),
        Step::Reply(tool_use("t4", "trk__search", json!({}))),
        Step::Reply(text("done")),
    ])
    .await;
    signed_in_server(&app, &authority, &url).await;
    // The sign-in was given the scope to read, not to write. Three failures in a row would rest
    // the server (its breaker).
    authority.lack_scope_for("tools/call create");
    for prompt in ["file one", "file another", "file a third"] {
        run(&app, prompt).await;
    }
    let told = app.llm.requests()[1]["messages"].as_array().unwrap().last().unwrap()["content"][0].to_string();
    assert!(told.contains("scope") && told.contains("tracker.write"), "the model is told why: {told}");
    run(&app, "look").await;
    assert_eq!(remote.calls(), ["search"], "the other tool still works");
    let renewals = authority.requests().into_iter().filter(|r| r["grant_type"] == "refresh_token").count();
    assert_eq!(renewals, 0, "a renewed token has the same scope");
    let (_, list) = admin(&app, Method::GET, "", None).await;
    assert_eq!(list["servers"][0]["status"], "ready", "{list}");
    let g = tools_group(&app, "trk").await;
    assert_eq!((&g["available"], g.get("sign_in")), (&json!(true), None), "{g}");
}

#[tokio::test]
async fn a_server_that_refuses_every_request_for_a_scope_the_token_lacks_waits_for_a_sign_in() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    // Not even its tools can be listed: nothing of the server can be used, as when it refuses the
    // sign-in.
    authority.lack_scope_for("*");
    let (status, _) = admin(&app, Method::POST, "/trk/refresh", None).await;
    assert_ne!(status, StatusCode::OK);
    let g = tools_group(&app, "trk").await;
    assert_eq!((&g["available"], &g["sign_in"]), (&json!(false), &json!(true)), "{g}");
}

/// Approve every tool `trk` lists now.
async fn approve_all(app: &TestApp) {
    let (_, tools) = admin(app, Method::GET, "/trk/tools", None).await;
    let wanted: Vec<Value> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| json!({ "name": t["remote_name"], "sha": t["sha"] }))
        .collect();
    let (status, body) = admin(app, Method::POST, "/trk/tools/approve", Some(json!({ "tools": wanted }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn switching_from_a_fixed_authorization_header_to_signing_in_sends_the_tools_back_to_review() {
    let authority = Authority::start(Options::default()).await;
    authority.honour("fixed");
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    let body = json!({ "label": "Tracker", "url": url, "headers": { "authorization": "Bearer fixed" } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    approve_all(&app).await;

    let body = json!({ "label": "Tracker", "url": url, "headers": {}, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    let (_, link) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    let asked = query(&link["url"]);
    let code = authority.approve(&asked);
    let (status, server) =
        admin(&app, Method::POST, "/trk/callback", Some(json!({ "state": asked["state"], "code": code }))).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    assert_eq!(server["counts"]["approved"], 0, "another identity at the server: {server}");
}

#[tokio::test]
async fn a_saved_client_secret_is_not_handed_to_a_server_on_another_host() {
    let authority = Authority::start(Options::default()).await;
    let url = protected(Remote::default(), &authority).await;
    let elsewhere = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    let client = json!({ "client_id": "cedar-test", "issuer": authority.base, "client_secret": "s3cret" });
    let body = json!({ "label": "Tracker", "url": url, "oauth": client });
    assert_eq!(admin(&app, Method::PUT, "/trk", Some(body)).await.0, StatusCode::OK);
    for kept in [json!({ "label": "Tracker", "url": elsewhere }), json!({ "label": "Tracker", "url": elsewhere, "oauth": { "client_id": "cedar-test", "issuer": authority.base } })] {
        let (status, body) = admin(&app, Method::PUT, "/trk", Some(kept)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"]["message"].as_str().unwrap().contains("client secret"), "{body}");
    }
    let body = json!({ "label": "Tracker", "url": elsewhere, "oauth": client });
    let (status, body) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "given again, it goes: {body}");
}

#[tokio::test]
async fn a_server_changed_without_its_client_secret_keeps_it() {
    let authority = Authority::start(Options::default()).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base, "client_secret": "s3cret" } });
    assert_eq!(admin(&app, Method::PUT, "/trk", Some(body)).await.0, StatusCode::OK);
    let body = json!({ "label": "Tickets", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    assert_eq!(
        server["oauth"],
        json!({ "client_id": "cedar-test", "issuer": authority.base, "scope": null, "secret_saved": true, "signed_in": false })
    );
    let (_, link) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    let asked = query(&link["url"]);
    let code = authority.approve(&asked);
    let (status, server) =
        admin(&app, Method::POST, "/trk/callback", Some(json!({ "state": asked["state"], "code": code }))).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    assert_eq!(secret_sent(&authority.requests()[0]), Some("s3cret"));
    // `null`: a public client from now on.
    let body = json!({ "label": "Tickets", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base, "client_secret": null } });
    let (_, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(server["oauth"]["secret_saved"], false, "{server}");
}

#[tokio::test]
async fn a_client_secret_given_when_saving_is_the_one_cedar_renews_with() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    authority.require_secret("old");
    signed_in_server_as(&app, &authority, &url, json!({ "client_id": "cedar-test", "issuer": authority.base, "client_secret": "old" })).await;
    // The admin changes the secret at the authorization server, then in cedar, once the access
    // token has run out: saving the server renews it.
    authority.require_secret("new");
    authority.revoke_access();
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base, "client_secret": "new" } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    assert_eq!(server["oauth"]["signed_in"], true, "{server}");
}

#[tokio::test]
async fn a_client_secret_the_authorization_server_refuses_leaves_the_sign_in_as_it_was() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    authority.require_secret("old");
    signed_in_server_as(&app, &authority, &url, json!({ "client_id": "cedar-test", "issuer": authority.base, "client_secret": "old" })).await;
    // The admin mistypes the secret, once the access token has run out: the save is refused, and
    // nothing else changes.
    authority.revoke_access();
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base, "client_secret": "typo" } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{server}");
    let (_, list) = admin(&app, Method::GET, "", None).await;
    assert_eq!(list["servers"][0]["oauth"]["signed_in"], true, "{list}");
}

#[tokio::test]
async fn a_client_secret_the_authorization_server_refuses_is_caught_at_save_while_the_token_holds() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    authority.require_secret("old");
    signed_in_server_as(&app, &authority, &url, json!({ "client_id": "cedar-test", "issuer": authority.base, "client_secret": "old" })).await;
    // The admin mistypes the secret while the access token has an hour to go: saving renews with
    // it all the same, so the typo is found now rather than at the next renewal.
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base, "client_secret": "typo" } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{server}");
    let (_, list) = admin(&app, Method::GET, "", None).await;
    assert_eq!(list["servers"][0]["oauth"]["signed_in"], true, "{list}");
    // The right one, given next, is taken.
    authority.require_secret("new");
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base, "client_secret": "new" } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    assert_eq!(server["oauth"]["signed_in"], true, "{server}");
}

#[tokio::test]
async fn the_error_saved_with_a_server_that_fails_its_check_is_cut_short() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    // The server now fails to list its tools, with a message as long as it likes.
    *remote.fail_list.lock().unwrap() = Some("x".repeat(100_000));
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "saved with the error");
    let error = server["last_error"].as_str().unwrap_or_default();
    assert!(!error.is_empty(), "the error is saved");
    assert!(error.chars().count() <= 500, "saved in full: {} characters", error.chars().count());
}

#[tokio::test]
async fn a_client_secret_goes_in_basic_authentication_where_the_authorization_server_lists_no_method() {
    // Without `token_endpoint_auth_methods_supported`, the token endpoint takes
    // client_secret_basic (RFC 8414 §2), which is all this one takes.
    let authority = Authority::start(Options { refresh: true, basic_only: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![Step::Reply(tool_use("t1", "trk__search", json!({}))), Step::Reply(text("done"))]).await;
    // Characters Basic authentication carries only form-urlencoded (RFC 6749 §2.3.1).
    let secret = "s3cr:t/+ é";
    authority.require_secret(secret);
    signed_in_server_as(&app, &authority, &url, json!({ "client_id": "cedar-test", "issuer": authority.base, "client_secret": secret })).await;
    authority.revoke_access();
    run(&app, "search").await;
    assert_eq!(remote.calls(), ["search"], "renewed too");
    let requests = authority.requests();
    assert_eq!(requests.len(), 2, "the code, then the renewal: {requests:?}");
    for r in requests {
        assert_eq!((r.get("basic_id").map(String::as_str), secret_sent(&r)), (Some("cedar-test"), Some(secret)), "{r:?}");
        assert!(!r.contains_key("client_id") && !r.contains_key("client_secret"), "in the form too: {r:?}");
    }
}

#[tokio::test]
async fn a_client_secret_goes_in_the_form_where_the_authorization_server_lists_only_that() {
    let authority = Authority::start(Options { auth_methods: Some(&["client_secret_post"]), ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    authority.require_secret("s3cret");
    signed_in_server_as(&app, &authority, &url, json!({ "client_id": "cedar-test", "issuer": authority.base, "client_secret": "s3cret" })).await;
    let sent = &authority.requests()[0];
    let form = (sent.get("client_id").map(String::as_str), sent.get("client_secret").map(String::as_str));
    assert_eq!(form, (Some("cedar-test"), Some("s3cret")), "{sent:?}");
    assert!(!sent.contains_key("basic_secret"), "{sent:?}");
}

#[tokio::test]
async fn two_renewals_at_once_keep_the_sign_in() {
    // Each refresh token is good once, as the authorization server gives a new one with each.
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    authority.revoke_access();
    authority.hold();
    // The tools are listed again while an admin saves the server: both are refused the access
    // token, and both need it renewed.
    let listed = admin(&app, Method::POST, "/trk/refresh", None);
    let saved = async {
        authority.renewals(1).await;
        let body = json!({ "label": "Tickets", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
        admin(&app, Method::PUT, "/trk", Some(body)).await
    };
    let answered = async {
        authority.renewals(1).await;
        // Both renewals reach the authorization server, or the second waits for the first.
        let _ = tokio::time::timeout(Duration::from_secs(2), authority.renewals(2)).await;
        authority.release();
    };
    let (_, (status, server), ()) = tokio::join!(listed, saved, answered);
    assert_eq!(status, StatusCode::OK, "{server}");
    let (_, list) = admin(&app, Method::GET, "", None).await;
    assert_eq!(list["servers"][0]["oauth"]["signed_in"], true, "{list}");
}

#[tokio::test]
async fn a_server_moved_while_its_token_is_renewed_is_not_signed_in_at_its_new_address() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let elsewhere = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    authority.revoke_access();
    authority.hold();
    // Listing the tools again renews the token, and an admin moves the server meanwhile.
    let listed = admin(&app, Method::POST, "/trk/refresh", None);
    let moved = async {
        authority.renewals(1).await;
        let body = json!({ "label": "Tracker", "url": elsewhere, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
        let put = admin(&app, Method::PUT, "/trk", Some(body));
        tokio::pin!(put);
        // The renewal is answered once the server has moved, or while the move waits for it.
        let done = tokio::time::timeout(Duration::from_secs(2), &mut put).await;
        authority.release();
        match done {
            Ok(answer) => answer,
            Err(_) => put.await,
        }
    };
    let (_, (status, server)) = tokio::join!(listed, moved);
    assert_eq!(status, StatusCode::OK, "{server}");
    let (_, list) = admin(&app, Method::GET, "", None).await;
    assert_eq!(list["servers"][0]["oauth"]["signed_in"], false, "{list}");
    admin(&app, Method::POST, "/trk/refresh", None).await;
    assert!(authority.presented_to(&elsewhere).is_empty(), "a token reached the new address");
}

#[tokio::test]
async fn a_server_whose_sign_in_expired_can_still_be_changed() {
    let authority = Authority::start(Options { expires_in: Some(1), ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    authority.revoke_access();
    let (status, body) = admin(&app, Method::PUT, "/trk", Some(json!({ "label": "Tickets", "url": url }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["label"], "Tickets");
    assert_eq!(body["oauth"]["signed_in"], false);
}

#[tokio::test]
async fn a_sign_in_started_before_the_server_moved_is_refused() {
    let authority = Authority::start(Options::default()).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    assert_eq!(admin(&app, Method::PUT, "/trk", Some(body)).await.0, StatusCode::OK);
    let (_, link) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    let asked = query(&link["url"]);
    let code = authority.approve(&asked);
    let moved = format!("{url}/v2");
    let body = json!({ "label": "Tracker", "url": moved, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    assert_eq!(admin(&app, Method::PUT, "/trk", Some(body)).await.0, StatusCode::OK);
    let (status, body) =
        admin(&app, Method::POST, "/trk/callback", Some(json!({ "state": asked["state"], "code": code }))).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(authority.requests().is_empty(), "the code was not traded for a token meant for the old URL");
}

#[tokio::test]
async fn only_an_admin_signs_cedar_in() {
    let authority = Authority::start(Options::default()).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    assert_eq!(admin(&app, Method::PUT, "/trk", Some(body)).await.0, StatusCode::OK);
    let (_, link) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    let asked = query(&link["url"]);
    let code = authority.approve(&asked);
    let (status, _) = app
        .json(Method::POST, "/v1/admin/mcp/trk/authorize", Some(KEY_A), Some(json!({ "redirect_uri": REDIRECT })))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let back = json!({ "state": asked["state"], "code": code });
    let (status, _) = app.json(Method::POST, "/v1/admin/mcp/trk/callback", Some(KEY_A), Some(back)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(authority.requests().is_empty(), "no code was traded");
    let (status, body) = admin(&app, Method::POST, "/trk/callback", Some(json!({ "state": asked["state"], "code": code }))).await;
    assert_eq!(status, StatusCode::OK, "the admin's sign-in still works: {body}");
}

#[tokio::test]
async fn a_sign_in_whose_token_expired_and_cannot_be_renewed_shows_as_signed_out() {
    // As LemonLDAP::NG signs in: an access token for some hours, and no refresh token. This one
    // has expired by the time cedar asks, however long the sign-in takes.
    let authority = Authority::start(Options { expires_in: Some(0), ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    let (_, list) = admin(&app, Method::GET, "", None).await;
    // The sign-in itself worked: the tools were listed with its token.
    assert_eq!(list["servers"][0]["status"], "ready", "{list}");
    assert_eq!(list["servers"][0]["oauth"]["signed_in"], false, "an admin signs in again: {list}");
}

#[tokio::test]
async fn an_oauth_client_is_given_with_its_authorization_server() {
    let authority = Authority::start(Options::default()).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    let without_issuer = json!({ "client_id": "cedar-test" });
    let body = json!({ "label": "Tracker", "url": url, "oauth": without_issuer });
    let (status, body) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"]["message"].as_str().unwrap().contains("issuer"), "{body}");
}

#[tokio::test]
async fn cedar_signs_in_only_with_the_authorization_server_of_its_client() {
    let ours = Authority::start(Options::default()).await;
    let theirs = Authority::start(Options::default()).await;
    // The server sends whoever signs in to another authorization server than the client's.
    let url = protected_naming(Remote::default(), &theirs, true, vec![theirs.base.clone()]).await;
    let app = app_with(vec![]).await;
    let client = json!({ "client_id": "cedar-test", "issuer": ours.base, "client_secret": "s3cret" });
    let body = json!({ "label": "Tracker", "url": url, "oauth": client });
    assert_eq!(admin(&app, Method::PUT, "/trk", Some(body)).await.0, StatusCode::OK);
    let (status, body) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"]["message"].as_str().unwrap().contains(&theirs.base), "{body}");
}

#[tokio::test]
async fn of_the_authorization_servers_a_server_names_cedar_takes_its_clients() {
    let ours = Authority::start(Options::default()).await;
    let theirs = Authority::start(Options::default()).await;
    let url = protected_naming(Remote::default(), &ours, true, vec![theirs.base.clone(), ours.base.clone()]).await;
    let app = app_with(vec![]).await;
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": ours.base } });
    assert_eq!(admin(&app, Method::PUT, "/trk", Some(body)).await.0, StatusCode::OK);
    let (status, link) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    assert_eq!(status, StatusCode::OK, "{link}");
    assert!(link["url"].as_str().unwrap().starts_with(&format!("{}/authorize?", ours.base)), "{link}");
}

#[tokio::test]
async fn a_client_moved_to_another_authorization_server_needs_its_secret_again_and_a_new_sign_in() {
    let authority = Authority::start(Options::default()).await;
    let other = Authority::start(Options::default()).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    authority.require_secret("s3cret");
    let client = json!({ "client_id": "cedar-test", "issuer": authority.base, "client_secret": "s3cret" });
    signed_in_server_as(&app, &authority, &url, client).await;
    // The saved secret is not handed to another authorization server.
    let moved = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": other.base } });
    let (status, body) = admin(&app, Method::PUT, "/trk", Some(moved)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"]["message"].as_str().unwrap().contains("client secret"), "{body}");
    // Given again, it goes, and the sign-in made with the first one is over.
    let client = json!({ "client_id": "cedar-test", "issuer": other.base, "client_secret": "s3cret" });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(json!({ "label": "Tracker", "url": url, "oauth": client }))).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    assert_eq!(server["oauth"]["signed_in"], false, "{server}");
}

#[tokio::test]
async fn a_sign_in_started_before_its_client_moved_to_another_authorization_server_is_refused() {
    let authority = Authority::start(Options::default()).await;
    let other = Authority::start(Options::default()).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    let client = json!({ "client_id": "cedar-test", "issuer": authority.base, "client_secret": "s3cret" });
    let body = json!({ "label": "Tracker", "url": url, "oauth": client });
    assert_eq!(admin(&app, Method::PUT, "/trk", Some(body)).await.0, StatusCode::OK);
    let (_, link) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    let asked = query(&link["url"]);
    let code = authority.approve(&asked);
    let moved = json!({ "client_id": "cedar-test", "issuer": other.base, "client_secret": "n3w" });
    let body = json!({ "label": "Tracker", "url": url, "oauth": moved });
    assert_eq!(admin(&app, Method::PUT, "/trk", Some(body)).await.0, StatusCode::OK);
    let (status, body) =
        admin(&app, Method::POST, "/trk/callback", Some(json!({ "state": asked["state"], "code": code }))).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(authority.requests().is_empty(), "the new client secret was not sent to the first authorization server");
}

#[tokio::test]
async fn cedar_asks_for_the_scope_an_admin_gave_in_place_of_the_one_the_server_names() {
    let authority = Authority::start(Options::default()).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    let mut client = json!({ "client_id": "cedar-test", "issuer": authority.base });
    // The server as saved with `client`, and what its sign-in link asks for.
    let asked = async |client: &Value| {
        let (status, server) = admin(&app, Method::PUT, "/trk", Some(json!({ "label": "Tracker", "url": url, "oauth": client }))).await;
        assert_eq!(status, StatusCode::OK, "{server}");
        let (_, link) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
        (server["oauth"]["scope"].clone(), query(&link["url"]))
    };
    client["scope"] = json!(" tracker.read  offline_access ");
    let (saved, link) = asked(&client).await;
    assert_eq!(saved, "tracker.read offline_access");
    assert_eq!(link["scope"], "tracker.read offline_access");
    assert_eq!(link["prompt"], "consent", "offline access is asked for with the person's consent (OpenID Connect Core §11)");
    // Left out, it is kept.
    client.as_object_mut().unwrap().remove("scope");
    assert_eq!(asked(&client).await.1["scope"], "tracker.read offline_access");
    client["scope"] = json!("tracker.write");
    let (_, link) = asked(&client).await;
    assert_eq!(link["scope"], "tracker.write");
    assert!(!link.contains_key("prompt"), "{link:?}");
    // Taken back, the server's challenge says again.
    client["scope"] = Value::Null;
    let (saved, link) = asked(&client).await;
    assert_eq!((saved, link["scope"].as_str()), (Value::Null, "tracker.read"));
    client["scope"] = json!("tracker\"read");
    let (status, body) = admin(&app, Method::PUT, "/trk", Some(json!({ "label": "Tracker", "url": url, "oauth": client }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"]["message"].as_str().unwrap().contains("oauth.scope"), "{body}");
}

#[tokio::test]
async fn another_scope_needs_a_new_sign_in() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    let save = async |client: Value| admin(&app, Method::PUT, "/trk", Some(json!({ "label": "Tracker", "url": url, "oauth": client }))).await.1;
    let same = save(json!({ "client_id": "cedar-test", "issuer": authority.base })).await;
    assert_eq!(same["oauth"]["signed_in"], true, "{same}");
    let other = save(json!({ "client_id": "cedar-test", "issuer": authority.base, "scope": "tracker.write" })).await;
    assert_eq!(other["oauth"]["signed_in"], false, "the tokens were for another scope: {other}");
}

#[tokio::test]
async fn a_sign_in_started_before_its_scope_changed_is_refused() {
    let authority = Authority::start(Options::default()).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    let client = |scope: &str| json!({ "client_id": "cedar-test", "issuer": authority.base, "scope": scope });
    let body = |scope: &str| Some(json!({ "label": "Tracker", "url": url, "oauth": client(scope) }));
    assert_eq!(admin(&app, Method::PUT, "/trk", body("tracker.read")).await.0, StatusCode::OK);
    let (_, link) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    let asked = query(&link["url"]);
    let code = authority.approve(&asked);
    assert_eq!(admin(&app, Method::PUT, "/trk", body("tracker.write")).await.0, StatusCode::OK);
    let (status, body) =
        admin(&app, Method::POST, "/trk/callback", Some(json!({ "state": asked["state"], "code": code }))).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test]
async fn a_renewal_put_off_for_too_many_requests_keeps_the_sign_in() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![
        Step::Reply(tool_use("t1", "trk__search", json!({}))),
        Step::Reply(text("not now")),
        Step::Reply(tool_use("t2", "trk__search", json!({}))),
        Step::Reply(text("done")),
    ])
    .await;
    signed_in_server(&app, &authority, &url).await;
    authority.revoke_access();
    authority.answer_next(StatusCode::TOO_MANY_REQUESTS, json!({ "error": "slow_down" }));
    run(&app, "search").await;
    assert!(remote.calls().is_empty(), "the renewal was put off");
    run(&app, "search again").await;
    assert_eq!(remote.calls(), ["search"], "renewed once the authorization server took requests again");
}

#[tokio::test]
async fn a_token_about_to_expire_is_still_sent_while_its_renewal_is_put_off() {
    // Its tokens last less than the minute before expiry when cedar renews them: each request
    // renews first.
    let authority = Authority::start(Options { refresh: true, expires_in: Some(30), ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![Step::Reply(tool_use("t1", "trk__search", json!({}))), Step::Reply(text("done"))]).await;
    signed_in_server(&app, &authority, &url).await;
    // The authorization server is down a while; the token still holds for half a minute.
    authority.set_down(true);
    run(&app, "search").await;
    assert_eq!(remote.calls(), ["search"], "called with the token that still holds");
}

#[tokio::test]
async fn a_token_the_server_refused_is_not_sent_again_while_its_renewal_is_put_off() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![Step::Reply(tool_use("t1", "trk__search", json!({}))), Step::Reply(text("not now"))]).await;
    signed_in_server(&app, &authority, &url).await;
    let token = authority.presented_to(&url).last().cloned().unwrap();
    // The server stops taking the token, which has an hour to go, while the authorization server
    // is down: sending it again won't help.
    authority.revoke_access();
    authority.set_down(true);
    let sent = || authority.presented_to(&url).iter().filter(|t| **t == token).count();
    let before = sent();
    run(&app, "search").await;
    assert!(remote.calls().is_empty());
    assert_eq!(sent() - before, 1, "the token the server refused was sent again");
}

#[tokio::test]
async fn a_token_the_server_refused_is_not_sent_on_later_requests_either_until_it_is_renewed() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![
        Step::Reply(tool_use("t1", "trk__search", json!({}))),
        Step::Reply(text("not now")),
        Step::Reply(tool_use("t2", "trk__search", json!({}))),
        Step::Reply(text("still not")),
        Step::Reply(tool_use("t3", "trk__search", json!({}))),
        Step::Reply(text("done")),
    ])
    .await;
    signed_in_server(&app, &authority, &url).await;
    let token = authority.presented_to(&url).last().cloned().unwrap();
    authority.revoke_access();
    authority.set_down(true);
    let sent = || authority.presented_to(&url).iter().filter(|t| **t == token).count();
    let before = sent();
    run(&app, "search").await;
    run(&app, "search again").await;
    assert!(remote.calls().is_empty());
    assert_eq!(sent() - before, 1, "the token the server refused was sent again by a later request");
    // The authorization server answers again: the next request renews, and the call goes through.
    authority.set_down(false);
    run(&app, "search once more").await;
    assert_eq!(remote.calls(), ["search"]);
}

#[tokio::test]
async fn a_renewal_answered_with_a_token_cedar_cannot_send_keeps_the_sign_in() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![
        Step::Reply(tool_use("t1", "trk__search", json!({}))),
        Step::Reply(text("not now")),
        Step::Reply(tool_use("t2", "trk__search", json!({}))),
        Step::Reply(text("done")),
    ])
    .await;
    signed_in_server(&app, &authority, &url).await;
    authority.revoke_access();
    // Neither the grant nor the client is refused: the answer is no good, and the next one may be.
    authority.answer_next(StatusCode::OK, json!({ "access_token": "bound", "token_type": "DPoP" }));
    run(&app, "search").await;
    assert!(remote.calls().is_empty(), "no bearer token to send");
    run(&app, "search again").await;
    assert_eq!(remote.calls(), ["search"], "renewed with the refresh token still kept");
}

#[tokio::test]
async fn a_renewal_refused_for_its_client_ends_the_sign_in() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![Step::Reply(tool_use("t1", "trk__search", json!({}))), Step::Reply(text("done"))]).await;
    authority.require_secret("old");
    let client = json!({ "client_id": "cedar-test", "issuer": authority.base, "client_secret": "old" });
    signed_in_server_as(&app, &authority, &url, client).await;
    // The secret was changed at the authorization server, not in cedar: the client is refused.
    authority.require_secret("rotated");
    authority.revoke_access();
    run(&app, "search").await;
    assert!(remote.calls().is_empty());
    let (_, list) = admin(&app, Method::GET, "", None).await;
    assert_eq!(list["servers"][0]["oauth"]["signed_in"], false, "an admin signs in again: {list}");
}

/// What cedar logs, kept to be read back.
#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Logs {
    type Writer = Logs;

    fn make_writer(&'a self) -> Logs {
        self.clone()
    }
}

#[tokio::test]
async fn what_the_authorization_server_says_stays_on_its_log_line() {
    let logs = Logs::default();
    let subscriber = tracing_subscriber::fmt().with_writer(logs.clone()).with_ansi(false).finish();
    // For the whole process, so what the other tests log comes too: with `set_default`, a log call
    // that another test's thread makes first stays off for this one.
    tracing::subscriber::set_global_default(subscriber).unwrap();
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![Step::Reply(tool_use("t1", "trk__search", json!({}))), Step::Reply(text("done"))]).await;
    signed_in_server(&app, &authority, &url).await;
    // Its refusal of the renewal runs over two lines, the second like one of cedar's.
    authority.revoke_access();
    authority.answer_next(StatusCode::BAD_REQUEST, json!({ "error": "invalid_grant", "error_description": "expired\nWARN cedar: forged" }));
    run(&app, "search").await;
    let logged = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    let said: Vec<&str> = logged.lines().filter(|l| l.contains("WARN cedar: forged")).collect();
    assert!(said.iter().any(|l| l.contains("sign-in has ended")), "{said:?}");
    assert!(!said.iter().any(|l| l.starts_with("WARN cedar: forged")), "a line of the log is the authorization server's: {said:?}");
}

#[tokio::test]
async fn a_renewal_refused_for_another_reason_keeps_the_sign_in() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![
        Step::Reply(tool_use("t1", "trk__search", json!({}))),
        Step::Reply(text("not now")),
        Step::Reply(tool_use("t2", "trk__search", json!({}))),
        Step::Reply(text("done")),
    ])
    .await;
    signed_in_server(&app, &authority, &url).await;
    authority.revoke_access();
    // Neither the grant nor the client: the request is refused, the sign-in is not.
    authority.answer_next(StatusCode::BAD_REQUEST, json!({ "error": "invalid_request" }));
    run(&app, "search").await;
    assert!(remote.calls().is_empty(), "the renewal was refused");
    let (_, list) = admin(&app, Method::GET, "", None).await;
    assert_eq!(list["servers"][0]["oauth"]["signed_in"], true, "{list}");
    run(&app, "search again").await;
    assert_eq!(remote.calls(), ["search"], "renewed with the refresh token still kept");
}

#[tokio::test]
async fn another_client_needs_a_new_sign_in() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-other", "issuer": authority.base } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    assert_eq!(server["oauth"]["signed_in"], false, "the tokens were another client's: {server}");
    let sent = authority.presented_to(&url).len();
    admin(&app, Method::POST, "/trk/refresh", None).await;
    assert_eq!(authority.presented_to(&url).len(), sent, "a token of the other client was sent");
}

#[tokio::test]
async fn the_way_back_from_signing_in_is_https_or_on_this_computer() {
    let authority = Authority::start(Options::default()).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    // MCP authorization (2025-11-25): a redirect URI is a localhost URL or an https one.
    for refused in ["http://cedar.lan:13100/api/oauth/mcp/callback", "http://192.168.1.20:13100/api/oauth/mcp/callback"] {
        let (status, body) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": refused }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}: {body}");
    }
    for taken in [
        "https://cedar.example.com/api/oauth/mcp/callback",
        "http://localhost:13100/api/oauth/mcp/callback",
        "http://127.0.0.1:13100/api/oauth/mcp/callback",
        "http://[::1]:13100/api/oauth/mcp/callback",
    ] {
        let (status, body) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": taken }))).await;
        assert_eq!(status, StatusCode::OK, "{taken}: {body}");
    }
}

#[tokio::test]
async fn a_call_under_way_when_its_server_moved_gets_no_token_of_the_new_address() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let moved = protected(Remote::default(), &authority).await;
    let app = app_with(vec![Step::Reply(tool_use("t1", "trk__search", json!({}))), Step::Reply(text("done"))]).await;
    signed_in_server(&app, &authority, &url).await;
    let before = authority.presented_to(&url);
    // A call reaches the server and waits there, while an admin moves the server and signs in
    // again at its new address.
    authority.hold_calls_to(&url);
    let run = app.create_run_with(KEY_A, json!({ "prompt": "search" })).await;
    authority.calls_held(1).await;
    let body = json!({ "label": "Tracker", "url": moved, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    let (status, link) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    assert_eq!(status, StatusCode::OK, "{link}");
    let asked = query(&link["url"]);
    let code = authority.approve(&asked);
    let (status, server) =
        admin(&app, Method::POST, "/trk/callback", Some(json!({ "state": asked["state"], "code": code }))).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    // The old address no longer takes the token the call carries: the call is tried again.
    authority.revoke_access();
    authority.release_calls();
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    let after = authority.presented_to(&url);
    assert!(after.iter().all(|t| before.contains(t)), "a token of the new sign-in reached the old address: {after:?}");
    assert!(remote.calls().is_empty(), "{:?}", remote.calls());
}

/// A server that only asks to sign in. Its challenge names `metadata`, else its own metadata,
/// which names `resource` (else the server itself) and `authority`.
async fn asking(authority: &Authority, metadata: Option<String>, resource: Option<String>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let url = format!("{base}/mcp");
    let named = metadata.unwrap_or_else(|| format!("{base}/.well-known/oauth-protected-resource/mcp"));
    let challenge = format!(r#"Bearer resource_metadata="{named}""#);
    let document = json!({ "resource": resource.unwrap_or_else(|| url.clone()), "authorization_servers": [authority.base] });
    let app = Router::new()
        .route("/mcp", axum::routing::any(move || async move { (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, challenge)]) }))
        .route("/.well-known/oauth-protected-resource/mcp", get(move || async move { Json(document) }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// A URL inside `blob:` URLs, `depth` deep: one the `url` crate before 2.5.9 can't take the
/// origin of without running out of stack (RUSTSEC-2026-0592).
fn nested_blob(inner: &str, depth: usize) -> String {
    format!("{}{inner}", "blob:".repeat(depth))
}

/// [`app_with`] that records requests to this computer too, where every server of a test is.
async fn recording_app() -> TestApp {
    recording_app_with(vec![]).await
}

/// [`recording_app`] whose model follows `script`.
async fn recording_app_with(script: Vec<Step>) -> TestApp {
    let secret_key = "ab".repeat(32);
    let env = [
        ("CEDAR_ADMIN_KEYS", KEY_B),
        ("CEDAR_SECRET_KEY", secret_key.as_str()),
        ("MCP_ALLOW_PRIVATE", "on"),
        ("EGRESS_LOG", "all"),
    ];
    TestApp::with_env(script, &env).await
}

/// What the admin's External requests show of signing in to MCP servers, once there are `want`
/// (they are written behind the request).
async fn sign_ins_recorded(app: &TestApp, want: usize) -> Vec<Value> {
    recorded(app, KEY_B, "MCP sign-in", want).await
}

/// What the External requests of `key`'s owner show of requests to `api`, once there are `want`
/// (they are written behind the request).
async fn recorded(app: &TestApp, key: &str, api: &str, want: usize) -> Vec<Value> {
    let mut last = Value::Null;
    for _ in 0..500 {
        let (status, body) = app.get("/v1/egress", key).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let calls: Vec<Value> = body["calls"].as_array().unwrap().iter().filter(|c| c["api"] == api).cloned().collect();
        if calls.len() >= want {
            return calls;
        }
        last = body;
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never {want} requests to {api}: {last}");
}

#[tokio::test]
async fn what_a_sign_in_sends_is_recorded_without_its_secrets() {
    // The secret goes in the form, which is recorded; headers never are.
    let post = Options { refresh: true, auth_methods: Some(&["client_secret_post"]), ..Options::default() };
    let authority = Authority::start(post).await;
    authority.require_secret("the-client-secret");
    let url = protected(Remote::default(), &authority).await;
    let app = recording_app().await;
    let client = json!({ "client_id": "cedar-test", "issuer": authority.base, "client_secret": "the-client-secret" });
    signed_in_server_as(&app, &authority, &url, client).await;

    let calls = sign_ins_recorded(&app, 4).await;
    let mut asked: Vec<String> = calls.iter().map(|c| format!("{} {} {}", c["method"], c["url"], c["status"])).collect();
    asked.sort();
    let server = url.strip_suffix("/mcp").unwrap();
    let mut wanted = [
        format!(r#""POST" "{url}" 401"#),
        format!(r#""GET" "{server}/.well-known/oauth-protected-resource/mcp" 200"#),
        format!(r#""GET" "{}/.well-known/oauth-authorization-server" 200"#, authority.base),
        format!(r#""POST" "{}/token" 200"#, authority.base),
    ];
    wanted.sort();
    assert_eq!(asked, wanted);

    let traded = calls.iter().find(|c| c["url"].as_str().unwrap().ends_with("/token")).unwrap();
    let sent = traded["request"].as_str().unwrap();
    assert!(sent.contains("grant_type=authorization_code") && sent.contains("client_id=cedar-test"), "{traded}");
    assert!(traded["response"].as_str().unwrap().contains("Bearer"), "{traded}");
    let form = &authority.requests()[0];
    for secret in [form["code"].as_str(), form["code_verifier"].as_str(), "the-client-secret", "access-1", "refresh-1"] {
        assert!(!traded.to_string().contains(secret), "{secret} is in the record: {traded}");
    }
}

#[tokio::test]
async fn a_token_renewed_for_a_tool_call_is_recorded_with_the_run_and_the_tool() {
    let post = Options { refresh: true, auth_methods: Some(&["client_secret_post"]), ..Options::default() };
    let authority = Authority::start(post).await;
    authority.require_secret("the-client-secret");
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = recording_app_with(vec![
        Step::Reply(tool_use("t1", "trk__search", json!({ "title": "a" }))),
        Step::Reply(text("done")),
    ])
    .await;
    let client = json!({ "client_id": "cedar-test", "issuer": authority.base, "client_secret": "the-client-secret" });
    signed_in_server_as(&app, &authority, &url, client).await;

    // The access token is no good any more: the call renews it.
    authority.revoke_access();
    let run = app.create_run_with(KEY_A, json!({ "prompt": "search" })).await;
    let id = run["id"].as_str().unwrap();
    app.wait_status(KEY_A, id, "completed").await;
    assert_eq!(remote.calls(), ["search"], "called with a renewed token");

    let calls = recorded(&app, KEY_A, "MCP sign-in", 1).await;
    let [renewal] = calls.as_slice() else { panic!("one renewal, not {calls:?}") };
    assert_eq!((renewal["method"].as_str(), renewal["status"].as_u64()), (Some("POST"), Some(200)), "{renewal}");
    assert_eq!(renewal["url"], format!("{}/token", authority.base));
    assert_eq!((renewal["run_id"].as_str(), renewal["tool"].as_str()), (Some(id), Some("trk__search")), "{renewal}");
    assert!(renewal["request"].as_str().unwrap().contains("grant_type=refresh_token"), "{renewal}");
    for secret in ["the-client-secret", "access-1", "refresh-1", "access-2", "refresh-2"] {
        assert!(!renewal.to_string().contains(secret), "{secret} is in the record: {renewal}");
    }
}

#[tokio::test]
async fn a_token_that_lasts_under_a_minute_is_renewed_once_for_a_call_and_that_renewal_recorded() {
    // Its tokens last less than the minute before expiry when cedar renews them: each request
    // renews first.
    let authority = Authority::start(Options { refresh: true, expires_in: Some(30), ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = recording_app_with(vec![Step::Reply(tool_use("t1", "trk__search", json!({}))), Step::Reply(text("done"))]).await;
    signed_in_server(&app, &authority, &url).await;
    let renewals = || authority.requests().iter().filter(|r| r["grant_type"] == "refresh_token").count();
    let before = renewals();

    let run = app.create_run_with(KEY_A, json!({ "prompt": "search" })).await;
    let id = run["id"].as_str().unwrap();
    app.wait_status(KEY_A, id, "completed").await;
    assert_eq!(remote.calls(), ["search"]);
    assert_eq!(renewals() - before, 1, "one renewal for the call");
    let calls = recorded(&app, KEY_A, "MCP sign-in", 1).await;
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0]["run_id"], id);
}

#[tokio::test]
async fn the_renewal_that_checks_a_new_client_secret_is_recorded_as_the_admins() {
    let post = Options { refresh: true, auth_methods: Some(&["client_secret_post"]), ..Options::default() };
    let authority = Authority::start(post).await;
    let url = protected(Remote::default(), &authority).await;
    let app = recording_app().await;
    authority.require_secret("old-secret");
    let client = json!({ "client_id": "cedar-test", "issuer": authority.base, "client_secret": "old-secret" });
    signed_in_server_as(&app, &authority, &url, client).await;
    let before = sign_ins_recorded(&app, 4).await.len();

    // The admin changes the secret at the authorization server, then in cedar: saving the server
    // renews with it, to check it.
    authority.require_secret("new-secret");
    let client = json!({ "client_id": "cedar-test", "issuer": authority.base, "client_secret": "new-secret" });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(json!({ "label": "Tracker", "url": url, "oauth": client }))).await;
    assert_eq!(status, StatusCode::OK, "{server}");

    let calls = sign_ins_recorded(&app, before + 1).await;
    let renewals: Vec<&Value> =
        calls.iter().filter(|c| c["request"].as_str().is_some_and(|r| r.contains("grant_type=refresh_token"))).collect();
    let [renewal] = renewals.as_slice() else { panic!("one renewal, not {calls:?}") };
    assert_eq!((renewal["method"].as_str(), renewal["status"].as_u64()), (Some("POST"), Some(200)), "{renewal}");
    assert_eq!(renewal["url"], format!("{}/token", authority.base));
    assert!(renewal["run_id"].is_null() && renewal["tool"].is_null(), "no run's: {renewal}");
    for secret in ["old-secret", "new-secret", "refresh-1", "access-2", "refresh-2"] {
        assert!(!renewal.to_string().contains(secret), "{secret} is in the record: {renewal}");
    }
}

#[tokio::test]
async fn a_renewal_the_runs_of_two_people_need_at_once_is_recorded_only_as_the_one_that_made_it() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    // Each run's model calls the tool once, then answers.
    let app = recording_app_with(vec![
        Step::Reply(tool_use("t1", "trk__search", json!({ "title": "a" }))),
        Step::Reply(tool_use("t2", "trk__search", json!({ "title": "b" }))),
        Step::Reply(text("done")),
        Step::Reply(text("done")),
    ])
    .await;
    signed_in_server(&app, &authority, &url).await;
    // Both calls reach the server with the token it is about to stop taking.
    authority.hold_calls_presenting(&url, "access-1");
    let a = app.create_run_with(KEY_A, json!({ "prompt": "search" })).await;
    let b = app.create_run_with(KEY_B, json!({ "prompt": "search" })).await;
    authority.calls_held(2).await;
    authority.revoke_access();
    authority.release_calls();
    let (a, b) = (a["id"].as_str().unwrap(), b["id"].as_str().unwrap());
    app.wait_status(KEY_A, a, "completed").await;
    app.wait_status(KEY_B, b, "completed").await;
    assert_eq!(remote.calls(), ["search", "search"]);
    let renewals = authority.requests().iter().filter(|r| r["grant_type"] == "refresh_token").count();
    assert_eq!(renewals, 1, "one renewal for both");

    // In the records of the one whose run renewed, and only there.
    let renewed = |calls: Vec<Value>| -> Vec<Value> {
        calls.into_iter().filter(|c| c["request"].as_str().is_some_and(|r| r.contains("grant_type=refresh_token"))).collect()
    };
    let (mut of_a, mut of_b) = (Vec::new(), Vec::new());
    for _ in 0..500 {
        of_a = renewed(recorded(&app, KEY_A, "MCP sign-in", 0).await);
        of_b = renewed(recorded(&app, KEY_B, "MCP sign-in", 0).await);
        if !of_a.is_empty() || !of_b.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(of_a.len() + of_b.len(), 1, "A's: {of_a:?}, B's: {of_b:?}");
    for (record, run) in of_a.iter().map(|r| (r, a)).chain(of_b.iter().map(|r| (r, b))) {
        assert_eq!((record["run_id"].as_str(), record["tool"].as_str()), (Some(run), Some("trk__search")), "{record}");
    }
}

#[tokio::test]
async fn a_token_renewed_to_list_the_tools_again_for_a_run_is_recorded_with_the_run() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = recording_app_with(vec![Step::Reply(tool_use("t1", "trk__search", json!({}))), Step::Reply(text("done"))]).await;
    signed_in_server(&app, &authority, &url).await;
    // Saved again under another label, the server is set up anew, without a listing: the next
    // run lists its tools before it starts.
    let client = json!({ "client_id": "cedar-test", "issuer": authority.base });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(json!({ "label": "Issues", "url": url, "oauth": client }))).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    // The access token is no good any more: listing the tools renews it.
    authority.revoke_access();
    let renewals = || authority.requests().iter().filter(|r| r["grant_type"] == "refresh_token").count();
    let before = renewals();

    let run = app.create_run_with(KEY_A, json!({ "prompt": "search" })).await;
    let id = run["id"].as_str().unwrap();
    app.wait_status(KEY_A, id, "completed").await;
    assert_eq!(remote.calls(), ["search"]);
    assert_eq!(renewals() - before, 1, "renewed once, to list the tools");
    let calls = recorded(&app, KEY_A, "MCP sign-in", 1).await;
    let [renewal] = calls.as_slice() else { panic!("one renewal, not {calls:?}") };
    assert_eq!((renewal["method"].as_str(), renewal["status"].as_u64()), (Some("POST"), Some(200)), "{renewal}");
    assert_eq!(renewal["url"], format!("{}/token", authority.base));
    assert_eq!(renewal["run_id"], id, "{renewal}");
    assert!(renewal["tool"].is_null(), "the run's tools were being listed, no tool called: {renewal}");
}

/// The credentials of `trk` at `url`, whose tokens `app` saved (`CEDAR_SECRET_KEY` of
/// [`app_with`]), with `renewing` as the lock of its renewals.
fn auth_of(app: &TestApp, url: &str, renewing: Arc<tokio::sync::Mutex<()>>) -> Arc<OAuthAuth> {
    let secrets = SecretStore::new(app.state.store.clone(), &[0xab; 32]);
    Arc::new(OAuthAuth::new("trk", url, secrets, reqwest::Client::new(), Vec::new(), renewing))
}

/// The `Authorization` header of a request made ready.
fn authorization(prepared: &Prepared) -> Option<&str> {
    prepared.headers().iter().find(|(name, _)| *name == AUTHORIZATION).map(|(_, value)| value.to_str().unwrap())
}

#[tokio::test]
async fn a_token_renewed_since_the_server_refused_another_request_is_the_one_sent() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    let auth = auth_of(&app, &url, Arc::default());
    let renewals = || authority.requests().iter().filter(|r| r["grant_type"] == "refresh_token").count();
    // Two requests are made ready with the token the server is about to stop taking.
    let first = auth.clone().prepare().await.unwrap();
    let second = auth.clone().prepare().await.unwrap();
    authority.revoke_access();
    // The server refuses the first: the token is not sent again, and the next try renews it.
    assert!(auth.invalidate(&first).await);
    assert_eq!(authorization(&auth.clone().prepare().await.unwrap()), Some("Bearer access-2"));
    // The refusal of the second comes after: it was of the token renewed since, not of this one.
    assert!(auth.invalidate(&second).await);
    assert_eq!(authorization(&auth.clone().prepare().await.unwrap()), Some("Bearer access-2"));
    assert_eq!(renewals(), 1, "renewed once, for both");
}

#[tokio::test]
async fn a_refusal_is_heard_while_a_renewal_hangs() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    let auth = auth_of(&app, &url, Arc::default());
    let renewals = || authority.requests().iter().filter(|r| r["grant_type"] == "refresh_token").count();
    let first = auth.clone().prepare().await.unwrap();
    let second = auth.clone().prepare().await.unwrap();
    // The server stops taking the token. The first request has it renewed, and the authorization
    // server doesn't answer.
    authority.revoke_access();
    authority.hold();
    assert!(auth.invalidate(&first).await);
    let renewed = tokio::spawn({
        let auth = auth.clone();
        async move { auth.prepare().await.unwrap() }
    });
    authority.renewals(1).await;
    // The refusal of the second doesn't wait for that renewal, nor ask for another.
    let heard = tokio::time::timeout(Duration::from_secs(5), auth.invalidate(&second)).await;
    assert_eq!(heard, Ok(true), "the refusal waited for the renewal under way");
    authority.release();
    assert_eq!(authorization(&renewed.await.unwrap()), Some("Bearer access-2"));
    assert_eq!(authorization(&auth.prepare().await.unwrap()), Some("Bearer access-2"));
    assert_eq!(renewals(), 1, "renewed once, for both");
}

#[tokio::test]
async fn calls_that_gave_up_on_a_renewal_leave_none_to_come() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    let auth = auth_of(&app, &url, Arc::default());
    let transport = RmcpTransport::new(url.as_str(), reqwest::Client::new(), auth.clone());
    let renewals = || authority.requests().iter().filter(|r| r["grant_type"] == "refresh_token").count();
    // The server stops taking the token, and the authorization server doesn't answer: three calls
    // give up, one after the other.
    authority.revoke_access();
    authority.hold();
    for _ in 0..3 {
        let called = transport.call_tool("search", &serde_json::Map::new(), Duration::from_millis(200)).await;
        assert!(matches!(called, Err(McpError::NotSent(_))), "{called:?}");
    }
    // The renewal the first asked for ends, put off. The next request takes its turn right after:
    // the calls that gave up have none waiting.
    authority.set_down(true);
    authority.release();
    assert!(auth.prepare().await.is_err());
    assert_eq!(renewals(), 2, "the one under way, and this one");
}

#[tokio::test]
async fn a_token_that_still_holds_is_sent_when_another_renewal_takes_too_long() {
    // Its tokens last less than the minute before expiry when cedar renews them.
    let authority = Authority::start(Options { refresh: true, expires_in: Some(50), ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    let token = authority.presented_to(&url).last().cloned().unwrap();
    // Another request is renewing it, and doesn't come to its end.
    let turn = Arc::new(tokio::sync::Mutex::new(()));
    let _taken = turn.clone().lock_owned().await;
    let auth = auth_of(&app, &url, turn);
    let ready = tokio::time::timeout(Duration::from_secs(15), auth.prepare()).await;
    let ready = ready.expect("waited more than 10 seconds for the other renewal").unwrap();
    assert_eq!(authorization(&ready), Some(format!("Bearer {token}").as_str()));
}

/// The review status of each tool of `trk`, by name.
async fn tool_statuses(app: &TestApp) -> Vec<(String, String)> {
    let (status, tools) = admin(app, Method::GET, "/trk/tools", None).await;
    assert_eq!(status, StatusCode::OK, "{tools}");
    let word = |v: &Value| v.as_str().unwrap().to_string();
    tools["tools"].as_array().unwrap().iter().map(|t| (word(&t["remote_name"]), word(&t["status"]))).collect()
}

/// A listing has its first page when the server stops taking cedar's token, which the call of a
/// run finds out first; `ends` says what becomes of the token's renewal. The server answers who is
/// not signed in too, with fewer tools: it must not be asked for the next page as nobody.
async fn a_listing_goes_on_as_who_it_began(ends: impl FnOnce(&Authority)) {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote { paged: true, ..Remote::default() };
    let url = protected(remote.clone(), &authority).await;
    let calls = Arc::new(tokio::sync::Semaphore::new(0));
    let app = app_with(vec![
        Step::Gate(calls.clone(), tool_use("t1", "trk__search", json!({}))),
        Step::Reply(text("not now")),
    ])
    .await;
    signed_in_server(&app, &authority, &url).await;
    let approved = [("search", "approved"), ("create", "approved")].map(|(name, status)| (name.to_string(), status.to_string()));
    assert_eq!(tool_statuses(&app).await, approved);

    authority.open_to_anyone();
    // Started before the listing: a run that starts during one waits for it.
    let run = app.create_run_with(KEY_A, json!({ "prompt": "search" })).await;
    for _ in 0..500 {
        if app.llm.call_count() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    remote.hold_first_page();
    let listed = admin(&app, Method::POST, "/trk/refresh", None);
    let refused = async {
        remote.first_page_asked().await;
        ends(&authority);
        calls.add_permits(1);
        app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
        remote.answer_first_page();
    };
    let ((status, listed), ()) = tokio::join!(listed, refused);
    assert_eq!(authority.answered_unknown(), 0, "asked without the token the listing began with: {status} {listed}");
    assert_eq!(tool_statuses(&app).await, approved, "{status} {listed}");
}

#[tokio::test]
async fn a_listing_under_way_when_the_token_is_refused_is_not_ended_as_nobody_while_its_renewal_is_put_off() {
    a_listing_goes_on_as_who_it_began(|authority| {
        authority.revoke_access();
        authority.set_down(true);
    })
    .await;
}

#[tokio::test]
async fn a_listing_under_way_when_the_sign_in_ends_is_not_ended_as_nobody() {
    a_listing_goes_on_as_who_it_began(|authority| authority.revoke_all()).await;
}

/// [`app_with`], whose tool calls have a second each.
async fn app_with_calls_of_a_second(script: Vec<Step>) -> TestApp {
    let secret_key = "ab".repeat(32);
    let env = [
        ("CEDAR_ADMIN_KEYS", KEY_B),
        ("CEDAR_SECRET_KEY", secret_key.as_str()),
        ("MCP_ALLOW_PRIVATE", "on"),
        ("TOOL_TIMEOUT_SECS", "1"),
    ];
    TestApp::with_env(script, &env).await
}

#[tokio::test]
async fn renewing_the_token_takes_from_the_time_a_call_has() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with_calls_of_a_second(vec![Step::Reply(tool_use("t1", "trk__search", json!({}))), Step::Reply(text("not now"))]).await;
    signed_in_server(&app, &authority, &url).await;
    // The server stops taking the token, and the authorization server doesn't answer: the call
    // gives up after its second, long before the request for a token would.
    authority.revoke_access();
    authority.hold();
    run(&app, "search").await;
    authority.release();
    assert!(remote.calls().is_empty());
    let result = app.llm.requests().last().unwrap()["messages"].to_string();
    assert!(result.contains("in time"), "{result}");
}

#[tokio::test]
async fn a_renewal_a_call_gave_up_waiting_for_still_keeps_its_tokens() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with_calls_of_a_second(vec![
        Step::Reply(tool_use("t1", "trk__search", json!({}))),
        Step::Reply(text("not now")),
        Step::Reply(tool_use("t2", "trk__search", json!({}))),
        Step::Reply(text("done")),
    ])
    .await;
    signed_in_server(&app, &authority, &url).await;
    // The server stops taking the token. The authorization server renews it, using up the refresh
    // token, but answers only after the call has given up.
    authority.revoke_access();
    authority.hold_answers();
    run(&app, "search").await;
    assert!(remote.calls().is_empty());
    authority.release();
    // The renewal went on to its end: cedar has the tokens it brought, and the next call goes
    // through.
    run(&app, "search again").await;
    assert_eq!(remote.calls(), ["search"]);
}

#[tokio::test]
async fn metadata_too_large_is_refused_before_its_end_though_it_is_recorded() {
    // More than cedar reads of a document, and no end to it.
    let endless = || async {
        let start = futures_util::stream::iter(vec![Ok::<_, std::io::Error>(vec![b' '; 300 * 1024])]);
        let body = axum::body::Body::from_stream(start.chain(futures_util::stream::pending()));
        ([(header::CONTENT_TYPE, "application/json")], body)
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = Router::new().route("/.well-known/oauth-authorization-server", get(endless));
    tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    let authority = Authority { base, state: Arc::default(), options: Options::default() };
    let url = asking(&authority, None, None).await;
    let app = recording_app().await;
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    let (status, body) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"]["message"].as_str().unwrap().contains("too large"), "{body}");
    sign_ins_recorded(&app, 3).await;
}

#[tokio::test]
async fn a_server_whose_challenge_names_metadata_that_is_not_http_is_not_signed_in_to() {
    let authority = Authority::start(Options::default()).await;
    let url = asking(&authority, Some(nested_blob("https://mcp.example.com/.well-known/oauth-protected-resource", 40_000)), None).await;
    let app = app_with(vec![]).await;
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    let (status, body) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn a_server_whose_metadata_names_a_resource_that_is_not_http_is_not_signed_in_to() {
    let authority = Authority::start(Options::default()).await;
    let url = asking(&authority, None, Some(nested_blob("https://mcp.example.com/mcp", 40_000))).await;
    let app = app_with(vec![]).await;
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    let (status, body) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn an_issuer_spelt_otherwise_is_another_issuer_when_signing_in() {
    // RFC 9728, RFC 8414 §3.3: an issuer is compared as a string, trailing slash included.
    let authority = Authority::start(Options::default()).await;
    let app = app_with(vec![]).await;
    let named_slashed = protected_naming(Remote::default(), &authority, true, vec![format!("{}/", authority.base)]).await;
    let slashed = Authority::start(Options { issuer_slash: true, ..Options::default() }).await;
    let slashed_metadata = protected(Remote::default(), &slashed).await;
    for (id, url, issuer) in [("trk", &named_slashed, &authority.base), ("oth", &slashed_metadata, &slashed.base)] {
        let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": issuer } });
        let (status, server) = admin(&app, Method::PUT, &format!("/{id}"), Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{server}");
        let (status, body) = admin(&app, Method::POST, &format!("/{id}/authorize"), Some(json!({ "redirect_uri": REDIRECT }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{id}: {body}");
    }
}

#[tokio::test]
async fn a_sign_in_answer_naming_its_issuer_with_a_trailing_slash_is_refused() {
    // RFC 9207 §2.4: `iss` is compared as a string.
    let authority = Authority::start(Options { iss: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    let (status, link) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    assert_eq!(status, StatusCode::OK, "{link}");
    let asked = query(&link["url"]);
    let code = authority.approve(&asked);
    let back = json!({ "state": asked["state"], "code": code, "iss": format!("{}/", authority.base) });
    let (status, body) = admin(&app, Method::POST, "/trk/callback", Some(back)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(authority.requests().is_empty(), "the code was traded: {:?}", authority.requests());
}

#[tokio::test]
async fn an_issuer_spelt_otherwise_by_an_admin_is_another_issuer() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    let client = json!({ "client_id": "cedar-test", "issuer": authority.base, "client_secret": "s3cret" });
    signed_in_server_as(&app, &authority, &url, client).await;
    let slashed = format!("{}/", authority.base);
    // The saved secret doesn't follow the client there.
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": slashed } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{server}");
    // Given again, it goes, and the tokens of the sign-in at the other spelling are forgotten.
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": slashed, "client_secret": "s3cret" } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    assert_eq!(server["oauth"]["signed_in"], false, "{server}");
}

#[tokio::test]
async fn a_server_whose_sign_in_has_ended_can_still_be_saved() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    // The authorization server ended the sign-in: the save finds out when it renews.
    authority.revoke_all();
    for label in ["Tickets", "Tracker"] {
        let body = json!({ "label": label, "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
        let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{server}");
        assert_eq!((&server["label"], &server["oauth"]["signed_in"]), (&json!(label), &json!(false)), "{server}");
    }
}

#[tokio::test]
async fn a_new_secret_is_saved_though_the_sign_in_has_ended() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    authority.require_secret("old");
    let client = json!({ "client_id": "cedar-test", "issuer": authority.base, "client_secret": "old" });
    signed_in_server_as(&app, &authority, &url, client).await;
    // The secret was rotated at the authorization server, and the sign-in ended with the old one.
    authority.require_secret("rotated");
    authority.revoke_all();
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base, "client_secret": "rotated" } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    assert_eq!((&server["oauth"]["signed_in"], &server["oauth"]["secret_saved"]), (&json!(false), &json!(true)), "{server}");
    // Signing in again goes with the new secret.
    signed_in_server_as(&app, &authority, &url, json!({ "client_id": "cedar-test", "issuer": authority.base })).await;
    let (_, list) = admin(&app, Method::GET, "", None).await;
    assert_eq!(list["servers"][0]["oauth"]["signed_in"], true, "{list}");
}

#[tokio::test]
async fn a_server_cedar_signs_in_to_is_saved_though_it_cannot_be_checked() {
    // Its token was revoked with an hour to go, and there is no refresh token to get another: the
    // server refuses it.
    let authority = Authority::start(Options::default()).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    authority.revoke_access();
    let body = json!({ "label": "Tickets", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    assert_eq!(server["label"], "Tickets");
    assert!(server["last_error"].is_string(), "why it wasn't checked: {server}");

    // The server refuses the token, and the authorization server is down when cedar renews it.
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    authority.revoke_access();
    authority.set_down(true);
    let body = json!({ "label": "Tickets", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    assert!(server["last_error"].is_string(), "why it wasn't checked: {server}");
    assert_eq!(server["oauth"]["signed_in"], true, "the sign-in is kept: {server}");
}

#[tokio::test]
async fn tokens_of_another_authorization_server_are_not_renewed_with_this_clients_secret() {
    let a = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let b = Authority::start(Options { refresh: true, ..Options::default() }).await;
    a.require_secret("secret-a");
    let url = protected_naming(Remote::default(), &a, true, vec![a.base.clone(), b.base.clone()]).await;
    let app = app_with(vec![]).await;
    signed_in_server_as(&app, &a, &url, json!({ "client_id": "cedar-test", "issuer": a.base, "client_secret": "secret-a" })).await;
    let secrets = cedar::secrets::SecretStore::new(app.state.store.clone(), &[0xab; 32]);
    let name = cedar::secrets::mcp_oauth_tokens("trk");
    let expired = json!({ "expires_at": 0, "renewable": true });
    // However it came about, the tokens saved are B's while the client is A's: they are not
    // renewed with A's secret, and the sign-in ends.
    let theirs = json!({ "access_token": "b-access", "refresh_token": "b-refresh", "expires_at": 0, "token_endpoint": format!("{}/token", b.base), "resource": url, "client_id": "cedar-test", "issuer": b.base });
    secrets.put(&name, &theirs.to_string(), &expired).await.unwrap();
    admin(&app, Method::POST, "/trk/refresh", None).await;
    assert!(b.requests().is_empty(), "A's secret went to B: {:?}", b.requests());
    let (_, list) = admin(&app, Method::GET, "", None).await;
    assert_eq!(list["servers"][0]["oauth"]["signed_in"], false, "{list}");
    // Tokens that don't say where they come from (saved before they did) aren't renewed either.
    let renewals = a.requests().len();
    let unnamed = json!({ "access_token": "a-access", "refresh_token": "a-refresh", "expires_at": 0, "token_endpoint": format!("{}/token", a.base), "resource": url, "client_id": "cedar-test" });
    secrets.put(&name, &unnamed.to_string(), &expired).await.unwrap();
    admin(&app, Method::POST, "/trk/refresh", None).await;
    assert_eq!(a.requests().len(), renewals, "{:?}", a.requests());
}

#[tokio::test]
async fn a_save_that_raced_another_one_keeps_no_tokens_of_the_other_client() {
    // Two admins save the server at once: one keeps it at A, while the other moves it to B and
    // signs in there before the first save, still checking the server, is done.
    let a = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let b = Authority::start(Options { refresh: true, token_prefix: "b-", ..Options::default() }).await;
    a.require_secret("secret-a");
    b.require_secret("secret-b");
    let url = protected_naming(Remote::default(), &a, true, vec![a.base.clone(), b.base.clone()]).await;
    let app = app_with(vec![]).await;
    signed_in_server_as(&app, &a, &url, json!({ "client_id": "cedar-test", "issuer": a.base, "client_secret": "secret-a" })).await;
    let token_a = a.presented_to(&url).last().cloned().unwrap();
    a.hold_calls_presenting(&url, &token_a);
    let at_a = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": a.base } });
    let (first, ()) = tokio::join!(admin(&app, Method::PUT, "/trk", Some(at_a)), async {
        a.calls_held(1).await;
        let to_b = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": b.base, "client_secret": "secret-b" } });
        let (status, server) = admin(&app, Method::PUT, "/trk", Some(to_b)).await;
        assert_eq!(status, StatusCode::OK, "{server}");
        let (status, link) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
        assert_eq!(status, StatusCode::OK, "{link}");
        let asked = query(&link["url"]);
        let code = b.approve(&asked);
        let (status, server) =
            admin(&app, Method::POST, "/trk/callback", Some(json!({ "state": asked["state"], "code": code }))).await;
        assert_eq!(status, StatusCode::OK, "{server}");
        // The server takes B's tokens too, and the first save goes on.
        for t in a.presented_to(&url) {
            a.honour(&t);
        }
        a.release_calls();
    });
    let (status, server) = first;
    assert_eq!(status, StatusCode::OK, "{server}");
    assert_eq!(server["oauth"]["signed_in"], false, "B's tokens were kept beside A's client: {server}");
    a.revoke_access();
    admin(&app, Method::POST, "/trk/refresh", None).await;
    let leaked: Vec<_> = b.requests().into_iter().filter(|r| secret_sent(r) == Some("secret-a")).collect();
    assert!(leaked.is_empty(), "A's secret went to B: {leaked:?}");
}

#[tokio::test]
async fn what_an_authorization_server_says_when_it_puts_a_renewal_off_reaches_the_model_cut() {
    let authority = Authority::start(Options { refresh: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![Step::Reply(tool_use("t1", "trk__search", json!({}))), Step::Reply(text("not now"))]).await;
    signed_in_server(&app, &authority, &url).await;
    authority.revoke_access();
    let long = "x".repeat(5000);
    authority.answer_next(StatusCode::SERVICE_UNAVAILABLE, json!({ "error": "temporarily_unavailable", "error_description": long }));
    run(&app, "search").await;
    // What the call answered is in the model's next request, as the tool's result.
    let requests = app.llm.requests();
    let result = requests.last().unwrap()["messages"].to_string();
    assert!(result.contains("xxxxx"), "the description is there: {result}");
    assert!(!result.contains(&"x".repeat(600)), "cut to a few hundred characters");
}

#[tokio::test]
async fn a_token_said_to_last_longer_than_cedar_can_count_still_signs_in() {
    // Seconds whose milliseconds are past what an i64 holds.
    let authority = Authority::start(Options { expires_in: Some(9_223_372_036_854_776), ..Options::default() }).await;
    let remote = Remote::default();
    let url = protected(remote.clone(), &authority).await;
    let app = app_with(vec![Step::Reply(tool_use("t1", "trk__search", json!({}))), Step::Reply(text("done"))]).await;
    signed_in_server(&app, &authority, &url).await;
    run(&app, "search").await;
    assert_eq!(remote.calls(), ["search"]);
}

#[tokio::test]
async fn tokens_go_only_to_the_server_they_were_given_for() {
    let authority = Authority::start(Options::default()).await;
    let url = protected(Remote::default(), &authority).await;
    let other = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    signed_in_server(&app, &authority, &url).await;
    let (status, server) = admin(&app, Method::PUT, "/trk", Some(json!({ "label": "Tracker", "url": other }))).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    assert_eq!(
        server["oauth"],
        json!({ "client_id": "cedar-test", "issuer": authority.base, "scope": null, "secret_saved": false, "signed_in": false }),
        "{server}"
    );
}

#[tokio::test]
async fn an_authorization_server_without_pkce_is_not_signed_in_to() {
    let authority = Authority::start(Options { no_pkce: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    assert_eq!(admin(&app, Method::PUT, "/trk", Some(body)).await.0, StatusCode::OK);
    let (status, body) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"]["message"].as_str().unwrap().contains("PKCE"), "{body}");
}

#[tokio::test]
async fn an_authorization_server_at_a_private_address_is_refused_where_private_addresses_are() {
    let secret_key = "ab".repeat(32);
    let app = TestApp::with_env(vec![], &[("CEDAR_ADMIN_KEYS", KEY_B), ("CEDAR_SECRET_KEY", secret_key.as_str())]).await;
    let put = |issuer: &str| json!({ "label": "Tracker", "url": "https://1.1.1.1/mcp", "oauth": { "client_id": "c", "issuer": issuer } });
    for issuer in ["https://10.0.0.5", "https://169.254.169.254", "https://[::1]:8443"] {
        let (status, body) = admin(&app, Method::PUT, "/trk", Some(put(issuer))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{issuer}: {body}");
    }
    let (status, body) = admin(&app, Method::PUT, "/trk", Some(put("https://sso.example.com"))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn a_sign_in_that_comes_back_from_another_authorization_server_is_refused() {
    let authority = Authority::start(Options { iss: true, ..Options::default() }).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;
    let body = json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } });
    assert_eq!(admin(&app, Method::PUT, "/trk", Some(body)).await.0, StatusCode::OK);
    let sign_in = |iss: Option<&str>| {
        let app = &app;
        let authority = &authority;
        let iss = iss.map(str::to_string);
        async move {
            let (_, link) = admin(app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
            let asked = query(&link["url"]);
            let code = authority.approve(&asked);
            let mut back = json!({ "state": asked["state"], "code": code });
            if let Some(iss) = iss {
                back["iss"] = json!(iss);
            }
            admin(app, Method::POST, "/trk/callback", Some(back)).await
        }
    };
    // RFC 9207: the code went to another server than the one asked, or no one says who sent it.
    let (status, body) = sign_in(Some("https://elsewhere.example")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = sign_in(None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(authority.requests().is_empty(), "no code was sent to a token endpoint");
    let (status, body) = sign_in(Some(&authority.base)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["oauth"]["signed_in"], true);
}

#[tokio::test]
async fn an_admin_signs_cedar_in_with_pkce_for_this_server_and_its_tools_then_wait_for_review() {
    let authority = Authority::start(Options::default()).await;
    let url = protected(Remote::default(), &authority).await;
    let app = app_with(vec![]).await;

    // Saved without listing its tools: the server answers only once cedar is signed in.
    let (status, server) = admin(
        &app,
        Method::PUT,
        "/trk",
        Some(json!({ "label": "Tracker", "url": url, "oauth": { "client_id": "cedar-test", "issuer": authority.base } })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{server}");
    assert_eq!(
        server["oauth"],
        json!({ "client_id": "cedar-test", "issuer": authority.base, "scope": null, "secret_saved": false, "signed_in": false }),
        "{server}"
    );

    let (status, body) = admin(&app, Method::POST, "/trk/authorize", Some(json!({ "redirect_uri": REDIRECT }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["url"].as_str().unwrap().starts_with(&format!("{}/authorize?", authority.base)), "{body}");
    let asked = query(&body["url"]);
    assert_eq!(asked["response_type"], "code");
    assert_eq!(asked["client_id"], "cedar-test");
    assert_eq!(asked["redirect_uri"], REDIRECT);
    assert_eq!(asked["code_challenge_method"], "S256");
    assert_eq!(asked["resource"], url, "the token is for this server (RFC 8707)");
    assert_eq!(asked["scope"], "tracker.read", "the scope the server's challenge named");

    let code = authority.approve(&asked);
    let (status, server) =
        admin(&app, Method::POST, "/trk/callback", Some(json!({ "state": asked["state"], "code": code }))).await;
    assert_eq!(status, StatusCode::OK, "{server}");
    assert_eq!(server["oauth"]["signed_in"], true, "{server}");
    assert_eq!(server["counts"]["pending"], 2, "listed once signed in: {server}");
    let requests = authority.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["resource"], url);
    // The token never leaves cedar.
    assert!(!server.to_string().contains("access-1"), "{server}");

    // The link works once.
    let (status, _) =
        admin(&app, Method::POST, "/trk/callback", Some(json!({ "state": asked["state"], "code": code }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
