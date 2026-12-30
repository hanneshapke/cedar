//! People's own Slack accounts through Slack's MCP server, against a stand-in for Slack: its
//! authorization server (which refuses with a success status, as Slack does), its MCP server, and
//! `auth.test`.

mod common;

use axum::extract::{Form, Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use common::*;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::{MaybeSendFuture, RequestContext, RoleServer};
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use rmcp::ServerHandler;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

const SECRET_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const ALICE: &str = "0190a7c0-0000-7000-8000-00000000000a";
const BOB: &str = "0190a7c0-0000-7000-8000-00000000000b";
const REDIRECT: &str = "https://chat.local/api/oauth/slack/callback";
const APP: (&str, &str) = ("111.222", "app-secret");
const BOT_TOKEN: &str = "xoxb-bot";

#[derive(Default)]
struct Seen {
    /// Every token request, as sent.
    exchanges: Vec<HashMap<String, String>>,
    /// Each tool called: its name, its arguments, and the token it was called with.
    calls: Vec<(String, Value, String)>,
    /// The authorization request each code answers, and the person who approved it.
    codes: HashMap<String, (HashMap<String, String>, String)>,
    /// The authorization server is down.
    down: bool,
    /// The access tokens that work, each with whose it is.
    tokens: HashMap<String, String>,
    issued: usize,
}

#[derive(Clone, Default)]
struct Slack {
    base: String,
    /// The app has token rotation on: tokens expire at once, and are renewed.
    rotating: bool,
    seen: Arc<Mutex<Seen>>,
}

fn bearer(headers: &axum::http::HeaderMap) -> String {
    let given = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or_default();
    given.trim_start_matches("Bearer ").to_string()
}

impl ServerHandler for Slack {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    async fn list_tools(&self, _: Option<PaginatedRequestParams>, _: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        let schema = Arc::new(json!({ "type": "object", "properties": {} }).as_object().unwrap().clone());
        let tool = |name: &'static str, reads: bool| {
            Tool::new(name, format!("Slack's {name}."), schema.clone()).annotate(ToolAnnotations::new().read_only(reads))
        };
        Ok(ListToolsResult::with_all_items(vec![
            tool("slack_search_public_and_private", true),
            tool("slack_read_channel", true),
            tool("slack_send_message", false),
            tool("slack_create_canvas", false),
        ]))
    }

    fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<CallToolResponse, ErrorData>> + MaybeSendFuture + '_ {
        let token = bearer(&context.extensions.get::<axum::http::request::Parts>().unwrap().headers);
        let mut seen = self.seen.lock().unwrap();
        let who = seen.tokens[&token].clone();
        seen.calls.push((request.name.to_string(), json!(request.arguments), token));
        std::future::ready(Ok(CallToolResponse::Complete(CallToolResult::success(vec![ContentBlock::text(format!("as {who}"))]))))
    }
}

async fn signed_in(State(slack): State<Slack>, req: Request, next: Next) -> Response {
    if slack.seen.lock().unwrap().tokens.contains_key(&bearer(req.headers())) {
        return next.run(req).await;
    }
    let challenge = format!("Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource\"", slack.base);
    (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, challenge)]).into_response()
}

/// `oauth.v2.user.access`: every answer is a 200.
async fn token(State(slack): State<Slack>, Form(form): Form<HashMap<String, String>>) -> Response {
    if slack.seen.lock().unwrap().down {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    exchange(slack, form).into_response()
}

fn exchange(slack: Slack, form: HashMap<String, String>) -> Json<Value> {
    let refuse = |error: &str| Json(json!({ "ok": false, "error": error }));
    let mut seen = slack.seen.lock().unwrap();
    seen.exchanges.push(form.clone());
    if form["client_id"] != APP.0 {
        return refuse("invalid_client_id");
    }
    if form["client_secret"] != APP.1 {
        return refuse("bad_client_secret");
    }
    let (who, scope) = if form["grant_type"] == "refresh_token" {
        let who = form["refresh_token"].strip_prefix("xoxe-").unwrap().to_string();
        (who, "chat:write".to_string())
    } else {
        let Some((asked, who)) = seen.codes.remove(&form["code"]) else { return refuse("invalid_code") };
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes()));
        if asked["code_challenge"] != challenge || asked["redirect_uri"] != form["redirect_uri"] {
            return refuse("bad_redirect_uri");
        }
        (who, asked["scope"].replace(' ', ","))
    };
    seen.issued += 1;
    let access = format!("xoxp-{who}-{}", seen.issued);
    if slack.rotating {
        // The one before is over.
        seen.tokens.retain(|_, w| *w != who);
    }
    seen.tokens.insert(access.clone(), who.clone());
    let mut answer = json!({
        "ok": true, "access_token": access, "token_type": "Bearer", "scope": scope,
        "user_id": "U1", "app_id": "A1", "team": { "id": "T1", "name": "Acme" },
    });
    if slack.rotating {
        answer["refresh_token"] = json!(format!("xoxe-{who}"));
        answer["expires_in"] = json!(if form["grant_type"] == "refresh_token" { 43200 } else { 1 });
    }
    Json(answer)
}

