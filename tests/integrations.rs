//! Per-run tool selection, the tool catalog, and integrations set up through the admin API (the
//! model registry, a Brave Search key, "Connect Google") against local mocks of model servers,
//! Brave and Google.

mod common;

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use base64::Engine;
use cedar::store::Store;
use common::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const STANDARD: [&str; 7] = [
    "bash",
    "read_file",
    "write_file",
    "run_python",
    "read_document",
    "generate_pdf",
    "generate_chart",
];
const SECRET_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn tool_names(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

fn names(extra: &[&str]) -> Vec<String> {
    STANDARD
        .iter()
        .chain(extra)
        .map(|s| s.to_string())
        .collect()
}

fn group<'a>(catalog: &'a Value, id: &str) -> &'a Value {
    catalog["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == id)
        .unwrap_or_else(|| panic!("no group {id} in {catalog}"))
}

// -- tool selection ---------------------------------------------------------------------------

#[tokio::test]
async fn a_run_only_gets_and_can_only_call_the_tools_it_selects() {
    let app = TestApp::new(vec![
        Step::Reply(tool_use(
            "t1",
            "fetch_url",
            json!({ "url": "https://example.com" }),
        )),
        Step::Reply(text("done")),
    ])
    .await;
    let run = app
        .create_run_with(KEY_A, json!({ "prompt": "go", "tools": ["weather"] }))
        .await;
    assert_eq!(run["tools"], json!(["weather"]));
    let id = run["id"].as_str().unwrap();
    app.wait_status(KEY_A, id, "completed").await;

    let requests = app.llm.requests();
    assert_eq!(tool_names(&requests[0]), names(&["weather_forecast"]));
    let system = requests[0]["system"].as_str().unwrap();
    assert!(system.contains("use weather_forecast"), "{system}");
    assert!(!system.contains("fetch_url") && !system.contains("show_map"));
    assert!(!system.contains("show_recipe") && !system.contains("compare_stocks"));

    // The model asked for a tool outside the selection: it is as unknown as a made-up one.
    let result = &requests[1]["messages"].as_array().unwrap().last().unwrap()["content"][0];
    assert_eq!(result["is_error"], true);
    assert_eq!(result["content"], "unknown tool: fetch_url");
}

#[tokio::test]
async fn without_a_selection_every_tool_is_offered() {
    let app = TestApp::new(vec![Step::Reply(text("ok"))]).await;
    let run = app.create_run(KEY_A, "go").await;
    assert_eq!(run["tools"], Value::Null);
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed")
        .await;
    assert_eq!(
        tool_names(&app.llm.requests()[0]),
        names(&[
            "fetch_url",
            "download_file",
            "weather_forecast",
            "show_map",
            "show_recipe",
            "plan_trip",
            "compare_stocks",
            "suggest_follow_up",
            "ask_user",
            "report_limitation",
            "cedar_help",
            "remember",
            "forget",
            "recall",
            "records_list",
            "records_describe",
            "records_save",
            "records_lookup",
            "records_drop",
            "saved_actions"
        ])
    );
}

#[tokio::test]
async fn single_tools_can_be_selected_and_continuations_inherit_the_selection() {
    let app = TestApp::new(vec![Step::Repeat(text("ok"))]).await;
    let first = app
        .create_run_with(KEY_A, json!({ "prompt": "a", "tools": ["fetch_url"] }))
        .await;
    let first_id = first["id"].as_str().unwrap();
    app.wait_status(KEY_A, first_id, "completed").await;
    assert_eq!(tool_names(&app.llm.requests()[0]), names(&["fetch_url"]));

    let second = app
        .create_run_with(KEY_A, json!({ "prompt": "b", "parent_id": first_id }))
        .await;
    assert_eq!(second["tools"], json!(["fetch_url"]));
    let second_id = second["id"].as_str().unwrap();
    app.wait_status(KEY_A, second_id, "completed").await;

    // An explicit empty selection leaves only the sandbox tools.
    let third = app
        .create_run_with(
            KEY_A,
            json!({ "prompt": "c", "parent_id": second_id, "tools": [] }),
        )
        .await;
    assert_eq!(third["tools"], json!([]));
    app.wait_status(KEY_A, third["id"].as_str().unwrap(), "completed")
        .await;
    assert_eq!(tool_names(&app.llm.requests()[2]), names(&[]));
}

