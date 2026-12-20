//! Speech to text: what a person dictates into a message box, and the recordings the agent is
//! asked to write down (`transcribe_audio`). Off until an admin chooses where recordings are
//! written down (`PUT /v1/admin/speech`):
//!
//! - **on this computer** ([`Mode::Local`]): NVIDIA's Parakeet, which cedar downloads and runs
//!   here (see [`local`]), or a program the server's owner names. The recording never leaves
//!   the computer.
//! - **by a provider** ([`Mode::Remote`]): a server that speaks OpenAI's audio API
//!   (`POST {base_url}/audio/transcriptions`), a hosted one with models this computer can't
//!   run, such as Whisper large or Voxtral, or one of the owner's own. The sound is sent there
//!   (as plain WAV, in pieces of at most 30 seconds), and nothing else of the conversation is;
//!   a private run does not use it (see [`Speech::leaves_computer`]).
//!
//! The choice is the server's. It is kept in the `settings` table, the provider's key encrypted
//! with the other saved credentials. Neither recordings nor their text are logged here.

pub mod local;

pub use crate::media::provider::{Choice, Mode, Remote};
use crate::media::provider::{error_text, root_cause};
use anyhow::{anyhow, bail, Context, Result};
use arc_swap::ArcSwap;
use cedar_voice::transcribe::Sentence;
use cedar_voice::wav;
pub use local::{dir_beside, Local, State, Status};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Where the choice is saved in the settings table: `{"mode", "base_url"?, "model"?}`.
pub const SETTING: &str = "speech_to_text";
/// How long a provider gets for one piece of sound (at most two minutes of it).
const REMOTE_TIMEOUT: Duration = Duration::from_secs(120);
/// The longest text taken from a provider for one piece.
const MAX_TEXT_BYTES: usize = 1 << 20;

/// Why a recording was not written down, as the API answers it.
#[derive(Debug)]
pub enum Refusal {
    /// Speech to text is off, or not available here.
    NotReady,
    /// It is on, and its program and model are still being downloaded.
    Installing,
    /// The recording was not one Cedar reads.
    Audio(wav::Error),
    /// The program or the provider failed; the text is for the person.
    Failed(String),
}

/// The server's speech to text: where recordings are written down, and the model for this
/// computer.
pub struct Speech {
    http: reqwest::Client,
    choice: ArcSwap<Choice>,
    pub local: Arc<Local>,
}

impl Speech {
    /// Speech to text with the model for this computer kept under `root` (or the owner's
    /// program), as the last run left it. The choice is read from the database later.
    pub fn open(root: PathBuf, command: Option<PathBuf>) -> Result<Self> {
        Self::new(Local::open(root, command))
    }

