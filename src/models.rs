//! Domain types and API payloads.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            RunStatus::Queued => "queued",
            RunStatus::Running => "running",
            RunStatus::Completed => "completed",
            RunStatus::Failed => "failed",
            RunStatus::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "queued" => RunStatus::Queued,
            "running" => RunStatus::Running,
            "completed" => RunStatus::Completed,
            "failed" => RunStatus::Failed,
            "cancelled" => RunStatus::Cancelled,
            _ => return None,
        })
    }

    pub fn is_terminal(self) -> bool {
        !matches!(self, RunStatus::Queued | RunStatus::Running)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// A thumbs up or down on a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rating {
    Up,
    Down,
}

#[derive(Debug, Clone, Serialize)]
pub struct Run {
    pub id: Uuid,
    /// Identifier of the API key that created the run. Never serialized.
    #[serde(skip)]
    pub owner: String,
    pub status: RunStatus,
    pub prompt: String,
    pub system: String,
    /// The registry entry the run uses (see [`ModelEntry`]).
    pub model_id: String,
    /// The model's name on its server, as sent in each request.
    pub model: String,
    /// The `reasoning_effort` sent with each request, if the run asked for one.
    pub reasoning: Option<String>,
    /// cedar chooses the run's models by their size (see [`crate::routing`]): it named none
    /// while the `model_selection` setting was off. `model_id`, `model` and `reasoning` are then
    /// those of the model it last used.
    pub model_auto: bool,
    pub max_turns: u32,
    pub turns: u32,
    pub final_text: Option<String>,
    pub stop_reason: Option<String>,
    pub error: Option<String>,
    pub usage: Usage,
    /// The run this one continues, if any (and if it hasn't been deleted since).
    pub parent_id: Option<Uuid>,
    /// The sandbox workspace (files under /workspace) this run uses.
    pub workspace_id: Uuid,
    /// True if the run picked up its parent's workspace; false if it started with an empty one.
    pub workspace_reused: bool,
    /// The tool groups and tools the run may use besides the sandbox tools; `None` means all.
    pub tools: Option<Vec<String>>,
    /// Skills whose instructions are in the run's system prompt from the start (see
    /// [`crate::skills`]).
    pub skills: Vec<String>,
    /// Where a notification is POSTed when the run ends (see [`crate::webhooks`]). The secret
    /// its deliveries are signed with is never returned.
    pub callback_url: Option<String>,
    /// Whether the run plans its steps before it starts.
    pub plan: PlanMode,
    /// Which plans an interactive run waits on for the user's OK.
    pub plan_confirm: PlanConfirm,
    /// The client answers what the run asks while it goes: it waits for the plan to be agreed and
    /// for risky tool calls to be approved. Otherwise the plan is only shown and nothing waits.
    pub interactive: bool,
    /// Whether what the run would send or change in the user's accounts is held for them to
    /// approve instead of done (see [`HeldCall`]). It applies while nobody answers the run: one
    /// that isn't interactive.
    pub hold_writes: bool,
    /// The run shows the user how to do something on their own computer and never does it for
    /// them: its `computer` tool only looks and points (see [`crate::tools::ComputerTool`]).
    pub guide: bool,
    /// The display a guide run looks at, or an operator run works on, as the system numbers it
    /// (see `guide_display` of [`CreateRun`]); `None` is the main one.
    pub guide_display: Option<u32>,
    /// The run works the user's own computer for them while they watch: asked once, each
    /// action marked on the screen before it is made (see "Doing it while the user watches" in
    /// the README).
    pub operate: bool,
    /// The user's language and region (a BCP 47 tag such as `de-CH`; see [`crate::locale`]).
    pub locale: String,
    /// The user's time zone (an IANA name such as `America/Los_Angeles`; see
    /// [`crate::timezone`]), or `None` when it isn't known and the run is told UTC's date.
    pub timezone: Option<String>,
    /// The user's verdict on the run (`POST /v1/runs/{id}/feedback`), if they gave one.
    pub rating: Option<Rating>,
    /// Whether its CSV and JSON attachments were imported into record sets when it started.
    pub import_attachments: bool,
    /// The run is kept out of everything that outlives its conversation: it is shown nothing
    /// from memory and saves nothing to it, has no records tools, keeps no trace of its model
    /// calls and calls no webhook. A run that continues a private one is private.
    pub private: bool,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct NewRun {
    pub owner: String,
    pub prompt: String,
    pub system: String,
    pub model_id: String,
    pub model: String,
    pub reasoning: Option<String>,
    /// cedar chooses the models as the run goes (see [`crate::routing`]); `model_id` is the one
    /// it starts with.
    pub model_auto: bool,
    pub max_turns: u32,
    /// Continue this run: its conversation, and its workspace if that hasn't expired.
    pub parent_id: Option<Uuid>,
    pub tools: Option<Vec<String>>,
    /// Skills to read before the run starts.
    pub skills: Vec<String>,
    /// Files sent with the prompt (images only for a multimodal model).
    pub attachments: Vec<Attachment>,
    /// A webhook to call when the run ends, and the secret to sign the call with.
    pub callback_url: Option<String>,
    pub callback_secret: Option<String>,
    pub plan: PlanMode,
    pub plan_confirm: PlanConfirm,
    pub interactive: bool,
    pub hold_writes: bool,
    /// Show the user how on their own computer; the `computer` tool only looks and points.
    pub guide: bool,
    /// The display a guide run looks at, or an operator run works on; `None` is the main one.
    pub guide_display: Option<u32>,
    /// Work the user's own computer for them while they watch.
    pub operate: bool,
    pub locale: String,
    pub timezone: Option<String>,
    /// Import CSV and JSON attachments into record sets when the run starts.
    pub import_attachments: bool,
    /// Keep the run out of memory, records and traces, and call no webhook for it.
    pub private: bool,
}

/// Whether a run makes a plan before it starts: always, never, or for prompts long enough to
/// need one (see [`crate::plan::wanted`]); or, in `tool` mode, whether the model may propose one
/// with `propose_plan` when it judges the request needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanMode {
    #[default]
    Off,
    On,
    Auto,
    Tool,
}

