//! A small client for the cedar HTTP API.

use crate::error::AppError;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;
use uuid::Uuid;

/// The parts of a cedar run this service uses.
#[derive(Debug, Clone, Deserialize)]
pub struct RemoteRun {
    pub id: Uuid,
    pub status: String,
    pub final_text: Option<String>,
    pub error: Option<String>,
    /// Why a completed run stopped: `end_turn`, `max_tokens`, or `ask_user` when it is waiting
    /// for the user's answer.
    #[serde(default)]
    pub stop_reason: Option<String>,
}

pub fn is_terminal(status: &str) -> bool {
    !matches!(status, "queued" | "running")
}

#[derive(Clone)]
pub struct CedarClient {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
    /// The user the requests are for (`X-Cedar-User`); `None` for this service's own key, which
    /// is also who the primary user's runs, memories and records belong to.
    user: Option<Uuid>,
}

/// The header that names the user a request is for. cedar takes it from a key in its
/// `CEDAR_SERVICE_KEYS` only.
pub const USER_HEADER: &str = "x-cedar-user";
/// The header that says who an unlock attempt comes from, so that one who guesses doesn't make
/// everybody else wait. cedar takes it from the keys that may have this database's key.
const SOURCE_HEADER: &str = "x-cedar-attempt-from";

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Encrypting or opening a memory export derives its key slowly on purpose, and an import then
/// writes every row.
const MEMORY_FILE_TIMEOUT: Duration = Duration::from_secs(120);
/// Calls that reach an MCP server through cedar (probe, save, check again): cedar gives the server
/// 20 seconds to connect and 20 more to list its tools.
const MCP_SLOW_TIMEOUT: Duration = Duration::from_secs(60);
/// A dictated recording: the wait for the one before it, and its own three minutes at most.
const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(400);
/// A tool called outside a run may start a container first, and may have to wait for a slot.
const TOOL_CALL_TIMEOUT: Duration = Duration::from_secs(300);
/// Starting a run with attachments sends up to tens of MB that cedar decodes before answering.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(120);
/// Approving a held call makes it while the request waits: as long as a tool may take.
const HELD_TIMEOUT: Duration = Duration::from_secs(300);
/// Installing a community tool includes `pip install` of its packages.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(900);

/// A file sent with a message, as cedar's `POST /v1/runs` takes it: standard base64, no prefix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    pub name: String,
    pub media_type: String,
    pub data: String,
}

