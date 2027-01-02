//! Encryption at rest, end to end: the real `cedar` binary, a database file, and the lock.

use serde_json::{json, Value};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const KEY: &str = "test-key";
const SECRET: &str = "the plan nobody may read";

/// Held while a port is looked for and while a server starts. macOS keeps a socket from child
/// processes in a second step, after opening it: a server that another test starts in between has it
/// too, and the port stays taken for as long as that server runs.
static STARTING: Mutex<()> = Mutex::new(());

struct Server {
    child: Child,
    base: String,
    http: reqwest::Client,
}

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

impl Drop for Server {
    fn drop(&mut self) {
        stop(&mut self.child);
    }
}

impl Server {
    fn start(dir: &Path, extra: &[(&str, &str)]) -> Self {
        Self::start_logging(dir, extra, None)
    }

    /// With what it logs in the file `log`, if one is given.
    fn start_logging(dir: &Path, extra: &[(&str, &str)], log: Option<&Path>) -> Self {
        let out = || log.map_or_else(Stdio::inherit, |log| std::fs::File::options().create(true).append(true).open(log).unwrap().into());
        let starting = STARTING.lock().unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let child = Command::new(env!("CARGO_BIN_EXE_cedar"))
            .env("DATABASE_URL", format!("sqlite://{}", dir.join("cedar.db").display()))
            .env("BIND_ADDR", format!("127.0.0.1:{port}"))
            .env("CEDAR_API_KEYS", format!("{KEY},plain-key"))
            .env("CEDAR_ADMIN_KEYS", KEY)
            .env("RUST_LOG", "warn")
            .envs(extra.iter().copied())
            .stdin(Stdio::null())
            .stdout(out())
            .stderr(out())
            .spawn()
            .unwrap();
        drop(starting);
        Self { child, base: format!("http://127.0.0.1:{port}"), http: reqwest::Client::new() }
    }

    async fn call(&self, method: reqwest::Method, path: &str, key: &str, body: Option<Value>) -> Option<(u16, Value)> {
        let mut req = self.http.request(method, format!("{}{path}", self.base)).bearer_auth(key).timeout(Duration::from_secs(20));
        if let Some(body) = body {
            req = req.json(&body);
        }
        let resp = req.send().await.ok()?;
        let status = resp.status().as_u16();
        Some((status, resp.json().await.unwrap_or(Value::Null)))
    }

    async fn get(&self, path: &str) -> (u16, Value) {
        self.call(reqwest::Method::GET, path, KEY, None).await.expect("the server answers")
    }

    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        self.call(reqwest::Method::POST, path, KEY, Some(body)).await.expect("the server answers")
    }

    /// The server restarts itself between states, so it is away for a moment each time.
    async fn wait_for(&self, what: &str, want: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some((200, status)) = self.call(reqwest::Method::GET, "/v1/vault", KEY, None).await {
                if want(&status) {
                    return status;
                }
            }
            assert!(Instant::now() < deadline, "the server never became {what}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn wait_locked(&self) {
        self.wait_for("locked", |s| s["locked"] == true).await;
    }

    async fn wait_unlocked(&self) -> Value {
        self.wait_for("unlocked", |s| s["enabled"] == true && s["locked"] == false).await
    }

    async fn profile(&self) -> String {
        let (status, body) = self.get("/v1/memory/profile").await;
        assert_eq!(status, 200, "{body}");
        body.to_string()
    }
}

