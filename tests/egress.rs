//! What leaves is recorded and shown to its owner (`GET /v1/egress`), and the tool that sent it
//! can be switched off (`PUT /v1/tools/{name}/off`). Against a local mock of Brave Search, so
//! the app records requests to this computer too (`EGRESS_LOG=all`).

mod common;

use axum::http::{Method, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use common::*;
use serde_json::{json, Value};

async fn brave() -> String {
    let app = Router::new().route(
        "/res/v1/web/search",
        get(|| async {
            Json(json!({ "web": { "results": [
                { "title": "Cedar", "url": "https://example.org/cedar", "description": "A tree" },
            ] } }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/res/v1/web/search", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

fn search_then_done() -> Vec<Step> {
    vec![
        Step::Reply(tool_use("t1", "web_search", json!({ "query": "cedar trees" }))),
        Step::Reply(text("done")),
    ]
}

async fn app(script: Vec<Step>, url: &str, log: &str) -> TestApp {
    TestApp::with_env(script, &[("BRAVE_API_KEY", "brave-key"), ("BRAVE_API_BASE_URL", url), ("EGRESS_LOG", log)]).await
}

async fn run(app: &TestApp, key: &str) -> String {
    let created = app.create_run(key, "look it up").await;
    let id = created["id"].as_str().unwrap().to_string();
    app.wait_status(key, &id, "completed").await;
    id
}

/// The owner's records, once there are `want` of them (they are written behind the request).
async fn calls(app: &TestApp, key: &str, want: usize) -> Vec<Value> {
    let mut last = Value::Null;
    for _ in 0..200 {
        let (status, body) = app.get("/v1/egress", key).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if body["calls"].as_array().unwrap().len() == want {
            return body["calls"].as_array().unwrap().clone();
        }
        last = body;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("never {want} calls: {last}");
}

fn tool_names(request: &Value) -> Vec<&str> {
    request["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn a_search_is_recorded_for_its_owner_without_the_key() {
    let url = brave().await;
    let app = app(search_then_done(), &url, "all").await;
    let run_id = run(&app, KEY_A).await;

    let calls = calls(&app, KEY_A, 1).await;
    let call = &calls[0];
    assert_eq!(call["tool"], "web_search");
    assert_eq!(call["tool_off"], false);
    assert_eq!(call["api"], "Brave Search");
    assert_eq!(call["host"], "127.0.0.1");
    assert_eq!(call["method"], "GET");
    assert!(call["url"].as_str().unwrap().contains("q=cedar+trees"), "{call}");
    assert_eq!(call["status"], 200);
    assert!(call["response"].as_str().unwrap().contains("A tree"), "{call}");
    assert_eq!(call["run_id"], run_id.as_str());
    assert!(call["started_at"].is_string() && call["duration_ms"].is_number(), "{call}");
    assert!(!call.to_string().contains("brave-key"), "the key is nowhere in the record: {call}");

    // Someone else sees none of it.
    let (_, other) = app.get("/v1/egress", KEY_B).await;
    assert_eq!(other["calls"], json!([]));
    assert_eq!(other["recording"], true);
    assert_eq!(other["keep_days"], 30);

    // And it can be forgotten.
    let (status, _) = app.json(Method::DELETE, "/v1/egress", Some(KEY_A), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, after) = app.get("/v1/egress", KEY_A).await;
    assert_eq!(after["calls"], json!([]));
}

#[tokio::test]
async fn the_records_come_in_pages_newest_first() {
    let url = brave().await;
    let mut script = search_then_done();
    script.extend(search_then_done());
    script.extend(search_then_done());
    let app = app(script, &url, "all").await;
    for _ in 0..3 {
        run(&app, KEY_A).await;
        // Apart in time, so each page ends where the next begins.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    calls(&app, KEY_A, 3).await;
    let (_, first) = app.get("/v1/egress?limit=2", KEY_A).await;
    let page = first["calls"].as_array().unwrap();
    assert_eq!(page.len(), 2);
    assert!(page[0]["id"].as_i64() > page[1]["id"].as_i64());
    let (_, rest) = app.get(&format!("/v1/egress?limit=2&before={}", first["next_before"]), KEY_A).await;
    assert_eq!(rest["calls"].as_array().unwrap().len(), 1);
    assert_eq!(rest["next_before"], Value::Null);
}

#[tokio::test]
async fn a_tool_switched_off_is_not_offered_to_its_owners_runs() {
    let url = brave().await;
    let mut script = search_then_done();
    script.push(Step::Repeat(text("done")));
    let app = app(script, &url, "all").await;
    run(&app, KEY_A).await;
    calls(&app, KEY_A, 1).await;

    let off = |off: bool| json!({ "off": off });
    let (status, body) = app.json(Method::PUT, "/v1/tools/web_search/off", Some(KEY_A), Some(off(true))).await;
    assert_eq!((status, &body), (StatusCode::OK, &json!({ "name": "web_search", "off": true })));
    let (_, listed) = app.get("/v1/tools/off", KEY_A).await;
    assert_eq!(listed, json!({ "tools": ["web_search"] }));

    // The record says so, the catalog marks it, and the next run doesn't have it.
    assert_eq!(calls(&app, KEY_A, 1).await[0]["tool_off"], true);
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    let search = catalog["groups"].as_array().unwrap().iter().find(|g| g["id"] == "web_search").unwrap();
    assert_eq!(search["tools"][0]["off"], true, "{search}");
    run(&app, KEY_A).await;
    let requests = app.llm.requests();
    assert!(tool_names(&requests[0]).contains(&"web_search"));
    assert!(!tool_names(requests.last().unwrap()).contains(&"web_search"), "{:?}", tool_names(requests.last().unwrap()));

    // Even a run that selects it by name.
    let created = app.create_run_with(KEY_A, json!({ "prompt": "search", "tools": ["web_search"] })).await;
    app.wait_status(KEY_A, created["id"].as_str().unwrap(), "completed").await;
    assert!(!tool_names(app.llm.requests().last().unwrap()).contains(&"web_search"));

    // Someone else still has it.
    run(&app, KEY_B).await;
    assert!(tool_names(app.llm.requests().last().unwrap()).contains(&"web_search"));

    // Back on.
    let (status, _) = app.json(Method::PUT, "/v1/tools/web_search/off", Some(KEY_A), Some(off(false))).await;
    assert_eq!(status, StatusCode::OK);
    run(&app, KEY_A).await;
    assert!(tool_names(app.llm.requests().last().unwrap()).contains(&"web_search"));
}

#[tokio::test]
async fn only_tools_that_can_be_switched_off_are() {
    let url = brave().await;
    let app = app(vec![], &url, "all").await;
    let off = Some(json!({ "off": true }));
    let (status, body) = app.json(Method::PUT, "/v1/tools/bash/off", Some(KEY_A), off.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, _) = app.json(Method::PUT, "/v1/tools/no_such_tool/off", Some(KEY_A), off).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Switching on something that isn't there (its key was removed since) is fine.
    let (status, _) = app.json(Method::PUT, "/v1/tools/search_flights/off", Some(KEY_A), Some(json!({ "off": false }))).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn requests_to_this_computer_are_not_recorded_and_off_records_nothing() {
    let url = brave().await;
    for (log, recording) in [("on", true), ("off", false)] {
        let app = app(search_then_done(), &url, log).await;
        run(&app, KEY_A).await;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let (_, body) = app.get("/v1/egress", KEY_A).await;
        assert_eq!(body["calls"], json!([]), "EGRESS_LOG={log}");
        assert_eq!(body["recording"], recording);
    }
}
