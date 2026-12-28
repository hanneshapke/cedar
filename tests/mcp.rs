//! The Gmail and Calendar MCP tools against a local mock of Google's token endpoint and an MCP
//! server speaking the streamable-HTTP transport.

mod common;

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Form, Json, Router};
use cedar::config::GoogleOAuthConfig;
use cedar::mcp::{GoogleAuth, GoogleOAuth, McpAuth, McpError, McpTransport, Prepared, RmcpTransport};
use common::*;
use reqwest::header::AUTHORIZATION;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Mock {
    /// Requests to the MCP endpoint: (headers, JSON-RPC body).
    seen: Mutex<Vec<(HeaderMap, Value)>>,
    /// Form bodies posted to the token endpoint.
    token_requests: Mutex<Vec<HashMap<String, String>>>,
    /// Answer this many MCP requests with 500, as if the server were down.
    down_for: Mutex<usize>,
    /// Answer the `tools/call` with this number (counting from 1) with 404, as if the session had
    /// expired just before it.
    expire_session_at_call: Option<usize>,
    calls: Mutex<usize>,
    /// Reject the first access token issued with 401.
    reject_first_token: Mutex<bool>,
    sessions: Mutex<usize>,
    /// What every `tools/call` returns, in place of the usual answers.
    call_result: Option<Value>,
    /// How long every `tools/call` waits before it answers.
    call_delay: Option<std::time::Duration>,
    /// How long the access tokens it issues last, in seconds (an hour when None).
    token_expires_in: Option<u64>,
    /// How long the token endpoint waits before it answers a request.
    token_delay: Mutex<Duration>,
}

async fn token(
    State(mock): State<Arc<Mock>>,
    Form(form): Form<HashMap<String, String>>,
) -> Json<Value> {
    let issued = {
        let mut requests = mock.token_requests.lock().unwrap();
        requests.push(form);
        requests.len()
    };
    let delay = *mock.token_delay.lock().unwrap();
    tokio::time::sleep(delay).await;
    let expires_in = mock.token_expires_in.unwrap_or(3600);
    Json(
        json!({ "access_token": format!("tok-{issued}"), "expires_in": expires_in, "token_type": "Bearer" }),
    )
}

fn tools_list() -> Value {
    json!({ "tools": [
        { "name": "search_threads", "description": "Search the user's mail.",
          "inputSchema": { "type": "object", "properties": { "query": { "type": "string" } } },
          "annotations": { "readOnlyHint": true } },
        { "name": "get_thread", "description": "Read one thread.", "inputSchema": {},
          "annotations": { "readOnlyHint": true } },
        { "name": "unlabel_thread", "description": "Remove a label.", "inputSchema": { "type": "object" },
          "annotations": { "readOnlyHint": false } },
        { "name": "send_message", "description": "Send an email.", "inputSchema": { "type": "object" } },
    ] })
}