    pub fn new(local: Local) -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .build()
                .context("building the HTTP client for speech to text")?,
            choice: ArcSwap::from_pointee(Choice::default()),
            local: Arc::new(local),
        })
    }

    pub fn choice(&self) -> Arc<Choice> {
        self.choice.load_full()
    }

    /// Takes the choice as it was loaded from the database (see
    /// [`crate::integrations::Integrations::reload`]).
    pub fn set_choice(&self, choice: Choice) {
        self.choice.store(Arc::new(choice));
    }

    /// Whether recordings are written down somewhere (here it may still be downloading): the
    /// microphone and `transcribe_audio` are offered while it is.
    pub fn enabled(&self) -> bool {
        let choice = self.choice.load();
        match choice.mode {
            Mode::Off => false,
            Mode::Local => self.local.enabled(),
            Mode::Remote => choice.remote.is_some(),
        }
    }

    /// Whether recordings are sent to another computer. A private run gets no
    /// `transcribe_audio` then.
    pub fn leaves_computer(&self) -> bool {
        self.choice.load().leaves_computer()
    }

    /// How it stands, as `GET /v1/speech` answers it: `state` is that of the choice (a
    /// provider is `ready`), and the model for this computer is in `local` (also at the top,
    /// as clients before providers read it). Never includes the key.
    pub fn status(&self, storage: bool) -> Value {
        let choice = self.choice();
        let local = self.local.status();
        let state = match choice.mode {
            Mode::Remote if choice.remote.is_some() => serde_json::json!("ready"),
            Mode::Remote | Mode::Off if local.state == State::Unsupported => serde_json::json!("unsupported"),
            Mode::Remote | Mode::Off => serde_json::json!("off"),
            Mode::Local => serde_json::to_value(local.state).unwrap_or(Value::Null),
        };
        let remote = choice.remote.as_ref().map(|r| {
            serde_json::json!({ "base_url": r.base_url, "model": r.model, "host": r.host(),
                                "key_saved": r.api_key.is_some(), "leaves_computer": !r.is_loopback() })
        });
        let mut status = serde_json::to_value(&local).unwrap_or_else(|_| serde_json::json!({}));
        status["local"] = status.clone();
        status["mode"] = serde_json::to_value(choice.mode).unwrap_or(Value::Null);
        status["state"] = state;
        status["enabled"] = serde_json::json!(choice.mode != Mode::Off);
        status["remote"] = remote.unwrap_or(Value::Null);
        // Whether a provider's key can be saved (`CEDAR_SECRET_KEY`).
        status["storage"] = serde_json::json!(storage);
        status["leaves_computer"] = serde_json::json!(choice.leaves_computer());
        status["private_runs"] = serde_json::json!(!choice.leaves_computer());
        if choice.mode != Mode::Local {
            // The download's failure is the model's here, not the choice's.
            status.as_object_mut().map(|o| o.remove("error"));
        }
        status
    }

    /// Asks a provider for its models before it is saved (see [`crate::media::provider::check`]).
    pub async fn check_remote(&self, remote: &Remote) -> Result<(), String> {
        crate::media::provider::check(&self.http, remote).await
    }

    fn remote(&self) -> Result<Remote, Refusal> {
        self.choice.load().remote.clone().ok_or(Refusal::NotReady)
    }

    /// Writes down what is said in a dictated WAV recording. Returns the text, empty for silence.
    pub async fn transcribe(&self, recording: &[u8]) -> Result<String, Refusal> {
        match self.choice.load().mode {
            Mode::Off => Err(Refusal::NotReady),
            Mode::Local => self.local.transcribe(recording).await,
            Mode::Remote => {
                let remote = self.remote()?;
                let audio = wav::parse(recording).map_err(Refusal::Audio)?;
                transcribe_remote(&self.http, &remote, &audio).await.map_err(|e| {
                    tracing::warn!(error = %e, host = %remote.host(), "a provider did not write a recording down");
                    Refusal::Failed(e.to_string())
                })
            }
        }
    }

    /// Writes down a longer recording, such as a part of a file the agent was given: it is cut
    /// at its pauses and written down piece by piece. Each sentence comes with the second it
    /// starts at, counted from `offset`.
    pub async fn transcribe_long(&self, audio: &wav::Audio, offset: f32) -> Result<Vec<Sentence>, Refusal> {
        match self.choice.load().mode {
            Mode::Off => Err(Refusal::NotReady),
            Mode::Local => self.local.transcribe_long(audio, offset).await,
            Mode::Remote => {
                let remote = self.remote()?;
                let mut sentences = Vec::new();
                for piece in wav::split(audio) {
                    let text = transcribe_remote(&self.http, &remote, &piece.audio).await.map_err(|e| {
                        tracing::warn!(error = %e, host = %remote.host(), "a provider did not write a recording down");
                        Refusal::Failed(e.to_string())
                    })?;
                    if !text.is_empty() {
                        sentences.push(Sentence { start: offset + piece.start, text });
                    }
                }
                Ok(sentences)
            }
        }
    }

    /// When the server starts: the model for this computer that is wanted but lacks files gets
    /// them (see [`Local::start`]).
    pub fn start(&self, stop: CancellationToken) -> JoinHandle<()> {
        self.local.start(stop)
    }
}

