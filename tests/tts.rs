//! Text to speech: the `/v1/tts` routes that choose where text is read aloud, and
//! `generate_speech`, the agent's tool, against a provider that speaks OpenAI's audio API.

mod common;

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use cedar_voice::wav::{self, Audio};
use common::*;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const SECRET_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const ENV: &[(&str, &str)] = &[("CEDAR_SECRET_KEY", SECRET_KEY), ("CEDAR_ADMIN_KEYS", KEY_B)];

/// The `authorization` header and the body of a request.
type Asked = (Option<String>, Value);

#[derive(Clone, Default)]
struct Provider {
    asked: Arc<Mutex<Vec<Asked>>>,
    /// What the next answers are; `None` answers with an error.
    answer: Arc<Mutex<Option<Vec<u8>>>>,
}

/// A second of sound per `seconds`, as a WAV file.
fn sound(seconds: usize) -> Vec<u8> {
    wav::encode(&Audio { sample_rate: 8000, samples: vec![5; 8000 * seconds] })
}

fn key_of(headers: &HeaderMap) -> Option<String> {
    headers.get("authorization").map(|v| v.to_str().unwrap().to_string())
}

/// A provider on this computer: `/v1/models` wants the key `sk-right`, `/v1/audio/speech`
/// answers with what the test set.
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
            "/v1/audio/speech",
            post(|State(p): State<Provider>, headers: HeaderMap, Json(body): Json<Value>| async move {
                p.asked.lock().unwrap().push((key_of(&headers), body));
                let answer: Response = match p.answer.lock().unwrap().clone() {
                    Some(bytes) => bytes.into_response(),
                    None => (StatusCode::PAYMENT_REQUIRED, Json(json!({ "error": { "message": "out of credit" } }))).into_response(),
                };
                answer
            }),
        )
        .with_state(provider.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (address, provider)
}

async fn choose(app: &TestApp, spec: Value) -> (StatusCode, Value) {
    app.json(Method::PUT, "/v1/admin/tts", Some(KEY_B), Some(spec)).await
}

fn group<'a>(catalog: &'a Value, id: &str) -> &'a Value {
    catalog["groups"].as_array().unwrap().iter().find(|g| g["id"] == id).unwrap()
}

fn tool<'a>(request: &'a Value, name: &str) -> Option<&'a Value> {
    request["tools"].as_array().unwrap().iter().find(|t| t["name"] == name)
}

/// The last tool result in the messages of the model's `call`th request.
fn tool_result(app: &TestApp, call: usize) -> Value {
    app.llm.requests()[call]["messages"].as_array().unwrap().last().unwrap()["content"][0].clone()
}

