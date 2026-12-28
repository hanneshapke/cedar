//! cedar's own HTTP client as the transport rmcp speaks MCP over. rmcp's own backend would bring a
//! second reqwest and TLS stack; this one also adds a connection's credentials to each of its
//! requests, so a token can be renewed without reconnecting, and bounds what a server may send.

use super::oauth::challenge_params;
use super::{Prepared, CONNECT_TIMEOUT, MAX_RESPONSE_BYTES};
use anyhow::Context;
use arc_swap::ArcSwap;
use futures_util::{stream::BoxStream, StreamExt};
use reqwest::header::{HeaderName, HeaderValue, ACCEPT, CONTENT_TYPE, RETRY_AFTER, WWW_AUTHENTICATE};
use reqwest::StatusCode;
use rmcp::model::{ClientJsonRpcMessage, ClientRequest, ErrorData, ServerJsonRpcMessage};
use rmcp::transport::streamable_http_client::{
    AuthRequiredError, HttpStatusError, InsufficientScopeError, SseError, StreamableHttpClient,
    StreamableHttpError, StreamableHttpPostResponse,
};
use sse_stream::{Sse, SseStream};
use std::{borrow::Cow, collections::HashMap, sync::Arc};

/// The HTTP client for the MCP servers an admin adds: no redirects (a server can't send cedar's
/// credentials elsewhere), no proxy, and, unless `allow_private`, only public addresses at
/// connection time.
pub fn mcp_http_client(allow_private: bool) -> anyhow::Result<reqwest::Client> {
    let mut b = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy();
    if !allow_private {
        b = b.dns_resolver(Arc::new(crate::tools::fetch::PublicOnly));
    }
    b.build().context("building the MCP HTTP client")
}

/// A reqwest client and the credentials the requests of one connection carry. They are the
/// connection's own: the refusal of another request's token leaves them as they are.
#[derive(Clone)]
pub struct CedarHttp {
    http: reqwest::Client,
    /// Shared with the copies rmcp makes of this.
    credentials: Arc<ArcSwap<Prepared>>,
}

impl CedarHttp {
    pub fn new(http: reqwest::Client, credentials: Prepared) -> Self {
        Self { http, credentials: Arc::new(ArcSwap::from_pointee(credentials)) }
    }

    /// Send `prepared` with the connection's requests from now on, unless what they carry was
    /// made ready after it. `false`, changing nothing, when one has a token and the other none:
    /// a listing under way would go on as somebody else, and a server that answers anyone would
    /// leave tools out of the rest.
    pub fn carry(&self, prepared: &Prepared) -> bool {
        let carried = self.credentials.load();
        if carried.token().is_some() != prepared.token().is_some() {
            return false;
        }
        if carried.at() < prepared.at() {
            self.credentials.store(Arc::new(prepared.clone()));
        }
        true
    }
}

/// Why a request of [`CedarHttp`] failed.
#[derive(Debug, thiserror::Error)]
pub enum CedarHttpError {
    #[error("{}", crate::mcp::without_url_ref(.0))]
    Http(reqwest::Error),
    #[error("the server's answer is larger than {} MiB", MAX_RESPONSE_BYTES / (1024 * 1024))]
    TooLarge,
}

impl CedarHttpError {
    /// Whether the request certainly did not reach the server.
    pub fn not_sent(&self) -> bool {
        match self {
            CedarHttpError::Http(e) => e.is_connect() || e.is_builder(),
            CedarHttpError::TooLarge => false,
        }
    }
}

type HttpResult<T> = Result<T, StreamableHttpError<CedarHttpError>>;

fn http_err(e: reqwest::Error) -> StreamableHttpError<CedarHttpError> {
    StreamableHttpError::Client(CedarHttpError::Http(e))
}