#[tokio::test]
async fn unknown_tools_are_rejected_but_groups_this_server_lacks_are_not() {
    let app = TestApp::new(vec![Step::Repeat(text("ok"))]).await;
    for bad in [json!(["nope"]), json!(["gmail_"]), json!(["calendar_x y"])] {
        let (status, body) = app
            .json(
                Method::POST,
                "/v1/runs",
                Some(KEY_A),
                Some(json!({ "prompt": "p", "tools": bad })),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
        assert!(body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown tool"));
    }
    let too_many: Vec<String> = (0..101).map(|_| "maps".to_string()).collect();
    let (status, _) = app
        .json(
            Method::POST,
            "/v1/runs",
            Some(KEY_A),
            Some(json!({ "prompt": "p", "tools": too_many })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // The browser and Gmail are off here, but a saved selection naming them still works.
    let run = app
        .create_run_with(
            KEY_A,
            json!({ "prompt": "p", "tools": ["maps", "browser", "gmail_send_message", "maps"] }),
        )
        .await;
    assert_eq!(
        run["tools"],
        json!(["browser", "gmail_send_message", "maps"])
    );
}

#[tokio::test]
async fn the_catalog_lists_every_group_and_why_some_are_missing() {
    let app = TestApp::with_env(vec![], &[("MAPS", "off")]).await;
    let (status, catalog) = app.get("/v1/tools", KEY_A).await;
    assert_eq!(status, StatusCode::OK);
    let ids: Vec<&str> = catalog["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "web_search",
            "web_fetch",
            "weather",
            "maps",
            "recipes",
            "transit",
            "flights",
            "stocks",
            "products",
            "ask_user",
            "follow_up",
            "feedback",
            "help",
            "memory",
            "records",
            "actions",
            "credentials",
            "skills",
            "browser",
            "computer",
            "transcription", "image_generation", "text_to_speech",
            "gmail",
            "calendar",
            "drive",
            "sheets",
            "slides",
            "tasks",
            "slack",
            "mcp",
            "custom"
        ]
    );
    assert_eq!(
        group(&catalog, "computer")["reason"],
        "Turned off on the server (COMPUTER=off)"
    );
    // Skills are on without SKILLS_DIR: an admin can choose the folder in Settings.
    assert_eq!(group(&catalog, "skills")["available"], true);
    assert_eq!(
        group(&catalog, "slack")["reason"],
        "Needs a Slack bot token"
    );
    let products = group(&catalog, "products");
    assert_eq!(products["available"], false);
    assert_eq!(
        products["reason"],
        "Needs a Brave Search or Best Buy API key"
    );

    assert_eq!(
        group(&catalog, "flights")["reason"],
        "Needs a SerpApi API key"
    );

    let search = group(&catalog, "web_search");
    assert_eq!(search["available"], false);
    assert_eq!(
        search["reason"],
        "Needs a SearXNG instance, or a Linkup or Brave Search API key"
    );
    assert_eq!(
        group(&catalog, "maps")["reason"],
        "Turned off on the server (MAPS=off)"
    );
    // Gmail and Calendar are on by default, waiting for an OAuth client.
    assert_eq!(
        group(&catalog, "gmail")["reason"],
        "Needs a Google OAuth client"
    );
    assert_eq!(group(&catalog, "custom")["reason"], "No TOOLS_DIR is set");

    let app = TestApp::with_env(vec![], &[("GMAIL", "off")]).await;
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    assert_eq!(
        group(&catalog, "gmail")["reason"],
        "Turned off on the server (GMAIL=off)"
    );
    assert_eq!(
        group(&catalog, "calendar")["reason"],
        "Needs a Google OAuth client"
    );
    let fetch = group(&catalog, "web_fetch");
    assert_eq!(fetch["available"], true);
    assert_eq!(fetch["tools"][0]["name"], "fetch_url");
    assert_eq!(fetch["tools"][0]["writes"], false);
    assert!(fetch.get("reason").is_none());

    let (status, _) = app.json(Method::GET, "/v1/tools", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

// -- admin: Brave Search ----------------------------------------------------------------------

/// A Brave Search mock that accepts one key.
async fn start_brave(valid_key: &'static str) -> String {
    async fn search(State(valid): State<&'static str>, headers: HeaderMap) -> impl IntoResponse {
        if headers["x-subscription-token"] == valid {
            let found = json!({ "title": "Found by Brave", "url": "https://c.example" });
            (StatusCode::OK, Json(json!({ "web": { "results": [found] } })))
        } else {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": { "detail": "bad key" } })),
            )
        }
    }
    let app = Router::new()
        .route("/search", get(search))
        .with_state(valid_key);
    format!("{}/search", serve(app).await)
}

fn admin_env<'a>(extra: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut env = vec![
        ("CEDAR_ADMIN_KEYS", KEY_B),
        ("CEDAR_SECRET_KEY", SECRET_KEY),
    ];
    env.extend_from_slice(extra);
    env
}

#[tokio::test]
async fn admin_routes_need_an_admin_key() {
    let app = TestApp::with_env(vec![], &admin_env(&[])).await;
    for (method, uri, body) in [
        (Method::GET, "/v1/admin/integrations", None),
        (Method::GET, "/v1/admin/models", None),
        (
            Method::PUT,
            "/v1/admin/models/m",
            Some(json!({ "base_url": "http://x", "model": "m" })),
        ),
        (Method::DELETE, "/v1/admin/models/m", None),
        (Method::GET, "/v1/admin/models/m/stats", None),
        (
            Method::POST,
            "/v1/admin/server-models",
            Some(json!({ "base_url": "http://x" })),
        ),
        (
            Method::PUT,
            "/v1/admin/integrations/web-search",
            Some(json!({ "engine": "brave" })),
        ),
        (
            Method::PUT,
            "/v1/admin/integrations/searxng",
            Some(json!({ "url": "http://x" })),
        ),
        (Method::DELETE, "/v1/admin/integrations/searxng", None),
        (
            Method::PUT,
            "/v1/admin/integrations/linkup",
            Some(json!({ "api_key": "k" })),
        ),
        (Method::DELETE, "/v1/admin/integrations/linkup", None),
        (
            Method::PUT,
            "/v1/admin/integrations/brave",
            Some(json!({ "api_key": "k" })),
        ),
        (Method::DELETE, "/v1/admin/integrations/brave", None),
        (
            Method::PUT,
            "/v1/admin/integrations/bestbuy",
            Some(json!({ "api_key": "k" })),
        ),
        (Method::DELETE, "/v1/admin/integrations/bestbuy", None),
        (
            Method::PUT,
            "/v1/admin/integrations/serpapi",
            Some(json!({ "api_key": "k" })),
        ),
        (Method::DELETE, "/v1/admin/integrations/serpapi", None),
        (
            Method::POST,
            "/v1/admin/integrations/google/authorize",
            Some(json!({ "redirect_uri": "http://x/cb" })),
        ),
        (Method::DELETE, "/v1/admin/integrations/google", None),
        (
            Method::PUT,
            "/v1/admin/integrations/google/client",
            Some(json!({ "client_id": "c", "client_secret": "s" })),
        ),
        (Method::DELETE, "/v1/admin/integrations/google/client", None),
        (Method::GET, "/v1/admin/settings", None),
        (
            Method::PUT,
            "/v1/admin/settings",
            Some(json!({ "max_image_side": 1024 })),
        ),
    ] {
        let (status, body) = app.json(method, uri, Some(KEY_A), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}: {body}");
        assert_eq!(body["error"]["code"], "forbidden");
    }
    let (status, _) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn a_brave_key_saved_by_an_admin_turns_web_search_on_without_a_restart() {
    let brave = start_brave("good-brave-key-9876").await;
    let brave: &'static str = Box::leak(brave.into_boxed_str());
    let store = Store::connect_memory().await.unwrap();
    let app = TestApp::build(
        store.clone(),
        ScriptedLlm::new(vec![Step::Repeat(text("ok"))]),
        FakeFactory::new(),
        &admin_env(&[("BRAVE_API_BASE_URL", brave)]),
    )
    .await;

    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(status["storage"], true);
    assert_eq!(status["brave"]["configured"], false);

    // A key Brave rejects is not saved.
    let (code, body) = app
        .json(
            Method::PUT,
            "/v1/admin/integrations/brave",
            Some(KEY_B),
            Some(json!({ "api_key": "wrong" })),
        )
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("rejected the API key"));

    let (code, body) = app
        .json(
            Method::PUT,
            "/v1/admin/integrations/brave",
            Some(KEY_B),
            Some(json!({ "api_key": " good-brave-key-9876 " })),
        )
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        body["brave"],
        json!({ "configured": true, "source": "ui", "last4": "9876" })
    );
    let (_, _, raw) = app
        .call(Method::GET, "/v1/admin/integrations", Some(KEY_B), None)
        .await;
    assert!(!raw.contains("good-brave-key"));

    let run = app.create_run(KEY_A, "search").await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed")
        .await;
    assert!(tool_names(&app.llm.requests()[0]).contains(&"web_search".to_string()));
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    assert_eq!(group(&catalog, "web_search")["available"], true);

    // A restarted server picks the saved key up again.
    let restarted = TestApp::build(
        store,
        ScriptedLlm::new(vec![]),
        FakeFactory::new(),
        &admin_env(&[("BRAVE_API_BASE_URL", brave)]),
    )
    .await;
    restarted.state.integrations.reload().await.unwrap();
    let (_, catalog) = restarted.get("/v1/tools", KEY_A).await;
    assert_eq!(group(&catalog, "web_search")["available"], true);

    let (code, _) = app
        .json(
            Method::DELETE,
            "/v1/admin/integrations/brave",
            Some(KEY_B),
            None,
        )
        .await;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    assert_eq!(group(&catalog, "web_search")["available"], false);
    let (code, _) = app
        .json(
            Method::DELETE,
            "/v1/admin/integrations/brave",
            Some(KEY_B),
            None,
        )
        .await;
    assert_eq!(code, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn keys_from_the_environment_or_without_storage_cannot_be_changed() {
    let app = TestApp::with_env(vec![], &admin_env(&[("BRAVE_API_KEY", "env-key-1111")])).await;
    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(
        status["brave"],
        json!({ "configured": true, "source": "env", "last4": "1111" })
    );
    let (code, body) = app
        .json(
            Method::PUT,
            "/v1/admin/integrations/brave",
            Some(KEY_B),
            Some(json!({ "api_key": "x" })),
        )
        .await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("environment"));

    let app = TestApp::with_env(vec![], &[("CEDAR_ADMIN_KEYS", KEY_B)]).await;
    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(status["storage"], false);
    let (code, body) = app
        .json(
            Method::PUT,
            "/v1/admin/integrations/brave",
            Some(KEY_B),
            Some(json!({ "api_key": "x" })),
        )
        .await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("CEDAR_SECRET_KEY"));
}

// -- admin: the engines of web_search ---------------------------------------------------------

/// Serves `app` on this computer, and gives its address.
async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// A Linkup mock that accepts one key, and its search endpoint.
async fn start_linkup(valid_key: &'static str) -> String {
    async fn search(State(valid): State<&'static str>, headers: HeaderMap) -> impl IntoResponse {
        if headers["authorization"] == format!("Bearer {valid}") {
            let found = json!({ "type": "text", "name": "Found by Linkup", "url": "https://a.example", "content": "" });
            (StatusCode::OK, Json(json!({ "results": [found] })))
        } else {
            (StatusCode::UNAUTHORIZED, Json(json!({ "message": "Unauthorized action" })))
        }
    }
    let app = Router::new().route("/v1/search", post(search)).with_state(valid_key);
    format!("{}/v1/search", serve(app).await)
}

/// A mock of a SearXNG instance that answers every search with `status`, and its address.
async fn start_searxng(status: StatusCode) -> String {
    let found = json!({ "title": "Found by SearXNG", "url": "https://b.example", "content": "" });
    let answer = (status, Json(json!({ "results": [found] })));
    serve(Router::new().route("/search", get(answer))).await
}

/// The steps of `runs` runs that search the web once each.
fn searches(runs: usize) -> Arc<ScriptedLlm> {
    let steps = (0..runs).flat_map(|_| {
        [
            Step::Reply(tool_use("t1", "web_search", json!({ "query": "cedar" }))),
            Step::Reply(text("done")),
        ]
    });
    ScriptedLlm::new(steps.collect())
}

/// What the search of the next of those runs brings back, as the model reads it.
async fn search(app: &TestApp) -> String {
    let run = app.create_run(KEY_A, "search").await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    let requests = app.llm.requests();
    let messages = requests.last().unwrap()["messages"].as_array().unwrap();
    messages.last().unwrap()["content"][0]["content"].as_str().unwrap().to_string()
}

async fn web_search_available(app: &TestApp) -> bool {
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    group(&catalog, "web_search")["available"].as_bool().unwrap()
}

/// Saves `body` as an admin, and gives the integrations' status that answers it.
async fn save(app: &TestApp, integration: &str, body: Value) -> Value {
    let uri = format!("/v1/admin/integrations/{integration}");
    let (code, status) = app.json(Method::PUT, &uri, Some(KEY_B), Some(body)).await;
    assert_eq!(code, StatusCode::OK, "{integration}: {status}");
    status
}

#[tokio::test]
async fn a_linkup_key_saved_by_an_admin_turns_web_search_on_without_a_restart() {
    let linkup = start_linkup("good-linkup-key-4321").await;
    let env = admin_env(&[("LINKUP_API_BASE_URL", &linkup)]);
    let store = Store::connect_memory().await.unwrap();
    let app = TestApp::build(store.clone(), searches(1), FakeFactory::new(), &env).await;
    let uri = "/v1/admin/integrations/linkup";
    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(status["linkup"], json!({ "configured": false, "source": null }));

    // A key Linkup rejects is not saved.
    let (code, body) = app.json(Method::PUT, uri, Some(KEY_B), Some(json!({ "api_key": "wrong" }))).await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("Linkup rejected the API key"), "{message}");
    assert!(!web_search_available(&app).await);

    let good = json!({ "api_key": " good-linkup-key-4321 " });
    let (code, body) = app.json(Method::PUT, uri, Some(KEY_B), Some(good)).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["linkup"], json!({ "configured": true, "source": "ui", "last4": "4321" }));
    assert!(!body.to_string().contains("good-linkup-key"));
    assert!(search(&app).await.contains("Found by Linkup"));

    // A restarted server picks the saved key up again.
    let restarted = TestApp::build(store, searches(1), FakeFactory::new(), &env).await;
    assert!(search(&restarted).await.contains("Found by Linkup"));

    let (code, _) = app.json(Method::DELETE, uri, Some(KEY_B), None).await;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert!(!web_search_available(&app).await);
    let (code, _) = app.json(Method::DELETE, uri, Some(KEY_B), None).await;
    assert_eq!(code, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_searxng_address_saved_by_an_admin_turns_web_search_on_without_a_restart() {
    let searxng = start_searxng(StatusCode::OK).await;
    // An address is no secret: it is kept without CEDAR_SECRET_KEY too.
    let env = [("CEDAR_ADMIN_KEYS", KEY_B)];
    let store = Store::connect_memory().await.unwrap();
    let app = TestApp::build(store.clone(), searches(1), FakeFactory::new(), &env).await;
    let uri = "/v1/admin/integrations/searxng";
    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(status["searxng"], json!({ "configured": false, "source": null }));

    // As copied from a browser, with what a search left behind.
    let typed = json!({ "url": format!(" {searxng}/?q=tree#results ") });
    let (code, body) = app.json(Method::PUT, uri, Some(KEY_B), Some(typed)).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["searxng"], json!({ "configured": true, "source": "ui", "url": searxng }));
    assert!(search(&app).await.contains("Found by SearXNG"));

    // A restarted server picks the saved address up again.
    let restarted = TestApp::build(store, searches(1), FakeFactory::new(), &env).await;
    assert!(search(&restarted).await.contains("Found by SearXNG"));

    let (code, _) = app.json(Method::DELETE, uri, Some(KEY_B), None).await;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert!(!web_search_available(&app).await);
    let (code, _) = app.json(Method::DELETE, uri, Some(KEY_B), None).await;
    assert_eq!(code, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_searxng_address_that_cannot_be_searched_is_refused_with_the_reason() {
    let no_json = start_searxng(StatusCode::FORBIDDEN).await;
    // Other services, at the address of a mistyped port.
    let page = serve(Router::new().fallback(|| async { "<!doctype html><title>Notes</title>" })).await;
    let api = serve(Router::new().fallback(|| async { Json(json!({ "status": "ok" })) })).await;
    // An instance whose engines all refuse its searches.
    let blocked = json!({ "results": [], "unresponsive_engines": [["brave", "too many requests"]] });
    let blocked = serve(Router::new().fallback(|| async { Json(blocked) })).await;
    let long = format!("http://127.0.0.1:1/{}", "a".repeat(500));
    let app = TestApp::with_env(vec![], &admin_env(&[])).await;
    let uri = "/v1/admin/integrations/searxng";
    for (url, reason) in [
        ("", "address of a SearXNG instance"),
        ("localhost:8888", "address of a SearXNG instance"),
        ("ftp://search.example", "address of a SearXNG instance"),
        (&long, "address of a SearXNG instance"),
        // It would be kept as it is, for any admin to read.
        ("http://me:secret@127.0.0.1:1", "must not carry a user or password"),
        // Nothing listens there.
        ("http://127.0.0.1:1", "could not reach SearXNG: "),
        (&no_json, "search.formats"),
        (&blocked, "brave (too many requests)"),
        (&page, "is not SearXNG's"),
        (&api, "is not SearXNG's"),
    ] {
        let (code, body) = app.json(Method::PUT, uri, Some(KEY_B), Some(json!({ "url": url }))).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{url}: {body}");
        let message = body["error"]["message"].as_str().unwrap();
        assert!(message.contains(reason), "{url}: {message}");
    }
    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(status["searxng"]["configured"], false);
}

#[tokio::test]
async fn what_the_environment_sets_up_for_web_search_cannot_be_changed_by_an_admin() {
    let env = admin_env(&[
        ("SEARXNG_URL", "http://me:secret@searxng.example"),
        ("LINKUP_API_KEY", "env-key-2222"),
    ]);
    let app = TestApp::with_env(vec![], &env).await;
    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    let searxng = json!({ "configured": true, "source": "env", "url": "http://searxng.example" });
    assert_eq!(status["searxng"], searxng);
    assert_eq!(status["linkup"], json!({ "configured": true, "source": "env", "last4": "2222" }));

    for (uri, body) in [
        ("/v1/admin/integrations/searxng", json!({ "url": "http://other.example" })),
        ("/v1/admin/integrations/linkup", json!({ "api_key": "other" })),
    ] {
        for (method, body) in [(Method::PUT, Some(body)), (Method::DELETE, None)] {
            let (code, body) = app.json(method.clone(), uri, Some(KEY_B), body).await;
            assert_eq!(code, StatusCode::CONFLICT, "{method} {uri}: {body}");
            let message = body["error"]["message"].as_str().unwrap();
            assert!(message.contains("environment"), "{method} {uri}: {message}");
        }
    }
}

#[tokio::test]
async fn an_admin_chooses_which_of_its_engines_web_search_uses() {
    let searxng = start_searxng(StatusCode::OK).await;
    let linkup = start_linkup("good-linkup-key-4321").await;
    let brave = start_brave("good-brave-key-9876").await;
    // One engine is set up by the environment: it can be chosen like the others.
    let env = admin_env(&[
        ("SEARXNG_URL", &searxng),
        ("LINKUP_API_BASE_URL", &linkup),
        ("BRAVE_API_BASE_URL", &brave),
    ]);
    let store = Store::connect_memory().await.unwrap();
    let app = TestApp::build(store, searches(4), FakeFactory::new(), &env).await;
    save(&app, "brave", json!({ "api_key": "good-brave-key-9876" })).await;
    let status = save(&app, "linkup", json!({ "api_key": "good-linkup-key-4321" })).await;

    // SearXNG goes first until an admin chooses.
    assert_eq!(status["web_search"], json!({ "engine": "searxng" }));
    assert!(search(&app).await.contains("Found by SearXNG"));

    for (engine, found) in [
        ("linkup", "Found by Linkup"),
        ("brave", "Found by Brave"),
        ("searxng", "Found by SearXNG"),
    ] {
        let status = save(&app, "web-search", json!({ "engine": engine })).await;
        assert_eq!(status["web_search"], json!({ "engine": engine }));
        assert!(search(&app).await.contains(found), "{engine}");
    }
}

#[tokio::test]
async fn without_a_secret_key_an_admin_can_choose_an_engine_but_not_save_a_linkup_key() {
    let searxng = start_searxng(StatusCode::OK).await;
    let brave = start_brave("good-brave-key-9876").await;
    let env = [
        ("CEDAR_ADMIN_KEYS", KEY_B),
        ("SEARXNG_URL", searxng.as_str()),
        ("BRAVE_API_KEY", "good-brave-key-9876"),
        ("BRAVE_API_BASE_URL", brave.as_str()),
    ];
    let store = Store::connect_memory().await.unwrap();
    let app = TestApp::build(store, searches(1), FakeFactory::new(), &env).await;
    save(&app, "web-search", json!({ "engine": "brave" })).await;
    assert!(search(&app).await.contains("Found by Brave"));

    let uri = "/v1/admin/integrations/linkup";
    let key = json!({ "api_key": "good-linkup-key-4321" });
    let (code, body) = app.json(Method::PUT, uri, Some(KEY_B), Some(key)).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("CEDAR_SECRET_KEY"), "{message}");
}

#[tokio::test]
async fn the_chosen_engine_is_kept_and_another_stands_in_while_it_is_not_set_up() {
    let linkup = start_linkup("good-linkup-key-4321").await;
    let brave = start_brave("good-brave-key-9876").await;
    let env = admin_env(&[("LINKUP_API_BASE_URL", &linkup), ("BRAVE_API_BASE_URL", &brave)]);
    let store = Store::connect_memory().await.unwrap();
    let app = TestApp::build(store.clone(), searches(1), FakeFactory::new(), &env).await;
    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(status["web_search"], json!({ "engine": null }));
    save(&app, "linkup", json!({ "api_key": "good-linkup-key-4321" })).await;

    // Only an engine that is set up can be chosen.
    let uri = "/v1/admin/integrations/web-search";
    let brave_chosen = json!({ "engine": "brave" });
    let (code, body) = app.json(Method::PUT, uri, Some(KEY_B), Some(brave_chosen.clone())).await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["message"], "Brave Search is not set up");

    let brave_key = json!({ "api_key": "good-brave-key-9876" });
    let status = save(&app, "brave", brave_key.clone()).await;
    assert_eq!(status["web_search"], json!({ "engine": "linkup" }));
    save(&app, "web-search", brave_chosen).await;

    // A restarted server keeps the choice.
    let restarted = TestApp::build(store, searches(1), FakeFactory::new(), &env).await;
    assert!(search(&restarted).await.contains("Found by Brave"));

    // Without Brave's key Linkup stands in, until there is a key again.
    let (code, _) = app
        .json(Method::DELETE, "/v1/admin/integrations/brave", Some(KEY_B), None)
        .await;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(status["web_search"], json!({ "engine": "linkup" }));
    assert!(search(&app).await.contains("Found by Linkup"));
    let status = save(&app, "brave", brave_key).await;
    assert_eq!(status["web_search"], json!({ "engine": "brave" }));
}

