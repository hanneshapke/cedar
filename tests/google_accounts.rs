//! Several Google accounts for one person, each through an OAuth client of its own, against a mock
//! of Google's token endpoint, its Gmail and Tasks MCP servers and Drive's REST API.

mod common;

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use base64::Engine;
use common::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const ALICE: &str = "0190a7c0-0000-7000-8000-00000000000a";
const BOB: &str = "0190a7c0-0000-7000-8000-00000000000b";

/// The access token each call came with, and what it asked for.
type Seen = Arc<Mutex<Vec<(String, Value)>>>;

/// `company` signs in ana@corp.example only and `private` ana@home.example only, as a company's
/// client does. A code is `<account>-code`; the tokens carry the account's name.
async fn token(Form(form): Form<HashMap<String, String>>) -> Response {
    let who = match (form["client_id"].as_str(), form["client_secret"].as_str()) {
        ("company", "s1") => "corp",
        ("private", "s2") => "home",
        _ => return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "invalid_client" }))).into_response(),
    };
    if form["grant_type"] == "refresh_token" {
        assert_eq!(form["refresh_token"], format!("rt-{who}"), "a token is used with the client it came from");
        return Json(json!({ "access_token": format!("at-{who}"), "expires_in": 3600 })).into_response();
    }
    if form["code"] != format!("{who}-code") {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "invalid_grant" }))).into_response();
    }
    let claims = json!({ "email": format!("ana@{who}.example") }).to_string();
    let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims);
    Json(json!({
        "access_token": format!("at-{who}"), "expires_in": 3600, "refresh_token": format!("rt-{who}"),
        "id_token": format!("h.{claims}.s"), "scope": "openid email https://www.googleapis.com/auth/gmail.readonly",
    }))
    .into_response()
}

fn bearer(headers: &HeaderMap) -> String {
    headers["authorization"].to_str().unwrap().trim_start_matches("Bearer ").to_string()
}

async fn gmail(State(seen): State<Seen>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let result = match body["method"].as_str().unwrap() {
        "initialize" => json!({ "protocolVersion": body["params"]["protocolVersion"], "capabilities": { "tools": {} },
            "serverInfo": { "name": "gmail", "version": "1" } }),
        "tools/list" => json!({ "tools": [
            { "name": "search_threads", "description": "Search mail.", "annotations": { "readOnlyHint": true },
              "inputSchema": { "type": "object", "properties": { "query": { "type": "string" } } } },
            { "name": "send_message", "description": "Send an email.", "inputSchema": { "type": "object" } },
        ] }),
        "tools/call" => {
            seen.lock().unwrap().push((bearer(&headers), body["params"].clone()));
            json!({ "content": [{ "type": "text", "text": format!("answered for {}", bearer(&headers)) }] })
        }
        "notifications/initialized" => return StatusCode::ACCEPTED.into_response(),
        _ => return Json(json!({ "jsonrpc": "2.0", "id": body["id"], "error": { "code": -32601, "message": "no such method" } })).into_response(),
    };
    Json(json!({ "jsonrpc": "2.0", "id": body["id"], "result": result })).into_response()
}

async fn tasks(State(seen): State<Seen>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let result = match body["method"].as_str().unwrap() {
        "initialize" => json!({ "protocolVersion": body["params"]["protocolVersion"], "capabilities": { "tools": {} },
            "serverInfo": { "name": "tasks", "version": "1" } }),
        "tools/list" => json!({ "tools": [{ "name": "list_task_lists", "inputSchema": { "type": "object" }, "annotations": { "readOnlyHint": true } }] }),
        "tools/call" => {
            seen.lock().unwrap().push((bearer(&headers), body["params"].clone()));
            json!({ "structuredContent": { "taskLists": [{ "id": "l1", "title": bearer(&headers) }] }, "content": [] })
        }
        "notifications/initialized" => return StatusCode::ACCEPTED.into_response(),
        _ => return Json(json!({ "jsonrpc": "2.0", "id": body["id"], "error": { "code": -32601, "message": "no such method" } })).into_response(),
    };
    Json(json!({ "jsonrpc": "2.0", "id": body["id"], "result": result })).into_response()
}

