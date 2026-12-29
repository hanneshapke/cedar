//! Integrations an admin can set up through the API instead of the environment: the model
//! registry (the models runs can use, each with its server and API key), the engines of
//! `web_search` (a SearXNG instance, a Linkup key, a Brave Search key) and which one it uses, a
//! Best Buy key, a SerpApi key, a Slack bot token, a Google OAuth client and, through it, a Google
//! account ("Connect Google"). Credentials are kept encrypted (see [`crate::secrets`]).
//! Saving or removing a key rebuilds the tool set, and a change to the registry rebuilds the
//! model clients, so the next run (or the next model call of one already going) sees the change
//! without a restart. Runs already going keep the tools they started with.
//!
//! Personal tools get their secrets here too, one per variable their manifest declares.
//!
//! Whose Google account a run acts for depends on whose run it is. A key's runs use the server's
//! account, the one an admin connects (or the environment names). A user a service key acts for
//! (`X-Cedar-User`) never does: they connect an account of their own through the same client
//! (`/v1/google`), and until they have, their runs have no Google tools at all.
//!
//! A Slack account connected through `/v1/slack` belongs to whoever connected it, a user or a key:
//! the server has none of its own (see [`slack_accounts`]).
//!
//! The environment wins for the SearXNG address, the Linkup, Brave, Best Buy and SerpApi keys, the
//! Slack token, the Google client and the Google account: what is set there is reported as such and
//! can't be changed here. Models are only ever registered here, and the engine of `web_search`
//! only ever chosen here.

use crate::api::MAX_MODEL_LEN;
use crate::config::{
    Config, GoogleClientConfig, SlackClientConfig, LEGACY_DEFAULT_LLM_BASE_URL, LEGACY_DEFAULT_MODEL,
};
use crate::error::AppError;
use crate::llm::{accepts_images, detect_context_window, list_models, ChatCompletionsClient, ImageProbe, LlmClient, LlmRouter};
use crate::mcp::http_client;
use crate::media::images;
use crate::media::provider::{Choice, Mode, Remote};
use crate::media::speech;
use crate::media::tts;
use crate::media::Media;
use crate::models::{ModelEntry, Price};
use crate::secrets::{self, SecretStore};
use crate::store::Store;
use crate::tools::custom::SavedSecrets;
use crate::auth::Owner;
use crate::tools::{check_engine, AccountTools, BestBuy, BraveSearch, EngineId, GoogleAccount, GoogleSignIn, Linkup, Overrides, SearchFlights, Searxng, SlackApi, Tool, ToolSet};
use anyhow::{anyhow, Context, Result};
use arc_swap::{ArcSwap, ArcSwapOption};
use base64::Engine;
use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::OsRng;
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long a "Connect Google" link stays usable.
const OAUTH_STATE_TTL: Duration = Duration::from_secs(600);
/// At most this many "Connect Google" attempts are pending at once.
const MAX_PENDING_STATES: usize = 20;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// A server's `/metrics` is read while Settings is open, so it gets little time.
const STATS_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_SECRET_LEN: usize = 500;
const MAX_MODEL_ID_LEN: usize = 64;
const MAX_LABEL_LEN: usize = 100;
const MAX_REASONING_LEVELS: usize = 16;
const MAX_REASONING_LEVEL_LEN: usize = 32;
/// The id the single model server saved by earlier versions becomes.
const LEGACY_MODEL_ID: &str = "default";
/// The address of the SearXNG instance an admin saved. It is no secret, so it is kept with the
/// server's settings, which needs no `CEDAR_SECRET_KEY`.
const SEARXNG_SETTING: &str = "searxng_url";
/// The engine an admin chose for `web_search`.
const SEARCH_ENGINE_SETTING: &str = "web_search_engine";

#[path = "integrations_mcp.rs"]
mod mcp_admin;
pub use mcp_admin::{ApproveTool, ProbeServer, PutServer, ReviewTool};
#[path = "integrations_slack.rs"]
mod slack_accounts;
#[path = "integrations_google.rs"]
mod google_accounts;
pub use google_accounts::AddGoogleAccount;

pub struct Integrations {
    /// The MCP servers an admin added (see [`crate::mcp::registry`]).
    mcp: Arc<crate::mcp::McpRegistry>,
    cfg: Arc<Config>,
    store: Store,
    secrets: Option<SecretStore>,
    tools: Arc<ArcSwap<ToolSet>>,
    /// The same without the server's Google account: what a user's set starts from.
    shared: ArcSwap<ToolSet>,
    /// Each user's tool set as last put together (theirs alone when they have no account), and
    /// the count of rebuilds it belongs to. Emptied when anything it was made from changes.
    accounts: Mutex<(u64, HashMap<String, Arc<ToolSet>>)>,
    /// The Google OAuth client in use: the environment's, else the saved one, else none. Kept
    /// here so "Connect Google" and the tool catalog agree with the tools.
    google_client: ArcSwapOption<GoogleClientConfig>,
    http: reqwest::Client,
    /// "Connect Google" attempts in flight, by their state.
    pending: Mutex<HashMap<String, PendingSignIn>>,
    /// Sign-ins to MCP servers in flight, by their state (which names the server).
    mcp_sign_ins: Mutex<HashMap<String, (Instant, crate::mcp::oauth::Pending)>>,
    /// The Slack app in use for people's own accounts: the environment's, else the saved one.
    slack_client: ArcSwapOption<SlackClientConfig>,
    /// Sign-ins to someone's own Slack account in flight, by their state.
    slack_sign_ins: Mutex<HashMap<String, slack_accounts::PendingAccount>>,
    /// Serializes changes, so two admins can't interleave a save and a rebuild.
    changing: tokio::sync::Mutex<()>,
    /// The model clients, when this server drives them (see [`Self::attach_router`]).
    router: OnceLock<Arc<LlmRouter>>,
    /// The registry as last loaded, in picker order. Kept here so every run creation reads it
    /// without a query.
    models: ArcSwap<Vec<ModelEntry>>,
    /// Speech to text, text to speech and image generation: what is turned on, and what runs it.
    media: Media,
}

/// A "Connect Google" in flight.
struct PendingSignIn {
    redirect_uri: String,
    at: Instant,
    /// The user whose account it becomes; the server's without one.
    user: Option<String>,
    /// The account it becomes besides the main one.
    more: Option<google_accounts::More>,
}

/// What an admin sends to register or change a model (`PUT /v1/admin/models/{id}`).
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSpec {
    /// What the pickers show. Absent: the existing label, else the model name.
    pub label: Option<String>,
    pub base_url: String,
    /// The model's name on the server.
    pub model: String,
    /// Absent keeps the saved key; empty removes it.
    pub api_key: Option<String>,
    /// The `reasoning_effort` values the model accepts. Absent keeps the saved ones (none for a
    /// new entry).
    pub reasoning_levels: Option<Vec<String>>,
    /// The level a run gets when it names none; empty for none. Absent keeps the saved one.
    pub default_reasoning: Option<String>,
    /// The model accepts images with a prompt. Absent keeps the saved value (`false`
    /// for a new entry).
    pub multimodal: Option<bool>,
    /// The model accepts a video with a prompt (a `video_url` content part). Absent keeps the
    /// saved value (`false` for a new entry).
    #[serde(default)]
    pub video: Option<bool>,
    /// With `multimodal` absent: find out by asking the model with a small image, once. A saved
    /// entry with the same model and address keeps its value and is not asked again.
    #[serde(default)]
    pub detect_images: Option<bool>,
    /// With `detect_images`: what a list of known models says about this one. It is taken in
    /// place of asking the model, and likewise only for a new entry or a changed model.
    #[serde(default)]
    pub images_hint: Option<bool>,
    /// The most tokens one reply may take, a reasoning model's thinking included (1 to
    /// 1000000). Absent keeps the saved value (16384 for a new entry).
    pub max_tokens: Option<u32>,
    /// The model's context window in tokens, prompt and reply together (2048 to 10000000), as
    /// its server is set up. Absent keeps the saved value, or for a new entry or a changed model
    /// or address asks the server; `null` asks the server again (and leaves it unknown if the
    /// server doesn't say).
    #[serde(default, deserialize_with = "present")]
    pub context_window: Option<Option<u32>>,
    /// Make this the model runs get when they name none. Absent keeps it as it is.
    pub is_default: Option<bool>,
    /// What its tokens cost, for the cost shown with a run's usage. Absent keeps the saved price;
    /// `null` removes it.
    #[serde(default, deserialize_with = "present")]
    pub price: Option<Option<Price>>,
}

/// What an admin sends to choose where recordings are written down (`PUT /v1/admin/speech`):
/// `mode` with the provider's fields, as for pictures, or, as clients before providers send it,
/// `enabled` alone, which means this computer or off.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeechSpec {
    pub mode: Option<Mode>,
    pub enabled: Option<bool>,
    /// The provider's API: `https://api.groq.com/openai/v1`. Absent keeps the saved one.
    pub base_url: Option<String>,
    /// The speech model's name at the provider. Absent keeps the saved one.
    pub model: Option<String>,
    /// Absent keeps the saved key while the provider's host stays the same; empty removes it.
    pub api_key: Option<String>,
}

/// What an admin sends to choose where pictures are made (`PUT /v1/admin/images`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImagesSpec {
    /// `off`, `local` (on this computer) or `remote` (a provider).
    pub mode: Mode,
    /// The provider's API, like a model server's: `https://api.together.ai/v1`. Absent keeps
    /// the saved one.
    pub base_url: Option<String>,
    /// The image model's name at the provider. Absent keeps the saved one.
    pub model: Option<String>,
    /// Absent keeps the saved key while the provider's host stays the same; empty removes it.
    pub api_key: Option<String>,
}

/// What an admin sends to choose where text is read aloud (`PUT /v1/admin/tts`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TtsSpec {
    /// `off`, `local` (on this computer) or `remote` (a provider).
    pub mode: Mode,
    /// The voice used when the agent names none, by the name the chosen place has for it (at
    /// ElevenLabs, a voice's ID). Absent keeps the saved one, while the provider's host stays the
    /// same; empty goes back to the place's own first one.
    pub voice: Option<String>,
    /// The provider's API: `https://api.elevenlabs.io/v1`. Absent keeps the saved one.
    pub base_url: Option<String>,
    /// The speech model's name at the provider. Absent keeps the saved one.
    pub model: Option<String>,
    /// Absent keeps the saved key while the provider's host stays the same; empty removes it.
    pub api_key: Option<String>,
}

/// What an admin sends to see which models a server lists before registering one
/// (`POST /v1/admin/server-models`).
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerModelsQuery {
    pub base_url: String,
    /// The key to list with. Absent or empty: the saved key of the registered model `id`, if any.
    pub api_key: Option<String>,
    /// A registered model whose saved key is used when no `api_key` is given.
    pub id: Option<String>,
}

/// Tells an explicit `null` (`Some(None)`) apart from an absent field (`None`, via `default`).
pub(crate) fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Deserialize)]
struct TokenResponse {
    refresh_token: Option<String>,
    id_token: Option<String>,
    scope: Option<String>,
}

impl Integrations {
    /// Starts with the tools the environment configures; [`Self::reload`] adds saved credentials.
    pub fn new(cfg: Arc<Config>, store: Store) -> Result<Self> {
        let media = Media::open(&cfg)?;
        let overrides = Overrides { media: Some(media.clone()), ..Overrides::default() };
        let (shared, account) = ToolSet::build_parts(&cfg, &overrides)?;
        let tools = match &account {
            Some(account) => shared.with_account(account),
            None => shared.with_account(&AccountTools::none()),
        };
        Ok(Self {
            mcp: Arc::new(crate::mcp::McpRegistry::new(cfg.clone())),
            media,
            shared: ArcSwap::from_pointee(shared),
            accounts: Mutex::default(),
            secrets: cfg
                .secret_key
                .as_ref()
                .map(|k| SecretStore::new(store.clone(), k)),
            store,
            google_client: ArcSwapOption::from(cfg.google_oauth.clone().map(Arc::new)),
            tools: Arc::new(ArcSwap::from_pointee(tools)),
            http: http_client()?,
            pending: Mutex::default(),
            mcp_sign_ins: Mutex::default(),
            slack_client: ArcSwapOption::from(cfg.slack_mcp.client.clone().map(Arc::new)),
            slack_sign_ins: Mutex::default(),
            cfg,
            changing: tokio::sync::Mutex::default(),
            router: OnceLock::new(),
            models: ArcSwap::from_pointee(vec![]),
        })
    }