fn file_contains(path: &Path, needle: &str) -> bool {
    let bytes = std::fs::read(path).unwrap_or_default();
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_database_is_encrypted_locked_and_unlocked() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("cedar.db");
    let keys = dir.path().join("cedar.db.keys");
    let server = Server::start(dir.path(), &[]);
    let status = server.wait_for("ready", |s| s["locked"] == false).await;
    assert_eq!(status, json!({ "available": true, "enabled": false, "locked": false, "devices": [] }));

    // Something to protect, readable in the file as things are.
    let (code, body) = server.call(reqwest::Method::PUT, "/v1/memory/profile", KEY, Some(json!({ "text": SECRET }))).await.unwrap();
    assert_eq!(code, 200, "{body}");
    assert!(file_contains(&db, SECRET) || file_contains(&dir.path().join("cedar.db-wal"), SECRET));

    // Only an admin turns it on, and not with a password that short.
    let (code, _) = server.call(reqwest::Method::POST, "/v1/vault", "plain-key", Some(json!({ "password": "long enough" }))).await.unwrap();
    assert_eq!(code, 403);
    let (code, _) = server.post("/v1/vault", json!({ "password": "short" })).await;
    assert_eq!(code, 400);
    assert!(!keys.exists());
    let (code, body) = server.post("/v1/vault", json!({ "password": "correct horse battery" })).await;
    assert_eq!(code, 202, "{body}");
    let recovery = body["recovery_key"].as_str().unwrap().to_string();

    // Locked: it says so and does nothing else.
    server.wait_locked().await;
    let (code, body) = server.get("/v1/memory/profile").await;
    assert_eq!((code, body["error"]["code"].as_str()), (423, Some("locked")));
    let (code, _) = server.post("/v1/runs", json!({ "prompt": "hi" })).await;
    assert_eq!(code, 423);
    let health = server.http.get(format!("{}/healthz", server.base)).send().await.unwrap();
    assert_eq!(health.status(), 200);
    let ready = server.http.get(format!("{}/readyz", server.base)).send().await.unwrap();
    assert_eq!(ready.status(), 503);
    assert_eq!(server.call(reqwest::Method::GET, "/v1/vault", "not-a-key", None).await.unwrap().0, 401);
    let (code, body) = server.post("/v1/vault/unlock", json!({ "password": "wrong horse battery" })).await;
    assert_eq!((code, body["error"]["code"].as_str()), (403, Some("wrong_credential")));
    let (code, _) = server.post("/v1/vault/unlock", json!({})).await;
    assert_eq!(code, 400);

    // The first unlock encrypts what was there.
    let (code, body) = server.post("/v1/vault/unlock", json!({ "password": "correct horse battery" })).await;
    assert_eq!(code, 202, "{body}");
    server.wait_unlocked().await;
    assert!(server.profile().await.contains(SECRET));
    assert_eq!(cedar_vault::db::db_state(&db).unwrap(), cedar_vault::db::DbState::Encrypted);
    for file in ["cedar.db", "cedar.db-wal", "cedar.db.keys"] {
        assert!(!file_contains(&dir.path().join(file), SECRET), "{file} can be read");
    }
    // What is written from now on is encrypted too.
    server.call(reqwest::Method::PUT, "/v1/memory/profile", KEY, Some(json!({ "text": format!("{SECRET}, revised") }))).await.unwrap();
    assert!(!file_contains(&dir.path().join("cedar.db-wal"), "revised"));

    // The chat in front gets a key for its own database, an ordinary key does not.
    let (code, body) = server.get("/v1/vault/keys/chat").await;
    assert_eq!(code, 200);
    assert_eq!(body["key"].as_str().unwrap().len(), 64);
    assert_eq!(server.call(reqwest::Method::GET, "/v1/vault/keys/chat", "plain-key", None).await.unwrap().0, 403);
    // It says when its database is encrypted, and takes that back only with the password.
    assert_eq!(body["may_be_plain"], true);
    let put = |key: &'static str, body: Value| server.call(reqwest::Method::PUT, "/v1/vault/keys/chat", key, Some(body));
    assert_eq!(put("plain-key", json!({ "encrypted": true })).await.unwrap().0, 403);
    assert_eq!(put(KEY, json!({ "encrypted": true })).await.unwrap().0, 200);
    assert_eq!(server.get("/v1/vault/keys/chat").await.1["may_be_plain"], false);
    assert_eq!(put(KEY, json!({ "encrypted": false })).await.unwrap().0, 400);
    assert_eq!(put(KEY, json!({ "encrypted": false, "password": "nope nope nope" })).await.unwrap().0, 403);
    assert_eq!(server.get("/v1/vault/keys/chat").await.1["may_be_plain"], false);
    assert_eq!(put(KEY, json!({ "encrypted": false, "password": "correct horse battery" })).await.unwrap().0, 200);

    // A device is enrolled with the password and then unlocks by itself.
    let (code, _) = server.post("/v1/vault/devices", json!({ "name": "Phone", "password": "nope nope nope" })).await;
    assert_eq!(code, 403);
    let (code, device) = server.post("/v1/vault/devices", json!({ "name": "Phone", "password": "correct horse battery" })).await;
    assert_eq!(code, 200, "{device}");
    let device = json!({ "device_id": device["device_id"], "device_secret": device["device_secret"] });
    assert_eq!(server.get("/v1/vault").await.1["devices"][0]["name"], "Phone");
    // Unlocking is all it does: it enrolls no other, sets no password, turns nothing off.
    let with = |more: Value| {
        let mut body = device.clone();
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        Some(body)
    };
    for (method, path, body) in [
        (reqwest::Method::POST, "/v1/vault/devices", with(json!({ "name": "Another" }))),
        (reqwest::Method::PUT, "/v1/vault/password", with(json!({ "new_password": "of the thief's choosing" }))),
        (reqwest::Method::DELETE, "/v1/vault", with(json!({}))),
    ] {
        let (code, body) = server.call(method, path, KEY, body).await.unwrap();
        assert_eq!(code, 400, "{path}: {body}");
    }
    let status = server.get("/v1/vault").await.1;
    assert_eq!((status["enabled"].as_bool(), status["devices"].as_array().unwrap().len()), (Some(true), 1));
    assert_eq!(server.call(reqwest::Method::POST, "/v1/vault/lock", "plain-key", None).await.unwrap().0, 403);
    assert_eq!(server.call(reqwest::Method::POST, "/v1/vault/lock", KEY, None).await.unwrap().0, 202);
    server.wait_locked().await;
    assert_eq!(server.post("/v1/vault/unlock", device.clone()).await.0, 202);
    server.wait_unlocked().await;
    assert!(server.profile().await.contains("revised"));

    // A new password replaces the old one; the recovery key still works.
    let (code, body) = server
        .call(reqwest::Method::PUT, "/v1/vault/password", KEY, Some(json!({ "password": "correct horse battery", "new_password": "a much better one" })))
        .await
        .unwrap();
    assert_eq!(code, 200, "{body}");
    assert_eq!(server.post("/v1/vault/unlock", json!({ "password": "correct horse battery" })).await.0, 403);
    assert_eq!(server.post("/v1/vault/unlock", json!({ "password": "a much better one" })).await.0, 200);
    assert_eq!(server.post("/v1/vault/unlock", json!({ "recovery_key": recovery })).await.0, 200);

    // A removed device no longer unlocks.
    let id = device["device_id"].as_str().unwrap();
    assert_eq!(server.call(reqwest::Method::DELETE, &format!("/v1/vault/devices/{id}"), KEY, None).await.unwrap().0, 204);
    assert_eq!(server.post("/v1/vault/unlock", device).await.0, 403);

    // Turning it off decrypts the database and removes the key file.
    assert_eq!(server.call(reqwest::Method::DELETE, "/v1/vault", KEY, Some(json!({ "password": "wrong wrong wrong" }))).await.unwrap().0, 403);
    assert_eq!(server.call(reqwest::Method::DELETE, "/v1/vault", KEY, Some(json!({ "recovery_key": recovery }))).await.unwrap().0, 202);
    server.wait_for("unencrypted", |s| s["enabled"] == false && s["locked"] == false).await;
    assert!(!keys.exists());
    assert_eq!(cedar_vault::db::db_state(&db).unwrap(), cedar_vault::db::DbState::Plain);
    assert!(server.profile().await.contains("revised"));
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_passwords_are_slowed_down_and_an_unlock_file_starts_unlocked() {
    let dir = tempfile::tempdir().unwrap();
    {
        let server = Server::start(dir.path(), &[]);
        server.wait_for("ready", |s| s["locked"] == false).await;
        assert_eq!(server.post("/v1/vault", json!({ "password": "correct horse battery" })).await.0, 202);
        server.wait_locked().await;
        let mut codes = Vec::new();
        for _ in 0..7 {
            codes.push(server.post("/v1/vault/unlock", json!({ "password": "guess guess" })).await.0);
        }
        assert_eq!(codes[..5], [403; 5]);
        assert!(codes[5..].contains(&429), "{codes:?}");
    }

    // One who guesses makes only themselves wait, and keys that nobody can guess never do.
    {
        std::fs::create_dir(dir.path().join("guard")).unwrap();
        let server = Server::start(&dir.path().join("guard"), &[]);
        server.wait_for("ready", |s| s["locked"] == false).await;
        let password = json!({ "password": "correct horse battery" });
        let recovery = json!({ "recovery_key": server.post("/v1/vault", password.clone()).await.1["recovery_key"] });
        server.wait_locked().await;
        assert_eq!(server.post("/v1/vault/unlock", password.clone()).await.0, 202);
        server.wait_unlocked().await;
        let (_, device) = server.post("/v1/vault/devices", json!({ "name": "Phone", "password": "correct horse battery" })).await;
        assert_eq!(server.post("/v1/vault/lock", json!({})).await.0, 202);
        server.wait_locked().await;
        let from = async |key: &str, source: &str, body: &Value| {
            let request = server.http.post(format!("{}/v1/vault/unlock", server.base)).bearer_auth(key).header("x-cedar-attempt-from", source);
            request.json(body).send().await.unwrap().status().as_u16()
        };
        let guess = json!({ "password": "guess guess" });
        let blocked = async |key: &str, source: &str| {
            for _ in 0..12 {
                if from(key, source, &guess).await == 429 {
                    return;
                }
            }
            panic!("{key} from {source:?} was never made to wait");
        };
        blocked(KEY, "address 192.0.2.1").await;
        // Wrong keys don't count against anyone, however many.
        for _ in 0..20 {
            assert_eq!(from(KEY, "address 192.0.2.2", &json!({ "device_id": device["device_id"], "device_secret": "00" })).await, 403);
        }
        assert_eq!(from(KEY, "address 192.0.2.2", &guess).await, 403);
        // A key that isn't trusted can't pass for others to get round its own wait.
        blocked("plain-key", "address 192.0.2.3").await;
        assert_eq!(from("plain-key", "address 192.0.2.4", &guess).await, 429);
        assert_eq!(from(KEY, "address 192.0.2.2", &password).await, 202, "the right password was refused");
        server.wait_unlocked().await;
        // The same on an open server, for the source that has to wait.
        blocked(KEY, "address 192.0.2.1").await;
        for key in [&device, &recovery] {
            assert_eq!(from(KEY, "address 192.0.2.1", key).await, 200);
        }
    }

    // A server that has to come back by itself reads the password from a file.
    let file = dir.path().join("unlock");
    std::fs::write(&file, "correct horse battery\n").unwrap();
    {
        let server = Server::start(dir.path(), &[("CEDAR_UNLOCK_FILE", file.to_str().unwrap())]);
        server.wait_unlocked().await;
    }
    // With something else in the file it starts locked rather than not at all.
    std::fs::write(&file, "not the password").unwrap();
    let server = Server::start(dir.path(), &[("CEDAR_UNLOCK_FILE", file.to_str().unwrap())]);
    server.wait_locked().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_database_without_its_key_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    {
        let server = Server::start(dir.path(), &[]);
        server.wait_for("ready", |s| s["locked"] == false).await;
        assert_eq!(server.post("/v1/vault", json!({ "password": "correct horse battery" })).await.0, 202);
        server.wait_locked().await;
        assert_eq!(server.post("/v1/vault/unlock", json!({ "password": "correct horse battery" })).await.0, 202);
        server.wait_unlocked().await;
    }
    std::fs::remove_file(dir.path().join("cedar.db.keys")).unwrap();
    let mut server = Server::start(dir.path(), &[]);
    let status = tokio::task::spawn_blocking(move || server.child.wait().unwrap()).await.unwrap();
    assert!(!status.success());
}

/// The key opens the database whatever the password is changed to, so no log may hold it.
#[tokio::test(flavor = "multi_thread")]
async fn the_database_key_is_not_logged() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    let server = Server::start_logging(dir.path(), &[("RUST_LOG", "trace")], Some(&log));
    server.wait_for("ready", |s| s["locked"] == false).await;
    assert_eq!(server.post("/v1/vault", json!({ "password": "correct horse battery" })).await.0, 202);
    server.wait_locked().await;
    assert_eq!(server.post("/v1/vault/unlock", json!({ "password": "correct horse battery" })).await.0, 202);
    server.wait_unlocked().await;
    server.profile().await;
    let keys = cedar_vault::Vault::load(&dir.path().join("cedar.db.keys")).unwrap().unwrap();
    let master = keys.unlock(&cedar_vault::Credential::Password("correct horse battery".into())).unwrap();
    // Statements before encryption are logged, which shows that the log is on.
    assert!(file_contains(&log, "sqlx::query"));
    assert!(!file_contains(&log, master.db_key(cedar_vault::CEDAR_DB).to_hex().as_str()), "the key is in the log");
}

