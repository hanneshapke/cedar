//! Text to speech: a text read aloud into a sound file, for the agent's `generate_speech`, or for
//! a person who has an answer read to them ([`Tts::speak_piece`]). Off until an admin chooses where it is
//! done (`PUT /v1/admin/tts`):
//!
//! - **on this computer** ([`Mode::Local`]): Supertone's Supertonic 3, which cedar downloads and
//!   runs here (see [`local`]), or a program the server's owner names. The text never leaves the
//!   computer.
//! - **by a provider** ([`Mode::Remote`]): ElevenLabs, or a server that speaks OpenAI's audio API
//!   (`POST {base_url}/audio/speech`), a hosted one or one of the owner's own. The text to be read
//!   is sent there, and nothing else of the conversation is; a private run does not use it (see
//!   [`Tts::leaves_computer`]).
//!
//! Whoever speaks, a long text is given to them in pieces (see [`cedar_voice::speak::split`]), and
//! what comes back is read by cedar's own WAV reader and put together here. The choice is the
//! server's, and its default voice with it. It is kept in the `settings` table, the provider's key
//! encrypted with the other saved credentials. Neither the text nor the sound is logged here.

pub mod language;
pub mod local;
mod spoken;

pub use crate::media::provider::{Choice, Mode, Remote};
use crate::media::provider::{error_text, root_cause};
use anyhow::{anyhow, bail, Context, Result};
use arc_swap::ArcSwap;
use cedar_voice::release::{TTS_LANGUAGES, TTS_VOICE_NAMES};
use cedar_voice::speak;
use cedar_voice::wav::{self, Audio};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

/// Where the choice is saved in the settings table: `{"mode", "base_url"?, "model"?}`.
pub const SETTING: &str = "text_to_speech";
/// Where the default voices are saved: `{"local"?, "remote"?}` (see [`Voices`]).
pub const VOICES_SETTING: &str = "text_to_speech_voices";
/// How long a provider gets for one piece of text.
const REMOTE_TIMEOUT: Duration = Duration::from_secs(180);
/// The largest answer taken from a provider for one piece.
const MAX_SOUND_BYTES: usize = 128 << 20;
/// The longest text read aloud into one file: about seven minutes of English.
pub const MAX_TEXT_CHARS: usize = 6000;
pub const MAX_VOICE_CHARS: usize = 100;
/// The longest answer read to a person, and how much of it at a time: about 20 seconds of speech,
/// so that the first is heard soon and little is made in vain when they stop it.
pub const MAX_ANSWER_CHARS: usize = 60_000;
const ANSWER_PIECE_CHARS: usize = 300;

/// The voice of a server that speaks OpenAI's API when none was named: OpenAI's own first one,
/// which most others know too. The API does without a voice nowhere.
const OPENAI_VOICE: &str = "alloy";
/// ElevenLabs' voice when none was named: George, one of those every account has.
const ELEVENLABS_VOICE: &str = "JBFqnCBsd6RMkjVDRZzb";
/// What ElevenLabs is asked for: bare 16-bit samples, at the highest rate every plan has.
const ELEVENLABS_RATE: u32 = 24_000;

/// The voice used when the agent names none, for each place; `None` is the place's own first one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Voices {
    #[serde(default)]
    pub local: Option<String>,
    /// The provider's name for it (at ElevenLabs, a voice's ID).
    #[serde(default)]
    pub remote: Option<String>,
}

/// Whether a voice may be named so: it goes into a provider's request and, here, on a command line.
pub fn valid_voice(voice: &str) -> bool {
    !voice.is_empty() && voice.chars().count() <= MAX_VOICE_CHARS && !voice.starts_with('-') && !voice.chars().any(char::is_control)
}

/// One text to read aloud.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub text: String,
    /// The default voice when absent.
    pub voice: Option<String>,
    /// The text's language, as a two-letter code. Only the model on this computer asks for it.
    pub language: Option<String>,
}

