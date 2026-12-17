//! Many MCP tools and a small window: the requests carry the tools the run needs, `mcp_search`
//! finds the others, long results go to the sandbox, and repeated calls are pointed out.

mod common;

use axum::http::{Method, StatusCode};
use axum::Router;
use common::*;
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
use std::borrow::Cow;
use std::future::Future;
use std::sync::{Arc, Mutex};

/// A server with many read-only tools (`tool_0` … `tool_59`, `get_weather`, `ping` and `big`) and
/// one that writes, `post_entry`.
#[derive(Clone, Default)]
struct Many {
    calls: Arc<Mutex<Vec<String>>>,
}

fn schema() -> Arc<serde_json::Map<String, Value>> {
    Arc::new(
        json!({ "type": "object", "properties": { "id": { "type": "string", "description": "Which record to work on, by its identifier." } } })
            .as_object()
            .unwrap()
            .clone(),
    )
}

impl ServerHandler for Many {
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
        let ro = || ToolAnnotations::new().read_only(true);
        let mut tools: Vec<Tool> = (0..60)
            .map(|i| {
                Tool::new(
                    format!("tool_{i}"),
                    format!("Does bookkeeping step number {i} on the ledger records, keeping the totals in order."),
                    schema(),
                )
                .annotate(ro())
            })
            .collect();
        tools.push(Tool::new("get_weather", "Weather forecast for a city.", schema()).annotate(ro()));
        tools.push(Tool::new("ping", "Check that the ledger answers.", schema()).annotate(ro()));
        tools.push(Tool::new("big", "Export the whole ledger.", schema()).annotate(ro()));
        tools.push(Tool::new("post_entry", "Post an entry to the ledger.", schema()));
        std::future::ready(Ok(ListToolsResult::with_all_items(tools)))
    }

    fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<CallToolResponse, ErrorData>> + MaybeSendFuture + '_ {
        self.calls.lock().unwrap().push(request.name.to_string());
        let text = if request.name == "big" { "ledger line\n".repeat(200 * 1024 / 12) } else { format!("{} ok", request.name) };
        std::future::ready(Ok(CallToolResponse::Complete(CallToolResult::success(vec![ContentBlock::text(text)]))))
    }
}

async fn start(server: Many) -> String {
    let svc: StreamableHttpService<Many, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(server.clone()),
        Default::default(),
        StreamableHttpServerConfig::default().with_legacy_session_mode(false).with_json_response(true),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, Router::new().route_service("/mcp", svc)).await.unwrap() });
    url
}