/// What a crash leaves while encryption is turned off goes at the next start, before the unlock.
#[tokio::test(flavor = "multi_thread")]
async fn an_unfinished_copy_is_removed_while_still_locked() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), &[]);
    server.wait_for("ready", |s| s["locked"] == false).await;
    assert_eq!(server.post("/v1/vault", json!({ "password": "correct horse battery" })).await.0, 202);
    server.wait_locked().await;
    drop(server);
    let copy = dir.path().join("cedar.db.rekey");
    std::fs::write(&copy, SECRET).unwrap();
    let server = Server::start(dir.path(), &[]);
    server.wait_locked().await;
    assert!(!copy.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plain_database_in_place_of_the_encrypted_one_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (db, planted) = (dir.path().join("cedar.db"), dir.path().join("planted.db"));
    let password = json!({ "password": "correct horse battery" });
    {
        let server = Server::start(dir.path(), &[]);
        server.wait_for("ready", |s| s["locked"] == false).await;
        assert_eq!(server.post("/v1/vault", password.clone()).await.0, 202);
        server.wait_locked().await;
        // Still plain: encrypted at the first unlock.
        std::fs::copy(&db, &planted).unwrap();
        assert_eq!(server.post("/v1/vault/unlock", password.clone()).await.0, 202);
        server.wait_unlocked().await;
        server.call(reqwest::Method::PUT, "/v1/memory/profile", KEY, Some(json!({ "text": SECRET }))).await.unwrap();
    }
    let aside = dir.path().join("aside");
    std::fs::create_dir(&aside).unwrap();
    for file in ["cedar.db", "cedar.db-wal", "cedar.db-shm"] {
        let _ = std::fs::rename(dir.path().join(file), aside.join(file));
    }
    std::fs::copy(&planted, &db).unwrap();
    let mut server = Server::start(dir.path(), &[]);
    server.wait_locked().await;
    assert_eq!(server.post("/v1/vault/unlock", password.clone()).await.0, 202);
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = server.child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "the planted database was taken");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert!(!status.success());
    assert_eq!(cedar_vault::db::db_state(&db).unwrap(), cedar_vault::db::DbState::Plain, "it was taken in");

    // With the real one back, all is as it was.
    std::fs::remove_file(&db).unwrap();
    for file in std::fs::read_dir(&aside).unwrap() {
        let file = file.unwrap();
        std::fs::rename(file.path(), dir.path().join(file.file_name())).unwrap();
    }
    let server = Server::start(dir.path(), &[]);
    server.wait_locked().await;
    assert_eq!(server.post("/v1/vault/unlock", password).await.0, 202);
    server.wait_unlocked().await;
    assert!(server.profile().await.contains(SECRET));
}

