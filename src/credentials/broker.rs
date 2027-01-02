//! Requests made with a saved credential: cedar adds the key and sends the request, so neither
//! the model nor code in the sandbox ever holds it.
//!
//! Two ways in, one way out:
//!
//! * the `api_request` tool, for the model ([`crate::tools::credentials`]);
//! * the broker's own listener (`CREDENTIAL_BROKER_ADDR`), for code in a sandbox, which is given
//!   a token for the length of its run and asks
//!   `$CEDAR_BROKER_URL/<credential>/<path>` with `Authorization: Bearer $CEDAR_BROKER_TOKEN`.
//!   It only serves credentials that need no question (`approval: never`) or that their owner
//!   always allowed, since nobody can be asked from there.
//!
//! Either way the request goes only to a host the credential names, over https, to a public
//! address, and redirects are not followed (they come back as they are): a key never follows a
//! page or an API somewhere else. Where the answer repeats the key, it is taken out.

use super::{Credentials, Inject, Refused, Use, UseRequest};
use anyhow::Result;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router;
use base64::Engine;
use cedar_vault::zeroize::Zeroizing;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// The most of an answer that is read.
pub const MAX_RESPONSE: usize = 8 * 1024 * 1024;
/// The most of a request's body that is sent.
pub const MAX_REQUEST: usize = 8 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(60);
/// The grantee a standing "always allow" is remembered under for requests.
pub const TOOL: &str = "api_request";

/// A request to make with a credential.
pub struct Outgoing {
    pub method: String,
    /// The whole address, https.
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

/// What came back.
pub struct Answer {
    pub status: u16,
    pub content_type: String,
    /// `Location`, when the answer is a redirect (which is not followed).
    pub location: Option<String>,
    pub body: Vec<u8>,
    /// The answer was longer than [`MAX_RESPONSE`] and was cut.
    pub truncated: bool,
}

/// Headers a caller may not set: they are the connection's, or would carry the key elsewhere.
const NOT_FORWARDED: &[&str] = &[
    "host", "connection", "content-length", "transfer-encoding", "te", "trailer", "upgrade", "keep-alive", "proxy-authorization",
    "proxy-connection", "x-cedar-host", "accept-encoding",
];

struct RunToken {
    owner: String,
    run_id: Uuid,
}

/// Makes the requests, and knows the tokens of the runs that may ask it from a sandbox.
pub struct Broker {
    credentials: Credentials,
    http: Mutex<reqwest::Client>,
    /// Reach private addresses too (`WEB_FETCH_ALLOW_PRIVATE`, for development).
    allow_private: bool,
    /// By the SHA-256 of the token, so a dump of memory holds none.
    tokens: Mutex<HashMap<[u8; 32], RunToken>>,
    /// What sandboxes are told to ask: `CREDENTIAL_BROKER_URL`. `None`: no listener.
    url: Option<String>,
}

fn client(resolve: &[(String, SocketAddr)]) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(TIMEOUT).user_agent("cedar");
    for (host, addr) in resolve {
        builder = builder.resolve(host, *addr);
    }
    Ok(builder.build()?)
}

impl Broker {
    pub fn new(credentials: Credentials, allow_private: bool, url: Option<String>) -> Result<Self> {
        Ok(Self { credentials, http: Mutex::new(client(&[])?), allow_private, tokens: Mutex::default(), url })
    }

    /// For tests: reach `host` at `addr`, whatever DNS says.
    #[doc(hidden)]
    pub fn resolve_for_tests(&self, host: &str, addr: SocketAddr) {
        *self.http.lock().unwrap() = client(&[(host.to_string(), addr)]).expect("an HTTP client");
    }

    /// Where code in a sandbox asks, and with what: the variables its commands get. Empty when
    /// the broker has no listener.
    pub fn env_for(&self, owner: &str, run_id: Uuid) -> Vec<(String, String)> {
        let Some(url) = &self.url else { return Vec::new() };
        let mut bytes = Zeroizing::new([0u8; 32]);
        use chacha20poly1305::aead::rand_core::RngCore;
        chacha20poly1305::aead::OsRng.fill_bytes(bytes.as_mut());
        let token = format!("cbt_{}", hex::encode(bytes.as_ref()));
        let mut tokens = self.tokens.lock().unwrap();
        tokens.retain(|_, t| t.run_id != run_id);
        tokens.insert(Sha256::digest(token.as_bytes()).into(), RunToken { owner: owner.to_string(), run_id });
        vec![("CEDAR_BROKER_URL".into(), url.clone()), ("CEDAR_BROKER_TOKEN".into(), token)]
    }

    /// The run is over: its token opens nothing any more.
    pub fn forget_run(&self, run_id: Uuid) {
        self.tokens.lock().unwrap().retain(|_, t| t.run_id != run_id);
    }

    fn token_owner(&self, token: &str) -> Option<(String, Uuid)> {
        let digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        self.tokens.lock().unwrap().get(&digest).map(|t| (t.owner.clone(), t.run_id))
    }