impl PlanMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PlanMode::Off => "off",
            PlanMode::On => "on",
            PlanMode::Auto => "auto",
            PlanMode::Tool => "tool",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "off" => PlanMode::Off,
            "on" => PlanMode::On,
            "auto" => PlanMode::Auto,
            "tool" => PlanMode::Tool,
            _ => return None,
        })
    }
}

/// Which plans an interactive run waits on for the user's OK: those the model says leave the
/// user something to decide (see [`crate::plan::Proposal::confirm`]), or every one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanConfirm {
    #[default]
    Auto,
    Always,
}

impl PlanConfirm {
    pub fn as_str(self) -> &'static str {
        match self {
            PlanConfirm::Auto => "auto",
            PlanConfirm::Always => "always",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "auto" => PlanConfirm::Auto,
            "always" => PlanConfirm::Always,
            _ => return None,
        })
    }
}

/// A registered model: a name on an OpenAI-compatible server, and what it accepts. Admins manage
/// the registry through `/v1/admin/models`; its API key, if any, lives in the encrypted secrets.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelEntry {
    pub id: String,
    /// What the pickers show.
    pub label: String,
    /// The model's name on its server, sent as `model` in each request.
    pub model: String,
    /// The server's base URL, including the version prefix (`http://localhost:8000/v1`).
    pub base_url: String,
    /// The `reasoning_effort` values the model accepts, in the order to offer them. Empty: the
    /// model takes none, and a run may not ask for one.
    pub reasoning_levels: Vec<String>,
    /// The level a run gets when it names none; `None` sends no `reasoning_effort`.
    pub default_reasoning: Option<String>,
    /// Accepts images with a prompt, and is shown attached PDFs' first pages as images (see
    /// [`crate::attachments`]). Without it, a run with images is refused; PDFs are fine.
    pub multimodal: bool,
    /// Accepts a video with a prompt, as a `video_url` content part. A screen recording is sent
    /// whole to such a model when it is turned into an action (see [`crate::actions`]).
    pub video: bool,
    /// The most tokens one reply may take, a reasoning model's thinking included. A reply that
    /// reaches it ends with `stop_reason` `max_tokens`.
    pub max_tokens: u32,
    /// The model's context window in tokens, prompt and reply together, as its server is set up
    /// (llama.cpp's `--ctx-size`, vLLM's `--max-model-len`). Runs keep their requests within it
    /// (see [`crate::context`]). `None` when nobody said and the server didn't tell.
    pub context_window: Option<u32>,
    /// The entry a run gets when it names no model. Exactly one entry has it while any exist.
    pub is_default: bool,
    /// What its tokens cost; `None` when no one said.
    pub price: Option<Price>,
    /// Order in the pickers.
    pub position: i64,
    /// What the server listed at `/models` when the entry was last checked.
    pub listed_models: Option<Vec<String>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl ModelEntry {
    /// The public view: what any key may see through `GET /v1/models`.
    pub fn public(&self) -> Value {
        serde_json::json!({
            "id": self.id,
            "label": self.label,
            "model": self.model,
            "reasoning_levels": self.reasoning_levels,
            "default_reasoning": self.default_reasoning,
            "multimodal": self.multimodal,
            "video": self.video,
            "max_tokens": self.max_tokens,
            "context_window": self.context_window,
            "is_default": self.is_default,
            "price": self.price,
        })
    }
}

