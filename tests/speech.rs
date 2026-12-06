//! Speech to text: the `/v1/speech` routes a person dictates through, the download that turning
//! it on starts, and `transcribe_audio`, the agent's tool for recordings in the workspace.

mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::response::IntoResponse;
use axum::Router;
use cedar::media::speech::{Speech, State};
use common::*;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use tower::ServiceExt;

fn voice_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("cedar-speech-api-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// A WAV recording of `samples` 16-bit samples at 16,000 a second.
fn recording(samples: usize) -> Vec<u8> {
    cedar_voice::wav::encode(&cedar_voice::wav::Audio { sample_rate: 16_000, samples: vec![0; samples] })
}

async fn transcribe(app: &TestApp, body: Vec<u8>) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(Method::POST)
        .uri("/v1/speech/transcribe")
        .header("authorization", format!("Bearer {KEY_A}"))
        .header("content-type", "audio/wav")
        .body(Body::from(body))
        .unwrap();
    let resp = app.router.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn group<'a>(catalog: &'a Value, id: &str) -> &'a Value {
    catalog["groups"].as_array().unwrap().iter().find(|g| g["id"] == id).unwrap()
}

#[tokio::test]
async fn speech_is_off_until_an_admin_turns_it_on() {
    let dir = voice_dir("off");
    let app = TestApp::with_env(vec![], &[("VOICE_DIR", dir.to_str().unwrap()), ("CEDAR_ADMIN_KEYS", KEY_B)]).await;
    // Where Cedar installs nothing (a computer its speech program isn't published for), it says so.
    let supported = cedar_voice::release::Platform::current().is_some();
    let (status, voice) = app.get("/v1/speech", KEY_A).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(voice["state"], if supported { "off" } else { "unsupported" }, "{voice}");
    assert_eq!((voice["enabled"].as_bool(), voice["installed"].as_bool(), voice["custom"].as_bool()), (Some(false), Some(false), Some(false)));
    assert_eq!(voice["model"]["label"], "Parakeet TDT 0.6B v3");
    assert_eq!((voice["model"]["author"].as_str(), voice["model"]["license"].as_str()), (Some("NVIDIA"), Some("CC-BY-4.0")));
    assert_eq!(voice["model"]["languages"].as_array().unwrap().len(), 25);
    assert_eq!((voice["max_seconds"].as_u64(), voice["tool"].as_bool(), voice["tool_max_seconds"].as_u64()), (Some(120), Some(true), Some(7200)));
    if supported {
        assert!(voice["download_bytes"].as_u64().unwrap() > 600_000_000, "{voice}");
    }
    // Nothing is written down while it is off, and nothing was put on the disk by asking.
    let (status, refused) = transcribe(&app, recording(1600)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"]["code"], "conflict");
    assert!(!dir.exists());
    // The agent has no tool for recordings either, and the catalog says why.
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    let transcription = group(&catalog, "transcription");
    assert_eq!((transcription["label"].as_str(), transcription["available"].as_bool()), (Some("Transcription"), Some(false)), "{transcription}");
    if supported {
        assert_eq!(transcription["reason"], "Speech to text is turned off (Settings, Voice input)");
    }
    // Only an admin turns it on or removes it; without a key nobody learns anything.
    assert_eq!(app.json(Method::GET, "/v1/speech", None, None).await.0, StatusCode::UNAUTHORIZED);
    for (method, body) in [(Method::PUT, Some(json!({ "enabled": true }))), (Method::DELETE, None)] {
        assert_eq!(app.json(method, "/v1/admin/speech", Some(KEY_A), body).await.0, StatusCode::FORBIDDEN);
    }
    assert!(!dir.join("state.json").exists());
    // A body that does not say on or off changes nothing.
    assert_eq!(app.json(Method::PUT, "/v1/admin/speech", Some(KEY_B), Some(json!({}))).await.0, StatusCode::BAD_REQUEST);
}

#[cfg(unix)]
fn speech_program(dir: &std::path::Path, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join("speech.sh");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[cfg(unix)]
#[tokio::test]
async fn a_recording_is_written_down_by_the_servers_program() {
    let dir = voice_dir("command");
    // The owner's own program: it gets the recording's file and prints the text, here the file's size.
    let program = speech_program(&dir.join("bin"), r#"printf '{"text": " heard %s bytes "}\n' "$(wc -c < "$1" | tr -d ' ')""#);
    let app = TestApp::with_env(vec![], &[("VOICE_DIR", dir.to_str().unwrap()), ("VOICE_COMMAND", program.to_str().unwrap()), ("CEDAR_ADMIN_KEYS", KEY_B)]).await;
    let (_, voice) = app.get("/v1/speech", KEY_A).await;
    assert_eq!((voice["state"].as_str(), voice["custom"].as_bool(), voice["installed"].as_bool()), (Some("off"), Some(true), Some(true)), "{voice}");

    // Turning it on downloads nothing: it is ready at once, and stays on over a restart.
    let (status, voice) = app.json(Method::PUT, "/v1/admin/speech", Some(KEY_B), Some(json!({ "enabled": true }))).await;
    assert_eq!(status, StatusCode::OK, "{voice}");
    assert_eq!(voice["state"], "ready");
    assert_eq!(std::fs::read_to_string(dir.join("state.json")).unwrap(), r#"{"enabled":true}"#);
    assert!(!dir.join("runtime").exists() && !dir.join("models").exists());
    // With it, the agent's tool is offered.
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    let transcription = group(&catalog, "transcription");
    assert_eq!(transcription["available"], true, "{transcription}");
    assert_eq!(transcription["tools"][0]["name"], "transcribe_audio");

    let (status, written) = transcribe(&app, recording(1600)).await;
    assert_eq!(status, StatusCode::OK, "{written}");
    // The 44-byte header and 1600 samples of two bytes, as one channel of 16-bit PCM.
    assert_eq!(written, json!({ "text": "heard 3244 bytes" }));
    // The recording is not kept.
    assert!(std::fs::read_dir(dir.join("tmp")).map(|d| d.count()).unwrap_or(0) == 0);

    // A stereo recording with a chunk before the sound is read and handed on as one channel.
    let mut stereo = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    stereo.extend_from_slice(&16u32.to_le_bytes());
    for field in [1u16, 2] { stereo.extend_from_slice(&field.to_le_bytes()); }
    stereo.extend_from_slice(&48_000u32.to_le_bytes());
    stereo.extend_from_slice(&192_000u32.to_le_bytes());
    for field in [4u16, 16] { stereo.extend_from_slice(&field.to_le_bytes()); }
    stereo.extend_from_slice(b"LIST\x04\0\0\0INFOdata");
    stereo.extend_from_slice(&400u32.to_le_bytes());
    stereo.extend_from_slice(&[0; 400]);
    let (status, written) = transcribe(&app, stereo).await;
    assert_eq!((status, written["text"].as_str()), (StatusCode::OK, Some("heard 244 bytes")), "{written}");

    // What is not a recording Cedar reads is refused before any program runs.
    for (bad, why) in [(b"not audio at all".to_vec(), "not a WAV"), (recording(0), "empty"), (recording(16_000 * 121), "120")] {
        let (status, refused) = transcribe(&app, bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert!(refused["error"]["message"].as_str().unwrap().contains(why), "{refused}");
    }
    // More than the longest recording in any format is refused by its size alone.
    let (status, _) = transcribe(&app, vec![0; cedar_voice::wav::MAX_BYTES + 1]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

    // Off again: nothing more is written down, the tool is withdrawn, and the choice is remembered.
    let (status, voice) = app.json(Method::PUT, "/v1/admin/speech", Some(KEY_B), Some(json!({ "enabled": false }))).await;
    assert_eq!((status, voice["state"].as_str()), (StatusCode::OK, Some("off")), "{voice}");
    assert_eq!(transcribe(&app, recording(1600)).await.0, StatusCode::CONFLICT);
    assert_eq!(std::fs::read_to_string(dir.join("state.json")).unwrap(), r#"{"enabled":false}"#);
    assert_eq!(group(&app.get("/v1/tools", KEY_A).await.1, "transcription")["available"], false);
    // Removing it is the same switch, with the files deleted.
    app.json(Method::PUT, "/v1/admin/speech", Some(KEY_B), Some(json!({ "enabled": true }))).await;
    let (status, voice) = app.json(Method::DELETE, "/v1/admin/speech", Some(KEY_B), None).await;
    assert_eq!((status, voice["state"].as_str()), (StatusCode::OK, Some("off")), "{voice}");
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[tokio::test]
async fn a_speech_program_that_fails_says_why() {
    let dir = voice_dir("failing");
    let program = speech_program(&dir.join("bin"), "echo 'the model file is missing' >&2; exit 2");
    let app = TestApp::with_env(vec![], &[("VOICE_DIR", dir.to_str().unwrap()), ("VOICE_COMMAND", program.to_str().unwrap()), ("CEDAR_ADMIN_KEYS", KEY_B)]).await;
    app.json(Method::PUT, "/v1/admin/speech", Some(KEY_B), Some(json!({ "enabled": true }))).await;
    let (status, failed) = transcribe(&app, recording(1600)).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{failed}");
    assert_eq!(failed["error"]["message"], "the speech program failed: the model file is missing");
    // One that prints nothing wrote nothing down: the page says nothing was heard.
    std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
    assert_eq!(transcribe(&app, recording(1600)).await, (StatusCode::OK, json!({ "text": "" })));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_tool_can_be_kept_from_the_agent() {
    let dir = voice_dir("no-tool");
    let command = dir.join("speech");
    let app = TestApp::with_env(vec![], &[("VOICE_DIR", dir.to_str().unwrap()), ("VOICE_COMMAND", command.to_str().unwrap()), ("TRANSCRIPTION", "off"), ("CEDAR_ADMIN_KEYS", KEY_B)]).await;
    let (status, voice) = app.json(Method::PUT, "/v1/admin/speech", Some(KEY_B), Some(json!({ "enabled": true }))).await;
    // Dictating works; the agent gets no tool.
    assert_eq!((status, voice["state"].as_str(), voice["tool"].as_bool()), (StatusCode::OK, Some("ready"), Some(false)), "{voice}");
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    let transcription = group(&catalog, "transcription");
    assert_eq!((transcription["available"].as_bool(), transcription["reason"].as_str()), (Some(false), Some("Turned off on the server (TRANSCRIPTION=off)")));
    let _ = std::fs::remove_dir_all(dir);
}

/// The tool result at the end of the messages sent in the model's second call.
fn tool_result(app: &TestApp) -> Value {
    app.llm.requests()[1]["messages"].as_array().unwrap().last().unwrap()["content"][0].clone()
}

#[cfg(unix)]
#[tokio::test]
async fn the_agent_writes_a_recording_down() {
    let dir = voice_dir("tool");
    // Says how many samples each part it is given has.
    let program = speech_program(&dir.join("bin"), r#"echo "part of $(( ($(wc -c < "$1") - 44) / 2 )) samples.""#);
    let script = vec![
        Step::Reply(tool_use("t1", "transcribe_audio", json!({ "path": "attachments/memo.m4a", "timestamps": true, "save_as": "memo.srt" }))),
        Step::Reply(text("done")),
        Step::Reply(tool_use("t2", "transcribe_audio", json!({ "path": "notes.txt" }))),
        Step::Reply(text("done")),
    ];
    let app = TestApp::with_env(script, &[("VOICE_DIR", dir.to_str().unwrap()), ("VOICE_COMMAND", program.to_str().unwrap()), ("CEDAR_ADMIN_KEYS", KEY_B)]).await;
    app.json(Method::PUT, "/v1/admin/speech", Some(KEY_B), Some(json!({ "enabled": true }))).await;
    // 70 seconds of sound, with a pause at 25 and at 52 seconds: the fake sandbox's ffmpeg hands
    // a WAV file on as one part, and cedar cuts it at the pauses.
    let mut samples = vec![6000i16; 70 * 16_000];
    for pause in [25, 52] {
        samples[pause * 16_000..pause * 16_000 + 8_000].fill(0);
    }
    let memo = cedar_voice::wav::encode(&cedar_voice::wav::Audio { sample_rate: 16_000, samples });
    app.factory.seed("attachments/memo.m4a", memo);
    app.factory.seed("notes.txt", b"not a recording".to_vec());

    let run = app.create_run(KEY_A, "what does the memo say?").await;
    let id = run["id"].as_str().unwrap().to_string();
    app.wait_status(KEY_A, &id, "completed").await;
    let result = tool_result(&app);
    assert_eq!(result["is_error"], Value::Null, "{result}");
    let said = result["content"].as_str().unwrap();
    assert!(said.starts_with("Transcript of attachments/memo.m4a (01:10 long):\n\n[00:00] part of 400800 samples.\n[00:25] part of 432800 samples.\n[00:52] part of 286400 samples."), "{said}");
    assert!(said.ends_with("[saved as memo.srt]"), "{said}");
    let sandbox = app.factory.sandbox(0);
    let srt = String::from_utf8(sandbox.files.lock().unwrap()["memo.srt"].clone()).unwrap();
    assert!(srt.starts_with("1\n00:00:00,000 --> 00:00:10,000\npart of 400800 samples.\n\n2\n00:00:25,050 --> "), "{srt}");
    // The file was read in the sandbox, its parts were removed there, and nothing is left here.
    let commands = sandbox.commands.lock().unwrap().clone();
    assert!(commands.iter().any(|c| c.contains("ffmpeg -nostdin") && c.contains("-i './attachments/memo.m4a'")), "{commands:?}");
    assert!(commands.iter().any(|c| c.starts_with("rm -rf -- '/tmp/cedar-audio-")), "{commands:?}");
    assert!(std::fs::read_dir(dir.join("tmp")).map(|d| d.count()).unwrap_or(0) == 0);

    // What ffmpeg can't read is an error the model can act on.
    let run = app.create_run_with(KEY_A, json!({ "prompt": "and the notes?", "parent_id": id })).await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    let result = app.llm.requests()[3]["messages"].as_array().unwrap().last().unwrap()["content"][0].clone();
    assert_eq!(result["is_error"], true, "{result}");
    assert!(result["content"].as_str().unwrap().contains("notes.txt could not be read as a recording: notes.txt: Invalid data found"), "{result}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A zip archive of `(path, contents)`, as a wheel is one.
fn wheel(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (path, contents) in entries {
        writer.start_file(*path, zip::write::SimpleFileOptions::default()).unwrap();
        writer.write_all(contents).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[tokio::test]
async fn turning_speech_on_downloads_the_program_and_the_model() {
    use cedar_voice::release::{Manifest, Platform, DECODER, ENCODER, JOINER, TOKENS};
    use sha2::{Digest, Sha256};
    let platform = Platform::LinuxX64;
    let sha = |bytes: &[u8]| hex::encode(Sha256::digest(bytes));
    let bin = wheel(&[("sherpa_onnx_bin-9.9.9.data/data/bin/sherpa-onnx-offline", b"the program"), ("sherpa_onnx_bin-9.9.9.data/data/bin/sherpa-onnx-offline-tts", b"another")]);
    let core = wheel(&[("sherpa_onnx/lib/libonnxruntime.so", b"onnx"), ("sherpa_onnx/include/c-api.h", b"header")]);
    let model: [(&str, Vec<u8>); 4] = [(ENCODER, vec![7; 300_000]), (DECODER, b"decoder".to_vec()), (JOINER, b"joiner".to_vec()), (TOKENS, b"a 0\n".to_vec())];
    let [bin_name, core_name] = platform.wheels("9.9.9");
    let mut text = format!("runtime 9.9.9\nhttps://files.test/{bin_name} {} {}\nhttps://files.test/{core_name} {} {}\nmodel owner/repo abc\n", bin.len(), sha(&bin), core.len(), sha(&core));
    for (name, body) in &model {
        text.push_str(&format!("{name} {} {}\n", body.len(), sha(body)));
    }
    // A file server standing in for PyPI and Hugging Face: the last part of the path names the file.
    let mut files: HashMap<String, Vec<u8>> = model.iter().map(|(n, b)| (n.to_string(), b.clone())).collect();
    files.insert(bin_name, bin);
    files.insert(core_name, core);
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
    let mut manifest = Manifest::parse(&text).unwrap();
    manifest.redirect_for_tests(&base);

    let dir = voice_dir("install");
    let speech = Arc::new(Speech::with_manifest(dir.clone(), None, manifest.clone(), Some(platform)));
    let off = speech.status();
    assert_eq!((off.state, off.runtime.as_str()), (State::Off, "sherpa-onnx 9.9.9"));
    let total = off.download_bytes;

    // On: the answer comes at once, the download runs behind it.
    speech.set_enabled(true).await.unwrap();
    assert!(speech.enabled());
    let mut status = speech.status();
    for _ in 0..200 {
        if status.state == State::Ready { break; }
        assert_eq!(status.state, State::Installing, "{:?}", status.error);
        assert!(status.got <= total && status.total == total);
        // A recording that arrives meanwhile is refused, not queued behind the download.
        if speech.status().state == State::Installing {
            assert!(speech.transcribe(&recording(1600)).await.is_err());
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        status = speech.status();
    }
    assert_eq!((status.state, status.installed), (State::Ready, true));
    assert!(status.step.is_none() && status.error.is_none());
    // Only the one program and its libraries were unpacked, and the wheels are gone.
    let runtime = dir.join("runtime/9.9.9-linux-x64");
    let mut names: Vec<String> = std::fs::read_dir(&runtime).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["libonnxruntime.so", "sherpa-onnx-offline"]);
    assert_eq!(std::fs::read(dir.join("models/parakeet-tdt-0.6b-v3-int8").join(ENCODER)).unwrap().len(), 300_000);
    assert!(!dir.join("downloads").exists());

    // Off keeps the download; a server that starts again finds it and is ready without one.
    speech.set_enabled(false).await.unwrap();
    let off = speech.status();
    assert_eq!((off.state, off.installed), (State::Off, true));
    speech.set_enabled(true).await.unwrap();
    let again = Speech::with_manifest(dir.clone(), None, manifest.clone(), Some(platform));
    assert_eq!(again.status().state, State::Ready);
    assert!(Arc::new(again).ensure_installed().is_none());

    // Remove: off, and nothing of it left on the disk but the choice.
    speech.remove().await.unwrap();
    let removed = speech.status();
    assert_eq!((removed.state, removed.installed), (State::Off, false));
    assert!(!dir.join("runtime").exists() && !dir.join("models").exists());

    // A download that can't finish (the model's file is not the one pinned) says so.
    let broken = text.replace(&sha(&model[1].1), &"0".repeat(64));
    let mut broken = Manifest::parse(&broken).unwrap();
    broken.redirect_for_tests(&base);
    let speech = Arc::new(Speech::with_manifest(dir.clone(), None, broken, Some(platform)));
    speech.set_enabled(true).await.unwrap();
    for _ in 0..200 {
        if speech.status().state != State::Installing { break; }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let failed = speech.status();
    assert_eq!(failed.state, State::Failed);
    assert_eq!(failed.error.as_deref(), Some(format!("{DECODER} is not the file Cedar expects, so it was not used").as_str()));
    assert!(speech.transcribe(&recording(1600)).await.is_err());
    let _ = std::fs::remove_dir_all(dir);
}
