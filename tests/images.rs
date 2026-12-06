//! Image generation: the `/v1/images` routes that choose where pictures are made, and
//! `generate_image`, the agent's tool, against a provider that speaks OpenAI's images API.

mod common;

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use common::*;
use serde_json::{json, Value};
use std::io::Cursor;
use std::sync::{Arc, Mutex};

const SECRET_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const ENV: &[(&str, &str)] = &[("CEDAR_SECRET_KEY", SECRET_KEY), ("CEDAR_ADMIN_KEYS", KEY_B)];

/// The `authorization` header and the body of a request.
type Asked = (Option<String>, Value);

/// What the provider was asked.
#[derive(Clone, Default)]
struct Provider {
    asked: Arc<Mutex<Vec<Asked>>>,
    /// What `data[0]` of the next answers is; `None` answers with an error.
    answer: Arc<Mutex<Option<Value>>>,
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    image::DynamicImage::new_rgb8(width, height)
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn key_of(headers: &HeaderMap) -> Option<String> {
    headers.get("authorization").map(|v| v.to_str().unwrap().to_string())
}

/// A provider on this computer: `/v1/models` wants the key `sk-right`, `/v1/images/generations`
/// answers with what the test set, and `/picture.png` is a picture behind a link.
async fn provider() -> (String, Provider) {
    let provider = Provider::default();
    let router = Router::new()
        .route(
            "/v1/models",
            get(|headers: HeaderMap| async move {
                match key_of(&headers).as_deref() {
                    Some("Bearer sk-right") => (StatusCode::OK, Json(json!({ "data": [] }))),
                    _ => (StatusCode::UNAUTHORIZED, Json(json!({ "error": { "message": "bad key" } }))),
                }
            }),
        )
        .route(
            "/v1/images/generations",
            post(|State(p): State<Provider>, headers: HeaderMap, Json(body): Json<Value>| async move {
                p.asked.lock().unwrap().push((key_of(&headers), body));
                match p.answer.lock().unwrap().clone() {
                    Some(first) => (StatusCode::OK, Json(json!({ "data": [first] }))),
                    None => (StatusCode::PAYMENT_REQUIRED, Json(json!({ "error": { "message": "out of credit" } }))),
                }
            }),
        )
        .route("/picture.png", get(|headers: HeaderMap| async move {
            // The key is the provider's API's, not for wherever its links lead.
            assert_eq!(key_of(&headers), None);
            png(8, 8)
        }))
        .with_state(provider.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (address, provider)
}

fn group<'a>(catalog: &'a Value, id: &str) -> &'a Value {
    catalog["groups"].as_array().unwrap().iter().find(|g| g["id"] == id).unwrap()
}