/// An app whose model has `window` tokens, with the server added as `srv` and every tool approved.
async fn app(script: Vec<Step>, window: Option<u32>) -> (TestApp, Many) {
    let many = Many::default();
    let url = start(many.clone()).await;
    let secret = "ab".repeat(32);
    let app = TestApp::with_env(
        script,
        &[("CEDAR_ADMIN_KEYS", KEY_B), ("CEDAR_SECRET_KEY", &secret), ("MCP_ALLOW_PRIVATE", "on")],
    )
    .await;
    let (status, body) = app
        .json(Method::PUT, "/v1/admin/mcp/srv", Some(KEY_B), Some(json!({ "label": "Ledger", "url": url })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, tools) = app.json(Method::GET, "/v1/admin/mcp/srv/tools", Some(KEY_B), None).await;
    let every: Vec<Value> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| json!({ "name": t["remote_name"], "sha": t["sha"] }))
        .collect();
    let (status, body) = app
        .json(Method::POST, "/v1/admin/mcp/srv/tools/approve", Some(KEY_B), Some(json!({ "tools": every })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut entry = app.state.store.get_model(TEST_MODEL).await.unwrap().unwrap();
    entry.context_window = window;
    app.state.store.upsert_model(&entry).await.unwrap();
    app.state.integrations.reload().await.unwrap();
    (app, many)
}

async fn run(app: &TestApp, prompt: &str) {
    let run = app.create_run(KEY_A, prompt).await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
}

fn names(request: &Value) -> Vec<String> {
    request["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
}

fn result(request: &Value) -> String {
    let block = &request["messages"].as_array().unwrap().last().unwrap()["content"][0];
    block["content"].as_str().unwrap_or_default().to_string()
}

#[tokio::test]
async fn everything_fits_means_no_search_tool() {
    for window in [None, Some(1_000_000)] {
        let (app, _) = app(vec![Step::Reply(text("ok"))], window).await;
        run(&app, "hi").await;
        let names = names(&app.llm.requests()[0]);
        assert_eq!(names.iter().filter(|n| n.starts_with("srv__")).count(), 64, "{window:?}");
        assert!(!names.contains(&"mcp_search".to_string()));
    }
}

#[tokio::test]
async fn search_loads_tools_for_later_requests() {
    let (app, many) = app(
        vec![
            Step::Reply(tool_use("t1", "mcp_search", json!({ "query": "weather forecast" }))),
            Step::Reply(tool_use("t2", "srv__get_weather", json!({ "id": "Paris" }))),
            Step::Reply(text("sunny")),
        ],
        Some(16_384),
    )
    .await;
    run(&app, "hi").await;
    let requests = app.llm.requests();
    let first = names(&requests[0]);
    assert!(first.contains(&"mcp_search".to_string()), "{first:?}");
    assert!(!first.contains(&"srv__get_weather".to_string()));
    let defs_bytes = serde_json::to_vec(&requests[0]["tools"]).unwrap().len();
    assert!(first.iter().filter(|n| n.starts_with("srv__")).count() < 64, "{defs_bytes}");
    assert!(result(&requests[1]).contains("srv__get_weather: "), "{}", result(&requests[1]));
    assert!(names(&requests[1]).contains(&"srv__get_weather".to_string()));
    assert_eq!(*many.calls.lock().unwrap(), ["get_weather"]);
}

#[tokio::test]
async fn a_deferred_tool_can_still_be_called_and_repeats_are_flagged() {
    let ping = || Step::Reply(tool_use("t", "srv__ping", json!({ "id": "1" })));
    let (app, many) = app(vec![ping(), ping(), ping(), Step::Reply(text("done"))], Some(16_384)).await;
    run(&app, "hi").await;
    let requests = app.llm.requests();
    assert!(!names(&requests[0]).contains(&"srv__ping".to_string()), "not offered at first");
    assert!(names(&requests[1]).contains(&"srv__ping".to_string()), "carried once called");
    assert_eq!(many.calls.lock().unwrap().len(), 3);
    assert!(!result(&requests[2]).starts_with("[You made"), "{}", result(&requests[2]));
    assert!(result(&requests[3]).starts_with("[You made this exact call 3 times"), "{}", result(&requests[3]));
}

#[tokio::test]
async fn big_results_go_to_the_sandbox() {
    let (app, _) = app(
        vec![Step::Reply(tool_use("t1", "srv__big", json!({}))), Step::Reply(text("done"))],
        None,
    )
    .await;
    run(&app, "export the ledger").await;
    let out = result(&app.llm.requests()[1]);
    assert!(out.contains("[The whole result ("), "{}", &out[out.len().saturating_sub(400)..]);
    assert!(out.len() < 200 * 1024 / 2, "{}", out.len());
    let files = app.factory.sandbox(0).files.lock().unwrap().clone();
    let (path, bytes) = files.iter().find(|(p, _)| p.starts_with(".cedar/mcp/srv__big-")).expect("written to the sandbox");
    assert!(path.ends_with(".txt"));
    assert!(bytes.len() > 190 * 1024);
}

#[tokio::test]
async fn a_deferred_write_still_asks_first() {
    let post = Step::Reply(tool_use("t1", "srv__post_entry", json!({ "id": "42" })));
    let (app, many) = app(vec![post, Step::Reply(text("declined"))], Some(16_384)).await;
    let run = app.create_run_with(KEY_A, json!({ "prompt": "hi", "interactive": true })).await;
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
    assert!(!names(&app.llm.requests()[0]).contains(&"srv__post_entry".to_string()), "it was deferred");
    assert_eq!(approval["rule"], "mcp");
    assert_eq!(approval["input"], json!({ "id": "42" }));
    let uri = format!("/v1/runs/{id}/approvals/{}", approval["id"].as_str().unwrap());
    let (status, _) = app.json(Method::POST, &uri, Some(KEY_A), Some(json!({ "decision": "deny" }))).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    app.wait_status(KEY_A, &id, "completed").await;
    assert!(many.calls.lock().unwrap().is_empty());
}