/// The reply limit a model gets when it is registered without one.
pub const DEFAULT_MAX_TOKENS: u32 = 16384;
/// The highest reply limit a model may be given.
pub const MAX_MAX_TOKENS: u32 = 1_000_000;
/// The smallest and largest context window a model may be given.
pub const MIN_CONTEXT_WINDOW: u32 = 2_048;
pub const MAX_CONTEXT_WINDOW: u32 = 10_000_000;

/// A model's price in US dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Price {
    pub input_usd_per_m: f64,
    pub output_usd_per_m: f64,
}

impl Price {
    /// What `usage` cost at this price.
    pub fn cost_usd(&self, usage: Usage) -> f64 {
        (usage.input_tokens as f64 * self.input_usd_per_m
            + usage.output_tokens as f64 * self.output_usd_per_m)
            / 1_000_000.0
    }
}

/// The media types a run's prompt may come with: PDFs, CSV and JSON files, and Word, Excel and
/// PowerPoint documents for any model; images for one that takes them.
pub const ALLOWED_ATTACHMENT_TYPES: [&str; 10] = [
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "application/pdf",
    "text/csv",
    "application/json",
    DOCX,
    XLSX,
    PPTX,
];

/// The media types of the Office documents cedar reads: `.docx`, `.xlsx` and `.pptx`.
const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const PPTX: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";

/// Recordings a prompt may come with while the agent can write them down (speech to text is
/// turned on, see [`crate::media::speech`]): what phones' voice memos, browsers' recorders and
/// meeting tools save.
pub const AUDIO_ATTACHMENT_TYPES: [&str; 10] = [
    "audio/mpeg",
    "audio/mp4",
    "audio/x-m4a",
    "audio/aac",
    "audio/wav",
    "audio/x-wav",
    "audio/ogg",
    "audio/webm",
    "audio/flac",
    "audio/opus",
];

/// A file sent with a run's prompt, base64 as received (an image over the `max_image_side`
/// setting downscaled first, see [`crate::images`]). It is saved in the workspace when the run
/// starts, and an image is shown to the model in the opening user message (see
/// [`crate::attachments`]); cedar does not check that the model can read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    pub name: String,
    pub media_type: String,
    /// Standard base64 (with padding, no data: prefix) of the file's bytes.
    pub data: String,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        self.media_type.starts_with("image/")
    }

    /// A CSV or JSON file: tabular data, saved in the workspace and, when the run asks, imported
    /// into a record set (see [`crate::records::import`]).
    pub fn is_table(&self) -> bool {
        matches!(self.media_type.as_str(), "text/csv" | "application/json")
    }

    pub fn is_pdf(&self) -> bool {
        self.media_type == "application/pdf"
    }

    /// A recording, for `transcribe_audio` (see [`AUDIO_ATTACHMENT_TYPES`]).
    pub fn is_audio(&self) -> bool {
        self.media_type.starts_with("audio/")
    }

    /// What kind of Office document this is, in words for the model; `None` for any other file.
    pub fn office_kind(&self) -> Option<&'static str> {
        match self.media_type.as_str() {
            DOCX => Some("Word document"),
            XLSX => Some("Excel workbook"),
            PPTX => Some("PowerPoint presentation"),
            _ => None,
        }
    }

    /// The content block the attachment becomes in the conversation: `image` for images,
    /// `document` for PDFs, each with a base64 `source` and the file name as `title`.
    pub fn to_block(&self) -> Value {
        serde_json::json!({
            "type": if self.is_image() { "image" } else { "document" },
            "source": { "type": "base64", "media_type": self.media_type, "data": self.data },
            "title": self.name,
        })
    }
}