    /// The registered models, in picker order, as last loaded.
    pub fn models(&self) -> Arc<Vec<ModelEntry>> {
        self.models.load_full()
    }

    /// The model a run gets when it doesn't name one, if any is registered.
    pub fn default_entry(&self) -> Option<ModelEntry> {
        self.models.load().iter().find(|m| m.is_default).cloned()
    }

    /// The server's speech and image models (see [`crate::media`]).
    pub fn media(&self) -> &Media {
        &self.media
    }

    /// Choose where recordings are written down: nowhere, on this computer (what is missing is
    /// then downloaded in the background), or by a provider, whose address and key are checked
    /// first by asking it for its models. The microphone and `transcribe_audio` are offered or
    /// withdrawn with it.
    pub async fn set_speech(&self, spec: SpeechSpec) -> Result<(), AppError> {
        let mode = match (spec.mode, spec.enabled) {
            (Some(mode), None) => mode,
            (None, Some(true)) => Mode::Local,
            (None, Some(false)) => Mode::Off,
            _ => return Err(AppError::BadRequest("send mode (off, local or remote) or enabled, not both".into())),
        };
        let _guard = self.changing.lock().await;
        let speech = &self.media.speech;
        let saved = speech.choice();
        let (remote, key_change) = provider_from(
            &saved,
            spec.base_url.as_deref(),
            spec.model.as_deref(),
            spec.api_key.as_deref(),
            "the speech model's name at the provider",
        )?;
        match mode {
            Mode::Off => {}
            Mode::Local => {
                if !speech.local.available() {
                    return Err(AppError::Conflict(
                        "Cedar has no speech program for this kind of computer (VOICE_COMMAND can name one); choose a provider instead".into(),
                    ));
                }
            }
            Mode::Remote => {
                let Some(remote) = &remote else {
                    return Err(AppError::BadRequest(
                        "a provider needs base_url and model (and api_key, where it asks for one)".into(),
                    ));
                };
                if saved.remote.as_ref() != Some(remote) || saved.mode != Mode::Remote {
                    speech.check_remote(remote).await.map_err(AppError::BadRequest)?;
                }
            }
        }
        self.save_provider_choice(speech::SETTING, secrets::SPEECH_API_KEY, mode, &remote, key_change).await?;
        // An admin asking for the model here tries a download again that failed before.
        if mode == Mode::Local || speech.local.wanted() {
            speech
                .local
                .set_enabled(mode == Mode::Local)
                .await
                .map_err(|e| AppError::Internal(anyhow!("saving the speech setting: {e}")))?;
        }
        self.reload().await?;
        tracing::info!(mode = ?mode, host = %remote.as_ref().map(Remote::host).unwrap_or_default(), "speech to text was set");
        Ok(())
    }

    /// Delete the speech model that was downloaded for this computer; writing recordings down
    /// here is then off (a provider, if chosen, stays).
    pub async fn remove_speech(&self) -> Result<(), AppError> {
        let _guard = self.changing.lock().await;
        let speech = &self.media.speech;
        let saved = speech.choice();
        if saved.mode == Mode::Local {
            self.save_provider_choice(speech::SETTING, secrets::SPEECH_API_KEY, Mode::Off, &saved.remote, None).await?;
        }
        speech
            .local
            .remove()
            .await
            .map_err(|e| AppError::Internal(anyhow!("removing speech to text: {e}")))?;
        self.reload().await?;
        Ok(())
    }

    /// Speech to text as the clients show it (see [`crate::media::speech::Speech::status`]).
    pub fn speech_status(&self) -> Value {
        self.media.speech.status(self.secrets.is_some())
    }

