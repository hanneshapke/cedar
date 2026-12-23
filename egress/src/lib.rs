//! A record of what leaves: every HTTP request cedar or cedar-chat makes to an outside API, with
//! what was sent and what came back, for Settings -> External requests.
//!
//! A call is recorded when it is made inside a [`scope`], which says whose it is and where the
//! record goes; the tool that made it is added with [`with_tool`]. Call sites send through
//! [`send`] (or [`send_streamed`] for a body read in pieces) instead of `RequestBuilder::send`.
//! Outside a scope both just send.
//!
//! What is kept is cut down for reading, not for replaying: no headers (keys travel there), the
//! values of query and body fields named like a credential replaced, and at most [`MAX_BODY`]
//! bytes of each body. Requests to this computer itself are not recorded unless the sink asks.

mod redact;

pub use redact::{body_preview, redact_url, MAX_BODY};

use std::future::Future;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// One request to an outside API, as it is kept.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// Whose it is: cedar's owner, cedar-chat's user id, or empty for the server itself.
    pub owner: String,
    pub run_id: Option<String>,
    /// The tool that made the call, when one did.
    pub tool: Option<String>,
    /// The API's name as people know it ("Brave Search").
    pub api: String,
    pub host: String,
    pub method: String,
    /// The address, with credentials in it replaced.
    pub url: String,
    /// The start of the body sent, or a note of what it was (`<audio/wav, 120000 bytes>`).
    pub request: Option<String>,
    pub status: Option<u16>,
    /// The start of the body that came back, likewise.
    pub response: Option<String>,
    /// Why no answer came, when none did.
    pub error: Option<String>,
    /// Unix milliseconds.
    pub started_at: i64,
    pub duration_ms: i64,
}

/// Where records go. `record` must not block: it is called on the path of the request.
pub trait Sink: Send + Sync {
    fn record(&self, call: Call);

    /// Whether requests to this computer (loopback addresses) are recorded too. They are not
    /// external, so no; tests, whose every server is local, say yes.
    fn records_local(&self) -> bool {
        false
    }
}

/// Whose the requests made inside are, and where their records go.
#[derive(Clone)]
pub struct Scope {
    sink: Arc<dyn Sink>,
    owner: String,
    run_id: Option<String>,
    tool: Option<String>,
}

impl Scope {
    pub fn new(sink: Arc<dyn Sink>, owner: impl Into<String>) -> Self {
        Self { sink, owner: owner.into(), run_id: None, tool: None }
    }

    pub fn run(mut self, id: impl Into<String>) -> Self {
        self.run_id = Some(id.into());
        self
    }

    pub fn tool(mut self, name: impl Into<String>) -> Self {
        self.tool = Some(name.into());
        self
    }
}

tokio::task_local! {
    static SCOPE: Scope;
}

/// Run `work` with its requests recorded under `scope`. A task spawned inside is outside: give
/// it [`current`]'s scope to keep it in.
pub async fn scope<F: Future>(scope: Scope, work: F) -> F::Output {
    SCOPE.scope(scope, work).await
}

/// [`scope`] when there is one to give (see [`current`]).
pub async fn scope_opt<F: Future>(scope: Option<Scope>, work: F) -> F::Output {
    match scope {
        Some(s) => SCOPE.scope(s, work).await,
        None => work.await,
    }
}

/// The scope this code runs in, to hand to a task it spawns.
pub fn current() -> Option<Scope> {
    SCOPE.try_with(Clone::clone).ok()
}

/// Run `work` with its requests marked as `tool`'s. Outside a scope it just runs.
pub async fn with_tool<F: Future>(tool: &str, work: F) -> F::Output {
    match current() {
        Some(scope) => SCOPE.scope(scope.tool(tool), work).await,
        None => work.await,
    }
}