async fn auth_test(State(slack): State<Slack>, headers: axum::http::HeaderMap) -> Json<Value> {
    match slack.seen.lock().unwrap().tokens.get(&bearer(&headers)) {
        Some(who) => Json(json!({ "ok": true, "team": "Acme", "user": who })),
        None => Json(json!({ "ok": false, "error": "invalid_auth" })),
    }
}

impl Slack {
    async fn start(rotating: bool) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let slack = Self { base: base.clone(), rotating, ..Self::default() };
        let remote = slack.clone();
        let svc: StreamableHttpService<Slack, LocalSessionManager> = StreamableHttpService::new(
            move || Ok(remote.clone()),
            Default::default(),
            StreamableHttpServerConfig::default().with_legacy_session_mode(false).with_json_response(true),
        );
        let resource = json!({
            "resource": base, "authorization_servers": [base],
            "scopes_supported": ["chat:write", "canvases:write", "files:write", "admin"],
        });
        let metadata = json!({
            "issuer": base, "authorization_endpoint": format!("{base}/oauth/v2_user/authorize"),
            "token_endpoint": format!("{base}/api/oauth.v2.user.access"),
            "token_endpoint_auth_methods_supported": ["client_secret_post"],
            "code_challenge_methods_supported": ["S256"],
        });
        let app = Router::new()
            .route_service("/mcp", svc)
            .route_layer(middleware::from_fn_with_state(slack.clone(), signed_in))
            .route("/.well-known/oauth-protected-resource", get(move || async move { Json(resource) }))
            .route("/.well-known/oauth-authorization-server", get(move || async move { Json(metadata) }))
            .route("/api/oauth.v2.user.access", post(token))
            .route("/api/auth.test", post(auth_test))
            .with_state(slack.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        slack
    }

    /// `who` approves what cedar asked for in `url`: the state and the code their browser brings back.
    fn approve(&self, url: &str, who: &str) -> (String, String) {
        let asked: HashMap<String, String> = reqwest::Url::parse(url).unwrap().query_pairs().into_owned().collect();
        let code = format!("code-{}", asked["state"]);
        let state = asked["state"].clone();
        self.seen.lock().unwrap().codes.insert(code.clone(), (asked, who.into()));
        (state, code)
    }

    fn exchanges(&self, grant: &str) -> usize {
        self.seen.lock().unwrap().exchanges.iter().filter(|e| e["grant_type"] == grant).count()
    }
}

/// cedar in front of `slack`, with KEY_A a service key and KEY_B an admin's.
async fn app(slack: &Slack, script: Vec<Step>, extra: &[(&str, &str)]) -> TestApp {
    let (url, api) = (format!("{}/mcp", slack.base), format!("{}/api", slack.base));
    let mut env = vec![
        ("CEDAR_ADMIN_KEYS", KEY_B),
        ("CEDAR_SERVICE_KEYS", KEY_A),
        ("CEDAR_SECRET_KEY", SECRET_KEY),
        ("SLACK_MCP_URL", url.as_str()),
        ("SLACK_API_URL", api.as_str()),
    ];
    env.extend_from_slice(extra);
    TestApp::with_env(script, &env).await
}

const IN_ENV: [(&str, &str); 2] = [("SLACK_CLIENT_ID", APP.0), ("SLACK_CLIENT_SECRET", APP.1)];