/// Event type names, as sent in the `type` field and the SSE `event:` line.
pub mod event {
    pub const RUN_STARTED: &str = "run.started";
    pub const ASSISTANT_TEXT: &str = "assistant.text";
    pub const TOOL_CALL: &str = "tool.call";
    pub const TOOL_RESULT: &str = "tool.result";
    pub const ASSISTANT_REASONING: &str = "assistant.reasoning";
    pub const PLAN: &str = "plan";
    pub const PLAN_UPDATED: &str = "plan.updated";
    pub const APPROVAL_REQUIRED: &str = "approval.required";
    pub const APPROVAL_RESOLVED: &str = "approval.resolved";
    /// A guide run shows the user a step and waits for them to do it.
    pub const GUIDE_STEP: &str = "guide.step";
    /// The user answered a step (or nobody did in time).
    pub const GUIDE_ANSWERED: &str = "guide.answered";
    /// A call was not made but kept for the user to approve later (see `HeldCall`).
    pub const CALL_HELD: &str = "call.held";
    /// The sandbox's policy refused a connection or request while a call ran.
    pub const SANDBOX_DENIED: &str = "sandbox.denied";
    pub const USAGE: &str = "usage";
    /// What a model call was sent was cut down to fit the model's context window.
    pub const CONTEXT_TRIMMED: &str = "context.trimmed";
    /// What the run was shown from memory at its start: `{profile, cues, items: [{id, kind, why}]}`.
    pub const MEMORY_RECALLED: &str = "memory.recalled";
    /// What was noted of the run, after its `run.completed`: `{saved: [{status, memory}], skipped, episode, records}`.
    pub const MEMORY_UPDATED: &str = "memory.updated";
    /// Records the run saved outside a tool call: attachments imported at its start
    /// (`{imported: [{file, set, added, updated}]}`).
    pub const RECORDS_UPDATED: &str = "records.updated";
    /// A skill's instructions were given to the run: `{name, version, how}`, with `how` either
    /// `named` (the run named it, so it was read before the run started) or `read` (the model
    /// read it with the `skill` tool).
    pub const SKILL_LOADED: &str = "skill.loaded";
    pub const RUN_COMPLETED: &str = "run.completed";
    pub const RUN_FAILED: &str = "run.failed";
    pub const RUN_CANCELLED: &str = "run.cancelled";

    pub fn is_terminal(kind: &str) -> bool {
        matches!(kind, RUN_COMPLETED | RUN_FAILED | RUN_CANCELLED)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub seq: i64,
    #[serde(rename = "type")]
    pub kind: String,
    pub data: Value,
    pub created_at: DateTime<Utc>,
}

impl Event {
    pub fn is_terminal(&self) -> bool {
        event::is_terminal(&self.kind)
    }
}

/// That a run ended: one per finished run, numbered across all runs of an owner so a client can
/// resume `GET /v1/events` from the last `id` it saw. The same JSON is POSTed to a run's
/// `callback_url` (see [`crate::webhooks`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notification {
    pub id: i64,
    /// The terminal event's type: `run.completed`, `run.failed` or `run.cancelled`.
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub run_id: Uuid,
    /// The terminal event's seq in the run's event stream.
    pub seq: i64,
    pub status: RunStatus,
    pub stop_reason: Option<String>,
    pub error: Option<String>,
    /// The run this one continued, if any.
    pub parent_id: Option<Uuid>,
    pub finished_at: DateTime<Utc>,
}

impl RunStatus {
    /// The terminal event a run in this status ended with; `None` while it is still going.
    pub fn terminal_event(self) -> Option<&'static str> {
        Some(match self {
            RunStatus::Completed => event::RUN_COMPLETED,
            RunStatus::Failed => event::RUN_FAILED,
            RunStatus::Cancelled => event::RUN_CANCELLED,
            RunStatus::Queued | RunStatus::Running => return None,
        })
    }
}