    /// A media model's choice as saved: the mode and the provider from the settings, the
    /// provider's key from the secrets (only while it belongs to that provider's host). `None`
    /// when nothing is saved; what can't be read is logged and counts as off.
    async fn saved_provider_choice(&self, setting: &str, secret: &str) -> Option<Choice> {
        let saved = match self.store.setting(setting).await {
            Ok(Some(saved)) => saved,
            Ok(None) => return None,
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), setting, "ignoring a saved media setting");
                return Some(Choice::default());
            }
        };
        let text = |name: &str| saved[name].as_str().map(str::to_string).filter(|s| !s.is_empty());
        let mut remote = match (text("base_url"), text("model")) {
            (Some(base_url), Some(model)) => Some(Remote { base_url, model, api_key: None }),
            _ => None,
        };
        if let (Some(remote), Some(secrets)) = (&mut remote, &self.secrets) {
            let host = remote.host();
            let for_host = secrets
                .meta(secret)
                .await
                .ok()
                .flatten()
                .is_some_and(|meta| meta["host"] == json!(host));
            if for_host {
                match secrets.get(secret).await {
                    Ok(key) => remote.api_key = key,
                    Err(e) => tracing::warn!(error = %format!("{e:#}"), secret, "ignoring a saved provider key"),
                }
            }
        }
        let mode = serde_json::from_value(saved["mode"].clone()).unwrap_or(Mode::Off);
        // A provider that is gone from the settings can't be the choice.
        let mode = if mode == Mode::Remote && remote.is_none() { Mode::Off } else { mode };
        Some(Choice { mode, remote })
    }

    /// Saves a media model's choice, and the provider's key as `key_change` says: a new key,
    /// `Some(None)` to delete it, `None` to keep what is saved.
    async fn save_provider_choice(
        &self,
        setting: &str,
        secret: &str,
        mode: Mode,
        remote: &Option<Remote>,
        key_change: Option<Option<String>>,
    ) -> Result<(), AppError> {
        if let Some(Some(_)) = &key_change {
            // Refused before anything is saved, so the address and the key never part.
            self.writable(false)?;
        }
        let value = json!({
            "mode": mode,
            "base_url": remote.as_ref().map(|r| r.base_url.clone()),
            "model": remote.as_ref().map(|r| r.model.clone()),
        });
        self.store.set_setting(setting, Some(&value)).await?;
        match (key_change, &self.secrets) {
            (Some(Some(key)), Some(secrets)) => {
                let host = remote.as_ref().map(Remote::host).unwrap_or_default();
                secrets
                    .put(secret, &key, &json!({ "host": host, "last4": secrets::last4(&key) }))
                    .await?;
            }
            (Some(None), Some(secrets)) => {
                secrets.delete(secret).await?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Image generation as the clients' settings pages show it. Never includes the key.
    pub fn images_status(&self) -> Value {
        let choice = self.media.images.choice();
        let remote = choice.remote.as_ref().map(|r| {
            json!({ "base_url": r.base_url, "model": r.model, "host": r.host(),
                    "key_saved": r.api_key.is_some(), "leaves_computer": !r.is_loopback() })
        });
        json!({
            "mode": choice.mode,
            // Whether the agent may make pictures at all (`IMAGE_GENERATION`).
            "tool": self.cfg.image_generation,
            // Whether a provider's key can be saved (`CEDAR_SECRET_KEY`).
            "storage": self.secrets.is_some(),
            "remote": remote,
            "local": self.media.images.local.status(),
            "private_runs": !self.media.images.leaves_computer(),
        })
    }

    /// Choose where pictures are made: nowhere, on this computer, or by a provider, whose
    /// address and key are checked first by asking it for its models. `generate_image` is
    /// offered or withdrawn with it.
    pub async fn set_images(&self, spec: ImagesSpec) -> Result<(), AppError> {
        if !self.cfg.image_generation {
            return Err(AppError::Conflict(
                "image generation is turned off in the server's environment (IMAGE_GENERATION=off)".into(),
            ));
        }
        let _guard = self.changing.lock().await;
        let saved = self.media.images.choice();
        let (remote, key_change) = provider_from(
            &saved,
            spec.base_url.as_deref(),
            spec.model.as_deref(),
            spec.api_key.as_deref(),
            "the image model's name at the provider",
        )?;
        match spec.mode {
            Mode::Off => {}
            Mode::Local => {
                if !self.media.images.local.supported() {
                    return Err(AppError::Conflict(self.media.images.local.unsupported_reason()));
                }
            }
            Mode::Remote => {
                let Some(remote) = &remote else {
                    return Err(AppError::BadRequest(
                        "a provider needs base_url and model (and api_key, where it asks for one)".into(),
                    ));
                };
                if saved.remote.as_ref() != Some(remote) || saved.mode != Mode::Remote {
                    self.media.images.check_remote(remote).await.map_err(AppError::BadRequest)?;
                }
            }
        }
        self.save_provider_choice(images::SETTING, secrets::IMAGE_API_KEY, spec.mode, &remote, key_change).await?;
        // An admin asking for the model here tries a download again that failed before.
        self.media.images.local.set_enabled(spec.mode == Mode::Local, true);
        self.reload().await?;
        tracing::info!(mode = ?spec.mode, host = %remote.as_ref().map(Remote::host).unwrap_or_default(), "image generation was set");
        Ok(())
    }

    /// Delete the image model that was downloaded for this computer; making pictures here is
    /// then off.
    pub async fn remove_local_images(&self) -> Result<(), AppError> {
        let _guard = self.changing.lock().await;
        let saved = self.media.images.choice();
        if saved.mode == Mode::Local {
            self.save_provider_choice(images::SETTING, secrets::IMAGE_API_KEY, Mode::Off, &saved.remote, None).await?;
        }
        self.media
            .images
            .local
            .remove()
            .await
            .map_err(|e| AppError::Internal(anyhow!("removing the image model: {e}")))?;
        self.reload().await?;
        Ok(())
    }

    /// Text to speech as the clients' settings pages show it. Never includes the key.
    pub fn tts_status(&self) -> Value {
        let tts = &self.media.tts;
        let choice = tts.choice();
        let voices = tts.voices();
        let remote = choice.remote.as_ref().map(|r| {
            json!({ "base_url": r.base_url, "model": r.model, "host": r.host(), "voice": voices.remote,
                    "key_saved": r.api_key.is_some(), "leaves_computer": !r.is_loopback() })
        });
        let mut local = tts.local.status();
        local["voice"] = json!(voices.local);
        json!({
            "mode": choice.mode,
            // Whether the agent may read text aloud at all (`SPEECH_GENERATION`).
            "tool": self.cfg.speech_generation,
            // Whether a provider's key can be saved (`CEDAR_SECRET_KEY`).
            "storage": self.secrets.is_some(),
            "remote": remote,
            "local": local,
            // The voice that speaks when the agent names none.
            "voice": tts.default_voice(),
            "private_runs": !tts.leaves_computer(),
        })
    }

    /// Choose where text is read aloud, and in which voice: nowhere, on this computer, or by a
    /// provider, whose address and key are checked first by asking it for its models.
    /// `generate_speech` is offered or withdrawn with it.
    pub async fn set_tts(&self, spec: TtsSpec) -> Result<(), AppError> {
        if !self.cfg.speech_generation {
            return Err(AppError::Conflict(
                "text to speech is turned off in the server's environment (SPEECH_GENERATION=off)".into(),
            ));
        }
        let _guard = self.changing.lock().await;
        let tts = &self.media.tts;
        let saved = tts.choice();
        let (remote, key_change) = provider_from(
            &saved,
            spec.base_url.as_deref(),
            spec.model.as_deref(),
            spec.api_key.as_deref(),
            "the speech model's name at the provider",
        )?;
        let mut voices = (*tts.voices()).clone();
        if saved.remote.as_ref().map(Remote::host) != remote.as_ref().map(Remote::host) {
            // Another provider doesn't know the last one's voices.
            voices.remote = None;
        }
        if let Some(voice) = spec.voice.as_deref().map(str::trim) {
            let voice = (!voice.is_empty()).then(|| voice.to_string());
            if voice.as_deref().is_some_and(|v| !tts::valid_voice(v)) {
                return Err(AppError::BadRequest("voice is malformed".into()));
            }
            match spec.mode {
                Mode::Off => return Err(AppError::BadRequest("a voice is chosen together with mode local or remote".into())),
                Mode::Local => {
                    let names = cedar_voice::release::TTS_VOICE_NAMES;
                    if let Some(v) = voice.as_deref().filter(|v| !tts.local.custom() && !names.contains(v)) {
                        return Err(AppError::BadRequest(format!("there is no voice {v:?}; use one of {}", names.join(", "))));
                    }
                    voices.local = voice;
                }
                Mode::Remote => voices.remote = voice,
            }
        }
        match spec.mode {
            Mode::Off => {}
            Mode::Local => {
                if !tts.local.supported() {
                    return Err(AppError::Conflict(tts.local.unsupported_reason()));
                }
            }
            Mode::Remote => {
                let Some(remote) = &remote else {
                    return Err(AppError::BadRequest(
                        "a provider needs base_url and model (and api_key, where it asks for one)".into(),
                    ));
                };
                if saved.remote.as_ref() != Some(remote) || saved.mode != Mode::Remote {
                    tts.check_remote(remote).await.map_err(AppError::BadRequest)?;
                }
            }
        }
        self.save_provider_choice(tts::SETTING, secrets::TTS_API_KEY, spec.mode, &remote, key_change).await?;
        self.store.set_setting(tts::VOICES_SETTING, Some(&json!(voices))).await?;
        // An admin asking for the model here tries a download again that failed before.
        tts.local.set_enabled(spec.mode == Mode::Local, true);
        self.reload().await?;
        tracing::info!(mode = ?spec.mode, host = %remote.as_ref().map(Remote::host).unwrap_or_default(), "text to speech was set");
        Ok(())
    }

    /// Delete the text-to-speech model that was downloaded for this computer; reading aloud here
    /// is then off (a provider, if chosen, stays).
    pub async fn remove_local_tts(&self) -> Result<(), AppError> {
        let _guard = self.changing.lock().await;
        let tts = &self.media.tts;
        let saved = tts.choice();
        if saved.mode == Mode::Local {
            self.save_provider_choice(tts::SETTING, secrets::TTS_API_KEY, Mode::Off, &saved.remote, None).await?;
        }
        tts.local
            .remove()
            .await
            .map_err(|e| AppError::Internal(anyhow!("removing the text-to-speech model: {e}")))?;
        self.reload().await?;
        Ok(())
    }

    /// The current tool set, shared with the agent.
    pub fn tools(&self) -> Arc<ArcSwap<ToolSet>> {
        self.tools.clone()
    }

    /// Rebuild the tools from the environment plus the saved credentials. A credential that can't
    /// be decrypted is logged and left out rather than keeping cedar from starting.
    pub async fn reload(&self) -> Result<()> {
        self.apply_models().await?;
        let images = self.saved_provider_choice(images::SETTING, secrets::IMAGE_API_KEY).await.unwrap_or_default();
        // The model for this computer is on while it is the choice; what it lacks is downloaded.
        self.media.images.local.set_enabled(images.mode == Mode::Local, false);
        self.media.images.set_choice(images);
        let tts = self.saved_provider_choice(tts::SETTING, secrets::TTS_API_KEY).await.unwrap_or_default();
        let voices = match self.store.setting(tts::VOICES_SETTING).await {
            Ok(saved) => saved.and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default(),
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "ignoring the saved voices");
                tts::Voices::default()
            }
        };
        self.media.tts.local.set_enabled(tts.mode == Mode::Local, false);
        self.media.tts.set_choice(tts, voices);
        // Speech to text from before providers is on this computer when `state.json` says so.
        let speech = &self.media.speech;
        let local = speech.local.wanted();
        let voice = self
            .saved_provider_choice(speech::SETTING, secrets::SPEECH_API_KEY)
            .await
            .unwrap_or(Choice { mode: if local { Mode::Local } else { Mode::Off }, remote: None });
        // Servers sharing VOICE_DIR share `state.json`: the model here follows this one's choice.
        if (voice.mode == Mode::Local) != local {
            if let Err(e) = speech.local.set_enabled(voice.mode == Mode::Local).await {
                tracing::warn!(error = %e, "saving the speech setting");
            }
        }
        speech.set_choice(voice);
        let mut overrides = Overrides { media: Some(self.media.clone()), ..Overrides::default() };
        match self.saved_searxng_url().await {
            Ok(url) => overrides.searxng_url = url,
            Err(e) => tracing::warn!(error = %format!("{e:#}"), "ignoring the saved SearXNG address"),
        }
        match self.store.setting(SEARCH_ENGINE_SETTING).await {
            Ok(saved) => overrides.search_engine = saved.and_then(|v| serde_json::from_value(v).ok()),
            Err(e) => tracing::warn!(error = %format!("{e:#}"), "ignoring the search engine chosen"),
        }
        if let Some(secrets) = &self.secrets {
            for (name, slot) in [
                (secrets::LINKUP_API_KEY, &mut overrides.linkup_api_key),
                (secrets::BRAVE_API_KEY, &mut overrides.brave_api_key),
                (secrets::BESTBUY_API_KEY, &mut overrides.bestbuy_api_key),
                (secrets::SERPAPI_API_KEY, &mut overrides.serpapi_api_key),
                (secrets::SLACK_BOT_TOKEN, &mut overrides.slack_bot_token),
                (
                    secrets::GOOGLE_REFRESH_TOKEN,
                    &mut overrides.google_refresh_token,
                ),
            ] {
                match secrets.get(name).await {
                    Ok(v) => *slot = v,
                    Err(e) => {
                        tracing::warn!(error = %format!("{e:#}"), "ignoring a saved integration")
                    }
                }
            }
            overrides.google_address = secrets.meta(secrets::GOOGLE_REFRESH_TOKEN).await?.and_then(|m| m["account"].as_str().map(String::from));
            overrides.tool_secrets = self.saved_tool_secrets(secrets).await?;
            if self.cfg.google_oauth.is_none() {
                overrides.google_client = self.saved_google_client(secrets).await;
            }
        }
        let client = self
            .cfg
            .google_oauth
            .clone()
            .or_else(|| overrides.google_client.clone());
        overrides.google_accounts = self.more_google_sign_ins(None, client.as_ref()).await?;
        let (shared, account) = ToolSet::build_parts(&self.cfg, &overrides)?;
        let tools = match &account {
            Some(account) => shared.with_account(account),
            None => shared.with_account(&AccountTools::none()),
        };
        self.tools.store(Arc::new(tools));
        self.shared.store(Arc::new(shared));
        self.google_client.store(client.map(Arc::new));
        self.slack_client.store(self.slack_client_now().await.map(Arc::new));
        self.forget_account_tools(None);
        self.save_file_servers().await?;
        if let Err(e) = self.mcp.sync(&self.store, self.secrets.as_ref()).await {
            tracing::warn!(error = %format!("{e:#}"), "loading the MCP servers");
        }
        Ok(())
    }

    /// Drop the tool sets put together for their accounts: `user`'s, or everyone's after a rebuild.
    fn forget_account_tools(&self, user: Option<&str>) {
        let mut accounts = self.accounts.lock().unwrap();
        accounts.0 += 1;
        match user {
            Some(user) => {
                accounts.1.remove(user);
            }
            None => accounts.1.clear(),
        }
    }

    /// The tools `owner`'s runs can use. A key's are the server's, its Google account included.
    /// A user's are the shared ones plus those of the Google account they connected themselves;
    /// the server's account is never theirs to use. Either gets those of the Slack account they
    /// connected themselves: the server has none. An account that can't be read is logged and
    /// left out.
    pub async fn tools_for(&self, owner: &str) -> Arc<ToolSet> {
        let built_at = {
            let accounts = self.accounts.lock().unwrap();
            if let Some(set) = accounts.1.get(owner) {
                return set.clone();
            }
            accounts.0
        };
        let is_user = Owner::is_user(owner);
        let mut set = if is_user { self.shared.load_full() } else { self.tools.load_full() };
        if is_user {
            match self.user_account_tools(owner).await {
                Ok(Some(account)) => set = Arc::new(set.with_account(&account)),
                Ok(None) => {}
                Err(e) => tracing::warn!(user = owner, error = %format!("{e:#}"), "ignoring a user's Google account"),
            }
        }
        match self.slack_account_tools(owner).await {
            Ok(Some(account)) => set = Arc::new(set.with_account(&account)),
            Ok(None) => {}
            Err(e) => tracing::warn!(owner, error = %format!("{e:#}"), "ignoring someone's own Slack account"),
        }
        // Kept unless something changed meanwhile; then the next call puts it together again.
        let mut accounts = self.accounts.lock().unwrap();
        if accounts.0 == built_at {
            accounts.1.insert(owner.to_string(), set.clone());
        }
        set
    }

    /// The Google tools of the accounts `user` connected, if they connected any and the server
    /// still has the client they were connected through.
    async fn user_account_tools(&self, user: &str) -> Result<Option<AccountTools>> {
        let Some(secrets) = &self.secrets else { return Ok(None) };
        let client = self.google_oauth();
        let mut sign_ins = self.more_google_sign_ins(Some(user), client.as_deref()).await?;
        if let Some(client) = client {
            let name = secrets::google_refresh_token_of(user);
            if let Some(refresh_token) = secrets.get(&name).await? {
                let address = secrets.meta(&name).await?.and_then(|m| m["account"].as_str().map(String::from));
                sign_ins.insert(0, GoogleSignIn { account: GoogleAccount::main(address), client: (*client).clone(), refresh_token });
            }
        }
        if sign_ins.is_empty() {
            return Ok(None);
        }
        Ok(Some(AccountTools::google_all(&self.cfg, sign_ins)?))
    }

    /// Disconnect every user's Google account and every further one that went through the server's
    /// client, which is gone. (One with a client of its own stays.)
    async fn forget_user_accounts(&self, secrets: &SecretStore) -> Result<()> {
        let names = secrets.names_with_prefix(secrets::GOOGLE_USER_PREFIX).await?;
        for name in &names {
            secrets.delete(name).await?;
        }
        self.forget_more_google(secrets).await?;
        if !names.is_empty() {
            tracing::info!(accounts = names.len(), "users' Google accounts disconnected: the OAuth client changed");
        }
        Ok(())
    }

    /// The Google OAuth client an admin saved, if any. One that can't be read is logged and left
    /// out, like the keys.
    async fn saved_google_client(&self, secrets: &SecretStore) -> Option<GoogleClientConfig> {
        let (secret, meta) = match (
            secrets.get(secrets::GOOGLE_CLIENT).await,
            secrets.meta(secrets::GOOGLE_CLIENT).await,
        ) {
            (Ok(Some(secret)), Ok(Some(meta))) => (secret, meta),
            (Ok(None), _) | (_, Ok(None)) => return None,
            (Err(e), _) | (_, Err(e)) => {
                tracing::warn!(error = %format!("{e:#}"), "ignoring the saved Google client");
                return None;
            }
        };
        let client_id = meta["client_id"].as_str()?.to_string();
        Some(self.cfg.google.client(client_id, secret))
    }

    /// The Google OAuth client in use, if any (see [`Self::reload`]).
    fn google_oauth(&self) -> Option<Arc<GoogleClientConfig>> {
        self.google_client.load_full()
    }

    /// Every secret saved for a personal tool, decrypted. One that can't be read is logged and
    /// left out.
    async fn saved_tool_secrets(&self, secrets: &SecretStore) -> Result<SavedSecrets> {
        let mut out = SavedSecrets::new();
        for key in secrets
            .names_with_prefix(secrets::TOOL_SECRET_PREFIX)
            .await?
        {
            let Some((tool, name)) = key[secrets::TOOL_SECRET_PREFIX.len()..].split_once(':')
            else {
                continue;
            };
            match secrets.get(&key).await {
                Ok(Some(value)) => {
                    out.entry(tool.to_string())
                        .or_default()
                        .insert(name.to_string(), value);
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(tool, secret = name, error = %format!("{e:#}"), "ignoring a saved tool secret")
                }
            }
        }
        Ok(out)
    }

    /// The names of the secrets saved for `tool`.
    async fn saved_tool_secret_names(&self, tool: &str) -> Result<HashSet<String>> {
        let Some(secrets) = &self.secrets else {
            return Ok(HashSet::new());
        };
        let prefix = secrets::tool_secret(tool, "");
        Ok(secrets
            .names_with_prefix(&prefix)
            .await?
            .into_iter()
            .map(|k| k[prefix.len()..].to_string())
            .collect())
    }

    /// Every personal tool, for admins: where it comes from, what it asks for, which of its
    /// secrets are saved (never their values).
    pub async fn personal_tools(&self) -> Result<Value> {
        let set = self.tools.load_full();
        let mut tools = Vec::new();
        for tool in set.personal() {
            let saved = self.saved_tool_secret_names(tool.name()).await?;
            tools.push(tool.info(&saved));
        }
        Ok(json!({
            "tools_dir": self.cfg.sandbox.tools_dir.is_some(),
            "storage": self.secrets.is_some(),
            // What a tool that declares hosts gets: on OpenShell exactly those hosts, on Docker
            // the whole `TOOLS_NETWORK`.
            "network": match crate::sandbox::runtime(&self.store).await? {
                crate::sandbox::Runtime::OpenShell => "declared",
                crate::sandbox::Runtime::Docker => self.cfg.sandbox.tools_network.as_str(),
            },
            "tools": tools,
        }))
    }

    /// Save a secret a personal tool declares, then rebuild the tools so its calls get it.
    pub async fn set_tool_secret(
        &self,
        tool: &str,
        name: &str,
        value: &str,
    ) -> Result<(), AppError> {
        let secrets = self.writable(false)?;
        let set = self.tools.load_full();
        let declared = set
            .personal()
            .into_iter()
            .find(|t| t.name() == tool)
            .ok_or(AppError::NotFound("no such personal tool"))?
            .secrets()
            .iter()
            .any(|s| s.name == name);
        if !declared {
            return Err(AppError::BadRequest(format!(
                "{tool} does not declare a secret named {name:?}"
            )));
        }
        if value.is_empty() || value.len() > MAX_SECRET_LEN || value.chars().any(char::is_control) {
            return Err(AppError::BadRequest("value is missing or malformed".into()));
        }
        let _guard = self.changing.lock().await;
        secrets
            .put(
                &secrets::tool_secret(tool, name),
                value,
                &json!({ "last4": secrets::last4(value) }),
            )
            .await?;
        self.reload().await?;
        tracing::info!(tool, secret = name, "tool secret saved");
        Ok(())
    }

    pub async fn remove_tool_secret(&self, tool: &str, name: &str) -> Result<(), AppError> {
        let secrets = self.writable(false)?;
        let _guard = self.changing.lock().await;
        if !secrets.delete(&secrets::tool_secret(tool, name)).await? {
            return Err(AppError::NotFound("no such secret is saved"));
        }
        self.reload().await?;
        Ok(())
    }

    /// Forget every secret saved for `tool` (when it is uninstalled). Doesn't rebuild the tools.
    pub async fn forget_tool_secrets(&self, tool: &str) -> Result<()> {
        if let Some(secrets) = &self.secrets {
            for key in secrets
                .names_with_prefix(&secrets::tool_secret(tool, ""))
                .await?
            {
                secrets.delete(&key).await?;
            }
        }
        Ok(())
    }

    /// Hold this while changing `TOOLS_DIR`, so a rebuild doesn't read a half-made change.
    pub async fn lock_changes(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.changing.lock().await
    }

    /// Let this server drive the model clients: `router` is what the agent and compaction call.
    /// Call [`Self::reload`] afterwards to load the registry into it.
    pub fn attach_router(&self, router: Arc<LlmRouter>) {
        let _ = self.router.set(router);
    }

    async fn saved(&self, name: &str) -> Option<String> {
        let secrets = self.secrets.as_ref()?;
        match secrets.get(name).await {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "ignoring a saved integration");
                None
            }
        }
    }

    /// A registered model's API key, if one is saved and can be read.
    async fn model_api_key(&self, id: &str) -> Option<String> {
        let name = secrets::model_api_key(id);
        if self.secrets.is_none() {
            if self.store.has_secret(&name).await.unwrap_or(false) {
                tracing::warn!(
                    model = id,
                    "the model's saved API key can't be read without CEDAR_SECRET_KEY; calling without it"
                );
            }
            return None;
        }
        self.saved(&name).await
    }

    /// Load the registry (migrating a model server saved by an earlier version first) and
    /// rebuild the model clients from it.
    async fn apply_models(&self) -> Result<()> {
        self.migrate_legacy_server().await?;
        let entries = self.store.list_models().await?;
        if let Some(router) = self.router.get() {
            let mut clients: HashMap<String, Arc<dyn LlmClient>> = HashMap::new();
            for entry in &entries {
                let key = self.model_api_key(&entry.id).await;
                let client = ChatCompletionsClient::new(entry.base_url.clone(), key)
                    .with_context(|| format!("model {}", entry.id))?;
                clients.insert(entry.id.clone(), Arc::new(client));
            }
            router.replace_all(clients);
        }
        self.models.store(Arc::new(entries));
        Ok(())
    }

    /// Versions before the registry kept one model server (address, key, model name) in the
    /// secrets. Turn it into the entry `default` once, then forget the old rows.
    async fn migrate_legacy_server(&self) -> Result<()> {
        let legacy = [
            secrets::LEGACY_LLM_BASE_URL,
            secrets::LEGACY_LLM_API_KEY,
            secrets::LEGACY_LLM_MODEL,
        ];
        let mut any = false;
        for name in legacy {
            any |= self.store.has_secret(name).await?;
        }
        if !any {
            return Ok(());
        }
        let Some(secrets) = &self.secrets else {
            tracing::warn!(
                "a model server saved by an earlier version can't be migrated into the model registry without CEDAR_SECRET_KEY"
            );
            return Ok(());
        };
        let read = |name: &'static str| async move {
            match secrets.get(name).await {
                Ok(v) => Some(v),
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "leaving the saved model server as it is");
                    None
                }
            }
        };
        let (Some(base_url), Some(api_key), Some(model)) = (
            read(secrets::LEGACY_LLM_BASE_URL).await,
            read(secrets::LEGACY_LLM_API_KEY).await,
            read(secrets::LEGACY_LLM_MODEL).await,
        ) else {
            return Ok(());
        };
        if self.store.get_model(LEGACY_MODEL_ID).await?.is_none() {
            let listed = secrets
                .meta(secrets::LEGACY_LLM_BASE_URL)
                .await?
                .and_then(|m| serde_json::from_value(m["models"].clone()).ok());
            let model = model.unwrap_or_else(|| LEGACY_DEFAULT_MODEL.to_string());
            let base_url = base_url.unwrap_or_else(|| LEGACY_DEFAULT_LLM_BASE_URL.to_string());
            let now = Utc::now();
            let entry = ModelEntry {
                id: LEGACY_MODEL_ID.into(),
                label: "Default".into(),
                reasoning_levels: suggested_reasoning_levels(&model),
                model,
                base_url,
                default_reasoning: None,
                multimodal: false,
                video: false,
                max_tokens: crate::models::DEFAULT_MAX_TOKENS,
                context_window: None,
                is_default: true,
                price: None,
                position: 0,
                listed_models: listed,
                created_at: now,
                updated_at: now,
            };
            self.store.upsert_model(&entry).await?;
            if let Some(key) = &api_key {
                secrets
                    .put(
                        &secrets::model_api_key(LEGACY_MODEL_ID),
                        key,
                        &json!({ "last4": secrets::last4(key) }),
                    )
                    .await?;
            }
            tracing::info!(
                base_url = %redact_url(&entry.base_url),
                model = %entry.model,
                "the saved model server is now the registered model \"default\""
            );
        }
        for name in legacy {
            self.store.delete_secret(name).await?;
        }
        Ok(())
    }

    /// Register a model, or change a registered one: check that `base_url` answers like an
    /// OpenAI-compatible server (listing its models), then save the entry and use it for the next
    /// model call. See [`ModelSpec`] for what absent fields mean.
    pub async fn set_model(&self, id: &str, spec: ModelSpec) -> Result<Value, AppError> {
        let id = clean_model_id(id)?;
        let existing = self.store.get_model(&id).await?;
        let model = clean_model_name(&spec.model)?
            .ok_or_else(|| AppError::BadRequest("model must not be empty".into()))?;
        let label = match spec.label.as_deref().map(str::trim) {
            Some("") | None => existing
                .as_ref()
                .map_or_else(|| model.clone(), |e| e.label.clone()),
            Some(l) => l.to_string(),
        };
        if label.chars().count() > MAX_LABEL_LEN || label.chars().any(char::is_control) {
            return Err(AppError::BadRequest("label is malformed".into()));
        }
        let url = normalize_llm_url(&spec.base_url).map_err(AppError::BadRequest)?;
        let reasoning_levels = match spec.reasoning_levels {
            Some(levels) => clean_reasoning_levels(&levels)?,
            None => existing
                .as_ref()
                .map(|e| e.reasoning_levels.clone())
                .unwrap_or_default(),
        };
        let default_reasoning = match spec.default_reasoning.as_deref().map(str::trim) {
            Some("") => None,
            Some(level) => Some(level.to_string()),
            None => existing.as_ref().and_then(|e| e.default_reasoning.clone()),
        };
        if let Some(level) = &default_reasoning {
            if !reasoning_levels.iter().any(|l| l == level) {
                return Err(AppError::BadRequest(format!(
                    "default_reasoning {level:?} is not one of the reasoning levels"
                )));
            }
        }
        let is_default = spec
            .is_default
            .unwrap_or_else(|| existing.as_ref().is_some_and(|e| e.is_default));
        let max_tokens = spec.max_tokens.unwrap_or_else(|| {
            existing
                .as_ref()
                .map_or(crate::models::DEFAULT_MAX_TOKENS, |e| e.max_tokens)
        });
        if !(1..=crate::models::MAX_MAX_TOKENS).contains(&max_tokens) {
            return Err(AppError::BadRequest(format!(
                "max_tokens must be between 1 and {}",
                crate::models::MAX_MAX_TOKENS
            )));
        }
        let price = match spec.price {
            Some(Some(p)) => {
                let ok = |v: f64| v.is_finite() && (0.0..=100_000.0).contains(&v);
                if !ok(p.input_usd_per_m) || !ok(p.output_usd_per_m) {
                    return Err(AppError::BadRequest(
                        "price must be between 0 and 100000 US dollars per million tokens".into(),
                    ));
                }
                Some(p)
            }
            Some(None) => None,
            None => existing.as_ref().and_then(|e| e.price),
        };

        let key_name = secrets::model_api_key(&id);
        let key = match spec.api_key.as_deref().map(str::trim) {
            Some("") => None,
            Some(k) if k.len() > MAX_SECRET_LEN || k.chars().any(char::is_control) => {
                return Err(AppError::BadRequest("api_key is malformed".into()))
            }
            Some(k) => {
                self.writable(false)?;
                Some(k.to_string())
            }
            None => self.model_api_key(&id).await,
        };
        let listed = list_models(&url, key.as_deref(), REQUEST_TIMEOUT)
            .await
            .map_err(|e| AppError::BadRequest(format!("{e:#}")))?;
        // Whether it takes images: as told, else (when asked to find out) as a saved entry for
        // the same model has it, else by trying it; `images_checked` says how a try went.
        let mut images_checked = None;
        let unchanged = existing.as_ref().filter(|e| e.model == model && e.base_url == url);
        let multimodal = match (spec.multimodal, spec.detect_images, unchanged) {
            (Some(told), _, _) => told,
            (None, Some(true), Some(saved)) => saved.multimodal,
            (None, Some(true), None) if spec.images_hint.is_some() => {
                images_checked = Some("list");
                spec.images_hint == Some(true)
            }
            (None, Some(true), None) => {
                let probe = accepts_images(&url, key.as_deref(), &model, REQUEST_TIMEOUT).await;
                images_checked = Some(if probe == ImageProbe::Unknown { "failed" } else { "tested" });
                probe == ImageProbe::Accepts
            }
            (None, _, _) => existing.as_ref().is_some_and(|e| e.multimodal),
        };
        let context_window = match (spec.context_window, unchanged) {
            (Some(Some(w)), _) => {
                if !(crate::models::MIN_CONTEXT_WINDOW..=crate::models::MAX_CONTEXT_WINDOW).contains(&w) {
                    return Err(AppError::BadRequest(format!(
                        "context_window must be between {} and {}",
                        crate::models::MIN_CONTEXT_WINDOW,
                        crate::models::MAX_CONTEXT_WINDOW
                    )));
                }
                Some(w)
            }
            (None, Some(saved)) if saved.context_window.is_some() => saved.context_window,
            _ => detect_context_window(&url, key.as_deref(), &model, REQUEST_TIMEOUT).await,
        };

        let _guard = self.changing.lock().await;
        let now = Utc::now();
        let entry = ModelEntry {
            id: id.clone(),
            label,
            model,
            base_url: url,
            reasoning_levels,
            default_reasoning,
            multimodal,
            video: spec.video.unwrap_or_else(|| existing.as_ref().is_some_and(|e| e.video)),
            max_tokens,
            context_window,
            is_default,
            price,
            position: existing.as_ref().map_or(0, |e| e.position),
            listed_models: Some(listed),
            created_at: existing.as_ref().map_or(now, |e| e.created_at),
            updated_at: now,
        };
        let saved = self.store.upsert_model(&entry).await?;
        match (spec.api_key.as_deref(), &key) {
            (Some(_), Some(k)) => {
                self.writable(false)?
                    .put(&key_name, k, &json!({ "last4": secrets::last4(k) }))
                    .await?
            }
            (Some(_), None) => {
                self.store.delete_secret(&key_name).await?;
            }
            (None, _) => {}
        }
        self.apply_models().await?;
        tracing::info!(
            model = %saved.id,
            base_url = %saved.base_url,
            name = %saved.model,
            listed = saved.listed_models.as_ref().map_or(0, Vec::len),
            "model registered"
        );
        let mut status = self.model_status(&saved).await?;
        if let Some(how) = images_checked {
            status["images_checked"] = json!(how);
        }
        Ok(status)
    }

    /// The models the server at `base_url` lists, so an admin picks a name it serves. Nothing is
    /// saved. Returns `{base_url, models}` with the address as it would be stored and the names
    /// sorted.
    pub async fn server_models(&self, query: ServerModelsQuery) -> Result<Value, AppError> {
        let url = normalize_llm_url(&query.base_url).map_err(AppError::BadRequest)?;
        let key = match query.api_key.as_deref().map(str::trim) {
            Some(k) if k.len() > MAX_SECRET_LEN || k.chars().any(char::is_control) => {
                return Err(AppError::BadRequest("api_key is malformed".into()))
            }
            Some(k) if !k.is_empty() => Some(k.to_string()),
            _ => match query.id.as_deref().map(str::trim) {
                Some(id) if !id.is_empty() => self.model_api_key(id).await,
                _ => None,
            },
        };
        let mut models = list_models(&url, key.as_deref(), REQUEST_TIMEOUT)
            .await
            .map_err(|e| AppError::BadRequest(format!("{e:#}")))?;
        models.sort();
        models.dedup();
        Ok(json!({ "base_url": url, "models": models }))
    }

    /// Forget a registered model and its key. Runs using it fail at their next model call.
    pub async fn remove_model(&self, id: &str) -> Result<(), AppError> {
        let _guard = self.changing.lock().await;
        if !self.store.delete_model(id).await? {
            return Err(AppError::NotFound("no such model is registered"));
        }
        self.store
            .delete_secret(&secrets::model_api_key(id))
            .await?;
        self.apply_models().await?;
        tracing::info!(model = id, "model removed");
        Ok(())
    }

    /// Every registered model, as shown to admins. Never includes a key.
    pub async fn models_status(&self) -> Result<Value> {
        let mut out = Vec::new();
        for entry in self.models.load().iter() {
            out.push(self.model_status(entry).await?);
        }
        // Whether a key can be saved with a model (CEDAR_SECRET_KEY), so a form knows to offer the field.
        Ok(json!({ "storage": self.secrets.is_some(), "models": out }))
    }

    async fn model_status(&self, entry: &ModelEntry) -> Result<Value> {
        let mut status = entry.public();
        status["base_url"] = json!(entry.base_url);
        status["api_key_set"] = json!(
            self.store
                .has_secret(&secrets::model_api_key(&entry.id))
                .await?
        );
        status["listed_models"] = json!(entry.listed_models);
        status["created_at"] = json!(entry.created_at);
        status["updated_at"] = json!(entry.updated_at);
        Ok(status)
    }

    /// What a registered model's server reports about itself, read now: `{available: true,
    /// server, generated_tokens, generation_tokens_per_second, prompt_tokens,
    /// prompt_tokens_per_second, requests_processing, requests_deferred, max_context_tokens}`
    /// from a llama.cpp server started with `--metrics`, `{available: false}` from any other.
    pub async fn model_stats(&self, id: &str) -> Result<Value, AppError> {
        let entry = self
            .models
            .load()
            .iter()
            .find(|m| m.id == id)
            .cloned()
            .ok_or(AppError::NotFound("no such model is registered"))?;
        let key = self.model_api_key(id).await;
        Ok(
            match crate::llm::server_stats(&entry.base_url, key.as_deref(), STATS_TIMEOUT).await {
                Some(mut stats) => {
                    stats["available"] = json!(true);
                    stats
                }
                None => json!({ "available": false }),
            },
        )
    }

    /// Why a tool group has no tools on this server, for the clients' settings pages.
    pub fn unavailable_reasons(&self) -> Vec<(&'static str, String)> {
        let cfg = &self.cfg;
        let off = |flag: &str| format!("Turned off on the server ({flag}=off)");
        let has_client = self.google_client.load().is_some();
        let google = |prefix: &str, flag: &str| {
            let on = cfg.google_apis.iter().any(|a| a.prefix == prefix)
                || cfg.mcp_servers.iter().any(|s| s.prefix == prefix);
            if !on {
                off(flag)
            } else if !has_client {
                "Needs a Google OAuth client".to_string()
            } else {
                "No Google account is connected".to_string()
            }
        };
        vec![
            (
                "web_search",
                "Needs a SearXNG instance, or a Linkup or Brave Search API key".into(),
            ),
            ("web_fetch", off("WEB_FETCH")),
            ("weather", off("WEATHER")),
            ("maps", off("MAPS")),
            ("recipes", off("RECIPES")),
            ("transit", off("TRANSIT")),
            (
                "flights",
                if cfg.flights {
                    "Needs a SerpApi API key".to_string()
                } else {
                    off("FLIGHTS")
                },
            ),
            ("stocks", off("STOCKS")),
            (
                "products",
                if cfg.products {
                    "Needs a Brave Search or Best Buy API key".to_string()
                } else {
                    off("PRODUCTS")
                },
            ),
            ("ask_user", off("ASK_USER")),
            ("memory", off("MEMORY")),
            ("records", off("RECORDS")),
            ("actions", off("ACTIONS")),
            (crate::skills::GROUP, off("SKILLS")),
            ("browser", off("BROWSER")),
            ("computer", off("COMPUTER")),
            (
                "transcription",
                if !cfg.transcription {
                    off("TRANSCRIPTION")
                } else if !self.media.speech.local.available() {
                    "Nobody chose where recordings are written down; this computer has no speech program, so choose a provider (Settings, Voice)".to_string()
                } else {
                    "Nobody chose where recordings are written down (Settings, Voice)".to_string()
                },
            ),
            (
                crate::tools::IMAGE_GROUP,
                if cfg.image_generation {
                    "Nobody chose where pictures are made (Settings, Pictures)".to_string()
                } else {
                    off("IMAGE_GENERATION")
                },
            ),
            (
                crate::tools::SPEECH_GROUP,
                if cfg.speech_generation {
                    "Nobody chose where text is read aloud (Settings, Voice)".to_string()
                } else {
                    off("SPEECH_GENERATION")
                },
            ),
            ("gmail", google("gmail", "GMAIL")),
            ("calendar", google("calendar", "CALENDAR")),
            ("drive", google("drive", "DRIVE")),
            ("sheets", google("sheets", "SHEETS")),
            ("slides", google("slides", "SLIDES")),
            ("tasks", google("tasks", "TASKS")),
            (
                "slack",
                if cfg.slack {
                    "Needs a Slack bot token".to_string()
                } else {
                    off("SLACK")
                },
            ),
            (
                "custom",
                match &cfg.sandbox.tools_dir {
                    None => "No TOOLS_DIR is set".to_string(),
                    Some(dir) => format!("No usable tool folder in {}", dir.display()),
                },
            ),
        ]
    }

    /// What is set up, and where it comes from. Never includes a secret.
    pub async fn status(&self) -> Result<Value> {
        let meta = |name: &'static str| async move {
            match &self.secrets {
                Some(s) => s.meta(name).await,
                None => Ok(None),
            }
        };
        let searxng = match (&self.cfg.searxng_url, self.saved_searxng_url().await?) {
            (Some(url), _) => json!({ "configured": true, "source": "env", "url": redact_url(url) }),
            (None, Some(url)) => json!({ "configured": true, "source": "ui", "url": url }),
            (None, None) => json!({ "configured": false, "source": null }),
        };
        let linkup = match (&self.cfg.linkup_api_key, meta(secrets::LINKUP_API_KEY).await?) {
            (Some(key), _) => {
                json!({ "configured": true, "source": "env", "last4": secrets::last4(key) })
            }
            (None, Some(m)) => json!({ "configured": true, "source": "ui", "last4": m["last4"] }),
            (None, None) => json!({ "configured": false, "source": null }),
        };
        let brave = match (&self.cfg.brave_api_key, meta(secrets::BRAVE_API_KEY).await?) {
            (Some(key), _) => {
                json!({ "configured": true, "source": "env", "last4": secrets::last4(key) })
            }
            (None, Some(m)) => json!({ "configured": true, "source": "ui", "last4": m["last4"] }),
            (None, None) => json!({ "configured": false, "source": null }),
        };
        let mut bestbuy = match (
            &self.cfg.bestbuy_api_key,
            meta(secrets::BESTBUY_API_KEY).await?,
        ) {
            (Some(key), _) => {
                json!({ "configured": true, "source": "env", "last4": secrets::last4(key) })
            }
            (None, Some(m)) => json!({ "configured": true, "source": "ui", "last4": m["last4"] }),
            (None, None) => json!({ "configured": false, "source": null }),
        };
        bestbuy["enabled"] = json!(self.cfg.products);
        let mut serpapi = match (
            &self.cfg.serpapi_api_key,
            meta(secrets::SERPAPI_API_KEY).await?,
        ) {
            (Some(key), _) => {
                json!({ "configured": true, "source": "env", "last4": secrets::last4(key) })
            }
            (None, Some(m)) => json!({ "configured": true, "source": "ui", "last4": m["last4"] }),
            (None, None) => json!({ "configured": false, "source": null }),
        };
        serpapi["enabled"] = json!(self.cfg.flights);
        let mut slack = match (
            &self.cfg.slack_bot_token,
            meta(secrets::SLACK_BOT_TOKEN).await?,
        ) {
            (Some(token), _) => {
                json!({ "configured": true, "source": "env", "last4": secrets::last4(token) })
            }
            (None, Some(m)) => {
                json!({ "configured": true, "source": "ui", "last4": m["last4"], "team": m["team"], "user": m["user"] })
            }
            (None, None) => json!({ "configured": false, "source": null }),
        };
        slack["enabled"] = json!(self.cfg.slack);
        // The client: from the environment, saved here, or missing.
        let client = match (&self.cfg.google_oauth, meta(secrets::GOOGLE_CLIENT).await?) {
            (Some(c), _) => {
                json!({ "configured": true, "source": "env", "client_id": c.client_id })
            }
            (None, Some(m)) => {
                json!({ "configured": true, "source": "ui", "client_id": m["client_id"] })
            }
            (None, None) => json!({ "configured": false, "source": null }),
        };
        // The account, which only a client can connect.
        let mut google = match self.google_oauth() {
            None => json!({ "configured": false, "source": null }),
            Some(oauth) => match (
                &oauth.refresh_token,
                meta(secrets::GOOGLE_REFRESH_TOKEN).await?,
            ) {
                (Some(_), _) => json!({ "configured": true, "source": "env" }),
                (None, Some(m)) => {
                    // Scopes the tools now ask for that this connection didn't grant (they were
                    // added since): a reconnect gets them.
                    let missing = google_accounts::missing_scopes(&oauth.scopes, &m["scopes"]);
                    json!({ "configured": true, "source": "ui", "account": m["account"], "scopes": m["scopes"], "missing_scopes": missing })
                }
                (None, None) => json!({ "configured": false, "source": null }),
            },
        };
        let services = self.google_services();
        google["enabled"] = json!(!services.is_empty());
        google["services"] = json!(services);
        google["client"] = client;
        google["accounts"] = json!(self.more_google_status(None).await?);
        google["can_add"] = json!(self.takes_more_google());
        Ok(json!({
            "storage": self.secrets.is_some(),
            "models": self.models.load().len(),
            "web_search": { "engine": self.tools.load().search_engine() },
            "searxng": searxng,
            "linkup": linkup,
            "brave": brave,
            "bestbuy": bestbuy,
            "serpapi": serpapi,
            "slack": slack,
            "slack_accounts": self.slack_accounts_status(),
            "google": google,
        }))
    }

    fn google_services(&self) -> Vec<&str> {
        let cfg = &self.cfg;
        let on = |g: &str| cfg.google_apis.iter().any(|a| a.prefix == g) || cfg.mcp_servers.iter().any(|s| s.prefix == g);
        crate::tools::GOOGLE_GROUPS.iter().copied().filter(|g| on(g)).collect()
    }

    fn writable(&self, in_env: bool) -> Result<&SecretStore, AppError> {
        not_in_env(in_env)?;
        self.secrets.as_ref().ok_or_else(|| {
            AppError::Conflict("saving integrations needs CEDAR_SECRET_KEY on the server".into())
        })
    }

    /// Check a Brave Search key with one search, then save it and rebuild the tools.
    pub async fn set_brave_key(&self, key: &str) -> Result<(), AppError> {
        let secrets = self.writable(self.cfg.brave_api_key.is_some())?;
        let key = key.trim();
        if key.is_empty() || key.len() > MAX_SECRET_LEN || key.chars().any(char::is_control) {
            return Err(AppError::BadRequest(
                "api_key is missing or malformed".into(),
            ));
        }
        BraveSearch::new(key.to_string(), self.cfg.brave_base_url.clone())?
            .check_key(REQUEST_TIMEOUT)
            .await
            .map_err(|e| AppError::BadRequest(format!("{e:#}")))?;
        let _guard = self.changing.lock().await;
        secrets
            .put(
                secrets::BRAVE_API_KEY,
                key,
                &json!({ "last4": secrets::last4(key) }),
            )
            .await?;
        self.reload().await?;
        tracing::info!("Brave Search key saved; web_search is on");
        Ok(())
    }

    pub async fn remove_brave_key(&self) -> Result<(), AppError> {
        let secrets = self.writable(self.cfg.brave_api_key.is_some())?;
        let _guard = self.changing.lock().await;
        if !secrets.delete(secrets::BRAVE_API_KEY).await? {
            return Err(AppError::NotFound("no Brave Search key is saved"));
        }
        self.reload().await?;
        tracing::info!("Brave Search key removed");
        Ok(())
    }

    /// Choose which of the engines set up `web_search` uses, and rebuild the tools. The choice is
    /// kept while that engine is not set up: another stands in for it until it is again.
    pub async fn set_search_engine(&self, engine: EngineId) -> Result<(), AppError> {
        let _guard = self.changing.lock().await;
        if !self.tools.load().search_engines().contains(&engine) {
            return Err(AppError::BadRequest(format!("{} is not set up", engine.name())));
        }
        self.store.set_setting(SEARCH_ENGINE_SETTING, Some(&json!(engine))).await?;
        self.reload().await?;
        tracing::info!(engine = engine.name(), "engine of web_search chosen");
        Ok(())
    }

    /// The address of the SearXNG instance an admin saved.
    async fn saved_searxng_url(&self) -> Result<Option<String>> {
        let saved = self.store.setting(SEARXNG_SETTING).await?;
        Ok(saved.and_then(|url| url.as_str().map(String::from)))
    }

    /// Check a SearXNG instance with one search, then save its address and rebuild the tools.
    pub async fn set_searxng_url(&self, url: &str) -> Result<(), AppError> {
        not_in_env(self.cfg.searxng_url.is_some())?;
        let url = normalize_searxng_url(url).map_err(AppError::BadRequest)?;
        check_engine(&Searxng::new(&url)?, REQUEST_TIMEOUT)
            .await
            .map_err(|e| AppError::BadRequest(format!("{e:#}")))?;
        let _guard = self.changing.lock().await;
        self.store.set_setting(SEARXNG_SETTING, Some(&json!(url))).await?;
        self.reload().await?;
        tracing::info!("SearXNG address saved; web_search is on");
        Ok(())
    }

    pub async fn remove_searxng_url(&self) -> Result<(), AppError> {
        not_in_env(self.cfg.searxng_url.is_some())?;
        let _guard = self.changing.lock().await;
        if self.saved_searxng_url().await?.is_none() {
            return Err(AppError::NotFound("no SearXNG address is saved"));
        }
        self.store.set_setting(SEARXNG_SETTING, None).await?;
        self.reload().await?;
        tracing::info!("SearXNG address removed");
        Ok(())
    }

    /// Check a Linkup key with one search, then save it and rebuild the tools.
    pub async fn set_linkup_key(&self, key: &str) -> Result<(), AppError> {
        let secrets = self.writable(self.cfg.linkup_api_key.is_some())?;
        let key = key.trim();
        if key.is_empty() || key.len() > MAX_SECRET_LEN || key.chars().any(char::is_control) {
            return Err(AppError::BadRequest(
                "api_key is missing or malformed".into(),
            ));
        }
        let engine = Linkup::new(key.to_string(), self.cfg.linkup_base_url.clone())?;
        check_engine(&engine, REQUEST_TIMEOUT)
            .await
            .map_err(|e| AppError::BadRequest(format!("{e:#}")))?;
        let _guard = self.changing.lock().await;
        secrets
            .put(
                secrets::LINKUP_API_KEY,
                key,
                &json!({ "last4": secrets::last4(key) }),
            )
            .await?;
        self.reload().await?;
        tracing::info!("Linkup key saved; web_search is on");
        Ok(())
    }

    pub async fn remove_linkup_key(&self) -> Result<(), AppError> {
        let secrets = self.writable(self.cfg.linkup_api_key.is_some())?;
        let _guard = self.changing.lock().await;
        if !secrets.delete(secrets::LINKUP_API_KEY).await? {
            return Err(AppError::NotFound("no Linkup key is saved"));
        }
        self.reload().await?;
        tracing::info!("Linkup key removed");
        Ok(())
    }

    /// Check a Best Buy key with one small search, then save it and rebuild the tools, which
    /// adds Best Buy's catalog to `search_products` (and turns it on without a Brave key) unless
    /// `PRODUCTS=off`.
    pub async fn set_bestbuy_key(&self, key: &str) -> Result<(), AppError> {
        let secrets = self.writable(self.cfg.bestbuy_api_key.is_some())?;
        let key = key.trim();
        if key.is_empty() || key.len() > MAX_SECRET_LEN || key.chars().any(char::is_control) {
            return Err(AppError::BadRequest(
                "api_key is missing or malformed".into(),
            ));
        }
        BestBuy::new(key.to_string(), self.cfg.products_api_url.clone())?
            .check_key(REQUEST_TIMEOUT)
            .await
            .map_err(|e| AppError::BadRequest(format!("{e:#}")))?;
        let _guard = self.changing.lock().await;
        secrets
            .put(
                secrets::BESTBUY_API_KEY,
                key,
                &json!({ "last4": secrets::last4(key) }),
            )
            .await?;
        self.reload().await?;
        tracing::info!("Best Buy key saved; search_products is on");
        Ok(())
    }

    pub async fn remove_bestbuy_key(&self) -> Result<(), AppError> {
        let secrets = self.writable(self.cfg.bestbuy_api_key.is_some())?;
        let _guard = self.changing.lock().await;
        if !secrets.delete(secrets::BESTBUY_API_KEY).await? {
            return Err(AppError::NotFound("no Best Buy key is saved"));
        }
        self.reload().await?;
        tracing::info!("Best Buy key removed");
        Ok(())
    }

    /// Check a SerpApi key against its account endpoint (which costs no search), then save it
    /// and rebuild the tools, which turns `search_flights` on unless `FLIGHTS=off`.
    pub async fn set_serpapi_key(&self, key: &str) -> Result<(), AppError> {
        let secrets = self.writable(self.cfg.serpapi_api_key.is_some())?;
        let key = key.trim();
        if key.is_empty() || key.len() > MAX_SECRET_LEN || key.chars().any(char::is_control) {
            return Err(AppError::BadRequest(
                "api_key is missing or malformed".into(),
            ));
        }
        SearchFlights::new(key.to_string(), self.cfg.flights_api_url.clone())?
            .check_key(REQUEST_TIMEOUT)
            .await
            .map_err(|e| AppError::BadRequest(format!("{e:#}")))?;
        let _guard = self.changing.lock().await;
        secrets
            .put(
                secrets::SERPAPI_API_KEY,
                key,
                &json!({ "last4": secrets::last4(key) }),
            )
            .await?;
        self.reload().await?;
        tracing::info!("SerpApi key saved; search_flights is on");
        Ok(())
    }

    pub async fn remove_serpapi_key(&self) -> Result<(), AppError> {
        let secrets = self.writable(self.cfg.serpapi_api_key.is_some())?;
        let _guard = self.changing.lock().await;
        if !secrets.delete(secrets::SERPAPI_API_KEY).await? {
            return Err(AppError::NotFound("no SerpApi key is saved"));
        }
        self.reload().await?;
        tracing::info!("SerpApi key removed");
        Ok(())
    }

    /// Check a Slack bot token with Slack's `auth.test`, then save it with the workspace it
    /// belongs to and rebuild the tools, which turns the `slack_*` tools on unless `SLACK=off`.
    pub async fn set_slack_token(&self, token: &str) -> Result<(), AppError> {
        let secrets = self.writable(self.cfg.slack_bot_token.is_some())?;
        let token = token.trim();
        if token.is_empty() || token.len() > MAX_SECRET_LEN || token.chars().any(char::is_control)
        {
            return Err(AppError::BadRequest(
                "api_key is missing or malformed".into(),
            ));
        }
        let who = SlackApi::new(token.to_string(), self.cfg.slack_api_url.clone())?
            .check_token(REQUEST_TIMEOUT)
            .await
            .map_err(|e| AppError::BadRequest(format!("{e:#}")))?;
        let _guard = self.changing.lock().await;
        secrets
            .put(
                secrets::SLACK_BOT_TOKEN,
                token,
                &json!({ "last4": secrets::last4(token), "team": who["team"], "user": who["user"] }),
            )
            .await?;
        self.reload().await?;
        tracing::info!("Slack token saved; the slack tools are on");
        Ok(())
    }

    pub async fn remove_slack_token(&self) -> Result<(), AppError> {
        let secrets = self.writable(self.cfg.slack_bot_token.is_some())?;
        let _guard = self.changing.lock().await;
        if !secrets.delete(secrets::SLACK_BOT_TOKEN).await? {
            return Err(AppError::NotFound("no Slack token is saved"));
        }
        self.reload().await?;
        tracing::info!("Slack token removed");
        Ok(())
    }

    /// Save the Google OAuth client "Connect Google" uses, after checking with Google's token
    /// endpoint that it exists, and rebuild the tools. A connected account belongs to the client
    /// that connected it, so changing the client disconnects it.
    pub async fn set_google_client(
        &self,
        client_id: &str,
        client_secret: &str,
    ) -> Result<(), AppError> {
        let secrets = self.writable(self.cfg.google_oauth.is_some())?;
        let client_id = client_id.trim();
        let client_secret = client_secret.trim();
        check_client_shape(client_id, client_secret)?;
        if self.google_services().is_empty() {
            return Err(AppError::Conflict(
                "Gmail and Calendar are off on the server (GMAIL, CALENDAR)".into(),
            ));
        }
        self.check_google_client(client_id, client_secret).await?;

        let _guard = self.changing.lock().await;
        let same_client = secrets
            .meta(secrets::GOOGLE_CLIENT)
            .await?
            .is_some_and(|m| m["client_id"] == client_id);
        secrets
            .put(
                secrets::GOOGLE_CLIENT,
                client_secret,
                &json!({ "client_id": client_id }),
            )
            .await?;
        if !same_client {
            if secrets.delete(secrets::GOOGLE_REFRESH_TOKEN).await? {
                tracing::info!("Google account disconnected: the OAuth client changed");
            }
            self.forget_user_accounts(secrets).await?;
        }
        self.reload().await?;
        tracing::info!(client_id, "Google OAuth client saved");
        Ok(())
    }

    /// Ask Google's token endpoint to redeem a code that doesn't exist. A client Google knows
    /// gets `invalid_grant` (the code is the problem); an unknown one gets `invalid_client`.
    async fn check_google_client(
        &self,
        client_id: &str,
        client_secret: &str,
    ) -> Result<(), AppError> {
        let resp = cedar_egress::send("Google sign-in", self
            .http
            .post(&self.cfg.google.token_url)
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", "cedar-client-check"),
                ("client_id", client_id),
                ("client_secret", client_secret),
                ("redirect_uri", "http://127.0.0.1/"),
            ])
            .timeout(REQUEST_TIMEOUT)
        )
            .await
            .map_err(|e| AppError::BadGateway(format!("could not reach Google: {e}")))?;
        let status = resp.status();
        if status.is_server_error() {
            return Err(AppError::BadGateway(format!(
                "Google's token endpoint answered {status}"
            )));
        }
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        let error = body["error"].as_str().unwrap_or("");
        if matches!(error, "invalid_client" | "unauthorized_client") {
            let why = body["error_description"].as_str().unwrap_or(error);
            return Err(AppError::BadRequest(format!(
                "Google doesn't accept this client ID and secret ({why}); copy both from the OAuth client in the Google Cloud console"
            )));
        }
        Ok(())
    }

    /// Forget the saved Google OAuth client, and with it the account it connected.
    pub async fn remove_google_client(&self) -> Result<(), AppError> {
        let secrets = self.writable(self.cfg.google_oauth.is_some())?;
        let _guard = self.changing.lock().await;
        if !secrets.delete(secrets::GOOGLE_CLIENT).await? {
            return Err(AppError::NotFound("no Google OAuth client is saved"));
        }
        secrets.delete(secrets::GOOGLE_REFRESH_TOKEN).await?;
        self.forget_user_accounts(secrets).await?;
        self.reload().await?;
        tracing::info!("Google OAuth client removed");
        Ok(())
    }

    /// The client "Connect Google" goes through, or why there is none.
    fn connectable_client(&self) -> Result<Arc<GoogleClientConfig>, AppError> {
        if self.google_services().is_empty() {
            return Err(AppError::Conflict(
                "Gmail and Calendar are off on the server (GMAIL, CALENDAR)".into(),
            ));
        }
        self.google_oauth().ok_or_else(|| {
            AppError::Conflict(
                "no Google OAuth client is set up: save one under Settings → MCP servers, or set GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET on the server".into(),
            )
        })
    }

    /// Start "Connect Google": the URL to send the browser to. Google sends it back to
    /// `redirect_uri` with a code and the `state` returned here, which works once. With `user`,
    /// the account becomes that user's own; without, the server's, which an admin connects.
    pub fn google_authorize(&self, redirect_uri: &str, user: Option<&str>) -> Result<String, AppError> {
        let oauth = self.connectable_client()?;
        // The environment's account is the server's; it doesn't keep a user from connecting theirs.
        self.writable(user.is_none() && oauth.refresh_token.is_some())?;
        self.start_google_sign_in(&oauth, redirect_uri, user, None)
    }

    /// Send the browser to Google through `oauth`; `more` when the account becomes a further one.
    fn start_google_sign_in(&self, oauth: &GoogleClientConfig, redirect_uri: &str, user: Option<&str>, more: Option<google_accounts::More>) -> Result<String, AppError> {
        let redirect = reqwest::Url::parse(redirect_uri)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https") && redirect_uri.len() <= 500)
            .ok_or_else(|| AppError::BadRequest("redirect_uri must be an http(s) URL".into()))?;

        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        let state = hex::encode(bytes);
        {
            let mut pending = self.pending.lock().unwrap();
            pending.retain(|_, p| p.at.elapsed() < OAUTH_STATE_TTL);
            if pending.len() >= MAX_PENDING_STATES {
                return Err(AppError::TooManyRequests(
                    "too many Google connections in progress; try again in a few minutes".into(),
                ));
            }
            pending.insert(
                state.clone(),
                PendingSignIn { redirect_uri: redirect.to_string(), at: Instant::now(), user: user.map(String::from), more },
            );
        }
        let url = reqwest::Url::parse_with_params(
            &oauth.auth_url,
            &[
                ("client_id", oauth.client_id.as_str()),
                ("redirect_uri", redirect.as_str()),
                ("response_type", "code"),
                ("scope", &oauth.scopes.join(" ")),
                ("access_type", "offline"),
                // Without it Google only returns a refresh token the first time an account consents.
                ("prompt", "consent"),
                ("include_granted_scopes", "true"),
                ("state", &state),
            ],
        )
        .context("GOOGLE_AUTH_URL is not a valid URL")?;
        Ok(url.into())
    }

    /// Finish "Connect Google": trade the code for a refresh token and save it as the account of
    /// whoever started the sign-in, which the `state` remembers: a user's own, or the server's
    /// (then the tools are rebuilt). The state is what authorizes finishing a user's sign-in,
    /// whoever carries it back; the server's account also takes an admin (`admin`).
    pub async fn google_callback(&self, state: &str, code: &str, admin: bool) -> Result<Value, AppError> {
        let PendingSignIn { redirect_uri, user, more, .. } = {
            let mut pending = self.pending.lock().unwrap();
            // Looked at before it is taken, so a caller who may not finish it doesn't use it up.
            if !admin && pending.get(state).is_some_and(|p| p.user.is_none()) {
                return Err(AppError::Forbidden("this API key may not manage integrations (see CEDAR_ADMIN_KEYS)"));
            }
            match pending.remove(state) {
                Some(p) if p.at.elapsed() < OAUTH_STATE_TTL => p,
                _ => {
                    return Err(AppError::BadRequest(
                        "this Google sign-in link is unknown, used, or expired; start again".into(),
                    ))
                }
            }
        };
        let oauth = match &more {
            Some(more) => self.client_of(more)?,
            None => self.connectable_client()?,
        };
        let secrets = self.writable(user.is_none() && more.is_none() && oauth.refresh_token.is_some())?;
        if code.is_empty() || code.len() > 2000 {
            return Err(AppError::BadRequest("code is missing or malformed".into()));
        }

        let resp = cedar_egress::send("Google sign-in", self
            .http
            .post(&oauth.token_url)
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("client_id", &oauth.client_id),
                ("client_secret", &oauth.client_secret),
                ("redirect_uri", &redirect_uri),
            ])
            .timeout(REQUEST_TIMEOUT)
        )
            .await
            .map_err(|e| AppError::BadGateway(format!("could not reach Google: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            let body: Value = resp.json().await.unwrap_or(Value::Null);
            let why = body["error_description"]
                .as_str()
                .or(body["error"].as_str())
                .unwrap_or("no details");
            return Err(AppError::BadRequest(format!(
                "Google refused the sign-in ({status}): {why}"
            )));
        }
        let tokens: TokenResponse = resp
            .json()
            .await
            .map_err(|e| AppError::BadGateway(format!("unreadable answer from Google: {e}")))?;
        let refresh_token = tokens.refresh_token.ok_or_else(|| {
            AppError::BadRequest("Google returned no refresh token; remove cedar's access in your Google account and connect again".into())
        })?;
        let account = tokens.id_token.as_deref().and_then(email_from_id_token);
        let scopes: Vec<&str> = tokens
            .scope
            .as_deref()
            .map(|s| s.split(' ').filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();

        let _guard = self.changing.lock().await;
        if let Some(more) = more {
            self.save_more(secrets, user.as_deref(), more, refresh_token, account.as_deref(), &scopes).await?;
            return Ok(json!({ "account": account, "own": user.is_some() }));
        }
        let meta = json!({ "account": account, "scopes": scopes });
        match &user {
            Some(user) => {
                secrets
                    .put(&secrets::google_refresh_token_of(user), &refresh_token, &meta)
                    .await?;
                self.forget_account_tools(Some(user));
                tracing::info!(user, "a user's Google account connected");
            }
            None => {
                secrets
                    .put(secrets::GOOGLE_REFRESH_TOKEN, &refresh_token, &meta)
                    .await?;
                self.reload().await?;
                tracing::info!(account = ?account, "Google account connected");
            }
        }
        // `own`: the account is the user's who started the sign-in, not the server's.
        Ok(json!({ "account": account, "own": user.is_some() }))
    }

    /// A user's own Google account, for `GET /v1/google`: whether one can be connected here
    /// (`available`, and why not), and the one that is. Never includes a secret. A key has no
    /// account of its own: its runs use the server's, which `server` then says.
    pub async fn google_status_for(&self, owner: &str) -> Result<Value> {
        let services = self.google_services();
        let client = self.google_oauth();
        let unavailable = if services.is_empty() {
            Some("Gmail, Calendar, Drive, Sheets, Slides and Tasks are off on the server")
        } else if client.is_none() {
            Some("The server has no Google OAuth client yet; an admin sets one up")
        } else if self.secrets.is_none() {
            Some("Saving an account needs CEDAR_SECRET_KEY on the server")
        } else {
            None
        };
        let mut status = json!({
            "available": unavailable.is_none(),
            "reason": unavailable,
            "services": services,
            "connected": false,
            "server": false,
            "accounts": self.more_google_status(Owner::is_user(owner).then_some(owner)).await?,
            // Another one, which can bring a client of its own; `client`: it doesn't have to.
            "can_add": self.takes_more_google() && Owner::is_user(owner),
            "client": client.is_some(),
        });
        if !Owner::is_user(owner) {
            // What the key's runs use: the server's account, which only an admin changes.
            status["server"] = json!(true);
            status["available"] = json!(false);
            status["reason"] = json!("This key's runs use the server's Google account, which an admin connects");
            let server = self.status().await?;
            status["connected"] = server["google"]["configured"].clone();
            status["account"] = server["google"]["account"].clone();
            return Ok(status);
        }
        let (Some(secrets), Some(client)) = (&self.secrets, client) else {
            return Ok(status);
        };
        if let Some(meta) = secrets.meta(&secrets::google_refresh_token_of(owner)).await? {
            let missing = google_accounts::missing_scopes(&client.scopes, &meta["scopes"]);
            status["connected"] = json!(true);
            status["account"] = meta["account"].clone();
            status["scopes"] = meta["scopes"].clone();
            status["missing_scopes"] = json!(missing);
        }
        Ok(status)
    }

    /// Disconnect the Google account `user` connected.
    pub async fn remove_google_for(&self, user: &str) -> Result<(), AppError> {
        let secrets = self.writable(false)?;
        let _guard = self.changing.lock().await;
        if !secrets.delete(&secrets::google_refresh_token_of(user)).await? {
            return Err(AppError::NotFound("no Google account is connected"));
        }
        self.forget_account_tools(Some(user));
        tracing::info!(user, "a user's Google account disconnected");
        Ok(())
    }

    pub async fn remove_google(&self) -> Result<(), AppError> {
        let in_env = self
            .google_oauth()
            .is_some_and(|o| o.refresh_token.is_some());
        let secrets = self.writable(in_env)?;
        let _guard = self.changing.lock().await;
        if !secrets.delete(secrets::GOOGLE_REFRESH_TOKEN).await? {
            return Err(AppError::NotFound("no Google account is connected"));
        }
        self.reload().await?;
        tracing::info!("Google account disconnected");
        Ok(())
    }
}

fn check_client_shape(client_id: &str, client_secret: &str) -> Result<(), AppError> {
    for (name, v) in [("client_id", client_id), ("client_secret", client_secret)] {
        if v.is_empty() || v.len() > MAX_SECRET_LEN || v.chars().any(|c| c.is_control() || c == ' ') {
            return Err(AppError::BadRequest(format!("{name} is missing or malformed")));
        }
    }
    Ok(())
}

/// A model server address as stored: an http(s) URL with a host, its path defaulting to `/v1`,
/// without a trailing slash, query, fragment, user or password (the key goes in `api_key`).
fn normalize_llm_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    let bad =
        || "base_url must be an http(s) URL with a host, like http://10.0.0.5:8000/v1".to_string();
    if raw.len() > 500 {
        return Err(bad());
    }
    let mut url = reqwest::Url::parse(raw).map_err(|_| bad())?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none_or(str::is_empty) {
        return Err(bad());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("base_url must not carry a user or password; put the key in api_key".into());
    }
    url.set_query(None);
    url.set_fragment(None);
    if url.path() == "/" {
        url.set_path("/v1");
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

/// Refuses to change what the environment sets.
fn not_in_env(in_env: bool) -> Result<(), AppError> {
    if in_env {
        return Err(AppError::Conflict(
            "this is set in the server's environment; change it there".into(),
        ));
    }
    Ok(())
}

/// The address of a SearXNG instance as stored: http(s), without a query, a fragment or a trailing
/// slash. It is kept as it is and shown to admins, so it can't carry a user or password.
fn normalize_searxng_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    let url = reqwest::Url::parse(raw)
        .ok()
        .filter(|url| raw.len() <= 500 && matches!(url.scheme(), "http" | "https"));
    let Some(mut url) = url else {
        return Err(
            "url must be the http(s) address of a SearXNG instance, like http://localhost:8888"
                .into(),
        );
    };
    if !url.username().is_empty() || url.password().is_some() {
        return Err(
            "url must not carry a user or password; an instance that asks for them goes in \
             SEARXNG_URL, in the server's environment"
                .into(),
        );
    }
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.as_str().trim_end_matches('/').to_string())
}