// -- admin: Best Buy --------------------------------------------------------------------------

/// A Best Buy Products API mock that accepts one key, as its `apiKey` query parameter.
async fn start_bestbuy(valid_key: &'static str) -> String {
    async fn products(
        State(valid): State<&'static str>,
        axum::extract::Query(params): axum::extract::Query<HashMap<String, String>>,
    ) -> impl IntoResponse {
        if params.get("apiKey").map(String::as_str) == Some(valid) {
            (StatusCode::OK, Json(json!({ "total": 0, "products": [] })))
        } else {
            (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": { "message": "The provided API Key is invalid." } })),
            )
        }
    }
    // The search filter follows `/products` in parentheses, so no route matches it.
    let app = Router::new().fallback(products).with_state(valid_key);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/products", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

#[tokio::test]
async fn a_best_buy_key_saved_by_an_admin_turns_product_search_on_without_a_restart() {
    let api = start_bestbuy("good-bestbuy-key-4321").await;
    let api: &'static str = Box::leak(api.into_boxed_str());
    let store = Store::connect_memory().await.unwrap();
    let app = TestApp::build(
        store.clone(),
        ScriptedLlm::new(vec![Step::Repeat(text("ok"))]),
        FakeFactory::new(),
        &admin_env(&[("PRODUCTS_API_URL", api)]),
    )
    .await;

    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(
        status["bestbuy"],
        json!({ "configured": false, "source": null, "enabled": true })
    );
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    assert_eq!(group(&catalog, "products")["available"], false);

    // A key Best Buy rejects is not saved.
    let (code, body) = app
        .json(
            Method::PUT,
            "/v1/admin/integrations/bestbuy",
            Some(KEY_B),
            Some(json!({ "api_key": "wrong" })),
        )
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Best Buy rejected the API key"),
        "{body}"
    );

    let (code, body) = app
        .json(
            Method::PUT,
            "/v1/admin/integrations/bestbuy",
            Some(KEY_B),
            Some(json!({ "api_key": " good-bestbuy-key-4321 " })),
        )
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        body["bestbuy"],
        json!({ "configured": true, "source": "ui", "last4": "4321", "enabled": true })
    );
    let (_, _, raw) = app
        .call(Method::GET, "/v1/admin/integrations", Some(KEY_B), None)
        .await;
    assert!(!raw.contains("good-bestbuy-key"));

    let run = app.create_run(KEY_A, "which headphones?").await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed")
        .await;
    let request = &app.llm.requests()[0];
    assert!(tool_names(request).contains(&"search_products".to_string()));
    assert!(request["system"]
        .as_str()
        .unwrap()
        .contains("use search_products"));
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    assert_eq!(group(&catalog, "products")["available"], true);

    // A restarted server picks the saved key up again.
    let restarted = TestApp::build(
        store,
        ScriptedLlm::new(vec![]),
        FakeFactory::new(),
        &admin_env(&[("PRODUCTS_API_URL", api)]),
    )
    .await;
    let (_, catalog) = restarted.get("/v1/tools", KEY_A).await;
    assert_eq!(group(&catalog, "products")["available"], true);

    let (code, _) = app
        .json(
            Method::DELETE,
            "/v1/admin/integrations/bestbuy",
            Some(KEY_B),
            None,
        )
        .await;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    assert_eq!(group(&catalog, "products")["available"], false);
    let (code, _) = app
        .json(
            Method::DELETE,
            "/v1/admin/integrations/bestbuy",
            Some(KEY_B),
            None,
        )
        .await;
    assert_eq!(code, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_best_buy_key_from_the_environment_or_with_products_off_is_reported() {
    let app = TestApp::with_env(
        vec![],
        &admin_env(&[("BESTBUY_API_KEY", "env-bestbuy-2222")]),
    )
    .await;
    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(
        status["bestbuy"],
        json!({ "configured": true, "source": "env", "last4": "2222", "enabled": true })
    );
    let (code, body) = app
        .json(
            Method::PUT,
            "/v1/admin/integrations/bestbuy",
            Some(KEY_B),
            Some(json!({ "api_key": "x" })),
        )
        .await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("environment"));

    let app = TestApp::with_env(vec![], &admin_env(&[("PRODUCTS", "off")])).await;
    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(status["bestbuy"]["enabled"], false);
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    assert_eq!(
        group(&catalog, "products")["reason"],
        "Turned off on the server (PRODUCTS=off)"
    );
}

// -- admin: Google ----------------------------------------------------------------------------

#[derive(Default)]
struct GoogleMock {
    forms: Mutex<Vec<HashMap<String, String>>>,
}

/// Gmail's MCP server, for what lists its tools.
async fn gmail_mcp(headers: HeaderMap, Json(body): Json<Value>) -> axum::response::Response {
    assert_eq!(headers["authorization"], "Bearer at");
    let result = match body["method"].as_str().unwrap() {
        "initialize" => json!({ "protocolVersion": body["params"]["protocolVersion"], "capabilities": { "tools": {} },
            "serverInfo": { "name": "gmail", "version": "1" } }),
        "tools/list" => json!({ "tools": [
            { "name": "search_threads", "inputSchema": { "type": "object" }, "annotations": { "readOnlyHint": true } },
            { "name": "create_draft", "inputSchema": { "type": "object" } },
        ] }),
        "notifications/initialized" => return StatusCode::ACCEPTED.into_response(),
        _ => return Json(json!({ "jsonrpc": "2.0", "id": body["id"], "error": { "code": -32601, "message": "no such method" } })).into_response(),
    };
    Json(json!({ "jsonrpc": "2.0", "id": body["id"], "result": result })).into_response()
}