/// Record something sent that didn't go through [`send`] (a call of an MCP server's tool, whose
/// client sends from tasks of its own; a page the browser tool opens): `method` and `url` as
/// they would be shown, what was sent, and what came back or why nothing did.
pub fn record(api: &str, method: &str, url: &str, request: Option<&str>, outcome: Result<Option<&str>, &str>, took: std::time::Duration) {
    let Some(scope) = current() else { return };
    let Ok(parsed) = url::Url::parse(url) else { return };
    if !scope.sink.records_local() && is_local(&parsed) {
        return;
    }
    let took_ms = took.as_millis() as i64;
    scope.sink.record(Call {
        owner: scope.owner,
        run_id: scope.run_id,
        tool: scope.tool,
        api: api.to_string(),
        host: parsed.host_str().unwrap_or_default().to_string(),
        method: method.to_string(),
        url: redact_url(&parsed),
        request: request.map(|r| body_preview("", r.as_bytes())),
        status: None,
        response: outcome.ok().flatten().map(|r| body_preview("", r.as_bytes())),
        error: outcome.err().map(str::to_string),
        started_at: now_ms() - took_ms,
        duration_ms: took_ms,
    });
}

/// Send `request` and record it with the whole answer, which is read before this returns: for
/// an API whose answers are small and read in one piece anyway. The response handed back has the
/// same status, headers and body; its `url()` is not the request's. An event stream is not
/// read here: its record says only what kind of answer it was.
pub async fn send(api: &str, request: reqwest::RequestBuilder) -> reqwest::Result<reqwest::Response> {
    let (response, ticket) = send_streamed(api, request).await?;
    let Some(mut ticket) = ticket.armed() else { return Ok(response) };
    if header(response.headers(), http::header::CONTENT_TYPE) == "text/event-stream" {
        return Ok(response);
    }
    let (status, version, headers) = (response.status(), response.version(), response.headers().clone());
    let body = match response.bytes().await {
        Ok(body) => body,
        Err(e) => {
            ticket.failed(&e);
            return Err(e);
        }
    };
    ticket.body(&body);
    drop(ticket);
    let mut rebuilt = http::Response::new(reqwest::Body::from(body));
    *rebuilt.status_mut() = status;
    *rebuilt.version_mut() = version;
    *rebuilt.headers_mut() = headers;
    Ok(reqwest::Response::from(rebuilt))
}

/// Send `request` and hand back the response unread, with a [`Ticket`] the caller may give the
/// start of the body to. The record is written when the ticket is dropped.
pub async fn send_streamed(api: &str, request: reqwest::RequestBuilder) -> reqwest::Result<(reqwest::Response, Ticket)> {
    let Some(scope) = current() else {
        return Ok((request.send().await?, Ticket(None)));
    };
    let (client, built) = request.build_split();
    let built = built?;
    if !scope.sink.records_local() && is_local(built.url()) {
        return Ok((client.execute(built).await?, Ticket(None)));
    }
    let content_type = header(built.headers(), http::header::CONTENT_TYPE);
    let request_body = built.body().map(|body| match body.as_bytes() {
        Some(bytes) => body_preview(&content_type, bytes),
        None => format!("<{}, streamed>", if content_type.is_empty() { "data" } else { &content_type }),
    });
    let mut call = Call {
        owner: scope.owner,
        run_id: scope.run_id,
        tool: scope.tool,
        api: api.to_string(),
        host: built.url().host_str().unwrap_or_default().to_string(),
        method: built.method().to_string(),
        url: redact_url(built.url()),
        request: request_body,
        status: None,
        response: None,
        error: None,
        started_at: now_ms(),
        duration_ms: 0,
    };
    let started = Instant::now();
    match client.execute(built).await {
        Ok(response) => {
            call.status = Some(response.status().as_u16());
            let kind = header(response.headers(), http::header::CONTENT_TYPE);
            // Until the caller says more: what kind of answer it was and how long.
            let length = response.content_length().map(|n| format!(", {n} bytes")).unwrap_or_default();
            call.response = Some(format!("<{}{length}>", if kind.is_empty() { "no content type" } else { &kind }));
            Ok((response, Ticket(Some(Open { sink: scope.sink, call, started, content_type: kind }))))
        }
        Err(e) => {
            call.error = Some(describe(&e));
            call.duration_ms = started.elapsed().as_millis() as i64;
            scope.sink.record(call);
            Err(e)
        }
    }
}