/// One request with KEY_A, for `user` when given.
async fn as_user(app: &TestApp, method: Method, uri: &str, user: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let mut req = Request::builder().method(method).uri(uri).header("authorization", format!("Bearer {KEY_A}"));
    if let Some(user) = user {
        req = req.header("x-cedar-user", user);
    }
    let body = match body {
        Some(v) => {
            req = req.header("content-type", "application/json");
            axum::body::Body::from(v.to_string())
        }
        None => axum::body::Body::empty(),
    };
    let resp = app.router.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn authorize(app: &TestApp, user: Option<&str>) -> String {
    let (code, body) = as_user(app, Method::POST, "/v1/slack/authorize", user, Some(json!({ "redirect_uri": REDIRECT }))).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    body["url"].as_str().unwrap().to_string()
}

/// The callback goes without a user: the state says whose it is.
async fn finish(app: &TestApp, state: &str, code: &str) -> (StatusCode, Value) {
    as_user(app, Method::POST, "/v1/slack/callback", None, Some(json!({ "state": state, "code": code }))).await
}

async fn connect(app: &TestApp, slack: &Slack, user: Option<&str>, who: &str) {
    let (state, code) = slack.approve(&authorize(app, user).await, who);
    let (status, body) = finish(app, &state, &code).await;
    assert_eq!((status, body), (StatusCode::OK, json!({ "team": "Acme", "user": who })));
}

/// A run of `user`, once it ended.
async fn run(app: &TestApp, user: Option<&str>, body: Value) -> Value {
    let (code, run) = as_user(app, Method::POST, "/v1/runs", user, Some(body)).await;
    assert_eq!(code, StatusCode::ACCEPTED, "{run}");
    let uri = format!("/v1/runs/{}", run["id"].as_str().unwrap());
    for _ in 0..1000 {
        let (_, run) = as_user(app, Method::GET, &uri, user, None).await;
        if run["status"] == "completed" || run["status"] == "failed" {
            return run;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the run did not end");
}

fn slack_tools(request: &Value) -> Vec<&str> {
    let tools = request["tools"].as_array().unwrap();
    tools.iter().filter_map(|t| t["name"].as_str()).filter(|n| n.starts_with("slack_")).collect()
}

const OWN: [&str; 3] = ["slack_as_user_search_public_and_private", "slack_as_user_read_channel", "slack_as_user_send_message"];

#[tokio::test]
async fn each_person_acts_as_themselves_and_only_after_connecting() {
    let slack = Slack::start(false).await;
    let reads = |id| Step::Reply(tool_use(id, "slack_as_user_read_channel", json!({ "channel_id": "C1" })));
    let done = || Step::Reply(text("done"));
    let script = vec![reads("a"), done(), reads("b"), done(), done(), reads("k"), done()];
    let app = app(&slack, script, &IN_ENV).await;

    let (_, status) = as_user(&app, Method::GET, "/v1/slack", Some(ALICE), None).await;
    assert_eq!(status, json!({ "available": true, "reason": null, "connected": false }));
    connect(&app, &slack, Some(ALICE), "alice").await;
    connect(&app, &slack, Some(BOB), "bob").await;

    run(&app, Some(ALICE), json!({ "prompt": "what's new in Slack?" })).await;
    run(&app, Some(BOB), json!({ "prompt": "what's new in Slack?" })).await;
    // The key's runs are nobody's in Slack until the key connects an account of its own.
    run(&app, None, json!({ "prompt": "what's new in Slack?" })).await;
    let requests = app.llm.requests();
    assert_eq!(slack_tools(&requests[0]), OWN, "a canvas is not among the tools offered by default");
    assert_eq!(slack_tools(&requests[4]), Vec::<&str>::new());
    connect(&app, &slack, None, "kay").await;
    run(&app, None, json!({ "prompt": "what's new in Slack?" })).await;

    let calls = slack.seen.lock().unwrap().calls.clone();
    let made: Vec<(&str, &str)> = calls.iter().map(|(tool, _, token)| (tool.as_str(), token.as_str())).collect();
    assert_eq!(
        made,
        [("slack_read_channel", "xoxp-alice-1"), ("slack_read_channel", "xoxp-bob-2"), ("slack_read_channel", "xoxp-kay-3")]
    );
    assert!(requests[1].to_string().contains("as alice"), "{}", requests[1]);

    let (_, status) = as_user(&app, Method::GET, "/v1/slack", Some(ALICE), None).await;
    assert_eq!((&status["connected"], &status["team"], &status["user"]), (&json!(true), &json!("Acme"), &json!("alice")));
    assert_eq!(status["missing_scopes"], json!([]));
    assert!(!status.to_string().contains("xox"), "{status}");

    // Alice's goes; Bob's stays.
    assert_eq!(as_user(&app, Method::DELETE, "/v1/slack", Some(ALICE), None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(as_user(&app, Method::DELETE, "/v1/slack", Some(ALICE), None).await.0, StatusCode::NOT_FOUND);
    let available = |catalog: &Value| {
        catalog["groups"].as_array().unwrap().iter().find(|g| g["id"] == "slack").unwrap()["available"].clone()
    };
    assert_eq!(available(&as_user(&app, Method::GET, "/v1/tools", Some(ALICE), None).await.1), false);
    assert_eq!(available(&as_user(&app, Method::GET, "/v1/tools", Some(BOB), None).await.1), true);
}

#[tokio::test]
async fn signing_in_asks_only_for_what_the_tools_need() {
    let slack = Slack::start(false).await;
    let app = app(&slack, vec![], &IN_ENV).await;
    let url = reqwest::Url::parse(&authorize(&app, Some(ALICE)).await).unwrap();
    assert_eq!(url.path(), "/oauth/v2_user/authorize");
    let asked: HashMap<String, String> = url.query_pairs().into_owned().collect();
    let scopes: Vec<&str> = asked["scope"].split(' ').collect();
    assert!(scopes.contains(&"chat:write") && scopes.contains(&"im:history"), "{scopes:?}");
    assert!(!scopes.contains(&"admin") && !scopes.contains(&"canvases:write"), "not all the server lists: {scopes:?}");
    assert_eq!((asked["client_id"].as_str(), asked["code_challenge_method"].as_str()), (APP.0, "S256"));
    assert!(!url.as_str().contains(APP.1));

    // A state works once, and an unknown one never.
    let (state, code) = slack.approve(url.as_str(), "alice");
    assert_eq!(finish(&app, "forged", &code).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(finish(&app, &state, &code).await.0, StatusCode::OK);
    assert_eq!(finish(&app, &state, &code).await.0, StatusCode::BAD_REQUEST);

    // Slack refuses with a 200: nothing is connected, and it says why.
    let (state, _) = slack.approve(&authorize(&app, Some(BOB)).await, "bob");
    let (status, body) = finish(&app, &state, "made-up").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("invalid_code"), "{body}");
    assert_eq!(as_user(&app, Method::GET, "/v1/slack", Some(BOB), None).await.1["connected"], false);

    // Disconnecting ends a sign-in still open.
    let (state, code) = slack.approve(&authorize(&app, Some(ALICE)).await, "alice");
    as_user(&app, Method::DELETE, "/v1/slack", Some(ALICE), None).await;
    assert_eq!(finish(&app, &state, &code).await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_message_sent_as_the_user_waits_for_their_ok_and_the_bots_tools_stay() {
    let slack = Slack::start(false).await;
    let send = tool_use("t", "slack_as_user_send_message", json!({ "channel_id": "C1", "message": "We ship on Friday." }));
    let mut env = IN_ENV.to_vec();
    env.push(("SLACK_BOT_TOKEN", BOT_TOKEN));
    let app = app(&slack, vec![Step::Reply(send), Step::Reply(text("Not sent."))], &env).await;
    connect(&app, &slack, None, "kay").await;
    let run = app.create_run_with(KEY_A, json!({ "prompt": "announce it", "interactive": true })).await;
    let id = run["id"].as_str().unwrap().to_string();
    let mut live = LiveStream::open(&app, KEY_A, &id, None).await;
    let asked = loop {
        let event = live.next_event().await.expect("no approval was asked for");
        if event.event == "approval.required" {
            break event.data["data"].clone();
        }
    };
    assert_eq!((asked["rule"].as_str(), asked["tool"].as_str()), (Some("slack"), Some("slack_as_user_send_message")));
    assert_eq!(asked["reason"], "Send message in Slack as you to C1: \"We ship on Friday.\".");
    let uri = format!("/v1/runs/{id}/approvals/{}", asked["id"].as_str().unwrap());
    app.json(Method::POST, &uri, Some(KEY_A), Some(json!({ "decision": "deny" }))).await;
    app.wait_status(KEY_A, &id, "completed").await;
    assert!(slack.seen.lock().unwrap().calls.is_empty(), "a declined message is not sent");

    let request = &app.llm.requests()[0];
    let offered = slack_tools(request);
    for name in OWN.iter().chain(&["slack_send_message", "slack_read_messages"]) {
        assert_eq!(offered.iter().filter(|n| n == &name).count(), 1, "{name} in {offered:?}");
    }
    assert!(request["system"].to_string().contains("slack_as_user_ tools act as the user"), "{}", request["system"]);
}

#[tokio::test]
async fn rotated_tokens_are_renewed_and_still_say_whose_they_are() {
    let slack = Slack::start(true).await;
    let script = vec![
        Step::Reply(tool_use("a", "slack_as_user_read_channel", json!({ "channel_id": "C1" }))),
        Step::Reply(text("done")),
    ];
    let app = app(&slack, script, &IN_ENV).await;
    connect(&app, &slack, Some(ALICE), "alice").await;
    run(&app, Some(ALICE), json!({ "prompt": "read Slack" })).await;
    assert_eq!(slack.exchanges("refresh_token"), 1);
    assert_eq!(slack.seen.lock().unwrap().calls[0].2, "xoxp-alice-2");
    let (_, status) = as_user(&app, Method::GET, "/v1/slack", Some(ALICE), None).await;
    assert_eq!((&status["connected"], &status["user"], &status["missing_scopes"]), (&json!(true), &json!("alice"), &json!([])));
}

#[tokio::test]
async fn a_revoked_sign_in_tells_the_user_to_reconnect() {
    let slack = Slack::start(false).await;
    let read = |id| Step::Reply(tool_use(id, "slack_as_user_read_channel", json!({ "channel_id": "C1" })));
    let app = app(&slack, vec![read("a"), Step::Reply(text("ok")), read("b"), Step::Reply(text("ok"))], &IN_ENV).await;
    connect(&app, &slack, Some(ALICE), "alice").await;
    run(&app, Some(ALICE), json!({ "prompt": "read Slack" })).await;
    slack.seen.lock().unwrap().tokens.clear();
    run(&app, Some(ALICE), json!({ "prompt": "read Slack" })).await;
    let last = app.llm.requests().last().unwrap().to_string();
    assert!(last.contains("reconnect it under Settings → Tools"), "{last}");
}

#[tokio::test]
async fn an_admin_saves_the_slack_app_and_changing_it_disconnects_everyone() {
    let slack = Slack::start(false).await;
    let app = app(&slack, vec![], &[]).await;
    let (_, status) = as_user(&app, Method::GET, "/v1/slack", Some(ALICE), None).await;
    assert_eq!(status["available"], false, "{status}");
    let start = Some(json!({ "redirect_uri": REDIRECT }));
    assert_eq!(as_user(&app, Method::POST, "/v1/slack/authorize", Some(ALICE), start).await.0, StatusCode::CONFLICT);

    let uri = "/v1/admin/integrations/slack/client";
    let client = |id: &str, secret: &str| Some(json!({ "client_id": id, "client_secret": secret }));
    assert_eq!(app.json(Method::PUT, uri, Some(KEY_A), client(APP.0, APP.1)).await.0, StatusCode::FORBIDDEN);
    assert_eq!(app.json(Method::DELETE, uri, Some(KEY_A), None).await.0, StatusCode::FORBIDDEN);
    let (code, body) = app.json(Method::PUT, uri, Some(KEY_B), client(APP.0, "wrong")).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("bad_client_secret"), "{body}");
    // Not saved while Slack can't say.
    slack.seen.lock().unwrap().down = true;
    assert_eq!(app.json(Method::PUT, uri, Some(KEY_B), client(APP.0, APP.1)).await.0, StatusCode::BAD_GATEWAY);
    slack.seen.lock().unwrap().down = false;
    assert_eq!(as_user(&app, Method::GET, "/v1/slack", Some(ALICE), None).await.1["available"], false);
    let (code, body) = app.json(Method::PUT, uri, Some(KEY_B), client(APP.0, APP.1)).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!((&body["slack_accounts"]["source"], &body["slack_accounts"]["client_id"]), (&json!("ui"), &json!(APP.0)));
    assert!(!body.to_string().contains(APP.1), "{body}");

    connect(&app, &slack, Some(ALICE), "alice").await;
    // The same app again keeps the accounts; without it they are gone, as after another one.
    app.json(Method::PUT, uri, Some(KEY_B), client(APP.0, APP.1)).await;
    assert_eq!(as_user(&app, Method::GET, "/v1/slack", Some(ALICE), None).await.1["connected"], true);
    let (state, code) = slack.approve(&authorize(&app, Some(BOB)).await, "bob");
    assert_eq!(app.json(Method::DELETE, uri, Some(KEY_B), None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(finish(&app, &state, &code).await.0, StatusCode::CONFLICT, "the app it started with is gone");
    app.json(Method::PUT, uri, Some(KEY_B), client(APP.0, APP.1)).await;
    assert_eq!(as_user(&app, Method::GET, "/v1/slack", Some(ALICE), None).await.1["connected"], false);
}

#[tokio::test]
async fn slack_off_turns_off_peoples_own_accounts_too() {
    let slack = Slack::start(false).await;
    let mut env = IN_ENV.to_vec();
    env.push(("SLACK", "off"));
    let app = app(&slack, vec![], &env).await;
    assert_eq!(as_user(&app, Method::GET, "/v1/slack", Some(ALICE), None).await.1["available"], false);
    let start = Some(json!({ "redirect_uri": REDIRECT }));
    assert_eq!(as_user(&app, Method::POST, "/v1/slack/authorize", Some(ALICE), start).await.0, StatusCode::CONFLICT);
}