/// Google's token endpoint, at the URL returned, and Gmail's MCP server at `/mcp` beside it.
async fn start_google() -> (String, Arc<GoogleMock>) {
    async fn token(
        State(mock): State<Arc<GoogleMock>>,
        Form(form): Form<HashMap<String, String>>,
    ) -> impl IntoResponse {
        mock.forms.lock().unwrap().push(form.clone());
        if form.get("client_id").map(String::as_str) != Some("client-1") {
            return (
                StatusCode::UNAUTHORIZED,
                Json(
                    json!({ "error": "invalid_client", "error_description": "The OAuth client was not found." }),
                ),
            );
        }
        if form.get("refresh_token").is_some_and(|t| t == "rt-secret") {
            return (StatusCode::OK, Json(json!({ "access_token": "at", "expires_in": 3600 })));
        }
        if form.get("code").map(String::as_str) != Some("good-code") {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "invalid_grant", "error_description": "Bad Request" })),
            );
        }
        let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"email":"ana@example.com"}"#);
        (
            StatusCode::OK,
            Json(json!({
                "access_token": "at", "expires_in": 3600, "refresh_token": "rt-secret",
                "id_token": format!("h.{claims}.s"),
                "scope": "openid email https://www.googleapis.com/auth/gmail.readonly",
            })),
        )
    }
    let mock = Arc::new(GoogleMock::default());
    let app = Router::new()
        .route("/token", post(token))
        .route("/mcp", post(gmail_mcp))
        .with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/token", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, mock)
}

fn state_param(url: &str) -> String {
    reqwest::Url::parse(url)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .to_string()
}

#[tokio::test]
async fn connecting_google_stores_the_account_and_turns_gmail_on() {
    let (token_url, mock) = start_google().await;
    let mcp_url: &'static str = Box::leak(token_url.replace("/token", "/mcp").into_boxed_str());
    let token_url: &'static str = Box::leak(token_url.into_boxed_str());
    let app = TestApp::with_env(
        vec![],
        &admin_env(&[
            ("GMAIL", "on"),
            ("CALENDAR", "off"),
            ("GOOGLE_CLIENT_ID", "client-1"),
            ("GOOGLE_CLIENT_SECRET", "client-secret"),
            ("GOOGLE_TOKEN_URL", token_url),
            ("GMAIL_MCP_URL", mcp_url),
        ]),
    )
    .await;

    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    assert_eq!(
        group(&catalog, "gmail")["reason"],
        "No Google account is connected"
    );
    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(status["google"]["enabled"], true);
    assert_eq!(status["google"]["configured"], false);
    assert_eq!(
        status["google"]["services"],
        json!(["gmail", "drive", "sheets", "slides", "tasks"])
    );
    assert_eq!(
        status["google"]["client"],
        json!({ "configured": true, "source": "env", "client_id": "client-1" })
    );
    // The client from the environment can't be changed here.
    let (code, _) = app
        .json(
            Method::PUT,
            "/v1/admin/integrations/google/client",
            Some(KEY_B),
            Some(json!({ "client_id": "client-2", "client_secret": "s" })),
        )
        .await;
    assert_eq!(code, StatusCode::CONFLICT);

    let authorize = |redirect: &str| {
        app.json(
            Method::POST,
            "/v1/admin/integrations/google/authorize",
            Some(KEY_B),
            Some(json!({ "redirect_uri": redirect })),
        )
    };
    let (code, _) = authorize("javascript:alert(1)").await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, body) = authorize("http://chat.local/api/oauth/google/callback").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let url = body["url"].as_str().unwrap();
    assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
    let params: HashMap<String, String> = reqwest::Url::parse(url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    assert_eq!(params["client_id"], "client-1");
    assert_eq!(params["access_type"], "offline");
    assert_eq!(
        params["redirect_uri"],
        "http://chat.local/api/oauth/google/callback"
    );
    assert!(params["scope"].contains("gmail.readonly"));
    let state = state_param(url);

    let callback = |state: &str, code: &str| {
        app.json(
            Method::POST,
            "/v1/admin/integrations/google/callback",
            Some(KEY_B),
            Some(json!({ "state": state, "code": code })),
        )
    };
    let (code, _) = callback("forged", "good-code").await;
    assert_eq!(code, StatusCode::BAD_REQUEST);

    let (code, body) = callback(&state, "good-code").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["account"], "ana@example.com");
    let form = mock.forms.lock().unwrap().last().cloned().unwrap();
    assert_eq!(form["grant_type"], "authorization_code");
    assert_eq!(form["client_secret"], "client-secret");
    assert_eq!(
        form["redirect_uri"],
        "http://chat.local/api/oauth/google/callback"
    );

    // The state works once.
    let (code, _) = callback(&state, "good-code").await;
    assert_eq!(code, StatusCode::BAD_REQUEST);

    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(status["google"]["configured"], true);
    assert_eq!(status["google"]["source"], "ui");
    assert_eq!(status["google"]["account"], "ana@example.com");
    assert!(!status.to_string().contains("rt-secret"));
    // The mock's consent granted gmail.readonly only; the status says what a reconnect would add.
    assert_eq!(
        status["google"]["missing_scopes"],
        json!([
            "https://www.googleapis.com/auth/gmail.compose",
            "https://www.googleapis.com/auth/calendar.readonly",
            "https://www.googleapis.com/auth/calendar.events",
            "https://www.googleapis.com/auth/tasks",
            "https://www.googleapis.com/auth/drive.readonly",
            "https://www.googleapis.com/auth/drive.file",
        ])
    );
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    let gmail = group(&catalog, "gmail");
    assert_eq!(gmail["available"], true, "{gmail}");
    let draft = gmail["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "gmail_create_draft")
        .unwrap();
    assert_eq!(draft["writes"], true);

    // A code Google refuses reports why.
    let (_, body) = authorize("http://chat.local/cb").await;
    let (code, body) = callback(&state_param(body["url"].as_str().unwrap()), "bad").await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Bad Request"));

    let (code, _) = app
        .json(
            Method::DELETE,
            "/v1/admin/integrations/google",
            Some(KEY_B),
            None,
        )
        .await;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    assert_eq!(group(&catalog, "gmail")["available"], false);
}

#[tokio::test]
async fn a_google_client_saved_by_an_admin_lets_the_account_be_connected() {
    let (token_url, mock) = start_google().await;
    let token_url: &'static str = Box::leak(token_url.into_boxed_str());
    let app = TestApp::with_env(
        vec![],
        &admin_env(&[("CALENDAR", "off"), ("GOOGLE_TOKEN_URL", token_url)]),
    )
    .await;

    // Nothing is set up: the tools wait for a client, and connecting says so.
    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(status["google"]["enabled"], true);
    assert_eq!(
        status["google"]["services"],
        json!(["gmail", "drive", "sheets", "slides", "tasks"])
    );
    assert_eq!(status["google"]["configured"], false);
    assert_eq!(
        status["google"]["client"],
        json!({ "configured": false, "source": null })
    );
    let (code, body) = app
        .json(
            Method::POST,
            "/v1/admin/integrations/google/authorize",
            Some(KEY_B),
            Some(json!({ "redirect_uri": "http://127.0.0.1:13000/api/oauth/google/callback" })),
        )
        .await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("no Google OAuth client"));

    let put_client = |id: &str, secret: &str| {
        app.json(
            Method::PUT,
            "/v1/admin/integrations/google/client",
            Some(KEY_B),
            Some(json!({ "client_id": id, "client_secret": secret })),
        )
    };
    // Checked with Google first: an unknown client is refused with Google's reason.
    let (code, body) = put_client("client-9", "nope").await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("The OAuth client was not found"));
    let (code, _) = put_client("", "s").await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, _) = put_client("client 1", "s").await;
    assert_eq!(code, StatusCode::BAD_REQUEST);

    let (code, status) = put_client(" client-1 ", " client-secret ").await;
    assert_eq!(code, StatusCode::OK, "{status}");
    assert_eq!(
        status["google"]["client"],
        json!({ "configured": true, "source": "ui", "client_id": "client-1" })
    );
    assert_eq!(status["google"]["configured"], false);
    assert!(!status.to_string().contains("client-secret"));
    let check = mock.forms.lock().unwrap().last().cloned().unwrap();
    assert_eq!(check["client_secret"], "client-secret");
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    assert_eq!(
        group(&catalog, "gmail")["reason"],
        "No Google account is connected"
    );

    // Now the account connects through the saved client.
    let (code, body) = app
        .json(
            Method::POST,
            "/v1/admin/integrations/google/authorize",
            Some(KEY_B),
            Some(json!({ "redirect_uri": "http://127.0.0.1:13000/api/oauth/google/callback" })),
        )
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let url = body["url"].as_str().unwrap();
    assert!(url.contains("client_id=client-1"));
    let (code, body) = app
        .json(
            Method::POST,
            "/v1/admin/integrations/google/callback",
            Some(KEY_B),
            Some(json!({ "state": state_param(url), "code": "good-code" })),
        )
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["account"], "ana@example.com");
    let form = mock.forms.lock().unwrap().last().cloned().unwrap();
    assert_eq!(form["client_id"], "client-1");
    assert_eq!(form["client_secret"], "client-secret");
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    assert_eq!(group(&catalog, "gmail")["available"], true);
    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(status["google"]["account"], "ana@example.com");

    // Saving the same client again keeps the account; a different one disconnects it.
    let (code, status) = put_client("client-1", "client-secret").await;
    assert_eq!(code, StatusCode::OK, "{status}");
    assert_eq!(status["google"]["configured"], true);

    // Removing the client takes the account with it.
    let (code, _) = app
        .json(
            Method::DELETE,
            "/v1/admin/integrations/google/client",
            Some(KEY_B),
            None,
        )
        .await;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(status["google"]["client"]["configured"], false);
    assert_eq!(status["google"]["configured"], false);
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    assert_eq!(group(&catalog, "gmail")["available"], false);
    assert_eq!(
        group(&catalog, "gmail")["reason"],
        "Needs a Google OAuth client"
    );
    let (code, _) = app
        .json(
            Method::DELETE,
            "/v1/admin/integrations/google/client",
            Some(KEY_B),
            None,
        )
        .await;
    assert_eq!(code, StatusCode::NOT_FOUND);

    // Without CEDAR_SECRET_KEY nothing can be saved.
    let app = TestApp::with_env(vec![], &[("CEDAR_ADMIN_KEYS", KEY_B)]).await;
    let (code, body) = app
        .json(
            Method::PUT,
            "/v1/admin/integrations/google/client",
            Some(KEY_B),
            Some(json!({ "client_id": "client-1", "client_secret": "s" })),
        )
        .await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
}

