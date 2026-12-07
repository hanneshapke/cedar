//! `transcribe_audio`: writes down what is said in an audio or video file in the workspace.
//!
//! The file is someone else's bytes, so it is read where such bytes belong: `ffmpeg` in the
//! sandbox turns it into plain WAV parts (16,000 samples a second, one channel). Only those are
//! taken out of the sandbox, read anew by cedar's own WAV reader, and written down where an
//! admin chose (see [`crate::media::speech`]): on this computer, where nothing of the recording
//! leaves it, or by a provider, which gets those WAV parts and nothing else of the run. Nothing
//! of the recording is kept or logged outside the run's workspace.

use super::{shell_quote, stderr_text, truncate_output, Tool, ToolContext};
use crate::media::speech::{Mode, Refusal, Speech};
use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use cedar_voice::transcribe::Sentence;
use cedar_voice::wav;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

pub const NAME: &str = "transcribe_audio";
/// The longest recording that is written down, in seconds; what comes after is left out and
/// the result says so.
pub const MAX_SECONDS: u32 = 2 * 60 * 60;
/// The length of the parts `ffmpeg` cuts the sound into, in seconds: each is read into memory
/// whole (about 10 MB) on its way to the model.
const PART_SECONDS: u32 = 300;
/// What one part may weigh: its samples, and room for the header.
const PART_MAX_BYTES: usize = (PART_SECONDS as usize + 2) * 16_000 * 2 + 4096;
/// Decoding is far faster than playing; this is for a long film on a slow disk.
const DECODE_TIMEOUT: Duration = Duration::from_secs(600);
const SAVE_EXTENSIONS: [&str; 3] = [".txt", ".md", ".srt"];

pub struct TranscribeAudio {
    speech: Arc<Speech>,
    /// What the model is told, which says where the recording goes.
    description: String,
}

impl TranscribeAudio {
    /// The tool, as speech to text is set up now (the tools are built anew when that changes).
    pub fn new(speech: Arc<Speech>) -> Self {
        let choice = speech.choice();
        let (languages, place) = match choice.remote.as_ref().filter(|_| choice.mode == Mode::Remote) {
            Some(remote) if remote.is_loopback() => (
                "in the languages its model knows",
                format!("It is written down by {} on this computer; the recording is not sent anywhere.", remote.model),
            ),
            Some(remote) => (
                "in the languages its model knows",
                format!(
                    "It is written down by {} at {}: the sound of the recording is sent there, and nothing else of the conversation.",
                    remote.model,
                    remote.host()
                ),
            ),
            None => (
                "in English and 24 other European languages",
                "It runs on this computer; the recording is not sent anywhere.".to_string(),
            ),
        };
        let description = format!(
            "Write down what is said in an audio or video file in the workspace (a voice memo, a \
             meeting recording, a podcast, an interview): mp3, m4a, wav, ogg, opus, flac, webm, mp4 \
             and whatever else ffmpeg reads, {languages}. {place} Up to two hours are written down; a \
             long recording takes minutes. Give `save_as` to keep the transcript as a file (.txt, \
             .md, or .srt for subtitles), and `timestamps` to see when each sentence was said. It \
             does not tell speakers apart, and it can mishear, numbers and names above all: say so \
             when exact figures matter."
        );
        Self { speech, description }
    }
}

#[async_trait]
impl Tool for TranscribeAudio {
    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn schema(&self) -> Value {
        json!({ "type": "object",
                "properties": {
                    "path": { "type": "string",
                              "description": "The recording, relative to /workspace (attachments are under attachments/)." },
                    "timestamps": { "type": "boolean",
                                    "description": "Start each sentence with the time it was said, as [mm:ss]. Default false." },
                    "save_as": { "type": "string",
                                 "description": "Also save the transcript here, relative to /workspace. Must end in .txt, .md, or .srt." }
                },
                "required": ["path"] })
    }

    async fn call(&self, ctx: &ToolContext, input: &Value) -> Result<String> {
        let req = parse_input(input)?;
        let dir = format!("/tmp/cedar-audio-{}", Uuid::new_v4());
        let result = self.transcribe(ctx, &req, &dir).await;
        // Best effort: the container goes away with the run anyway.
        let _ = ctx
            .sandbox
            .exec(&format!("rm -rf -- {}", shell_quote(&dir)), ctx.timeout, 1024)
            .await;
        result
    }
}

#[derive(Debug, PartialEq)]
struct Request {
    path: String,
    timestamps: bool,
    save_as: Option<String>,
}