/// A copy of the key file with the old password opens everything until the master key is replaced.
#[tokio::test(flavor = "multi_thread")]
async fn a_rotated_master_key_shuts_out_everything_from_before() {
    use reqwest::Method;
    let dir = tempfile::tempdir().unwrap();
    let keys = dir.path().join("cedar.db.keys");
    let (old, new) = (json!({ "password": "correct horse battery" }), json!({ "password": "a much better one" }));
    let mut server = Server::start(dir.path(), &[]);
    server.wait_for("ready", |s| s["locked"] == false).await;
    let (_, body) = server.post("/v1/vault", old.clone()).await;
    let old_recovery = json!({ "recovery_key": body["recovery_key"] });
    server.wait_locked().await;
    assert_eq!(server.post("/v1/vault/unlock", old.clone()).await.0, 202);
    server.wait_unlocked().await;
    server.call(Method::PUT, "/v1/memory/profile", KEY, Some(json!({ "text": SECRET }))).await.unwrap();
    let (_, device) = server.post("/v1/vault/devices", json!({ "name": "Phone", "password": "correct horse battery" })).await;
    let old_keys = std::fs::read(&keys).unwrap();
    let old_chat_key = server.get("/v1/vault/keys/chat").await.1["key"].clone();

    // Only an admin with the password or the recovery key, and not with a password that short.
    let with = |proof: &Value, new_password: &str| {
        let mut body = proof.clone();
        body["new_password"] = json!(new_password);
        body
    };
    let refused = server.call(Method::POST, "/v1/vault/rotate", "plain-key", Some(with(&old, "a much better one"))).await.unwrap().0;
    assert_eq!(refused, 403);
    for (body, code) in [(with(&json!({ "password": "nope nope nope" }), "a much better one"), 403), (with(&device, "a much better one"), 400), (with(&old, "short"), 400), (old_recovery.clone(), 400)] {
        assert_eq!(server.post("/v1/vault/rotate", body).await.0, code);
    }
    assert_eq!(std::fs::read(&keys).unwrap(), old_keys);

    let (code, body) = server.post("/v1/vault/rotate", with(&old, "a much better one")).await;
    assert_eq!(code, 202, "{body}");
    let recovery = json!({ "recovery_key": body["recovery_key"] });
    server.wait_locked().await;
    for proof in [&old, &old_recovery, &device] {
        assert_eq!(server.post("/v1/vault/unlock", proof.clone()).await.0, 403);
    }
    assert_eq!(server.post("/v1/vault/unlock", new.clone()).await.0, 202);
    server.wait_unlocked().await;
    assert!(server.profile().await.contains(SECRET));
    assert_eq!(server.post("/v1/vault/unlock", recovery.clone()).await.0, 200);
    assert_eq!(server.get("/v1/vault").await.1["devices"], json!([]));

    // The chat gets the new key, and the old one until it says that its database has moved.
    let chat = server.get("/v1/vault/keys/chat").await.1;
    assert_ne!(chat["key"], old_chat_key);
    assert_eq!(chat["previous_keys"], json!([old_chat_key]));
    // Not if it says so of the old key, as a chat does that was slow to encrypt.
    let id = |key: &Value| cedar_vault::DbKey::from_hex(key.as_str().unwrap()).unwrap().id();
    for said in [json!({ "encrypted": true }), json!({ "encrypted": true, "key_id": id(&old_chat_key) })] {
        assert_eq!(server.call(Method::PUT, "/v1/vault/keys/chat", KEY, Some(said)).await.unwrap().0, 200);
        assert_eq!(server.get("/v1/vault/keys/chat").await.1["previous_keys"], json!([old_chat_key]));
    }
    server.call(Method::PUT, "/v1/vault/keys/chat", KEY, Some(json!({ "encrypted": true, "key_id": id(&chat["key"]) }))).await.unwrap();
    assert_eq!(server.get("/v1/vault/keys/chat").await.1["previous_keys"], json!([]));
    assert!(!file_contains(&keys, "previous"), "an old key is still in the key file");

    // What an attacker kept opens its own key file still, but no longer the database.
    stop(&mut server.child);
    let new_keys = std::fs::read(&keys).unwrap();
    std::fs::write(&keys, old_keys).unwrap();
    let mut server = Server::start(dir.path(), &[]);
    server.wait_locked().await;
    assert_eq!(server.post("/v1/vault/unlock", old).await.0, 202);
    let deadline = Instant::now() + Duration::from_secs(30);
    while server.child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "the old key file still opens the database");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    std::fs::write(&keys, new_keys).unwrap();
    let server = Server::start(dir.path(), &[]);
    server.wait_locked().await;
    assert_eq!(server.post("/v1/vault/unlock", recovery).await.0, 202);
    server.wait_unlocked().await;
    assert!(server.profile().await.contains(SECRET));
}