async fn drive_file(State(seen): State<Seen>, headers: HeaderMap) -> Json<Value> {
    seen.lock().unwrap().push((bearer(&headers), json!("a file")));
    Json(json!({ "name": "Plans", "mimeType": "application/vnd.google-apps.folder" }))
}

async fn start() -> (String, Seen) {
    let seen = Seen::default();
    let app = Router::new()
        .route("/token", post(token))
        .route("/mcp", post(gmail))
        .route("/tasks", post(tasks))
        .route("/drive/files/{id}", get(drive_file))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, seen)
}

/// A cedar whose saved client is the company's, with Gmail, Tasks and saving Drive files.
async fn app(script: Vec<Step>, base: &str) -> TestApp {
    let (token, mcp, tasks, drive) = (format!("{base}/token"), format!("{base}/mcp"), format!("{base}/tasks"), format!("{base}/drive"));
    let key = "ab".repeat(32);
    let env = [
        ("CEDAR_ADMIN_KEYS", KEY_B),
        ("CEDAR_SERVICE_KEYS", KEY_A),
        ("CEDAR_SECRET_KEY", key.as_str()),
        ("GMAIL", "on"),
        ("GMAIL_MCP_URL", &mcp),
        ("GMAIL_TOOLS", "search_threads,send_message"),
        ("CALENDAR", "off"),
        ("DRIVE_TOOLS", "download_file"),
        ("DRIVE_API_URL", &drive),
        ("SHEETS", "off"),
        ("SLIDES", "off"),
        ("TASKS_MCP_URL", &tasks),
        ("TASKS_TOOLS", "list_task_lists"),
        ("GOOGLE_TOKEN_URL", &token),
    ];
    let app = TestApp::with_env(script, &env).await;
    let (code, body) = call(&app, Method::PUT, "/v1/admin/integrations/google/client", None, Some(json!({ "client_id": "company", "client_secret": "s1" }))).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    app
}

/// One request: for `user` with the service key, or as the admin.
async fn call(app: &TestApp, method: Method, uri: &str, user: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let key = if uri.starts_with("/v1/admin") { KEY_B } else { KEY_A };
    let mut req = axum::http::Request::builder().method(method).uri(uri).header("authorization", format!("Bearer {key}"));
    if let Some(user) = user {
        req = req.header("x-cedar-user", user);
    }
    let body = body.map_or_else(axum::body::Body::empty, |v| axum::body::Body::from(v.to_string()));
    let req = req.header("content-type", "application/json").body(body).unwrap();
    let resp = app.router.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn at(user: Option<&str>) -> &'static str {
    if user.is_some() { "/v1/google" } else { "/v1/admin/integrations/google" }
}

/// Start a sign-in with `body` at `<where>/<path>` and come back from Google with `code`.
async fn sign_in(app: &TestApp, user: Option<&str>, path: &str, mut body: Value, code: &str) -> (StatusCode, Value) {
    body["redirect_uri"] = json!("http://chat.local/cb");
    let (status, answer) = call(app, Method::POST, &format!("{}/{path}", at(user)), user, Some(body)).await;
    if status != StatusCode::OK {
        return (status, answer);
    }
    let url = reqwest::Url::parse(answer["url"].as_str().unwrap()).unwrap();
    let state = url.query_pairs().find(|(k, _)| k == "state").unwrap().1.to_string();
    call(app, Method::POST, &format!("{}/callback", at(user)), None, Some(json!({ "state": state, "code": code }))).await
}

async fn connect_both(app: &TestApp, user: Option<&str>) {
    let (code, body) = sign_in(app, user, "authorize", json!({}), "corp-code").await;
    assert_eq!((code, &body["account"]), (StatusCode::OK, &json!("ana@corp.example")), "{body}");
    let private = json!({ "label": "Personal", "client_id": "private", "client_secret": "s2" });
    let (code, body) = sign_in(app, user, "accounts/authorize", private, "home-code").await;
    assert_eq!((code, &body["account"]), (StatusCode::OK, &json!("ana@home.example")), "{body}");
}

async fn google(app: &TestApp, user: Option<&str>) -> Value {
    match user {
        Some(_) => call(app, Method::GET, "/v1/google", user, None).await.1,
        None => call(app, Method::GET, "/v1/admin/integrations", None, None).await.1["google"].clone(),
    }
}

