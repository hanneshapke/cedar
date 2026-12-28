//! Encryption at rest across both servers: the real `cedar` and `cedar-chat` binaries, with the
//! chat turning encryption on, following cedar's lock, and turning it off again.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const KEY: &str = "test-key";
const SECRET: &str = "the plan nobody may read";
const PASSWORD: &str = "correct horse battery";

struct Proc(Child);

/// Kill a server and wait until it is gone. On Windows, one that has restarted itself is a child of
/// the process started here (see `cedar_vault::restart`), and would live on with the database and
/// the port.
fn stop(child: &mut Child) {
    if cfg!(windows) && matches!(child.try_wait(), Ok(None)) {
        let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()]).stdout(Stdio::null()).status();
        // It doesn't wait for them to let go of their files.
        std::thread::sleep(Duration::from_millis(500));
    }
    let _ = child.kill();
    let _ = child.wait();
}

impl Drop for Proc {
    fn drop(&mut self) {
        stop(&mut self.0);
    }
}

/// Held while a port is looked for and while a process starts. macOS keeps a socket from child
/// processes in a second step, after opening it: a process that another test starts in between has it
/// too, and the port stays taken for as long as that process runs.
static STARTING: Mutex<()> = Mutex::new(());

fn free_port() -> u16 {
    let _starting = STARTING.lock().unwrap();
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn start(command: &mut Command) -> Child {
    let _starting = STARTING.lock().unwrap();
    command.stdin(Stdio::null()).spawn().unwrap()
}

fn port_of(url: &str) -> u16 {
    url.rsplit(':').next().unwrap().parse().unwrap()
}

/// `cedar` is another package's binary, so cargo does not build it for these tests by itself.
fn cedar_binary() -> PathBuf {
    let status = start(Command::new(env!("CARGO")).args(["build", "--quiet", "-p", "cedar", "--bin", "cedar"])).wait().unwrap();
    assert!(status.success(), "building cedar failed");
    let name = if cfg!(windows) { "cedar.exe" } else { "cedar" };
    let path = Path::new(env!("CARGO_BIN_EXE_cedar-chat")).with_file_name(name);
    assert!(path.exists(), "{} is not there", path.display());
    path
}

struct Stack {
    _cedar: Proc,
    _chat: Proc,
    dir: PathBuf,
    cedar: String,
    chat: String,
    http: reqwest::Client,
}

impl Stack {
    fn start(dir: &Path) -> Self {
        let (cedar_port, chat_port) = (free_port(), free_port());
        let cedar = Self::start_cedar(dir, cedar_port);
        let stack_cedar = format!("http://127.0.0.1:{cedar_port}");
        let chat = Self::start_chat(dir, chat_port, &stack_cedar);
        Self { _cedar: cedar, _chat: chat, dir: dir.into(), cedar: stack_cedar, chat: format!("http://127.0.0.1:{chat_port}"), http: reqwest::Client::new() }
    }

    /// Stop cedar and start one on the database in `dir` at the same address.
    fn replace_cedar(&mut self, dir: &Path) {
        stop(&mut self._cedar.0);
        self._cedar = Self::start_cedar(dir, port_of(&self.cedar));
    }

    fn stop_chat(&mut self) {
        stop(&mut self._chat.0);
    }

    fn restart_chat(&mut self) {
        self.stop_chat();
        self._chat = Self::start_chat(&self.dir, port_of(&self.chat), &self.cedar);
    }

    fn start_cedar(dir: &Path, cedar_port: u16) -> Proc {
        let cedar = start(
            Command::new(cedar_binary())
                .env("DATABASE_URL", format!("sqlite://{}", dir.join("cedar.db").display()))
                .env("BIND_ADDR", format!("127.0.0.1:{cedar_port}"))
                .env("CEDAR_API_KEYS", KEY)
                .env("CEDAR_ADMIN_KEYS", KEY)
                .env("RUST_LOG", "error"),
        );
        // The chat asks cedar how to open its database, so cedar comes first (as the app and the
        // systemd units start them).
        let deadline = Instant::now() + Duration::from_secs(60);
        while std::net::TcpStream::connect(("127.0.0.1", cedar_port)).is_err() {
            assert!(Instant::now() < deadline, "cedar never listened");
            std::thread::sleep(Duration::from_millis(50));
        }
        Proc(cedar)
    }

    fn start_chat(dir: &Path, chat_port: u16, cedar: &str) -> Proc {
        Proc(start(
            Command::new(env!("CARGO_BIN_EXE_cedar-chat"))
                .env("CHAT_DATABASE_URL", format!("sqlite://{}", dir.join("chat.db").display()))
                .env("CHAT_BIND_ADDR", format!("127.0.0.1:{chat_port}"))
                .env("CEDAR_URL", cedar)
                .env("CEDAR_API_KEY", KEY)
                .env("RUST_LOG", "error"),
        ))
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

/// An empty cedar at the address says that encryption is off, which is true of its own database.
#[tokio::test(flavor = "multi_thread")]
async fn another_cedar_saying_encryption_is_off_does_not_decrypt_the_chat() {
    use cedar_vault::db::DbState::{Encrypted, Plain};
    use reqwest::Method;
    let (dir, empty) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut stack = Stack::start(dir.path());
    stack.wait_chat("running", "/api/config", |c| c["locked"] == false).await;
    assert_eq!(stack.chat(Method::POST, "/api/conversations", Some(json!({ "title": SECRET }))).await.0, 201);
    assert_eq!(stack.chat(Method::POST, "/api/vault", Some(json!({ "password": PASSWORD }))).await.0, 202);
    stack.wait_open().await;

    stack.replace_cedar(empty.path());
    // The chat asks every 5 seconds.
    tokio::time::sleep(Duration::from_secs(12)).await;
    assert_eq!(state(dir.path(), "chat.db"), Encrypted);
    let status = stack.chat(Method::GET, "/api/vault", None).await.1;
    assert_eq!((&status["enabled"], &status["changing"]), (&json!(true), &json!(false)), "{status}");
    assert!(stack.titles().await.contains(SECRET));

    // The real one is back, locked, and the chat follows it again.
    stack.replace_cedar(dir.path());
    stack.wait_locked().await;
    assert_eq!(stack.chat(Method::POST, "/api/unlock", Some(json!({ "password": PASSWORD }))).await.0, 202);
    stack.wait_open().await;
    assert!(stack.titles().await.contains(SECRET));

    // Should the real one be gone for good, the owner can still say so.
    stack.replace_cedar(empty.path());
    assert_eq!(stack.chat(Method::DELETE, "/api/vault", Some(json!({ "password": PASSWORD }))).await.0, 202);
    stack.wait_chat("unencrypted", "/api/vault", |v| v["enabled"] == false && v["changing"] == false).await;
    assert_eq!(state(dir.path(), "chat.db"), Plain);
    assert!(stack.titles().await.contains(SECRET));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plain_database_in_place_of_the_chats_is_refused() {
    use cedar_vault::db::DbState::{Encrypted, Plain};
    use reqwest::Method;
    let dir = tempfile::tempdir().unwrap();
    let mut stack = Stack::start(dir.path());
    stack.wait_chat("running", "/api/config", |c| c["locked"] == false).await;
    stack.stop_chat();
    let (db, planted) = (dir.path().join("chat.db"), dir.path().join("planted.db"));
    std::fs::copy(&db, &planted).unwrap();
    stack.restart_chat();
    stack.wait_chat("running", "/api/config", |c| c["locked"] == false).await;
    assert_eq!(stack.chat(Method::POST, "/api/vault", Some(json!({ "password": PASSWORD }))).await.0, 202);
    stack.wait_open().await;

    let plant = || {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(dir.path().join(format!("chat.db{suffix}")));
        }
        std::fs::copy(&planted, &db).unwrap();
    };
    stack.stop_chat();
    plant();
    stack.restart_chat();
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = stack._chat.0.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "the chat took the planted database");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert!(!status.success());
    assert_eq!(state(dir.path(), "chat.db"), Plain);

    // As when cedar fails to turn encryption off after the chat decrypted: the owner's password
    // allowed it, so it is encrypted again rather than refused.
    assert_eq!(stack.cedar(Method::PUT, "/v1/vault/keys/chat", Some(json!({ "encrypted": false, "password": PASSWORD }))).await.0, 200);
    stack.restart_chat();
    stack.wait_open().await;
    assert_eq!(state(dir.path(), "chat.db"), Encrypted);
    assert_eq!(stack.cedar(Method::GET, "/v1/vault/keys/chat", None).await.1["may_be_plain"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_chat_moves_to_a_rotated_master_key() {
    use reqwest::Method;
    let dir = tempfile::tempdir().unwrap();
    let stack = Stack::start(dir.path());
    stack.wait_chat("running", "/api/config", |c| c["locked"] == false).await;
    assert_eq!(stack.chat(Method::POST, "/api/conversations", Some(json!({ "title": SECRET }))).await.0, 201);
    assert_eq!(stack.chat(Method::POST, "/api/vault", Some(json!({ "password": PASSWORD }))).await.0, 202);
    stack.wait_open().await;
    // Null while cedar restarts or is locked.
    let key = async || match stack.http.get(format!("{}/v1/vault/keys/chat", stack.cedar)).bearer_auth(KEY).send().await {
        Ok(answer) => answer.json::<Value>().await.unwrap_or_default(),
        Err(_) => Value::Null,
    };
    // The chat has the current key, opened its database with it, and told cedar so.
    let caught_up = async |old: &Value| {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let now = key().await;
            if now["key"].is_string() && now["key"] != *old && now["previous_keys"] == json!([]) {
                break;
            }
            assert!(Instant::now() < deadline, "the chat never moved: {now}");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        stack.wait_open().await;
        assert!(stack.titles().await.contains(SECRET));
        assert!(!std::fs::read_to_string(dir.path().join("cedar.db.keys")).unwrap().contains("previous"));
    };

    // From the chat, which opens both again by itself.
    let first = key().await["key"].clone();
    assert_eq!(stack.chat(Method::POST, "/api/vault/rotate", Some(json!({ "password": "wrong horse battery" }))).await.0, 403);
    let (code, body) = stack.chat(Method::POST, "/api/vault/rotate", Some(json!({ "password": PASSWORD, "new_password": "a much better one" }))).await;
    assert_eq!(code, 202, "{body}");
    assert!(body["recovery_key"].is_string());
    caught_up(&first).await;
    let status = stack.chat(Method::GET, "/api/vault", None).await.1;
    assert!(status["chat_key_id"].is_null(), "{status}");

    // At cedar, unlocked again before the chat has asked: it still notices.
    let second = key().await["key"].clone();
    assert_eq!(stack.cedar(Method::POST, "/v1/vault/rotate", Some(json!({ "password": "a much better one" }))).await.0, 202);
    let deadline = Instant::now() + Duration::from_secs(30);
    while stack.http.post(format!("{}/v1/vault/unlock", stack.cedar)).bearer_auth(KEY).json(&json!({ "password": "a much better one" })).send().await.map_or(0, |r| r.status().as_u16()) != 202 {
        assert!(Instant::now() < deadline, "cedar never restarted locked");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    caught_up(&second).await;
}

/// Behind a proxy on this computer, as with `tailscale serve`: it says who is asking.
#[tokio::test(flavor = "multi_thread")]
async fn somebody_guessing_on_the_lock_screen_does_not_shut_the_owner_out() {
    use reqwest::Method;
    let dir = tempfile::tempdir().unwrap();
    let stack = Stack::start(dir.path());
    stack.wait_chat("running", "/api/config", |c| c["locked"] == false).await;
    assert_eq!(stack.chat(Method::POST, "/api/vault", Some(json!({ "password": PASSWORD }))).await.0, 202);
    stack.wait_open().await;
    assert_eq!(stack.chat(Method::POST, "/api/lock", None).await.0, 202);
    stack.wait_locked().await;
    let unlock = async |forwarded: &str, password: &str| {
        let request = stack.http.post(format!("{}/api/unlock", stack.chat)).header("x-forwarded-for", forwarded);
        request.json(&json!({ "password": password })).send().await.unwrap().status().as_u16()
    };
    let mut codes = Vec::new();
    while codes.last() != Some(&429) {
        assert!(codes.len() < 12, "never made to wait: {codes:?}");
        // A made-up address in front of the proxy's changes nothing.
        codes.push(unlock(&format!("203.0.113.{}, 198.51.100.7", codes.len()), "guess guess").await);
    }
    assert_eq!(unlock("198.51.100.8", PASSWORD).await, 202, "after {codes:?}");
    stack.wait_open().await;
}