#[tokio::test]
async fn it_is_off_until_an_admin_names_where_text_is_read_aloud() {
    let (address, _) = provider().await;
    let app = TestApp::with_env(vec![], ENV).await;
    let (status, tts) = app.get("/v1/tts", KEY_A).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((tts["mode"].as_str(), tts["tool"].as_bool(), tts["storage"].as_bool()), (Some("off"), Some(true), Some(true)), "{tts}");
    assert_eq!((&tts["remote"], tts["private_runs"].as_bool()), (&Value::Null, Some(true)), "{tts}");
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    let speech = group(&catalog, "text_to_speech");
    assert_eq!((speech["label"].as_str(), speech["available"].as_bool()), (Some("Text to speech"), Some(false)), "{speech}");
    assert!(speech["reason"].as_str().unwrap().contains("Settings"), "{speech}");

    // Only an admin chooses, and no key learns nothing.
    assert_eq!(app.json(Method::GET, "/v1/tts", None, None).await.0, StatusCode::UNAUTHORIZED);
    let spec = json!({ "mode": "remote", "base_url": address, "model": "tts-1", "voice": "nova", "api_key": "sk-right" });
    assert_eq!(app.json(Method::PUT, "/v1/admin/tts", Some(KEY_A), Some(spec.clone())).await.0, StatusCode::FORBIDDEN);
    assert_eq!(app.json(Method::DELETE, "/v1/admin/tts/local", Some(KEY_A), None).await.0, StatusCode::FORBIDDEN);

    // A provider is asked for its models first: a wrong key, or nobody there, saves nothing.
    for (bad, why) in [
        (json!({ "mode": "remote" }), "base_url"),
        (json!({ "mode": "remote", "base_url": address }), "model is missing"),
        (json!({ "mode": "remote", "base_url": "ftp://x", "model": "tts-1" }), "http(s)"),
        (json!({ "mode": "remote", "base_url": address, "model": "tts-1", "api_key": "sk-wrong" }), "key"),
        (json!({ "mode": "remote", "base_url": address, "model": "tts-1", "api_key": "sk-right", "voice": "--output" }), "voice"),
        (json!({ "mode": "remote", "base_url": "http://127.0.0.1:9/v1", "model": "tts-1" }), "127.0.0.1"),
    ] {
        let (status, refused) = choose(&app, bad.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {refused}");
        assert!(refused["error"]["message"].as_str().unwrap().contains(why), "{refused}");
    }
    assert_eq!(app.get("/v1/tts", KEY_A).await.1["mode"], "off");

    let (status, tts) = choose(&app, spec).await;
    assert_eq!((status, tts["mode"].as_str(), tts["voice"].as_str()), (StatusCode::OK, Some("remote"), Some("nova")), "{tts}");
    assert_eq!(tts["remote"], json!({ "base_url": format!("{address}/v1"), "model": "tts-1", "host": "127.0.0.1", "voice": "nova",
                                      "key_saved": true, "leaves_computer": false }));
    // The key is in no answer.
    assert!(!tts.to_string().contains("sk-right"));
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    let speech = group(&catalog, "text_to_speech");
    assert_eq!((speech["available"].as_bool(), speech["tools"][0]["name"].as_str()), (Some(true), Some("generate_speech")), "{speech}");

    // Another model at the same provider keeps the key and the voice; both outlive a restart.
    let (status, tts) = choose(&app, json!({ "mode": "remote", "model": "tts-2" })).await;
    assert_eq!((status, tts["remote"]["model"].as_str(), tts["remote"]["key_saved"].as_bool(), tts["voice"].as_str()), (StatusCode::OK, Some("tts-2"), Some(true), Some("nova")), "{tts}");
    app.state.integrations.reload().await.unwrap();
    let tts = app.get("/v1/tts", KEY_A).await.1;
    assert_eq!((tts["mode"].as_str(), tts["remote"]["key_saved"].as_bool(), tts["voice"].as_str()), (Some("remote"), Some(true), Some("nova")), "{tts}");

    // Off keeps the provider for the next time; the tool is withdrawn.
    let (status, tts) = choose(&app, json!({ "mode": "off" })).await;
    assert_eq!((status, tts["mode"].as_str(), tts["remote"]["model"].as_str()), (StatusCode::OK, Some("off"), Some("tts-2")), "{tts}");
    assert_eq!(group(&app.get("/v1/tools", KEY_A).await.1, "text_to_speech")["available"], false);

    // A provider at another address gets neither the key nor the voice saved for this one.
    let (elsewhere, _) = provider().await;
    let elsewhere = elsewhere.replace("127.0.0.1", "localhost");
    let (status, refused) = choose(&app, json!({ "mode": "remote", "base_url": elsewhere, "model": "tts-1" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(refused["error"]["message"].as_str().unwrap().contains("key"), "{refused}");
    let (status, tts) = choose(&app, json!({ "mode": "remote", "base_url": elsewhere, "model": "tts-1", "api_key": "sk-right" })).await;
    assert_eq!((status, tts["voice"].as_str()), (StatusCode::OK, Some("alloy")), "{tts}");
}

#[tokio::test]
async fn it_can_be_kept_from_the_agent() {
    let app = TestApp::with_env(vec![], &[("SPEECH_GENERATION", "off"), ("CEDAR_ADMIN_KEYS", KEY_B), ("CEDAR_SECRET_KEY", SECRET_KEY)]).await;
    assert_eq!(app.get("/v1/tts", KEY_A).await.1["tool"], false);
    assert_eq!(choose(&app, json!({ "mode": "local" })).await.0, StatusCode::CONFLICT);
    assert_eq!(app.json(Method::POST, "/v1/tts/speak", Some(KEY_A), Some(json!({ "text": "Hi." }))).await.0, StatusCode::CONFLICT);
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    assert_eq!(group(&catalog, "text_to_speech")["reason"], "Turned off on the server (SPEECH_GENERATION=off)");
}

#[tokio::test]
async fn the_agent_reads_a_text_aloud() {
    let (address, provider) = provider().await;
    // Two pieces: a text longer than what a provider is given at once.
    let long = format!("{} The end.", "All work and no play. ".repeat(80).trim());
    let script = vec![
        Step::Reply(tool_use("t1", "generate_speech", json!({ "text": "Good morning.", "path": "out/hello.wav" }))),
        Step::Reply(text("done")),
        Step::Reply(tool_use("t2", "generate_speech", json!({ "text": long, "path": "long.mp3", "voice": "onyx" }))),
        Step::Reply(text("done")),
        Step::Reply(tool_use("t3", "generate_speech", json!({ "text": "Again.", "path": "again.mp3" }))),
        Step::Reply(text("done")),
        Step::Reply(tool_use("t4", "generate_speech", json!({ "text": "Again.", "path": "broke.wav" }))),
        Step::Reply(text("done")),
    ];
    let app = TestApp::with_env(script, ENV).await;
    let spec = json!({ "mode": "remote", "base_url": address, "model": "tts-1", "voice": "nova", "api_key": "sk-right" });
    assert_eq!(choose(&app, spec).await.0, StatusCode::OK);

    *provider.answer.lock().unwrap() = Some(sound(3));
    let run = app.create_run(KEY_A, "say good morning").await;
    let mut id = run["id"].as_str().unwrap().to_string();
    app.wait_status(KEY_A, &id, "completed").await;
    let offered = app.llm.requests()[0].clone();
    // A provider's model hears the language itself.
    assert!(tool(&offered, "generate_speech").unwrap()["input_schema"]["properties"]["language"].is_null());
    let result = tool_result(&app, 1);
    assert_eq!(result["is_error"], Value::Null, "{result}");
    let said = result.to_string();
    assert!(said.contains("wrote out/hello.wav: 0:03 minutes of speech, made by tts-1 at 127.0.0.1, voice nova"), "{said}");
    let sandbox = app.factory.sandbox(0);
    assert_eq!(wav::parse_within(&sandbox.files.lock().unwrap()["out/hello.wav"], 60).unwrap().seconds(), 3.0);
    let asked = provider.asked.lock().unwrap().clone();
    // The text and nothing else of the conversation.
    assert_eq!(asked, [(Some("Bearer sk-right".into()), json!({ "model": "tts-1", "input": "Good morning.", "voice": "nova", "response_format": "wav" }))]);

    // The pieces of a long text become one file, encoded in the sandbox.
    let run = app.create_run_with(KEY_A, json!({ "prompt": "and this", "parent_id": id })).await;
    id = run["id"].as_str().unwrap().to_string();
    app.wait_status(KEY_A, &id, "completed").await;
    let said = tool_result(&app, 3).to_string();
    assert!(said.contains("wrote long.mp3: 0:06 minutes") && said.contains("voice onyx"), "{said}");
    let mp3 = sandbox.files.lock().unwrap()["long.mp3"].clone();
    let encoded = wav::parse_within(mp3.strip_prefix(b"libmp3lame").unwrap(), 60).unwrap();
    assert_eq!(encoded.seconds(), 6.25);
    let asked = provider.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 3);
    assert_eq!(format!("{} {}", asked[1].1["input"].as_str().unwrap(), asked[2].1["input"].as_str().unwrap()), long);
    let commands = sandbox.commands.lock().unwrap().clone();
    assert!(commands.iter().any(|c| c.starts_with("rm -f -- '/tmp/cedar-speech-")), "{commands:?}");

    // What is not sound is not saved as sound.
    *provider.answer.lock().unwrap() = Some(b"<html>sign in</html>".to_vec());
    let run = app.create_run_with(KEY_A, json!({ "prompt": "again", "parent_id": id })).await;
    id = run["id"].as_str().unwrap().to_string();
    app.wait_status(KEY_A, &id, "completed").await;
    let result = tool_result(&app, 5);
    assert_eq!(result["is_error"], true, "{result}");
    assert!(result.to_string().contains("something other than speech"), "{result}");

    // What the provider says went wrong reaches the model.
    *provider.answer.lock().unwrap() = None;
    let run = app.create_run_with(KEY_A, json!({ "prompt": "again", "parent_id": id })).await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    let result = tool_result(&app, 7);
    assert_eq!(result["is_error"], true, "{result}");
    assert!(result.to_string().contains("(402 Payment Required): out of credit"), "{result}");
    let files = sandbox.files.lock().unwrap();
    assert!(!files.contains_key("again.mp3") && !files.contains_key("broke.wav"));
}

#[tokio::test]
async fn an_answer_is_read_to_a_person_piece_by_piece() {
    let (address, provider) = provider().await;
    let app = TestApp::with_env(vec![], ENV).await;
    let speak = |body: Value| {
        let request = axum::http::Request::post("/v1/tts/speak")
            .header("authorization", format!("Bearer {KEY_A}"))
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        tower::ServiceExt::oneshot(app.router.clone(), request)
    };
    let long = "All work and no play. ".repeat(20);
    assert_eq!(app.json(Method::POST, "/v1/tts/speak", None, Some(json!({ "text": "Hi." }))).await.0, StatusCode::UNAUTHORIZED);
    // Off: nothing is read.
    assert_eq!(speak(json!({ "text": "Hi." })).await.unwrap().status(), StatusCode::CONFLICT);

    let spec = json!({ "mode": "remote", "base_url": address, "model": "tts-1", "voice": "nova", "api_key": "sk-right" });
    assert_eq!(choose(&app, spec).await.0, StatusCode::OK);
    *provider.answer.lock().unwrap() = Some(sound(2));
    let mut read = Vec::new();
    for piece in 0..2 {
        let answer = speak(json!({ "text": long, "piece": piece })).await.unwrap();
        assert_eq!(answer.status(), StatusCode::OK);
        assert_eq!((&answer.headers()["content-type"], &answer.headers()["x-speech-pieces"]), (&"audio/wav".parse().unwrap(), &"2".parse().unwrap()));
        let bytes = axum::body::to_bytes(answer.into_body(), 1 << 20).await.unwrap();
        assert_eq!(wav::parse_within(&bytes, 60).unwrap().seconds(), 2.0);
        let asked = provider.asked.lock().unwrap().last().unwrap().clone();
        assert_eq!(asked.1["voice"], "nova");
        read.push(asked.1["input"].as_str().unwrap().to_string());
    }
    assert_eq!(read.join(" "), long.trim());
    // Another voice, as a sample of it is asked for.
    assert_eq!(speak(json!({ "text": "Hi.", "voice": "onyx" })).await.unwrap().status(), StatusCode::OK);
    assert_eq!(provider.asked.lock().unwrap().last().unwrap().1["voice"], "onyx");
    for bad in [json!({ "text": "Hi.", "piece": 1 }), json!({ "text": "  " }), json!({ "text": "Hi.", "voice": "--output" }), json!({ "text": "a".repeat(60_001) })] {
        assert_eq!(speak(bad).await.unwrap().status(), StatusCode::BAD_REQUEST);
    }
    *provider.answer.lock().unwrap() = None;
    assert_eq!(speak(json!({ "text": "Hi." })).await.unwrap().status(), StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn a_private_run_sends_no_text_to_a_provider() {
    let app = TestApp::with_env(vec![Step::Reply(text("hello")), Step::Reply(text("hello")), Step::Reply(text("hello"))], ENV).await;
    // A provider somewhere else, as it is after an admin saved it.
    let setting = json!({ "mode": "remote", "base_url": "https://speech.example/v1", "model": "tts-1" });
    app.state.store.set_setting("text_to_speech", Some(&setting)).await.unwrap();
    app.state.integrations.reload().await.unwrap();
    let tts = app.get("/v1/tts", KEY_A).await.1;
    assert_eq!((tts["remote"]["leaves_computer"].as_bool(), tts["private_runs"].as_bool()), (Some(true), Some(false)), "{tts}");

    let run = app.create_run(KEY_A, "hi").await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    assert!(tool(&app.llm.requests()[0], "generate_speech").is_some());
    let run = app.create_run_with(KEY_A, json!({ "prompt": "hi", "private": true })).await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    assert!(tool(&app.llm.requests()[1], "generate_speech").is_none());

    // One on this computer is no third party: private runs keep the tool.
    let setting = json!({ "mode": "remote", "base_url": "http://localhost:8880/v1", "model": "kokoro" });
    app.state.store.set_setting("text_to_speech", Some(&setting)).await.unwrap();
    app.state.integrations.reload().await.unwrap();
    assert_eq!(app.get("/v1/tts", KEY_A).await.1["private_runs"], true);
    let run = app.create_run_with(KEY_A, json!({ "prompt": "hi", "private": true })).await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    assert!(tool(&app.llm.requests()[2], "generate_speech").is_some());
}

// -- on this computer ----------------------------------------------------------------------------

#[cfg(unix)]
fn tts_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("cedar-tts-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[cfg(unix)]
#[tokio::test]
async fn the_servers_own_program_reads_aloud_here() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tts_dir("command");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("say.wav"), sound(2)).unwrap();
    // The owner's program: here it copies a sound it has, and notes what it was asked.
    let program = dir.join("say.sh");
    std::fs::write(&program, format!("#!/bin/sh\necho \"$@\" > '{0}/asked.txt'; cat > '{0}/text.txt'; cp '{0}/say.wav' \"$2\"\n", dir.display())).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let script = vec![
        Step::Reply(tool_use("t1", "generate_speech", json!({ "text": "-- Guten Tag.", "path": "tag.ogg", "voice": "Anna", "language": "de" }))),
        Step::Reply(text("done")),
        Step::Reply(text("hello")),
    ];
    let env = [("TTS_DIR", dir.to_str().unwrap()), ("TTS_COMMAND", program.to_str().unwrap()), ("CEDAR_ADMIN_KEYS", KEY_B)];
    let app = TestApp::with_env(script, &env).await;

    // Chosen: nothing is downloaded, it is ready at once, and it outlives a restart.
    let (status, tts) = choose(&app, json!({ "mode": "local" })).await;
    assert_eq!((status, tts["mode"].as_str(), tts["local"]["state"].as_str(), tts["private_runs"].as_bool()), (StatusCode::OK, Some("local"), Some("ready"), Some(true)), "{tts}");
    assert_eq!((tts["local"]["custom"].as_bool(), &tts["local"]["voices"]), (Some(true), &Value::Null), "{tts}");
    app.state.integrations.reload().await.unwrap();
    assert_eq!(app.get("/v1/tts", KEY_A).await.1["local"]["state"], "ready");

    let run = app.create_run(KEY_A, "say hello").await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    let said = tool_result(&app, 1).to_string();
    assert!(said.contains("wrote tag.ogg: 0:02 minutes") && said.contains("made by the text-to-speech program of this server, voice Anna"), "{said}");
    assert!(app.factory.sandbox(0).files.lock().unwrap()["tag.ogg"].starts_with(b"libopusRIFF"));
    let asked = std::fs::read_to_string(dir.join("asked.txt")).unwrap();
    assert!(asked.starts_with("--output ") && asked.trim().ends_with(".wav --voice Anna --language de"), "{asked}");
    assert_eq!(std::fs::read_to_string(dir.join("text.txt")).unwrap(), "-- Guten Tag.");
    // The sound is not kept outside the workspace.
    assert_eq!(std::fs::read_dir(dir.join("tmp")).unwrap().count(), 0);
    // Nothing leaves the computer, so a private run keeps the tool.
    let run = app.create_run_with(KEY_A, json!({ "prompt": "hi", "private": true })).await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    assert!(tool(&app.llm.requests()[2], "generate_speech").is_some());

    // Removing the download is also turning it off.
    let (status, tts) = app.json(Method::DELETE, "/v1/admin/tts/local", Some(KEY_B), None).await;
    assert_eq!((status, tts["mode"].as_str(), tts["local"]["state"].as_str()), (StatusCode::OK, Some("off"), Some("off")), "{tts}");
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
mod installed {
    use super::*;
    use cedar::media::tts::local::Local;
    use cedar_voice::release::{Job, Manifest, Platform};
    use sha2::{Digest, Sha256};
    use std::collections::HashMap;
    use std::io::Write;

    fn sha(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    fn wheel(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (path, contents) in entries {
            writer.start_file(*path, zip::write::SimpleFileOptions::default()).unwrap();
            writer.write_all(contents).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    /// Serves the wheels and the model's files. The program is a stand-in that notes its
    /// arguments and writes the WAV file it finds as the model's voices. `broken` serves one file
    /// that is not the pinned one.
    async fn release(broken: bool) -> Manifest {
        let platform = Platform::LinuxX64;
        let program = b"#!/bin/sh\nfor a; do case \"$a\" in --output-filename=*) out=\"${a#*=}\";; --supertonic-voice-style=*) voice=\"${a#*=}\";; esac; done\necho \"$@\" > \"$(dirname \"$voice\")/asked.txt\"\ncp \"$voice\" \"$out\"\n";
        let bin = wheel(&[("sherpa_onnx_bin-9.9.9.data/data/bin/sherpa-onnx-offline", b"another"), ("sherpa_onnx_bin-9.9.9.data/data/bin/sherpa-onnx-offline-tts", program)]);
        let core = wheel(&[("sherpa_onnx/lib/libonnxruntime.so", b"onnx")]);
        let [bin_name, core_name] = platform.wheels("9.9.9");
        let mut text = format!("runtime 9.9.9\nhttps://files.test/{bin_name} {} {}\nhttps://files.test/{core_name} {} {}\nmodel owner/repo abc\n", bin.len(), sha(&bin), core.len(), sha(&core));
        let mut files = HashMap::from([(bin_name, bin), (core_name, core)]);
        for name in Job::Speak.model_files() {
            let body = if *name == "voice.bin" { sound(1) } else { name.as_bytes().to_vec() };
            text.push_str(&format!("{name} {} {}\n", body.len(), sha(&body)));
            let served = if broken && *name == "tts.json" { vec![b'?'; body.len()] } else { body };
            files.insert(name.to_string(), served);
        }
        let files = Arc::new(files);
        let server = Router::new().fallback(move |uri: axum::http::Uri| {
            let files = files.clone();
            async move {
                match files.get(uri.path().rsplit('/').next().unwrap_or_default()) {
                    Some(body) => body.clone().into_response(),
                    None => StatusCode::NOT_FOUND.into_response(),
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let mut manifest = Manifest::parse_for(Job::Speak, &text).unwrap();
        manifest.redirect_for_tests(&base);
        manifest
    }

    async fn settled(local: &Local) -> Value {
        for _ in 0..500 {
            let status = local.status();
            if status["state"] != "installing" {
                return status;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("still installing: {}", local.status());
    }

    #[tokio::test]
    async fn the_model_is_downloaded_checked_and_run() {
        let dir = tts_dir("installed");
        let local = Arc::new(Local::with_manifest(dir.clone(), None, release(false).await, Some(Platform::LinuxX64)));
        let pieces = ["Hello.".to_string(), "--sid=9".to_string()];
        assert_eq!(local.status()["state"], "off");
        assert!(local.speak(&pieces, None, None).await.unwrap_err().to_string().contains("turned off"));

        local.set_enabled(true, true);
        assert_eq!(local.status()["state"], "installing");
        let status = settled(&local).await;
        assert_eq!((status["state"].as_str(), status["installed"].as_bool(), status["voices"][9].as_str()), (Some("ready"), Some(true), Some("M5")), "{status}");
        assert!(!dir.join("downloads").exists());

        let (sounds, made_by) = local.speak(&pieces, Some("M2"), Some("de")).await.unwrap();
        assert_eq!((sounds.len(), sounds[0].seconds()), (2, 1.0));
        assert!(made_by.ends_with("on this computer, voice M2"), "{made_by}");
        let model = std::fs::read_dir(dir.join("models")).unwrap().next().unwrap().unwrap().path();
        let asked = std::fs::read_to_string(model.join("asked.txt")).unwrap();
        // A text that looks like an option stays the text.
        assert!(asked.contains("--lang=de --sid=6 ") && asked.trim().ends_with(" -- --sid=9"), "{asked}");
        assert_eq!(std::fs::read_dir(dir.join("tmp")).unwrap().count(), 0);

        // Off keeps the files; removing deletes them.
        local.set_enabled(false, false);
        let status = local.status();
        assert_eq!((status["state"].as_str(), status["installed"].as_bool()), (Some("off"), Some(true)), "{status}");
        local.remove().await.unwrap();
        assert!(!dir.join("runtime").exists() && !dir.join("models").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_file_that_is_not_the_pinned_one_is_not_installed() {
        let dir = tts_dir("broken");
        let local = Arc::new(Local::with_manifest(dir.clone(), None, release(true).await, Some(Platform::LinuxX64)));
        local.set_enabled(true, true);
        let status = settled(&local).await;
        assert_eq!((status["state"].as_str(), status["installed"].as_bool()), (Some("failed"), Some(false)), "{status}");
        assert!(!status["error"].as_str().unwrap().is_empty());
        assert!(local.speak(&["Hi.".to_string()], None, None).await.unwrap_err().to_string().contains("did not finish"));
        // Following the saved choice does not start the download again by itself; an admin does.
        local.set_enabled(true, false);
        assert_eq!(local.status()["state"], "failed");
        local.set_enabled(true, true);
        assert_eq!(local.status()["state"], "installing");
        settled(&local).await;
        let _ = std::fs::remove_dir_all(dir);
    }
}
