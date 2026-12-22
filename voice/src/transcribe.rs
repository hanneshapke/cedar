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
use tokio::io::AsyncWriteExt;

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
    TimedOut(Duration),
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Audio(e) => write!(f, "{e}"),
            Self::Start(e) => write!(f, "the speech program could not be started: {e}"),
            Self::Failed(why) => write!(f, "the speech program failed: {why}"),
            Self::TimedOut(limit) => write!(
                f,
                "the speech program took longer than {} seconds",
                limit.as_secs()
            ),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

pub(crate) fn flag(name: &str, path: &Path) -> OsString {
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
pub(crate) struct Scratch(pub(crate) PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs the engine on recordings that are files already, and gives back what it printed.
async fn run(engine: &Engine, recordings: &[PathBuf], timeout: Duration) -> Result<String, Error> {
    let mut command = match engine {
        Engine::Sherpa { exe, model } => {
            let mut command = tokio::process::Command::new(exe);
            let mut line = args(model, threads(), &recordings[0]);
            line.extend(recordings[1..].iter().map(|r| r.as_os_str().to_owned()));
            command.args(line);
            command
        }
        Engine::Command(program) => {
            let mut command = tokio::process::Command::new(program);
            command.args(recordings);
            command
        }
    };
    let stdout = output(&mut command, None, timeout).await?;
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

/// Runs a program to its end, with `input` on its standard input, and gives back what it
/// printed. It is ended when it takes longer than `timeout`, or when the caller goes away.
pub(crate) async fn output(command: &mut tokio::process::Command, input: Option<&[u8]>, timeout: Duration) -> Result<Vec<u8>, Error> {
    command
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Ended with the request: a page that was closed, or the time limit below.
        .kill_on_drop(true);
    // CREATE_NO_WINDOW: under the desktop app on Windows, no console flashes up.
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let mut child = command.spawn().map_err(Error::Start)?;
    let stdin = child.stdin.take();
    let work = async {
        let write = async {
            if let (Some(mut stdin), Some(input)) = (stdin, input) {
                // A program that doesn't read all of it says so by how it ends.
                let _ = stdin.write_all(input).await;
            }
        };
        tokio::join!(write, child.wait_with_output()).1
    };
    let output = match tokio::time::timeout(timeout, work).await {
        Err(_) => return Err(Error::TimedOut(timeout)),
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
    Ok(output.stdout)
}

/// A folder of its own under `scratch`, readable by this user only.
pub(crate) async fn scratch_dir(scratch: &Path, id: &str) -> Result<Scratch, Error> {
    let dir = Scratch(scratch.join(id));
    tokio::fs::create_dir_all(&dir.0).await.map_err(Error::Io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o700))
            .await
            .map_err(Error::Io)?;
    }
    Ok(dir)
}

/// Writes down what is said in `audio`. The recording is kept in a folder of its own under
/// `scratch` (readable by this user only) for as long as the program runs, then deleted.
/// Silence gives an empty text.
pub async fn transcribe(engine: &Engine, audio: &Audio, scratch: &Path, id: &str) -> Result<String, Error> {
    let dir = scratch_dir(scratch, id).await?;
    let recording = dir.0.join("recording.wav");
    tokio::fs::write(&recording, wav::encode(audio))
        .await
        .map_err(Error::Io)?;
    let stdout = run(engine, &[recording], TIMEOUT).await?;
    Ok(parse_output(&stdout))
}

/// A sentence, or as much as was said in one breath, and when it starts.
#[derive(Debug, Clone, PartialEq)]
pub struct Sentence {
    /// Seconds from the start of the whole recording.
    pub start: f32,
    pub text: String,
}

/// How many pieces the program is given at once: the model is loaded once for them, and a
/// failure costs no more than these.
pub const BATCH: usize = 40;

/// The time a batch of pieces lasting `seconds` in all may take: loading the model, and a slow
/// processor that writes down no faster than it is spoken.
pub fn batch_timeout(seconds: f32) -> Duration {
    Duration::from_secs(60 + seconds.max(0.0).ceil() as u64)
}

/// The sentences in one line of what sherpa-onnx printed for a piece that starts at `start`:
/// its tokens are put together until one ends a sentence, and each sentence takes the time of
/// its first token. `None` when the line is not such a result.
fn sentences_of(line: &str, start: f32) -> Option<Vec<Sentence>> {
    let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let object = value.as_object()?;
    let text = object.get("text")?.as_str()?;
    let one_line = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
    let tokens = object.get("tokens").and_then(|t| t.as_array());
    let times = object.get("timestamps").and_then(|t| t.as_array());
    let (Some(tokens), Some(times)) = (tokens, times) else {
        let text = one_line(text);
        return Some(if text.is_empty() { vec![] } else { vec![Sentence { start, text }] });
    };
    if tokens.is_empty() || tokens.len() != times.len() {
        let text = one_line(text);
        return Some(if text.is_empty() { vec![] } else { vec![Sentence { start, text }] });
    }
    let mut out = Vec::new();
    let mut current = String::new();
    let mut began = 0.0f32;
    for (token, time) in tokens.iter().zip(times) {
        let token = token.as_str().unwrap_or("");
        if current.trim().is_empty() {
            began = time.as_f64().unwrap_or(0.0) as f32;
        }
        current.push_str(token);
        if current.trim_end().ends_with(['.', '?', '!', '\u{3002}']) {
            out.push(Sentence { start: start + began, text: one_line(&current) });
            current.clear();
        }
    }
    let rest = one_line(&current);
    if !rest.is_empty() {
        out.push(Sentence { start: start + began, text: rest });
    }
    Some(out)
}

/// Writes down a long recording that was cut into `pieces` (see [`wav::split`]), a batch of
/// them at a time; `heard` is told after each batch how many pieces are done. sherpa-onnx is
/// given a whole batch and loads the model once for it; a program of the owner's own is run on
/// one piece at a time, since all that is known of it is that it takes one recording.
pub async fn transcribe_pieces(
    engine: &Engine,
    pieces: &[wav::Piece],
    scratch: &Path,
    id: &str,
    mut heard: impl FnMut(usize),
) -> Result<Vec<Sentence>, Error> {
    let dir = scratch_dir(scratch, id).await?;
    let per_run = match engine {
        Engine::Sherpa { .. } => BATCH,
        Engine::Command(_) => 1,
    };
    let mut sentences = Vec::new();
    let mut done = 0;
    for batch in pieces.chunks(per_run) {
        let mut files = Vec::with_capacity(batch.len());
        for (i, piece) in batch.iter().enumerate() {
            let file = dir.0.join(format!("{:05}.wav", done + i));
            tokio::fs::write(&file, wav::encode(&piece.audio)).await.map_err(Error::Io)?;
            files.push(file);
        }
        let seconds: f32 = batch.iter().map(|p| p.audio.seconds()).sum();
        let stdout = run(engine, &files, batch_timeout(seconds)).await?;
        for file in &files {
            let _ = tokio::fs::remove_file(file).await;
        }
        match engine {
            Engine::Sherpa { .. } => {
                // One line of JSON per piece, in the order they were given.
                let lines: Vec<Vec<Sentence>> = stdout
                    .lines()
                    .filter(|line| line.trim_start().starts_with('{'))
                    .enumerate()
                    .filter_map(|(i, line)| sentences_of(line, batch.get(i).map_or(0.0, |p| p.start)))
                    .collect();
                if lines.len() != batch.len() {
                    return Err(Error::Failed(format!(
                        "it wrote down {} of {} pieces",
                        lines.len(),
                        batch.len()
                    )));
                }
                sentences.extend(lines.into_iter().flatten());
            }
            Engine::Command(_) => {
                let text = parse_output(&stdout);
                if !text.is_empty() {
                    sentences.push(Sentence { start: batch[0].start, text });
                }
            }
        }
        done += batch.len();
        heard(done);
    }
    Ok(sentences)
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

    #[test]
    fn sentences_and_when_they_start() {
        let line = r#"{"text": " Hello there. How are you", "timestamps": [0.24, 0.5, 0.9, 1.6, 1.9, 2.1], "tokens":[" Hel", "lo", " there.", " How", " are", " you"]}"#;
        assert_eq!(
            sentences_of(line, 30.0).unwrap(),
            vec![
                Sentence { start: 30.24, text: "Hello there.".into() },
                Sentence { start: 31.6, text: "How are you".into() },
            ]
        );
        // Without times the piece is one sentence; silence is none.
        assert_eq!(sentences_of(r#"{"text": " hi  there"}"#, 5.0).unwrap(), vec![Sentence { start: 5.0, text: "hi there".into() }]);
        assert_eq!(sentences_of(r#"{"text": "", "timestamps": [], "tokens": []}"#, 5.0).unwrap(), vec![]);
        assert!(sentences_of("Started", 0.0).is_none());
        assert_eq!(batch_timeout(120.2), Duration::from_secs(181));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pieces_go_to_the_program_a_batch_at_a_time() {
        let dir = temp("pieces");
        let piece = |start: f32| wav::Piece { start, audio: Audio { sample_rate: 16_000, samples: vec![0; 16] } };
        let pieces: Vec<wav::Piece> = (0..BATCH + 2).map(|i| piece(i as f32 * 30.0)).collect();
        // Prints a line per recording it was given (the arguments after the six of the model).
        let exe = script(&dir, r#"shift 6; echo "Started"; for f in "$@"; do printf '{"text": " piece %s.", "timestamps": [1.0], "tokens": [" piece %s."]}\n' "$(basename "$f" .wav)" "$(basename "$f" .wav)"; done"#);
        let engine = Engine::Sherpa { exe, model: model() };
        let mut progress = Vec::new();
        let scratch = dir.join("scratch");
        let got = transcribe_pieces(&engine, &pieces, &scratch, "long", |n| progress.push(n)).await.unwrap();
        assert_eq!(progress, [BATCH, BATCH + 2]);
        assert_eq!(got.len(), BATCH + 2);
        assert_eq!(got[0], Sentence { start: 1.0, text: "piece 00000.".into() });
        assert_eq!(got[BATCH + 1], Sentence { start: (BATCH + 1) as f32 * 30.0 + 1.0, text: format!("piece {:05}.", BATCH + 1) });
        assert!(!scratch.join("long").exists());

        // A program that writes down fewer pieces than it was given is not believed.
        let short = Engine::Sherpa { exe: script(&dir, r#"echo '{"text": "one"}'"#), model: model() };
        let err = transcribe_pieces(&short, &pieces[..2], &scratch, "short", |_| {}).await.unwrap_err();
        assert!(matches!(&err, Error::Failed(why) if why.contains("1 of 2")), "{err}");

        // A program of the owner's own takes one recording at a time.
        let own = Engine::Command(script(&dir, r#"[ $# = 1 ] && echo "said $(basename "$1")""#));
        let got = transcribe_pieces(&own, &pieces[..2], &scratch, "own", |_| {}).await.unwrap();
        assert_eq!(got, vec![Sentence { start: 0.0, text: "said 00000.wav".into() }, Sentence { start: 30.0, text: "said 00001.wav".into() }]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
