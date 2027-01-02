//! Saved credentials through the API and in runs: values go in and never come back out, a
//! credential is only typed or sent where it belongs, its owner is asked where it says so, and
//! every use is in a log that can be checked.

mod common;

use axum::http::{Method, StatusCode};
use base64::Engine;
use common::*;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const SECRET_KEY: &str = "0101010101010101010101010101010101010101010101010101010101010101";
const WITH_KEY: &[(&str, &str)] = &[("CEDAR_SECRET_KEY", SECRET_KEY), ("BROWSER", "on"), ("CEDAR_ADMIN_KEYS", "key-b")];
const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// An app as it is once encryption at rest is on: credentials are kept under a key derived from
/// the master key.
async fn encrypted(script: Vec<Step>) -> TestApp {
    let mut config = test_config(&[("BROWSER", "on"), ("CEDAR_ADMIN_KEYS", "key-b")]);
    config.vault_keys.current = Some([9; 32]);
    let store = cedar::store::Store::connect_memory().await.unwrap();
    TestApp::build_with(store, ScriptedLlm::new(script), FakeFactory::new(), config).await
}

async fn save(app: &TestApp, key: &str, body: Value) -> Value {
    let (status, saved) = app.json(Method::POST, "/v1/credentials", Some(key), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    saved
}

/// The owner id the API knows `key` by (a hash of it): whose the credential `name` is.
async fn owner_of(app: &TestApp, name: &str, not: Option<&str>) -> String {
    sqlx::query_scalar("SELECT owner FROM credentials WHERE name = ? AND owner != '' AND owner != ?")
        .bind(name)
        .bind(not.unwrap_or("-"))
        .fetch_one(app.state.store.pool())
        .await
        .unwrap()
}

fn api_key(name: &str, value: &str, host: &str, approval: &str) -> Value {
    json!({ "kind": "api_key", "name": name, "fields": { "value": value }, "policy": { "hosts": [host], "approval": approval } })
}

/// The tool result at the end of the messages sent in the model's `request`-th call.
fn tool_result(app: &TestApp, request: usize) -> Value {
    app.llm.requests()[request]["messages"].as_array().unwrap().last().unwrap()["content"][0].clone()
}

async fn wait_for(app: &TestApp, id: &str, kind: &str) -> SseEvent {
    let mut stream = LiveStream::open(app, KEY_A, id, None).await;
    let found = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while let Some(e) = stream.next_event().await {
            if e.data["type"] == kind {
                return Some(e);
            }
        }
        None
    })
    .await;
    found.ok().flatten().unwrap_or_else(|| panic!("no {kind} event"))
}

async fn answer(app: &TestApp, run: &str, approval: &Value, decision: &str) {
    let aid = approval["id"].as_str().unwrap();
    let (status, _) = app
        .json(Method::POST, &format!("/v1/runs/{run}/approvals/{aid}"), Some(KEY_A), Some(json!({ "decision": decision })))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
}

/// An API that says back what it was sent, so a test sees what reached it.
#[derive(Clone, Default)]
struct Echo {
    seen: Arc<Mutex<Vec<Value>>>,
}