/// A record not yet written (see [`send_streamed`]); empty when the request isn't recorded.
pub struct Ticket(Option<Open>);

struct Open {
    sink: Arc<dyn Sink>,
    call: Call,
    started: Instant,
    content_type: String,
}

impl Ticket {
    fn armed(self) -> Option<Self> {
        self.0.is_some().then_some(self)
    }

    /// The body that came back, or its start: kept as [`body_preview`] cuts it.
    pub fn body(&mut self, bytes: &[u8]) {
        if let Some(open) = &mut self.0 {
            open.call.response = Some(body_preview(&open.content_type, bytes));
        }
    }

    fn failed(&mut self, error: &reqwest::Error) {
        if let Some(open) = &mut self.0 {
            open.call.error = Some(describe(error));
        }
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if let Some(mut open) = self.0.take() {
            open.call.duration_ms = open.started.elapsed().as_millis() as i64;
            open.sink.record(open.call);
        }
    }
}

/// Why a request failed, without its address (which may carry a key).
fn describe(error: &reqwest::Error) -> String {
    let what = if error.is_timeout() {
        "timed out"
    } else if error.is_connect() {
        "could not connect"
    } else if error.is_body() || error.is_decode() {
        "the answer could not be read"
    } else {
        "the request failed"
    };
    let mut cause: Option<&dyn std::error::Error> = std::error::Error::source(error);
    let mut last = None;
    while let Some(c) = cause {
        last = Some(c.to_string());
        cause = c.source();
    }
    match last {
        Some(why) if !error.is_timeout() => format!("{what}: {why}"),
        _ => what.to_string(),
    }
}

fn header(headers: &http::HeaderMap, name: http::HeaderName) -> String {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or_default().trim().to_ascii_lowercase())
        .unwrap_or_default()
}

/// Whether `url` names this computer: `localhost` or a loopback address.
pub fn is_local(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost") || name.to_ascii_lowercase().ends_with(".localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unspecified(),
        None => true,
    }
}