/// The body of `POST {base_url}/audio/transcriptions` for one piece of sound, and its
/// content type: a multipart form with the model and the sound as a WAV file. Nothing else is
/// sent, since servers differ in the fields they know and may refuse one they don't; the
/// answer is then OpenAI's default, `{"text"}`, everywhere.
pub fn remote_form(remote: &Remote, audio: &wav::Audio, boundary: &str) -> (Vec<u8>, String) {
    let mut body = Vec::new();
    let mut field = |name: &str, value: &str| {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    };
    field("model", &remote.model);
    body.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes(),
    );
    body.extend_from_slice(&wav::encode(audio));
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (body, format!("multipart/form-data; boundary={boundary}"))
}

/// The text of a provider's answer: OpenAI's `{"text"}`, or plain text from a server that
/// answers so whatever it was asked.
fn remote_text(body: &str) -> Result<String> {
    let text = match serde_json::from_str::<Value>(body) {
        Ok(answer) => answer["text"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| anyhow!("answered without the text"))?,
        Err(_) if !body.trim_start().starts_with(['{', '[', '<']) => body.to_string(),
        Err(_) => bail!("answered something that is not JSON"),
    };
    Ok(text.split_whitespace().collect::<Vec<_>>().join(" "))
}

async fn transcribe_remote(http: &reqwest::Client, remote: &Remote, audio: &wav::Audio) -> Result<String> {
    let host = remote.host();
    let boundary = format!("cedar-{}", uuid::Uuid::new_v4().simple());
    let (body, content_type) = remote_form(remote, audio, &boundary);
    let mut req = http
        .post(format!("{}/audio/transcriptions", remote.base_url))
        .timeout(REMOTE_TIMEOUT)
        .header(reqwest::header::CONTENT_TYPE, content_type)
        .body(body);
    if let Some(key) = &remote.api_key {
        req = req.bearer_auth(key);
    }
    let resp = cedar_egress::send("Speech provider", req)
        .await
        .map_err(|e| anyhow!("could not reach {host}: {}", root_cause(&e)))?;
    let status = resp.status();
    if resp.content_length().is_some_and(|n| n > MAX_TEXT_BYTES as u64) {
        bail!("{host} answered with more than {} MB", MAX_TEXT_BYTES >> 20);
    }
    let body = resp
        .text()
        .await
        .map_err(|e| anyhow!("{host} did not finish its answer: {}", root_cause(&e)))?;
    if !status.is_success() {
        bail!("{host} refused the recording ({status}): {}", error_text(&body));
    }
    remote_text(&body).map_err(|e| anyhow!("{host} {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_a_provider_gets() {
        let remote = Remote { base_url: "https://api.groq.com/openai/v1".into(), model: "whisper-large-v3-turbo".into(), api_key: None };
        let audio = wav::Audio { sample_rate: 16_000, samples: vec![0, 1, -1, 2] };
        let (body, content_type) = remote_form(&remote, &audio, "b0");
        assert_eq!(content_type, "multipart/form-data; boundary=b0");
        let wav = wav::encode(&audio);
        let mut want = b"--b0\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nwhisper-large-v3-turbo\r\n\
                         --b0\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
            .to_vec();
        want.extend_from_slice(&wav);
        want.extend_from_slice(b"\r\n--b0--\r\n");
        assert_eq!(body, want);
        assert_eq!(wav::parse(&wav).unwrap(), audio);
    }

    #[test]
    fn what_a_provider_answers() {
        assert_eq!(remote_text(r#"{"text": " Hello  there.\n How are you? "}"#).unwrap(), "Hello there. How are you?");
        assert_eq!(remote_text(r#"{"text": ""}"#).unwrap(), "");
        assert_eq!(remote_text("Plain text, as some servers answer.\n").unwrap(), "Plain text, as some servers answer.");
        assert!(remote_text(r#"{"segments": []}"#).is_err());
        assert!(remote_text("<html>").is_err());
    }
}