fn parse_input(input: &Value) -> Result<Request> {
    let text = |name: &str| -> Result<Option<String>> {
        match &input[name] {
            Value::Null => Ok(None),
            Value::String(s) if s.contains('\0') => bail!("{name} must not contain NUL bytes"),
            Value::String(s) => Ok(Some(s.trim().to_string()).filter(|s| !s.is_empty())),
            _ => bail!("{name} must be a string"),
        }
    };
    let path = text("path")?.ok_or_else(|| anyhow!("missing path"))?;
    let save_as = text("save_as")?;
    if let Some(save_as) = &save_as {
        let lower = save_as.to_ascii_lowercase();
        if !SAVE_EXTENSIONS.iter().any(|e| lower.ends_with(e)) {
            bail!("save_as must end in .txt, .md, or .srt");
        }
        if *save_as == path {
            bail!("save_as would overwrite the recording");
        }
    }
    let timestamps = match &input["timestamps"] {
        Value::Null => false,
        Value::Bool(b) => *b,
        _ => bail!("timestamps must be true or false"),
    };
    Ok(Request { path, timestamps, save_as })
}

/// The command that turns the recording into WAV parts in `dir` and lists them. A leading `-`
/// in a path would read as an option, hence `./`.
fn decode_command(path: &str, dir: &str) -> String {
    let path = if path.starts_with('/') { path.to_string() } else { format!("./{path}") };
    let dir = shell_quote(dir);
    format!(
        "mkdir -p -- {dir} && ffmpeg -nostdin -v error -i {} -vn -sn -dn -map 0:a:0 -ac 1 -ar 16000 \
         -c:a pcm_s16le -t {MAX_SECONDS} -f segment -segment_time {PART_SECONDS} {dir}/%05d.wav \
         && ls -1 -- {dir}",
        shell_quote(&path)
    )
}

/// `[mm:ss]`, or `[h:mm:ss]` from an hour on.
fn clock(seconds: f32) -> String {
    let total = seconds.max(0.0) as u64;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("[{h}:{m:02}:{s:02}]")
    } else {
        format!("[{m:02}:{s:02}]")
    }
}