impl CedarClient {
    pub fn new(base_url: &str, api_key: &str) -> anyhow::Result<Self> {
        // No overall timeout on the client: event streams stay open for the whole run.
        let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).build()?;
        Ok(Self { http, base_url: base_url.trim_end_matches('/').to_string(), api_key: api_key.to_string(), user: None })
    }

    /// The same client, for `user`'s runs, memories and records (`None`: the key's own).
    pub fn as_user(&self, user: Option<Uuid>) -> Self {
        Self { user, ..self.clone() }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/v1{path}", self.base_url)
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<reqwest::Response, AppError> {
        let req = match self.user {
            Some(user) => req.header(USER_HEADER, user.to_string()),
            None => req,
        };
        let resp = req
            .bearer_auth(&self.api_key)
            .send()
            .await
            .map_err(|e| AppError::BadGateway(format!("could not reach cedar: {e}")))?;
        if resp.status().is_success() {
            return Ok(resp);
        }
        Err(upstream_error(resp).await)
    }

    async fn json<T: for<'de> Deserialize<'de>>(&self, req: reqwest::RequestBuilder) -> Result<T, AppError> {
        self.json_within(req, REQUEST_TIMEOUT).await
    }

    async fn json_within<T: for<'de> Deserialize<'de>>(&self, req: reqwest::RequestBuilder, timeout: Duration) -> Result<T, AppError> {
        self.send(req.timeout(timeout))
            .await?
            .json()
            .await
            .map_err(|e| AppError::BadGateway(format!("unreadable response from cedar: {e}")))
    }

    /// Start a run. With `opts.parent`, it continues that run's conversation and sandbox workspace.
    pub async fn create_run(&self, prompt: &str, opts: &RunOptions<'_>) -> Result<RemoteRun, AppError> {
        let mut body = json!({ "prompt": prompt });
        if let Some(m) = opts.model {
            body["model"] = json!(m);
        }
        if let Some(r) = opts.reasoning {
            body["reasoning"] = json!(r);
        }
        if let Some(s) = opts.system {
            body["system"] = json!(s);
        }
        if let Some(n) = opts.max_turns {
            body["max_turns"] = json!(n);
        }
        if let Some(t) = opts.tools {
            body["tools"] = json!(t);
        }
        if let Some(p) = opts.parent {
            body["parent_id"] = Value::String(p.to_string());
        }
        if let Some(p) = opts.plan {
            body["plan"] = json!(p);
        }
        if let Some(p) = opts.plan_confirm {
            body["plan_confirm"] = json!(p);
        }
        if opts.interactive {
            body["interactive"] = json!(true);
        }
        if opts.hold_writes {
            body["hold_writes"] = json!(true);
        }
        // Only when asked for: a cedar from before guide runs refuses the field, which is right,
        // since it would do the thing instead of showing how.
        if let Some((how, display)) = opts.on_screen {
            body[match how {
                OnScreen::Guide => "guide",
                OnScreen::Operate => "operate",
            }] = json!(true);
            if let Some(display) = display {
                body["guide_display"] = json!(display);
            }
        }
        // Only when asked for: a cedar from before private runs refuses the field, which is
        // right, since it would remember the conversation.
        if opts.private {
            body["private"] = json!(true);
        }
        if let Some(l) = opts.locale {
            body["locale"] = json!(l);
        }
        if let Some(z) = opts.timezone {
            body["timezone"] = json!(z);
        }
        if let Some(s) = opts.skills.filter(|s| !s.is_empty()) {
            body["skills"] = json!(s);
        }
        let mut timeout = REQUEST_TIMEOUT;
        if let Some(a) = opts.attachments.filter(|a| !a.is_empty()) {
            body["attachments"] = json!(a);
            timeout = UPLOAD_TIMEOUT;
        }
        self.json_within(self.http.post(self.url("/runs")).json(&body), timeout).await
    }

    /// The skills cedar has, each with whether this user has it on (`GET /v1/skills`). A cedar
    /// from before skills has none: `{enabled: false, skills: []}`.
    pub async fn skills(&self) -> Result<Value, AppError> {
        match self.json(self.http.get(self.url("/skills"))).await {
            Err(AppError::Upstream { status: StatusCode::NOT_FOUND, .. }) => Ok(json!({ "enabled": false, "skills": [] })),
            other => other,
        }
    }

    /// One skill with its instructions (`GET /v1/skills/{name}`).
    pub async fn skill(&self, name: &str) -> Result<Value, AppError> {
        self.json(self.http.get(self.url(&format!("/skills/{}", segment(name)?)))).await
    }

    /// Switch a skill on or off for this user (`PUT /v1/skills/{name}`).
    pub async fn set_skill(&self, name: &str, enabled: bool) -> Result<Value, AppError> {
        self.json(self.http.put(self.url(&format!("/skills/{}", segment(name)?))).json(&json!({ "enabled": enabled }))).await
    }

    /// Write a new skill into cedar's skills folder (`POST /v1/admin/skills`, an admin key's).
    pub async fn create_skill(&self, body: &Value) -> Result<Value, AppError> {
        admin(self.json(self.http.post(self.url("/admin/skills")).json(body)).await)
    }

    /// Change a skill's description and instructions (`PUT /v1/admin/skills/{name}`).
    pub async fn edit_skill(&self, name: &str, body: &Value) -> Result<Value, AppError> {
        admin(self.json(self.http.put(self.url(&format!("/admin/skills/{}", segment(name)?))).json(body)).await)
    }

    /// Delete a skill (`DELETE /v1/admin/skills/{name}`): cedar moves its folder to `.deleted/`.
    pub async fn delete_skill(&self, name: &str) -> Result<Value, AppError> {
        admin(self.json(self.http.delete(self.url(&format!("/admin/skills/{}", segment(name)?)))).await)
    }

    /// The tool groups cedar offers: `{groups: [{id, label, available, reason?, tools}]}`.
    pub async fn tools(&self) -> Result<Value, AppError> {
        self.json(self.http.get(self.url("/tools"))).await
    }

    /// Call one tool outside a run (`POST /v1/tools/{name}/call`): `{output, is_error, json?,
    /// truncated}`. For the triggers that watch something; no model is involved.
    pub async fn call_tool(&self, name: &str, input: &Value) -> Result<Value, AppError> {
        let req = self.http.post(self.url(&format!("/tools/{}/call", segment(name)?))).json(&serde_json::json!({ "input": input }));
        self.json_within(req, TOOL_CALL_TIMEOUT).await
    }

    /// cedar's defaults for runs: `{model, model_id, system, max_turns_cap, attachments}`.
    pub async fn defaults(&self) -> Result<Value, AppError> {
        self.json(self.http.get(self.url("/defaults"))).await
    }

    /// The models cedar has registered, in picker order: each
    /// `{id, label, model, reasoning_levels, default_reasoning, is_default}`.
    pub async fn models(&self) -> Result<Vec<Value>, AppError> {
        Ok(self.model_listing().await?.0)
    }

    /// The registered models, and whether users choose among them (cedar's `model_selection`
    /// setting). Off, cedar chooses the model of every run that names none, by the models'
    /// sizes, and this service names none. A cedar from before the setting has users choose.
    pub async fn model_listing(&self) -> Result<(Vec<Value>, bool), AppError> {
        let body: Value = self.json(self.http.get(self.url("/models"))).await?;
        let selection = body["model_selection"].as_bool().unwrap_or(true);
        Ok((body["models"].as_array().cloned().unwrap_or_default(), selection))
    }

    /// What cedar's runs remember about the user (`GET /v1/memory`): `{items, limits}`. `None` from
    /// a cedar from before memory, which doesn't know the route.
    pub async fn memory(&self, query: &[(&str, &str)]) -> Result<Option<Value>, AppError> {
        match self.json(self.http.get(self.url("/memory")).query(query)).await {
            Err(AppError::Upstream { status: StatusCode::NOT_FOUND, .. }) => Ok(None),
            other => other.map(Some),
        }
    }

    /// Memory as a network (`GET /v1/memory/graph`): `{nodes, edges, total, left_out}`. `None`
    /// from a cedar from before the graph. An older one with memory takes `graph` for a memory's
    /// id and answers 404 as well.
    pub async fn memory_graph(&self, query: &[(&str, &str)]) -> Result<Option<Value>, AppError> {
        match self.json(self.http.get(self.url("/memory/graph")).query(query)).await {
            Err(AppError::Upstream { status: StatusCode::NOT_FOUND, .. }) => Ok(None),
            other => other.map(Some),
        }
    }

    /// Remember something by hand (`{text, kind?, pinned?, valid_until?}`); cedar answers with the item.
    pub async fn add_memory(&self, body: &Value) -> Result<Value, AppError> {
        self.json(self.http.post(self.url("/memory")).json(body)).await
    }

    /// Change one memory (`{text?, kind?, pinned?, archived?, valid_until?}`); cedar answers with the item.
    pub async fn patch_memory(&self, id: Uuid, body: &Value) -> Result<Value, AppError> {
        self.json(self.http.patch(self.url(&format!("/memory/{id}"))).json(body)).await
    }

    /// A memory's versions and audit rows.
    pub async fn memory_history(&self, id: Uuid) -> Result<Value, AppError> {
        self.json(self.http.get(self.url(&format!("/memory/{id}/history")))).await
    }

    /// The profile cedar keeps of the user (`{profile}`), `None` from a cedar from before profiles.
    pub async fn memory_profile(&self) -> Result<Option<Value>, AppError> {
        match self.json(self.http.get(self.url("/memory/profile"))).await {
            Err(AppError::Upstream { status: StatusCode::NOT_FOUND, .. }) => Ok(None),
            other => other.map(Some),
        }
    }

    /// Write the profile by hand; an empty text clears it.
    pub async fn set_memory_profile(&self, text: &str) -> Result<Value, AppError> {
        self.json(self.http.put(self.url("/memory/profile")).json(&json!({ "text": text }))).await
    }

    /// Everything cedar remembers, for a backup: a file encrypted to `passphrase` (armored age).
    pub async fn memory_export(&self, passphrase: &str) -> Result<String, AppError> {
        let req = self.http.post(self.url("/memory/export")).json(&json!({ "passphrase": passphrase }));
        self.send(req.timeout(MEMORY_FILE_TIMEOUT))
            .await?
            .text()
            .await
            .map_err(|e| AppError::BadGateway(format!("unreadable response from cedar: {e}")))
    }

    /// Bring an encrypted export back; cedar answers `{added, archived}`.
    pub async fn memory_import(&self, encrypted: &str, passphrase: &str) -> Result<Value, AppError> {
        let req = self.http.post(self.url("/memory/import")).json(&json!({ "encrypted": encrypted, "passphrase": passphrase }));
        self.json_within(req, MEMORY_FILE_TIMEOUT).await
    }

    /// Tell cedar what the person thought of a run (`"up"`, `"down"` or `None`), which promotes
    /// or archives what it learned from it. A cedar from before feedback doesn't know the route;
    /// that is fine.
    pub async fn run_feedback(&self, run_id: Uuid, rating: Option<&str>) -> Result<(), AppError> {
        match self
            .send(self.http.post(self.url(&format!("/runs/{run_id}/feedback"))).json(&json!({ "rating": rating })).timeout(REQUEST_TIMEOUT))
            .await
        {
            Ok(_) | Err(AppError::Upstream { status: StatusCode::NOT_FOUND, .. }) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Forget one memory; a 404 means it isn't there (any more).
    pub async fn delete_memory(&self, id: Uuid) -> Result<(), AppError> {
        self.send(self.http.delete(self.url(&format!("/memory/{id}"))).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }

    /// Forget everything cedar's runs remember about the user.
    pub async fn delete_all_memory(&self) -> Result<(), AppError> {
        self.send(self.http.delete(self.url("/memory")).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }

    /// The record sets cedar's runs keep for the user (`GET /v1/records`): `{sets, limits}`.
    /// `None` from a cedar from before records, which doesn't know the route.
    pub async fn records(&self) -> Result<Option<Value>, AppError> {
        match self.json(self.http.get(self.url("/records"))).await {
            Err(AppError::Upstream { status: StatusCode::NOT_FOUND, .. }) => Ok(None),
            other => other.map(Some),
        }
    }

    /// What cedar sent to outside APIs for the user (`GET /v1/egress`): `{calls, next_before,
    /// recording, keep_days}`. `None` from a cedar from before the records.
    pub async fn egress(&self, before: Option<i64>, limit: u32) -> Result<Option<Value>, AppError> {
        let mut req = self.http.get(self.url("/egress")).query(&[("limit", limit)]);
        if let Some(before) = before {
            req = req.query(&[("before", before)]);
        }
        match self.json(req).await {
            Err(AppError::Upstream { status: StatusCode::NOT_FOUND, .. }) => Ok(None),
            other => other.map(Some),
        }
    }

    /// Forget them; a cedar from before the records has none.
    pub async fn clear_egress(&self) -> Result<(), AppError> {
        match self.send(self.http.delete(self.url("/egress")).timeout(REQUEST_TIMEOUT)).await {
            Ok(_) | Err(AppError::Upstream { status: StatusCode::NOT_FOUND, .. }) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Switch a tool off or back on for the user (`PUT /v1/tools/{name}/off`): `{name, off}`.
    pub async fn set_tool_off(&self, name: &str, off: bool) -> Result<Value, AppError> {
        self.json(self.http.put(self.url(&format!("/tools/{}/off", segment(name)?))).json(&json!({ "off": off }))).await
    }

    /// One set with all its records (`GET /v1/records/{name}`): `{set, records}`.
    pub async fn record_set(&self, name: &str) -> Result<Value, AppError> {
        self.json(self.http.get(self.url(&format!("/records/{}", segment(name)?)))).await
    }

    /// Delete one set; a 404 means it isn't there (any more).
    pub async fn delete_record_set(&self, name: &str) -> Result<(), AppError> {
        self.send(self.http.delete(self.url(&format!("/records/{}", segment(name)?))).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }

    /// Delete every set cedar's runs keep for the user.
    pub async fn delete_all_records(&self) -> Result<(), AppError> {
        self.send(self.http.delete(self.url("/records")).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }

    /// The user's saved actions (`GET /v1/actions`): `{actions, limits, recording, secrets, ...}`.
    /// `None` from a cedar from before actions, which doesn't know the route.
    pub async fn actions(&self) -> Result<Option<Value>, AppError> {
        match self.json(self.http.get(self.url("/actions"))).await {
            Err(AppError::Upstream { status: StatusCode::NOT_FOUND, .. }) => Ok(None),
            other => other.map(Some),
        }
    }

    pub async fn action(&self, id: Uuid) -> Result<Value, AppError> {
        self.json(self.http.get(self.url(&format!("/actions/{id}")))).await
    }

    /// The pictures kept with an action (`GET /v1/actions/{id}/frames`).
    pub async fn action_frames(&self, id: Uuid) -> Result<Value, AppError> {
        self.json(self.http.get(self.url(&format!("/actions/{id}/frames")))).await
    }

    /// The steps a model reads from a screen recording (`POST /v1/actions/draft`). One model
    /// call over a video or dozens of images, so it gets the time a tool call gets.
    pub async fn draft_action(&self, recording: &Value) -> Result<Value, AppError> {
        self.json_within(self.http.post(self.url("/actions/draft")).json(recording), TOOL_CALL_TIMEOUT).await
    }

    /// Save a new action, or with `id` change that one.
    pub async fn save_action(&self, id: Option<Uuid>, action: &Value) -> Result<Value, AppError> {
        let req = match id {
            Some(id) => self.http.put(self.url(&format!("/actions/{id}"))),
            None => self.http.post(self.url("/actions")),
        };
        self.json(req.json(action)).await
    }

    pub async fn delete_action(&self, id: Uuid) -> Result<(), AppError> {
        self.send(self.http.delete(self.url(&format!("/actions/{id}"))).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }

    // -- saved credentials (cedar keeps them; see cedar's src/credentials) -----------------------

    /// A request to `/v1/credentials{path}` for the user. What cedar answers comes back as it
    /// is: it never holds a value.
    pub async fn credentials_call(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value, AppError> {
        let mut req = self.http.request(method, self.url(&format!("/credentials{path}"))).timeout(REQUEST_TIMEOUT);
        if let Some(body) = body {
            req = req.json(body);
        }
        let resp = self.send(req).await?;
        Ok(resp.json().await.unwrap_or(Value::Null))
    }

    /// A credential's values, for what unlocks cedar (`proof`). Wrong ones count for this client's
    /// user, as in [`Self::vault_call`], so guessing here locks nobody else out.
    pub async fn reveal_credential(&self, id: Uuid, proof: &Value) -> Result<Value, AppError> {
        let source = format!("user {}", self.user.map_or_else(|| "primary".to_string(), |user| user.to_string()));
        let req = self.http.post(self.url(&format!("/credentials/{id}/reveal"))).header(SOURCE_HEADER, source).timeout(REQUEST_TIMEOUT).json(proof);
        self.json(req).await
    }

    // -- speech to text (cedar runs it; see cedar's src/media/speech) ----------------------------

    /// Where recordings are written down, and how far the download for this computer is.
    pub async fn speech(&self) -> Result<Value, AppError> {
        self.json(self.http.get(self.url("/speech"))).await
    }

    /// Chooses where recordings are written down, as the Settings page sent it; cedar checks a
    /// provider by asking it for its models first. The status says whether a download was
    /// started (`202`).
    pub async fn set_speech(&self, spec: &Value) -> Result<(StatusCode, Value), AppError> {
        let req = self.http.put(self.url("/admin/speech")).json(spec);
        let resp = admin(self.send(req.timeout(REQUEST_TIMEOUT)).await)?;
        let status = resp.status();
        let body = resp.json().await.map_err(|e| AppError::BadGateway(format!("unreadable response from cedar: {e}")))?;
        Ok((status, body))
    }

    /// Deletes what was downloaded for this computer (and turns that off, if it was chosen).
    pub async fn remove_speech(&self) -> Result<Value, AppError> {
        admin(self.json(self.http.delete(self.url("/admin/speech"))).await)
    }

    // -- image generation (cedar runs it; see cedar's src/media/images) --------------------------

    /// Where the agent's pictures are made, if anywhere.
    pub async fn images(&self) -> Result<Value, AppError> {
        self.json(self.http.get(self.url("/images"))).await
    }

    /// Chooses where; cedar asks a provider for its models first, hence the model routes' limit.
    /// The status says whether a download was started (`202`).
    pub async fn set_images(&self, spec: &Value) -> Result<(StatusCode, Value), AppError> {
        let req = self.http.put(self.url("/admin/images")).json(spec);
        let resp = admin(self.send(req.timeout(REQUEST_TIMEOUT)).await)?;
        let status = resp.status();
        let body = resp.json().await.map_err(|e| AppError::BadGateway(format!("unreadable response from cedar: {e}")))?;
        Ok((status, body))
    }

    /// Deletes the image model downloaded for this computer.
    pub async fn remove_local_images(&self) -> Result<Value, AppError> {
        admin(self.json(self.http.delete(self.url("/admin/images/local"))).await)
    }

    // -- text to speech (cedar runs it; see cedar's src/media/tts) -------------------------------

    /// Where the agent has text read aloud, if anywhere.
    pub async fn tts(&self) -> Result<Value, AppError> {
        self.json(self.http.get(self.url("/tts"))).await
    }

    /// Chooses where, and the voice; cedar asks a provider for its models first. The status says
    /// whether a download was started (`202`).
    pub async fn set_tts(&self, spec: &Value) -> Result<(StatusCode, Value), AppError> {
        let req = self.http.put(self.url("/admin/tts")).json(spec);
        let resp = admin(self.send(req.timeout(REQUEST_TIMEOUT)).await)?;
        let status = resp.status();
        let body = resp.json().await.map_err(|e| AppError::BadGateway(format!("unreadable response from cedar: {e}")))?;
        Ok((status, body))
    }

    /// Has a piece of a text read aloud. It waits its turn and the model is loaded for each, hence
    /// the long limit.
    pub async fn speak(&self, body: &Value) -> Result<reqwest::Response, AppError> {
        let req = self.http.post(self.url("/tts/speak")).json(body).timeout(TRANSCRIBE_TIMEOUT);
        let resp = req.bearer_auth(&self.api_key).send().await.map_err(|e| AppError::BadGateway(format!("could not reach cedar: {e}")))?;
        if resp.status() == StatusCode::BAD_GATEWAY {
            // The speech program or the provider failed; cedar says why, for the person.
            let body: Value = resp.json().await.unwrap_or(Value::Null);
            return Err(AppError::Unavailable(body["error"]["message"].as_str().unwrap_or("the text could not be read aloud").to_string()));
        }
        if !resp.status().is_success() {
            return Err(upstream_error(resp).await);
        }
        Ok(resp)
    }

    /// Deletes the text-to-speech model downloaded for this computer.
    pub async fn remove_local_tts(&self) -> Result<Value, AppError> {
        admin(self.json(self.http.delete(self.url("/admin/tts/local"))).await)
    }

    /// Has a dictated WAV recording written down. A recording waits its turn and the model is
    /// loaded for each, hence the long limit.
    pub async fn transcribe(&self, recording: Vec<u8>) -> Result<Value, AppError> {
        let req = self.http.post(self.url("/speech/transcribe")).header("content-type", "audio/wav").body(recording).timeout(TRANSCRIBE_TIMEOUT);
        let req = match self.user {
            Some(user) => req.header(USER_HEADER, user.to_string()),
            None => req,
        };
        let resp = req.bearer_auth(&self.api_key).send().await.map_err(|e| AppError::BadGateway(format!("could not reach cedar: {e}")))?;
        if resp.status() == StatusCode::BAD_GATEWAY {
            // The speech program failed; cedar says why, for the person.
            let body: Value = resp.json().await.unwrap_or(Value::Null);
            return Err(AppError::Unavailable(body["error"]["message"].as_str().unwrap_or("the speech program failed").to_string()));
        }
        if !resp.status().is_success() {
            return Err(upstream_error(resp).await);
        }
        resp.json().await.map_err(|e| AppError::BadGateway(format!("unreadable response from cedar: {e}")))
    }

    // -- admin: integrations (needs CEDAR_API_KEY to be one of cedar's CEDAR_ADMIN_KEYS) --------

    pub async fn integrations(&self) -> Result<Value, AppError> {
        admin(self.json(self.http.get(self.url("/admin/integrations"))).await)
    }

    /// Choose the engine `web_search` uses (`searxng`, `linkup` or `brave`); cedar answers with the
    /// integrations status, as it does once an engine is set up.
    pub async fn set_search_engine(&self, engine: &str) -> Result<Value, AppError> {
        let req = self.http.put(self.url("/admin/integrations/web-search")).json(&json!({ "engine": engine }));
        admin(self.json(req).await)
    }

    pub async fn set_searxng_url(&self, url: &str) -> Result<Value, AppError> {
        let req = self.http.put(self.url("/admin/integrations/searxng")).json(&json!({ "url": url }));
        admin(self.json(req).await)
    }

    pub async fn remove_searxng_url(&self) -> Result<(), AppError> {
        let req = self.http.delete(self.url("/admin/integrations/searxng")).timeout(REQUEST_TIMEOUT);
        admin(self.send(req).await.map(drop))
    }

    pub async fn set_linkup_key(&self, api_key: &str) -> Result<Value, AppError> {
        let req = self.http.put(self.url("/admin/integrations/linkup")).json(&json!({ "api_key": api_key }));
        admin(self.json(req).await)
    }

    pub async fn remove_linkup_key(&self) -> Result<(), AppError> {
        let req = self.http.delete(self.url("/admin/integrations/linkup")).timeout(REQUEST_TIMEOUT);
        admin(self.send(req).await.map(drop))
    }

    pub async fn set_brave_key(&self, api_key: &str) -> Result<Value, AppError> {
        let req = self.http.put(self.url("/admin/integrations/brave")).json(&json!({ "api_key": api_key }));
        admin(self.json(req).await)
    }

    /// The registered models as admins see them (server address, whether a key is saved, what
    /// the server listed).
    pub async fn models_admin(&self) -> Result<Value, AppError> {
        admin(self.json(self.http.get(self.url("/admin/models"))).await)
    }

    /// The models a server lists, before registering one. `query` is cedar's `{base_url,
    /// api_key?, id?}`, passed through as it is.
    pub async fn server_models(&self, query: &Value) -> Result<Value, AppError> {
        let req = self.http.post(self.url("/admin/server-models")).json(query);
        admin(self.json(req).await)
    }

    /// Register a model or change one. `spec` is cedar's `{base_url, model, label?, api_key?,
    /// reasoning_levels?, default_reasoning?, is_default?}`, passed through as it is.
    pub async fn set_model(&self, id: &str, spec: &Value) -> Result<Value, AppError> {
        let req = self.http.put(self.url(&format!("/admin/models/{}", segment(id)?))).json(spec);
        admin(self.json(req).await)
    }

    /// What a registered model's server reports about itself (`{available, ...}`; llama.cpp's
    /// speed and token counts).
    pub async fn model_stats(&self, id: &str) -> Result<Value, AppError> {
        admin(self.json(self.http.get(self.url(&format!("/admin/models/{}/stats", segment(id)?)))).await)
    }

    /// cedar's server-wide settings: `{max_image_side, sandbox_idle_minutes, defaults}`.
    pub async fn server_settings(&self) -> Result<Value, AppError> {
        admin(self.json(self.http.get(self.url("/admin/settings"))).await)
    }

    /// Change cedar's server-wide settings. `body` is cedar's `{max_image_side?,
    /// sandbox_idle_minutes?}`, passed through.
    pub async fn set_server_settings(&self, body: &Value) -> Result<Value, AppError> {
        let req = self.http.put(self.url("/admin/settings")).json(body);
        admin(self.json(req).await)
    }

    pub async fn remove_model(&self, id: &str) -> Result<(), AppError> {
        let req = self.http.delete(self.url(&format!("/admin/models/{}", segment(id)?))).timeout(REQUEST_TIMEOUT);
        admin(self.send(req).await.map(drop))
    }

    pub async fn remove_brave_key(&self) -> Result<(), AppError> {
        let req = self.http.delete(self.url("/admin/integrations/brave")).timeout(REQUEST_TIMEOUT);
        admin(self.send(req).await.map(drop))
    }

    pub async fn set_bestbuy_key(&self, api_key: &str) -> Result<Value, AppError> {
        let req = self.http.put(self.url("/admin/integrations/bestbuy")).json(&json!({ "api_key": api_key }));
        admin(self.json(req).await)
    }

    pub async fn remove_bestbuy_key(&self) -> Result<(), AppError> {
        let req = self.http.delete(self.url("/admin/integrations/bestbuy")).timeout(REQUEST_TIMEOUT);
        admin(self.send(req).await.map(drop))
    }

    /// Save a SerpApi key for `search_flights`; cedar checks it first and answers with the
    /// integrations status.
    pub async fn set_serpapi_key(&self, api_key: &str) -> Result<Value, AppError> {
        let req = self.http.put(self.url("/admin/integrations/serpapi")).json(&json!({ "api_key": api_key }));
        admin(self.json(req).await)
    }

    pub async fn remove_serpapi_key(&self) -> Result<(), AppError> {
        let req = self.http.delete(self.url("/admin/integrations/serpapi")).timeout(REQUEST_TIMEOUT);
        admin(self.send(req).await.map(drop))
    }

    /// Save a Slack bot token for the `slack_*` tools; cedar checks it with Slack first and
    /// answers with the integrations status.
    pub async fn set_slack_token(&self, token: &str) -> Result<Value, AppError> {
        let req = self.http.put(self.url("/admin/integrations/slack")).json(&json!({ "api_key": token }));
        admin(self.json(req).await)
    }

    pub async fn remove_slack_token(&self) -> Result<(), AppError> {
        let req = self.http.delete(self.url("/admin/integrations/slack")).timeout(REQUEST_TIMEOUT);
        admin(self.send(req).await.map(drop))
    }

    /// An admin call about MCP servers: `/v1/admin/mcp` and `segments` after it, each encoded
    /// (a server's tool may be named with `/`, `.` or spaces). Probing, saving and checking a
    /// server again reach it, so they get longer. A reply without a body is `null`.
    pub async fn mcp_admin(
        &self,
        method: reqwest::Method,
        segments: &[&str],
        body: Option<&Value>,
    ) -> Result<Value, AppError> {
        let mut url = reqwest::Url::parse(&self.url("/admin/mcp"))
            .map_err(|e| AppError::BadGateway(format!("bad cedar URL: {e}")))?;
        for s in segments {
            segment(s)?;
        }
        if !segments.is_empty() {
            url.path_segments_mut()
                .map_err(|_| AppError::BadGateway("bad cedar URL".into()))?
                .extend(segments);
        }
        // Signing in finds the authorization server, or trades the code and lists the tools.
        let slow = method == reqwest::Method::PUT
            || segments.first() == Some(&"probe")
            || matches!(segments.last(), Some(&("refresh" | "authorize" | "callback")));
        let mut req = self.http.request(method, url).timeout(if slow { MCP_SLOW_TIMEOUT } else { REQUEST_TIMEOUT });
        if let Some(body) = body {
            req = req.json(body);
        }
        let resp = admin(self.send(req).await)?;
        if resp.status() == StatusCode::NO_CONTENT {
            return Ok(Value::Null);
        }
        resp.json().await.map_err(|e| AppError::BadGateway(format!("unreadable response from cedar: {e}")))
    }

    /// Save the Google OAuth client "Connect Google" goes through; cedar checks it with Google
    /// first and answers with the integrations status.
    pub async fn set_google_client(&self, client_id: &str, client_secret: &str) -> Result<Value, AppError> {
        let req = self
            .http
            .put(self.url("/admin/integrations/google/client"))
            .json(&json!({ "client_id": client_id, "client_secret": client_secret }));
        admin(self.json(req).await)
    }

    /// Forget the saved Google OAuth client, and with it the account it connected.
    pub async fn remove_google_client(&self) -> Result<(), AppError> {
        let req = self.http.delete(self.url("/admin/integrations/google/client")).timeout(REQUEST_TIMEOUT);
        admin(self.send(req).await.map(drop))
    }

    /// The Google sign-in URL for "Connect Google"; Google sends the browser back to `redirect_uri`.
    pub async fn google_authorize(&self, redirect_uri: &str) -> Result<String, AppError> {
        let req = self.http.post(self.url("/admin/integrations/google/authorize")).json(&json!({ "redirect_uri": redirect_uri }));
        let resp: Value = admin(self.json(req).await)?;
        resp["url"].as_str().map(String::from).ok_or_else(|| AppError::BadGateway("cedar returned no sign-in URL".into()))
    }

    /// Finish a "Connect Google", the server's account or a user's own: the `state` cedar issued
    /// says which, so this needs no user (Google sends the browser back without their token).
    pub async fn google_callback(&self, state: &str, code: &str) -> Result<Value, AppError> {
        let req = self.http.post(self.url("/google/callback")).json(&json!({ "state": state, "code": code }));
        admin(self.json(req).await)
    }

    /// The Google account this client's user connected themselves: `{available, reason,
    /// services, connected, account?, scopes?, missing_scopes?, server}`. `server` is set for the
    /// key itself (the primary user), whose runs use the server's account.
    pub async fn own_google(&self) -> Result<Value, AppError> {
        self.json(self.http.get(self.url("/google"))).await
    }

    /// Start connecting the user's own Google account: the URL to send their browser to.
    pub async fn own_google_authorize(&self, redirect_uri: &str) -> Result<String, AppError> {
        let req = self.http.post(self.url("/google/authorize")).json(&json!({ "redirect_uri": redirect_uri }));
        let resp: Value = self.json(req).await?;
        resp["url"].as_str().map(String::from).ok_or_else(|| AppError::BadGateway("cedar returned no sign-in URL".into()))
    }

    /// Start connecting another Google account beside the main one, the user's own or (`server`) the
    /// server's: the URL to send the browser to. `add` is `{label, client_id?, client_secret?}`, or
    /// `{id}` for one to sign in to again.
    pub async fn google_authorize_more(&self, server: bool, mut add: Value, redirect_uri: &str) -> Result<String, AppError> {
        let path = if server { "/admin/integrations/google/accounts/authorize" } else { "/google/accounts/authorize" };
        add["redirect_uri"] = json!(redirect_uri);
        let answer: Result<Value, AppError> = self.json(self.http.post(self.url(path)).json(&add)).await;
        let resp = if server { admin(answer)? } else { answer? };
        resp["url"].as_str().map(String::from).ok_or_else(|| AppError::BadGateway("cedar returned no sign-in URL".into()))
    }

    /// Disconnect one of those accounts; `id` is a checked path segment.
    pub async fn remove_more_google(&self, server: bool, id: &str) -> Result<(), AppError> {
        let path = if server { "/admin/integrations/google/accounts" } else { "/google/accounts" };
        let sent = self.send(self.http.delete(self.url(&format!("{path}/{id}"))).timeout(REQUEST_TIMEOUT)).await.map(drop);
        if server { admin(sent) } else { sent }
    }

    /// Disconnect the user's own Google account.
    pub async fn remove_own_google(&self) -> Result<(), AppError> {
        self.send(self.http.delete(self.url("/google")).timeout(REQUEST_TIMEOUT)).await.map(drop)
    }

    /// The Slack account this client's user connected themselves (the key itself, for the primary
    /// user): `{available, reason, connected, team?, user?, scopes?, missing_scopes?}`.
    pub async fn own_slack(&self) -> Result<Value, AppError> {
        self.json(self.http.get(self.url("/slack"))).await
    }

    /// Start connecting it: the URL to send their browser to.
    pub async fn own_slack_authorize(&self, redirect_uri: &str) -> Result<String, AppError> {
        let req = self.http.post(self.url("/slack/authorize")).json(&json!({ "redirect_uri": redirect_uri }));
        let resp: Value = self.json(req).await?;
        resp["url"].as_str().map(String::from).ok_or_else(|| AppError::BadGateway("cedar returned no sign-in URL".into()))
    }

    /// Finish connecting it: the `state` cedar issued says whose it is, so this needs no user.
    pub async fn slack_callback(&self, state: &str, code: &str) -> Result<Value, AppError> {
        self.json(self.http.post(self.url("/slack/callback")).json(&json!({ "state": state, "code": code }))).await
    }

    pub async fn remove_own_slack(&self) -> Result<(), AppError> {
        self.send(self.http.delete(self.url("/slack")).timeout(REQUEST_TIMEOUT)).await.map(drop)
    }

    /// Save the Slack app people connect their own accounts through; cedar checks it with Slack
    /// first and answers with the integrations status.
    pub async fn set_slack_client(&self, client_id: &str, client_secret: &str) -> Result<Value, AppError> {
        let req = self
            .http
            .put(self.url("/admin/integrations/slack/client"))
            .json(&json!({ "client_id": client_id, "client_secret": client_secret }));
        admin(self.json(req).await)
    }

    /// Forget that Slack app, and with it every account connected through it.
    pub async fn remove_slack_client(&self) -> Result<(), AppError> {
        let req = self.http.delete(self.url("/admin/integrations/slack/client")).timeout(REQUEST_TIMEOUT);
        admin(self.send(req).await.map(drop))
    }

    pub async fn remove_google(&self) -> Result<(), AppError> {
        let req = self.http.delete(self.url("/admin/integrations/google")).timeout(REQUEST_TIMEOUT);
        admin(self.send(req).await.map(drop))
    }

    // -- admin: personal and community tools ---------------------------------------------------

    /// Every personal tool in cedar's `TOOLS_DIR`, with its permissions and saved secrets.
    pub async fn personal_tools(&self) -> Result<Value, AppError> {
        admin(self.json(self.http.get(self.url("/admin/tools"))).await)
    }

    /// Save a secret a personal tool declares. `tool` and `secret` were checked by the caller.
    pub async fn set_tool_secret(
        &self,
        tool: &str,
        secret: &str,
        value: &str,
    ) -> Result<Value, AppError> {
        let req = self
            .http
            .put(self.url(&format!("/admin/tools/{}/secrets/{}", segment(tool)?, segment(secret)?)))
            .json(&json!({ "value": value }));
        admin(self.json(req).await)
    }

    pub async fn remove_tool_secret(&self, tool: &str, secret: &str) -> Result<(), AppError> {
        let req = self
            .http
            .delete(self.url(&format!("/admin/tools/{}/secrets/{}", segment(tool)?, segment(secret)?)))
            .timeout(REQUEST_TIMEOUT);
        admin(self.send(req).await.map(drop))
    }

    /// Install a tool's packages again.
    pub async fn setup_tool(&self, tool: &str) -> Result<Value, AppError> {
        let req = self
            .http
            .post(self.url(&format!("/admin/tools/{}/setup", segment(tool)?)));
        admin(self.json_within(req, INSTALL_TIMEOUT).await)
    }

    /// The community registry's tools, with what is installed.
    pub async fn marketplace(&self, refresh: bool) -> Result<Value, AppError> {
        let req = self
            .http
            .get(self.url("/admin/marketplace"))
            .query(&[("refresh", refresh)]);
        admin(self.json(req).await)
    }

    /// Install or update a community tool; `body` is cedar's `{accept: {...}}`, passed through.
    pub async fn install_tool(&self, tool: &str, body: &Value) -> Result<Value, AppError> {
        let req = self
            .http
            .post(self.url(&format!("/admin/marketplace/{}/install", segment(tool)?)))
            .json(body);
        admin(self.json_within(req, INSTALL_TIMEOUT).await)
    }

    pub async fn uninstall_tool(&self, tool: &str) -> Result<(), AppError> {
        let req = self
            .http
            .delete(self.url(&format!("/admin/marketplace/{}", segment(tool)?)))
            .timeout(REQUEST_TIMEOUT);
        admin(self.send(req).await.map(drop))
    }

    /// `None` if cedar no longer knows the run.
    pub async fn get_run(&self, id: Uuid) -> Result<Option<RemoteRun>, AppError> {
        match self.json(self.http.get(self.url(&format!("/runs/{id}")))).await {
            Err(AppError::Upstream { status: StatusCode::NOT_FOUND, .. }) => Ok(None),
            other => other.map(Some),
        }
    }

    pub async fn cancel_run(&self, id: Uuid) -> Result<(), AppError> {
        self.send(self.http.post(self.url(&format!("/runs/{id}/cancel"))).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }

    /// Agree to the plan a run is waiting on: `{"steps": [{id, title}, ...]}`.
    pub async fn answer_plan(&self, id: Uuid, body: &Value) -> Result<Value, AppError> {
        self.json(self.http.post(self.url(&format!("/runs/{id}/plan"))).json(body)).await
    }

    /// Answer an approval a run is waiting on: `{"decision": "allow" | "allow_always" | "deny"}`.
    pub async fn decide_approval(&self, id: Uuid, approval_id: &str, body: &Value) -> Result<Value, AppError> {
        let path = format!("/runs/{id}/approvals/{}", segment(approval_id)?);
        self.json(self.http.post(self.url(&path)).json(body)).await
    }

    /// Answer the step a guide run is showing: `{"answer": "done" | "stuck", "note"?}`.
    pub async fn answer_guide_step(&self, id: Uuid, step_id: &str, body: &Value) -> Result<Value, AppError> {
        let path = format!("/runs/{id}/guide/{}", segment(step_id)?);
        self.json(self.http.post(self.url(&path)).json(body)).await
    }

    /// The calls waiting in the user's outbox, or by `status` what became of earlier ones, or
    /// those of one run: `{held: [...]}` (cedar's `GET /v1/held`).
    pub async fn held(&self, status: Option<&str>, run_id: Option<Uuid>) -> Result<Vec<Value>, AppError> {
        let mut query: Vec<(&str, String)> = Vec::new();
        if let Some(status) = status {
            query.push(("status", status.to_string()));
        }
        if let Some(run_id) = run_id {
            query.push(("run_id", run_id.to_string()));
        }
        let listing: Value = self.json(self.http.get(self.url("/held")).query(&query)).await?;
        Ok(listing["held"].as_array().cloned().unwrap_or_default())
    }

    /// One held call; `None` if it isn't the user's.
    pub async fn held_call(&self, id: Uuid) -> Result<Option<Value>, AppError> {
        match self.json(self.http.get(self.url(&format!("/held/{id}")))).await {
            Ok(held) => Ok(Some(held)),
            Err(AppError::Upstream { status: reqwest::StatusCode::NOT_FOUND, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Approve (and make) or discard a held call: `{"decision": "approve" | "discard", "input"?}`.
    /// Approving waits for the call itself, so it gets the time a tool may take.
    pub async fn decide_held(&self, id: Uuid, body: &Value) -> Result<Value, AppError> {
        self.json_within(self.http.post(self.url(&format!("/held/{id}"))).json(body), HELD_TIMEOUT).await
    }

    pub async fn delete_run(&self, id: Uuid) -> Result<(), AppError> {
        self.send(self.http.delete(self.url(&format!("/runs/{id}"))).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }

    /// Everything the run sent to the model and got back, with its conversation and events
    /// (`GET /v1/runs/{id}/trace`).
    pub async fn trace(&self, id: Uuid) -> Result<Value, AppError> {
        self.json(self.http.get(self.url(&format!("/runs/{id}/trace")))).await
    }

    /// Open the run's Server-Sent Events stream, starting after event `after`.
    pub async fn events(&self, id: Uuid, after: i64) -> Result<reqwest::Response, AppError> {
        self.send(self.http.get(self.url(&format!("/runs/{id}/events"))).query(&[("after", after)])).await
    }

    /// Open the key's stream of finished runs (`GET /v1/events`), from after notification `after`.
    /// With `users`, every user's are in it too (`?users=all`), which cedar gives a service key.
    pub async fn notifications(&self, after: i64, users: bool) -> Result<reqwest::Response, AppError> {
        let mut req = self.http.get(self.url("/events")).query(&[("after", after)]);
        if users {
            req = req.query(&[("users", "all")]);
        }
        self.send(req).await
    }

    // -- encryption at rest (cedar's /v1/vault, see crate::vault) -----------------------------
    // All as this service's own key: the key file is the server's, not a user's.

    /// Whether cedar's database is encrypted and whether it is locked. `None` from a cedar that
    /// has no such routes yet.
    pub async fn vault_status(&self) -> Result<Option<Value>, AppError> {
        let own = self.as_user(None);
        match own.json(own.http.get(own.url("/vault"))).await {
            Ok(v) => Ok(Some(v)),
            Err(AppError::Upstream { status: StatusCode::NOT_FOUND, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// `POST`, `PUT` or `DELETE` on one of the vault routes, with cedar's answer.
    /// Wrong passwords in it count for this client's user.
    pub async fn vault_call(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value, AppError> {
        let user = self.user.map_or_else(|| "primary".to_string(), |user| user.to_string());
        self.vault_call_from(&format!("user {user}"), method, path, body).await
    }

    /// The same, with wrong passwords counted for `source`.
    pub async fn vault_call_from(&self, source: &str, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value, AppError> {
        let own = self.as_user(None);
        let mut req = own.http.request(method, own.url(&format!("/vault{path}"))).header(SOURCE_HEADER, source).timeout(REQUEST_TIMEOUT);
        if let Some(body) = body {
            req = req.json(body);
        }
        let resp = own.send(req).await?;
        Ok(resp.json().await.unwrap_or(Value::Null))
    }

    /// The key of this chat's own database, which only an unlocked cedar gives out.
    pub async fn vault_chat_key(&self) -> Result<crate::vault::ChatKey, AppError> {
        let own = self.as_user(None);
        let body: Value = own.json(own.http.get(own.url("/vault/keys/chat"))).await?;
        let key = cedar_vault::DbKey::from_hex(body["key"].as_str().unwrap_or_default()).map_err(|e| AppError::BadGateway(format!("unreadable key from cedar: {e}")))?;
        // A cedar from before it kept track doesn't say; it takes a plain database as it always did.
        let previous = body["previous_keys"].as_array().map(Vec::as_slice).unwrap_or_default();
        let previous = previous.iter().map(|k| cedar_vault::DbKey::from_hex(k.as_str().unwrap_or_default())).collect::<Result<_, _>>();
        let previous = previous.map_err(|e| AppError::BadGateway(format!("unreadable key from cedar: {e}")))?;
        Ok(crate::vault::ChatKey { key, previous, may_be_plain: body["may_be_plain"].as_bool().unwrap_or(true) })
    }

    /// Whether cedar lets this client act for its user: one small request as them. `Forbidden`
    /// when this service's key is not in cedar's `CEDAR_SERVICE_KEYS`.
    pub async fn check_user(&self) -> Result<(), AppError> {
        self.send(self.http.get(self.url("/runs")).query(&[("limit", 1)]).timeout(REQUEST_TIMEOUT)).await.map(|_| ())
    }

    /// Ask cedar to compact a finished run's conversation into one self-contained prompt.
    pub async fn compact_run(&self, id: Uuid, model: Option<&str>) -> Result<String, AppError> {
        self.compact(json!({ "run_id": id }), model).await
    }

    /// The same, over a plain-text transcript (for a run cedar no longer has).
    pub async fn compact_transcript(&self, transcript: &str, model: Option<&str>) -> Result<String, AppError> {
        self.compact(json!({ "transcript": transcript }), model).await
    }

    async fn compact(&self, mut body: Value, model: Option<&str>) -> Result<String, AppError> {
        if let Some(m) = model {
            body["model"] = Value::String(m.to_string());
        }
        // One model call, which can take a while on a busy server.
        let resp: Value = self
            .send(self.http.post(self.url("/compact")).json(&body).timeout(Duration::from_secs(300)))
            .await?
            .json()
            .await
            .map_err(|e| AppError::BadGateway(format!("unreadable response from cedar: {e}")))?;
        match resp["prompt"].as_str().map(str::trim).filter(|p| !p.is_empty()) {
            Some(prompt) => Ok(prompt.to_string()),
            None => Err(AppError::BadGateway("cedar returned no prompt".into())),
        }
    }

    /// The files in the run's workspace: `{workspace_id, files: [{path, size, modified_at}], truncated}`.
    pub async fn list_files(&self, id: Uuid) -> Result<Value, AppError> {
        self.json(self.http.get(self.url(&format!("/runs/{id}/files")))).await
    }

    /// Start downloading a workspace file. The response carries the file's type, length and name.
    pub async fn download_file(&self, id: Uuid, path: &str) -> Result<reqwest::Response, AppError> {
        let url = self.url(&format!("/runs/{id}/files/{}", file_path(path)?));
        self.send(self.http.get(url).timeout(Duration::from_secs(300))).await
    }
}

/// How a run is followed on the user's own screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnScreen {
    /// It looks and shows one step at a time, which the user does (cedar's `guide`).
    Guide,
    /// It does each step itself while the user watches (cedar's `operate`).
    Operate,
}

/// How a run is started; `None` fields leave cedar's defaults (or, for a continuation, the
/// parent's).
#[derive(Debug, Default, Clone, Copy)]
pub struct RunOptions<'a> {
    pub model: Option<&'a str>,
    /// One of the model's reasoning levels.
    pub reasoning: Option<&'a str>,
    pub system: Option<&'a str>,
    pub max_turns: Option<u32>,
    pub tools: Option<&'a [String]>,
    pub parent: Option<Uuid>,
    /// Files to send with the prompt: images only for a multimodal model, the others for any.
    pub attachments: Option<&'a [Attachment]>,
    /// Whether the run plans: `off`, `on`, `auto` or `tool`. `None` leaves it to cedar.
    pub plan: Option<&'a str>,
    /// Which plans an interactive run waits on: `auto` or `always`. `None` leaves it to cedar.
    pub plan_confirm: Option<&'a str>,
    /// Someone is there to answer: the run waits for its plan to be agreed and for risky calls
    /// to be approved. Off for scheduled runs.
    pub interactive: bool,
    /// What the run would send or change in the user's accounts waits in their outbox instead
    /// (cedar's `hold_writes`). For runs nobody answers: an agent's.
    pub hold_writes: bool,
    /// A run the user follows on the screen of the computer cedar runs on, and the display it
    /// is on (cedar's `guide_display`) when that is not the main one.
    pub on_screen: Option<(OnScreen, Option<u32>)>,
    /// A private conversation's run (cedar's `private`): no memory, no records, no trace.
    pub private: bool,
    /// The user's language and region; `None` leaves cedar's default (or the parent's).
    pub locale: Option<&'a str>,
    /// The user's time zone (an IANA name), so the run's "today" is theirs; `None` leaves
    /// cedar's default (or the parent's).
    pub timezone: Option<&'a str>,
    /// Skills whose instructions the run is given from the start (cedar's `skills`); `None`
    /// leaves the parent's. Only sent when a message names some, so an older cedar is not asked.
    pub skills: Option<&'a [String]>,
}

/// cedar refuses the admin routes to a key that isn't an admin key: say which setting to fix.
fn admin<T>(result: Result<T, AppError>) -> Result<T, AppError> {
    match result {
        Err(AppError::Upstream { status: StatusCode::FORBIDDEN, .. }) => Err(AppError::BadGateway(
            "cedar refused: add this server's CEDAR_API_KEY to cedar's CEDAR_ADMIN_KEYS".into(),
        )),
        other => other,
    }
}

/// One part of a URL's path, percent-encoded, `/` too. Every name or id that is not a `Uuid` goes
/// through here: the HTTP client resolves `.` and `..` before it sends a request, so such a part
/// would take the call, and this server's key, to another route of cedar's.
fn segment(part: &str) -> Result<String, AppError> {
    if matches!(part, "" | "." | "..") {
        return Err(AppError::BadRequest(format!("{part:?} is not a name that can be in a path")));
    }
    let mut out = String::with_capacity(part.len());
    for b in part.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    Ok(out)
}

/// A workspace path for a URL: each part as [`segment`] has it, with `/` between them.
fn file_path(path: &str) -> Result<String, AppError> {
    Ok(path.split('/').map(segment).collect::<Result<Vec<_>, _>>()?.join("/"))
}

async fn upstream_error(resp: reqwest::Response) -> AppError {
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    let message = body["error"]["message"].as_str().unwrap_or("cedar request failed").to_string();
    if status == StatusCode::UNAUTHORIZED {
        // That's our key, not the browser's; a 401 here would look like a bad access token.
        return AppError::BadGateway("cedar rejected CEDAR_API_KEY".into());
    }
    if status.is_server_error() {
        return AppError::BadGateway(format!("cedar error {status}: {message}"));
    }
    let code = body["error"]["code"].as_str().unwrap_or("upstream").to_string();
    AppError::Upstream { status, code, message }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_encoded_per_segment() {
        assert_eq!(file_path("out/rust-intro.pdf").unwrap(), "out/rust-intro.pdf");
        assert_eq!(file_path("a b/it's #1?.md").unwrap(), "a%20b/it%27s%20%231%3F.md");
        assert_eq!(file_path("✓.txt").unwrap(), "%E2%9C%93.txt");
        assert_eq!(file_path(".env").unwrap(), ".env");
        assert_eq!(file_path("a..b/...").unwrap(), "a..b/...");
        assert_eq!(segment("a/../b?c").unwrap(), "a%2F..%2Fb%3Fc");
    }

    #[test]
    fn a_path_that_would_leave_its_route_is_refused() {
        for bad in ["", ".", "..", "../x", "a/../../x", "a/./b", "a//b", "/a", "a/"] {
            assert!(matches!(file_path(bad), Err(AppError::BadRequest(_))), "{bad:?}");
        }
        for bad in ["", ".", ".."] {
            assert!(matches!(segment(bad), Err(AppError::BadRequest(_))), "{bad:?}");
        }
        // What passes stays under its route once the HTTP client has parsed the URL, also when it
        // was encoded twice or has the separators other systems use.
        for odd in ["%2e%2e/x", "%2E%2E%2Fx", "..\\x", "..;/x", ".. /x", "..\t/x"] {
            let url = reqwest::Url::parse(&format!("http://cedar/v1/files/{}", file_path(odd).unwrap())).unwrap();
            assert!(url.path().starts_with("/v1/files/"), "{odd:?} became {url}");
        }
    }
}