/// A text as it was read aloud.
#[derive(Debug, Clone, PartialEq)]
pub struct Spoken {
    pub audio: Audio,
    /// What made it, for the tool's answer: the model, the voice, and where it ran.
    pub made_by: String,
}

/// Why a piece of an answer is not read aloud.
#[derive(Debug, thiserror::Error)]
pub enum Refusal {
    /// Not turned on, or still downloading.
    #[error("{0}")]
    NotReady(&'static str),
    #[error("{0}")]
    Request(String),
    #[error("{0}")]
    Failed(String),
}

/// The server's text to speech.
pub struct Tts {
    http: reqwest::Client,
    choice: ArcSwap<Choice>,
    voices: ArcSwap<Voices>,
    pub local: Arc<local::Local>,
}

impl Tts {
    pub fn new(local: local::Local) -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .build()
                .context("building the HTTP client for text to speech")?,
            choice: ArcSwap::from_pointee(Choice::default()),
            voices: ArcSwap::from_pointee(Voices::default()),
            local: Arc::new(local),
        })
    }

    pub fn choice(&self) -> Arc<Choice> {
        self.choice.load_full()
    }

    pub fn voices(&self) -> Arc<Voices> {
        self.voices.load_full()
    }

    /// Takes the choice as it was loaded from the database (see
    /// [`crate::integrations::Integrations::reload`]).
    pub fn set_choice(&self, choice: Choice, voices: Voices) {
        self.choice.store(Arc::new(choice));
        self.voices.store(Arc::new(voices));
    }

    /// Whether `generate_speech` is offered: a place to read aloud was chosen and can be used
    /// (here it may still be downloading, which the tool then says).
    pub fn offered(&self) -> bool {
        let choice = self.choice.load();
        match choice.mode {
            Mode::Off => false,
            Mode::Local => self.local.enabled(),
            Mode::Remote => choice.remote.is_some(),
        }
    }

    /// Whether the text is sent to another computer. A private run gets no `generate_speech` then.
    pub fn leaves_computer(&self) -> bool {
        self.choice.load().leaves_computer()
    }

    /// Whether what speaks is the model cedar installs, whose voices and languages are known.
    pub fn is_installed_model(&self) -> bool {
        self.choice.load().mode == Mode::Local && !self.local.custom()
    }

    /// The voice used when none is named.
    pub fn default_voice(&self) -> Option<String> {
        let voices = self.voices.load();
        let choice = self.choice.load();
        match (choice.mode, &choice.remote) {
            (Mode::Off, _) | (Mode::Remote, None) => None,
            (Mode::Local, _) if self.local.custom() => voices.local.clone(),
            (Mode::Local, _) => Some(voices.local.clone().unwrap_or_else(|| TTS_VOICE_NAMES[0].into())),
            (Mode::Remote, Some(remote)) => Some(voices.remote.clone().unwrap_or_else(|| {
                if is_elevenlabs(remote) { ELEVENLABS_VOICE } else { OPENAI_VOICE }.into()
            })),
        }
    }

    /// Reads a text aloud where the admin chose.
    pub async fn speak(&self, request: &Request) -> Result<Spoken> {
        let choice = self.choice();
        let voice = request.voice.clone().or_else(|| self.default_voice());
        let text = match self.is_installed_model() {
            true => spoken::write_out(&request.text, request.language.as_deref()),
            false => request.text.as_str().into(),
        };
        let pieces = speak::split(&text, speak::PIECE_CHARS);
        if pieces.is_empty() {
            bail!("there is nothing to read aloud");
        }
        let (sounds, made_by) = match choice.mode {
            Mode::Off => bail!("text to speech is turned off on this server"),
            Mode::Local => {
                if self.is_installed_model() {
                    check_known(voice.as_deref(), request.language.as_deref())?;
                }
                self.local.speak(&pieces, voice.as_deref(), request.language.as_deref()).await?
            }
            Mode::Remote => {
                let remote = choice.remote.as_ref().ok_or_else(|| anyhow!("no provider is set up for text to speech"))?;
                let voice = voice.unwrap_or_else(|| OPENAI_VOICE.into());
                let mut sounds = Vec::with_capacity(pieces.len());
                for piece in &pieces {
                    sounds.push(speak_remote(&self.http, remote, &voice, piece).await?);
                }
                (sounds, format!("{} at {}, voice {voice}", remote.model, remote.host()))
            }
        };
        let audio = speak::join(sounds).ok_or_else(|| anyhow!("the parts of the speech don't fit together"))?;
        Ok(Spoken { audio, made_by })
    }

    /// Reads the `index`th piece of an answer to a person, and says how many pieces it has. Whoever
    /// plays it asks for the next one while they listen, with the same text: nothing is kept here.
    pub async fn speak_piece(&self, request: &Request, index: usize) -> Result<(Audio, usize), Refusal> {
        if request.text.chars().count() > MAX_ANSWER_CHARS {
            return Err(Refusal::Request(format!("text is longer than {MAX_ANSWER_CHARS} characters")));
        }
        if request.voice.as_deref().is_some_and(|v| !valid_voice(v)) {
            return Err(Refusal::Request("voice is malformed".into()));
        }
        let mut pieces = speak::split(&request.text, ANSWER_PIECE_CHARS);
        let count = pieces.len();
        if index >= count {
            return Err(Refusal::Request("text has no such piece".into()));
        }
        if !self.offered() {
            return Err(Refusal::NotReady("text to speech is not turned on"));
        }
        if self.choice().mode == Mode::Local && self.local.installing() {
            return Err(Refusal::NotReady("the text-to-speech model is still being downloaded"));
        }
        // Told from the whole text: one piece may be only a name and a number.
        let language = request.language.clone().or_else(|| language::detect(&request.text).map(str::to_string));
        if self.is_installed_model() {
            check_known(request.voice.as_deref(), language.as_deref()).map_err(|e| Refusal::Request(e.to_string()))?;
        }
        let piece = Request { text: pieces.swap_remove(index), voice: request.voice.clone(), language };
        let spoken = self.speak(&piece).await.map_err(|e| Refusal::Failed(e.to_string()))?;
        Ok((spoken.audio, count))
    }

    /// Asks a provider for its models before it is saved, to learn whether it answers and takes
    /// the key (see [`crate::media::provider::check`]).
    pub async fn check_remote(&self, remote: &Remote) -> Result<(), String> {
        if !is_elevenlabs(remote) {
            return crate::media::provider::check(&self.http, remote).await;
        }
        let req = elevenlabs_auth(self.http.get(format!("{}/models", remote.base_url)), remote).timeout(Duration::from_secs(20));
        let resp = cedar_egress::send("Text-to-speech provider", req)
            .await
            .map_err(|e| format!("could not reach {}: {}", remote.host(), root_cause(&e)))?;
        let status = resp.status();
        if status.is_success() {
            return Ok(());
        }
        let body = resp.text().await.unwrap_or_default();
        // A key that may only speak can't list models. ElevenLabs says so with the same 401 as
        // for a wrong key, but it knows the key.
        if elevenlabs_says(&body, "missing_permissions") {
            return Ok(());
        }
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(format!("{} refused the API key ({status})", remote.host()));
        }
        Err(format!("{} answered {status}: {}", remote.host(), error_text(&body)))
    }
}