/// Which file unlocks it at the start says nothing about whether somebody wants it locked now.
#[tokio::test(flavor = "multi_thread")]
async fn a_lock_holds_against_the_unlock_file_until_somebody_unlocks() {
    let dir = tempfile::tempdir().unwrap();
    let password = json!({ "password": "correct horse battery" });
    let file = dir.path().join("unlock");
    std::fs::write(&file, "correct horse battery").unwrap();
    let extra = [("CEDAR_UNLOCK_FILE", file.to_str().unwrap())];
    let noted = dir.path().join("cedar.db.keys.locked");
    // Longer than a start that unlocks itself takes.
    let stays_locked = async |server: &Server| {
        server.wait_locked().await;
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(server.get("/v1/vault").await.1["locked"], true, "it unlocked itself");
        }
    };
    {
        let server = Server::start(dir.path(), &extra);
        server.wait_for("ready", |s| s["locked"] == false).await;
        // Turning encryption on is no lock: the file opens it.
        assert_eq!(server.post("/v1/vault", password.clone()).await.0, 202);
        server.wait_unlocked().await;
        assert!(!noted.exists());

        // Not a lock that would not hold: here it can't be noted.
        std::fs::create_dir(&noted).unwrap();
        assert_eq!(server.post("/v1/vault/lock", json!({})).await.0, 500);
        assert_eq!(server.get("/v1/vault").await.1["locked"], false);
        std::fs::remove_dir(&noted).unwrap();

        assert_eq!(server.post("/v1/vault/lock", json!({})).await.0, 202);
        stays_locked(&server).await;
    }
    // Nor does a crash or a reboot undo it, or a wrong password.
    {
        let server = Server::start(dir.path(), &extra);
        stays_locked(&server).await;
        assert_eq!(server.post("/v1/vault/unlock", json!({ "password": "guess guess" })).await.0, 403);
        assert!(noted.exists());
        assert_eq!(server.post("/v1/vault/unlock", password).await.0, 202);
        server.wait_unlocked().await;
        assert!(!noted.exists());
    }
    // Somebody unlocked it, so it comes back by itself again.
    let server = Server::start(dir.path(), &extra);
    server.wait_unlocked().await;
}

