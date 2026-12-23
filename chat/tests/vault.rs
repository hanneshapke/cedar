//! Encryption at rest across both servers: the real `cedar` and `cedar-chat` binaries, with the
//! chat turning encryption on, following cedar's lock, and turning it off again.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const KEY: &str = "test-key";
const SECRET: &str = "the plan nobody may read";
const PASSWORD: &str = "correct horse battery";

struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// `cedar` is another package's binary, so cargo does not build it for these tests by itself.
fn cedar_binary() -> PathBuf {
    let status = Command::new(env!("CARGO")).args(["build", "--quiet", "-p", "cedar", "--bin", "cedar"]).status().expect("running cargo");
    assert!(status.success(), "building cedar failed");
    let name = if cfg!(windows) { "cedar.exe" } else { "cedar" };
    let path = Path::new(env!("CARGO_BIN_EXE_cedar-chat")).with_file_name(name);
    assert!(path.exists(), "{} is not there", path.display());
    path
}

struct Stack {
    _cedar: Proc,
    _chat: Proc,
    cedar: String,
    chat: String,
    http: reqwest::Client,
}

impl Stack {
    fn start(dir: &Path) -> Self {
        let (cedar_port, chat_port) = (free_port(), free_port());
        let cedar = Command::new(cedar_binary())
            .env("DATABASE_URL", format!("sqlite://{}", dir.join("cedar.db").display()))
            .env("BIND_ADDR", format!("127.0.0.1:{cedar_port}"))
            .env("CEDAR_API_KEYS", KEY)
            .env("CEDAR_ADMIN_KEYS", KEY)
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let stack_cedar = format!("http://127.0.0.1:{cedar_port}");
        // The chat asks cedar how to open its database, so cedar comes first (as the app and the
        // systemd units start them).
        let deadline = Instant::now() + Duration::from_secs(60);
        while std::net::TcpStream::connect(("127.0.0.1", cedar_port)).is_err() {
            assert!(Instant::now() < deadline, "cedar never listened");
            std::thread::sleep(Duration::from_millis(50));
        }
        let chat = Command::new(env!("CARGO_BIN_EXE_cedar-chat"))
            .env("CHAT_DATABASE_URL", format!("sqlite://{}", dir.join("chat.db").display()))
            .env("CHAT_BIND_ADDR", format!("127.0.0.1:{chat_port}"))
            .env("CEDAR_URL", &stack_cedar)
            .env("CEDAR_API_KEY", KEY)
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        Self { _cedar: Proc(cedar), _chat: Proc(chat), cedar: stack_cedar, chat: format!("http://127.0.0.1:{chat_port}"), http: reqwest::Client::new() }
    }

    async fn call(&self, method: reqwest::Method, url: String, body: Option<Value>) -> Option<(u16, Value)> {
        let mut req = self.http.request(method, url).bearer_auth(KEY).timeout(Duration::from_secs(240));
        if let Some(body) = body {
            req = req.json(&body);
        }
        let resp = req.send().await.ok()?;
        let status = resp.status().as_u16();
        Some((status, resp.json().await.unwrap_or(Value::Null)))
    }