/// A tool call a run wanted to make that waits in its owner's outbox instead: something that
/// sends or changes in one of their accounts, held because nobody was there to approve it (an
/// unattended run with `hold_writes`) or because nobody answered in time. Approving it makes
/// exactly this call, or the one the owner edited it into, outside any run.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HeldCall {
    pub id: Uuid,
    pub run_id: Uuid,
    /// The tool call's id in the run.
    pub call_id: String,
    pub tool: String,
    /// The call's input: as the model wrote it, or as the owner sent it once `edited`.
    pub input: Value,
    /// One line on what the call does.
    pub reason: String,
    /// `unattended` or `timeout`.
    pub why: String,
    /// `pending`, `sending`, `sent`, `failed` (the tool refused; it can be approved again),
    /// `unknown` (the call may or may not have reached the server; approving it again needs
    /// `force`) or `discarded`.
    pub status: String,
    /// Whether the owner changed the input before sending.
    pub edited: bool,
    /// What the tool returned, or why it failed.
    pub output: Option<String>,
    pub created_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
    /// The MCP server an admin added that the tool belongs to.
    pub server: Option<String>,
    /// The definition of that tool the call was made for.
    #[serde(skip_serializing)]
    pub definition_sha: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StoredMessage {
    pub seq: i64,
    pub role: String,
    pub content: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateRunRequest {
    pub prompt: String,
    /// A registered model's id, or its name on the server when only one entry has it. Absent:
    /// the parent's for a continuation, else the default entry.
    pub model: Option<String>,
    /// One of the model's reasoning levels, sent as `reasoning_effort`. Absent: the parent's
    /// for a continuation of the same model, else the model's default level.
    pub reasoning: Option<String>,
    pub system: Option<String>,
    pub max_turns: Option<u32>,
    /// Continue an earlier, finished run instead of starting a fresh conversation.
    pub parent_id: Option<Uuid>,
    /// Tool groups (`web_search`, `gmail`, ...) and tool names the run may use, on top of the
    /// sandbox tools; `*` means all. Absent: the parent's selection for a continuation, else all.
    pub tools: Option<Vec<String>>,
    /// Skills (see "Skills" in the README) whose instructions the run is given from the start,
    /// rather than leaving it to the model to read them. Absent: the parent's for a
    /// continuation, else none.
    pub skills: Option<Vec<String>>,
    /// Files to send with the prompt: images, PDFs, Office documents and more (see [`Attachment`]).
    pub attachments: Option<Vec<Attachment>>,
    /// An http(s) URL that is POSTed a notification when the run ends (see
    /// [`crate::webhooks`]). Absent: the parent's for a continuation, else none.
    pub callback_url: Option<String>,
    /// Signs those notifications (`X-Cedar-Signature`). Only with `callback_url`; absent for a
    /// continuation keeps the parent's.
    pub callback_secret: Option<String>,
    /// Whether the run plans: `on`, `off`, `auto`, or `tool` (the model may propose a plan with
    /// `propose_plan`). Absent: the server's `PLAN` setting.
    pub plan: Option<PlanMode>,
    /// Which plans an interactive run waits on for the user's OK: `auto` (those the model says
    /// leave the user something to decide) or `always`. Absent: the server's `PLAN_CONFIRM`.
    pub plan_confirm: Option<PlanConfirm>,
    /// The client will answer the run's questions while it goes: agree to its plan
    /// (`POST /v1/runs/{id}/plan`) and approve risky tool calls
    /// (`POST /v1/runs/{id}/approvals/{approval_id}`). Absent: false, and nothing waits.
    pub interactive: Option<bool>,
    /// Hold what the run would send or change in the user's accounts (mail, calendar, files,
    /// Slack) for them to approve later (`GET /v1/held`), instead of doing it, when the run
    /// isn't interactive. Absent: false, and an unattended run acts at once.
    pub hold_writes: Option<bool>,
    /// Show the user how to do it on their own computer instead of doing it: the run looks at
    /// their screen, points at what to click and waits for them to do each step
    /// (`POST /v1/runs/{id}/guide/{step_id}`). Needs `interactive` and a server that can see the
    /// computer it runs on (see "Showing the user how" in the README). Absent: false; a
    /// continuation does not inherit it.
    pub guide: Option<bool>,
    /// With `guide`: the display to look at and show the steps on, when the computer has more
    /// than one, as the system numbers it (on a Mac its `CGDirectDisplayID`; the desktop app
    /// lists them for the user to choose). Absent, or a display that is not connected: the
    /// main one.
    pub guide_display: Option<u32>,
    /// Do it on the user's own computer while they watch, instead of showing them how: the run
    /// asks once, then uses their mouse and keyboard, marks each action on the screen before
    /// it makes it (`guide.step` events of kind `acting`), and pauses when they move the
    /// pointer. Needs what `guide` needs and can't be combined with it; `guide_display` says
    /// which display. Absent: false; a continuation does not inherit it.
    pub operate: Option<bool>,
    /// The user's language and region, a BCP 47 tag such as `de` or `fr-CH` (see
    /// [`crate::locale`]). Absent: the parent's for a continuation, else `DEFAULT_LOCALE`.
    pub locale: Option<String>,
    /// The user's time zone, an IANA name such as `America/Los_Angeles` (see
    /// [`crate::timezone`]): the run is told the date and time there, so "today" and "tomorrow"
    /// are the user's. Absent: the parent's for a continuation, else `DEFAULT_TIMEZONE`, else
    /// unknown.
    pub timezone: Option<String>,
    /// Import the run's CSV and JSON attachments into record sets named after the files when it
    /// starts (see "Records" in the README). Absent: `RECORDS_IMPORT_ATTACHMENTS`.
    pub import_attachments: Option<bool>,
    /// Keep the run out of everything that outlives its conversation: no memory is shown to it
    /// or saved from it, it has no records tools and imports no attachments, no trace of its
    /// model calls is kept, and it takes no `callback_url` (see "Private runs" in the README).
    /// Absent: false, except that a continuation of a private run is always private.
    pub private: Option<bool>,
}