// -- defaults and the model registry ----------------------------------------------------------

#[tokio::test]
async fn defaults_are_reported_to_any_key() {
    let app = TestApp::with_env(vec![], &[("SYSTEM_PROMPT", "Be terse.")]).await;
    let (status, body) = app.get("/v1/defaults", KEY_A).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["system"], "Be terse.");
    assert_eq!(body["model"], TEST_MODEL);
    assert_eq!(body["model_id"], TEST_MODEL);
    assert_eq!(body["max_turns_cap"], 10);
}

#[tokio::test]
async fn attached_images_are_downscaled_to_the_admins_max_image_side() {
    let b64 = base64::engine::general_purpose::STANDARD;
    let app = TestApp::with_env(vec![Step::Repeat(text("a photo"))], &admin_env(&[])).await;
    let (status, settings) = app.get("/v1/admin/settings", KEY_B).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        settings,
        json!({
            "max_image_side": null,
            "sandbox_idle_minutes": null,
            "sandbox_runtime": null,
            "run_timeout_secs": null,
            "computer_runtime": null,
            "computer_enabled": false,
            "native_computer_supported": false,
            "model_selection": false,
            "openshell_supported": cfg!(not(windows)),
            "openshell_blocked_by_encryption": false,
            "server_os": std::env::consts::OS,
            "skills_dir": null,
            "defaults": {
                "sandbox_runtime": "docker",
                "computer_runtime": "docker",
                "max_image_side": 1568, "min_max_image_side": 256, "max_max_image_side": 8192,
                "sandbox_idle_minutes": 10, "max_sandbox_idle_minutes": 1440,
                "run_timeout_secs": 600, "min_run_timeout_secs": 60, "max_run_timeout_secs": 86400,
                "model_selection": false,
                "skills_dir": null,
            },
        })
    );
    let put = |side: Value| {
        app.json(
            Method::PUT,
            "/v1/admin/settings",
            Some(KEY_B),
            Some(json!({ "max_image_side": side })),
        )
    };
    let (status, body) = put(json!(100)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = put(json!(512)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["max_image_side"], 512);
    let (_, defaults) = app.get("/v1/defaults", KEY_A).await;
    assert_eq!(defaults["attachments"]["max_image_side"], 512);

    let mut png = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        2000,
        1000,
        image::Rgb([9, 99, 199]),
    ))
    .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
    .unwrap();
    let photo = json!({ "name": "photo.png", "media_type": "image/png", "data": b64.encode(&png) });
    let run = app
        .create_run_with(
            KEY_A,
            json!({ "prompt": "what is this?", "attachments": [photo] }),
        )
        .await;
    let id = run["id"].as_str().unwrap().to_string();
    app.wait_status(KEY_A, &id, "completed").await;

    // The model sees, and the workspace holds, the smaller image, renamed for its new format.
    let block = &app.llm.requests()[0]["messages"][0]["content"][0];
    assert_eq!(block["title"], "photo.jpg");
    assert_eq!(block["source"]["media_type"], "image/jpeg");
    let small = b64
        .decode(block["source"]["data"].as_str().unwrap())
        .unwrap();
    let img = image::load_from_memory(&small).unwrap();
    assert_eq!((img.width(), img.height()), (512, 256));
    {
        let created = app.factory.created.lock().unwrap();
        let files = created[0].1.files.lock().unwrap();
        assert_eq!(files.get("attachments/photo.jpg"), Some(&small));
        assert!(!files.contains_key("attachments/photo.png"));
    }

    // `null` goes back to the default.
    let (_, body) = put(Value::Null).await;
    assert_eq!(body["max_image_side"], Value::Null);
    let (_, defaults) = app.get("/v1/defaults", KEY_A).await;
    assert_eq!(defaults["attachments"]["max_image_side"], 1568);
}