fn tool<'a>(request: &'a Value, name: &str) -> &'a Value {
    request["tools"].as_array().unwrap().iter().find(|t| t["name"] == name).unwrap_or_else(|| panic!("no {name}"))
}

fn result(app: &TestApp, request: usize) -> Value {
    app.llm.requests()[request]["messages"].as_array().unwrap().last().unwrap()["content"][0].clone()
}

#[tokio::test]
async fn a_run_reads_from_the_account_it_names() {
    let (base, seen) = start().await;
    let step = |tool: &str, input: Value| Step::Reply(tool_use("t", tool, input));
    let app = app(
        vec![
            step("gmail_search_threads", json!({ "query": "invoice", "account": "Personal" })),
            step("gmail_search_threads", json!({ "query": "invoice", "account": "ana@corp.example" })),
            step("tasks_list_task_lists", json!({ "account": "Personal" })),
            step("drive_download_file", json!({ "fileId": "f1", "path": "f", "account": "ana@corp.example" })),
            step("gmail_send_message", json!({ "to": "a@b.c" })),
            step("gmail_search_threads", json!({ "query": "x", "account": "Work" })),
            Step::Reply(text("done")),
        ],
        &base,
    )
    .await;
    connect_both(&app, None).await;

    let status = google(&app, None).await;
    assert_eq!((&status["account"], &status["can_add"]), (&json!("ana@corp.example"), &json!(true)));
    let more = &status["accounts"][0];
    assert_eq!(
        (&more["label"], &more["account"], &more["client_id"]),
        (&json!("Personal"), &json!("ana@home.example"), &json!("private"))
    );
    assert!(!status.to_string().contains("rt-") && !status.to_string().contains("\"s2\""), "{status}");

    let run = app.create_run(KEY_A, "find the invoice").await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    let requests = app.llm.requests();
    for name in ["gmail_search_threads", "gmail_send_message", "tasks_list_task_lists", "drive_download_file"] {
        let schema = &tool(&requests[0], name)["input_schema"];
        assert_eq!(schema["properties"]["account"]["enum"], json!(["ana@corp.example", "Personal"]), "{name}");
        assert!(schema["required"].as_array().unwrap().contains(&json!("account")), "{name}");
    }
    let system = requests[0]["system"].as_str().unwrap();
    assert!(system.contains("several Google accounts connected: \"ana@corp.example\", \"Personal\" (ana@home.example)"), "{system}");

    // Each call went with its account's token, without the name cedar gives the account.
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.iter().map(|(who, _)| who.as_str()).collect::<Vec<_>>(), ["at-home", "at-corp", "at-home", "at-corp"]);
    for (_, call) in &seen[..2] {
        assert_eq!((&call["arguments"]["query"], call["arguments"].get("account")), (&json!("invoice"), None));
    }
    assert!(result(&app, 3)["content"].as_str().unwrap().contains("at-home"));
    // Sending without saying from where, or from an account that isn't there, goes nowhere.
    for (request, says) in [(5, "which Google account"), (6, "\"Personal\" (ana@home.example)")] {
        let said = result(&app, request);
        assert_eq!(said["is_error"], true);
        assert!(said["content"].as_str().unwrap().contains(says), "{said}");
    }
}