/// A model name as stored: trimmed, `None` when empty.
fn clean_model_name(raw: &str) -> Result<Option<String>, AppError> {
    let name = raw.trim();
    if name.len() > MAX_MODEL_LEN || name.chars().any(char::is_control) {
        return Err(AppError::BadRequest("model name is malformed".into()));
    }
    Ok((!name.is_empty()).then(|| name.to_string()))
}

/// A registry id: lowercase letters, digits, `.`, `_` and `-`, starting with a letter or digit.
fn clean_model_id(raw: &str) -> Result<String, AppError> {
    let id = raw.trim();
    let ok = !id.is_empty()
        && id.len() <= MAX_MODEL_ID_LEN
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
        && id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit());
    if !ok {
        return Err(AppError::BadRequest(format!(
            "model id {id:?} is malformed: use lowercase letters, digits, '.', '_' and '-' (at most {MAX_MODEL_ID_LEN} characters)"
        )));
    }
    Ok(id.to_string())
}

/// Reasoning levels as stored: trimmed, in the order given, without repeats; each a short token
/// as a server would take it in `reasoning_effort` (`none`, `low`, `high`, ...).
fn clean_reasoning_levels(raw: &[String]) -> Result<Vec<String>, AppError> {
    let mut levels: Vec<String> = Vec::new();
    for level in raw {
        let level = level.trim();
        if level.is_empty() {
            continue;
        }
        let ok = level.len() <= MAX_REASONING_LEVEL_LEN
            && level
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        if !ok {
            return Err(AppError::BadRequest(format!(
                "reasoning level {level:?} is malformed: use letters, digits, '_', '-' and '.' (at most {MAX_REASONING_LEVEL_LEN} characters)"
            )));
        }
        if !levels.iter().any(|l| l == level) {
            levels.push(level.to_string());
        }
    }
    if levels.len() > MAX_REASONING_LEVELS {
        return Err(AppError::BadRequest(format!(
            "at most {MAX_REASONING_LEVELS} reasoning levels"
        )));
    }
    Ok(levels)
}