    async fn chat(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> (u16, Value) {
        self.call(method, format!("{}{path}", self.chat), body).await.expect("the chat answers")
    }

    async fn cedar(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> (u16, Value) {
        self.call(method, format!("{}{path}", self.cedar), body).await.expect("cedar answers")
    }

    /// Both servers restart themselves between states, so they are away for a moment each time.
    async fn wait_chat(&self, what: &str, path: &str, want: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            if let Some((200, body)) = self.call(reqwest::Method::GET, format!("{}{path}", self.chat), None).await {
                if want(&body) {
                    return body;
                }
            }
            assert!(Instant::now() < deadline, "the chat never was {what}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn wait_locked(&self) {
        self.wait_chat("locked", "/api/config", |c| c["locked"] == true).await;
    }

    /// Running, with the database open and encrypted.
    async fn wait_open(&self) {
        self.wait_chat("running", "/api/config", |c| c["locked"] == false).await;
        self.wait_chat("encrypted and unlocked", "/api/vault", |v| v["enabled"] == true && v["locked"] == false && v["changing"] == false).await;
    }

    async fn titles(&self) -> String {
        let (code, body) = self.chat(reqwest::Method::GET, "/api/conversations", None).await;
        assert_eq!(code, 200, "{body}");
        body.to_string()
    }
}

fn readable(dir: &Path, needle: &str) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| std::fs::read(e.path()).unwrap_or_default().windows(needle.len()).any(|w| w == needle.as_bytes()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

fn state(dir: &Path, file: &str) -> cedar_vault::db::DbState {
    cedar_vault::db::db_state(&dir.join(file)).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_chat_turns_encryption_on_follows_the_lock_and_turns_it_off() {
    use cedar_vault::db::DbState::{Encrypted, Plain};
    use reqwest::Method;
    let dir = tempfile::tempdir().unwrap();
    let stack = Stack::start(dir.path());
    let config = stack.wait_chat("running", "/api/config", |c| c["locked"] == false).await;
    assert_eq!(config["vault"], true);
    let (code, vault) = stack.chat(Method::GET, "/api/vault", None).await;
    assert_eq!((code, &vault), (200, &json!({ "available": true, "enabled": false, "locked": false, "devices": [], "changing": false, "manage": true })));

    // Something to protect in each database.
    let (code, body) = stack.chat(Method::POST, "/api/conversations", Some(json!({ "title": SECRET }))).await;
    assert_eq!(code, 201, "{body}");
    let (code, _) = stack.cedar(Method::PUT, "/v1/memory/profile", Some(json!({ "text": SECRET }))).await;
    assert_eq!(code, 200);
    assert!(!readable(dir.path(), SECRET).is_empty());

    // On, from the chat: one password, one recovery key, both databases.
    let (code, _) = stack.chat(Method::POST, "/api/vault", Some(json!({ "password": "short" }))).await;
    assert_eq!(code, 400);
    let (code, body) = stack.chat(Method::POST, "/api/vault", Some(json!({ "password": PASSWORD }))).await;
    assert_eq!(code, 202, "{body}");
    let recovery = body["recovery_key"].as_str().unwrap().to_string();
    stack.wait_open().await;
    assert_eq!((state(dir.path(), "cedar.db"), state(dir.path(), "chat.db")), (Encrypted, Encrypted));
    assert_eq!(readable(dir.path(), SECRET), Vec::<String>::new());
    assert!(stack.titles().await.contains(SECRET));

    // Locked from the chat: the page still loads, to show the lock screen, and nothing else does.
    assert_eq!(stack.chat(Method::POST, "/api/lock", None).await.0, 202);
    stack.wait_locked().await;
    let (code, body) = stack.chat(Method::GET, "/api/conversations", None).await;
    assert_eq!((code, body["error"]["code"].as_str()), (423, Some("locked")));
    assert_eq!(stack.chat(Method::POST, "/api/conversations", Some(json!({}))).await.0, 423);
    let page = stack.http.get(format!("{}/chat/", stack.chat)).send().await.unwrap();
    assert_eq!(page.status(), 200);
    let health = stack.http.get(format!("{}/healthz", stack.chat)).send().await.unwrap();
    assert_eq!(health.status(), 200);
    assert_eq!(stack.chat(Method::GET, "/api/vault", None).await.1["locked"], true);
    let (code, body) = stack.chat(Method::POST, "/api/unlock", Some(json!({ "password": "wrong horse battery" }))).await;
    assert_eq!((code, body["error"]["code"].as_str()), (403, Some("wrong_credential")));
    assert_eq!(stack.chat(Method::POST, "/api/unlock", Some(json!({ "password": PASSWORD }))).await.0, 202);
    stack.wait_open().await;
    assert!(stack.titles().await.contains(SECRET));

    // A device enrolls with the password, and a password is checked without changing anything.
    let (code, device) = stack.chat(Method::POST, "/api/vault/devices", Some(json!({ "name": "Phone", "password": PASSWORD }))).await;
    assert_eq!(code, 200, "{device}");
    assert_eq!(stack.chat(Method::POST, "/api/unlock", Some(json!({ "password": "nope nope nope" }))).await.0, 403);
    assert_eq!(stack.chat(Method::POST, "/api/unlock", Some(json!({ "password": PASSWORD }))).await.0, 200);

    // Locked at cedar, behind the chat's back: the chat follows, and the device opens both.
    assert_eq!(stack.cedar(Method::POST, "/v1/vault/lock", None).await.0, 202);
    stack.wait_locked().await;
    let proof = json!({ "device_id": device["device_id"], "device_secret": device["device_secret"] });
    assert_eq!(stack.chat(Method::POST, "/api/unlock", Some(proof.clone())).await.0, 202);
    stack.wait_open().await;

    // Turning encryption off takes more than a device, and nothing is decrypted before that is said.
    assert_eq!(stack.chat(Method::DELETE, "/api/vault", Some(proof.clone())).await.0, 400);
    assert_eq!(stack.chat(Method::GET, "/api/vault", None).await.1["changing"], false);
    assert_eq!((state(dir.path(), "cedar.db"), state(dir.path(), "chat.db")), (Encrypted, Encrypted));

    // A device removes itself with its own secret (as the phone apps do), and not with another.
    let path = format!("/api/vault/devices/{}", device["device_id"].as_str().unwrap());
    let (code, body) = stack.chat(Method::DELETE, &path, Some(json!({ "device_secret": "not-it" }))).await;
    assert_eq!((code, body["error"]["code"].as_str()), (403, Some("wrong_credential")));
    let (code, body) = stack.chat(Method::DELETE, &path, Some(json!({ "device_secret": device["device_secret"] }))).await;
    assert_eq!(code, 204, "{body}");
    assert_eq!(stack.chat(Method::POST, "/api/unlock", Some(proof)).await.0, 403);

    // And unlocked at cedar: the chat notices and opens too.
    assert_eq!(stack.chat(Method::POST, "/api/lock", None).await.0, 202);
    stack.wait_locked().await;
    assert_eq!(stack.cedar(Method::POST, "/v1/vault/unlock", Some(json!({ "recovery_key": recovery }))).await.0, 202);
    stack.wait_open().await;

    // Off: both databases are plain again and the key file is gone.
    assert_eq!(stack.chat(Method::DELETE, "/api/vault", Some(json!({ "password": "wrong wrong wrong" }))).await.0, 403);
    assert_eq!(stack.chat(Method::DELETE, "/api/vault", Some(json!({ "password": PASSWORD }))).await.0, 202);
    stack.wait_chat("unencrypted", "/api/vault", |v| v["enabled"] == false && v["locked"] == false && v["changing"] == false).await;
    assert_eq!((state(dir.path(), "cedar.db"), state(dir.path(), "chat.db")), (Plain, Plain));
    assert!(!dir.path().join("cedar.db.keys").exists());
    assert!(stack.titles().await.contains(SECRET));
}

#[tokio::test(flavor = "multi_thread")]
async fn encryption_turned_on_and_off_at_cedar_reaches_the_chat() {
    use cedar_vault::db::DbState::{Encrypted, Plain};
    use reqwest::Method;
    let dir = tempfile::tempdir().unwrap();
    let stack = Stack::start(dir.path());
    stack.wait_chat("running", "/api/config", |c| c["locked"] == false).await;
    assert_eq!(stack.chat(Method::POST, "/api/conversations", Some(json!({ "title": SECRET }))).await.0, 201);

    // On at cedar: the chat locks with it, and encrypts its own database at the unlock.
    assert_eq!(stack.cedar(Method::POST, "/v1/vault", Some(json!({ "password": PASSWORD }))).await.0, 202);
    stack.wait_locked().await;
    assert_eq!(stack.chat(Method::POST, "/api/unlock", Some(json!({ "password": PASSWORD }))).await.0, 202);
    stack.wait_open().await;
    assert_eq!(state(dir.path(), "chat.db"), Encrypted);
    assert_eq!(readable(dir.path(), SECRET), Vec::<String>::new());

    // Off at cedar: the chat still has its key in memory and decrypts while it can.
    assert_eq!(stack.cedar(Method::DELETE, "/v1/vault", Some(json!({ "password": PASSWORD }))).await.0, 202);
    let deadline = Instant::now() + Duration::from_secs(60);
    while state(dir.path(), "chat.db") != Plain {
        assert!(Instant::now() < deadline, "the chat's database stayed encrypted with no key left for it");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    stack.wait_chat("unencrypted", "/api/vault", |v| v["enabled"] == false && v["changing"] == false).await;
    assert!(stack.titles().await.contains(SECRET));
}