impl CedarHttp {
    async fn request(
        &self,
        mut rb: reqwest::RequestBuilder,
        session_id: Option<&str>,
        custom: HashMap<HeaderName, HeaderValue>,
    ) -> HttpResult<reqwest::Response> {
        for (k, v) in self.credentials.load().headers() {
            rb = rb.header(k, v);
        }
        if let Some(sid) = session_id {
            rb = rb.header("mcp-session-id", sid);
        }
        // rmcp's own headers: MCP-Protocol-Version, and on 2026-07-28 Mcp-Method, Mcp-Name and
        // Mcp-Param-*.
        for (k, v) in custom {
            rb = rb.header(k, v);
        }
        rb.send().await.map_err(http_err)
    }
}

/// The body, refused once it passes `MAX_RESPONSE_BYTES`.
async fn bounded_body(resp: reqwest::Response) -> HttpResult<Vec<u8>> {
    let mut out = Vec::new();
    let mut s = resp.bytes_stream();
    while let Some(chunk) = s.next().await {
        let chunk = chunk.map_err(http_err)?;
        if out.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err(StreamableHttpError::Client(CedarHttpError::TooLarge));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// rmcp refuses a whole `tools/list` answer when one tool's `inputSchema` is missing or not an
/// object, so one broken tool would hide all the others. Such a tool is given the schema of a tool
/// without arguments, which the admin sees when reviewing it; an `outputSchema` that is not an
/// object is dropped. `None` when there was nothing to repair.
fn repair_tool_list(body: &[u8]) -> Option<Vec<u8>> {
    let mut v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let tools = v.get_mut("result")?.get_mut("tools")?.as_array_mut()?;
    let mut changed = false;
    for t in tools.iter_mut().filter_map(serde_json::Value::as_object_mut) {
        if !t.get("inputSchema").is_some_and(serde_json::Value::is_object) {
            t.insert("inputSchema".into(), serde_json::json!({ "type": "object" }));
            changed = true;
        }
        if t.get("outputSchema").is_some_and(|s| !s.is_object()) {
            t.remove("outputSchema");
            changed = true;
        }
    }
    changed.then(|| serde_json::to_vec(&v).ok()).flatten()
}

/// An event stream that ends with an error once one event passes `MAX_RESPONSE_BYTES`. Each event
/// is bounded, not the stream: the GET stream of a session may stay open for hours.
fn bounded_sse(resp: reqwest::Response) -> BoxStream<'static, Result<Sse, SseError>> {
    // Bytes of the event under way, and whether the last byte seen ended a line.
    let mut pending = 0usize;
    let mut at_line_end = false;
    let bytes = resp.bytes_stream().map(move |chunk| {
        let chunk = chunk.map_err(std::io::Error::other)?;
        let too_large = || std::io::Error::other("response too large");
        // Where in this chunk the event under way began.
        let mut start = 0;
        for (i, &b) in chunk.iter().enumerate() {
            match b {
                b'\n' if at_line_end => {
                    // A blank line: the event ends here.
                    if pending + (i + 1 - start) > MAX_RESPONSE_BYTES {
                        // Surfaces as a broken stream: `Lost` for a tools/call.
                        return Err(too_large());
                    }
                    pending = 0;
                    start = i + 1;
                }
                b'\n' => at_line_end = true,
                b'\r' => {}
                _ => at_line_end = false,
            }
        }
        pending += chunk.len() - start;
        if pending > MAX_RESPONSE_BYTES {
            return Err(too_large());
        }
        Ok(chunk)
    });
    SseStream::from_bytes_stream(bytes)
        .map(|event| {
            event.map(|mut sse| {
                if let Some(fixed) = sse.data.as_deref().and_then(|d| repair_tool_list(d.as_bytes())) {
                    sse.data = String::from_utf8(fixed).ok();
                }
                sse
            })
        })
        .boxed()
}

impl StreamableHttpClient for CedarHttp {
    type Error = CedarHttpError;

    async fn post_message(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        // Unused: the connection's credentials are in `CedarHttp`.
        _auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> HttpResult<StreamableHttpPostResponse> {
        let rb = self
            .http
            .post(uri.as_ref())
            .header(ACCEPT, "application/json, text/event-stream")
            .json(&message);
        let resp = self.request(rb, session_id.as_deref(), custom_headers).await?;
        let status = resp.status();
        // 1. Credentials refused, with or without WWW-Authenticate (Google's servers send none),
        // or taken without the scope this request needs (RFC 6750 §3.1).
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            let challenge = resp
                .headers()
                .get(WWW_AUTHENTICATE)
                .and_then(|h| h.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            let params = challenge_params(&challenge);
            if params.get("error").is_some_and(|e| e == "insufficient_scope") {
                let scope = params.get("scope").cloned();
                return Err(StreamableHttpError::InsufficientScope(InsufficientScopeError::new(challenge, scope)));
            }
            return Err(StreamableHttpError::AuthRequired(AuthRequiredError::new(challenge)));
        }
        // 2. Notifications and responses are accepted without a body.
        if status == StatusCode::ACCEPTED || status == StatusCode::NO_CONTENT {
            return Ok(StreamableHttpPostResponse::Accepted);
        }
        // 3. A session the server forgot.
        if status == StatusCode::NOT_FOUND && session_id.is_some() {
            return Err(StreamableHttpError::SessionExpired);
        }
        let new_sid = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let content_type = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.split(';').next().unwrap_or("").trim().to_ascii_lowercase());
        if !status.is_success() {
            let retry_after = resp
                .headers()
                .get(RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let body = String::from_utf8_lossy(&bounded_body(resp).await?).into_owned();
            // 4. A 2025 server refusing `server/discover` without a session: answered as a
            //    JSON-RPC error to that request, so rmcp falls back to `initialize`. This mirrors
            //    rmcp's private `legacy_discover_response` (streamable_http_client.rs in 3.12.1);
            //    check it again on every rmcp upgrade.
            if let ClientJsonRpcMessage::Request(req) = &message {
                if matches!(req.request, ClientRequest::DiscoverRequest(_))
                    && session_id.is_none()
                    && status.is_client_error()
                {
                    let err = match serde_json::from_str::<ServerJsonRpcMessage>(&body) {
                        Ok(ServerJsonRpcMessage::Error(e)) => e.error,
                        _ => ErrorData::invalid_request(
                            format!(
                                "server/discover rejected with HTTP {status}: {}",
                                crate::mcp::cut(&body)
                            ),
                            None,
                        ),
                    };
                    return Ok(StreamableHttpPostResponse::Json(
                        ServerJsonRpcMessage::error(err, Some(req.id.clone())),
                        None,
                    ));
                }
            }
            // 5. A JSON-RPC error carried by an HTTP error.
            if let Ok(m @ ServerJsonRpcMessage::Error(_)) =
                serde_json::from_str::<ServerJsonRpcMessage>(&body)
            {
                return Ok(StreamableHttpPostResponse::Json(m, new_sid));
            }
            // 6. Anything else.
            if status.as_u16() == 429 || status.is_server_error() {
                return Err(HttpStatusError::new(status.as_u16(), retry_after).into());
            }
            return Err(StreamableHttpError::UnexpectedServerResponse(Cow::Owned(format!(
                "HTTP {status}: {}",
                crate::mcp::cut(&body)
            ))));
        }
        match content_type.as_deref() {
            Some("text/event-stream") => {
                Ok(StreamableHttpPostResponse::Sse(bounded_sse(resp), new_sid))
            }
            Some("application/json") => {
                let mut bytes = bounded_body(resp).await?;
                if let Some(fixed) = repair_tool_list(&bytes) {
                    bytes = fixed;
                }
                let msg: ServerJsonRpcMessage = serde_json::from_slice(&bytes)?;
                Ok(StreamableHttpPostResponse::Json(msg, new_sid))
            }
            _ if !matches!(message, ClientJsonRpcMessage::Request(_)) => {
                Ok(StreamableHttpPostResponse::Accepted)
            }
            other => Err(StreamableHttpError::UnexpectedContentType(other.map(str::to_owned))),
        }
    }

    async fn delete_session(
        &self,
        uri: Arc<str>,
        session_id: Arc<str>,
        _auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> HttpResult<()> {
        let resp = self
            .request(self.http.delete(uri.as_ref()), Some(&session_id), custom_headers)
            .await?;
        if resp.status() == StatusCode::METHOD_NOT_ALLOWED {
            return Ok(());
        }
        resp.error_for_status().map_err(http_err)?;
        Ok(())
    }

    async fn get_stream(
        &self,
        uri: Arc<str>,
        session_id: Option<Arc<str>>,
        last_event_id: Option<String>,
        _auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> HttpResult<BoxStream<'static, Result<Sse, SseError>>> {
        let mut rb = self.http.get(uri.as_ref()).header(ACCEPT, "text/event-stream");
        if let Some(id) = last_event_id {
            rb = rb.header("last-event-id", id);
        }
        let resp = self.request(rb, session_id.as_deref(), custom_headers).await?;
        match resp.status() {
            StatusCode::METHOD_NOT_ALLOWED => Err(StreamableHttpError::ServerDoesNotSupportSse),
            StatusCode::NOT_FOUND if session_id.is_some() => Err(StreamableHttpError::SessionExpired),
            _ => Ok(bounded_sse(resp.error_for_status().map_err(http_err)?)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, StatusCode as AxumStatus};
    use reqwest::header::AUTHORIZATION;
    use serde_json::json;

    /// A server that answers every POST with `status` and `body`, and no other header.
    async fn serve(status: AxumStatus, body: &'static str) -> Arc<str> {
        let app = axum::Router::new().route("/mcp", axum::routing::post(move || async move { (status, body) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        url.into()
    }

    fn client() -> CedarHttp {
        CedarHttp::new(reqwest::Client::new(), Prepared::new(Vec::new(), None).unwrap())
    }

    fn request(method: &str) -> ClientJsonRpcMessage {
        serde_json::from_value(json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": {} })).unwrap()
    }

    #[tokio::test]
    async fn a_connection_carries_the_last_token_made_ready_and_stays_who_it_is() {
        // A server that answers with the credentials it was sent.
        let echo = |headers: HeaderMap| async move {
            headers.get(AUTHORIZATION).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default()
        };
        let app = axum::Router::new().route("/mcp", axum::routing::post(echo));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let sent = async |http: &CedarHttp| {
            http.request(http.http.post(&url), None, HashMap::new()).await.unwrap().text().await.unwrap()
        };
        let ready = |token: Option<&str>| Prepared::new(Vec::new(), token.map(Into::into)).unwrap();
        let nobody = ready(None);
        let first = ready(Some("access-1"));
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let renewed = ready(Some("access-2"));

        let http = CedarHttp::new(reqwest::Client::new(), first.clone());
        assert_eq!(sent(&http).await, "Bearer access-1");
        assert!(http.carry(&renewed));
        assert_eq!(sent(&http).await, "Bearer access-2");
        // A request made ready before the renewal comes to the connection after it.
        assert!(http.carry(&first));
        assert_eq!(sent(&http).await, "Bearer access-2");
        // A connection opened with a token never goes on without one, nor the other way round.
        assert!(!http.carry(&ready(None)));
        assert_eq!(sent(&http).await, "Bearer access-2");
        let http = CedarHttp::new(reqwest::Client::new(), nobody);
        assert!(!http.carry(&renewed));
        assert_eq!(sent(&http).await, "");
    }

    #[tokio::test]
    async fn bounded_body_stops_at_the_limit() {
        let big = reqwest::Response::from(axum::http::Response::new(vec![0u8; MAX_RESPONSE_BYTES + 1]));
        assert!(matches!(
            bounded_body(big).await,
            Err(StreamableHttpError::Client(CedarHttpError::TooLarge))
        ));
        let small = reqwest::Response::from(axum::http::Response::new(vec![0u8; 10]));
        assert_eq!(bounded_body(small).await.unwrap().len(), 10);
    }

    #[tokio::test]
    async fn bounded_sse_bounds_each_event_not_the_stream() {
        let event = |n: usize| format!("data: {}\n\n", "x".repeat(n));
        let half = MAX_RESPONSE_BYTES / 2;
        let two = reqwest::Response::from(axum::http::Response::new(format!("{}{}", event(half), event(half))));
        let got: Vec<_> = bounded_sse(two).collect().await;
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(Result::is_ok));
        let big = reqwest::Response::from(axum::http::Response::new(event(MAX_RESPONSE_BYTES + 1)));
        let got: Vec<_> = bounded_sse(big).collect().await;
        assert!(got.iter().any(Result::is_err));
    }

    #[tokio::test]
    async fn one_tool_without_a_schema_does_not_hide_the_others() {
        let list = json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [
            { "name": "ok", "inputSchema": { "type": "object" } },
            { "name": "none" },
            { "name": "null", "inputSchema": null, "outputSchema": "text" },
        ] } })
        .to_string();
        let as_json = axum::Router::new().route(
            "/mcp",
            axum::routing::post(move || async move { ([(CONTENT_TYPE, "application/json")], list) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url: Arc<str> = format!("http://{}/mcp", listener.local_addr().unwrap()).into();
        tokio::spawn(async move { axum::serve(listener, as_json).await.unwrap() });
        let answer = client().post_message(url, request("tools/list"), None, None, HashMap::new()).await.unwrap();
        let StreamableHttpPostResponse::Json(ServerJsonRpcMessage::Response(r), _) = answer else {
            panic!("not a response");
        };
        let rmcp::model::ServerResult::ListToolsResult(list) = r.result else {
            panic!("not a tool list: {:?}", r.result);
        };
        let names: Vec<_> = list.tools.iter().map(|t| t.name.as_ref()).collect();
        assert_eq!(names, ["ok", "none", "null"]);
        assert!(list.tools.iter().all(|t| t.output_schema.is_none()));
        // The same answer sent as an event.
        let sse = format!("data: {}\n\n", json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [{ "name": "none" }] } }));
        let got: Vec<_> = bounded_sse(reqwest::Response::from(axum::http::Response::new(sse))).collect().await;
        let data = got[0].as_ref().unwrap().data.clone().unwrap();
        assert!(data.contains("inputSchema"), "{data}");
        // Nothing to repair, nothing rewritten.
        assert!(repair_tool_list(br#"{"result":{"tools":[{"name":"a","inputSchema":{}}]}}"#).is_none());
        assert!(repair_tool_list(br#"{"result":{"content":[]}}"#).is_none());
    }

    #[tokio::test]
    async fn discover_4xx_becomes_a_correlated_error() {
        let url = serve(AxumStatus::BAD_REQUEST, "expect initialize").await;
        let answer = client()
            .post_message(url, request("server/discover"), None, None, HashMap::new())
            .await
            .unwrap();
        let StreamableHttpPostResponse::Json(ServerJsonRpcMessage::Error(e), None) = answer else {
            panic!("not a JSON-RPC error");
        };
        assert_eq!(serde_json::to_value(&e.id).unwrap(), json!(1));
        assert!(e.error.message.contains("HTTP 400"), "{}", e.error.message);
        assert!(e.error.message.contains("expect initialize"), "{}", e.error.message);
    }

    #[tokio::test]
    async fn a_4xx_to_another_request_stays_an_error() {
        let url = serve(AxumStatus::BAD_REQUEST, "no").await;
        let answer = client().post_message(url, request("tools/list"), None, None, HashMap::new()).await;
        assert!(matches!(answer, Err(StreamableHttpError::UnexpectedServerResponse(_))));
    }

    #[tokio::test]
    async fn status_401_without_www_authenticate_is_auth_required() {
        for status in [AxumStatus::UNAUTHORIZED, AxumStatus::FORBIDDEN] {
            let url = serve(status, "").await;
            let answer = client().post_message(url, request("tools/list"), None, None, HashMap::new()).await;
            assert!(matches!(answer, Err(StreamableHttpError::AuthRequired(_))), "{status}");
        }
    }

    #[tokio::test]
    async fn a_server_error_keeps_its_status() {
        let url = serve(AxumStatus::BAD_GATEWAY, "down").await;
        let answer = client().post_message(url, request("tools/call"), None, None, HashMap::new()).await;
        assert!(matches!(answer, Err(StreamableHttpError::HttpStatus(s)) if s.status == 502));
    }
}