/// The reasoning levels a model server saved by an earlier version most likely takes: DeepSeek V4
/// on vLLM accepts these as `reasoning_effort`; for anything else the admin fills them in.
fn suggested_reasoning_levels(model: &str) -> Vec<String> {
    if model.to_ascii_lowercase().contains("deepseek-v4") {
        ["none", "low", "high", "max"]
            .into_iter()
            .map(String::from)
            .collect()
    } else {
        vec![]
    }
}

/// A URL without the user and password it may carry, for showing and logging.
fn redact_url(raw: &str) -> String {
    match reqwest::Url::parse(raw) {
        Ok(mut url) => {
            let _ = url.set_username("");
            let _ = url.set_password(None);
            url.as_str().trim_end_matches('/').to_string()
        }
        Err(_) => raw.to_string(),
    }
}

/// The `email` claim of an ID token. It comes straight from Google's token endpoint over TLS, so
/// it is read without checking the signature; it is only shown to admins.
fn email_from_id_token(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    claims["email"].as_str().map(String::from)
}


/// The provider a media model's choice names after an admin's change: the address and model
/// sent, else the saved ones; and what becomes of the saved key (see
/// [`Integrations::save_provider_choice`]). Nothing named keeps the saved provider as it is.
fn provider_from(
    saved: &Choice,
    base_url: Option<&str>,
    model: Option<&str>,
    api_key: Option<&str>,
    model_is: &str,
) -> Result<(Option<Remote>, Option<Option<String>>), AppError> {
    if base_url.is_none() && model.is_none() && api_key.is_none() {
        return Ok((saved.remote.clone(), None));
    }
    let base_url = match base_url {
        Some(raw) => normalize_llm_url(raw).map_err(AppError::BadRequest)?,
        None => saved.remote.as_ref().map(|r| r.base_url.clone()).ok_or_else(|| {
            AppError::BadRequest("base_url is missing: the address of the provider's API".into())
        })?,
    };
    let model = match model.map(str::trim) {
        Some(model) if model.is_empty() || model.len() > 200 || model.chars().any(char::is_control) => {
            return Err(AppError::BadRequest("model is missing or malformed".into()))
        }
        Some(model) => model.to_string(),
        None => saved
            .remote
            .as_ref()
            .map(|r| r.model.clone())
            .ok_or_else(|| AppError::BadRequest(format!("model is missing: {model_is}")))?,
    };
    let mut next = Remote { base_url, model, api_key: None };
    // A saved key stays with the host it was saved for, and goes nowhere else.
    let same_host = saved.remote.as_ref().is_some_and(|r| r.host() == next.host());
    let mut key_change = None;
    next.api_key = match api_key.map(str::trim) {
        None if same_host => saved.remote.as_ref().and_then(|r| r.api_key.clone()),
        None | Some("") => {
            key_change = Some(None);
            None
        }
        Some(key) if key.len() > MAX_SECRET_LEN || key.chars().any(char::is_control) => {
            return Err(AppError::BadRequest("api_key is malformed".into()))
        }
        Some(key) => {
            key_change = Some(Some(key.to_string()));
            Some(key.to_string())
        }
    };
    Ok((Some(next), key_change))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_server_addresses_are_normalized_and_redacted() {
        assert_eq!(
            normalize_llm_url(" http://10.0.0.5:8000 ").unwrap(),
            "http://10.0.0.5:8000/v1"
        );
        assert_eq!(
            normalize_llm_url("https://gpu.example/v1/?x=1#y").unwrap(),
            "https://gpu.example/v1"
        );
        assert_eq!(
            normalize_llm_url("http://box:9000/openai/v1").unwrap(),
            "http://box:9000/openai/v1"
        );
        for bad in [
            "",
            "box:8000",
            "ftp://box/v1",
            "http://",
            "file:///etc/passwd",
            "http://user:pw@box:8000/v1",
        ] {
            assert!(normalize_llm_url(bad).is_err(), "{bad}");
        }
        assert_eq!(
            redact_url("http://user:pw@box:8000/v1"),
            "http://box:8000/v1"
        );
    }

    #[test]
    fn model_ids_and_reasoning_levels_are_checked() {
        assert_eq!(
            clean_model_id(" deepseek-v4.flash_1 ").unwrap(),
            "deepseek-v4.flash_1"
        );
        for bad in ["", "Deep", "-a", "a b", "a/b", &"x".repeat(65)] {
            assert!(clean_model_id(bad).is_err(), "{bad:?}");
        }
        let levels =
            clean_reasoning_levels(&["none".into(), " high ".into(), "".into(), "none".into()])
                .unwrap();
        assert_eq!(levels, ["none", "high"]);
        assert!(clean_reasoning_levels(&["hi gh".into()]).is_err());
        assert_eq!(
            suggested_reasoning_levels("deepseek-ai/DeepSeek-V4-Flash"),
            ["none", "low", "high", "max"]
        );
        assert!(suggested_reasoning_levels("gpt-oss-120b").is_empty());
    }

    #[test]
    fn the_email_is_read_from_the_id_token() {
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"email":"ana@example.com","sub":"1"}"#);
        assert_eq!(
            email_from_id_token(&format!("h.{payload}.sig")).as_deref(),
            Some("ana@example.com")
        );
        assert_eq!(email_from_id_token("garbage"), None);
        assert_eq!(email_from_id_token("a.!!!.c"), None);
    }
}