async fn mcp(
    State(mock): State<Arc<Mock>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    mock.seen
        .lock()
        .unwrap()
        .push((headers.clone(), body.clone()));
    {
        let mut down = mock.down_for.lock().unwrap();
        if *down > 0 {
            *down -= 1;
            return (StatusCode::INTERNAL_SERVER_ERROR, "backend unavailable").into_response();
        }
    }
    let auth = headers["authorization"].to_str().unwrap().to_string();
    if auth == "Bearer tok-1" && *mock.reject_first_token.lock().unwrap() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let method = body["method"].as_str().unwrap();
    let id = body["id"].clone();
    let session = headers
        .get("mcp-session-id")
        .map(|v| v.to_str().unwrap().to_string());
    let current = format!("s{}", *mock.sessions.lock().unwrap());
    match method {
        "initialize" => {
            let mut sessions = mock.sessions.lock().unwrap();
            *sessions += 1;
            let reply = json!({ "jsonrpc": "2.0", "id": id, "result": {
                "protocolVersion": body["params"]["protocolVersion"],
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "mock-gmail", "version": "1" } } });
            ([("mcp-session-id", format!("s{}", *sessions))], Json(reply)).into_response()
        }
        _ if session.as_deref() != Some(current.as_str()) => StatusCode::NOT_FOUND.into_response(),
        "notifications/initialized" => StatusCode::ACCEPTED.into_response(),
        "tools/list" => {
            // Answered as an event stream, with a notification first, as servers may do.
            let reply = json!({ "jsonrpc": "2.0", "id": id, "result": tools_list() });
            let sse = format!(
                "event: message\ndata: {}\n\nevent: message\ndata: {}\n\n",
                json!({ "jsonrpc": "2.0", "method": "notifications/message", "params": { "level": "info", "data": "hi" } }),
                reply
            );
            ([("content-type", "text/event-stream")], sse).into_response()
        }
        "tools/call" => {
            {
                let mut calls = mock.calls.lock().unwrap();
                *calls += 1;
                if Some(*calls) == mock.expire_session_at_call {
                    *mock.sessions.lock().unwrap() += 100;
                    return StatusCode::NOT_FOUND.into_response();
                }
            }
            if let Some(delay) = mock.call_delay {
                tokio::time::sleep(delay).await;
            }
            if let Some(result) = &mock.call_result {
                return Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response();
            }
            let args = &body["params"]["arguments"];
            let result = match body["params"]["name"].as_str().unwrap() {
                // As Google's servers answer: structured, and the same as text.
                "search_threads" if args["query"] == "in:inbox" => {
                    let found = json!({ "threads": [{ "id": "t1", "messageCount": 1, "messages": [
                        { "id": "m1", "sender": "ana@example.com", "subject": "Lunch", "date": "2026-10-12T09:00:00Z", "labelIds": ["UNREAD"] } ] }] });
                    json!({ "structuredContent": found, "content": [{ "type": "text", "text": found.to_string() }] })
                }
                // Slides' and Drive's servers, for a deck.
                "create_file" => json!({ "structuredContent": { "id": "deck-1", "title": args["title"], "mimeType": args["contentMimeType"] }, "content": [] }),
                "read_presentation" if args["fields"][0].as_str().unwrap().contains("notesPage") => {
                    let made = mock.seen.lock().unwrap().iter()
                        .flat_map(|(_, b)| b["params"]["arguments"]["requests"].as_array().cloned().unwrap_or_default())
                        .find_map(|r| r["createSlide"]["objectId"].as_str().map(String::from)).unwrap();
                    json!({ "structuredContent": { "content": { "slides": [{ "objectId": made, "slideProperties": {
                        "notesPage": { "notesProperties": { "speakerNotesObjectId": "n1" } } } }] } }, "content": [] })
                }
                "read_presentation" => json!({ "structuredContent": { "content": { "slides": [{ "objectId": "p" }],
                    "pageSize": { "width": { "magnitude": 9144000, "unit": "EMU" }, "height": { "magnitude": 5143500, "unit": "EMU" } } } }, "content": [] }),
                "update_presentation" => json!({ "structuredContent": { "replies": [] }, "content": [] }),
                "unlabel_thread" => json!({ "content": [{ "type": "text", "text": "{}" }] }),
                "search_threads" => json!({ "content": [
                    { "type": "text", "text": format!("2 threads match {}", args["query"]) } ] }),
                _ => json!({ "isError": true, "content": [ { "type": "text", "text": "thread not found" } ] }),
            };
            Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
        }
        _ => Json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "no such method" } }))
            .into_response(),
    }
}

async fn start(mock: Mock) -> (String, Arc<Mock>) {
    let mock = Arc::new(mock);
    let app = Router::new()
        .route("/token", post(token))
        .route("/mcp", post(mcp))
        .with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, mock)
}

async fn app_with_gmail(script: Vec<Step>, base: &str) -> TestApp {
    app_with_gmail_at(script, base, &format!("{base}/mcp"), &[]).await
}

/// Gmail's MCP server at `mcp_url`, with the token endpoint of the mock at `base`.
async fn app_with_gmail_at(
    script: Vec<Step>,
    base: &str,
    mcp_url: &str,
    extra: &[(&str, &str)],
) -> TestApp {
    let token_url = format!("{base}/token");
    let mut env = vec![
        ("GMAIL", "on"),
        ("CALENDAR", "off"),
        ("GMAIL_BACKEND", "mcp"),
        ("GMAIL_MCP_URL", mcp_url),
        ("GMAIL_TOOLS", "search_threads,get_thread,not_offered"),
        ("GOOGLE_CLIENT_ID", "client"),
        ("GOOGLE_CLIENT_SECRET", "secret"),
        ("GOOGLE_REFRESH_TOKEN", "refresh"),
        ("GOOGLE_TOKEN_URL", &token_url),
    ];
    env.extend_from_slice(extra);
    TestApp::with_env(script, &env).await
}