/// Refuses a voice or language the installed model doesn't have, naming those it has: spoken in
/// another voice or read by another language's rules, the file would be quietly wrong.
fn check_known(voice: Option<&str>, language: Option<&str>) -> Result<()> {
    if let Some(voice) = voice.filter(|v| !TTS_VOICE_NAMES.iter().any(|n| n.eq_ignore_ascii_case(v))) {
        bail!("there is no voice {voice:?}; use one of {}", TTS_VOICE_NAMES.join(", "));
    }
    if let Some(language) = language.filter(|l| !TTS_LANGUAGES.contains(l)) {
        bail!("the speech model on this computer doesn't speak {language:?}; it speaks {}", TTS_LANGUAGES.join(", "));
    }
    Ok(())
}

/// Whether a provider is ElevenLabs, which has an API of its own.
pub fn is_elevenlabs(remote: &Remote) -> bool {
    let host = remote.host();
    host == "elevenlabs.io" || host.ends_with(".elevenlabs.io")
}

fn elevenlabs_auth(req: reqwest::RequestBuilder, remote: &Remote) -> reqwest::RequestBuilder {
    match &remote.api_key {
        Some(key) => req.header("xi-api-key", key),
        None => req,
    }
}

fn elevenlabs_says(body: &str, status: &str) -> bool {
    serde_json::from_str::<Value>(body).is_ok_and(|v| v["detail"]["status"] == status)
}