    /// Make `request` with the credential `reference` names, for `owner`. The caller has asked
    /// the user where the credential's policy says to.
    pub async fn send(&self, owner: &str, reference: &str, tool: &str, run_id: Option<Uuid>, request: Outgoing) -> Result<Answer, Refused> {
        let method = reqwest::Method::from_bytes(request.method.trim().to_ascii_uppercase().as_bytes())
            .ok()
            .filter(|m| ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"].contains(&m.as_str()))
            .ok_or_else(|| Refused("method is one of GET, POST, PUT, PATCH, DELETE, HEAD".into()))?;
        let mut url = reqwest::Url::parse(request.url.trim()).map_err(|_| Refused(format!("{:?} is not an address", request.url)))?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Refused("the address may not carry a user name or password".into()));
        }
        if request.body.as_ref().is_some_and(|b| b.len() > MAX_REQUEST) {
            return Err(Refused(format!("the body is larger than {MAX_REQUEST} bytes")));
        }
        // The policy first (its host, over https), which also writes the log; then that the
        // host is a public one, so a credential's host can't be made to point inside.
        let used = self.credentials.use_field(owner, reference, UseRequest { how: Use::Request, tool, url: Some(url.as_str()), run_id }).await?;
        let overridden = self.credentials.resolves_for_tests(url.host_str().unwrap_or_default());
        if !overridden {
            crate::tools::check_public(url.as_str(), self.allow_private).await.map_err(|e| Refused(format!("{e}")))?;
        }
        let inject = used.credential.policy.inject.clone().unwrap_or_default();
        let mut headers = reqwest::header::HeaderMap::new();
        for (name, value) in &request.headers {
            let lower = name.trim().to_ascii_lowercase();
            let injected = matches!(&inject, Inject::Header { name: n, .. } if n.eq_ignore_ascii_case(&lower)) || (matches!(inject, Inject::Basic) && lower == "authorization");
            if NOT_FORWARDED.contains(&lower.as_str()) || injected {
                continue;
            }
            let (Ok(name), Ok(value)) = (reqwest::header::HeaderName::from_bytes(lower.as_bytes()), reqwest::header::HeaderValue::from_str(value)) else {
                return Err(Refused(format!("the header {name:?} is malformed")));
            };
            headers.append(name, value);
        }
        let secret = |text: String| {
            let mut value = reqwest::header::HeaderValue::from_str(&text).map_err(|_| Refused("the saved credential can't be sent as a header: it has characters a header may not hold".into()))?;
            value.set_sensitive(true);
            Ok::<_, Refused>(value)
        };
        match &inject {
            Inject::Header { name, prefix } => {
                let name = reqwest::header::HeaderName::from_bytes(name.to_ascii_lowercase().as_bytes()).map_err(|_| Refused("the credential's header name is malformed".into()))?;
                headers.insert(name, secret(format!("{prefix}{}", used.value.as_str()))?);
            }
            Inject::Basic => {
                let user = used.credential.meta.get("username").and_then(|v| v.as_str()).unwrap_or_default();
                let pair = Zeroizing::new(format!("{user}:{}", used.value.as_str()));
                headers.insert(reqwest::header::AUTHORIZATION, secret(format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(pair.as_bytes())))?);
            }
            Inject::Query { name } => {
                let kept: Vec<(String, String)> = url.query_pairs().filter(|(k, _)| k != name).map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
                url.query_pairs_mut().clear().extend_pairs(kept).append_pair(name, used.value.as_str());
            }
        }
        // What is shown of the address never has the key in it.
        let shown = match &inject {
            Inject::Query { name } => {
                let mut shown = url.clone();
                let pairs: Vec<(String, String)> = url.query_pairs().map(|(k, v)| (k.to_string(), if k == *name { "[saved credential]".to_string() } else { v.into_owned() })).collect();
                shown.query_pairs_mut().clear().extend_pairs(pairs);
                shown.to_string()
            }
            _ => url.to_string(),
        };
        let http = self.http.lock().unwrap().clone();
        let mut builder = http.request(method.clone(), url).headers(headers);
        if let Some(body) = request.body {
            builder = builder.body(body);
        }
        let started = Instant::now();
        let scrub = |text: &str| text.replace(used.value.as_str(), super::SCRUBBED);
        let response = match builder.send().await {
            Ok(response) => response,
            Err(e) => {
                let why = scrub(&format!("{}", e.without_url()));
                cedar_egress::record("Saved credential", method.as_str(), &shown, None, Err(&why), started.elapsed());
                return Err(Refused(format!("the request failed: {why}")));
            }
        };
        let status = response.status().as_u16();
        let header = |name: reqwest::header::HeaderName| response.headers().get(name).and_then(|v| v.to_str().ok()).map(scrub);
        let content_type = header(reqwest::header::CONTENT_TYPE).unwrap_or_default();
        let location = header(reqwest::header::LOCATION);
        let mut body = Vec::new();
        let mut truncated = false;
        let mut response = response;
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    let room = MAX_RESPONSE - body.len();
                    if chunk.len() > room {
                        body.extend_from_slice(&chunk[..room]);
                        truncated = true;
                        break;
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(e) => return Err(Refused(format!("the answer broke off: {}", scrub(&format!("{}", e.without_url()))))),
            }
        }
        // An answer that repeats the key (an echo, a debug page) goes back without it.
        if used.value.len() >= 6 {
            if let Ok(text) = std::str::from_utf8(&body) {
                if text.contains(used.value.as_str()) {
                    body = scrub(text).into_bytes();
                }
            }
        }
        cedar_egress::record("Saved credential", method.as_str(), &shown, None, Ok(Some(&format!("HTTP {status}, {} bytes", body.len()))), started.elapsed());
        Ok(Answer { status, content_type, location, body, truncated })
    }
}