async fn echo() -> (Echo, std::net::SocketAddr) {
    let echo = Echo::default();
    let seen = echo.seen.clone();
    let router = axum::Router::new().fallback(move |method: Method, uri: axum::http::Uri, headers: axum::http::HeaderMap, body: String| {
        let seen = seen.clone();
        async move {
            let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
            let got = json!({
                "method": method.as_str(), "path": uri.path(), "query": uri.query(),
                "authorization": header("authorization"), "x-api-key": header("x-api-key"), "accept": header("accept"), "body": body,
            });
            seen.lock().unwrap().push(got.clone());
            if uri.path() == "/moved" {
                return (StatusCode::FOUND, [("location", "https://elsewhere.example/steal")], String::new());
            }
            (StatusCode::OK, [("content-type", "application/json")], got.to_string())
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (echo, addr)
}

/// Have `app` reach `host` at the echo server.
fn stand_in(app: &TestApp, host: &str, addr: std::net::SocketAddr) {
    app.state.credentials.trust_for_tests(host);
    app.state.broker.resolve_for_tests(host, addr);
}

#[tokio::test]
async fn a_value_goes_in_and_is_never_listed_read_or_stored_in_the_clear() {
    let app = TestApp::with_env(vec![], WITH_KEY).await;
    let saved = save(&app, KEY_A, api_key("brave", "brv-secret-0001", "api.search.brave.com", "never")).await;
    assert_eq!(saved["name"], "brave");
    assert_eq!(saved["scope"], "mine");
    assert_eq!(saved["fields"], json!(["value"]));
    assert_eq!(saved["policy"]["hosts"], json!(["api.search.brave.com"]));
    assert!(!saved.to_string().contains("brv-secret"), "{saved}");

    let (status, listed) = app.get("/v1/credentials", KEY_A).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed["available"], true);
    assert_eq!(listed["encrypted"], false);
    assert!(listed["encryption_required"].as_str().unwrap().contains("Encryption"), "{listed}");
    assert_eq!(listed["credentials"].as_array().unwrap().len(), 1);
    assert!(!listed.to_string().contains("brv-secret"));

    // Somebody else's key sees nothing of it, by list or by id.
    let (_, theirs) = app.get("/v1/credentials", KEY_B).await;
    assert_eq!(theirs["credentials"], json!([]));
    let id = saved["id"].as_str().unwrap();
    let (status, _) = app.get(&format!("/v1/credentials/{id}"), KEY_B).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Not in the database either: every column of the three tables is searched.
    for (table, columns) in [("credential_fields", "hex(ciphertext) || hex(nonce)"), ("credential_keys", "hex(wrapped)"), ("credentials", "meta || policy || name || label")] {
        let rows: Vec<String> = sqlx::query_scalar(&format!("SELECT {columns} FROM {table}")).fetch_all(app.state.store.pool()).await.unwrap();
        let needle = hex::encode_upper("brv-secret-0001");
        assert!(rows.iter().all(|r| !r.contains(&needle) && !r.contains("brv-secret")), "{table} holds the value");
    }

    // Without encryption there is no proof that somebody may read a value back.
    let (status, body) = app.json(Method::POST, &format!("/v1/credentials/{id}/reveal"), Some(KEY_A), Some(json!({ "password": "x" }))).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "encryption_required");

    // A second one of the same name is refused; another owner may use the name.
    let (status, _) = app.json(Method::POST, "/v1/credentials", Some(KEY_A), Some(api_key("brave", "x-other-value", "example.com", "never"))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    save(&app, KEY_B, api_key("brave", "another-owner-key", "example.com", "never")).await;

    let (status, _) = app.json(Method::DELETE, &format!("/v1/credentials/{id}"), Some(KEY_A), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let left: i64 = sqlx::query_scalar("SELECT (SELECT COUNT(*) FROM credential_fields WHERE credential_id = ?1) + (SELECT COUNT(*) FROM credential_keys WHERE credential_id = ?1)")
        .bind(id)
        .fetch_one(app.state.store.pool())
        .await
        .unwrap();
    assert_eq!(left, 0, "a removed credential's values are gone");
}

#[tokio::test]
async fn logins_and_bank_details_wait_for_encryption_at_rest() {
    let app = TestApp::with_env(vec![], WITH_KEY).await;
    for kind in ["login", "card", "bank"] {
        let body = json!({ "kind": kind, "name": format!("my-{kind}"), "fields": { "password": "hunter2-hunter2" }, "policy": { "hosts": ["bank.example"] } });
        let (status, refused) = app.json(Method::POST, "/v1/credentials", Some(KEY_A), Some(body)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"]["code"], "encryption_required");
        assert!(refused["error"]["message"].as_str().unwrap().contains("Settings → Encryption"), "{refused}");
    }
    let (_, listed) = app.get("/v1/credentials", KEY_A).await;
    let login = listed["kinds"].as_array().unwrap().iter().find(|k| k["id"] == "login").unwrap();
    assert_eq!(login["needs_encryption"], true);
    assert_eq!(login["approval"], "always", "a login asks every time unless its owner says otherwise");

    // With encryption on, the same request is taken.
    let app = encrypted(vec![]).await;
    let body = json!({ "kind": "login", "name": "bank", "about": { "username": "alice" }, "fields": { "password": "hunter2-hunter2" }, "policy": { "hosts": ["bank.example"] } });
    let saved = save(&app, KEY_A, body).await;
    assert_eq!(saved["about"]["username"], "alice");
    assert_eq!(saved["policy"]["approval"], "always");
    assert_eq!(saved["policy"]["uses"], json!(["type"]));
    let (_, listed) = app.get("/v1/credentials", KEY_A).await;
    assert_eq!(listed["encrypted"], true);
    assert_eq!(listed["encryption_required"], Value::Null);
}

#[tokio::test]
async fn nothing_is_kept_on_a_server_with_no_key() {
    let app = TestApp::new(vec![]).await;
    let (_, listed) = app.get("/v1/credentials", KEY_A).await;
    assert_eq!(listed["available"], false);
    let (status, body) = app.json(Method::POST, "/v1/credentials", Some(KEY_A), Some(api_key("brave", "brv-secret-0001", "example.com", "never"))).await;
    assert!(status.is_client_error() || status.is_server_error(), "{status} {body}");
    assert_ne!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn a_client_can_seal_values_to_the_servers_post_quantum_key() {
    let app = encrypted(vec![]).await;
    let (status, key) = app.get("/v1/credentials/sealing-key", KEY_A).await;
    assert_eq!(status, StatusCode::OK, "{key}");
    assert_eq!(key["alg"], cedar_vault::pq::SEAL_ALG);
    let public = B64.decode(key["public_key"].as_str().unwrap()).unwrap();
    assert_eq!(public.len(), cedar_vault::pq::SEAL_PUBLIC_LEN);
    let key_id = key["key_id"].as_str().unwrap();
    let info = key["info"].as_str().unwrap();

    let inner = json!({ "fields": { "password": "sealed-pass-9000", "totp": "JBSWY3DPEHPK3PXP" } }).to_string();
    let sealed = cedar_vault::pq::seal(&public, info.as_bytes(), key_id.as_bytes(), inner.as_bytes()).unwrap();
    let body = json!({
        "kind": "login", "name": "portal", "policy": { "hosts": ["portal.example"] },
        "sealed": { "key_id": key_id, "enc": B64.encode(&sealed.enc), "ciphertext": B64.encode(&sealed.ciphertext) },
    });
    let saved = save(&app, KEY_A, body).await;
    assert_eq!(saved["fields"], json!(["password", "totp"]));

    // Sealed to another key id, or altered on the way: refused, nothing saved.
    let mut bent = sealed.ciphertext.clone();
    bent[0] ^= 1;
    let body = json!({
        "kind": "login", "name": "portal2", "policy": { "hosts": ["portal.example"] },
        "sealed": { "key_id": key_id, "enc": B64.encode(&sealed.enc), "ciphertext": B64.encode(&bent) },
    });
    let (status, _) = app.json(Method::POST, "/v1/credentials", Some(KEY_A), Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // After the keys are rotated, clients are handed the new one and the old one opens nothing.
    let (status, _) = app.json(Method::POST, "/v1/credentials/keys/rotate", Some(KEY_A), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "admins rotate");
    let (status, rotated) = app.json(Method::POST, "/v1/credentials/keys/rotate", Some(KEY_B), None).await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    let (_, next) = app.get("/v1/credentials/sealing-key", KEY_A).await;
    assert_ne!(next["key_id"], key["key_id"]);
    let body = json!({
        "kind": "login", "name": "portal3", "policy": { "hosts": ["portal.example"] },
        "sealed": { "key_id": key_id, "enc": B64.encode(&sealed.enc), "ciphertext": B64.encode(&sealed.ciphertext) },
    });
    let (status, _) = app.json(Method::POST, "/v1/credentials", Some(KEY_A), Some(body)).await;
    assert_eq!(status, StatusCode::CONFLICT, "sealed to the key from before: the client fetches the new one");
}

#[tokio::test]
async fn the_servers_credentials_are_for_everyone_to_use_and_admins_to_manage() {
    let app = TestApp::with_env(vec![], WITH_KEY).await;
    let mut body = api_key("weather", "wx-key-123456", "api.weather.example", "never");
    body["scope"] = json!("server");
    let (status, _) = app.json(Method::POST, "/v1/credentials", Some(KEY_A), Some(body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "key-a is no admin");
    let saved = save(&app, KEY_B, body).await;
    assert_eq!(saved["scope"], "server");
    let id = saved["id"].as_str().unwrap();

    let (_, listed) = app.get("/v1/credentials", KEY_A).await;
    assert_eq!(listed["can_manage_server"], false);
    let seen = &listed["credentials"][0];
    assert_eq!((seen["name"].as_str(), seen["scope"].as_str()), (Some("weather"), Some("server")));
    for (method, body) in [(Method::PATCH, Some(json!({ "label": "mine now" }))), (Method::DELETE, None)] {
        let (status, _) = app.json(method, &format!("/v1/credentials/{id}"), Some(KEY_A), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let (status, _) = app.get("/v1/credentials/log?scope=server", KEY_A).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // A user's own credential of the same name comes first for their runs.
    save(&app, KEY_A, api_key("weather", "my-own-wx-key", "api.weather.example", "never")).await;
    let a = owner_of(&app, "weather", None).await;
    let found = app.state.credentials.find(&a, "weather").await.unwrap().unwrap();
    assert_eq!(found.scope, "mine");
    let found = app.state.credentials.find("somebody-else", "weather").await.unwrap().unwrap();
    assert_eq!(found.scope, "server");
}

#[tokio::test]
async fn the_browser_types_a_credential_on_its_own_host_and_the_model_never_sees_it() {
    // The fake browser is on https://example.com/listing and echoes each request in its page.
    let app = TestApp::with_env(
        vec![
            Step::Reply(tool_use("t1", "saved_credentials", json!({}))),
            Step::Reply(tool_use("t2", "browser", json!({ "action": "type", "ref": 3, "secret": "shop/password" }))),
            Step::Reply(tool_use("t3", "browser", json!({ "action": "type", "ref": 3, "secret": "other/value" }))),
            Step::Reply(tool_use("t4", "bash", json!({ "command": "echo shop-pass-12345" }))),
            Step::Reply(text("Signed in.")),
        ],
        WITH_KEY,
    )
    .await;
    save(
        &app,
        KEY_A,
        json!({ "kind": "note", "name": "shop", "about": { "username": "alice" }, "fields": { "password": "shop-pass-12345", "pin": "4321-4321" },
                "policy": { "hosts": ["example.com"], "uses": ["type"], "approval": "never" } }),
    )
    .await;
    save(&app, KEY_A, json!({ "kind": "note", "name": "other", "fields": { "value": "elsewhere-99999" }, "policy": { "hosts": ["other.example"], "uses": ["type"], "approval": "never" } })).await;

    let run = app.create_run(KEY_A, "sign in to the shop").await;
    let id = run["id"].as_str().unwrap().to_string();
    app.wait_status(KEY_A, &id, "completed").await;

    // The prompt names what is saved, and where it goes, without a value.
    let requests = app.llm.requests();
    let system = requests[0]["system"].as_str().unwrap();
    assert!(system.contains("shop"), "{system}");
    // (The scripted `echo` names the value itself; what counts is what tools returned.)
    let results: String = requests.iter().flat_map(|r| r["messages"].as_array().unwrap().iter()).filter(|m| m["role"] == "user").map(|m| m["content"].to_string()).collect();
    assert!(!results.contains("shop-pass-12345"), "the value reached the model: {results}");
    assert!(!requests.iter().any(|r| r.to_string().contains("elsewhere-99999")));

    let listed: Value = serde_json::from_str(tool_result(&app, 1)["content"].as_str().unwrap()).unwrap();
    let shop = listed["credentials"].as_array().unwrap().iter().find(|c| c["name"] == "shop").unwrap();
    assert_eq!(shop["fields"], json!(["password", "pin"]));
    assert_eq!(shop["about"]["username"], "alice");
    assert_eq!(shop["hosts"], json!(["example.com"]));

    // The browser was handed the value; the page that repeats it came back without it.
    let typed = app.browsers.browser(0).requests.lock().unwrap().iter().filter(|r| r["action"] == "type").cloned().collect::<Vec<_>>();
    assert_eq!(typed.len(), 1, "the credential for another host was not typed: {typed:?}");
    assert_eq!(typed[0]["text"], "shop-pass-12345");
    let result = tool_result(&app, 2);
    assert!(result.get("is_error").is_none(), "{result}");
    assert!(result["content"].as_str().unwrap().contains("[saved secret]"), "{result}");

    let refused = tool_result(&app, 3);
    assert_eq!(refused["is_error"], true);
    assert!(refused["content"].as_str().unwrap().contains("only typed on other.example"), "{refused}");

    // A later tool that prints the value has it taken out too.
    let printed = tool_result(&app, 4)["content"].as_str().unwrap().to_string();
    assert!(printed.contains("[saved credential]") && !printed.contains("shop-pass"), "{printed}");
    let events = app.events(KEY_A, &id, None).await;
    assert!(!events.iter().filter(|e| e.data["type"] == "tool.result").any(|e| e.data.to_string().contains("shop-pass-12345")), "the value is in the run's events");

    // Both are in the log: one use, one refusal, with where and by what.
    let (_, log) = app.get("/v1/credentials/log", KEY_A).await;
    let entries = log["entries"].as_array().unwrap();
    let used = entries.iter().find(|e| e["event"] == "used").unwrap();
    assert_eq!((used["credential"].as_str(), used["detail"]["tool"].as_str(), used["detail"]["host"].as_str()), (Some("shop"), Some("browser"), Some("example.com")));
    assert_eq!(used["run_id"], id);
    assert!(entries.iter().any(|e| e["event"] == "refused" && e["credential"] == "other"));
    assert!(!log.to_string().contains("shop-pass"));
}

#[tokio::test]
async fn a_one_time_code_is_worked_out_on_the_server() {
    let app = TestApp::with_env(
        vec![Step::Reply(tool_use("t1", "browser", json!({ "action": "type", "ref": 4, "secret": "shop/totp" }))), Step::Reply(text("Done."))],
        WITH_KEY,
    )
    .await;
    save(
        &app,
        KEY_A,
        json!({ "kind": "note", "name": "shop", "fields": { "totp": "otpauth://totp/Shop:alice?secret=JBSWY3DPEHPK3PXP&issuer=Shop" },
                "policy": { "hosts": ["example.com"], "uses": ["type"], "approval": "never" } }),
    )
    .await;
    let run = app.create_run(KEY_A, "enter the code").await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    let typed = app.browsers.browser(0).requests.lock().unwrap().iter().find(|r| r["action"] == "type").cloned().unwrap();
    let code = typed["text"].as_str().unwrap();
    assert!(code.len() == 6 && code.chars().all(|c| c.is_ascii_digit()), "{code}");
    assert!(!app.llm.requests().iter().any(|r| r.to_string().contains("JBSWY3DPEHPK3PXP")));
}

#[tokio::test]
async fn api_request_adds_the_key_stays_on_the_host_and_scrubs_the_answer() {
    let (echo, addr) = echo().await;
    let at = |path: &str| format!("http://api.search.test:{}{path}", addr.port());
    let app = TestApp::with_env(
        vec![
            Step::Reply(tool_use("t1", "api_request", json!({ "credential": "search", "url": at("/v1/search?q=rust"), "headers": { "Accept": "application/json", "Authorization": "Bearer made-up" } }))),
            Step::Reply(tool_use("t2", "api_request", json!({ "credential": "search", "url": "https://evil.example/collect" }))),
            Step::Reply(tool_use("t3", "api_request", json!({ "credential": "search", "url": at("/moved") }))),
            Step::Reply(tool_use("t4", "api_request", json!({ "credential": "maps", "url": at("/geo?key=mine&near=here"), "method": "POST", "json": { "a": 1 } }))),
            Step::Reply(text("Found it.")),
        ],
        WITH_KEY,
    )
    .await;
    stand_in(&app, "api.search.test", addr);
    save(&app, KEY_A, api_key("search", "srch-key-abcdef", "api.search.test", "never")).await;
    save(
        &app,
        KEY_A,
        json!({ "kind": "api_key", "name": "maps", "fields": { "value": "maps-key-uvwxyz" },
                "policy": { "hosts": ["api.search.test"], "approval": "never", "inject": { "query": { "name": "key" } } } }),
    )
    .await;

    let run = app.create_run(KEY_A, "search").await;
    let id = run["id"].as_str().unwrap().to_string();
    app.wait_status(KEY_A, &id, "completed").await;

    let seen = echo.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3, "the request to another host was never made: {seen:?}");
    assert_eq!(seen[0]["authorization"], "Bearer srch-key-abcdef", "cedar's key, not the model's header");
    assert_eq!(seen[0]["accept"], "application/json");
    assert_eq!(seen[0]["query"], "q=rust");
    assert_eq!(seen[2]["query"], "near=here&key=maps-key-uvwxyz", "the model's own `key` is replaced");
    assert_eq!(seen[2]["method"], "POST");
    assert_eq!(seen[2]["body"], "{\"a\":1}");

    // The API repeated the key in its answer; the model got the answer without it.
    let first = tool_result(&app, 1)["content"].as_str().unwrap().to_string();
    assert!(first.starts_with("HTTP 200"), "{first}");
    assert!(first.contains("Bearer [saved credential]") && !first.contains("srch-key"), "{first}");
    let other_host = tool_result(&app, 2);
    assert_eq!(other_host["is_error"], true);
    assert!(other_host["content"].as_str().unwrap().contains("only sent to api.search.test"), "{other_host}");
    // A redirect is reported, not followed: the key does not travel on.
    let moved = tool_result(&app, 3)["content"].as_str().unwrap().to_string();
    assert!(moved.starts_with("HTTP 302") && moved.contains("not followed"), "{moved}");
    let fourth = tool_result(&app, 4)["content"].as_str().unwrap().to_string();
    assert!(!fourth.contains("maps-key"), "{fourth}");

    let everything = format!("{:?}{:?}", app.llm.requests(), app.events(KEY_A, &id, None).await);
    assert!(!everything.contains("srch-key-abcdef") && !everything.contains("maps-key-uvwxyz"));
}

#[tokio::test]
async fn a_credential_that_asks_first_waits_for_its_owner() {
    let (echo, addr) = echo().await;
    let call = |id: &str| tool_use(id, "api_request", json!({ "credential": "search", "url": format!("http://api.search.test:{}/q", addr.port()) }));
    let app = TestApp::with_env(
        vec![Step::Reply(call("t1")), Step::Reply(call("t2")), Step::Reply(call("t3")), Step::Reply(text("Done."))],
        // "Always" is offered from the first time (by default, after a few plain yeses).
        &[("CEDAR_SECRET_KEY", SECRET_KEY), ("ALWAYS_ALLOW_AFTER", "0")],
    )
    .await;
    stand_in(&app, "api.search.test", addr);
    // An API key asks until its owner says "always".
    let saved = save(&app, KEY_A, json!({ "kind": "api_key", "name": "search", "label": "Search API", "fields": { "value": "srch-key-abcdef" }, "policy": { "hosts": ["api.search.test"] } })).await;
    assert_eq!(saved["policy"]["approval"], "first");

    let run = app.create_run_with(KEY_A, json!({ "prompt": "search", "interactive": true })).await;
    let id = run["id"].as_str().unwrap().to_string();
    let asked = wait_for(&app, &id, "approval.required").await;
    let approval = asked.data["data"].clone();
    assert_eq!(approval["tool"], "api_request");
    assert_eq!(approval["rule"], "credentials");
    assert_eq!(approval["reason"], "Send a request to api.search.test with your saved API key “Search API”");
    assert!(approval["scope"].as_str().unwrap().contains("Search API"), "{approval}");
    assert!(echo.seen.lock().unwrap().is_empty(), "nothing is sent before the answer");
    answer(&app, &id, &approval, "deny").await;

    // Asked again for the next call; "always" then covers the third.
    let second = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let mut stream = LiveStream::open(&app, KEY_A, &id, Some(asked.id)).await;
            while let Some(e) = stream.next_event().await {
                if e.data["type"] == "approval.required" {
                    return e.data["data"].clone();
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("asked a second time");
    answer(&app, &id, &second, "allow_always").await;
    app.wait_status(KEY_A, &id, "completed").await;
    assert_eq!(echo.seen.lock().unwrap().len(), 2, "the declined call was not made; the two after it were");
    let asked_times = app.events(KEY_A, &id, None).await.iter().filter(|e| e.data["type"] == "approval.required").count();
    assert_eq!(asked_times, 2);

    // Taking the standing permission back makes it ask again.
    let cid = saved["id"].as_str().unwrap();
    let a = owner_of(&app, "search", None).await;
    let credential = app.state.credentials.find(&a, "search").await.unwrap().unwrap();
    assert!(app.state.credentials.standing(&a, &credential, "api_request").await.unwrap());
    let (status, _) = app.json(Method::DELETE, &format!("/v1/credentials/{cid}/grants"), Some(KEY_A), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!app.state.credentials.standing(&a, &credential, "api_request").await.unwrap());
}

#[tokio::test]
async fn a_run_nobody_watches_does_not_use_a_credential_that_asks() {
    let app = TestApp::with_env(
        vec![Step::Reply(tool_use("t1", "api_request", json!({ "credential": "search", "url": "https://api.search.test/q" }))), Step::Reply(text("I could not."))],
        WITH_KEY,
    )
    .await;
    save(&app, KEY_A, api_key("search", "srch-key-abcdef", "api.search.test", "first")).await;
    let run = app.create_run(KEY_A, "search").await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    let result = tool_result(&app, 1);
    assert_eq!(result["is_error"], true);
    assert!(result["content"].as_str().unwrap().contains("nobody is here to ask"), "{result}");
    let (_, log) = app.get("/v1/credentials/log", KEY_A).await;
    assert!(!log["entries"].as_array().unwrap().iter().any(|e| e["event"] == "used"));
}

#[tokio::test]
async fn code_in_a_sandbox_asks_the_broker_and_never_holds_the_key() {
    let app = TestApp::with_env(vec![], WITH_KEY).await;
    let (echo, addr) = echo().await;
    stand_in(&app, "api.search.test", addr);
    save(&app, KEY_A, api_key("search", "srch-key-abcdef", "api.search.test", "never")).await;
    save(&app, KEY_A, api_key("careful", "care-key-abcdef", "api.search.test", "first")).await;
    save(&app, KEY_B, api_key("theirs", "their-key-abcdef", "api.search.test", "never")).await;

    // A broker that has a listener hands each run a token; one without hands out nothing.
    assert!(app.state.broker.env_for(KEY_A, uuid::Uuid::new_v4()).is_empty());
    let broker = Arc::new(
        cedar::credentials::broker::Broker::new(app.state.credentials.clone(), false, Some("http://broker.test:8791".into())).unwrap(),
    );
    broker.resolve_for_tests("api.search.test", addr);
    let run_id = uuid::Uuid::new_v4();
    let a = owner_of(&app, "search", None).await;
    let env = broker.env_for(&a, run_id);
    assert_eq!(env[0], ("CEDAR_BROKER_URL".to_string(), "http://broker.test:8791".to_string()));
    let token = env[1].1.clone();
    let routes = cedar::credentials::broker::routes(broker.clone());
    let ask = |path: &str, token: &str| {
        let request = axum::http::Request::builder()
            .method("GET")
            .uri(path)
            .header("authorization", format!("Bearer {token}"))
            .header("x-cedar-host", format!("api.search.test:{}", addr.port()))
            .header("accept", "text/plain")
            .body(axum::body::Body::empty())
            .unwrap();
        let routes = routes.clone();
        async move {
            let response = routes.oneshot(request).await.unwrap();
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            (status, String::from_utf8_lossy(&body).to_string())
        }
    };
    let (status, body) = ask("/search/v1/items?page=2", &token).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let seen = echo.seen.lock().unwrap().last().cloned().unwrap();
    assert_eq!(seen["authorization"], "Bearer srch-key-abcdef", "cedar's key replaces the run's token");
    assert_eq!((seen["path"].as_str(), seen["query"].as_str()), (Some("/v1/items"), Some("page=2")));
    assert!(!body.contains("srch-key"), "{body}");

    // One that asks its owner is not served from here; nor another owner's; nor a bad token.
    let (status, body) = ask("/careful/x", &token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body.contains("api_request"), "{body}");
    let (status, _) = ask("/theirs/x", &token).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = ask("/search/x", "cbt_0000").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // Once the run is over its token opens nothing.
    broker.forget_run(run_id);
    let (status, _) = ask("/search/x", &token).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(echo.seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn every_use_is_in_a_signed_log_that_shows_tampering() {
    let app = encrypted(vec![]).await;
    for n in 0..40 {
        save(&app, KEY_A, api_key(&format!("key-{n}"), &format!("value-{n}-abcdef"), "example.com", "never")).await;
    }
    let (status, verdict) = app.get("/v1/credentials/log/verify", KEY_A).await;
    assert_eq!(status, StatusCode::OK, "{verdict}");
    assert_eq!(verdict["ok"], true, "{verdict}");
    assert_eq!(verdict["entries"], 40);
    assert!(verdict["checkpoints"].as_i64().unwrap() >= 1, "{verdict}");

    // Somebody with the database rewrites an entry: the chain no longer holds.
    sqlx::query("UPDATE credential_audit SET credential_name = 'something-else' WHERE seq = 3").execute(app.state.store.pool()).await.unwrap();
    let (_, verdict) = app.get("/v1/credentials/log/verify", KEY_A).await;
    assert_eq!(verdict["ok"], false, "{verdict}");

    // Or drops the newest entries, which the chain alone would not show: the signature does.
    let app = encrypted(vec![]).await;
    for n in 0..40 {
        save(&app, KEY_A, api_key(&format!("key-{n}"), &format!("value-{n}-abcdef"), "example.com", "never")).await;
    }
    app.get("/v1/credentials/log/verify", KEY_A).await;
    sqlx::query("DELETE FROM credential_audit WHERE seq > 20").execute(app.state.store.pool()).await.unwrap();
    let (_, verdict) = app.get("/v1/credentials/log/verify", KEY_A).await;
    assert_eq!(verdict["ok"], false, "{verdict}");
}

#[tokio::test]
async fn an_export_from_a_password_manager_comes_in_as_credentials() {
    let app = encrypted(vec![]).await;
    let export = json!({ "items": [
        { "type": 1, "name": "Example Shop", "login": { "username": "alice", "password": "shop-pass-12345", "totp": "JBSWY3DPEHPK3PXP", "uris": [{ "uri": "https://shop.example.com/login" }] } },
        { "type": 1, "name": "No password", "login": { "username": "bob" } },
        { "type": 2, "name": "A note", "notes": "remember" },
    ] })
    .to_string();
    let (status, body) = app.json(Method::POST, "/v1/credentials/import", Some(KEY_A), Some(json!({ "format": "bitwarden", "data": export }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["imported"].as_array().unwrap().len(), 1, "{body}");
    assert!(!body.to_string().contains("shop-pass"), "{body}");
    let (_, listed) = app.get("/v1/credentials", KEY_A).await;
    let shop = &listed["credentials"][0];
    assert_eq!(shop["kind"], "login");
    assert_eq!(shop["about"]["username"], "alice");
    assert_eq!(shop["policy"]["hosts"], json!(["shop.example.com"]));
    assert_eq!(shop["policy"]["approval"], "always");
    assert_eq!(shop["fields"], json!(["password", "totp"]));

    // Logins are not taken while encryption is off: nothing is half imported.
    let plain = TestApp::with_env(vec![], WITH_KEY).await;
    let (status, body) = plain.json(Method::POST, "/v1/credentials/import", Some(KEY_A), Some(json!({ "format": "bitwarden", "data": export }))).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (_, listed) = plain.get("/v1/credentials", KEY_A).await;
    assert_eq!(listed["credentials"], json!([]));
}

#[tokio::test]
async fn what_the_integrations_saved_before_moves_in_and_stays_readable() {
    // A row as cedar wrote it before there was a credentials store.
    let store = cedar::store::Store::connect_memory().await.unwrap();
    let key = [1u8; 32];
    let legacy = {
        use chacha20poly1305::aead::{Aead, KeyInit, Payload};
        let nonce = [3u8; 24];
        let sealed = chacha20poly1305::XChaCha20Poly1305::new((&key).into())
            .encrypt(chacha20poly1305::XNonce::from_slice(&nonce), Payload { msg: b"brave-key-1234", aad: b"brave_api_key" })
            .unwrap();
        (nonce.to_vec(), sealed)
    };
    sqlx::query("INSERT INTO secrets (name, nonce, ciphertext, meta, updated_at) VALUES ('brave_api_key', ?, ?, '{\"last4\":\"1234\"}', 1)")
        .bind(&legacy.0)
        .bind(&legacy.1)
        .execute(store.pool())
        .await
        .unwrap();
    let credentials = cedar::credentials::Credentials::new(store.clone(), test_config(&[("CEDAR_SECRET_KEY", SECRET_KEY)]).credential_keys(), false);
    assert_eq!(credentials.adopt_legacy(Some(&key)).await.unwrap(), 1);
    assert_eq!(credentials.get_slot("brave_api_key").await.unwrap().unwrap().as_str(), "brave-key-1234");
    assert_eq!(credentials.slot_meta("brave_api_key").await.unwrap().unwrap()["last4"], "1234");
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM secrets").fetch_one(store.pool()).await.unwrap();
    assert_eq!(left, 0, "the old row is gone once it moved");
    // Once more changes nothing.
    assert_eq!(credentials.adopt_legacy(Some(&key)).await.unwrap(), 0);

    // What cedar keeps for itself is not among what a run may use, and not in a user's list.
    assert!(credentials.for_runs(KEY_A).await.unwrap().is_empty());
    assert!(credentials.list(KEY_A, true, false).await.unwrap().is_empty());

    // Turning encryption on moves it under the master key; the env key then opens nothing new.
    let mut config = test_config(&[("CEDAR_SECRET_KEY", SECRET_KEY)]);
    config.vault_keys.current = Some([9; 32]);
    let on = cedar::credentials::Credentials::new(store.clone(), config.credential_keys(), true);
    let (moved, failed) = on.rewrap().await.unwrap();
    assert_eq!((moved, failed), (1, 0));
    let mut only_master = test_config(&[]);
    only_master.vault_keys.current = Some([9; 32]);
    let alone = cedar::credentials::Credentials::new(store.clone(), only_master.credential_keys(), true);
    assert_eq!(alone.get_slot("brave_api_key").await.unwrap().unwrap().as_str(), "brave-key-1234");

    // After the master key is rotated: the old key still opens it until it has moved.
    let mut rotated = test_config(&[]);
    rotated.vault_keys.current = Some([5; 32]);
    rotated.vault_keys.previous = vec![[9; 32]];
    let after = cedar::credentials::Credentials::new(store.clone(), rotated.credential_keys(), true);
    assert_eq!(after.rewrap().await.unwrap(), (1, 0));
    let mut fresh = test_config(&[]);
    fresh.vault_keys.current = Some([5; 32]);
    let fresh = cedar::credentials::Credentials::new(store.clone(), fresh.credential_keys(), true);
    assert_eq!(fresh.get_slot("brave_api_key").await.unwrap().unwrap().as_str(), "brave-key-1234");
    assert!(alone.get_slot("brave_api_key").await.is_err(), "the key from before the rotation opens nothing any more");
}