/// What a provider said went wrong; ElevenLabs puts it in `{"detail": {"message"}}`.
fn refusal_text(body: &str) -> String {
    let detail = serde_json::from_str::<Value>(body).ok().and_then(|v| v["detail"]["message"].as_str().map(str::to_string));
    match detail {
        Some(text) => text.chars().take(300).collect(),
        None => error_text(body),
    }
}

/// Where a piece of text is sent and as what. ElevenLabs takes the voice in the address; everyone
/// else is asked the way OpenAI documents, and for WAV, which is what cedar reads.
pub fn remote_request(remote: &Remote, voice: &str, text: &str) -> Result<(reqwest::Url, Value)> {
    let mut url = reqwest::Url::parse(&remote.base_url).context("the provider's address is not a URL")?;
    let elevenlabs = is_elevenlabs(remote);
    {
        let mut path = url.path_segments_mut().map_err(|_| anyhow!("the provider's address is not a URL"))?;
        path.pop_if_empty();
        if elevenlabs {
            // A segment of its own: whatever a voice is called, it can't lead elsewhere.
            path.extend(["text-to-speech", voice]);
        } else {
            path.extend(["audio", "speech"]);
        }
    }
    if elevenlabs {
        url.query_pairs_mut().append_pair("output_format", &format!("pcm_{ELEVENLABS_RATE}"));
        return Ok((url, json!({ "text": text, "model_id": remote.model })));
    }
    Ok((url, json!({ "model": remote.model, "input": text, "voice": voice, "response_format": "wav" })))
}

/// The sound of a provider's answer.
fn remote_sound(remote: &Remote, bytes: &[u8]) -> Result<Audio> {
    if is_elevenlabs(remote) {
        if bytes.len() < 2 || bytes.starts_with(b"{") {
            bail!("answered without sound");
        }
        let samples = bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        return Ok(Audio { sample_rate: ELEVENLABS_RATE, samples });
    }
    wav::parse_within(bytes, speak::MAX_PIECE_SECONDS).map_err(|e| anyhow!("answered with something other than speech: {e}"))
}