/// One page of records that are newest first: the first `limit` of `rows`, and with them any
/// that started in the same millisecond as the last, so the next page (everything before that
/// time) leaves none out. `rows` should hold more than `limit` when there are more. The second
/// value is where the next page starts, when there is one.
pub fn page<T>(mut rows: Vec<T>, limit: usize, started_at: impl Fn(&T) -> i64) -> (Vec<T>, Option<i64>) {
    if rows.len() <= limit || limit == 0 {
        return (rows, None);
    }
    let last = started_at(&rows[limit - 1]);
    let end = rows.iter().skip(limit).take_while(|r| started_at(r) == last).count() + limit;
    let more = end < rows.len();
    rows.truncate(end);
    (rows, more.then_some(last))
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[derive(Default)]
    struct Kept(Mutex<Vec<Call>>, bool);

    impl Sink for Kept {
        fn record(&self, call: Call) {
            self.0.lock().unwrap().push(call);
        }
        fn records_local(&self) -> bool {
            self.1
        }
    }

    /// A server that answers every request with `body` as JSON.
    async fn server(body: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let _ = socket.read(&mut buf).await;
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                });
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn a_call_in_a_scope_is_recorded_with_its_tool_and_without_its_key() {
        let base = server(r#"{"results":["a"],"access_token":"s3cret"}"#).await;
        let kept = Arc::new(Kept(Mutex::default(), true));
        let http = reqwest::Client::new();
        let request = http
            .post(format!("{base}/search?q=cedar+trees&api_key=abc123"))
            .header("X-Subscription-Token", "abc123")
            .header("content-type", "application/json")
            .body(r#"{"query":"cedar trees","client_secret":"hidden"}"#);
        let response = scope(Scope::new(kept.clone(), "ann").run("r1"), with_tool("web_search", send("Brave Search", request)))
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["content-type"], "application/json");
        let body = response.text().await.unwrap();
        assert!(body.contains("s3cret"), "the caller still gets the answer whole: {body}");

        let calls = kept.0.lock().unwrap();
        let [call] = calls.as_slice() else { panic!("one call, not {calls:?}") };
        assert_eq!((call.owner.as_str(), call.run_id.as_deref(), call.tool.as_deref()), ("ann", Some("r1"), Some("web_search")));
        assert_eq!((call.api.as_str(), call.host.as_str(), call.method.as_str()), ("Brave Search", "127.0.0.1", "POST"));
        assert!(call.url.ends_with("/search?q=cedar+trees&api_key=%5Bredacted%5D") || call.url.ends_with("/search?q=cedar+trees&api_key=[redacted]"), "{}", call.url);
        let sent = call.request.as_deref().unwrap();
        assert!(sent.contains("cedar trees") && !sent.contains("hidden"), "{sent}");
        let got = call.response.as_deref().unwrap();
        assert!(got.contains("results") && !got.contains("s3cret"), "{got}");
        assert_eq!(call.status, Some(200));
        assert!(!format!("{call:?}").contains("abc123"), "no key anywhere: {call:?}");
    }

    #[tokio::test]
    async fn outside_a_scope_and_to_this_computer_nothing_is_recorded() {
        let base = server("{}").await;
        let http = reqwest::Client::new();
        assert_eq!(send("X", http.get(&base)).await.unwrap().status(), 200);

        let kept = Arc::new(Kept::default());
        let response = scope(Scope::new(kept.clone(), "ann"), send("X", http.get(&base))).await.unwrap();
        assert_eq!(response.text().await.unwrap(), "{}");
        assert!(kept.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_failed_request_is_recorded_with_why() {
        let kept = Arc::new(Kept(Mutex::default(), true));
        let http = reqwest::Client::new();
        // Nothing listens on port 1.
        let result = scope(Scope::new(kept.clone(), "ann"), send("X", http.get("http://127.0.0.1:1/?token=abc"))).await;
        assert!(result.is_err());
        let calls = kept.0.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].error.is_some() && calls[0].status.is_none());
        assert!(!format!("{:?}", calls[0]).contains("abc"), "{:?}", calls[0]);
    }

    #[tokio::test]
    async fn a_streamed_answer_is_recorded_when_its_ticket_goes() {
        let base = server(r#"{"n":1}"#).await;
        let kept = Arc::new(Kept(Mutex::default(), true));
        let http = reqwest::Client::new();
        scope(Scope::new(kept.clone(), ""), async {
            let (response, mut ticket) = send_streamed("X", http.get(&base)).await.unwrap();
            assert!(kept.0.lock().unwrap().is_empty(), "not before the ticket is dropped");
            let body = response.bytes().await.unwrap();
            ticket.body(&body);
        })
        .await;
        let calls = kept.0.lock().unwrap();
        assert_eq!(calls[0].response.as_deref(), Some(r#"{"n":1}"#));
    }

    #[test]
    fn this_computer_is_told_from_the_rest() {
        let local = |u: &str| is_local(&url::Url::parse(u).unwrap());
        assert!(local("http://localhost:8080/v1") && local("http://127.0.0.1/") && local("http://[::1]:9/"));
        assert!(!local("https://api.search.brave.com/") && !local("http://192.168.1.4:8080/"));
    }

    #[test]
    fn a_page_keeps_the_rows_of_its_last_millisecond_together() {
        assert_eq!(page(vec![5, 4, 3], 5, |r| *r), (vec![5, 4, 3], None));
        assert_eq!(page(vec![5, 4, 3], 2, |r| *r), (vec![5, 4], Some(4)));
        assert_eq!(page(vec![5, 4, 4, 4, 3], 2, |r| *r), (vec![5, 4, 4, 4], Some(4)));
        assert_eq!(page(vec![5, 4, 4], 2, |r| *r), (vec![5, 4, 4], None));
    }
}
