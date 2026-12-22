//! `generate_speech`: reads a text aloud and saves the sound in the workspace.
//!
//! Where that is done is the server's choice, not the model's (see [`crate::media::tts`]): on this
//! computer, or by a provider an admin set up. What comes back is someone else's bytes: cedar
//! reads the samples and writes the WAV file itself. An MP3 or Ogg file is made from that by
//! `ffmpeg` in the sandbox, as `transcribe_audio` has recordings read there.

use super::{shell_quote, stderr_text, Tool, ToolContext};
use crate::media::tts::{is_elevenlabs, valid_voice, Mode, Request, Tts, MAX_TEXT_CHARS, MAX_VOICE_CHARS};
use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use cedar_voice::release::{TTS_LANGUAGES, TTS_VOICE_NAMES, TTS_VOICE_STYLES};
use cedar_voice::wav;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

pub const NAME: &str = "generate_speech";
/// Encoding is far faster than playing; this is for the longest text on a slow computer.
const ENCODE_TIMEOUT: Duration = Duration::from_secs(180);

/// The kinds of file it writes, by the path's extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Wav,
    Mp3,
    Ogg,
}

impl Format {
    fn of(path: &str) -> Option<Self> {
        let lower = path.to_ascii_lowercase();
        [(".wav", Self::Wav), (".mp3", Self::Mp3), (".ogg", Self::Ogg)]
            .into_iter()
            .find_map(|(ext, format)| lower.ends_with(ext).then_some(format))
    }
}

pub struct GenerateSpeech {
    tts: Arc<Tts>,
    /// What the model is told, which says where the text goes.
    description: String,
    schema: Value,
}

impl GenerateSpeech {
    /// The tool, as text to speech is set up now (the tools are built anew when that changes).
    pub fn new(tts: Arc<Tts>) -> Self {
        let choice = tts.choice();
        let installed = tts.is_installed_model();
        let remote = choice.remote.as_ref().filter(|_| choice.mode == Mode::Remote);
        let place = match remote {
            Some(remote) if remote.is_loopback() => {
                format!("It is read by {} on this computer; the text is not sent anywhere.", remote.model)
            }
            Some(remote) => format!(
                "It is read by {} at {}: the text is sent there, and nothing else of the conversation.",
                remote.model,
                remote.host()
            ),
            None => "It runs on this computer; the text is not sent anywhere.".to_string(),
        };
        let description = format!(
            "Read a text aloud and save it as a sound file in the workspace (a voice-over, a \
             narration, a spoken summary, a pronunciation example), which the user can play and \
             download. {place} Give it exactly the words to be said, as plain text: no Markdown, \
             no links, no stage directions; write out abbreviations and symbols that are read \
             differently than they are written. One call makes one file in one voice, of up to \
             {MAX_TEXT_CHARS} characters (about seven minutes); for more, make several files and \
             join them with ffmpeg. You can't hear the result yourself. Use it when the user asks \
             for sound, not to answer them."
        );
        let default = tts.default_voice();
        let voice = if installed {
            let styles: Vec<String> = TTS_VOICE_NAMES.iter().zip(TTS_VOICE_STYLES).map(|(name, style)| format!("{name} {style}")).collect();
            json!({ "type": "string", "enum": TTS_VOICE_NAMES,
                    "description": format!("The voice, F female and M male: {}. Default {}.", styles.join("; "), default.unwrap_or_default()) })
        } else {
            let kind = match remote {
                Some(remote) if is_elevenlabs(remote) => "The voice, by its ElevenLabs voice ID (not its name)",
                _ => "The voice, by the name the speech model has for it",
            };
            let default = default.map(|v| format!(" ({v})")).unwrap_or_default();
            json!({ "type": "string", "maxLength": MAX_VOICE_CHARS,
                    "description": format!("{kind}. Leave it out for the voice the server was set up with{default}, unless the user named another.") })
        };
        let mut properties = json!({
            "text": { "type": "string", "description": "The words to say." },
            "path": { "type": "string",
                      "description": "Where to save the sound, relative to /workspace. Must end in .mp3 (the usual choice), .wav or .ogg." },
            "voice": voice
        });
        if remote.is_none() {
            // A provider's model hears the language itself.
            properties["language"] = if installed {
                json!({ "type": "string", "enum": TTS_LANGUAGES,
                        "description": "The language the text is in; it decides how numbers and letters are read, so always give it." })
            } else {
                json!({ "type": "string", "description": "The language the text is in, as a two-letter code." })
            };
        }
        let schema = json!({ "type": "object", "properties": properties, "required": ["text", "path"] });
        Self { tts, description, schema }
    }
}

#[async_trait]
impl Tool for GenerateSpeech {
    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn schema(&self) -> Value {
        self.schema.clone()
    }

    async fn call(&self, ctx: &ToolContext, input: &Value) -> Result<String> {
        let (request, path, format) = parse_input(input)?;
        let spoken = self.tts.speak(&request).await?;
        let seconds = spoken.audio.seconds();
        let file = wav::encode(&spoken.audio);
        match format {
            Format::Wav => ctx
                .sandbox
                .write_file(&path, &file)
                .await
                .with_context(|| format!("saving the speech as {path}"))?,
            Format::Mp3 | Format::Ogg => {
                let source = format!("/tmp/cedar-speech-{}.wav", Uuid::new_v4());
                let encoded = encode(ctx, &source, &file, &path, format).await;
                // Best effort: the container goes away with the run anyway.
                let _ = ctx.sandbox.exec(&format!("rm -f -- {}", shell_quote(&source)), ctx.timeout, 1024).await;
                encoded?;
            }
        }
        let total = seconds.round() as u64;
        Ok(format!(
            "wrote {path}: {}:{:02} minutes of speech, made by {}. The user can play it from your reply; you can't hear it yourself.",
            total / 60,
            total % 60,
            spoken.made_by
        ))
    }
}

