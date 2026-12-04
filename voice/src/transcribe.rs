//! Writing a recording down: the recording goes into a file, `sherpa-onnx-offline` is run on it,
//! and the text is read from what it prints. The program runs once per recording and is gone
//! afterwards: nothing listens on a port, and the model's memory (about a gigabyte) is held only
//! while someone dictates. The price is that the model is loaded each time.

use crate::install::ModelFiles;
use crate::wav::{self, Audio};
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

/// How long one recording may take before the program is ended: loading the model, and writing
/// down two minutes of speech on a slow processor.
pub const TIMEOUT: Duration = Duration::from_secs(180);
/// The most threads the model computes on. More gain little for a model of this size and take
/// the processor from the agent's own work.
const MAX_THREADS: usize = 4;

/// What writes recordings down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Engine {
    /// sherpa-onnx with the model, as [`crate::install`] put them on the disk.
    Sherpa { exe: PathBuf, model: ModelFiles },
    /// A program of the server owner's own (`CHAT_VOICE_COMMAND`): it is given the recording's
    /// file as its only argument and prints the text.
    Command(PathBuf),
}

/// Why a recording was not written down.
#[derive(Debug)]
pub enum Error {
    /// The recording itself was refused.
    Audio(wav::Error),
    /// The program could not be started.
    Start(std::io::Error),
    /// The program ended with an error; the text is the end of what it printed.
    Failed(String),
    TimedOut,
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Audio(e) => write!(f, "{e}"),
            Self::Start(e) => write!(f, "the speech program could not be started: {e}"),
            Self::Failed(why) => write!(f, "the speech program failed: {why}"),
            Self::TimedOut => write!(
                f,
                "the speech program took longer than {} seconds",
                TIMEOUT.as_secs()
            ),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

fn flag(name: &str, path: &Path) -> OsString {
    let mut arg = OsString::from(format!("--{name}="));
    arg.push(path);
    arg
}

/// How many threads the model computes on here.
pub fn threads() -> usize {
    std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .clamp(1, MAX_THREADS)
}

/// The arguments for writing down the recording in `recording` with the model. NeMo's
/// transducers need to be named as such; the language is found by the model itself.
pub fn args(model: &ModelFiles, threads: usize, recording: &Path) -> Vec<OsString> {
    vec![
        flag("encoder", &model.encoder),
        flag("decoder", &model.decoder),
        flag("joiner", &model.joiner),
        flag("tokens", &model.tokens),
        "--model-type=nemo_transducer".into(),
        format!("--num-threads={threads}").into(),
        recording.as_os_str().to_owned(),
    ]
}

/// The text in what the program printed. sherpa-onnx prints one line of JSON per recording,
/// with the text under `text`; a program of the owner's own may print that or just the text.
pub fn parse_output(stdout: &str) -> String {
    let from_json = stdout.lines().rev().find_map(|line| {
        let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
        Some(value.as_object()?.get("text")?.as_str()?.to_string())
    });
    let text = from_json.unwrap_or_else(|| stdout.to_string());
    // One line, whatever the program made of pauses.
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The end of what a program printed, for an error message.
fn tail(output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let last = lines[lines.len().saturating_sub(3)..].join(" / ");
    if last.is_empty() {
        "it printed nothing".into()
    } else {
        last.chars().take(400).collect()
    }
}

/// Removes the recording's folder when the request is over, however it ends.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Writes down what is said in `audio`. The recording is kept in a folder of its own under
/// `scratch` (readable by this user only) for as long as the program runs, then deleted.
/// Silence gives an empty text.
pub async fn transcribe(engine: &Engine, audio: &Audio, scratch: &Path, id: &str) -> Result<String, Error> {
    let dir = Scratch(scratch.join(id));
    tokio::fs::create_dir_all(&dir.0).await.map_err(Error::Io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o700))
            .await
            .map_err(Error::Io)?;
    }
    let recording = dir.0.join("recording.wav");
    tokio::fs::write(&recording, wav::encode(audio))
        .await
        .map_err(Error::Io)?;

