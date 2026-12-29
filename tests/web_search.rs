//! The `web_search` tool against local mocks of the Brave Search API, of a SearXNG instance and
//! of the Linkup API.

mod common;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use common::*;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

struct Mock {
    /// (status, body); the last entry repeats once the queue is down to one.
    responses: Mutex<VecDeque<(u16, Value)>>,
    /// The GET requests, with their query.
    seen: Mutex<Vec<(HeaderMap, HashMap<String, String>)>>,
    /// The POST requests, with their JSON body.
    posted: Mutex<Vec<(HeaderMap, Value)>>,
}

impl Mock {
    fn answer(&self) -> (StatusCode, Json<Value>) {
        let mut queue = self.responses.lock().unwrap();
        let (status, body) = if queue.len() > 1 {
            queue.pop_front().unwrap()
        } else {
            queue.front().cloned().unwrap()
        };
        (StatusCode::from_u16(status).unwrap(), Json(body))
    }
}

async fn handler(
    State(mock): State<Arc<Mock>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    mock.seen.lock().unwrap().push((headers, params));
    mock.answer()
}

async fn post_handler(
    State(mock): State<Arc<Mock>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    mock.posted.lock().unwrap().push((headers, body));
    mock.answer()
}

/// A mock answering at `path`, and its address without the path.
async fn serve(path: &str, responses: Vec<(u16, Value)>) -> (String, Arc<Mock>) {
    let mock = Arc::new(Mock {
        responses: Mutex::new(responses.into()),
        seen: Mutex::new(vec![]),
        posted: Mutex::new(vec![]),
    });
    let app = Router::new()
        .route(path, get(handler).post(post_handler))
        .with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, mock)
}

/// A mock of Brave, and its search endpoint.
async fn start(responses: Vec<(u16, Value)>) -> (String, Arc<Mock>) {
    let (url, mock) = serve("/res/v1/web/search", responses).await;
    (format!("{url}/res/v1/web/search"), mock)
}

/// A mock of a SearXNG instance, and its address.
async fn start_searxng(responses: Vec<(u16, Value)>) -> (String, Arc<Mock>) {
    serve("/search", responses).await
}

/// A mock of Linkup, and its search endpoint.
async fn start_linkup(responses: Vec<(u16, Value)>) -> (String, Arc<Mock>) {
    let (url, mock) = serve("/v1/search", responses).await;
    (format!("{url}/v1/search"), mock)
}

/// What Linkup answers for `"outputType": "searchResults"`: text results, a publication day for
/// some, and image results, which `web_search` leaves out.
fn linkup_results() -> Value {
    json!({ "results": [
        { "type": "text", "name": "Rust 1.90", "url": "https://blog.rust-lang.org/1.90",
          "content": "Release notes", "favicon": "", "publishedAt": "2026-12-21" },
        { "type": "image", "name": "The Rust logo", "url": "https://rust-lang.org/logo.svg" },
        { "type": "text", "name": "Rust", "url": "https://rust-lang.org", "content": "",
          "favicon": "" },
        { "type": "text", "name": "Crates", "url": "https://crates.io", "content": "The registry",
          "favicon": "" },
    ] })
}

/// What SearXNG answers with `format=json`, cut down to the fields cedar reads: a publication
/// time for some results only, and a list of the engines that did not answer.
fn searxng_results() -> Value {
    json!({ "query": "rust release", "results": [
        { "title": "Rust 1.90", "url": "https://blog.rust-lang.org/1.90", "content": "Release notes",
          "publishedDate": "2026-12-21T09:30:00", "engine": "bing news" },
        { "title": "Rust", "url": "https://rust-lang.org", "content": "", "publishedDate": null,
          "engine": "google cse" },
        { "title": "Crates", "url": "https://crates.io", "content": "The registry",
          "engine": "google cse" },
    ], "unresponsive_engines": [["duckduckgo", "CAPTCHA"]] })
}

/// The first two results of SearXNG or of Linkup as the model sees them: dated by their day.
const FORMATTED_DATED: &str =
    "[1] Rust 1.90\n   https://blog.rust-lang.org/1.90 (2026-12-21)\n   Release notes\n\n\
                         [2] Rust\n   https://rust-lang.org";

fn results() -> Value {
    json!({ "web": { "results": [
        { "title": "Rust <strong>1.90</strong>", "url": "https://blog.rust-lang.org/1.90",
          "description": "Release notes", "age": "3 days ago" },
        { "title": "Rust", "url": "https://rust-lang.org" },
    ] } })
}