/// A sandbox that is left running has a workspace's plain files in memory. A stand-in for `docker`
/// keeps its containers as files in a folder, so this needs no daemon.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn no_container_is_left_while_locked_or_stopped() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    const OTHERS: [&str; 4] = ["another-cedars", "another-files", "not-cedars", "unknown"];
    let (docker, containers) = (dir.path().join("docker"), dir.path().join("containers"));
    let down = dir.path().join("down");
    std::fs::create_dir(&containers).unwrap();
    // `ps` finds a container by its label or volume, which is the first line of its file; the second
    // is the cedar that made it. The database's folder has that cedar's id.
    let script = format!(
        "#!/bin/sh\n[ -e '{down}' ] && exit 1\ncd '{containers}' || exit 1\ncase \"$1 $2\" in\n\
         'volume ls') case \"$*\" in *cedar.workspace*) printf 'cedar-ws-1\\t%s\\t1\\ncedar-ws-2\\tanother\\t2\\n' \"$(cat '{dir}'/*.instance)\";; esac;;\n\
         'ps -a') for c in $(grep -lxF -- \"$4\" *); do printf '%s\\t%s\\t\\n' \"$c\" \"$(sed -n 2p \"$c\")\"; done;;\n\
         'ps -aq') shift 2; while [ $# -gt 0 ]; do grep -lxF -- \"$2\" *; shift 2; done;;\n\
         'rm -f') rm \"$@\";;\nesac\nexit 0\n",
        down = down.display(),
        containers = containers.display(),
        dir = dir.path().display()
    );
    std::fs::write(&docker, script).unwrap();
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    let extra = [("DOCKER_BIN", docker.to_str().unwrap())];
    let leave = || {
        for (name, found_by) in [("run", "label=cedar.run"), ("browser", "label=cedar.browser"), ("desktop", "label=cedar.computer"), ("files", "volume=cedar-ws-1")] {
            let id = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().path()).find(|p| p.extension().is_some_and(|e| e == "instance")).unwrap();
            let id = std::fs::read_to_string(id).unwrap();
            std::fs::write(containers.join(name), format!("{found_by}\n{id}")).unwrap();
        }
        std::fs::write(containers.join("not-cedars"), "label=other").unwrap();
        // Another cedar on the same Docker, and one from before containers said whose they are.
        std::fs::write(containers.join("another-cedars"), "label=cedar.run\nanother").unwrap();
        std::fs::write(containers.join("another-files"), "volume=cedar-ws-2").unwrap();
        std::fs::write(containers.join("unknown"), "label=cedar.run\n").unwrap();
    };
    let left = || {
        let mut names: Vec<_> = std::fs::read_dir(&containers).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    };
    let gone = async || {
        let deadline = Instant::now() + Duration::from_secs(30);
        while left() != OTHERS {
            assert!(Instant::now() < deadline, "left: {:?}", left());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };

    let password = json!({ "password": "correct horse battery" });
    let mut server = Server::start(dir.path(), &extra);
    server.wait_for("ready", |s| s["locked"] == false).await;
    assert_eq!(server.post("/v1/vault", password.clone()).await.0, 202);
    server.wait_locked().await;
    assert_eq!(server.post("/v1/vault/unlock", password).await.0, 202);
    server.wait_unlocked().await;

    // A crash, and then Docker isn't there yet either.
    leave();
    stop(&mut server.child);
    std::fs::write(&down, "").unwrap();
    let mut server = Server::start(dir.path(), &extra);
    server.wait_locked().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(left().len(), 4 + OTHERS.len());
    std::fs::remove_file(&down).unwrap();
    gone().await;
    assert_eq!(server.get("/v1/vault").await.1["locked"], true);

    // Stopped for good, with something still running: no later start removes it.
    assert_eq!(server.post("/v1/vault/unlock", json!({ "password": "correct horse battery" })).await.0, 202);
    server.wait_unlocked().await;
    leave();
    let pid = server.child.id().to_string();
    assert!(Command::new("kill").args(["-TERM", &pid]).status().unwrap().success());
    server.child.wait().unwrap();
    assert_eq!(left(), OTHERS);
}