#[tokio::test]
async fn an_admin_sets_the_run_time_limit() {
    let app = TestApp::with_env(vec![], &admin_env(&[("RUN_TIMEOUT_SECS", "900")])).await;
    let put = |body: Value| app.json(Method::PUT, "/v1/admin/settings", Some(KEY_B), Some(body));
    let (_, body) = app.get("/v1/admin/settings", KEY_B).await;
    assert_eq!(body["run_timeout_secs"], Value::Null);
    assert_eq!(body["defaults"]["run_timeout_secs"], 900, "the default is RUN_TIMEOUT_SECS");
    for out_of_range in [json!(59), json!(86_401), json!(0)] {
        let (status, body) = put(json!({ "run_timeout_secs": out_of_range })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("run_timeout_secs"));
    }
    let (status, body) = put(json!({ "run_timeout_secs": 3600 })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["run_timeout_secs"], 3600);
    // Other settings leave it alone; `null` goes back to RUN_TIMEOUT_SECS.
    let (_, body) = put(json!({ "sandbox_idle_minutes": 5 })).await;
    assert_eq!(body["run_timeout_secs"], 3600);
    let (_, body) = put(json!({ "run_timeout_secs": null })).await;
    assert_eq!(body["run_timeout_secs"], Value::Null);
    assert_eq!(
        cedar::manager::saved_run_timeout_secs(&app.state.store)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn an_admin_sets_how_long_an_idle_sandbox_keeps_running() {
    let app = TestApp::with_env(vec![], &admin_env(&[])).await;
    let put = |body: Value| app.json(Method::PUT, "/v1/admin/settings", Some(KEY_B), Some(body));
    let (status, body) = put(json!({ "sandbox_idle_minutes": 5000 })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("sandbox_idle_minutes"));
    // Nothing is saved when any field is refused.
    let (status, body) = put(json!({ "max_image_side": 512, "sandbox_idle_minutes": 5000 })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        app.get("/v1/admin/settings", KEY_B).await.1["max_image_side"],
        Value::Null
    );

    let (status, body) = put(json!({ "sandbox_idle_minutes": 30, "max_image_side": 512 })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (
            body["sandbox_idle_minutes"].clone(),
            body["max_image_side"].clone()
        ),
        (json!(30), json!(512))
    );
    assert_eq!(
        cedar::manager::idle_minutes(&app.state.store)
            .await
            .unwrap(),
        30
    );

    // A field left out keeps its value; `null` goes back to the default.
    let (_, body) = put(json!({ "max_image_side": null })).await;
    assert_eq!(
        (
            body["sandbox_idle_minutes"].clone(),
            body["max_image_side"].clone()
        ),
        (json!(30), Value::Null)
    );
    let (_, body) = put(json!({ "sandbox_idle_minutes": 0 })).await;
    assert_eq!(
        body["sandbox_idle_minutes"], 0,
        "0 pauses as soon as a turn ends"
    );
    let (_, body) = put(json!({ "sandbox_idle_minutes": null })).await;
    assert_eq!(body["sandbox_idle_minutes"], Value::Null);
    assert_eq!(
        cedar::manager::idle_minutes(&app.state.store)
            .await
            .unwrap(),
        10
    );
}

#[tokio::test]
async fn an_admin_turns_openshell_on_for_the_next_runs_sandboxes() {
    let app = TestApp::with_env(
        vec![
            Step::Reply(text("one")),
            Step::Reply(text("two")),
            Step::Reply(text("three")),
        ],
        &admin_env(&[]),
    )
    .await;
    cedar::manager::set_idle_minutes(&app.state.store, Some(30))
        .await
        .unwrap();
    let put = |body: Value| app.json(Method::PUT, "/v1/admin/settings", Some(KEY_B), Some(body));
    let runtime = |run: &Value| run["id"].as_str().unwrap().to_string();
    let started = |events: &[SseEvent]| {
        events
            .iter()
            .find(|e| e.data["type"] == "run.started")
            .unwrap()
            .data["data"]["sandbox"]["runtime"]
            .clone()
    };

    // Docker by default.
    let first = app.create_run(KEY_A, "1").await;
    app.wait_status(KEY_A, &runtime(&first), "completed").await;
    let events = app.events(KEY_A, &runtime(&first), None).await;
    assert_eq!(started(&events), "docker");

    let (status, body) = put(json!({ "sandbox_runtime": "podman" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // Without a gateway that answers, nothing is switched.
    app.factory
        .openshell_down
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (status, body) =
        put(json!({ "sandbox_runtime": "openshell", "sandbox_idle_minutes": 5 })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let message = body["error"]["message"].as_str().unwrap();
    if cfg!(windows) {
        assert!(message.contains("Windows"), "{message}");
        return;
    }
    assert!(message.contains("gateway is not answering"), "{message}");
    let (_, body) = app.get("/v1/admin/settings", KEY_B).await;
    assert_eq!(
        (
            body["sandbox_runtime"].clone(),
            body["sandbox_idle_minutes"].clone()
        ),
        (Value::Null, json!(30))
    );
    app.factory
        .openshell_down
        .store(false, std::sync::atomic::Ordering::SeqCst);

    let (status, body) = put(json!({ "sandbox_runtime": "openshell" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["sandbox_runtime"], "openshell");

    // The conversation's kept Docker sandbox is replaced by an OpenShell one on the same workspace.
    let second = app
        .create_run_with(KEY_A, json!({ "prompt": "2", "parent_id": first["id"] }))
        .await;
    let done = app.wait_status(KEY_A, &runtime(&second), "completed").await;
    assert_eq!(done["workspace_reused"], true);
    let events = app.events(KEY_A, &runtime(&second), None).await;
    assert_eq!(started(&events), "openshell");
    assert_eq!(app.factory.created.lock().unwrap().len(), 2);
    assert!(app
        .factory
        .sandbox(0)
        .destroyed
        .load(std::sync::atomic::Ordering::SeqCst));
    assert!(app.factory.sandbox(1).openshell);

    // Off again: Docker is the default, so nothing is saved.
    let (_, body) = put(json!({ "sandbox_runtime": "docker" })).await;
    assert_eq!(body["sandbox_runtime"], Value::Null);
    let third = app
        .create_run_with(KEY_A, json!({ "prompt": "3", "parent_id": second["id"] }))
        .await;
    app.wait_status(KEY_A, &runtime(&third), "completed").await;
    assert!(!app.factory.sandbox(2).openshell);
}

#[tokio::test]
async fn with_encryption_on_openshell_cannot_be_chosen_and_says_why() {
    let app = TestApp::with_env(vec![Step::Repeat(text("ok"))], &admin_env(&[])).await;
    let put = |body: Value| app.json(Method::PUT, "/v1/admin/settings", Some(KEY_B), Some(body));
    app.factory
        .sealing
        .store(true, std::sync::atomic::Ordering::SeqCst);

    let (_, settings) = app.get("/v1/admin/settings", KEY_B).await;
    assert_eq!(settings["openshell_blocked_by_encryption"], true);
    let (status, body) = put(json!({ "sandbox_runtime": "openshell" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let message = body["error"]["message"].as_str().unwrap();
    if !cfg!(windows) {
        assert!(message.contains("encryption is on"), "{message}");
    }
    let (_, settings) = app.get("/v1/admin/settings", KEY_B).await;
    assert_eq!(settings["sandbox_runtime"], Value::Null);
    // Docker can still be chosen (it is what runs anyway).
    let (status, body) = put(json!({ "sandbox_runtime": "docker" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn turning_encryption_on_turns_a_chosen_openshell_off() {
    let store = cedar::store::Store::connect("sqlite::memory:").await.unwrap();
    let openshell = Some(cedar::sandbox::Runtime::OpenShell);
    cedar::sandbox::set_runtime(&store, openshell).await.unwrap();
    // Without encryption the choice stays.
    assert!(!cedar::sandbox::openshell_off_for_encryption(&store, false).await.unwrap());
    assert_eq!(cedar::sandbox::saved_runtime(&store).await.unwrap(), openshell);
    // With it, sandboxes go back to Docker, and stay there once encryption is off again.
    assert!(cedar::sandbox::openshell_off_for_encryption(&store, true).await.unwrap());
    assert_eq!(cedar::sandbox::saved_runtime(&store).await.unwrap(), None);
    assert!(!cedar::sandbox::openshell_off_for_encryption(&store, true).await.unwrap());
}

#[derive(Default)]
struct ModelServer {
    /// The headers and body of every chat-completions request.
    completions: Mutex<Vec<(HeaderMap, Value)>>,
}

/// An OpenAI-compatible model server that lists `m-1` and, when `key` is set, wants it. Its
/// replies say `answer`.
async fn start_model_server(
    key: Option<&'static str>,
    answer: &'static str,
) -> (String, Arc<ModelServer>) {
    async fn models(
        State((key, _, _)): State<(Option<&'static str>, &'static str, Arc<ModelServer>)>,
        headers: HeaderMap,
    ) -> impl IntoResponse {
        let presented = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(String::from);
        if key.is_some_and(|k| presented != Some(format!("Bearer {k}"))) {
            return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "no" })));
        }
        (
            StatusCode::OK,
            Json(json!({ "object": "list", "data": [{ "id": "m-1", "object": "model" }] })),
        )
    }
    async fn completions(
        State((_, answer, server)): State<(Option<&'static str>, &'static str, Arc<ModelServer>)>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> Json<Value> {
        server.completions.lock().unwrap().push((headers, body));
        Json(
            json!({ "choices": [{ "message": { "role": "assistant", "content": answer }, "finish_reason": "stop" }],
                     "usage": { "prompt_tokens": 3, "completion_tokens": 2 } }),
        )
    }
    // What llama-server answers at /metrics with --metrics, to the key it was started with.
    async fn metrics(
        State((key, _, _)): State<(Option<&'static str>, &'static str, Arc<ModelServer>)>,
        headers: HeaderMap,
    ) -> impl IntoResponse {
        let presented = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(String::from);
        if key.is_some_and(|k| presented != Some(format!("Bearer {k}"))) {
            return (StatusCode::UNAUTHORIZED, String::new());
        }
        (
            StatusCode::OK,
            "llamacpp:tokens_predicted_total 2048\nllamacpp:predicted_tokens_seconds 41.25\n\
             llamacpp:requests_processing 1\n"
                .to_string(),
        )
    }
    let server = Arc::new(ModelServer::default());
    let app = Router::new()
        .route("/metrics", get(metrics))
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(completions))
        .with_state((key, answer, server.clone()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), server)
}

/// A test app whose model clients are real ones built from the registry, as in `main.rs`. The
/// registry starts as `store` has it (empty for a fresh one).
async fn app_with_real_llm_on(store: Store, env: &[(&str, &str)]) -> TestApp {
    let clients = Arc::new(cedar::llm::LlmRouter::new());
    let factory = FakeFactory::new();
    let browsers = Arc::new(FakeBrowserFactory::default());
    let state = cedar::api::AppState::with_browsers(
        test_config(env),
        store,
        clients.clone(),
        factory.clone(),
        browsers.clone(),
    )
    .unwrap();
    state.integrations.attach_router(clients);
    state.integrations.reload().await.unwrap();
    TestApp {
        router: cedar::api::router(state.clone()),
        state,
        llm: ScriptedLlm::new(vec![]),
        factory,
        browsers,
        computers: Arc::default(),
    }
}

async fn app_with_real_llm(env: &[(&str, &str)]) -> TestApp {
    app_with_real_llm_on(Store::connect_memory().await.unwrap(), env).await
}

async fn put_model(app: &TestApp, id: &str, body: Value) -> (StatusCode, Value) {
    let uri = format!("/v1/admin/models/{id}");
    app.json(Method::PUT, &uri, Some(KEY_B), Some(body)).await
}

#[tokio::test]
async fn an_admin_registers_a_model_with_its_server_and_key() {
    let (server_url, server) = start_model_server(Some("llm-key"), "from the new server").await;
    let app = app_with_real_llm(&admin_env(&[])).await;

    // Nothing is registered: runs are refused, and the lists are empty.
    let (_, status) = app.get("/v1/admin/integrations", KEY_B).await;
    assert_eq!(status["models"], 0);
    assert_eq!(
        app.get("/v1/admin/models", KEY_B).await.1["models"],
        json!([])
    );
    assert_eq!(
        app.get("/v1/models", KEY_A).await.1,
        json!({ "models": [], "model_selection": false })
    );
    let (code, body) = app
        .json(
            Method::POST,
            "/v1/runs",
            Some(KEY_A),
            Some(json!({ "prompt": "x" })),
        )
        .await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");

    // Nothing listening there.
    let (code, body) = put_model(
        &app,
        "gpu",
        json!({ "base_url": "http://127.0.0.1:1", "model": "m-1" }),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("could not reach"),
        "{body}"
    );
    // The server wants a key.
    let (code, body) = put_model(
        &app,
        "gpu",
        json!({ "base_url": server_url, "model": "m-1" }),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]["message"].as_str().unwrap().contains("401"),
        "{body}"
    );
    for (id, body) in [
        ("gpu", json!({ "base_url": "not a url", "model": "m-1" })),
        (
            "gpu",
            json!({ "base_url": "http://user:pw@box:8000/v1", "model": "m-1" }),
        ),
        ("gpu", json!({ "base_url": server_url, "model": "" })),
        (
            "gpu",
            json!({ "base_url": server_url, "model": "two\nlines" }),
        ),
        ("GPU", json!({ "base_url": server_url, "model": "m-1" })),
        (
            "gpu",
            json!({ "base_url": server_url, "model": "m-1", "bogus": 1 }),
        ),
        (
            "gpu",
            json!({ "base_url": server_url, "model": "m-1", "reasoning_levels": ["lo w"] }),
        ),
        (
            "gpu",
            json!({ "base_url": server_url, "model": "m-1", "reasoning_levels": ["low"], "default_reasoning": "high" }),
        ),
        (
            "gpu",
            json!({ "base_url": server_url, "model": "m-1", "max_tokens": 0 }),
        ),
        (
            "gpu",
            json!({ "base_url": server_url, "model": "m-1", "max_tokens": 2_000_000 }),
        ),
        (
            "gpu",
            json!({ "base_url": server_url, "model": "m-1", "context_window": 100 }),
        ),
    ] {
        let (code, resp) = put_model(&app, id, body.clone()).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{body} -> {resp}");
    }

    // The path defaults to /v1; the first entry is the default model.
    let (code, body) = put_model(
        &app,
        "gpu",
        json!({ "base_url": server_url, "model": " m-1 ", "api_key": "llm-key", "label": "GPU box",
                "reasoning_levels": ["none", "high"], "multimodal": true }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["id"], "gpu");
    assert_eq!(body["label"], "GPU box");
    assert_eq!(body["model"], "m-1");
    assert_eq!(body["base_url"], format!("{server_url}/v1"));
    assert_eq!(body["api_key_set"], true);
    assert_eq!(body["is_default"], true);
    assert_eq!(body["reasoning_levels"], json!(["none", "high"]));
    assert_eq!(body["default_reasoning"], Value::Null);
    assert_eq!(body["multimodal"], true);
    assert_eq!(
        body["max_tokens"], 16384,
        "a new entry gets the default reply limit"
    );
    assert_eq!(body["listed_models"], json!(["m-1"]));
    let (_, _, raw) = app
        .call(Method::GET, "/v1/admin/models", Some(KEY_B), None)
        .await;
    assert!(!raw.contains("llm-key"));
    assert_eq!(
        app.get("/v1/models", KEY_A).await.1["models"][0],
        json!({ "id": "gpu", "label": "GPU box", "model": "m-1", "is_default": true,
                "reasoning_levels": ["none", "high"], "default_reasoning": null, "multimodal": true, "video": false,
                "max_tokens": 16384, "context_window": null, "price": null })
    );

    // The next run talks to the server, with its key and the level asked for.
    let run = app
        .create_run_with(KEY_A, json!({ "prompt": "hello", "reasoning": "high" }))
        .await;
    assert_eq!(run["model_id"], "gpu");
    let done = app
        .wait_status(KEY_A, run["id"].as_str().unwrap(), "completed")
        .await;
    assert_eq!(done["final_text"], "from the new server");
    let (headers, body) = server.completions.lock().unwrap()[0].clone();
    assert_eq!(headers["authorization"], "Bearer llm-key");
    assert_eq!(body["model"], "m-1");
    assert_eq!(body["reasoning_effort"], "high");
    assert_eq!(body["max_tokens"], 16384);

    // Changing the entry without api_key keeps the saved key; absent levels stay too.
    let (code, body) = put_model(
        &app,
        "gpu",
        json!({ "base_url": format!("{server_url}/v1/"), "model": "m-1" }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["api_key_set"], true);
    assert_eq!(body["label"], "GPU box");
    assert_eq!(body["reasoning_levels"], json!(["none", "high"]));
    assert_eq!(body["multimodal"], true, "absent keeps the saved value");
    let (code, body) = put_model(
        &app,
        "gpu",
        json!({ "base_url": server_url, "model": "m-1", "multimodal": false, "max_tokens": 2048 }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["multimodal"], false);
    assert_eq!(body["max_tokens"], 2048);
    let (code, body) = put_model(
        &app,
        "gpu",
        json!({ "base_url": server_url, "model": "m-1" }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["max_tokens"], 2048, "absent keeps the saved limit");
    // The next model call takes the entry's new limit.
    let run = app
        .create_run_with(KEY_A, json!({ "prompt": "again" }))
        .await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed")
        .await;
    let (_, body) = server.completions.lock().unwrap().last().unwrap().clone();
    assert_eq!(body["max_tokens"], 2048);
    // A context window an admin gives is kept, and absent keeps it.
    let (code, body) = put_model(
        &app,
        "gpu",
        json!({ "base_url": server_url, "model": "m-1", "context_window": 32768 }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["context_window"], 32768);
    let (_, body) = put_model(&app, "gpu", json!({ "base_url": server_url, "model": "m-1" })).await;
    assert_eq!(body["context_window"], 32768, "absent keeps the saved window");
    // An empty api_key removes it (and the server then refuses the check).
    let (code, body) = put_model(
        &app,
        "gpu",
        json!({ "base_url": server_url, "model": "m-1", "api_key": "" }),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");

    let (code, _) = app
        .json(Method::DELETE, "/v1/admin/models/gpu", Some(KEY_B), None)
        .await;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (code, _) = app
        .json(Method::DELETE, "/v1/admin/models/gpu", Some(KEY_B), None)
        .await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(
        app.get("/v1/admin/models", KEY_B).await.1["models"],
        json!([])
    );
    assert!(!app
        .state
        .store
        .has_secret("model_api_key:gpu")
        .await
        .unwrap());

    let (code, _) = app
        .json(
            Method::PUT,
            "/v1/admin/models/gpu",
            Some(KEY_A),
            Some(json!({ "base_url": server_url, "model": "m-1" })),
        )
        .await;
    assert_eq!(code, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_models_server_says_how_fast_it_writes() {
    let app = app_with_real_llm(&admin_env(&[])).await;
    let (llama_url, _llama) = start_model_server(Some("llm-key"), "hi").await;
    let (status, _) = put_model(
        &app,
        "llama",
        json!({ "base_url": llama_url, "model": "m-1", "api_key": "llm-key" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Read from /metrics beside the API, with the model's key.
    let (status, stats) = app.get("/v1/admin/models/llama/stats", KEY_B).await;
    assert_eq!(status, StatusCode::OK, "{stats}");
    assert_eq!(stats["available"], true);
    assert_eq!(stats["server"], "llama.cpp");
    assert_eq!(stats["generated_tokens"], 2048);
    assert_eq!(stats["generation_tokens_per_second"], 41.25);
    assert_eq!(stats["requests_processing"], 1);
    assert_eq!(stats["prompt_tokens"], Value::Null);

    // A server with no such page: nothing to show, and no error.
    let (plain_url, _plain) = start_model_server_answering(StatusCode::OK).await;
    let (status, _) = put_model(&app, "plain", json!({ "base_url": plain_url, "model": "m-1" })).await;
    assert_eq!(status, StatusCode::OK);
    let (status, stats) = app.get("/v1/admin/models/plain/stats", KEY_B).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stats, json!({ "available": false }));

    let (status, _) = app.get("/v1/admin/models/nope/stats", KEY_B).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_admin_lists_a_servers_models_before_registering_one() {
    let (server_url, _) = start_model_server(Some("llm-key"), "hi").await;
    let app = app_with_real_llm(&admin_env(&[])).await;
    let list = |body: Value| {
        let app = &app;
        async move {
            app.json(
                Method::POST,
                "/v1/admin/server-models",
                Some(KEY_B),
                Some(body),
            )
            .await
        }
    };

    // The server wants a key; nothing listening; a malformed address.
    let (code, body) = list(json!({ "base_url": server_url })).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]["message"].as_str().unwrap().contains("401"),
        "{body}"
    );
    let (code, body) = list(json!({ "base_url": "http://127.0.0.1:1" })).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("could not reach"),
        "{body}"
    );
    let (code, _) = list(json!({ "base_url": "not a url" })).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);

    // With the key, the names come back with the address as it would be stored. Nothing is saved.
    let (code, body) = list(json!({ "base_url": server_url, "api_key": "llm-key" })).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "base_url": format!("{server_url}/v1"), "models": ["m-1"] })
    );
    assert_eq!(
        app.get("/v1/admin/models", KEY_B).await.1["models"],
        json!([])
    );

    // A registered model's saved key is used when none is typed.
    let (code, body) = put_model(
        &app,
        "gpu",
        json!({ "base_url": server_url, "model": "m-1", "api_key": "llm-key" }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let (code, body) = list(json!({ "base_url": server_url, "id": "gpu" })).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["models"], json!(["m-1"]));
    let (code, _) = list(json!({ "base_url": server_url, "id": "other" })).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn each_model_has_its_own_server_levels_and_default() {
    let (url_a, server_a) = start_model_server(None, "from a").await;
    let (url_b, server_b) = start_model_server(None, "from b").await;
    let app = app_with_real_llm(&admin_env(&[])).await;

    let (code, a) = put_model(
        &app,
        "a",
        json!({ "base_url": url_a, "model": "m-1", "reasoning_levels": ["none", "high"], "default_reasoning": "high" }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{a}");
    assert_eq!(a["is_default"], true);
    let (code, b) = put_model(
        &app,
        "b",
        json!({ "base_url": url_b, "model": "m-1", "is_default": true }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{b}");
    assert_eq!(b["is_default"], true);
    let (_, list) = app.get("/v1/admin/models", KEY_B).await;
    assert_eq!(list["models"][0]["id"], "a");
    assert_eq!(list["models"][0]["is_default"], false);
    assert_eq!(list["models"][1]["id"], "b");
    assert_eq!(app.get("/v1/defaults", KEY_A).await.1["model_id"], "b");

    // Unnamed: the default. Named: its own server, with its default level.
    let run = app.create_run(KEY_A, "hello").await;
    assert_eq!(run["model_id"], "b");
    let done = app
        .wait_status(KEY_A, run["id"].as_str().unwrap(), "completed")
        .await;
    assert_eq!(done["final_text"], "from b");
    let run = app
        .create_run_with(KEY_A, json!({ "prompt": "hello", "model": "a" }))
        .await;
    assert_eq!(run["reasoning"], "high");
    let done = app
        .wait_status(KEY_A, run["id"].as_str().unwrap(), "completed")
        .await;
    assert_eq!(done["final_text"], "from a");
    assert_eq!(
        server_a.completions.lock().unwrap()[0].1["reasoning_effort"],
        "high"
    );
    assert_eq!(
        server_b.completions.lock().unwrap()[0]
            .1
            .get("reasoning_effort"),
        None
    );
    // Both entries name m-1, so the name alone is ambiguous.
    let (code, body) = app
        .json(
            Method::POST,
            "/v1/runs",
            Some(KEY_A),
            Some(json!({ "prompt": "x", "model": "m-1" })),
        )
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");

    // Removing the default hands it to the first remaining entry.
    let (code, _) = app
        .json(Method::DELETE, "/v1/admin/models/b", Some(KEY_B), None)
        .await;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(app.get("/v1/defaults", KEY_A).await.1["model_id"], "a");
    // A run on the removed model fails at its next call rather than hanging.
    let (code, body) = app
        .json(
            Method::POST,
            "/v1/runs",
            Some(KEY_A),
            Some(json!({ "prompt": "x", "model": "b" })),
        )
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn an_api_key_needs_the_secret_key_but_a_model_without_one_does_not() {
    let (url, _server) = start_model_server(None, "ok").await;
    let app = app_with_real_llm(&[("CEDAR_ADMIN_KEYS", KEY_B)]).await;
    let (code, body) = put_model(
        &app,
        "m",
        json!({ "base_url": url, "model": "m-1", "api_key": "k" }),
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("CEDAR_SECRET_KEY"));
    let (code, body) = put_model(&app, "m", json!({ "base_url": url, "model": "m-1" })).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["api_key_set"], false);
    let run = app.create_run(KEY_A, "hello").await;
    let done = app
        .wait_status(KEY_A, run["id"].as_str().unwrap(), "completed")
        .await;
    assert_eq!(done["final_text"], "ok");
}

#[tokio::test]
async fn a_model_server_saved_by_an_earlier_version_becomes_the_default_entry() {
    let store = Store::connect_memory().await.unwrap();
    let key: [u8; 32] = hex::decode(SECRET_KEY).unwrap().try_into().unwrap();
    let secrets = cedar::secrets::SecretStore::new(store.clone(), &key);
    secrets
        .put(
            "llm_base_url",
            "http://gpu:9000/v1",
            &json!({ "base_url": "http://gpu:9000/v1", "models": ["m-1"] }),
        )
        .await
        .unwrap();
    secrets
        .put("llm_api_key", "old-key", &json!({ "last4": "-key" }))
        .await
        .unwrap();
    secrets
        .put(
            "llm_model",
            "deepseek-ai/DeepSeek-V4-Flash",
            &json!({ "model": "deepseek-ai/DeepSeek-V4-Flash" }),
        )
        .await
        .unwrap();

    let app = app_with_real_llm_on(store.clone(), &admin_env(&[])).await;
    let (_, list) = app.get("/v1/admin/models", KEY_B).await;
    let entry = &list["models"][0];
    assert_eq!(list["models"].as_array().unwrap().len(), 1);
    assert_eq!(entry["id"], "default");
    assert_eq!(entry["label"], "Default");
    assert_eq!(entry["model"], "deepseek-ai/DeepSeek-V4-Flash");
    assert_eq!(entry["base_url"], "http://gpu:9000/v1");
    assert_eq!(entry["api_key_set"], true);
    assert_eq!(entry["is_default"], true);
    assert_eq!(
        entry["reasoning_levels"],
        json!(["none", "low", "high", "max"])
    );
    assert_eq!(entry["multimodal"], false);
    assert_eq!(entry["listed_models"], json!(["m-1"]));
    for old in ["llm_base_url", "llm_api_key", "llm_model"] {
        assert!(!store.has_secret(old).await.unwrap(), "{old} is gone");
    }
    assert_eq!(
        secrets
            .get("model_api_key:default")
            .await
            .unwrap()
            .as_deref(),
        Some("old-key")
    );

    // A restart doesn't make a second one.
    let again = app_with_real_llm_on(store, &admin_env(&[])).await;
    assert_eq!(
        again.get("/v1/admin/models", KEY_B).await.1["models"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// A model server that lists `m-1` and answers every chat completion with `status`, counting them.
async fn start_model_server_answering(status: StatusCode) -> (String, Arc<Mutex<u32>>) {
    let asked = Arc::new(Mutex::new(0));
    let count = asked.clone();
    let app = Router::new()
        .route(
            "/v1/models",
            get(|| async { Json(json!({ "data": [{ "id": "m-1" }] })) }),
        )
        .route(
            "/v1/chat/completions",
            post(move || {
                *count.lock().unwrap() += 1;
                async move { (status, Json(json!({ "error": { "message": "this model takes text only" } }))) }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), asked)
}

#[tokio::test]
async fn a_model_saved_with_detect_images_is_tried_with_an_image_once() {
    let (server_url, server) = start_model_server(None, "ok").await;
    let app = app_with_real_llm(&admin_env(&[])).await;
    let spec = json!({ "base_url": format!("{server_url}/v1"), "model": "m-1", "detect_images": true });

    // A server that answers a prompt with an image: the model takes images.
    let (code, saved) = put_model(&app, "m", spec.clone()).await;
    assert_eq!(code, StatusCode::OK, "{saved}");
    assert_eq!(saved["multimodal"], true);
    assert_eq!(saved["images_checked"], "tested");
    let asked = server.completions.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].1["max_tokens"], 1);
    assert_eq!(asked[0].1["messages"][0]["content"][1]["type"], "image_url");

    // Saved again as it is (the desktop app registers at every launch): not asked again.
    let (_, again) = put_model(&app, "m", spec).await;
    assert_eq!(again["multimodal"], true);
    assert!(again.get("images_checked").is_none(), "{again}");
    assert_eq!(server.completions.lock().unwrap().len(), 1);

    // Told outright, nothing is tried.
    let (_, told) = put_model(
        &app,
        "told",
        json!({ "base_url": format!("{server_url}/v1"), "model": "m-1", "multimodal": false, "detect_images": true }),
    )
    .await;
    assert_eq!(told["multimodal"], false);
    assert_eq!(server.completions.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_model_that_refuses_the_image_is_text_only_and_one_that_cannot_be_asked_is_reported() {
    let app = app_with_real_llm(&admin_env(&[])).await;

    let (text_only, asked) = start_model_server_answering(StatusCode::BAD_REQUEST).await;
    let (code, saved) = put_model(
        &app,
        "text",
        json!({ "base_url": format!("{text_only}/v1"), "model": "m-1", "detect_images": true }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{saved}");
    assert_eq!(saved["multimodal"], false);
    assert_eq!(saved["images_checked"], "tested");
    assert_eq!(*asked.lock().unwrap(), 1);

    // An error of the server's own says nothing about images: saved as text only, and said so.
    let (broken, _) = start_model_server_answering(StatusCode::INTERNAL_SERVER_ERROR).await;
    let (code, saved) = put_model(
        &app,
        "broken",
        json!({ "base_url": format!("{broken}/v1"), "model": "m-1", "detect_images": true }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{saved}");
    assert_eq!(saved["multimodal"], false);
    assert_eq!(saved["images_checked"], "failed");

    // What a list of known models says is taken without asking the model.
    let (listed, asked) = start_model_server_answering(StatusCode::BAD_REQUEST).await;
    let (_, saved) = put_model(
        &app,
        "listed",
        json!({ "base_url": format!("{listed}/v1"), "model": "m-1", "detect_images": true, "images_hint": true }),
    )
    .await;
    assert_eq!(saved["multimodal"], true);
    assert_eq!(saved["images_checked"], "list");
    assert_eq!(*asked.lock().unwrap(), 0);

    // Without detect_images nothing is tried and a new entry is text only, as before.
    let (plain, asked) = start_model_server_answering(StatusCode::OK).await;
    let (_, saved) = put_model(&app, "plain", json!({ "base_url": format!("{plain}/v1"), "model": "m-1" })).await;
    assert_eq!(saved["multimodal"], false);
    assert_eq!(*asked.lock().unwrap(), 0);
}

// -- a user's own Google account ----------------------------------------------------------------

const ALICE: &str = "0190a7c0-0000-7000-8000-00000000000a";
const BOB: &str = "0190a7c0-0000-7000-8000-00000000000b";

/// One request with the service key `KEY_A`, for `user` when given.
async fn for_user(app: &TestApp, method: Method, uri: &str, user: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let mut req = axum::http::Request::builder().method(method).uri(uri).header("authorization", format!("Bearer {KEY_A}"));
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

/// Connect a Google account as `user` (or, with `None`, the server's as the admin): the URL to
/// go to, then what Google sends back.
async fn connect_google(app: &TestApp, user: Option<&str>) {
    let (code, body) = match user {
        Some(_) => for_user(app, Method::POST, "/v1/google/authorize", user, Some(json!({ "redirect_uri": "http://chat.local/cb" }))).await,
        None => app.json(Method::POST, "/v1/admin/integrations/google/authorize", Some(KEY_B), Some(json!({ "redirect_uri": "http://chat.local/cb" }))).await,
    };
    assert_eq!(code, StatusCode::OK, "{body}");
    let state = state_param(body["url"].as_str().unwrap());
    // Carried back by the service itself, without the user: the state says whose it is.
    let (code, body) = match user {
        Some(_) => for_user(app, Method::POST, "/v1/google/callback", None, Some(json!({ "state": state, "code": "good-code" }))).await,
        None => app.json(Method::POST, "/v1/admin/integrations/google/callback", Some(KEY_B), Some(json!({ "state": state, "code": "good-code" }))).await,
    };
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["account"], "ana@example.com");
}

#[tokio::test]
async fn each_user_connects_a_google_account_of_their_own() {
    let (token_url, _mock) = start_google().await;
    let mcp_url: &'static str = Box::leak(token_url.replace("/token", "/mcp").into_boxed_str());
    let token_url: &'static str = Box::leak(token_url.into_boxed_str());
    let app = TestApp::with_env(
        vec![Step::Reply(text("for alice")), Step::Reply(text("for bob"))],
        &admin_env(&[
            ("CEDAR_SERVICE_KEYS", KEY_A),
            ("GMAIL", "on"),
            ("CALENDAR", "off"),
            ("GOOGLE_CLIENT_ID", "client-1"),
            ("GOOGLE_CLIENT_SECRET", "client-secret"),
            ("GOOGLE_TOKEN_URL", token_url),
            ("GMAIL_MCP_URL", mcp_url),
        ]),
    )
    .await;
    let gmail = |catalog: &Value| group(catalog, "gmail")["available"].as_bool().unwrap();

    // The admin connects the server's account: the key's runs have Gmail, a user's don't.
    connect_google(&app, None).await;
    assert!(gmail(&for_user(&app, Method::GET, "/v1/tools", None, None).await.1));
    let (_, catalog) = for_user(&app, Method::GET, "/v1/tools", Some(ALICE), None).await;
    assert!(!gmail(&catalog));
    assert_eq!(group(&catalog, "gmail")["reason"], "No Google account is connected");
    let (code, status) = for_user(&app, Method::GET, "/v1/google", Some(ALICE), None).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!((status["available"].as_bool(), status["connected"].as_bool(), status["server"].as_bool()), (Some(true), Some(false), Some(false)));
    // The key itself has no account of its own to connect: its runs use the server's.
    let (_, status) = for_user(&app, Method::GET, "/v1/google", None, None).await;
    assert_eq!((status["server"].as_bool(), status["connected"].as_bool(), status["account"].as_str()), (Some(true), Some(true), Some("ana@example.com")));
    assert_eq!(for_user(&app, Method::POST, "/v1/google/authorize", None, Some(json!({ "redirect_uri": "http://chat.local/cb" }))).await.0, StatusCode::CONFLICT);
    assert_eq!(for_user(&app, Method::DELETE, "/v1/google", None, None).await.0, StatusCode::CONFLICT);

    // Alice connects hers: she has Gmail, Bob still doesn't.
    connect_google(&app, Some(ALICE)).await;
    assert!(gmail(&for_user(&app, Method::GET, "/v1/tools", Some(ALICE), None).await.1));
    assert!(!gmail(&for_user(&app, Method::GET, "/v1/tools", Some(BOB), None).await.1));
    let (_, status) = for_user(&app, Method::GET, "/v1/google", Some(ALICE), None).await;
    assert_eq!((status["connected"].as_bool(), status["account"].as_str()), (Some(true), Some("ana@example.com")));
    assert!(!status.to_string().contains("rt-secret"));
    assert!(!status["missing_scopes"].as_array().unwrap().is_empty());
    assert_eq!(for_user(&app, Method::GET, "/v1/google", Some(BOB), None).await.1["connected"], false);

    // The model is offered what its run's owner has.
    let offered = |request: &Value| request["tools"].as_array().unwrap().iter().any(|t| t["name"].as_str().unwrap().starts_with("gmail_"));
    for user in [ALICE, BOB] {
        let (code, run) = for_user(&app, Method::POST, "/v1/runs", Some(user), Some(json!({ "prompt": "check my mail" }))).await;
        assert_eq!(code, StatusCode::ACCEPTED, "{run}");
        let uri = format!("/v1/runs/{}", run["id"].as_str().unwrap());
        for _ in 0..500 {
            if for_user(&app, Method::GET, &uri, Some(user), None).await.1["status"] == "completed" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }
    let requests = app.llm.requests();
    assert_eq!(requests.iter().map(offered).collect::<Vec<_>>(), [true, false]);

    // A sign-in for the server's account isn't finished by a key that is no admin, and the
    // attempt doesn't use it up.
    let (_, body) = app.json(Method::POST, "/v1/admin/integrations/google/authorize", Some(KEY_B), Some(json!({ "redirect_uri": "http://chat.local/cb" }))).await;
    let state = state_param(body["url"].as_str().unwrap());
    let finish = json!({ "state": state, "code": "good-code" });
    assert_eq!(for_user(&app, Method::POST, "/v1/google/callback", None, Some(finish.clone())).await.0, StatusCode::FORBIDDEN);
    assert_eq!(app.json(Method::POST, "/v1/admin/integrations/google/callback", Some(KEY_B), Some(finish)).await.0, StatusCode::OK);

    // Disconnecting is one's own too, and leaves the server's account alone.
    assert_eq!(for_user(&app, Method::DELETE, "/v1/google", Some(BOB), None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(for_user(&app, Method::DELETE, "/v1/google", Some(ALICE), None).await.0, StatusCode::NO_CONTENT);
    assert!(!gmail(&for_user(&app, Method::GET, "/v1/tools", Some(ALICE), None).await.1));
    assert!(gmail(&for_user(&app, Method::GET, "/v1/tools", None, None).await.1));
}

/// The accounts were connected through the client; a different client, or none, ends them.
#[tokio::test]
async fn changing_the_google_client_disconnects_every_users_account() {
    let (token_url, _mock) = start_google().await;
    let token_url: &'static str = Box::leak(token_url.into_boxed_str());
    let app = TestApp::with_env(vec![], &admin_env(&[("CEDAR_SERVICE_KEYS", KEY_A), ("GMAIL", "on"), ("GOOGLE_TOKEN_URL", token_url)])).await;
    // Before a client is set up, a user is told why they can't connect.
    let (_, status) = for_user(&app, Method::GET, "/v1/google", Some(ALICE), None).await;
    assert_eq!(status["available"], false);
    assert!(status["reason"].as_str().unwrap().contains("OAuth client"), "{status}");
    assert_eq!(for_user(&app, Method::POST, "/v1/google/authorize", Some(ALICE), Some(json!({ "redirect_uri": "http://chat.local/cb" }))).await.0, StatusCode::CONFLICT);

    let (code, body) = app.json(Method::PUT, "/v1/admin/integrations/google/client", Some(KEY_B), Some(json!({ "client_id": "client-1", "client_secret": "s" }))).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    connect_google(&app, Some(ALICE)).await;
    assert_eq!(for_user(&app, Method::GET, "/v1/google", Some(ALICE), None).await.1["connected"], true);

    assert_eq!(app.json(Method::DELETE, "/v1/admin/integrations/google/client", Some(KEY_B), None).await.0, StatusCode::NO_CONTENT);
    let (_, status) = for_user(&app, Method::GET, "/v1/google", Some(ALICE), None).await;
    assert_eq!((status["available"].as_bool(), status["connected"].as_bool()), (Some(false), Some(false)));
    assert_eq!(group(&for_user(&app, Method::GET, "/v1/tools", Some(ALICE), None).await.1, "gmail")["available"], false);
}