/// What the model sees: each result numbered as a source it can cite as [n].
const FORMATTED: &str =
    "[1] Rust 1.90\n   https://blog.rust-lang.org/1.90 (3 days ago)\n   Release notes\n\n\
                         [2] Rust\n   https://rust-lang.org";

async fn app_with_search(script: Vec<Step>, url: &str) -> TestApp {
    TestApp::with_env(
        script,
        &[("BRAVE_API_KEY", "brave-key"), ("BRAVE_API_BASE_URL", url)],
    )
    .await
}

/// The tool result at the end of the messages sent in the model's `request`-th call.
fn tool_result(app: &TestApp, request: usize) -> Value {
    app.llm.requests()[request]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()["content"][0]
        .clone()
}

async fn run_to_completion(app: &TestApp) {
    let created = app.create_run(KEY_A, "look it up").await;
    let id = created["id"].as_str().unwrap().to_string();
    app.wait_status(KEY_A, &id, "completed").await;
}

fn tool_names(request: &Value) -> Vec<&str> {
    request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn a_search_reaches_brave_and_the_results_reach_the_model() {
    let (url, mock) = start(vec![(200, results())]).await;
    let app = app_with_search(
        vec![
            Step::Reply(tool_use(
                "t1",
                "web_search",
                json!({ "query": "rust release", "count": 2, "freshness": "pw" }),
            )),
            Step::Reply(text("done")),
        ],
        &url,
    )
    .await;
    run_to_completion(&app).await;

    assert_eq!(
        tool_names(&app.llm.requests()[0]),
        [
            "bash",
            "read_file",
            "write_file",
            "run_python",
            "read_document",
            "generate_pdf",
            "generate_chart",
            "web_search",
            "fetch_url",
            "download_file",
            "weather_forecast",
            "show_map",
            "show_recipe",
            "plan_trip",
            "compare_stocks",
            "search_products",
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
        ]
    );

    let seen = mock.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    let (headers, params) = &seen[0];
    assert_eq!(headers["x-subscription-token"], "brave-key");
    assert_eq!(headers["accept"], "application/json");
    assert_eq!(params["q"], "rust release");
    assert_eq!(params["count"], "2");
    assert_eq!(params["freshness"], "pw");

    let result = tool_result(&app, 1);
    assert_eq!(result["tool_use_id"], "t1");
    assert_eq!(result["content"], FORMATTED);
    assert!(result.get("is_error").is_none());
}

#[tokio::test]
async fn defaults_apply_and_freshness_is_omitted_when_unset() {
    let (url, mock) = start(vec![(200, results())]).await;
    let app = app_with_search(
        vec![
            Step::Reply(tool_use("t1", "web_search", json!({ "query": "rust" }))),
            Step::Reply(text("done")),
        ],
        &url,
    )
    .await;
    run_to_completion(&app).await;

    let seen = mock.seen.lock().unwrap();
    assert_eq!(seen[0].1["count"], "5");
    assert!(!seen[0].1.contains_key("freshness"));
}

#[tokio::test]
async fn a_rate_limited_search_is_retried_once() {
    let (url, mock) = start(vec![
        (429, json!({ "error": { "detail": "rate limited" } })),
        (200, results()),
    ])
    .await;
    let app = app_with_search(
        vec![
            Step::Reply(tool_use("t1", "web_search", json!({ "query": "rust" }))),
            Step::Reply(text("done")),
        ],
        &url,
    )
    .await;
    run_to_completion(&app).await;

    assert_eq!(mock.seen.lock().unwrap().len(), 2);
    let result = tool_result(&app, 1);
    assert_eq!(result["content"], FORMATTED);
    assert!(result.get("is_error").is_none());
}

#[tokio::test]
async fn persistent_rate_limiting_is_reported_to_the_model() {
    let (url, mock) = start(vec![(429, json!({}))]).await;
    let app = app_with_search(
        vec![
            Step::Reply(tool_use("t1", "web_search", json!({ "query": "rust" }))),
            Step::Reply(text("done")),
        ],
        &url,
    )
    .await;
    run_to_completion(&app).await;

    assert_eq!(mock.seen.lock().unwrap().len(), 2, "one try plus one retry");
    let result = tool_result(&app, 1);
    assert_eq!(result["is_error"], true);
    assert!(result["content"].as_str().unwrap().contains("rate limited"));
}

#[tokio::test]
async fn a_rejected_key_is_an_error_the_model_sees_without_the_key() {
    let (url, _mock) = start(vec![(
        401,
        json!({ "error": { "detail": "Invalid subscription token" } }),
    )])
    .await;
    let app = app_with_search(
        vec![
            Step::Reply(tool_use("t1", "web_search", json!({ "query": "rust" }))),
            Step::Reply(text("done")),
        ],
        &url,
    )
    .await;
    run_to_completion(&app).await;

    let result = tool_result(&app, 1);
    assert_eq!(result["is_error"], true);
    let content = result["content"].as_str().unwrap();
    assert!(content.contains("rejected the API key"), "{content}");
    assert!(!content.contains("brave-key"), "{content}");
}

#[tokio::test]
async fn other_api_errors_carry_brave_s_detail() {
    let (url, _mock) = start(vec![(
        422,
        json!({ "error": { "code": "VALIDATION", "detail": "query too long" } }),
    )])
    .await;
    let app = app_with_search(
        vec![
            Step::Reply(tool_use("t1", "web_search", json!({ "query": "rust" }))),
            Step::Reply(text("done")),
        ],
        &url,
    )
    .await;
    run_to_completion(&app).await;

    let result = tool_result(&app, 1);
    assert_eq!(result["is_error"], true);
    let content = result["content"].as_str().unwrap();
    assert!(
        content.contains("422") && content.contains("query too long"),
        "{content}"
    );
}

#[tokio::test]
async fn bad_input_never_calls_brave() {
    let (url, mock) = start(vec![(200, results())]).await;
    let app = app_with_search(
        vec![
            Step::Reply(tool_use("t1", "web_search", json!({ "query": "  " }))),
            Step::Reply(text("done")),
        ],
        &url,
    )
    .await;
    run_to_completion(&app).await;

    assert!(mock.seen.lock().unwrap().is_empty());
    let result = tool_result(&app, 1);
    assert_eq!(result["is_error"], true);
    assert_eq!(result["content"], "missing query");
}

#[tokio::test]
async fn a_search_reaches_searxng_and_the_results_reach_the_model() {
    let (url, mock) = start_searxng(vec![(200, searxng_results())]).await;
    let app = TestApp::with_env(
        vec![
            Step::Reply(tool_use(
                "t1",
                "web_search",
                json!({ "query": "rust release", "count": 2, "freshness": "pw" }),
            )),
            Step::Reply(text("done")),
        ],
        &[("SEARXNG_URL", url.as_str())],
    )
    .await;
    run_to_completion(&app).await;

    assert!(tool_names(&app.llm.requests()[0]).contains(&"web_search"));
    let seen = mock.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    let params = &seen[0].1;
    assert_eq!(params["q"], "rust release");
    assert_eq!(params["format"], "json");
    assert_eq!(params["time_range"], "week");

    let result = tool_result(&app, 1);
    assert_eq!(result["tool_use_id"], "t1");
    assert_eq!(result["content"], FORMATTED_DATED);
    assert!(result.get("is_error").is_none());
}

/// A run in which the model searches once, with `env` naming the engines.
async fn search_once(env: &[(&str, &str)]) -> TestApp {
    let app = TestApp::with_env(
        vec![
            Step::Reply(tool_use("t1", "web_search", json!({ "query": "rust" }))),
            Step::Reply(text("done")),
        ],
        env,
    )
    .await;
    run_to_completion(&app).await;
    app
}

#[tokio::test]
async fn with_every_engine_set_searxng_searches() {
    let (searxng, searxng_mock) = start_searxng(vec![(200, searxng_results())]).await;
    let (linkup, linkup_mock) = start_linkup(vec![(200, linkup_results())]).await;
    let (brave, brave_mock) = start(vec![(200, results())]).await;
    search_once(&[
        ("SEARXNG_URL", searxng.as_str()),
        ("LINKUP_API_KEY", "linkup-key"),
        ("LINKUP_API_BASE_URL", linkup.as_str()),
        ("BRAVE_API_KEY", "brave-key"),
        ("BRAVE_API_BASE_URL", brave.as_str()),
    ])
    .await;

    assert_eq!(searxng_mock.seen.lock().unwrap().len(), 1);
    assert!(linkup_mock.posted.lock().unwrap().is_empty());
    assert!(brave_mock.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn with_a_linkup_key_and_a_brave_key_linkup_searches() {
    let (linkup, linkup_mock) = start_linkup(vec![(200, linkup_results())]).await;
    let (brave, brave_mock) = start(vec![(200, results())]).await;
    search_once(&[
        ("LINKUP_API_KEY", "linkup-key"),
        ("LINKUP_API_BASE_URL", linkup.as_str()),
        ("BRAVE_API_KEY", "brave-key"),
        ("BRAVE_API_BASE_URL", brave.as_str()),
    ])
    .await;

    assert_eq!(linkup_mock.posted.lock().unwrap().len(), 1);
    assert!(brave_mock.seen.lock().unwrap().is_empty());
}

/// The text of the error the model gets from a search that fails, `env` naming the engine.
async fn search_error(env: &[(&str, &str)]) -> String {
    let app = search_once(env).await;
    let result = tool_result(&app, 1);
    assert_eq!(result["is_error"], true);
    result["content"].as_str().unwrap().to_string()
}

/// The model's tool result when the SearXNG instance answers `status` to a search.
async fn searxng_failure(status: u16) -> String {
    let (url, _mock) = start_searxng(vec![(status, json!("refused"))]).await;
    search_error(&[("SEARXNG_URL", url.as_str())]).await
}

/// The model's tool result when Linkup answers `status` to a search.
async fn linkup_failure(status: u16) -> String {
    let (url, _mock) = start_linkup(vec![(status, json!({ "message": "refused" }))]).await;
    search_error(&[("LINKUP_API_KEY", "linkup-key"), ("LINKUP_API_BASE_URL", url.as_str())]).await
}

#[tokio::test]
async fn a_rejected_linkup_key_is_an_error_the_model_sees_without_the_key() {
    let content = linkup_failure(401).await;
    assert!(content.contains("rejected the API key"), "{content}");
    assert!(!content.contains("linkup-key"), "{content}");
}

#[tokio::test]
async fn a_linkup_account_out_of_credits_says_so() {
    // Linkup answers 429 when the account has run out of credits, or to too many searches.
    let content = linkup_failure(429).await;
    assert!(content.contains("429") && content.contains("credits"), "{content}");
}

#[tokio::test]
async fn a_searxng_that_refuses_json_says_how_to_allow_it() {
    // SearXNG answers 403 to a format its settings.yml doesn't list.
    let content = searxng_failure(403).await;
    assert!(content.contains("403") && content.contains("search.formats"), "{content}");
}

#[tokio::test]
async fn a_searxng_whose_limiter_refuses_cedar_says_so() {
    // The limiter, on by default in searxng-docker, answers 429 to clients it takes for bots.
    let content = searxng_failure(429).await;
    assert!(content.contains("429") && content.contains("limiter"), "{content}");
}

#[tokio::test]
async fn the_error_page_of_a_searxng_is_not_passed_on() {
    // A web server in front of the instance may name itself there, by an address of an internal
    // network.
    let page = json!("Error reading from remote server: http://searxng.internal:8080/search");
    let (url, _mock) = start_searxng(vec![(502, page)]).await;
    let content = search_error(&[("SEARXNG_URL", url.as_str())]).await;
    assert_eq!(content, "SearXNG error 502 Bad Gateway");
}

#[tokio::test]
async fn a_searxng_address_that_leads_nowhere_says_to_check_it() {
    // The address of its results page, say, where cedar adds /search once more.
    let (url, _mock) = start_searxng(vec![(200, searxng_results())]).await;
    let content = search_error(&[("SEARXNG_URL", &format!("{url}/search"))]).await;
    assert!(content.contains("404") && content.contains("check the address"), "{content}");
}

#[tokio::test]
async fn a_searxng_that_finds_nothing_says_which_of_its_engines_did_not_answer() {
    // An instance whose engines all refuse its searches answers 200 all the same.
    let blocked = json!({ "results": [], "unresponsive_engines": [
        ["brave", "Suspended: too many requests"], ["duckduckgo", "CAPTCHA"],
    ] });
    let (url, _mock) = start_searxng(vec![(200, blocked)]).await;
    let content = search_error(&[("SEARXNG_URL", url.as_str())]).await;
    assert!(
        content.contains("brave (Suspended: too many requests), duckduckgo (CAPTCHA)"),
        "{content}"
    );
}

#[tokio::test]
async fn a_searxng_that_finds_nothing_with_every_engine_answering_is_no_error() {
    let nothing = json!({ "results": [], "unresponsive_engines": [] });
    let (url, _mock) = start_searxng(vec![(200, nothing)]).await;
    let app = search_once(&[("SEARXNG_URL", url.as_str())]).await;
    let result = tool_result(&app, 1);
    assert_eq!(result["content"], "No results.");
    assert!(result.get("is_error").is_none());
}

#[tokio::test]
async fn an_engine_that_fails_is_not_replaced_by_another_that_is_set_up() {
    let (searxng, _mock) = start_searxng(vec![(500, json!("down"))]).await;
    let (brave, brave_mock) = start(vec![(200, results())]).await;
    let content = search_error(&[
        ("SEARXNG_URL", searxng.as_str()),
        ("BRAVE_API_KEY", "brave-key"),
        ("BRAVE_API_BASE_URL", brave.as_str()),
    ])
    .await;
    assert!(content.contains("SearXNG error 500"), "{content}");
    assert!(brave_mock.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_engine_that_cannot_be_reached_is_an_error_the_model_sees_without_the_address() {
    // Nothing listens there. A SearXNG's address can be one of an internal network.
    let nowhere = "http://127.0.0.1:1";
    let searxng = search_error(&[("SEARXNG_URL", nowhere)]).await;
    assert!(searxng.contains("could not reach SearXNG: "), "{searxng}");
    assert!(!searxng.contains("127.0.0.1"), "{searxng}");
    let linkup = search_error(&[("LINKUP_API_KEY", "linkup-key"), ("LINKUP_API_BASE_URL", nowhere)]).await;
    assert!(linkup.contains("could not reach Linkup: "), "{linkup}");
    assert!(!linkup.contains("127.0.0.1"), "{linkup}");
}

#[tokio::test]
async fn a_search_reaches_linkup_and_the_results_reach_the_model() {
    let (url, mock) = start_linkup(vec![(200, linkup_results())]).await;
    let app = TestApp::with_env(
        vec![
            Step::Reply(tool_use(
                "t1",
                "web_search",
                json!({ "query": "rust release", "count": 2, "freshness": "pw" }),
            )),
            Step::Reply(text("done")),
        ],
        &[("LINKUP_API_KEY", "linkup-key"), ("LINKUP_API_BASE_URL", url.as_str())],
    )
    .await;
    run_to_completion(&app).await;

    assert!(tool_names(&app.llm.requests()[0]).contains(&"web_search"));
    let posted = mock.posted.lock().unwrap();
    assert_eq!(posted.len(), 1);
    let (headers, body) = &posted[0];
    assert_eq!(headers["authorization"], "Bearer linkup-key");
    // "pw", the past week, is the day a week before today.
    let week_ago = chrono::Utc::now().date_naive() - chrono::Days::new(7);
    assert_eq!(
        body,
        &json!({ "q": "rust release", "depth": "standard", "outputType": "searchResults",
                 "maxResults": 2, "fromDate": week_ago.format("%Y-%m-%d").to_string() })
    );

    let result = tool_result(&app, 1);
    assert_eq!(result["tool_use_id"], "t1");
    assert_eq!(result["content"], FORMATTED_DATED);
    assert!(result.get("is_error").is_none());
}

#[tokio::test]
async fn text_from_searxng_and_linkup_reaches_the_model_as_it_is() {
    // Both send plain text, where Brave sends HTML: nothing in it is a tag or an entity.
    let title = "Vec<T> in std";
    let content = "Vec<String>, #include <algorithm>,\n  and &lt; for <";
    let (searxng, _mock) = start_searxng(vec![(
        200,
        json!({ "results": [{ "title": title, "url": "https://x.test", "content": content }] }),
    )])
    .await;
    let (linkup, _mock) = start_linkup(vec![(
        200,
        json!({ "results": [
            { "type": "text", "name": title, "url": "https://x.test", "content": content },
        ] }),
    )])
    .await;

    for env in [
        vec![("SEARXNG_URL", searxng.as_str())],
        vec![("LINKUP_API_KEY", "linkup-key"), ("LINKUP_API_BASE_URL", linkup.as_str())],
    ] {
        let app = search_once(&env).await;
        assert_eq!(
            tool_result(&app, 1)["content"],
            "[1] Vec<T> in std\n   https://x.test\n   Vec<String>, #include <algorithm>, and &lt; for <",
            "{}",
            env[0].0
        );
    }
}

#[tokio::test]
async fn without_an_engine_the_tool_is_not_offered() {
    let app = TestApp::new(vec![Step::Reply(text("hi"))]).await;
    run_to_completion(&app).await;

    assert_eq!(
        tool_names(&app.llm.requests()[0]),
        [
            "bash",
            "read_file",
            "write_file",
            "run_python",
            "read_document",
            "generate_pdf",
            "generate_chart",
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
        ]
    );
}