fn tool_names(request: &Value) -> Vec<String> {
    request["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
}

/// The last tool result in the messages of the model's `call`th request.
fn tool_result(app: &TestApp, call: usize) -> Value {
    app.llm.requests()[call]["messages"].as_array().unwrap().last().unwrap()["content"][0].clone()
}

#[tokio::test]
async fn pictures_are_off_until_an_admin_names_where_they_are_made() {
    let (address, _) = provider().await;
    let app = TestApp::with_env(vec![], ENV).await;
    let (status, images) = app.get("/v1/images", KEY_A).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((images["mode"].as_str(), images["tool"].as_bool(), images["storage"].as_bool()), (Some("off"), Some(true), Some(true)), "{images}");
    assert_eq!((&images["remote"], images["private_runs"].as_bool()), (&Value::Null, Some(true)), "{images}");
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    let generation = group(&catalog, "image_generation");
    assert_eq!((generation["label"].as_str(), generation["available"].as_bool()), (Some("Image generation"), Some(false)), "{generation}");
    assert!(generation["reason"].as_str().unwrap().contains("Settings"), "{generation}");

    // Only an admin chooses, and no key learns nothing.
    assert_eq!(app.json(Method::GET, "/v1/images", None, None).await.0, StatusCode::UNAUTHORIZED);
    let spec = json!({ "mode": "remote", "base_url": address, "model": "flux", "api_key": "sk-right" });
    assert_eq!(app.json(Method::PUT, "/v1/admin/images", Some(KEY_A), Some(spec.clone())).await.0, StatusCode::FORBIDDEN);
    assert_eq!(app.json(Method::DELETE, "/v1/admin/images/local", Some(KEY_A), None).await.0, StatusCode::FORBIDDEN);

    // A provider is asked for its models first: a wrong key, or nobody there, saves nothing.
    for (bad, why) in [
        (json!({ "mode": "remote" }), "base_url"),
        (json!({ "mode": "remote", "base_url": address }), "model is missing"),
        (json!({ "mode": "remote", "base_url": "ftp://x", "model": "flux" }), "http(s)"),
        (json!({ "mode": "remote", "base_url": address, "model": "flux", "api_key": "sk-wrong" }), "key"),
        (json!({ "mode": "remote", "base_url": "http://127.0.0.1:9/v1", "model": "flux" }), "127.0.0.1"),
    ] {
        let (status, refused) = app.json(Method::PUT, "/v1/admin/images", Some(KEY_B), Some(bad.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {refused}");
        assert!(refused["error"]["message"].as_str().unwrap().contains(why), "{refused}");
    }
    assert_eq!(app.get("/v1/images", KEY_A).await.1["mode"], "off");

    let (status, images) = app.json(Method::PUT, "/v1/admin/images", Some(KEY_B), Some(spec)).await;
    assert_eq!(status, StatusCode::OK, "{images}");
    assert_eq!(images["mode"], "remote");
    assert_eq!(images["remote"], json!({ "base_url": format!("{address}/v1"), "model": "flux", "host": "127.0.0.1",
                                         "key_saved": true, "leaves_computer": false }));
    // The key is in no answer.
    assert!(!images.to_string().contains("sk-right"));
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    let generation = group(&catalog, "image_generation");
    assert_eq!((generation["available"].as_bool(), generation["tools"][0]["name"].as_str()), (Some(true), Some("generate_image")), "{generation}");

    // Another model at the same provider keeps the key; the choice outlives a restart.
    let (status, images) = app.json(Method::PUT, "/v1/admin/images", Some(KEY_B), Some(json!({ "mode": "remote", "model": "flux-2" }))).await;
    assert_eq!((status, images["remote"]["model"].as_str(), images["remote"]["key_saved"].as_bool()), (StatusCode::OK, Some("flux-2"), Some(true)), "{images}");
    app.state.integrations.reload().await.unwrap();
    let images = app.get("/v1/images", KEY_A).await.1;
    assert_eq!((images["mode"].as_str(), images["remote"]["key_saved"].as_bool()), (Some("remote"), Some(true)), "{images}");

    // Off keeps the provider for the next time; the tool is withdrawn.
    let (status, images) = app.json(Method::PUT, "/v1/admin/images", Some(KEY_B), Some(json!({ "mode": "off" }))).await;
    assert_eq!((status, images["mode"].as_str(), images["remote"]["model"].as_str()), (StatusCode::OK, Some("off"), Some("flux-2")), "{images}");
    assert_eq!(group(&app.get("/v1/tools", KEY_A).await.1, "image_generation")["available"], false);

    // A provider at another address does not get the key that was saved for this one.
    let (elsewhere, _) = provider().await;
    let elsewhere = elsewhere.replace("127.0.0.1", "localhost");
    let (status, refused) = app.json(Method::PUT, "/v1/admin/images", Some(KEY_B), Some(json!({ "mode": "remote", "base_url": elsewhere, "model": "flux" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(refused["error"]["message"].as_str().unwrap().contains("key"), "{refused}");
}

#[tokio::test]
async fn a_provider_key_needs_somewhere_to_be_kept() {
    let (address, _) = provider().await;
    let app = TestApp::with_env(vec![], &[("CEDAR_ADMIN_KEYS", KEY_B)]).await;
    assert_eq!(app.get("/v1/images", KEY_A).await.1["storage"], false);
    let spec = json!({ "mode": "remote", "base_url": address, "model": "flux", "api_key": "sk-right" });
    let (status, refused) = app.json(Method::PUT, "/v1/admin/images", Some(KEY_B), Some(spec)).await;
    assert_ne!(status, StatusCode::OK, "{refused}");
    assert!(refused["error"]["message"].as_str().unwrap().contains("CEDAR_SECRET_KEY"), "{refused}");
    assert_eq!(app.get("/v1/images", KEY_A).await.1["mode"], "off");
}

#[tokio::test]
async fn it_can_be_kept_from_the_agent() {
    let (address, _) = provider().await;
    let app = TestApp::with_env(vec![], &[("IMAGE_GENERATION", "off"), ("CEDAR_ADMIN_KEYS", KEY_B), ("CEDAR_SECRET_KEY", SECRET_KEY)]).await;
    assert_eq!(app.get("/v1/images", KEY_A).await.1["tool"], false);
    let spec = json!({ "mode": "remote", "base_url": address, "model": "flux", "api_key": "sk-right" });
    assert_eq!(app.json(Method::PUT, "/v1/admin/images", Some(KEY_B), Some(spec)).await.0, StatusCode::CONFLICT);
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    assert_eq!(group(&catalog, "image_generation")["reason"], "Turned off on the server (IMAGE_GENERATION=off)");
}

#[tokio::test]
async fn the_agent_makes_a_picture() {
    let (address, provider) = provider().await;
    let script = vec![
        Step::Reply(tool_use("t1", "generate_image", json!({ "prompt": "a red fox in snow", "path": "out/fox.jpg", "aspect": "landscape", "seed": 7 }))),
        Step::Reply(text("done")),
        Step::Reply(tool_use("t2", "generate_image", json!({ "prompt": "a heron", "path": "heron.png" }))),
        Step::Reply(text("done")),
        Step::Reply(tool_use("t3", "generate_image", json!({ "prompt": "a heron", "path": "again.png" }))),
        Step::Reply(text("done")),
        Step::Reply(tool_use("t4", "generate_image", json!({ "prompt": "a heron", "path": "broke.png" }))),
        Step::Reply(text("done")),
    ];
    let app = TestApp::with_env(script, ENV).await;
    let spec = json!({ "mode": "remote", "base_url": address, "model": "flux", "api_key": "sk-right" });
    assert_eq!(app.json(Method::PUT, "/v1/admin/images", Some(KEY_B), Some(spec)).await.0, StatusCode::OK);
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);

    // The provider's PNG becomes the JPEG the path asks for, written by cedar.
    *provider.answer.lock().unwrap() = Some(json!({ "b64_json": b64(&png(1216, 832)) }));
    let run = app.create_run(KEY_A, "draw a fox").await;
    let mut id = run["id"].as_str().unwrap().to_string();
    app.wait_status(KEY_A, &id, "completed").await;
    assert!(tool_names(&app.llm.requests()[0]).contains(&"generate_image".to_string()));
    let result = tool_result(&app, 1);
    assert_eq!(result["is_error"], Value::Null, "{result}");
    let said = result.to_string();
    assert!(said.contains("wrote out/fox.jpg: 1216x832 pixels") && said.contains("made by flux at 127.0.0.1"), "{said}");
    let sandbox = app.factory.sandbox(0);
    let saved = sandbox.files.lock().unwrap()["out/fox.jpg"].clone();
    assert!(saved.starts_with(&[0xFF, 0xD8]));
    let asked = provider.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0.as_deref(), Some("Bearer sk-right"));
    // The description and nothing else of the conversation.
    assert_eq!(asked[0].1, json!({ "model": "flux", "prompt": "a red fox in snow", "n": 1, "size": "1216x832",
                                    "response_format": "b64_json", "seed": 7 }));

    // A provider that answers with a link: the picture is fetched from it, without the key.
    *provider.answer.lock().unwrap() = Some(json!({ "url": format!("{address}/picture.png") }));
    let run = app.create_run_with(KEY_A, json!({ "prompt": "a heron", "parent_id": id })).await;
    id = run["id"].as_str().unwrap().to_string();
    app.wait_status(KEY_A, &id, "completed").await;
    let said = tool_result(&app, 3).to_string();
    assert!(said.contains("wrote heron.png: 8x8 pixels"), "{said}");

    // What is not a picture is not saved as one.
    *provider.answer.lock().unwrap() = Some(json!({ "b64_json": b64(b"<svg onload=alert(1)>") }));
    let run = app.create_run_with(KEY_A, json!({ "prompt": "again", "parent_id": id })).await;
    id = run["id"].as_str().unwrap().to_string();
    app.wait_status(KEY_A, &id, "completed").await;
    let result = tool_result(&app, 5);
    assert_eq!(result["is_error"], true, "{result}");
    assert!(result.to_string().contains("not a picture"), "{result}");

    // What the provider says went wrong reaches the model.
    *provider.answer.lock().unwrap() = None;
    let run = app.create_run_with(KEY_A, json!({ "prompt": "again", "parent_id": id })).await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    let result = tool_result(&app, 7);
    assert_eq!(result["is_error"], true, "{result}");
    assert!(result.to_string().contains("127.0.0.1 refused the picture (402 Payment Required): out of credit"), "{result}");
    let files = sandbox.files.lock().unwrap();
    assert!(!files.contains_key("again.png") && !files.contains_key("broke.png"));
}

#[tokio::test]
async fn a_private_run_sends_no_description_to_a_provider() {
    let app = TestApp::with_env(vec![Step::Reply(text("hello")), Step::Reply(text("hello")), Step::Reply(text("hello"))], ENV).await;
    // A provider somewhere else, as it is after an admin saved it.
    let setting = json!({ "mode": "remote", "base_url": "https://images.example/v1", "model": "flux" });
    app.state.store.set_setting("image_generation", Some(&setting)).await.unwrap();
    app.state.integrations.reload().await.unwrap();
    let images = app.get("/v1/images", KEY_A).await.1;
    assert_eq!((images["remote"]["leaves_computer"].as_bool(), images["private_runs"].as_bool()), (Some(true), Some(false)), "{images}");

    let run = app.create_run(KEY_A, "hi").await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    assert!(tool_names(&app.llm.requests()[0]).contains(&"generate_image".to_string()));
    let run = app.create_run_with(KEY_A, json!({ "prompt": "hi", "private": true })).await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    assert!(!tool_names(&app.llm.requests()[1]).contains(&"generate_image".to_string()));

    // One on this computer is no third party: private runs keep the tool.
    let setting = json!({ "mode": "remote", "base_url": "http://localhost:8188/v1", "model": "flux" });
    app.state.store.set_setting("image_generation", Some(&setting)).await.unwrap();
    app.state.integrations.reload().await.unwrap();
    assert_eq!(app.get("/v1/images", KEY_A).await.1["private_runs"], true);
    let run = app.create_run_with(KEY_A, json!({ "prompt": "hi", "private": true })).await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    assert!(tool_names(&app.llm.requests()[2]).contains(&"generate_image".to_string()));
}