fn as_text(sentences: &[Sentence], timestamps: bool) -> String {
    if timestamps {
        sentences
            .iter()
            .map(|s| format!("{} {}", clock(s.start), s.text))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        sentences
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Subtitles: each sentence is shown from when it starts until the next one does, for ten
/// seconds at most, and the last one until the recording ends.
fn as_srt(sentences: &[Sentence], total: f32) -> String {
    let stamp = |seconds: f32| {
        let ms = (seconds.max(0.0) * 1000.0).round() as u64;
        format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
    };
    let mut out = String::new();
    for (i, s) in sentences.iter().enumerate() {
        let next = sentences.get(i + 1).map_or(total, |n| n.start);
        let end = next.min(s.start + 10.0).max(s.start + 0.5);
        out.push_str(&format!("{}\n{} --> {}\n{}\n\n", i + 1, stamp(s.start), stamp(end), s.text));
    }
    out
}

impl TranscribeAudio {
    async fn transcribe(&self, ctx: &ToolContext, req: &Request, dir: &str) -> Result<String> {
        if !self.speech.enabled() {
            bail!("speech to text is turned off on this server (Settings -> Voice input turns it on)");
        }
        let out = ctx
            .sandbox
            .exec(&decode_command(&req.path, dir), DECODE_TIMEOUT.max(ctx.timeout), 64 * 1024)
            .await?;
        let stderr = stderr_text(&out, 2000);
        match out.exit_code {
            Some(0) => {}
            Some(124) => bail!("reading {} took too long", req.path),
            Some(127) => bail!(
                "the sandbox image has no `ffmpeg` command; rebuild it from sandbox/Dockerfile ({stderr})"
            ),
            Some(_) => bail!("{} could not be read as a recording: {stderr}", req.path),
            None => bail!("reading {} was terminated by a signal", req.path),
        }
        let parts: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| l.ends_with(".wav") && !l.contains('/'))
            .map(String::from)
            .collect();
        if parts.is_empty() {
            bail!("{} has no sound in it", req.path);
        }

        let mut sentences = Vec::new();
        let mut seconds = 0.0f32;
        for part in &parts {
            let file = ctx
                .sandbox
                .read_file(&format!("{dir}/{part}"), PART_MAX_BYTES)
                .await
                .context("taking the sound out of the sandbox")?;
            if file.truncated {
                bail!("a part of {} is longer than expected", req.path);
            }
            let audio = match wav::parse_within(&file.bytes, PART_SECONDS + 2) {
                Ok(audio) => audio,
                // The last part of a recording can be a header and nothing else.
                Err(wav::Error::Empty) => continue,
                Err(e) => bail!("a part of {} could not be read: {e}", req.path),
            };
            drop(file);
            let heard = self.speech.transcribe_long(&audio, seconds).await.map_err(|e| match e {
                Refusal::NotReady => anyhow!("speech to text is turned off on this server (Settings -> Voice input turns it on)"),
                Refusal::Installing => anyhow!("the speech model is still being downloaded; try again in a few minutes"),
                Refusal::Audio(e) => anyhow!("{e}"),
                Refusal::Failed(e) => anyhow!("{e}"),
            })?;
            sentences.extend(heard);
            seconds += audio.seconds();
        }

        let cut = seconds >= (MAX_SECONDS - 1) as f32;
        let mut notes = Vec::new();
        if cut {
            notes.push(format!(
                "[only the first {} hours were written down; cut the recording with ffmpeg in bash to hear the rest]",
                MAX_SECONDS / 3600
            ));
        }
        if sentences.is_empty() {
            return Ok(format!("{} ({}) has no speech in it.", req.path, clock(seconds)));
        }
        let text = as_text(&sentences, req.timestamps);
        // A transcript too long to show is kept as a file, asked for or not.
        let too_long = text.len() > ctx.max_output;
        let save_as = req
            .save_as
            .clone()
            .or_else(|| too_long.then(|| format!("{}.transcript.txt", req.path)));
        if let Some(save_as) = &save_as {
            let content = if save_as.to_ascii_lowercase().ends_with(".srt") {
                as_srt(&sentences, seconds)
            } else {
                format!("{}\n", as_text(&sentences, req.timestamps))
            };
            ctx.sandbox
                .write_file(save_as, content.as_bytes())
                .await
                .with_context(|| format!("saving the transcript as {save_as}"))?;
            notes.push(format!("[saved as {save_as}]"));
        }
        if too_long {
            notes.push(format!(
                "[the transcript is {} characters; this is its start. Read the rest from {} with read_file]",
                text.chars().count(),
                save_as.as_deref().unwrap_or("the saved file")
            ));
        }
        let mut result = format!(
            "Transcript of {} ({} long):\n\n{}",
            req.path,
            clock(seconds).trim_matches(['[', ']']),
            truncate_output(&text, ctx.max_output)
        );
        for note in notes {
            result.push('\n');
            result.push_str(&note);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request() {
        assert_eq!(
            parse_input(&json!({ "path": " attachments/memo.m4a " })).unwrap(),
            Request { path: "attachments/memo.m4a".into(), timestamps: false, save_as: None }
        );
        let full = parse_input(&json!({ "path": "a.mp3", "timestamps": true, "save_as": "notes/a.SRT" })).unwrap();
        assert_eq!((full.timestamps, full.save_as.as_deref()), (true, Some("notes/a.SRT")));
        for (input, why) in [
            (json!({}), "missing path"),
            (json!({ "path": "  " }), "missing path"),
            (json!({ "path": 5 }), "path must be a string"),
            (json!({ "path": "a.mp3", "save_as": "a.docx" }), "save_as must end in"),
            (json!({ "path": "a.txt", "save_as": "a.txt" }), "overwrite"),
            (json!({ "path": "a.mp3", "timestamps": "yes" }), "timestamps must be"),
        ] {
            let err = parse_input(&input).unwrap_err().to_string();
            assert!(err.contains(why), "{err}");
        }
    }

    #[test]
    fn the_command_reads_one_file_and_no_options_from_its_name() {
        let cmd = decode_command("-i evil'; rm -rf x.mp3", "/tmp/cedar-audio-1");
        assert!(cmd.contains(r#"-i './-i evil'\''; rm -rf x.mp3'"#), "{cmd}");
        assert!(cmd.contains("-t 7200 -f segment -segment_time 300 '/tmp/cedar-audio-1'/%05d.wav"), "{cmd}");
        assert!(decode_command("/workspace/a.mp3", "/tmp/d").contains("-i '/workspace/a.mp3'"));
    }

    #[test]
    fn text_and_subtitles() {
        let said = vec![
            Sentence { start: 0.24, text: "Hello there.".into() },
            Sentence { start: 2.5, text: "How are you?".into() },
            Sentence { start: 3725.0, text: "Bye.".into() },
        ];
        assert_eq!(as_text(&said, false), "Hello there. How are you? Bye.");
        assert_eq!(as_text(&said, true), "[00:00] Hello there.\n[00:02] How are you?\n[1:02:05] Bye.");
        assert_eq!(
            as_srt(&said, 3726.0),
            "1\n00:00:00,240 --> 00:00:02,500\nHello there.\n\n\
             2\n00:00:02,500 --> 00:00:12,500\nHow are you?\n\n\
             3\n01:02:05,000 --> 01:02:06,000\nBye.\n\n"
        );
    }
}
