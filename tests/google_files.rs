//! Google's files: saving one from Drive, the one tool that asks a REST API, and making decks, through
//! the MCP servers of Drive and Slides. Against a local mock of the three and the token endpoint.

mod common;

use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use common::*;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Mock {
    /// The Drive files asked for, with the query.
    asked: Mutex<Vec<String>>,
    tokens_issued: Mutex<usize>,
    /// Drive rejects the first access token issued.
    reject_first_token: bool,
    /// The tools called on the MCP servers, with their arguments, except `read_presentation`.
    called: Mutex<Vec<(String, Value)>>,
    /// Refuse a batch update that creates an image, as Slides does for one it can't fetch.
    reject_images: bool,
}

async fn token(State(mock): State<Arc<Mock>>) -> Json<Value> {
    let mut n = mock.tokens_issued.lock().unwrap();
    *n += 1;
    Json(json!({ "access_token": format!("tok-{n}"), "expires_in": 3600 }))
}

async fn drive(State(mock): State<Arc<Mock>>, Path(path): Path<String>, RawQuery(query): RawQuery, headers: HeaderMap) -> Response {
    if mock.reject_first_token && headers["authorization"] == "Bearer tok-1" {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let q = query.unwrap_or_default();
    mock.asked.lock().unwrap().push(format!("{path}?{q}"));
    let of = |kind: &'static str, body: Vec<u8>| ([("content-type", kind)], body).into_response();
    let docx = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
    match path.as_str() {
        "doc-1" => Json(json!({ "name": "Q3 plan", "mimeType": "application/vnd.google-apps.document" })).into_response(),
        "doc-1/export" if q.contains("wordprocessingml") => of(docx, b"PK fake docx".to_vec()),
        "folder-1" => Json(json!({ "name": "Plans", "mimeType": "application/vnd.google-apps.folder" })).into_response(),
        "pdf-1" | "big-1" if !q.contains("alt=media") => Json(json!({ "name": "invoice.pdf", "mimeType": "application/pdf" })).into_response(),
        "pdf-1" => of("application/pdf", b"%PDF-1.4 fake".to_vec()),
        "big-1" => of("application/pdf", vec![0; 25 * 1024 * 1024 + 1]),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Both MCP servers.
async fn mcp(State(mock): State<Arc<Mock>>, Json(body): Json<Value>) -> Response {
    let tools = ["read_presentation", "update_presentation", "create_file"].map(|name| json!({ "name": name, "inputSchema": { "type": "object" } }));
    let result = match body["method"].as_str().unwrap() {
        "initialize" => json!({ "protocolVersion": body["params"]["protocolVersion"], "capabilities": { "tools": {} },
            "serverInfo": { "name": "files", "version": "1" } }),
        "tools/list" => json!({ "tools": tools }),
        "tools/call" => {
            let (name, args) = (body["params"]["name"].as_str().unwrap(), body["params"]["arguments"].clone());
            if name != "read_presentation" {
                mock.called.lock().unwrap().push((name.into(), args.clone()));
            }
            match answer(&mock, name, &args) {
                Ok(out) => json!({ "structuredContent": out, "content": [] }),
                Err(why) => json!({ "isError": true, "content": [{ "type": "text", "text": why }] }),
            }
        }
        "notifications/initialized" => return StatusCode::ACCEPTED.into_response(),
        _ => return Json(json!({ "jsonrpc": "2.0", "id": body["id"], "error": { "code": -32601, "message": "no such method" } })).into_response(),
    };
    Json(json!({ "jsonrpc": "2.0", "id": body["id"], "result": result })).into_response()
}

fn answer(mock: &Mock, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "create_file" => Ok(json!({ "id": "deck-1", "title": args["title"], "mimeType": args["contentMimeType"] })),
        "update_presentation" => {
            let image = args["requests"].as_array().unwrap().iter().position(|r| r.get("createImage").is_some());
            match image {
                Some(i) if mock.reject_images => Err(format!("Invalid requests[{i}].createImage: There was a problem retrieving the image.")),
                _ => Ok(json!({ "replies": [] })),
            }
        }
        _ => {
            let fields = args["fields"][0].as_str().unwrap();
            let run = |s: &str| json!({ "text": { "textElements": [{ "textRun": { "content": s } }] } });
            let content = if fields.contains("speakerNotesObjectId") {
                // The slides made so far, each with the notes box Slides gives it.
                let called = mock.called.lock().unwrap();
                let slides: Vec<Value> = called
                    .iter()
                    .flat_map(|(_, args)| args["requests"].as_array().into_iter().flatten())
                    .filter_map(|r| r["createSlide"]["objectId"].as_str())
                    .map(|id| json!({ "objectId": id, "slideProperties": { "notesPage": { "notesProperties": {
                        "speakerNotesObjectId": format!("{id}_notes") } } } }))
                    .collect();
                json!({ "slides": slides })
            } else if fields.contains("pageSize") {
                json!({ "slides": [{ "objectId": "p" }],
                    "pageSize": { "width": { "magnitude": 9144000, "unit": "EMU" }, "height": { "magnitude": 5143500, "unit": "EMU" } } })
            } else {
                json!({ "presentationId": "deck-1", "title": "Q3 review", "slides": [
                    { "objectId": "s1", "pageElements": [{ "shape": run("Q3 review\n") }] },
                    { "objectId": "s2", "pageElements": [{ "shape": run("Highlights\n") }, { "shape": run("Revenue up\nChurn down\n") }] },
                ] })
            };
            Ok(json!({ "content": content }))
        }
    }
}

async fn start(mock: Mock) -> (String, Arc<Mock>) {
    let mock = Arc::new(mock);
    let app = Router::new()
        .route("/token", post(token))
        .route("/mcp", post(mcp))
        .route("/drive/files/{*path}", get(drive))
        .with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, mock)
}

/// A cedar with Drive's and Slides' tools only.
async fn app(script: Vec<Step>, base: &str, extra: &[(&str, &str)]) -> TestApp {
    let (token, mcp, drive) = (format!("{base}/token"), format!("{base}/mcp"), format!("{base}/drive"));
    let mut env = vec![
        ("GMAIL", "off"),
        ("CALENDAR", "off"),
        ("SHEETS", "off"),
        ("TASKS", "off"),
        ("DRIVE_TOOLS", "download_file"),
        ("DRIVE_API_URL", drive.as_str()),
        ("DRIVE_MCP_URL", mcp.as_str()),
        ("SLIDES_MCP_URL", mcp.as_str()),
        ("GOOGLE_CLIENT_ID", "client"),
        ("GOOGLE_CLIENT_SECRET", "secret"),
        ("GOOGLE_REFRESH_TOKEN", "refresh"),
        ("GOOGLE_TOKEN_URL", token.as_str()),
    ];
    env.extend_from_slice(extra);
    TestApp::with_env(script, &env).await
}

async fn run_to_completion(app: &TestApp) {
    let created = app.create_run(KEY_A, "see to my files").await;
    app.wait_status(KEY_A, created["id"].as_str().unwrap(), "completed").await;
}

/// The names of the tools the model was offered that start with `prefix`.
fn offered(app: &TestApp, prefix: &str) -> Vec<String> {
    let names = app.llm.requests()[0]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    names.into_iter().filter(|n| n.starts_with(prefix)).collect()
}

/// The result of the tool call answered in LLM request `request`.
fn tool_result(app: &TestApp, request: usize) -> Value {
    app.llm.requests()[request]["messages"].as_array().unwrap().last().unwrap()["content"][0].clone()
}

fn result_json(app: &TestApp, request: usize) -> Value {
    let result = tool_result(app, request);
    assert!(result.get("is_error").is_none(), "{result}");
    serde_json::from_str(result["content"].as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn drive_files_are_saved_to_the_workspace() {
    let (base, mock) = start(Mock { reject_first_token: true, ..Mock::default() }).await;
    let step = |input: Value| Step::Reply(tool_use("t", "drive_download_file", input));
    let app = app(
        vec![
            step(json!({ "fileId": "pdf-1", "path": "in/invoice.pdf" })),
            step(json!({ "fileId": "doc-1", "path": "plan.docx" })),
            step(json!({ "fileId": "folder-1", "path": "plans" })),
            step(json!({ "fileId": "big-1", "path": "big.pdf" })),
            step(json!({ "fileId": "gone", "path": "gone.pdf" })),
            Step::Reply(text("done")),
        ],
        &base,
        &[("SLIDES", "off")],
    )
    .await;
    run_to_completion(&app).await;
    assert_eq!(offered(&app, "drive_"), ["drive_download_file"]);

    // The first token was refused, and a new one asked for.
    assert_eq!(*mock.tokens_issued.lock().unwrap(), 2);
    // A Doc is saved as docx unless asked otherwise.
    assert_eq!(tool_result(&app, 1)["content"], "saved invoice.pdf to in/invoice.pdf: 13 bytes, application/pdf");
    assert_eq!(tool_result(&app, 2)["content"], "saved Q3 plan to plan.docx: 12 bytes, application/vnd.openxmlformats-officedocument.wordprocessingml.document");
    let files = app.factory.sandbox(0).files.lock().unwrap().clone();
    assert_eq!(files["in/invoice.pdf"], b"%PDF-1.4 fake");
    assert_eq!(files["plan.docx"], b"PK fake docx");
    assert!(mock.asked.lock().unwrap().iter().all(|a| a.contains("supportsAllDrives=true") || a.contains("/export")));

    for (request, says) in [(3, "can't be downloaded"), (4, "25 MB"), (5, "404")] {
        let refused = tool_result(&app, request);
        assert_eq!(refused["is_error"], true, "{refused}");
        assert!(refused["content"].as_str().unwrap().contains(says), "{refused}");
    }
    assert_eq!(files.len(), 2, "{:?}", files.keys());
}

#[tokio::test]
async fn a_deck_is_made_from_an_outline_added_to_and_read_back() {
    let (base, mock) = start(Mock::default()).await;
    let app = app(
        vec![
            Step::Reply(tool_use(
                "t1",
                "slides_create_presentation",
                json!({ "title": "Q3 review", "theme": "editorial", "accent": "#0F766E", "footer": "Acme", "slides": [
                    { "title": "Q3 business review", "subtitle": "Board meeting" },
                    { "title": "Revenue grew 18%", "bullets": ["**Enterprise** led", "Churn fell"], "notes": "Start with enterprise." },
                    { "title": "The quarter in numbers", "stats": [{ "value": "$4.2M", "label": "Revenue" }] },
                    { "layout": "closing", "title": "Thank you", "notes": "Take questions." },
                ] }),
            )),
            Step::Reply(tool_use(
                "t2",
                "slides_append_slides",
                json!({ "presentationId": "https://docs.google.com/presentation/d/deck-1/edit", "insertAt": 4,
                    "slides": [{ "title": "By region", "table": { "headers": ["Region", "Revenue"], "rows": [["EMEA", "1,200"]] } }] }),
            )),
            Step::Reply(tool_use("t3", "slides_get_presentation", json!({ "presentationId": "deck-1" }))),
            Step::Reply(tool_use(
                "t4",
                "slides_create_presentation",
                json!({ "title": "Bad", "theme": "neon", "slides": [{ "title": "T" }] }),
            )),
            Step::Reply(tool_use(
                "t5",
                "slides_create_presentation",
                json!({ "title": "Bad", "slides": [{ "title": "Cover" }, { "title": "T", "columns": [{ "heading": "Only one" }] }] }),
            )),
            Step::Reply(text("done")),
        ],
        &base,
        &[],
    )
    .await;
    run_to_completion(&app).await;

    assert_eq!(offered(&app, "slides_"), ["slides_create_presentation", "slides_append_slides", "slides_get_presentation"]);
    let first = app.llm.requests()[0].clone();
    let system = first["system"].as_str().unwrap();
    assert!(system.contains("slides_create_presentation"), "{system}");

    let made = result_json(&app, 1);
    assert_eq!(made["presentationId"], "deck-1");
    assert_eq!(made["link"], "https://docs.google.com/presentation/d/deck-1/edit");
    assert_eq!(made["slideCount"], 4);
    assert_eq!(made["theme"], "editorial");
    assert!(made.get("warnings").is_none(), "{made}");

    let posted = mock.called.lock().unwrap().clone();
    // The presentation is created in Drive with its name, drawn in one batch, then given its notes.
    let tools: Vec<&str> = posted.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(tools, ["create_file", "update_presentation", "update_presentation", "update_presentation"]);
    assert_eq!(posted[0].1, json!({ "title": "Q3 review", "contentMimeType": "application/vnd.google-apps.presentation" }));
    assert!(posted[1..].iter().all(|(_, args)| args["presentationId"] == "deck-1"));
    let requests = posted[1].1["requests"].as_array().unwrap();
    let slide_ids: Vec<&str> =
        requests.iter().filter_map(|r| r["createSlide"]["objectId"].as_str()).collect();
    assert_eq!(slide_ids.len(), 4);
    // Slides' own first slide goes last, once the deck's slides exist.
    assert_eq!(requests.last().unwrap(), &json!({ "deleteObject": { "objectId": "p" } }));
    let texts: Vec<&str> =
        requests.iter().filter_map(|r| r["insertText"]["text"].as_str()).collect();
    assert!(texts.contains(&"Enterprise led\nChurn fell"), "{texts:?}");
    assert!(texts.contains(&"$4.2M") && texts.contains(&"Acme"), "{texts:?}");
    // The accent the call gave colours the deck.
    let teal = json!({ "red": 0.059, "green": 0.463, "blue": 0.431 });
    assert!(requests.iter().any(|r| r["updateShapeProperties"]["shapeProperties"]
        ["shapeBackgroundFill"]["solidFill"]["color"]["rgbColor"]
        == teal));
    assert_eq!(
        posted[2].1["requests"],
        json!([
            { "insertText": { "objectId": format!("{}_notes", slide_ids[1]), "insertionIndex": 0, "text": "Start with enterprise." } },
            { "insertText": { "objectId": format!("{}_notes", slide_ids[3]), "insertionIndex": 0, "text": "Take questions." } },
        ])
    );

    // Added slides go where asked, with object IDs of their own.
    let added = result_json(&app, 2);
    assert_eq!(added["slidesAdded"], 1);
    let requests = posted[3].1["requests"].as_array().unwrap();
    assert_eq!(requests[0]["createSlide"]["insertionIndex"], 3);
    assert!(!slide_ids.contains(&requests[0]["createSlide"]["objectId"].as_str().unwrap()));
    assert!(requests.iter().any(|r| r.get("createTable").is_some()));
    assert!(!requests.iter().any(|r| r.get("deleteObject").is_some()));

    let outline = result_json(&app, 3);
    assert_eq!(outline["title"], "Q3 review");
    assert_eq!(outline["slides"][1]["text"], json!(["Highlights", "Revenue up / Churn down"]));

    // What can't be laid out is refused before anything is made in Drive.
    for (request, needle) in [(4, "unknown theme"), (5, "slide 2: a columns slide takes 2 to 4")] {
        let refused = tool_result(&app, request);
        assert_eq!(refused["is_error"], true, "{refused}");
        assert!(refused["content"].as_str().unwrap().contains(needle), "{refused}");
    }
    assert_eq!(mock.called.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn a_deck_whose_image_cannot_be_fetched_says_what_is_left_behind() {
    let (base, mock) = start(Mock { reject_images: true, ..Mock::default() }).await;
    let app = app(
        vec![
            Step::Reply(tool_use(
                "t1",
                "slides_create_presentation",
                json!({ "title": "Launch", "slides": [
                    { "title": "Launch" },
                    { "title": "The product", "imageUrl": "https://example.com/private.png" },
                ] }),
            )),
            Step::Reply(text("done")),
        ],
        &base,
        &[("SLIDES_TOOLS", "create_presentation")],
    )
    .await;
    run_to_completion(&app).await;
    assert_eq!(offered(&app, "slides_"), ["slides_create_presentation"]);
    let failed = tool_result(&app, 1);
    assert_eq!(failed["is_error"], true, "{failed}");
    let message = failed["content"].as_str().unwrap();
    assert!(message.contains("createImage"), "{message}");
    assert!(message.contains("public https link"), "{message}");
    assert!(message.contains("https://docs.google.com/presentation/d/deck-1/edit"), "{message}");
    assert_eq!(mock.called.lock().unwrap().len(), 2);
}