    let mut command = match engine {
        Engine::Sherpa { exe, model } => {
            let mut command = tokio::process::Command::new(exe);
            command.args(args(model, threads(), &recording));
            command
        }
        Engine::Command(program) => {
            let mut command = tokio::process::Command::new(program);
            command.arg(&recording);
            command
        }
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Ended with the request: a page that was closed, or the time limit below.
        .kill_on_drop(true);
    // CREATE_NO_WINDOW: under the desktop app on Windows, no console flashes up.
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let child = command.spawn().map_err(Error::Start)?;
    let output = match tokio::time::timeout(TIMEOUT, child.wait_with_output()).await {
        Err(_) => return Err(Error::TimedOut),
        Ok(Err(e)) => return Err(Error::Io(e)),
        Ok(Ok(output)) => output,
    };
    if !output.status.success() {
        // sherpa-onnx says what went wrong on its error output.
        let said = if output.stderr.iter().any(|b| !b.is_ascii_whitespace()) {
            &output.stderr
        } else {
            &output.stdout
        };
        return Err(Error::Failed(tail(said)));
    }
    Ok(parse_output(&String::from_utf8_lossy(&output.stdout)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> ModelFiles {
        ModelFiles {
            encoder: "/data/voice/models/m/encoder.int8.onnx".into(),
            decoder: "/data/voice/models/m/decoder.int8.onnx".into(),
            joiner: "/data/voice/models/m/joiner.int8.onnx".into(),
            tokens: "/data/voice/models/m/tokens.txt".into(),
        }
    }

    #[test]
    fn the_command_line() {
        let line: Vec<String> = args(&model(), 4, Path::new("/tmp/a b/recording.wav"))
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            line,
            [
                "--encoder=/data/voice/models/m/encoder.int8.onnx",
                "--decoder=/data/voice/models/m/decoder.int8.onnx",
                "--joiner=/data/voice/models/m/joiner.int8.onnx",
                "--tokens=/data/voice/models/m/tokens.txt",
                "--model-type=nemo_transducer",
                "--num-threads=4",
                // One argument, spaces and all.
                "/tmp/a b/recording.wav",
            ]
        );
        assert!((1..=MAX_THREADS).contains(&threads()));
    }

    #[test]
    fn the_text_in_what_was_printed() {
        // What sherpa-onnx prints for one recording.
        let sherpa = r#"{"lang": "", "lang_probs": [], "emotion": "", "event": "", "text": " Remind me to call Ana at five.", "timestamps": [0.00, 0.24], "durations": [], "tokens":[" Re", "mind"], "ys_log_probs": [], "words": []}"#;
        assert_eq!(parse_output(&format!("{sherpa}\n")), "Remind me to call Ana at five.");
        // Quotes and non-ASCII letters come through as JSON has them.
        assert_eq!(parse_output(r#"{"text": "Sag \"Grüß Gott\" zu Jörg"}"#), "Sag \"Grüß Gott\" zu Jörg");
        // Silence.
        assert_eq!(parse_output(r#"{"text": ""}"#), "");
        assert_eq!(parse_output(""), "");
        // A program of the owner's own that prints the text, over lines.
        assert_eq!(parse_output("  hello\nthere  \n"), "hello there");
        // JSON that is not what sherpa-onnx prints is text like any other.
        assert_eq!(parse_output("[1, 2]"), "[1, 2]");
        assert_eq!(parse_output(r#"{"text": 5}"#), r#"{"text": 5}"#);
    }

    #[test]
    fn the_end_of_an_error() {
        assert_eq!(tail(b""), "it printed nothing");
        assert_eq!(tail(b"one\n\ntwo\nthree\nfour\n"), "two / three / four");
        assert_eq!(tail("x".repeat(1000).as_bytes()).len(), 400);
    }

    #[cfg(unix)]
    fn script(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("speech.sh");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cedar-voice-run-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_program_is_run_on_the_recording() {
        let dir = temp("ok");
        let audio = Audio { sample_rate: 16_000, samples: vec![1, 2, 3, 4] };
        // Prints the size of the file it was given: the 44-byte header and four samples.
        let program = script(&dir, r#"printf '{"text": " got %s bytes"}\n' "$(wc -c < "$1" | tr -d ' ')""#);
        let scratch = dir.join("scratch");
        let text = transcribe(&Engine::Command(program), &audio, &scratch, "one").await.unwrap();
        assert_eq!(text, "got 52 bytes");
        // The recording is gone afterwards.
        assert!(!scratch.join("one").exists());

        let failing = script(&dir, "echo 'no such model' >&2; exit 3");
        let err = transcribe(&Engine::Command(failing), &audio, &scratch, "two").await.unwrap_err();
        assert!(matches!(&err, Error::Failed(why) if why == "no such model"), "{err}");
        assert!(!scratch.join("two").exists());

        let missing = Engine::Command(dir.join("not-there"));
        assert!(matches!(transcribe(&missing, &audio, &scratch, "three").await, Err(Error::Start(_))));
        assert!(!scratch.join("three").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// sherpa-onnx is given the model's files and the recording, in that order.
    #[cfg(unix)]
    #[tokio::test]
    async fn sherpa_is_given_the_model() {
        let dir = temp("sherpa");
        let exe = script(&dir, r#"printf '{"text": "%s"}\n' "$5 $6 $(basename "$7")""#);
        let engine = Engine::Sherpa { exe, model: model() };
        let audio = Audio { sample_rate: 16_000, samples: vec![0; 8] };
        let text = transcribe(&engine, &audio, &dir.join("scratch"), "id").await.unwrap();
        assert_eq!(text, format!("--model-type=nemo_transducer --num-threads={} recording.wav", threads()));
        let _ = std::fs::remove_dir_all(dir);
    }
}