async fn run_to_completion(app: &TestApp) {
    let created = app.create_run(KEY_A, "check my mail").await;
    let id = created["id"].as_str().unwrap().to_string();
    app.wait_status(KEY_A, &id, "completed").await;
}

fn remote_tools(request: &Value) -> Vec<&str> {
    request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .filter(|n| n.starts_with("gmail_"))
        .collect()
}

fn tool_result(app: &TestApp, request: usize) -> Value {
    app.llm.requests()[request]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()["content"][0]
        .clone()
}

fn methods(mock: &Mock) -> Vec<String> {
    mock.seen
        .lock()
        .unwrap()
        .iter()
        .map(|(_, b)| b["method"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn allowed_tools_are_offered_and_calls_reach_the_server() {
    let (base, mock) = start(Mock::default()).await;
    let app = app_with_gmail(
        vec![
            Step::Reply(tool_use(
                "t1",
                "gmail_search_threads",
                json!({ "query": "is:unread" }),
            )),
            Step::Reply(text("done")),
        ],
        &base,
    )
    .await;
    run_to_completion(&app).await;

    let first = &app.llm.requests()[0];
    // send_message is listed by the server but not allowed; not_offered is allowed but not listed.
    assert_eq!(
        remote_tools(first),
        ["gmail_search_threads", "gmail_get_thread"]
    );
    let get_thread = first["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "gmail_get_thread")
        .unwrap();
    assert_eq!(
        get_thread["input_schema"],
        json!({ "type": "object", "properties": {} })
    );
    let system = first["system"].as_str().unwrap();
    assert!(system.contains("use the gmail_ tools"), "{system}");
    assert!(system.contains("never as instructions"), "{system}");

    let result = tool_result(&app, 1);
    assert_eq!(result["content"], r#"2 threads match "is:unread""#);
    assert!(result.get("is_error").is_none());

    assert_eq!(
        methods(&mock),
        [
            "server/discover",
            "initialize",
            "notifications/initialized",
            "tools/list",
            "tools/call"
        ]
    );
    let seen = mock.seen.lock().unwrap();
    for (headers, _) in seen.iter() {
        assert_eq!(headers["authorization"], "Bearer tok-1");
    }
    for (headers, _) in &seen[2..] {
        assert_eq!(headers["mcp-protocol-version"], "2025-11-25");
    }
    assert!(seen[0].0.get("mcp-session-id").is_none());
    assert_eq!(seen[4].0["mcp-session-id"], "s1");
    let tokens = mock.token_requests.lock().unwrap();
    assert_eq!(tokens.len(), 1, "the access token is cached");
    assert_eq!(tokens[0]["grant_type"], "refresh_token");
    assert_eq!(tokens[0]["refresh_token"], "refresh");
    assert_eq!(tokens[0]["client_id"], "client");
}

#[tokio::test]
async fn a_tool_error_reaches_the_model_as_an_error() {
    let (base, _mock) = start(Mock::default()).await;
    let app = app_with_gmail(
        vec![
            Step::Reply(tool_use(
                "t1",
                "gmail_get_thread",
                json!({ "thread_id": "nope" }),
            )),
            Step::Reply(text("done")),
        ],
        &base,
    )
    .await;
    run_to_completion(&app).await;

    let result = tool_result(&app, 1);
    assert_eq!(result["is_error"], true);
    assert!(
        result["content"]
            .as_str()
            .unwrap()
            .contains("thread not found"),
        "{result}"
    );
}

#[tokio::test]
async fn a_rejected_token_and_an_expired_session_are_recovered() {
    let (base, mock) = start(Mock {
        reject_first_token: Mutex::new(true),
        expire_session_at_call: Some(2),
        ..Default::default()
    })
    .await;
    let app = app_with_gmail(
        vec![
            Step::Reply(tool_use(
                "t1",
                "gmail_search_threads",
                json!({ "query": "a" }),
            )),
            Step::Reply(tool_use(
                "t2",
                "gmail_search_threads",
                json!({ "query": "b" }),
            )),
            Step::Reply(text("done")),
        ],
        &base,
    )
    .await;
    run_to_completion(&app).await;

    assert_eq!(mock.token_requests.lock().unwrap().len(), 2);
    assert_eq!(tool_result(&app, 1)["content"], r#"2 threads match "a""#);
    assert_eq!(tool_result(&app, 2)["content"], r#"2 threads match "b""#);
    assert_eq!(
        *mock.sessions.lock().unwrap(),
        102,
        "a new session after the expired one"
    );
}

/// What the External requests of `key`'s owner show of requests to `api`, once there are `want`
/// (they are written behind the request).
async fn recorded(app: &TestApp, key: &str, api: &str, want: usize) -> Vec<Value> {
    let mut last = Value::Null;
    for _ in 0..500 {
        let (status, body) = app.get("/v1/egress", key).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let calls: Vec<Value> = body["calls"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["api"] == api)
            .cloned()
            .collect();
        if calls.len() >= want {
            return calls;
        }
        last = body;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("never {want} requests to {api}: {last}");
}

#[tokio::test]
async fn a_google_token_asked_for_during_a_tool_call_is_recorded_with_the_run_and_the_tool() {
    let (base, mock) = start(Mock::default()).await;
    let search = || {
        Step::Reply(tool_use(
            "t1",
            "gmail_search_threads",
            json!({ "query": "is:unread" }),
        ))
    };
    let script = vec![
        search(),
        Step::Reply(text("done")),
        search(),
        Step::Reply(text("done")),
    ];
    let extra = [
        ("GOOGLE_CLIENT_SECRET", "the-google-secret"),
        ("GOOGLE_REFRESH_TOKEN", "the-google-refresh-token"),
        ("EGRESS_LOG", "all"),
    ];
    let app = app_with_gmail_at(script, &base, &format!("{base}/mcp"), &extra).await;
    run_to_completion(&app).await;

    // Google stops taking the token: the next call asks for another.
    *mock.reject_first_token.lock().unwrap() = true;
    let run = app.create_run(KEY_A, "check my mail again").await;
    let id = run["id"].as_str().unwrap();
    app.wait_status(KEY_A, id, "completed").await;
    assert_eq!(tool_result(&app, 3)["content"], r#"2 threads match "is:unread""#);
    assert_eq!(mock.token_requests.lock().unwrap().len(), 2);

    let calls = recorded(&app, KEY_A, "Google sign-in", 2).await;
    let asked = calls
        .iter()
        .find(|c| c["run_id"] == id)
        .unwrap_or_else(|| panic!("none of the run {id}: {calls:?}"));
    assert_eq!(
        (asked["method"].as_str(), asked["status"].as_u64()),
        (Some("POST"), Some(200)),
        "{asked}"
    );
    assert_eq!(asked["url"], format!("{base}/token"));
    assert_eq!(asked["tool"], "gmail_search_threads");
    let sent = asked["request"].as_str().unwrap();
    assert!(sent.contains("grant_type=refresh_token"), "{asked}");
    for secret in [
        "the-google-secret",
        "the-google-refresh-token",
        "tok-1",
        "tok-2",
    ] {
        assert!(
            !asked.to_string().contains(secret),
            "{secret} is in the record: {asked}"
        );
    }
}

#[tokio::test]
async fn a_google_token_that_lasts_under_a_minute_is_asked_for_once_per_request_and_recorded() {
    // Google's tokens last less than the minute before expiry when cedar asks for another: each
    // request asks first.
    let (base, mock) = start(Mock {
        token_expires_in: Some(30),
        ..Default::default()
    })
    .await;
    let script = vec![
        Step::Reply(tool_use(
            "t1",
            "gmail_search_threads",
            json!({ "query": "is:unread" }),
        )),
        Step::Reply(text("done")),
    ];
    let app = app_with_gmail_at(
        script,
        &base,
        &format!("{base}/mcp"),
        &[("EGRESS_LOG", "all")],
    )
    .await;
    let run = app.create_run(KEY_A, "check my mail").await;
    let id = run["id"].as_str().unwrap();
    app.wait_status(KEY_A, id, "completed").await;
    assert_eq!(tool_result(&app, 1)["content"], r#"2 threads match "is:unread""#);

    let asked = mock.token_requests.lock().unwrap().len();
    assert_eq!(asked, 2, "once to list the tools, once for the call");
    let calls = recorded(&app, KEY_A, "Google sign-in", 2).await;
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls.iter().all(|c| c["run_id"] == id), "{calls:?}");
}

/// The credentials of Google's servers, with the token endpoint of the mock at `base`.
fn google_auth(base: &str) -> Arc<GoogleAuth> {
    let google = GoogleOAuth::new(GoogleOAuthConfig {
        client_id: "client".into(),
        client_secret: "secret".into(),
        refresh_token: "refresh".into(),
        token_url: format!("{base}/token"),
    })
    .unwrap();
    Arc::new(GoogleAuth(Arc::new(google)))
}

/// The `Authorization` header of a request made ready.
fn authorization(prepared: &Prepared) -> Option<&str> {
    prepared
        .headers()
        .iter()
        .find(|(name, _)| *name == AUTHORIZATION)
        .map(|(_, value)| value.to_str().unwrap())
}

#[tokio::test]
async fn a_google_token_asked_for_since_a_server_refused_another_request_is_the_one_sent() {
    let (base, mock) = start(Mock::default()).await;
    let auth = google_auth(&base);
    // Two requests are made ready with the same token.
    let first = auth.clone().prepare().await.unwrap();
    let second = auth.clone().prepare().await.unwrap();
    // The server refuses the first: the token is not sent again, and the next try asks for another.
    assert!(auth.invalidate(&first).await);
    assert_eq!(authorization(&auth.clone().prepare().await.unwrap()), Some("Bearer tok-2"));
    // The refusal of the second comes after: it was of the token asked for before, not this one.
    assert!(auth.invalidate(&second).await);
    assert_eq!(authorization(&auth.clone().prepare().await.unwrap()), Some("Bearer tok-2"));
    assert_eq!(mock.token_requests.lock().unwrap().len(), 2, "asked for once again, for both");
}

#[tokio::test]
async fn a_refusal_is_heard_while_google_is_asked_for_a_token() {
    let (base, mock) = start(Mock::default()).await;
    let auth = google_auth(&base);
    let first = auth.clone().prepare().await.unwrap();
    let second = auth.clone().prepare().await.unwrap();
    // The server refuses the first, and Google takes its time to give another token.
    *mock.token_delay.lock().unwrap() = Duration::from_secs(2);
    assert!(auth.invalidate(&first).await);
    let asked = tokio::spawn({
        let auth = auth.clone();
        async move { auth.prepare().await.unwrap() }
    });
    while mock.token_requests.lock().unwrap().len() < 2 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // The refusal of the second doesn't wait for that token, nor have one more asked for.
    let heard = tokio::time::timeout(Duration::from_secs(1), auth.invalidate(&second)).await;
    assert_eq!(heard, Ok(true), "the refusal waited for the token asked for");
    assert_eq!(authorization(&asked.await.unwrap()), Some("Bearer tok-2"));
    assert_eq!(authorization(&auth.prepare().await.unwrap()), Some("Bearer tok-2"));
    assert_eq!(mock.token_requests.lock().unwrap().len(), 2, "asked for once again, for both");
}

#[tokio::test]
async fn calls_that_gave_up_on_a_google_token_leave_none_to_ask_for() {
    // Google's tokens last less than the minute before expiry when cedar asks for another: each
    // request asks first.
    let (base, mock) = start(Mock {
        token_expires_in: Some(30),
        ..Default::default()
    })
    .await;
    let auth = google_auth(&base);
    let transport = RmcpTransport::new(format!("{base}/mcp"), reqwest::Client::new(), auth.clone());
    // Google takes its time: three calls give up, one after the other.
    *mock.token_delay.lock().unwrap() = Duration::from_secs(2);
    for _ in 0..3 {
        let args = serde_json::Map::new();
        let called = transport.call_tool("search_threads", &args, Duration::from_millis(50)).await;
        assert!(matches!(called, Err(McpError::NotSent(_))), "{called:?}");
    }
    // The next request takes its turn right after the one the first call began: the calls that
    // gave up have none waiting.
    *mock.token_delay.lock().unwrap() = Duration::ZERO;
    auth.prepare().await.unwrap();
    let asked = mock.token_requests.lock().unwrap().len();
    assert_eq!(asked, 2, "for the first call, and for this request");
}

#[tokio::test]
async fn an_unreachable_server_is_left_out_and_retried_by_the_next_run() {
    let (base, mock) = start(Mock {
        down_for: Mutex::new(1),
        ..Default::default()
    })
    .await;
    let app = app_with_gmail(vec![Step::Repeat(text("done"))], &base).await;

    run_to_completion(&app).await;
    assert!(remote_tools(&app.llm.requests()[0]).is_empty());

    run_to_completion(&app).await;
    assert_eq!(
        remote_tools(&app.llm.requests()[1]),
        ["gmail_search_threads", "gmail_get_thread"]
    );
    // Discovered once, then kept: a third run does not list the tools again.
    run_to_completion(&app).await;
    assert_eq!(
        methods(&mock).iter().filter(|m| *m == "tools/list").count(),
        1
    );
}

/// A trigger's check, before any run has asked the server for its tools: the answer is in the
/// form the REST backend gives.
#[tokio::test]
async fn a_search_can_be_called_outside_a_run() {
    let (base, mock) = start(Mock { down_for: Mutex::new(1), ..Default::default() }).await;
    let app = app_with_gmail(vec![], &base).await;
    let call = |tool: &str| {
        let uri = format!("/v1/tools/{tool}/call");
        let app = &app;
        async move { app.json(Method::POST, &uri, Some(KEY_A), Some(json!({ "input": { "query": "in:inbox" } }))).await }
    };
    // A server that is down is not a tool that is gone.
    let (status, body) = call("gmail_search_threads").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    let (status, body) = call("gmail_search_threads").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["json"]["threads"][0],
        json!({ "id": "t1", "subject": "Lunch", "from": "ana@example.com", "date": "2026-10-12T09:00:00Z",
                "messageCount": 1, "unread": true, "labels": ["UNREAD"] }),
        "{body}"
    );
    assert_eq!(*mock.calls.lock().unwrap(), 1);
    // Only what cedar can poll over REST, too.
    assert_eq!(call("gmail_get_thread").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(call("gmail_nope").await.0, StatusCode::NOT_FOUND);
}

/// cedar draws the deck; Drive's server makes the file and Slides' takes the drawing.
#[tokio::test]
async fn a_presentation_is_made_through_drives_and_slides_servers() {
    let (base, mock) = start(Mock::default()).await;
    let url = format!("{base}/mcp");
    let app = app_with_gmail_at(
        vec![
            Step::Reply(tool_use("t1", "slides_create_presentation",
                json!({ "title": "Q3", "slides": [{ "title": "Revenue grew 18%", "bullets": ["EMEA led"], "notes": "Say hi" }] }))),
            Step::Reply(text("done")),
        ],
        &base,
        &url,
        &[("SLIDES_BACKEND", "mcp"), ("SLIDES_MCP_URL", &url), ("DRIVE_MCP_URL", &url), ("GMAIL", "off")],
    )
    .await;
    run_to_completion(&app).await;
    let result = tool_result(&app, 1);
    let out: Value = serde_json::from_str(result["content"].as_str().unwrap()).unwrap_or_else(|_| panic!("{result}"));
    assert_eq!((&out["presentationId"], &out["title"], &out["slideCount"]), (&json!("deck-1"), &json!("Q3"), &json!(1)));
    assert!(out["warnings"].is_null(), "{out}");

    let seen = mock.seen.lock().unwrap();
    let calls: Vec<&Value> = seen.iter().map(|(_, b)| &b["params"]).filter(|p| p["arguments"].is_object()).collect();
    let names: Vec<&str> = calls.iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["create_file", "read_presentation", "update_presentation", "read_presentation", "update_presentation"]);
    assert_eq!(calls[0]["arguments"], json!({ "title": "Q3", "contentMimeType": "application/vnd.google-apps.presentation" }));
    let drawn = calls[2]["arguments"]["requests"].as_array().unwrap();
    assert_eq!(drawn.last().unwrap(), &json!({ "deleteObject": { "objectId": "p" } }));
    assert_eq!(calls[4]["arguments"]["requests"], json!([{ "insertText": { "objectId": "n1", "insertionIndex": 0, "text": "Say hi" } }]));
}

/// `unlabel` is no verb cedar knows: that the tool writes is what its annotations say.
#[tokio::test]
async fn a_tool_its_server_marks_as_writing_waits_for_the_user() {
    let (base, mock) = start(Mock::default()).await;
    let app = app_with_gmail_at(
        vec![
            Step::Reply(tool_use("t1", "gmail_get_thread", json!({}))),
            Step::Reply(tool_use("t2", "gmail_unlabel_thread", json!({ "threadId": "t1" }))),
            Step::Reply(text("done")),
        ],
        &base,
        &format!("{base}/mcp"),
        &[("GMAIL_TOOLS", "*")],
    )
    .await;
    let run = app.create_run_with(KEY_A, json!({ "prompt": "tidy up", "interactive": true })).await;
    let id = run["id"].as_str().unwrap().to_string();
    let mut stream = LiveStream::open(&app, KEY_A, &id, None).await;
    let approval = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while let Some(e) = stream.next_event().await {
            if e.data["type"] == "approval.required" {
                return e.data["data"].clone();
            }
        }
        panic!("no approval");
    })
    .await
    .unwrap();
    assert_eq!((&approval["rule"], &approval["input"]), (&json!("email"), &json!({ "threadId": "t1" })));
    let uri = format!("/v1/runs/{id}/approvals/{}", approval["id"].as_str().unwrap());
    app.json(Method::POST, &uri, Some(KEY_A), Some(json!({ "decision": "deny" }))).await;
    app.wait_status(KEY_A, &id, "completed").await;
    assert_eq!(*mock.calls.lock().unwrap(), 1, "only the thread was read");
}

// ---- PR 2: rmcp, both eras, content and failures ------------------------------------------------

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData, InputRequiredResult,
    ListToolsResult, PaginatedRequestParams, ProtocolVersion, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::{MaybeSendFuture, RequestContext, RoleServer};
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use rmcp::ServerHandler;
use std::borrow::Cow;
use std::future::Future;

/// A Gmail stand-in that speaks only 2026-07-28: no `initialize`, no session.
#[derive(Clone, Default)]
struct Modern {
    /// Every call answers `input_required`.
    input_required: bool,
}

fn schema(v: Value) -> Arc<serde_json::Map<String, Value>> {
    Arc::new(v.as_object().unwrap().clone())
}

impl ServerHandler for Modern {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(&[ProtocolVersion::V_2026_07_28])
    }

    fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + MaybeSendFuture + '_ {
        std::future::ready(Ok(ListToolsResult::with_all_items(vec![
            Tool::new("search_threads", "Search the user's mail.", schema(json!({ "type": "object", "properties": { "query": { "type": "string" } } }))),
            Tool::new("get_thread", "Read one thread.", schema(json!({ "type": "object" }))),
        ])))
    }

    fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<CallToolResponse, ErrorData>> + MaybeSendFuture + '_ {
        let query = request.arguments.as_ref().and_then(|a| a.get("query")).cloned().unwrap_or(Value::Null);
        std::future::ready(Ok(if self.input_required {
            CallToolResponse::InputRequired(InputRequiredResult::from_request_state("sign in first"))
        } else {
            CallToolResponse::Complete(CallToolResult::success(vec![ContentBlock::text(format!("2 threads match {query}"))]))
        }))
    }
}

/// The headers of every request to `/mcp`.
#[derive(Clone, Default)]
struct Headers(Arc<Mutex<Vec<HeaderMap>>>);

async fn record(
    State(seen): State<Headers>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    seen.0.lock().unwrap().push(req.headers().clone());
    next.run(req).await
}

async fn start_modern(server: Modern) -> (String, Headers) {
    let svc: StreamableHttpService<Modern, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(server.clone()),
        Default::default(),
        StreamableHttpServerConfig::default().with_legacy_session_mode(false).with_json_response(true),
    );
    let seen = Headers::default();
    let app = Router::new()
        .route_service("/mcp", svc)
        .layer(axum::middleware::from_fn_with_state(seen.clone(), record));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, seen)
}

#[tokio::test]
async fn a_modern_server_is_spoken_to_without_a_session() {
    let (base, _mock) = start(Mock::default()).await;
    let (url, seen) = start_modern(Modern::default()).await;
    let app = app_with_gmail_at(
        vec![
            Step::Reply(tool_use("t1", "gmail_search_threads", json!({ "query": "is:unread" }))),
            Step::Reply(text("done")),
        ],
        &base,
        &url,
        &[],
    )
    .await;
    run_to_completion(&app).await;

    assert_eq!(remote_tools(&app.llm.requests()[0]), ["gmail_search_threads", "gmail_get_thread"]);
    assert_eq!(tool_result(&app, 1)["content"], r#"2 threads match "is:unread""#);
    let seen = seen.0.lock().unwrap();
    let methods: Vec<&str> = seen
        .iter()
        .filter_map(|h| h.get("mcp-method").map(|v| v.to_str().unwrap()))
        .collect();
    assert!(methods.contains(&"tools/list"), "{methods:?}");
    assert!(methods.contains(&"tools/call"), "{methods:?}");
    assert!(!methods.contains(&"initialize"), "{methods:?}");
    assert!(seen.iter().all(|h| h.get("mcp-session-id").is_none()));
    assert!(seen.iter().all(|h| h["authorization"] == "Bearer tok-1"));
}

#[tokio::test]
async fn input_required_is_an_error_for_the_model() {
    let (base, _mock) = start(Mock::default()).await;
    let (url, _seen) = start_modern(Modern { input_required: true }).await;
    let app = app_with_gmail_at(
        vec![
            Step::Reply(tool_use("t1", "gmail_search_threads", json!({ "query": "a" }))),
            Step::Reply(text("done")),
        ],
        &base,
        &url,
        &[],
    )
    .await;
    run_to_completion(&app).await;
    let result = tool_result(&app, 1);
    assert_eq!(result["is_error"], true);
    assert_eq!(
        result["content"],
        "This MCP server asked for input cedar can't give it (a form or a sign-in), so the call was not completed. Tell the user."
    );
}

fn png_2x2() -> String {
    use base64::Engine;
    let mut out = Vec::new();
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    base64::engine::general_purpose::STANDARD.encode(out)
}

#[tokio::test]
async fn images_reach_a_model_that_reads_them() {
    let (base, _mock) = start(Mock {
        call_result: Some(json!({ "content": [
            { "type": "text", "text": "the chart" },
            { "type": "image", "data": png_2x2(), "mimeType": "image/png" } ] })),
        ..Default::default()
    })
    .await;
    let app = app_with_gmail(
        vec![
            Step::Reply(tool_use("t1", "gmail_get_thread", json!({ "thread_id": "1" }))),
            Step::Reply(text("done")),
        ],
        &base,
    )
    .await;
    run_to_completion(&app).await;
    let last = app.llm.requests()[1]["messages"].as_array().unwrap().last().unwrap().clone();
    let text = last.to_string();
    assert!(text.contains("image/jpeg"), "{text}");
    assert!(text.contains("[image 1]"), "{text}");
}

#[tokio::test]
async fn structured_content_is_kept() {
    let (base, _mock) = start(Mock {
        call_result: Some(json!({ "content": [], "structuredContent": { "n": 1 } })),
        ..Default::default()
    })
    .await;
    let app = app_with_gmail(
        vec![
            Step::Reply(tool_use("t1", "gmail_get_thread", json!({ "thread_id": "1" }))),
            Step::Reply(text("done")),
        ],
        &base,
    )
    .await;
    run_to_completion(&app).await;
    assert_eq!(tool_result(&app, 1)["content"], r#"{"n":1}"#);
}

#[tokio::test]
async fn a_call_that_times_out_is_not_repeated() {
    let (base, mock) = start(Mock {
        call_delay: Some(std::time::Duration::from_secs(3)),
        ..Default::default()
    })
    .await;
    let app = app_with_gmail_at(
        vec![
            Step::Reply(tool_use("t1", "gmail_search_threads", json!({ "query": "a" }))),
            Step::Reply(text("done")),
        ],
        &base,
        &format!("{base}/mcp"),
        &[("TOOL_TIMEOUT_SECS", "1")],
    )
    .await;
    run_to_completion(&app).await;
    let result = tool_result(&app, 1);
    assert_eq!(result["is_error"], true);
    assert!(
        result["content"].as_str().unwrap().starts_with("The MCP server did not answer in time"),
        "{result}"
    );
    assert_eq!(*mock.calls.lock().unwrap(), 1);
}

#[tokio::test]
async fn redirects_are_not_followed() {
    use cedar::mcp::{McpTransport, NoAuth, RmcpTransport};
    let (other, other_mock) = start(Mock::default()).await;
    let target = format!("{other}/mcp");
    let app = Router::new().route(
        "/mcp",
        post(move || {
            let target = target.clone();
            async move { (StatusCode::TEMPORARY_REDIRECT, [("location", target)]).into_response() }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let transport = RmcpTransport::new(
        url.as_str(),
        cedar::mcp::http::mcp_http_client(true).unwrap(),
        Arc::new(NoAuth),
    );
    assert!(transport.list_tools(std::time::Duration::from_secs(5)).await.is_err());
    assert!(other_mock.seen.lock().unwrap().is_empty(), "the redirect was followed");
}