/// The command that makes the MP3 or Ogg file at `path` from the WAV file `source`. A leading `-`
/// in a path would read as an option, hence `./`.
fn encode_command(source: &str, path: &str, format: Format) -> String {
    let path = if path.starts_with('/') { path.to_string() } else { format!("./{path}") };
    let path = shell_quote(&path);
    let codec = match format {
        Format::Ogg => "-c:a libopus -b:a 48k -f ogg",
        _ => "-c:a libmp3lame -q:a 4 -f mp3",
    };
    format!(
        "mkdir -p -- \"$(dirname -- {path})\" && ffmpeg -nostdin -v error -y -i {} {codec} {path}",
        shell_quote(source)
    )
}

async fn encode(ctx: &ToolContext, source: &str, wav: &[u8], path: &str, format: Format) -> Result<()> {
    ctx.sandbox.write_file(source, wav).await.context("handing the speech to ffmpeg")?;
    let out = ctx
        .sandbox
        .exec(&encode_command(source, path, format), ENCODE_TIMEOUT.max(ctx.timeout), 4096)
        .await?;
    match out.exit_code {
        Some(0) => Ok(()),
        Some(124) => bail!("writing {path} took too long"),
        Some(127) => bail!("this sandbox has no ffmpeg, which .mp3 and .ogg files need; save it as .wav instead"),
        _ => bail!("ffmpeg could not write {path}: {}", stderr_text(&out, 1000)),
    }
}

fn parse_input(input: &Value) -> Result<(Request, String, Format)> {
    let text = |name: &str| -> Result<Option<String>> {
        match &input[name] {
            Value::Null => Ok(None),
            Value::String(s) if s.contains('\0') => bail!("{name} must not contain NUL bytes"),
            Value::String(s) => Ok(Some(s.trim().to_string()).filter(|s| !s.is_empty())),
            _ => bail!("{name} must be a string"),
        }
    };
    let words = text("text")?.ok_or_else(|| anyhow!("missing text"))?;
    let count = words.chars().count();
    if count > MAX_TEXT_CHARS {
        bail!("text is {count} characters long, and one file takes at most {MAX_TEXT_CHARS}; make several files");
    }
    let path = text("path")?.ok_or_else(|| anyhow!("missing path"))?;
    let format = Format::of(&path).ok_or_else(|| anyhow!("path must end in .mp3, .wav or .ogg"))?;
    let voice = text("voice")?;
    if voice.as_deref().is_some_and(|v| !valid_voice(v)) {
        bail!("voice is not a voice's name");
    }
    let language = text("language")?.map(|l| l.to_ascii_lowercase());
    if language.as_deref().is_some_and(|l| l.len() != 2 || !l.bytes().all(|b| b.is_ascii_lowercase())) {
        bail!("language must be a two-letter code, like en");
    }
    Ok((Request { text: words, voice, language }, path, format))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request() {
        let (request, path, format) = parse_input(&json!({ "text": " Hello. ", "path": "out/hi.MP3" })).unwrap();
        assert_eq!(request, Request { text: "Hello.".into(), voice: None, language: None });
        assert_eq!((path.as_str(), format), ("out/hi.MP3", Format::Mp3));
        let (request, _, format) = parse_input(&json!({ "text": "Hallo", "path": "a.wav", "voice": "M2", "language": "DE" })).unwrap();
        assert_eq!((request.voice.as_deref(), request.language.as_deref(), format), (Some("M2"), Some("de"), Format::Wav));
        for (input, why) in [
            (json!({ "path": "a.mp3" }), "missing text"),
            (json!({ "text": "  ", "path": "a.mp3" }), "missing text"),
            (json!({ "text": "a" }), "missing path"),
            (json!({ "text": "a", "path": "a.flac" }), "must end in"),
            (json!({ "text": "a", "path": "a\0.mp3" }), "NUL"),
            (json!({ "text": "a", "path": "a.mp3", "voice": "--output=/etc/passwd" }), "voice"),
            (json!({ "text": "a", "path": "a.mp3", "language": "english" }), "two-letter"),
            (json!({ "text": "a".repeat(MAX_TEXT_CHARS + 1), "path": "a.mp3" }), "at most"),
        ] {
            let err = parse_input(&input).unwrap_err().to_string();
            assert!(err.contains(why), "{err}");
        }
    }

    #[test]
    fn the_command_writes_one_file_and_takes_no_options_from_its_name() {
        let cmd = encode_command("/tmp/s.wav", "-y evil'; rm -rf x.mp3", Format::Mp3);
        assert!(cmd.ends_with(r#"-i '/tmp/s.wav' -c:a libmp3lame -q:a 4 -f mp3 './-y evil'\''; rm -rf x.mp3'"#), "{cmd}");
        assert!(encode_command("/tmp/s.wav", "/workspace/a.ogg", Format::Ogg).ends_with("-c:a libopus -b:a 48k -f ogg '/workspace/a.ogg'"));
    }
}