/// The broker's own routes, for the listener sandboxes reach: nothing else of cedar is on it.
pub fn routes(broker: Arc<Broker>) -> Router {
    Router::new()
        .route("/{credential}", any(handle_root))
        .route("/{credential}/{*path}", any(handle))
        .fallback(|| async { (StatusCode::NOT_FOUND, "ask /<credential>/<path>\n") })
        .layer(axum::extract::DefaultBodyLimit::max(MAX_REQUEST))
        .with_state(broker)
}

async fn handle_root(state: State<Arc<Broker>>, Path(credential): Path<String>, method: Method, uri: axum::http::Uri, headers: HeaderMap, body: Bytes) -> Response {
    handle(state, Path((credential, String::new())), method, uri, headers, body).await
}

async fn handle(
    State(broker): State<Arc<Broker>>,
    Path((credential, path)): Path<(String, String)>,
    method: Method,
    uri: axum::http::Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let refuse = |status: StatusCode, why: String| (status, format!("{why}\n")).into_response();
    let token = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim);
    let Some((owner, run_id)) = token.and_then(|t| broker.token_owner(t)) else {
        return refuse(StatusCode::UNAUTHORIZED, "send Authorization: Bearer $CEDAR_BROKER_TOKEN (the token of a run that is still going)".into());
    };
    // Nobody can be asked from here: only what needs no question, or was always allowed.
    let (saved, _) = match broker.credentials.resolve(&owner, &credential, Use::Request).await {
        Ok(found) => found,
        Err(e) => return refuse(StatusCode::NOT_FOUND, e.0),
    };
    match broker.credentials.standing(&owner, &saved, TOOL).await {
        Ok(true) => {}
        Ok(false) => {
            return refuse(
                StatusCode::FORBIDDEN,
                format!("the saved credential {:?} asks its owner before it is used, which can't be done from here; make the request with the api_request tool instead", saved.name),
            )
        }
        Err(e) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
    // The host is the credential's first unless the caller names another of its hosts.
    let host = headers
        .get("x-cedar-host")
        .and_then(|v| v.to_str().ok())
        .map(|h| h.trim().to_ascii_lowercase())
        .or_else(|| saved.policy.hosts.first().cloned());
    let Some(host) = host.filter(|h| !h.is_empty() && !h.contains(['/', '@', '?', '#', ' '])) else {
        return refuse(StatusCode::BAD_REQUEST, format!("the saved credential {:?} names no host", saved.name));
    };
    let query = uri.query().map(|q| format!("?{q}")).unwrap_or_default();
    // Always https, but for a host a test stands in for.
    let scheme = if broker.credentials.resolves_for_tests(host.split(':').next().unwrap_or_default()) { "http" } else { "https" };
    let url = format!("{scheme}://{host}/{path}{query}");
    let forwarded: Vec<(String, String)> = headers
        .iter()
        // The token is for cedar, not for the API.
        .filter(|(name, _)| *name != axum::http::header::AUTHORIZATION)
        .filter_map(|(name, value)| value.to_str().ok().map(|v| (name.to_string(), v.to_string())))
        .collect();
    let outgoing = Outgoing { method: method.to_string(), url, headers: forwarded, body: (!body.is_empty()).then(|| body.to_vec()) };
    match broker.send(&owner, &credential, TOOL, Some(run_id), outgoing).await {
        Ok(answer) => {
            let mut response = Response::builder().status(StatusCode::from_u16(answer.status).unwrap_or(StatusCode::BAD_GATEWAY));
            if !answer.content_type.is_empty() {
                response = response.header(axum::http::header::CONTENT_TYPE, answer.content_type);
            }
            if let Some(location) = answer.location {
                response = response.header(axum::http::header::LOCATION, location);
            }
            response.body(axum::body::Body::from(answer.body)).unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
        }
        Err(e) => refuse(StatusCode::FORBIDDEN, e.0),
    }
}