/// Saved credentials through the whole life of the lock: an API key saved under
/// `CEDAR_SECRET_KEY` moves under the master key, a login can be saved once encryption is on and
/// read back only with the password, both survive a new master key, and encryption can't be
/// turned off while the login is there.
#[tokio::test(flavor = "multi_thread")]
async fn credentials_follow_the_lock_and_keep_encryption_on() {
    use reqwest::Method;
    const ENV_KEY: &str = "0202020202020202020202020202020202020202020202020202020202020202";
    let dir = tempfile::tempdir().unwrap();
    let password = json!({ "password": "correct horse battery" });
    let login = json!({ "kind": "login", "name": "bank", "about": { "username": "alice" },
                        "fields": { "password": "hunter2-hunter2" }, "policy": { "hosts": ["bank.example"] } });
    let server = Server::start(dir.path(), &[("CEDAR_SECRET_KEY", ENV_KEY)]);
    server.wait_for("ready", |s| s["locked"] == false).await;

    // Before encryption: an API key is taken, a login is not.
    let api_key = json!({ "kind": "api_key", "name": "search", "fields": { "value": "srch-key-abcdef" }, "policy": { "hosts": ["api.search.example"], "approval": "never" } });
    let (code, saved) = server.post("/v1/credentials", api_key).await;
    assert_eq!(code, 201, "{saved}");
    let (code, refused) = server.post("/v1/credentials", login.clone()).await;
    assert_eq!((code, refused["error"]["code"].as_str()), (409, Some("encryption_required")), "{refused}");

    assert_eq!(server.post("/v1/vault", password.clone()).await.0, 202);
    server.wait_locked().await;
    // Locked: nothing of the store answers.
    assert_eq!(server.get("/v1/credentials").await.0, 423);
    assert_eq!(server.post("/v1/vault/unlock", password.clone()).await.0, 202);
    server.wait_unlocked().await;

    let (_, listed) = server.get("/v1/credentials").await;
    assert_eq!(listed["encrypted"], true);
    assert_eq!(listed["credentials"][0]["name"], "search", "what was saved before is still there: {listed}");
    let (code, saved) = server.post("/v1/credentials", login).await;
    assert_eq!(code, 201, "{saved}");
    let id = saved["id"].as_str().unwrap().to_string();
    for name in ["hunter2-hunter2", "srch-key-abcdef"] {
        assert!(!file_contains(&dir.path().join("cedar.db"), name) && !file_contains(&dir.path().join("cedar.db-wal"), name));
    }

    // Read back only by whoever could unlock.
    let reveal = format!("/v1/credentials/{id}/reveal");
    assert_eq!(server.post(&reveal, json!({ "password": "not the password" })).await.0, 403);
    let (code, values) = server.post(&reveal, password.clone()).await;
    assert_eq!((code, values["fields"]["password"].as_str()), (200, Some("hunter2-hunter2")), "{values}");

    // A new master key: both are readable after it, under the new key.
    let mut rotate = password.clone();
    rotate["new_password"] = json!("a much better one");
    assert_eq!(server.post("/v1/vault/rotate", rotate).await.0, 202);
    server.wait_locked().await;
    let password = json!({ "password": "a much better one" });
    assert_eq!(server.post("/v1/vault/unlock", password.clone()).await.0, 202);
    server.wait_unlocked().await;
    let (code, values) = server.post(&reveal, password.clone()).await;
    assert_eq!((code, values["fields"]["password"].as_str()), (200, Some("hunter2-hunter2")), "{values}");
    let (_, verdict) = server.get("/v1/credentials/log/verify").await;
    assert_eq!(verdict["ok"], true, "{verdict}");

    // Encryption stays on while the login is there; without it, it can go, and the API key
    // is then kept under CEDAR_SECRET_KEY again.
    let (code, refused) = server.call(Method::DELETE, "/v1/vault", KEY, Some(password.clone())).await.unwrap();
    assert_eq!((code, refused["error"]["code"].as_str()), (409, Some("encryption_required")), "{refused}");
    assert_eq!(server.call(Method::DELETE, &format!("/v1/credentials/{id}"), KEY, None).await.unwrap().0, 204);
    let (code, body) = server.call(Method::DELETE, "/v1/vault", KEY, Some(password)).await.unwrap();
    assert_eq!(code, 202, "{body}");
    server.wait_for("plain again", |s| s["enabled"] == false && s["locked"] == false).await;
    let (_, listed) = server.get("/v1/credentials").await;
    assert_eq!((listed["encrypted"].as_bool(), listed["credentials"][0]["name"].as_str()), (Some(false), Some("search")), "{listed}");
}