async fn speak_remote(http: &reqwest::Client, remote: &Remote, voice: &str, text: &str) -> Result<Audio> {
    let host = remote.host();
    let (url, body) = remote_request(remote, voice, text)?;
    let req = http.post(url).timeout(REMOTE_TIMEOUT).json(&body);
    let req = match &remote.api_key {
        _ if is_elevenlabs(remote) => elevenlabs_auth(req, remote),
        Some(key) => req.bearer_auth(key),
        None => req,
    };
    let resp = cedar_egress::send("Text-to-speech provider", req)
        .await
        .map_err(|e| anyhow!("could not reach {host}: {}", root_cause(&e)))?;
    let status = resp.status();
    let too_large = || anyhow!("{host} answered with more than {} MB", MAX_SOUND_BYTES >> 20);
    if resp.content_length().is_some_and(|n| n > MAX_SOUND_BYTES as u64) {
        return Err(too_large());
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| anyhow!("{host} did not finish its answer: {}", root_cause(&e)))?;
    if !status.is_success() {
        bail!("{host} refused to read the text aloud ({status}): {}", refusal_text(&String::from_utf8_lossy(&bytes)));
    }
    if bytes.len() > MAX_SOUND_BYTES {
        return Err(too_large());
    }
    remote_sound(remote, &bytes).map_err(|e| anyhow!("{host} {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(base_url: &str, model: &str) -> Remote {
        Remote { base_url: base_url.into(), model: model.into(), api_key: None }
    }

    #[test]
    fn the_request_a_provider_gets() {
        let (url, body) = remote_request(&remote("https://api.openai.com/v1", "gpt-4o-mini-tts"), "alloy", "Hello.").unwrap();
        assert_eq!(url.as_str(), "https://api.openai.com/v1/audio/speech");
        assert_eq!(body, json!({ "model": "gpt-4o-mini-tts", "input": "Hello.", "voice": "alloy", "response_format": "wav" }));

        let eleven = remote("https://api.elevenlabs.io/v1", "eleven_flash_v2_5");
        let (url, body) = remote_request(&eleven, "JBFqnCBsd6RMkjVDRZzb", "Hello.").unwrap();
        assert_eq!(url.as_str(), "https://api.elevenlabs.io/v1/text-to-speech/JBFqnCBsd6RMkjVDRZzb?output_format=pcm_24000");
        assert_eq!(body, json!({ "text": "Hello.", "model_id": "eleven_flash_v2_5" }));
        // A voice's name stays one part of the address.
        let (url, _) = remote_request(&eleven, "../user?x=1", "Hello.").unwrap();
        assert_eq!(url.as_str(), "https://api.elevenlabs.io/v1/text-to-speech/..%2Fuser%3Fx=1?output_format=pcm_24000");
        // A name that only ends like ElevenLabs' is someone else's.
        assert!(!is_elevenlabs(&remote("https://notelevenlabs.io/v1", "m")));
        assert!(is_elevenlabs(&remote("https://api.eu.residency.elevenlabs.io/v1", "m")));
    }

    #[test]
    fn what_a_provider_answers() {
        let sound = Audio { sample_rate: 24_000, samples: vec![1, -2, 3] };
        let openai = remote("https://api.openai.com/v1", "m");
        assert_eq!(remote_sound(&openai, &wav::encode(&sound)).unwrap(), sound);
        assert!(remote_sound(&openai, b"ID3 an mp3").unwrap_err().to_string().contains("not a WAV"));
        let eleven = remote("https://api.elevenlabs.io/v1", "m");
        assert_eq!(remote_sound(&eleven, &[1, 0, 0xFE, 0xFF, 3, 0]).unwrap(), sound);
        assert!(remote_sound(&eleven, b"").is_err());
        assert!(remote_sound(&eleven, br#"{"detail": "x"}"#).is_err());

        let refused = r#"{"detail":{"type":"authentication_error","status":"missing_permissions","message":"missing the permission models_read"}}"#;
        assert!(elevenlabs_says(refused, "missing_permissions"));
        assert!(!elevenlabs_says(r#"{"detail":{"status":"invalid_api_key"}}"#, "missing_permissions"));
        assert_eq!(refusal_text(refused), "missing the permission models_read");
        assert_eq!(refusal_text(r#"{"error":{"message":"no credit"}}"#), "no credit");
    }

    #[test]
    fn voices_and_languages() {
        assert!(check_known(Some("f3"), Some("de")).is_ok());
        assert!(check_known(None, None).is_ok());
        assert!(check_known(Some("nova"), None).unwrap_err().to_string().contains("F1, F2"));
        assert!(check_known(None, Some("zh")).unwrap_err().to_string().contains("doesn't speak"));
        assert!(valid_voice("af_bella") && valid_voice("Rachel (calm)"));
        assert!(!valid_voice("") && !valid_voice("--output") && !valid_voice("a\nb") && !valid_voice(&"x".repeat(101)));
    }
}