#[tokio::test]
async fn an_account_with_its_own_client_outlives_the_servers_client() {
    let (base, seen) = start().await;
    let app = app(vec![Step::Reply(tool_use("t", "gmail_search_threads", json!({ "query": "x" }))), Step::Reply(text("done"))], &base).await;
    connect_both(&app, None).await;
    let client = "/v1/admin/integrations/google/client";
    assert_eq!(call(&app, Method::DELETE, client, None, None).await.0, StatusCode::NO_CONTENT);

    let status = google(&app, None).await;
    assert_eq!((&status["configured"], &status["accounts"][0]["label"]), (&json!(false), &json!("Personal")));
    // On its own, it is the account: nothing to choose.
    let run = app.create_run(KEY_A, "my mail").await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    assert!(tool(&app.llm.requests()[0], "gmail_search_threads")["input_schema"]["properties"].get("account").is_none());
    assert_eq!(seen.lock().unwrap()[0].0, "at-home");

    // Signing in again keeps its name and client.
    let id = status["accounts"][0]["id"].as_str().unwrap().to_string();
    let (code, body) = sign_in(&app, None, "accounts/authorize", json!({ "id": id }), "home-code").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(google(&app, None).await["accounts"], status["accounts"]);

    let uri = format!("/v1/admin/integrations/google/accounts/{id}");
    assert_eq!(call(&app, Method::DELETE, &uri, None, None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(call(&app, Method::DELETE, &uri, None, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(google(&app, None).await["accounts"], json!([]));
}

#[tokio::test]
async fn each_user_has_further_accounts_of_their_own() {
    let (base, seen) = start().await;
    let app = app(vec![], &base).await;
    connect_both(&app, Some(ALICE)).await;
    let accounts = google(&app, Some(ALICE)).await["accounts"].clone();
    assert_eq!(accounts[0]["label"], "Personal");
    assert_eq!(google(&app, Some(BOB)).await["accounts"], json!([]));
    assert_eq!(google(&app, None).await["accounts"], json!([]));

    // Nobody else's to disconnect or to sign in to: not another user's, nor through the admin routes.
    let id = accounts[0]["id"].as_str().unwrap();
    for user in [Some(BOB), None] {
        assert_eq!(call(&app, Method::DELETE, &format!("{}/accounts/{id}", at(user)), user, None).await.0, StatusCode::NOT_FOUND);
        assert_eq!(sign_in(&app, user, "accounts/authorize", json!({ "id": id }), "home-code").await.0, StatusCode::NOT_FOUND);
    }
    // The key has none of its own: the server's are the admin's to connect.
    let add = json!({ "redirect_uri": "http://chat.local/cb", "label": "Personal" });
    assert_eq!(call(&app, Method::POST, "/v1/google/accounts/authorize", None, Some(add)).await.0, StatusCode::CONFLICT);

    // Reading outside a run names the account too, or gets the main one.
    for (input, who) in [(json!({ "account": "personal" }), "at-home"), (json!({}), "at-corp")] {
        let (code, body) = call(&app, Method::POST, "/v1/tools/tasks_list_task_lists/call", Some(ALICE), Some(json!({ "input": input }))).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        assert_eq!(seen.lock().unwrap().last().unwrap().0, who);
    }
    assert_eq!(call(&app, Method::DELETE, &format!("/v1/google/accounts/{id}"), Some(ALICE), None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(google(&app, Some(ALICE)).await["accounts"], json!([]));
}

#[tokio::test]
async fn an_account_that_cannot_be_told_apart_is_refused() {
    let (base, _) = start().await;
    let app = app(vec![], &base).await;
    connect_both(&app, None).await;
    let private = |label: &str| json!({ "label": label, "client_id": "private", "client_secret": "s2" });
    for (body, code, expected, says) in [
        (private(""), "home-code", StatusCode::BAD_REQUEST, "label"),
        (private("a \"b\""), "home-code", StatusCode::BAD_REQUEST, "label"),
        (private("personal"), "home-code", StatusCode::CONFLICT, "already"),
        (private("ANA@corp.example"), "home-code", StatusCode::CONFLICT, "already"),
        (private("Other"), "home-code", StatusCode::CONFLICT, "ana@home.example is connected already"),
        (json!({ "label": "Other" }), "corp-code", StatusCode::CONFLICT, "ana@corp.example is connected already"),
        (json!({ "label": "Other", "client_id": "private" }), "", StatusCode::BAD_REQUEST, "go together"),
        (json!({ "label": "Other", "client_id": "private", "client_secret": "wrong" }), "", StatusCode::BAD_REQUEST, "doesn't accept this client"),
        (json!({ "id": "nope" }), "", StatusCode::NOT_FOUND, "no such"),
    ] {
        let (status, answer) = sign_in(&app, None, "accounts/authorize", body.clone(), code).await;
        assert_eq!(status, expected, "{body}: {answer}");
        assert!(answer["error"]["message"].as_str().unwrap().contains(says), "{body}: {answer}");
    }
    assert_eq!(google(&app, None).await["accounts"].as_array().unwrap().len(), 1);
}
