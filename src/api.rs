//! The HTTP API.

use crate::actions::{self, ActionInput, Actions, Recording};
use crate::agent::AgentEnv;
use crate::auth::{self, Admin, AuthKeys, Owner};
use crate::browser::{BrowserFactory, DockerBrowserFactory};
use crate::computer::{self, ComputerFactory, Computers, DockerComputerFactory, NativeComputerFactory};
use crate::config::ComputerRuntime;
use crate::compact;
use crate::config::Config;
use crate::error::AppError;
use crate::events::EventHub;
use crate::images;
use crate::instance::Instance;
use crate::locale;
use crate::timezone;
use crate::integrations::{AddGoogleAccount, ApproveTool, Integrations, ModelSpec, ProbeServer, PutServer, ReviewTool, ServerModelsQuery};
use crate::llm::LlmRouter;
use crate::manager::{self, RunManager};
use crate::marketplace::{InstallRequest, Marketplace};
use crate::memory::{self, Actor, Memories, Refused};
use crate::records::{self, Records, SaveOptions};
use crate::routing;
use crate::skills;
use crate::polls::{self, Polls};
use crate::models::{
    Attachment, CreateRunRequest, HeldCall, ModelEntry, NewRun, Rating, Run, RunStatus,
    StoredMessage,
    ALLOWED_ATTACHMENT_TYPES, AUDIO_ATTACHMENT_TYPES,
};
use crate::sandbox::{
    self, check_workspace_path, SandboxFactory, WorkspaceListing, WorkspaceMissing,
};
use crate::sse;
use crate::store::{InsertRefused, Store};
use crate::tools::EngineId;
use crate::webhooks::{self, Webhooks};
use anyhow::Result;
use axum::extract::{DefaultBodyLimit, FromRequest, FromRequestParts, Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware;
use axum::response::sse::Sse;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use base64::Engine;
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::convert::Infallible;
use std::sync::Arc;
use tower_http::trace::TraceLayer;
use uuid::Uuid;

const MAX_BODY_BYTES: usize = 256 * 1024;
/// An encrypted memory export being imported: every row an owner may keep, archive included.
const MAX_MEMORY_IMPORT_BYTES: usize = 32 << 20;
const MAX_PROMPT_BYTES: usize = 100_000;
const MAX_SYSTEM_BYTES: usize = 20_000;
pub(crate) const MAX_MODEL_LEN: usize = 100;
/// Attachments (files sent with a prompt): how many, how big each and all together (decoded),
/// and the body limit that leaves room for their base64 on `POST /v1/runs` only.
pub const MAX_ATTACHMENTS: usize = 10;
pub const MAX_ATTACHMENT_BYTES: usize = 20 << 20;
pub const MAX_ATTACHMENTS_TOTAL_BYTES: usize = 32 << 20;
const MAX_RUN_BODY_BYTES: usize = 48 << 20;
const MAX_ATTACHMENT_NAME_CHARS: usize = 200;
/// A screen recording for `POST /v1/actions/draft`: its frames and video as base64, with room
/// for the rest of the request (see [`actions::MAX_FRAMES_TOTAL_BYTES`] and
/// [`actions::MAX_VIDEO_BYTES`]).
const MAX_RECORDING_BODY_BYTES: usize = 40 << 20;
/// An action as it is saved: its text, and the few pictures of its recording kept with it (see
/// [`actions::MAX_REFERENCE_FRAMES`] and [`actions::MAX_FRAME_BYTES`]) as base64.
const MAX_ACTION_BODY_BYTES: usize = 10 << 20;
const DEFAULT_PAGE: u32 = 20;
const MAX_PAGE: u32 = 100;
/// Largest workspace file that can be downloaded. It is read into memory before being sent.
pub const MAX_DOWNLOAD_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone)]
pub struct AppState {
    pub cfg: Arc<Config>,
    pub store: Store,
    pub hub: Arc<EventHub>,
    pub manager: RunManager,
    pub sandboxes: Arc<dyn SandboxFactory>,
    /// `None` when the browser is turned off.
    pub browsers: Option<Arc<dyn BrowserFactory>>,
    /// `None` when the computer is turned off.
    pub computers: Option<Arc<Computers>>,
    pub auth: AuthKeys,
    /// The registered models' clients, for model calls outside a run (compaction).
    pub llm: Arc<LlmRouter>,
    /// The current tools, and the credentials admins can set up for them.
    pub integrations: Arc<Integrations>,
    /// Delivers runs' `callback_url` notifications; `main` starts its loop.
    pub webhooks: Arc<Webhooks>,
    /// The community tool registry, for admins to install tools from.
    pub marketplace: Arc<Marketplace>,
    /// What owners remember across conversations. There even with `MEMORY=off`, so people can
    /// still see and delete what was saved before.
    pub memories: Memories,
    /// What owners keep as records across conversations. There even with `RECORDS=off`, so
    /// people can still see and delete what was saved before.
    pub records: Records,
    /// What owners showed the agent how to do. There even with `ACTIONS=off`, so people can
    /// still see and delete what was saved before.
    pub actions: Actions,
    /// Tool calls outside a run (`POST /v1/tools/{name}/call`).
    pub polls: Arc<Polls>,
    /// Everybody's saved credentials, and what cedar keeps for itself.
    pub credentials: crate::credentials::Credentials,
    /// Makes requests with saved credentials, for the model's `api_request` and for sandboxes.
    pub broker: Arc<crate::credentials::broker::Broker>,
    /// Encryption at rest: the key file and locking. Off unless `server::serve` wires it in.
    pub vault: Arc<crate::vault::VaultCtl>,
    /// Where the server's skills are kept: `SKILLS_DIR`, or the folder an admin chose since
    /// (`skills_dir`). Runs share it, so a new folder applies to the next run.
    pub skills: crate::skills::Skills,
    /// Where the records of what cedar sends to outside APIs go; `None` with `EGRESS_LOG=off`.
    pub egress: Option<Arc<dyn cedar_egress::Sink>>,
}

impl AppState {
    /// Wire the services together. The LLM client and sandbox factory are injected so tests can
    /// substitute fakes; browsers and computers run in Docker when they are on (see
    /// [`Self::with_browsers`] and [`Self::with_containers`]).
    /// Fails only if a tool can't be set up (e.g. the HTTP client for web search).
    pub fn new(
        cfg: Config,
        store: Store,
        llm: Arc<LlmRouter>,
        sandboxes: Arc<dyn SandboxFactory>,
    ) -> Result<Self> {
        Self::with_owner(cfg, store, llm, sandboxes, Instance::default())
    }

    /// Like [`Self::new`], for a server that knows which containers are its own.
    pub fn with_owner(cfg: Config, store: Store, llm: Arc<LlmRouter>, sandboxes: Arc<dyn SandboxFactory>, owner: Instance) -> Result<Self> {
        let browsers = Arc::new(DockerBrowserFactory::new(cfg.browser.clone()).with_owner(owner.clone()));
        Self::with_docker_computers(cfg, store, llm, sandboxes, browsers, owner)
    }

    /// Like [`Self::new`], with the browser factory injected too. It is only used if the
    /// configuration turns the browser on.
    pub fn with_browsers(
        cfg: Config,
        store: Store,
        llm: Arc<LlmRouter>,
        sandboxes: Arc<dyn SandboxFactory>,
        browsers: Arc<dyn BrowserFactory>,
    ) -> Result<Self> {
        Self::with_docker_computers(cfg, store, llm, sandboxes, browsers, Instance::default())
    }

    fn with_docker_computers(
        cfg: Config,
        store: Store,
        llm: Arc<LlmRouter>,
        sandboxes: Arc<dyn SandboxFactory>,
        browsers: Arc<dyn BrowserFactory>,
        owner: Instance,
    ) -> Result<Self> {
        // A desktop in a container per run, and, where this cedar can drive it, the computer it
        // runs on; `COMPUTER_RUNTIME` and the `computer_runtime` setting pick between them.
        let computers = Arc::new(DockerComputerFactory::new(cfg.computer.clone()).with_owner(owner));
        let own: Option<Arc<dyn ComputerFactory>> = if cfg!(feature = "native-computer") {
            Some(Arc::new(NativeComputerFactory::new()?))
        } else {
            None
        };
        Self::with_containers(cfg, store, llm, sandboxes, browsers, computers, own)
    }

    /// Like [`Self::with_browsers`], with the computer factories injected as well: the one for
    /// desktops in containers, and the one for the computer cedar runs on (`None` where it can't
    /// be driven). Each is only used if the configuration turns its tool on.
    pub fn with_containers(
        cfg: Config,
        store: Store,
        llm: Arc<LlmRouter>,
        sandboxes: Arc<dyn SandboxFactory>,
        browsers: Arc<dyn BrowserFactory>,
        computers: Arc<dyn ComputerFactory>,
        own_computer: Option<Arc<dyn ComputerFactory>>,
    ) -> Result<Self> {
        // For whoever gets here without `main` (tests, an embedding binary).
        cedar_vault::tls::install();
        let browsers = cfg.browser.enabled.then_some(browsers);
        let computers = cfg.computer.enabled.then(|| {
            Arc::new(Computers::new(computers, own_computer, store.clone(), cfg.computer.runtime))
        });
        let hub = Arc::new(EventHub::new());
        let cfg = Arc::new(cfg);
        let credentials = crate::credentials::Credentials::new(store.clone(), cfg.credential_keys(), cfg.encrypted());
        let broker_url = cfg.credential_broker_addr.map(|addr| cfg.credential_broker_url.clone().unwrap_or_else(|| format!("http://{addr}")));
        let broker = Arc::new(crate::credentials::broker::Broker::new(credentials.clone(), cfg.web_fetch_allow_private, broker_url)?);
        let integrations = Arc::new(Integrations::new(cfg.clone(), store.clone(), &credentials)?);
        let skills = crate::skills::Skills::new(cfg.skills_dir.clone());
        let memories = Memories::new(
            store.clone(),
            memory::Limits {
                max_items: cfg.memory_max_items,
                recall_tokens: cfg.memory_recall_tokens,
                consolidate_after: cfg.memory_consolidate_after,
            },
        );
        let records = Records::new(store.clone(), cfg.records_max_sets, cfg.records_max_items);
        let actions = Actions::new(store.clone(), &credentials);
        let egress = crate::egress::Log::sink(store.clone(), cfg.egress_log);
        let env = AgentEnv {
            llm: llm.clone(),
            sandbox: cfg.sandbox.clone(),
            approvals: cfg.tool_approvals.clone(),
            approval_timeout: cfg.approval_timeout,
            always_allow_after: cfg.always_allow_after,
            waits: Arc::default(),
            store: store.clone(),
            tool_timeout: cfg.tool_timeout,
            tool_output_max_bytes: cfg.tool_output_max_bytes,
            run_timeout: cfg.run_timeout,
            integrations: integrations.clone(),
            pdf_preview_pages: cfg.pdf_preview_pages,
            memories: cfg.memory.then(|| memories.clone()),
            memory_extract: cfg.memory_extract,
            memory_experience: cfg.memory_experience,
            memory_consolidate_after: if cfg.memory_consolidate { cfg.memory_consolidate_after } else { 0 },
            records: cfg.records.then(|| records.clone()),
            actions: cfg.actions.then(|| actions.clone()),
            skills: cfg.skills.then(|| skills.clone()),
            credentials: credentials.available().then(|| (credentials.clone(), broker.clone())),
            egress: egress.clone(),
        };
        let manager = RunManager::new(
            store.clone(),
            hub.clone(),
            env,
            sandboxes.clone(),
            browsers.clone(),
            computers.clone(),
            cfg.max_concurrent_runs,
            cfg.run_timeout,
        );
        let auth = AuthKeys::with_roles(&cfg.api_keys, &cfg.admin_keys, &cfg.service_keys);
        let webhooks = Arc::new(
            Webhooks::new(store.clone(), hub.clone(), cfg.webhook_allow_private, cfg.webhook_retry)?.with_egress(egress.clone()),
        );
        let polls = Arc::new(Polls::new(&cfg)?);
        let marketplace = Arc::new(Marketplace::new(
            cfg.tools_registry_url.clone(),
            cfg.sandbox.tools_dir.clone(),
        )?);
        Ok(Self {
            cfg,
            store,
            hub,
            manager,
            sandboxes,
            browsers,
            computers,
            auth,
            llm,
            integrations,
            webhooks,
            marketplace,
            memories,
            records,
            actions,
            polls,
            credentials,
            broker,
            vault: Arc::new(crate::vault::VaultCtl::off()),
            skills,
            egress,
        })
    }
}

pub fn router(state: AppState) -> Router {
    router_with(state, Router::new(), Router::new())
}

/// [`router`] plus routes a downstream build adds (see [`crate::server::Extensions`]).
/// `extra_v1` is nested under `/v1` behind the same authentication as cedar's own routes;
/// `extra_public` is mounted at the top level without it (health checks, SSO callbacks).
/// A path that is already taken panics when the router is built, at startup.
pub fn router_with(
    state: AppState,
    extra_v1: Router<AppState>,
    extra_public: Router<AppState>,
) -> Router {
    let v1 = Router::new()
        // Only this route takes attachments, so only it gets the room for them.
        .route(
            "/runs",
            post(create_run)
                .get(list_runs)
                .layer(DefaultBodyLimit::max(MAX_RUN_BODY_BYTES)),
        )
        .route("/runs/{id}", get(get_run).delete(delete_run))
        .route("/runs/{id}/messages", get(get_messages))
        .route("/runs/{id}/trace", get(get_trace))
        .route("/runs/{id}/events", get(stream_events))
        .route("/runs/{id}/cancel", post(cancel_run))
        .route("/runs/{id}/feedback", post(run_feedback))
        .route("/runs/{id}/plan", post(answer_plan))
        .route("/runs/{id}/approvals/{approval_id}", post(decide_approval))
        .route("/runs/{id}/guide/{step_id}", post(answer_guide_step))
        .route("/held", get(list_held))
        .route("/held/{id}", get(get_held).post(decide_held))
        .route("/runs/{id}/files", get(list_files))
        .route("/runs/{id}/files/{*path}", get(download_file))
        .route("/events", get(stream_notifications))
        .route("/compact", post(compact_conversation))
        .route("/tools", get(list_tools))
        .route("/skills", get(list_skills))
        .route("/skills/{name}", get(get_skill).put(put_skill))
        .route("/google", get(get_own_google).delete(delete_own_google))
        .route("/google/authorize", post(authorize_own_google))
        .route("/google/callback", post(own_google_callback))
        .route("/google/accounts/authorize", post(authorize_more_google))
        .route("/google/accounts/{id}", axum::routing::delete(delete_more_google))
        .route("/slack", get(get_own_slack).delete(delete_own_slack))
        .route("/slack/authorize", post(authorize_own_slack))
        .route("/slack/callback", post(own_slack_callback))
        .route("/tools/{name}/call", post(call_tool))
        .route("/tools/off", get(list_tools_off))
        .route("/tools/{name}/off", axum::routing::put(put_tool_off))
        .route("/egress", get(list_egress).delete(clear_egress))
        .route("/models", get(list_models))
        .route("/defaults", get(defaults))
        .route(
            "/memory",
            get(list_memory).post(add_memory).delete(forget_all),
        )
        .route("/memory/profile", get(get_profile).put(set_profile))
        .route("/memory/export", post(export_memory))
        .route("/memory/graph", get(memory_graph))
        .route("/memory/import", post(import_memory).layer(DefaultBodyLimit::max(MAX_MEMORY_IMPORT_BYTES)))
        .route("/memory/{id}", get(get_memory).patch(edit_memory).delete(forget_memory))
        .route("/memory/{id}/history", get(memory_history))
        .route("/records", get(list_records).delete(drop_all_records))
        .route(
            "/records/{name}",
            get(get_records).post(save_records).delete(drop_records),
        )
        .route(
            "/actions",
            get(list_actions).post(save_action).layer(DefaultBodyLimit::max(MAX_ACTION_BODY_BYTES)),
        )
        // A recording is the one other body with room for media.
        .route(
            "/actions/draft",
            post(draft_action).layer(DefaultBodyLimit::max(MAX_RECORDING_BODY_BYTES)),
        )
        .route(
            "/actions/{id}",
            get(get_action)
                .put(update_action)
                .delete(delete_action)
                .layer(DefaultBodyLimit::max(MAX_ACTION_BODY_BYTES)),
        )
        .route("/actions/{id}/frames", get(action_frames))
        .route("/speech", get(get_speech))
        .route(
            "/speech/transcribe",
            post(transcribe_recording).layer(DefaultBodyLimit::max(cedar_voice::wav::MAX_BYTES)),
        )
        .route(
            "/admin/speech",
            axum::routing::put(put_speech).delete(delete_speech),
        )
        .route("/images", get(get_images))
        .route("/admin/images", axum::routing::put(put_images))
        .route("/admin/images/local", axum::routing::delete(delete_local_images))
        .route("/tts", get(get_tts))
        .route("/tts/speak", post(speak_piece))
        .route("/admin/tts", axum::routing::put(put_tts))
        .route("/admin/tts/local", axum::routing::delete(delete_local_tts))
        .route("/admin/integrations", get(get_integrations))
        .route("/admin/models", get(get_models))
        .route("/admin/server-models", post(list_server_models))
        .route("/admin/settings", get(get_settings).put(put_settings))
        .route("/admin/skills", post(create_skill))
        .route("/admin/skills/{name}", axum::routing::put(edit_skill).delete(delete_skill))
        .route(
            "/admin/models/{id}",
            axum::routing::put(put_model).delete(delete_model),
        )
        .route("/admin/models/{id}/stats", get(get_model_stats))
        .route(
            "/admin/integrations/web-search",
            axum::routing::put(put_search_engine),
        )
        .route(
            "/admin/integrations/searxng",
            axum::routing::put(put_searxng_url).delete(delete_searxng_url),
        )
        .route(
            "/admin/integrations/linkup",
            axum::routing::put(put_linkup_key).delete(delete_linkup_key),
        )
        .route(
            "/admin/integrations/brave",
            axum::routing::put(put_brave_key).delete(delete_brave_key),
        )
        .route(
            "/admin/integrations/bestbuy",
            axum::routing::put(put_bestbuy_key).delete(delete_bestbuy_key),
        )
        .route(
            "/admin/integrations/serpapi",
            axum::routing::put(put_serpapi_key).delete(delete_serpapi_key),
        )
        .route(
            "/admin/integrations/slack",
            axum::routing::put(put_slack_token).delete(delete_slack_token),
        )
        .route(
            "/admin/integrations/slack/client",
            axum::routing::put(put_slack_client).delete(delete_slack_client),
        )
        .route(
            "/admin/integrations/google",
            axum::routing::delete(delete_google),
        )
        .route(
            "/admin/integrations/google/client",
            axum::routing::put(put_google_client).delete(delete_google_client),
        )
        .route(
            "/admin/integrations/google/authorize",
            post(authorize_google),
        )
        .route("/admin/integrations/google/callback", post(google_callback))
        .route("/admin/integrations/google/accounts/authorize", post(authorize_server_google))
        .route("/admin/integrations/google/accounts/{id}", axum::routing::delete(delete_server_google))
        .route("/admin/tools", get(get_personal_tools))
        .route("/admin/tools/{name}/setup", post(setup_personal_tool))
        .route(
            "/admin/tools/{name}/secrets/{secret}",
            axum::routing::put(put_tool_secret).delete(delete_tool_secret),
        )
        .route("/admin/marketplace", get(browse_marketplace))
        .route(
            "/admin/marketplace/{name}",
            axum::routing::delete(uninstall_tool),
        )
        .route("/admin/marketplace/{name}/install", post(install_tool))
        .merge(crate::vault::routes())
        .merge(crate::credentials::api::routes())
        .route("/admin/mcp", get(list_mcp_servers))
        .route("/admin/mcp/probe", post(probe_mcp_server))
        .route("/admin/mcp/{id}", axum::routing::put(put_mcp_server).delete(delete_mcp_server))
        .route("/admin/mcp/{id}/refresh", post(refresh_mcp_server))
        .route("/admin/mcp/{id}/authorize", post(authorize_mcp_server))
        .route("/admin/mcp/{id}/callback", post(mcp_server_callback))
        .route("/admin/mcp/{id}/tools", get(list_mcp_tools))
        .route("/admin/mcp/{id}/tools/approve", post(approve_mcp_tools))
        .route("/admin/mcp/{id}/tools/{remote}", axum::routing::patch(review_mcp_tool))
        .route("/admin/mcp/{id}/reviews", get(list_mcp_reviews))
        // Before `route_layer`, so the added routes need a key like the rest.
        .merge(extra_v1)
        // Inside `require_auth` (added after it), so the owner is known: what a request sends
        // out is recorded as theirs.
        .route_layer(middleware::from_fn_with_state(state.egress.clone(), crate::egress::in_scope))
        .route_layer(middleware::from_fn_with_state(
            state.auth.clone(),
            auth::require_auth,
        ));

    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .nest("/v1", v1)
        .merge(extra_public)
        .fallback(|| async { AppError::NotFound("no such route") })
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// `Json` / `Query` that report malformed input in our own error format.
#[derive(FromRequest)]
#[from_request(via(axum::Json), rejection(AppError))]
pub(crate) struct ApiJson<T>(pub(crate) T);

#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Query), rejection(AppError))]
pub(crate) struct ApiQuery<T>(pub(crate) T);

fn parse_run_id(raw: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(raw).map_err(|_| AppError::NotFound("run not found"))
}

/// Fetch a run the caller owns. Other people's runs look exactly like missing ones.
async fn owned_run(state: &AppState, owner: &Owner, raw_id: &str) -> Result<Run, AppError> {
    let id = parse_run_id(raw_id)?;
    match state.store.get_run(id).await? {
        Some(run) if run.owner == owner.0 => Ok(run),
        _ => Err(AppError::NotFound("run not found")),
    }
}

/// The model a request gets and the reasoning level it sends.
struct ResolvedModel {
    id: String,
    name: String,
    reasoning: Option<String>,
    /// Whether the entry takes images (and is shown attached PDFs' first pages).
    multimodal: bool,
    /// The most tokens one reply of the entry may take.
    max_tokens: u32,
}

/// The model a request gets: the registered entry it named (by id, or by model name when only
/// one entry has it), else the parent's, else the default entry. The reasoning level is the one
/// asked for, else the parent's when it used the same entry, else the entry's default; it must be
/// one the entry offers.
fn resolve_model(
    models: &[ModelEntry],
    requested: Option<&str>,
    requested_reasoning: Option<&str>,
    parent: Option<&Run>,
) -> Result<ResolvedModel, AppError> {
    if models.is_empty() {
        return Err(AppError::Conflict(
            "no model is registered; an admin adds one under Settings or with PUT /v1/admin/models/{id}"
                .into(),
        ));
    }
    let requested = requested.map(str::trim).filter(|m| !m.is_empty());
    let entry = match requested {
        Some(m) if m.len() > MAX_MODEL_LEN => {
            return Err(AppError::BadRequest("model name is too long".into()))
        }
        Some(m) => {
            let by_id = models.iter().find(|e| e.id == m);
            let by_name = || {
                let mut named = models.iter().filter(|e| e.model == m);
                match (named.next(), named.next()) {
                    (Some(one), None) => Some(one),
                    _ => None,
                }
            };
            by_id
                .or_else(by_name)
                .ok_or_else(|| AppError::BadRequest(format!("model {m:?} is not registered")))?
        }
        None => match parent {
            Some(p) => models.iter().find(|e| e.id == p.model_id).ok_or_else(|| {
                AppError::BadRequest(format!(
                    "the parent run's model {:?} is no longer registered; name another",
                    p.model_id
                ))
            })?,
            None => models
                .iter()
                .find(|e| e.is_default)
                .or_else(|| models.first())
                .expect("checked non-empty"),
        },
    };
    let inherited = parent
        .filter(|p| p.model_id == entry.id)
        .and_then(|p| p.reasoning.as_deref());
    let reasoning = match requested_reasoning.map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => Some(r),
        None => inherited.or(entry.default_reasoning.as_deref()),
    };
    if let Some(r) = reasoning {
        if !entry.reasoning_levels.iter().any(|l| l == r) {
            return Err(AppError::BadRequest(if entry.reasoning_levels.is_empty() {
                format!("model {:?} offers no reasoning levels", entry.id)
            } else {
                format!(
                    "reasoning {r:?} is not offered by model {:?} (one of {})",
                    entry.id,
                    entry.reasoning_levels.join(", ")
                )
            }));
        }
    }
    Ok(ResolvedModel {
        id: entry.id.clone(),
        name: entry.model.clone(),
        reasoning: reasoning.map(String::from),
        multimodal: entry.multimodal,
        max_tokens: entry.max_tokens,
    })
}

/// The model cedar chooses for a request that named none while `model_selection` is off (see
/// [`routing`]): the smallest registered one, or with `big` the biggest, at its default
/// reasoning level. With `images`, among the models that take images when there are any.
fn routed_model(models: &[ModelEntry], images: bool, big: bool) -> Result<ResolvedModel, AppError> {
    let tiers = routing::Tiers::pick(models, images).ok_or_else(|| {
        AppError::Conflict(
            "no model is registered; an admin adds one under Settings or with PUT /v1/admin/models/{id}"
                .into(),
        )
    })?;
    let entry = if big { tiers.big } else { tiers.small };
    Ok(ResolvedModel {
        id: entry.id,
        name: entry.model,
        reasoning: entry.default_reasoning,
        multimodal: entry.multimodal,
        max_tokens: entry.max_tokens,
    })
}

/// Whether a request left the choice of model to cedar: it named no model and no reasoning level
/// (which belongs to a model), and users don't choose models here (`model_selection` is off).
async fn leaves_model_to_cedar(
    state: &AppState,
    model: Option<&str>,
    reasoning: Option<&str>,
) -> Result<bool, AppError> {
    let named = |v: Option<&str>| v.is_some_and(|s| !s.trim().is_empty());
    Ok(!named(model) && !named(reasoning) && !routing::selection_on(&state.store).await?)
}

/// The media types a prompt's files may have: recordings too while the agent can write them
/// down (`audio`, see [`takes_audio`]).
fn attachment_types(audio: bool) -> Vec<&'static str> {
    let mut types = ALLOWED_ATTACHMENT_TYPES.to_vec();
    if audio {
        types.extend(AUDIO_ATTACHMENT_TYPES);
    }
    types
}

/// Whether recordings can be attached: `transcribe_audio` is offered, which takes speech to
/// text to be turned on (and `TRANSCRIPTION` not to be off).
fn takes_audio(state: &AppState) -> bool {
    state.cfg.transcription && state.integrations.media().speech.enabled()
}

/// Check the files sent with a prompt: count, name, media type, that `data` is real base64, the
/// decoded sizes, and that an Office document is one cedar reads. The base64 is kept as sent;
/// decoding here only validates it.
fn validate_attachments(attachments: &[Attachment], audio: bool) -> Result<(), AppError> {
    if attachments.len() > MAX_ATTACHMENTS {
        return Err(AppError::BadRequest(format!(
            "at most {MAX_ATTACHMENTS} attachments per run"
        )));
    }
    let mut total = 0usize;
    for (i, a) in attachments.iter().enumerate() {
        let which = |what: &str| {
            AppError::BadRequest(format!("attachment {} ({:?}): {what}", i + 1, a.name))
        };
        let name = a.name.trim();
        if name.is_empty() {
            return Err(AppError::BadRequest(format!(
                "attachment {}: name must not be empty",
                i + 1
            )));
        }
        if name.chars().count() > MAX_ATTACHMENT_NAME_CHARS || name.chars().any(char::is_control) {
            return Err(which("name is malformed"));
        }
        let is_audio = AUDIO_ATTACHMENT_TYPES.contains(&a.media_type.as_str());
        if is_audio && !audio {
            return Err(which(
                "a recording can be attached once speech to text is turned on, which lets the \
                 agent write it down (Settings, Voice)",
            ));
        }
        if !is_audio && !ALLOWED_ATTACHMENT_TYPES.contains(&a.media_type.as_str()) {
            return Err(which(&format!(
                "media type {:?} is not supported (use one of {})",
                a.media_type,
                attachment_types(audio).join(", ")
            )));
        }
        if a.data.is_empty() {
            return Err(which("data is empty"));
        }
        let too_big = which(&format!("larger than {} MiB", MAX_ATTACHMENT_BYTES >> 20));
        if base64::decoded_len_estimate(a.data.len()) > MAX_ATTACHMENT_BYTES {
            return Err(too_big);
        }
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&a.data)
            .map_err(|_| which("data is not valid base64"))?;
        if decoded.len() > MAX_ATTACHMENT_BYTES {
            return Err(too_big);
        }
        // An Office document is a ZIP archive. One with a password isn't, nor is an older format
        // under a new name, and the agent could read neither.
        if a.office_kind().is_some() && !decoded.starts_with(b"PK\x03\x04") {
            return Err(which(
                "cedar can't read this document: remove its password if it has one, or save it \
                 again as .docx, .xlsx or .pptx",
            ));
        }
        total += decoded.len();
        if total > MAX_ATTACHMENTS_TOTAL_BYTES {
            return Err(AppError::BadRequest(format!(
                "attachments add up to more than {} MiB",
                MAX_ATTACHMENTS_TOTAL_BYTES >> 20
            )));
        }
    }
    Ok(())
}

// -- runs -----------------------------------------------------------------------------------

async fn create_run(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    ApiJson(req): ApiJson<CreateRunRequest>,
) -> Result<(StatusCode, Json<Run>), AppError> {
    let cfg = &state.cfg;

    if req.prompt.trim().is_empty() {
        return Err(AppError::BadRequest("prompt must not be empty".into()));
    }
    if req.prompt.len() > MAX_PROMPT_BYTES {
        return Err(AppError::BadRequest(format!(
            "prompt is longer than {MAX_PROMPT_BYTES} bytes"
        )));
    }
    let attachments = req.attachments.unwrap_or_default();
    validate_attachments(&attachments, takes_audio(&state))?;

    // A continuation inherits its parent's model and system prompt unless the request overrides them.
    let parent = match req.parent_id {
        None => None,
        Some(id) => match state.store.get_run(id).await? {
            Some(run) if run.owner == owner.0 => Some(run),
            _ => return Err(AppError::NotFound("parent run not found")),
        },
    };
    // Once private, a conversation stays so: what was said in it must not reach memory later.
    let private = req.private.unwrap_or(false) || parent.as_ref().is_some_and(|p| p.private);
    let has_images = attachments.iter().any(Attachment::is_image);
    // A run that shows the user how needs someone to show it to, and a screen it can see.
    let guide = req.guide.unwrap_or(false);
    // One that does it while they watch needs the same.
    let operate = req.operate.unwrap_or(false);
    if guide && operate {
        return Err(AppError::BadRequest(
            "a run either shows how (\"guide\") or does it while the user watches (\"operate\"), not both".into(),
        ));
    }
    let on_screen = guide || operate;
    if on_screen && !req.interactive.unwrap_or(false) {
        return Err(AppError::BadRequest(
            "guide and operate need \"interactive\": true: the run is for a user who is at their screen".into(),
        ));
    }
    if on_screen && !guide_supported(&state) {
        return Err(AppError::Conflict(
            "this server can't show how on the computer it runs on: that takes COMPUTER=on and a \
             cedar built with the native-computer feature (the desktop app's is)"
                .into(),
        ));
    }
    // Without a model named, and unless users choose models here, cedar chooses as the run goes
    // (see `routing`); this is the model it starts with.
    let model_auto =
        leaves_model_to_cedar(&state, req.model.as_deref(), req.reasoning.as_deref()).await?;
    // A run that plans first starts on the biggest model.
    let plan_first = crate::plan::wanted(req.plan.unwrap_or(cfg.plan), &req.prompt);
    let model = if model_auto {
        // Showing how is reading screenshots from start to end.
        routed_model(&state.integrations.models(), has_images || on_screen, plan_first)?
    } else {
        resolve_model(
            &state.integrations.models(),
            req.model.as_deref(),
            req.reasoning.as_deref(),
            parent.as_ref(),
        )?
    };
    if on_screen && !model.multimodal {
        return Err(AppError::Conflict(
            "showing how takes a model that reads images, to see the screen (an admin registers \
             one as accepting them under Settings, or with \"multimodal\": true on PUT \
             /v1/admin/models/{id})"
                .into(),
        ));
    }
    // A guide run stays on the model that reads its screenshots.
    let model_auto = model_auto && !on_screen;
    // PDFs and Office documents are fine for any model: they are saved in the workspace for the
    // agent to read.
    if has_images && !model.multimodal && model_auto {
        return Err(AppError::BadRequest(
            "no registered model accepts images (an admin registers one as accepting them under \
             Settings, or with \"multimodal\": true on PUT /v1/admin/models/{id}); PDFs and \
             Office documents can be attached for any model"
                .into(),
        ));
    }
    if has_images && !model.multimodal {
        return Err(AppError::BadRequest(format!(
            "model {:?} does not accept images (an admin registers it as accepting them under \
             Settings, or with \"multimodal\": true on PUT /v1/admin/models/{{id}}); PDFs and \
             Office documents can be attached for any model",
            model.id
        )));
    }
    let max_side = images::max_side(&state.store).await?;
    let attachments = images::downscale_all(attachments, max_side).await;

    let system = match req.system.filter(|s| !s.trim().is_empty()) {
        None => parent
            .as_ref()
            .map_or_else(|| cfg.default_system_prompt.clone(), |p| p.system.clone()),
        Some(s) if s.len() > MAX_SYSTEM_BYTES => {
            return Err(AppError::BadRequest(format!(
                "system is longer than {MAX_SYSTEM_BYTES} bytes"
            )))
        }
        Some(s) => s,
    };

    let locale = match req.locale.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
        None => parent
            .as_ref()
            .map_or_else(|| cfg.default_locale.clone(), |p| p.locale.clone()),
        Some(l) => locale::normalize(l).map_err(AppError::BadRequest)?,
    };
    let timezone = match req.timezone.as_deref().map(str::trim).filter(|z| !z.is_empty()) {
        None => parent
            .as_ref()
            .map_or_else(|| cfg.default_timezone.clone(), |p| p.timezone.clone()),
        Some(z) => Some(timezone::normalize(z).map_err(AppError::BadRequest)?),
    };

    let tools = match req.tools {
        None => parent.as_ref().and_then(|p| p.tools.clone()),
        Some(mut tools) => {
            let current = state.integrations.tools_now(&owner.0).await;
            current
                .validate_selection(&tools)
                .map_err(AppError::BadRequest)?;
            tools.sort();
            tools.dedup();
            Some(tools)
        }
    };

    let skills = match req.skills {
        None => parent.as_ref().map(|p| p.skills.clone()).unwrap_or_default(),
        Some(names) => named_skills(cfg, &state.skills, names)?,
    };

    let max_turns = match req.max_turns {
        None => cfg.max_turns_cap,
        Some(0) => return Err(AppError::BadRequest("max_turns must be at least 1".into())),
        Some(n) => n.min(cfg.max_turns_cap),
    };

    // A continuation without a callback of its own keeps its parent's (the store copies it).
    let callback_url = req
        .callback_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty());
    if private && callback_url.is_some() {
        return Err(AppError::BadRequest(
            "a private run calls no webhook: leave out callback_url, or private".into(),
        ));
    }
    let callback_secret = match req.callback_secret.filter(|s| !s.is_empty()) {
        None => None,
        Some(_) if callback_url.is_none() => {
            return Err(AppError::BadRequest(
                "callback_secret needs a callback_url to sign deliveries to".into(),
            ))
        }
        Some(s) if s.len() > webhooks::MAX_SECRET_LEN => {
            return Err(AppError::BadRequest(format!(
                "callback_secret is longer than {} bytes",
                webhooks::MAX_SECRET_LEN
            )))
        }
        Some(s) => Some(s),
    };
    let callback_url = match callback_url {
        None => None,
        Some(raw) => Some(
            webhooks::check_callback_url(raw, cfg.webhook_allow_private)
                .await
                .map_err(AppError::BadRequest)?,
        ),
    };

    let new = NewRun {
        owner: owner.0,
        prompt: req.prompt,
        system,
        model_id: model.id,
        model: model.name,
        reasoning: model.reasoning,
        model_auto,
        max_turns,
        parent_id: req.parent_id,
        tools,
        skills,
        attachments,
        callback_url,
        callback_secret,
        plan: req.plan.unwrap_or(cfg.plan),
        plan_confirm: req.plan_confirm.unwrap_or(cfg.plan_confirm),
        interactive: req.interactive.unwrap_or(false),
        hold_writes: req.hold_writes.unwrap_or(false),
        guide,
        // Which display is only a guide run's to say.
        guide_display: req.guide_display.filter(|_| on_screen),
        operate,
        locale,
        timezone,
        import_attachments: !private && cfg.records && req.import_attachments.unwrap_or(cfg.records_import_attachments),
        private,
    };
    let run = state.store.insert_run(&new, cfg.max_active_runs_per_key).await?.map_err(|refused| match refused {
        InsertRefused::TooManyActive => AppError::TooManyRequests(format!(
            "at most {} runs may be queued or running per API key",
            cfg.max_active_runs_per_key
        )),
        InsertRefused::ParentNotFound => AppError::NotFound("parent run not found"),
        InsertRefused::ParentActive => AppError::Conflict("the parent run has not finished yet".into()),
        InsertRefused::ParentContinued(child) => AppError::Conflict(format!(
            "the parent run was already continued by run {child}; continue from the latest run instead"
        )),
    })?;

    state.manager.spawn(run.clone());
    Ok((StatusCode::ACCEPTED, Json(run)))
}

// -- tools and integrations -----------------------------------------------------------------

/// The tool groups a run can switch on or off, with what this server offers in each.
async fn list_tools(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<Json<serde_json::Value>, AppError> {
    let tools = state.integrations.tools_ready(&owner.0).await;
    let mut catalog = tools.catalog(&state.integrations.unavailable_reasons());
    // What the owner switched off (`PUT /v1/tools/{name}/off`): listed, and marked.
    let off = state.store.tools_off(&owner.0).await?;
    for group in catalog["groups"].as_array_mut().into_iter().flatten() {
        for tool in group["tools"].as_array_mut().into_iter().flatten() {
            let is_off = tool["name"].as_str().is_some_and(|n| off.contains(n));
            tool["off"] = json!(is_off);
        }
    }
    // What can be called outside a run besides the tools marked `pollable`.
    catalog["sources"] = match state.cfg.web_fetch {
        true => json!([polls::url_source()]),
        false => json!([]),
    };
    Ok(Json(catalog))
}

/// The tools this key's owner switched off, in name order.
async fn list_tools_off(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<Json<serde_json::Value>, AppError> {
    let mut off: Vec<String> = state.store.tools_off(&owner.0).await?.into_iter().collect();
    off.sort();
    Ok(Json(json!({ "tools": off })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolOffBody {
    off: bool,
}

/// Switch a tool off, or back on, for this key's owner (a user, when the chat acts for one):
/// their runs are not offered a tool that is off, whatever a run selects, and it can't be called
/// outside a run. The sandbox tools can't be switched off. Switching on needs no tool of that
/// name to be there, so one whose key was removed since can still be switched back.
async fn put_tool_off(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(name): Path<String>,
    ApiJson(body): ApiJson<ToolOffBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    if body.off {
        let tools = state.integrations.tools_ready(&owner.0).await;
        if tools.get(&name).is_none() {
            return Err(AppError::NotFound("no such tool"));
        }
        if tools.group(&name) == "core" {
            return Err(AppError::BadRequest(format!("{name} is one of the sandbox tools, which can't be switched off")));
        }
    }
    state.store.set_tool_off(&owner.0, &name, body.off).await?;
    Ok(Json(json!({ "name": name, "off": body.off })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EgressQuery {
    before: Option<i64>,
    limit: Option<u32>,
}

/// What cedar sent to outside APIs for this key's owner, newest first: the tool that sent it
/// (if one did), the API, what was sent and what came back, each cut down for reading (see
/// [`crate::egress`]). `before` is the `next_before` of the page before (a time in unix
/// milliseconds); `next_before` is null on the last page.
async fn list_egress(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    ApiQuery(query): ApiQuery<EgressQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    // More than a page, to see whether there is another and to keep the rows of one
    // millisecond (calls made side by side) on the same page.
    let rows = state.store.list_egress_calls(&owner.0, query.before, limit + 50).await?;
    let (rows, next_before) = cedar_egress::page(rows, limit as usize, |(_, call)| call.started_at);
    let off = state.store.tools_off(&owner.0).await?;
    let calls: Vec<serde_json::Value> = rows.iter().map(|(id, call)| crate::egress::call_json(*id, call, &off)).collect();
    Ok(Json(json!({
        "calls": calls,
        "next_before": next_before,
        "recording": state.egress.is_some(),
        "keep_days": crate::egress::KEEP.as_secs() / 86_400,
    })))
}

/// Forget what was recorded for this key's owner.
async fn clear_egress(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<StatusCode, AppError> {
    state.store.clear_egress_calls(&owner.0).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallToolBody {
    #[serde(default)]
    input: serde_json::Value,
}

/// Call one tool outside a run and return what it returned: for a client that watches
/// something and starts a run only when it changed. Only tools listed as `pollable` (and the
/// `url` source) can be called; a tool that fails is a `200` with `is_error`.
async fn call_tool(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(name): Path<String>,
    ApiJson(body): ApiJson<CallToolBody>,
) -> Result<Json<polls::Called>, AppError> {
    if !body.input.is_object() && !body.input.is_null() {
        return Err(AppError::BadRequest("input must be an object".into()));
    }
    let tools = state.integrations.tools_ready(&owner.0).await;
    // A tool the owner switched off is as unknown outside a run as in one.
    if state.store.tools_off(&owner.0).await?.contains(&name) {
        return Err(AppError::NotFound("no such tool"));
    }
    if tools.undiscovered(&name) {
        return Err(AppError::BadGateway(format!("Google's MCP server for {name} can't be reached right now")));
    }
    let called = state
        .polls
        .call(
            &state.cfg,
            &state.store,
            &state.sandboxes,
            &tools,
            &owner,
            &name,
            &body.input,
        )
        .await
        .map_err(|refused| match refused {
            polls::Refused::Unknown => AppError::NotFound("no such tool"),
            polls::Refused::NotPollable => AppError::BadRequest(format!(
                "{name} can't be called outside a run; GET /v1/tools marks the tools that can as pollable"
            )),
        })?;
    Ok(Json(called))
}

/// The registered models a run can name, in picker order.
async fn list_models(State(state): State<AppState>) -> Json<serde_json::Value> {
    let models: Vec<serde_json::Value> = state
        .integrations
        .models()
        .iter()
        .map(ModelEntry::public)
        .collect();
    // Whether users choose among them; off, cedar chooses for the runs that name none.
    let model_selection = match routing::selection_on(&state.store).await {
        Ok(on) => on,
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "could not read model_selection; taking it as off");
            false
        }
    };
    Json(json!({ "models": models, "model_selection": model_selection }))
}

/// What a run gets when it doesn't say: for clients that show the defaults.
async fn defaults(State(state): State<AppState>) -> Result<Json<serde_json::Value>, AppError> {
    let cfg = &state.cfg;
    let default = state.integrations.default_entry();
    Ok(Json(json!({
        "model": default.as_ref().map(|m| m.model.clone()),
        "model_id": default.as_ref().map(|m| m.id.clone()),
        "model_selection": routing::selection_on(&state.store).await?,
        "system": cfg.default_system_prompt,
        "locale": cfg.default_locale,
        "timezone": cfg.default_timezone,
        "locales": locale::LANGUAGES.iter().chain(locale::REGIONS).collect::<Vec<_>>(),
        "max_turns_cap": cfg.max_turns_cap,
        "plan": cfg.plan,
        "plan_confirm": cfg.plan_confirm,
        "tool_approvals": !cfg.tool_approvals.is_empty(),
        // Whether a run can show its user how on the computer cedar runs on (`guide`).
        "guide": guide_supported(&state),
        "always_allow_after": cfg.always_allow_after,
        "attachments": {
            "max_count": MAX_ATTACHMENTS,
            "max_bytes": MAX_ATTACHMENT_BYTES,
            "max_total_bytes": MAX_ATTACHMENTS_TOTAL_BYTES,
            "media_types": attachment_types(takes_audio(&state)),
            "max_image_side": images::max_side(&state.store).await?,
        },
        "memory": cfg.memory.then(|| state.memories.limits_json()),
        "records": cfg.records.then(|| {
            let mut limits = state.records.limits();
            limits["import_attachments"] = json!(cfg.records_import_attachments);
            limits
        }),
    })))
}

// -- memory ---------------------------------------------------------------------------------

#[derive(Deserialize, Default)]
struct MemoryQuery {
    /// A comma-separated list of kinds.
    kind: Option<String>,
    /// Archived and superseded rows instead of active ones.
    #[serde(default)]
    archived: bool,
    q: Option<String>,
}

fn memory_filter(q: &MemoryQuery) -> Result<memory::Filter, AppError> {
    let mut kinds = Vec::new();
    for k in q.kind.iter().flat_map(|k| k.split(',')).map(str::trim).filter(|k| !k.is_empty()) {
        kinds.push(memory::Kind::parse(k).ok_or_else(|| AppError::BadRequest(format!("unknown memory kind {k:?}")))?);
    }
    Ok(memory::Filter { kinds, archived: q.archived, query: q.q.clone() })
}

/// What the caller's runs remember about them, oldest first: active rows (or `?archived=true`),
/// of `?kind=` (comma-separated), matching `?q=`; the profile; the limits.
async fn list_memory(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    axum::extract::Query(q): axum::extract::Query<MemoryQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let items = state.memories.list(&owner.0, &memory_filter(&q)?).await?;
    Ok(Json(json!({
        "items": items,
        "profile": state.memories.profile(&owner.0).await?,
        "limits": state.memories.limits_json(),
    })))
}

#[derive(Deserialize)]
struct AddMemory {
    text: String,
    kind: Option<memory::Kind>,
    pinned: Option<bool>,
    valid_until: Option<chrono::DateTime<chrono::Utc>>,
    subject: Option<String>,
    relation: Option<String>,
    #[serde(default)]
    topics: Vec<String>,
}

fn refused(r: Refused) -> AppError {
    AppError::BadRequest(r.to_string())
}

/// Remember something by hand. The same thing already remembered isn't added twice: that item
/// comes back, with 200 instead of 201.
async fn add_memory(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    ApiJson(req): ApiJson<AddMemory>,
) -> Result<(StatusCode, Json<memory::Memory>), AppError> {
    if !state.cfg.memory {
        return Err(AppError::Conflict(
            "memory is turned off on this server (MEMORY=off)".into(),
        ));
    }
    if req.kind.is_some_and(|k| !k.is_about_user()) {
        return Err(AppError::BadRequest("kind must be fact, preference, instruction or temporary".into()));
    }
    let new = memory::NewMemory {
        kind: req.kind,
        text: req.text,
        subject: req.subject,
        relation: req.relation,
        topics: req.topics,
        source: Some(memory::Source::Api),
        pinned: req.pinned,
        valid_until: req.valid_until,
        ..Default::default()
    };
    match state.memories.remember(&owner.0, new, Actor::User).await? {
        Ok((item, memory::Saved::Added | memory::Saved::Superseded)) => Ok((StatusCode::CREATED, Json(item))),
        Ok((item, _)) => Ok((StatusCode::OK, Json(item))),
        Err(r) => Err(refused(r)),
    }
}

fn memory_id(id: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(id).map_err(|_| AppError::NotFound("memory not found"))
}

async fn get_memory(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
) -> Result<Json<memory::Memory>, AppError> {
    let id = memory_id(&id)?;
    state
        .memories
        .get(&owner.0, id)
        .await?
        .map(Json)
        .ok_or(AppError::NotFound("memory not found"))
}

/// Change one memory: `{text?, kind?, pinned?, archived?, valid_until?, topics?}`.
async fn edit_memory(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
    ApiJson(change): ApiJson<memory::Edit>,
) -> Result<Json<memory::Memory>, AppError> {
    let id = memory_id(&id)?;
    if change.kind.is_some_and(|k| !k.is_about_user()) {
        return Err(AppError::BadRequest("kind must be fact, preference, instruction or temporary".into()));
    }
    let change = memory::Edit { meta: None, ..change };
    match state.memories.edit(&owner.0, id, &change, Actor::User).await? {
        Ok(Some(item)) => Ok(Json(item)),
        Ok(None) => Err(AppError::NotFound("memory not found")),
        Err(r) => Err(refused(r)),
    }
}

#[derive(Deserialize, Default)]
struct GraphQuery {
    /// Archived and superseded rows too, with the edges to what replaced them.
    #[serde(default)]
    archived: bool,
    /// The most nodes; the highest-ranked rows are kept.
    limit: Option<usize>,
}

/// The caller's memory as a network (see [`memory::graph`]): `{nodes, edges, total, left_out}`,
/// each node a memory with its `rank` and `degree`, each edge `{source, target, kind, weight,
/// topics?}`.
async fn memory_graph(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    axum::extract::Query(q): axum::extract::Query<GraphQuery>,
) -> Result<Json<memory::graph::Graph>, AppError> {
    let limit = q.limit.unwrap_or(memory::graph::DEFAULT_NODES);
    Ok(Json(state.memories.graph(&owner.0, q.archived, limit).await?))
}

/// A memory's versions and audit rows: `{versions: [...], ops: [...]}`.
async fn memory_history(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    let id = memory_id(&id)?;
    let (versions, ops) = state
        .memories
        .history(&owner.0, id)
        .await?
        .ok_or(AppError::NotFound("memory not found"))?;
    Ok(Json(json!({ "versions": versions, "ops": ops })))
}

/// Forget one memory for good. Another owner's looks like a missing one.
async fn forget_memory(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let id = memory_id(&id)?;
    if !state.memories.forget(&owner.0, id).await? {
        return Err(AppError::NotFound("memory not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Forget everything the caller's runs remember, the profile and the history included.
async fn forget_all(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<StatusCode, AppError> {
    state.memories.forget_all(&owner.0).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_profile(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<Json<serde_json::Value>, AppError> {
    Ok(Json(json!({ "profile": state.memories.profile(&owner.0).await? })))
}

#[derive(Deserialize)]
struct SetProfile {
    text: String,
}

/// Write the profile by hand. It then stays as written until the user changes or clears it
/// (an empty text), and consolidation leaves it alone.
async fn set_profile(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    ApiJson(req): ApiJson<SetProfile>,
) -> Result<Json<serde_json::Value>, AppError> {
    match state.memories.set_profile(&owner.0, &req.text, Actor::User).await? {
        Ok(profile) => Ok(Json(json!({ "profile": profile }))),
        Err(r) => Err(refused(r)),
    }
}

#[derive(Deserialize)]
struct ExportMemory {
    passphrase: String,
}

/// Everything the owner's runs remember, as a file encrypted to `passphrase` (see
/// [`memory::sealed`]). There is no export that isn't encrypted.
async fn export_memory(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    ApiJson(req): ApiJson<ExportMemory>,
) -> Result<Response, AppError> {
    if req.passphrase.chars().count() < memory::sealed::MIN_PASSPHRASE_CHARS {
        return Err(AppError::BadRequest(format!(
            "passphrase must have at least {} characters",
            memory::sealed::MIN_PASSPHRASE_CHARS
        )));
    }
    let plain = serde_json::to_vec(&state.memories.export(&owner.0).await?).map_err(anyhow::Error::from)?;
    let sealed = tokio::task::spawn_blocking(move || memory::sealed::seal(&req.passphrase, &plain))
        .await
        .map_err(anyhow::Error::from)?
        .map_err(anyhow::Error::from)?;
    let name = format!("cedar-memory-{}.age", chrono::Utc::now().format("%Y-%m-%d"));
    Ok((
        [
            (header::CONTENT_TYPE, "application/age".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        sealed,
    )
        .into_response())
}

/// Bring an export back: `{"encrypted": <the file>, "passphrase"}`. Returns `{added, archived}`.
/// A plain `{items, profile}`, as exports were before they were encrypted, is still taken.
async fn import_memory(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    ApiJson(mut data): ApiJson<serde_json::Value>,
) -> Result<Json<memory::Imported>, AppError> {
    if !state.cfg.memory {
        return Err(AppError::Conflict("memory is turned off on this server (MEMORY=off)".into()));
    }
    if let Some(encrypted) = data["encrypted"].as_str() {
        let passphrase = data["passphrase"]
            .as_str()
            .ok_or_else(|| AppError::BadRequest("passphrase is required to open the file".into()))?
            .to_string();
        let encrypted = encrypted.to_string();
        let plain = tokio::task::spawn_blocking(move || memory::sealed::open(&passphrase, &encrypted))
            .await
            .map_err(anyhow::Error::from)?
            .map_err(|e| AppError::BadRequest(e.to_string()))?;
        data = serde_json::from_slice(&plain)
            .map_err(|_| AppError::BadRequest("the file does not hold a memory export".into()))?;
    }
    if !data["items"].is_array() {
        return Err(AppError::BadRequest(
            "send {encrypted, passphrase}: an encrypted memory export and its passphrase".into(),
        ));
    }
    Ok(Json(state.memories.import(&owner.0, &data).await?))
}

#[derive(Deserialize)]
struct Feedback {
    rating: Option<Rating>,
}

/// The user's verdict on a finished run: `{"rating": "up" | "down" | null}`. A thumbs down
/// archives the procedure the run learned and counts against the ones it followed; a thumbs up
/// counts for them.
async fn run_feedback(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<Feedback>,
) -> Result<Json<serde_json::Value>, AppError> {
    let run = owned_run(&state, &owner, &id).await?;
    if !run.status.is_terminal() {
        return Err(AppError::Conflict("run is still active".into()));
    }
    state.store.set_run_rating(run.id, req.rating).await?;
    let mut archived = Vec::new();
    if let Some(rating) = req.rating {
        archived = memory::feedback(&state.memories, &state.store, &run, rating).await?;
    }
    Ok(Json(json!({ "rating": req.rating, "archived": archived })))
}

// -- records --------------------------------------------------------------------------------

/// The record sets the caller's runs keep for them, oldest first, with their columns and how much fits.
async fn list_records(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<Json<serde_json::Value>, AppError> {
    let sets = state.records.list(&owner.0).await?;
    let columns = state.records.columns_by_set(&owner.0, &sets).await?;
    let sets: Vec<serde_json::Value> = sets
        .iter()
        .map(|s| {
            let mut v = serde_json::to_value(s).unwrap_or_default();
            v["columns"] = json!(columns.get(&s.name).cloned().unwrap_or_default());
            v
        })
        .collect();
    Ok(Json(json!({ "sets": sets, "limits": state.records.limits() })))
}

/// One set with all its records, oldest first.
async fn get_records(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(name): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    let (set, items) = state
        .records
        .records(&owner.0, &name)
        .await?
        .ok_or(AppError::NotFound("record set not found"))?;
    Ok(Json(json!({ "set": set, "records": items })))
}

#[derive(Deserialize)]
struct SaveRecords {
    records: Vec<serde_json::Value>,
    description: Option<String>,
    key: Option<Vec<String>>,
    health_data: Option<bool>,
}

/// Save records by hand, as `records_save` would: a client uploading a weekly export straight
/// into a set. `201` when the set is new, else `200`.
async fn save_records(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(name): Path<String>,
    ApiJson(req): ApiJson<SaveRecords>,
) -> Result<(StatusCode, Json<records::Saved>), AppError> {
    if !state.cfg.records {
        return Err(AppError::Conflict(
            "records are turned off on this server (RECORDS=off)".into(),
        ));
    }
    let existed = state.records.get(&owner.0, &name).await?.is_some();
    let opts = SaveOptions {
        description: req.description.as_deref(),
        key: req.key.as_deref(),
        health_data: req.health_data,
        run_id: None,
    };
    match state.records.save(&owner.0, &name, &req.records, opts).await? {
        Ok(saved) if existed => Ok((StatusCode::OK, Json(saved))),
        Ok(saved) => Ok((StatusCode::CREATED, Json(saved))),
        Err(full @ (records::Refused::FullSets(_) | records::Refused::FullSet(_))) => {
            Err(AppError::Conflict(full.to_string()))
        }
        Err(refused) => Err(AppError::BadRequest(refused.to_string())),
    }
}

/// Delete one set. Another owner's looks like a missing one.
async fn drop_records(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(name): Path<String>,
) -> Result<StatusCode, AppError> {
    if !state.records.drop(&owner.0, &name).await? {
        return Err(AppError::NotFound("record set not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Delete every set the caller keeps.
async fn drop_all_records(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<StatusCode, AppError> {
    state.records.drop_all(&owner.0).await?;
    Ok(StatusCode::NO_CONTENT)
}

// -- actions --------------------------------------------------------------------------------

fn action_refused(r: actions::Refused) -> AppError {
    match r {
        actions::Refused::Full | actions::Refused::NoStorage => AppError::Conflict(r.to_string()),
        _ => AppError::BadRequest(r.to_string()),
    }
}

fn action_id(raw: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(raw).map_err(|_| AppError::NotFound("action not found"))
}

/// The registered model a recording goes to: the one named, else one that takes video when
/// there is a video, else one that takes images when there are frames; the default model first
/// among those that can. The flag says whether it gets the video.
fn recording_model(models: &[ModelEntry], recording: &Recording) -> Result<(ModelEntry, bool), AppError> {
    let has_video = recording.video.is_some();
    let has_frames = !recording.frames.is_empty();
    let suits = |m: &ModelEntry| (has_video && m.video) || (has_frames && m.multimodal);
    if let Some(wanted) = recording.model.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        let entry = models
            .iter()
            .find(|m| m.id == wanted)
            .ok_or_else(|| AppError::BadRequest(format!("model {wanted:?} is not registered")))?;
        if !suits(entry) {
            return Err(AppError::Conflict(format!(
                "model {wanted:?} takes neither the video nor the frames of a recording; an admin marks what a model takes under Settings, or with \"video\" and \"multimodal\" on PUT /v1/admin/models/{{id}}"
            )));
        }
        return Ok((entry.clone(), has_video && entry.video));
    }
    let pick = |can: &dyn Fn(&ModelEntry) -> bool| {
        models.iter().find(|m| m.is_default && can(m)).or_else(|| models.iter().find(|m| can(m))).cloned()
    };
    if has_video {
        if let Some(entry) = pick(&|m| m.video) {
            return Ok((entry, true));
        }
    }
    if has_frames {
        if let Some(entry) = pick(&|m| m.multimodal) {
            return Ok((entry, false));
        }
    }
    Err(AppError::Conflict(if has_frames {
        "no registered model takes video or images, so nothing here can watch a recording; an admin marks a model that does under Settings, or with \"video\" or \"multimodal\" on PUT /v1/admin/models/{id}".into()
    } else {
        "no registered model takes video; send the recording's frames too, for a model that takes images".into()
    }))
}

/// The caller's saved actions, oldest first, with what a recording may carry and whether this
/// server can watch one and keep a password.
async fn list_actions(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<Json<serde_json::Value>, AppError> {
    let models = state.integrations.models();
    Ok(Json(json!({
        "actions": state.actions.list(&owner.0).await?,
        "limits": state.actions.limits(),
        "enabled": state.cfg.actions,
        "recording": {
            "video": models.iter().any(|m| m.video),
            "frames": models.iter().any(|m| m.multimodal),
            "video_types": actions::VIDEO_TYPES,
        },
        "secrets": state.actions.stores_secrets(),
        "browser": state.cfg.browser.enabled,
        // What the `computer` tool works here, for a client that says where an action can run:
        // `container`, `own` (the computer cedar runs on), or `null` without the tool.
        "computer": match computer_desktop(&state).await {
            Some(actions::Desktop::Own) => json!("own"),
            Some(actions::Desktop::Container) => json!("container"),
            None => serde_json::Value::Null,
        },
    })))
}

/// What the `computer` tool works on this server right now, if it is on.
async fn computer_desktop(state: &AppState) -> Option<actions::Desktop> {
    let computers = state.computers.as_ref()?;
    Some(match computers.runtime().await {
        ComputerRuntime::Native => actions::Desktop::Own,
        ComputerRuntime::Docker => actions::Desktop::Container,
    })
}

/// What an owner's runs have to carry a saved action out with, going by their tools.
async fn action_hands(state: &AppState, tools: &[(String, String)]) -> actions::Hands {
    let has = |name: &str| tools.iter().any(|(n, _)| n == name);
    actions::Hands {
        browser: has("browser"),
        computer: if has("computer") { computer_desktop(state).await } else { None },
    }
}

async fn get_action(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
) -> Result<Json<actions::Action>, AppError> {
    state
        .actions
        .get(&owner.0, action_id(&id)?)
        .await?
        .map(Json)
        .ok_or(AppError::NotFound("action not found"))
}

/// The pictures kept with an action, each with what it shows: `{frames: [{shows, media_type,
/// data}]}`, the data base64.
async fn action_frames(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    let id = action_id(&id)?;
    if state.actions.get(&owner.0, id).await?.is_none() {
        return Err(AppError::NotFound("action not found"));
    }
    Ok(Json(json!({ "frames": state.actions.frames(&owner.0, id).await? })))
}

/// Turn a screen recording into steps for the agent: one call to a model that can watch it.
/// Nothing is saved; the caller shows the draft to the user and saves what they make of it.
async fn draft_action(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    ApiJson(recording): ApiJson<Recording>,
) -> Result<Json<serde_json::Value>, AppError> {
    recording.check().map_err(action_refused)?;
    let (model, as_video) = recording_model(&state.integrations.models(), &recording)?;
    let llm = state.llm.client_for(&model.id).ok_or_else(|| {
        AppError::Conflict(format!("model {:?} is no longer registered", model.id))
    })?;
    // The steps are written for the tools this owner's runs have.
    let tools: Vec<(String, String)> = state
        .integrations
        .tools_ready(&owner.0)
        .await
        .definitions()
        .iter()
        .filter_map(|d| Some((d["name"].as_str()?.to_string(), d["description"].as_str()?.to_string())))
        .collect();
    let hands = action_hands(&state, &tools).await;
    let (draft, usage) = actions::draft(llm.as_ref(), &model.model, model.max_tokens, &recording, as_video, &tools, hands)
        .await
        .map_err(|e| AppError::BadGateway(format!("could not turn the recording into steps: {e:#}")))?;
    Ok(Json(json!({
        "draft": draft,
        "model": model.model,
        "model_id": model.id,
        "watched": if as_video { "video" } else { "frames" },
        "usage": usage,
    })))
}

/// Save an action: the steps as the user approved them, and the passwords they chose to keep.
async fn save_action(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    ApiJson(input): ApiJson<ActionInput>,
) -> Result<(StatusCode, Json<actions::Action>), AppError> {
    let saved = state.actions.save(&owner.0, &input).await?.map_err(action_refused)?;
    Ok((StatusCode::CREATED, Json(saved)))
}

/// Change an action. A secret sent without a value keeps its saved one; one left out is forgotten.
async fn update_action(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
    ApiJson(input): ApiJson<ActionInput>,
) -> Result<Json<actions::Action>, AppError> {
    state
        .actions
        .update(&owner.0, action_id(&id)?, &input)
        .await?
        .ok_or(AppError::NotFound("action not found"))?
        .map(Json)
        .map_err(action_refused)
}

/// Delete an action and the secrets kept with it. Another owner's looks like a missing one.
async fn delete_action(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    if !state.actions.delete(&owner.0, action_id(&id)?).await? {
        return Err(AppError::NotFound("action not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Check the skills a run names: installed ones, at most [`skills::MAX_NAMED`], each once.
fn named_skills(cfg: &Config, installed: &crate::skills::Skills, names: Vec<String>) -> Result<Vec<String>, AppError> {
    let mut out: Vec<String> = Vec::new();
    for name in names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
        if !out.iter().any(|o| o == name) {
            out.push(name.to_string());
        }
    }
    if out.is_empty() {
        return Ok(out);
    }
    if !cfg.skills || installed.dir().is_none() {
        return Err(AppError::BadRequest("this server offers no skills (see SKILLS_DIR)".into()));
    }
    if out.len() > skills::MAX_NAMED {
        return Err(AppError::BadRequest(format!("a run may name at most {} skills", skills::MAX_NAMED)));
    }
    let (installed, _) = installed.load();
    for name in &out {
        if !installed.iter().any(|s| &s.name == name) {
            return Err(AppError::BadRequest(format!("there is no skill named {name:?}")));
        }
    }
    Ok(out)
}

/// The server's skills, for clients that let people choose them, with what each needs. An admin
/// also sees the folders that were left out, and why.
async fn list_skills(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Extension(admin): Extension<Admin>,
) -> Result<Json<serde_json::Value>, AppError> {
    let cfg = &state.cfg;
    let (found, left_out) = state.skills.load();
    let off = state.store.skills_off(&owner.0).await?;
    let dir = state.skills.dir();
    let mut out = json!({
        "enabled": cfg.skills && dir.is_some(),
        // `SKILLS=off`: choosing a folder would change nothing.
        "turned_off": !cfg.skills,
        "skills": found.iter().map(|s| skills::summary_for(s, !off.contains(&s.name))).collect::<Vec<_>>(),
        "limits": { "named_per_run": skills::MAX_NAMED },
    });
    if admin.0 {
        out["left_out"] = json!(left_out);
        // Where they are read from, for an admin's Settings (the desktop app's folder picker).
        out["dir"] = json!(dir.map(|d| d.to_string_lossy().into_owned()));
    }
    Ok(Json(out))
}

/// One skill with its instructions.
async fn get_skill(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(name): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    let (found, _) = state.skills.load();
    let skill = found.into_iter().find(|s| s.name == name).ok_or(AppError::NotFound("skill not found"))?;
    let off = state.store.skills_off(&owner.0).await?;
    let mut out = skills::summary_for(&skill, !off.contains(&skill.name));
    out["instructions"] = json!(skill.body);
    Ok(Json(out))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillSwitch {
    enabled: bool,
}

/// Switch a skill on or off for this key's owner (a user, when the chat acts for one): runs of
/// theirs are not told of a skill that is off and can't read it, unless a run names it.
async fn put_skill(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(name): Path<String>,
    ApiJson(body): ApiJson<SkillSwitch>,
) -> Result<Json<serde_json::Value>, AppError> {
    let (found, _) = state.skills.load();
    let skill = found.into_iter().find(|s| s.name == name).ok_or(AppError::NotFound("skill not found"))?;
    state.store.set_skill_on(&owner.0, &skill.name, body.enabled).await?;
    Ok(Json(skills::summary_for(&skill, body.enabled)))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct NewSkill {
    name: String,
    description: String,
    instructions: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillText {
    description: String,
    instructions: String,
}

/// `POST /v1/admin/skills`: an admin writes a new skill (Settings → Skills → New skill), a folder
/// with a `SKILL.md` in the skills folder. Runs have it from the next one on.
async fn create_skill(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Extension(owner): Extension<Owner>,
    ApiJson(body): ApiJson<NewSkill>,
) -> Result<(StatusCode, Json<serde_json::Value>), AppError> {
    require_admin(admin)?;
    let out = write_skill(&state, &owner, &body.name, &body.description, &body.instructions, true).await?;
    Ok((StatusCode::CREATED, out))
}

/// `PUT /v1/admin/skills/{name}`: an admin changes a skill's description and instructions. Its
/// other frontmatter (license, metadata) and its files are kept.
async fn edit_skill(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Extension(owner): Extension<Owner>,
    Path(name): Path<String>,
    ApiJson(body): ApiJson<SkillText>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    write_skill(&state, &owner, &name, &body.description, &body.instructions, false).await
}

/// `DELETE /v1/admin/skills/{name}`: an admin deletes a skill. Its folder is moved to `.deleted/`
/// in the skills folder (where skills aren't read from), so it can be got back; `kept` says where.
async fn delete_skill(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(name): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    if !state.cfg.skills {
        return Err(AppError::BadRequest("skills are turned off on this server (SKILLS=off)".into()));
    }
    let Some(dir) = state.skills.dir() else {
        return Err(AppError::NotFound("skill not found"));
    };
    let gone = name.clone();
    let moved = tokio::task::spawn_blocking(move || skills::remove(&dir, &gone))
        .await
        .map_err(|e| AppError::Internal(anyhow::anyhow!("deleting the skill: {e}")))?;
    match moved {
        Ok(kept) => Ok(Json(json!({ "name": name, "deleted": true, "kept": kept }))),
        Err(skills::WriteError::Invalid(why)) => Err(AppError::BadRequest(why)),
        Err(skills::WriteError::NotFound) => Err(AppError::NotFound("skill not found")),
        Err(skills::WriteError::Exists) => Err(AppError::Conflict("already there".into())),
        Err(skills::WriteError::Io(e)) => Err(AppError::Internal(e)),
    }
}

async fn write_skill(
    state: &AppState,
    owner: &Owner,
    name: &str,
    description: &str,
    instructions: &str,
    create: bool,
) -> Result<Json<serde_json::Value>, AppError> {
    if !state.cfg.skills {
        return Err(AppError::BadRequest("skills are turned off on this server (SKILLS=off)".into()));
    }
    let Some(dir) = state.skills.dir() else {
        return Err(AppError::BadRequest("this server has no skills folder: choose one first (skills_dir)".into()));
    };
    let (name, description, instructions) = (name.to_string(), description.to_string(), instructions.to_string());
    let written = tokio::task::spawn_blocking(move || skills::write(&dir, &name, &description, &instructions, create))
        .await
        .map_err(|e| AppError::Internal(anyhow::anyhow!("writing the skill: {e}")))?;
    let skill = match written {
        Ok(skill) => skill,
        Err(skills::WriteError::Invalid(why)) => return Err(AppError::BadRequest(why)),
        Err(skills::WriteError::NotFound) => return Err(AppError::NotFound("skill not found")),
        Err(skills::WriteError::Exists) => {
            return Err(AppError::Conflict("a skill (or another folder) of that name is already there".into()))
        }
        Err(skills::WriteError::Io(e)) => return Err(AppError::Internal(e)),
    };
    let off = state.store.skills_off(&owner.0).await?;
    let mut out = skills::summary_for(&skill, !off.contains(&skill.name));
    out["instructions"] = json!(skill.body);
    Ok(Json(out))
}

fn require_admin(admin: Admin) -> Result<(), AppError> {
    if admin.0 {
        Ok(())
    } else {
        Err(AppError::Forbidden(
            "this API key may not manage integrations (see CEDAR_ADMIN_KEYS)",
        ))
    }
}

async fn get_integrations(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(state.integrations.status().await?))
}

/// Speech to text (see [`crate::media::speech`]): where recordings are written down, how far
/// the download for this computer is, and whether the agent may use it (`tool`). Any key may
/// ask: clients show the microphone by it. The provider's key is never in the answer.
async fn get_speech(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(speech_status(&state))
}

fn speech_status(state: &AppState) -> serde_json::Value {
    let mut status = state.integrations.speech_status();
    status["tool"] = json!(state.cfg.transcription);
    status["tool_max_seconds"] = json!(crate::tools::TRANSCRIBE_MAX_SECONDS);
    status
}

/// Choose where recordings are written down: `{"mode": "off" | "local" | "remote",
/// "base_url"?, "model"?, "api_key"?}`, or `{"enabled"}` as older clients send it (this
/// computer, or off). `202` while the model for this computer is still being downloaded.
async fn put_speech(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<crate::integrations::SpeechSpec>,
) -> Result<(StatusCode, Json<serde_json::Value>), AppError> {
    require_admin(admin)?;
    state.integrations.set_speech(body).await?;
    let status = speech_status(&state);
    let code = match status["state"].as_str() {
        Some("installing") => StatusCode::ACCEPTED,
        _ => StatusCode::OK,
    };
    Ok((code, Json(status)))
}

/// Delete what was downloaded for speech to text on this computer; if that was the choice,
/// speech to text is off (a provider stays chosen).
async fn delete_speech(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    state.integrations.remove_speech().await?;
    Ok(Json(speech_status(&state)))
}

/// Write a dictated recording down. The body is the recording itself, a WAV file (16-bit PCM or
/// 32-bit float, at most two minutes; 16,000 samples a second on one channel is what the model
/// takes); the answer is `{"text"}`, empty when nothing was said. Neither is stored or logged.
async fn transcribe_recording(
    State(state): State<AppState>,
    recording: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, AppError> {
    use crate::media::speech::Refusal;
    match state.integrations.media().speech.transcribe(&recording).await {
        Ok(text) => Ok(Json(json!({ "text": text }))),
        Err(Refusal::NotReady) => Err(AppError::Conflict("speech to text is not turned on".into())),
        Err(Refusal::Installing) => Err(AppError::Conflict(
            "the speech model is still being downloaded".into(),
        )),
        Err(Refusal::Audio(e)) => Err(AppError::BadRequest(e.to_string())),
        Err(Refusal::Failed(e)) => Err(AppError::BadGateway(e)),
    }
}

/// Image generation (see [`crate::media::images`]): where pictures are made, if anywhere. Any
/// key may ask; the provider's key is never in the answer.
async fn get_images(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(state.integrations.images_status())
}

/// Choose where pictures are made: `{"mode": "off" | "local" | "remote", "base_url"?, "model"?,
/// "api_key"?}`. `202` while the model for this computer is still being downloaded.
async fn put_images(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<crate::integrations::ImagesSpec>,
) -> Result<(StatusCode, Json<serde_json::Value>), AppError> {
    require_admin(admin)?;
    state.integrations.set_images(body).await?;
    let status = state.integrations.images_status();
    let code = match status["local"]["state"].as_str() {
        Some("installing") => StatusCode::ACCEPTED,
        _ => StatusCode::OK,
    };
    Ok((code, Json(status)))
}

/// Delete the image model that was downloaded for this computer.
async fn delete_local_images(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    state.integrations.remove_local_images().await?;
    Ok(Json(state.integrations.images_status()))
}

/// Text to speech (see [`crate::media::tts`]): where text is read aloud, if anywhere, and in
/// which voice. Any key may ask; the provider's key is never in the answer.
async fn get_tts(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(state.integrations.tts_status())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpeakBody {
    text: String,
    /// Which piece of the text to read, from 0.
    #[serde(default)]
    piece: usize,
    voice: Option<String>,
    language: Option<String>,
}

/// Read a piece of a text to a person: `{"text", "piece"?, "voice"?, "language"?}`. The answer is
/// a WAV file of that piece, with the number of pieces in `x-speech-pieces`. Neither the text nor
/// the sound is stored or logged.
async fn speak_piece(State(state): State<AppState>, ApiJson(body): ApiJson<SpeakBody>) -> Result<Response, AppError> {
    use crate::media::tts::{Refusal, Request};
    if !state.cfg.speech_generation {
        return Err(AppError::Conflict("text to speech is turned off on this server".into()));
    }
    let request = Request { text: body.text, voice: body.voice, language: body.language };
    let (audio, pieces) = state.integrations.media().tts.speak_piece(&request, body.piece).await.map_err(|e| match e {
        Refusal::NotReady(why) => AppError::Conflict(why.into()),
        Refusal::Request(why) => AppError::BadRequest(why),
        Refusal::Failed(why) => AppError::BadGateway(why),
    })?;
    let headers = [("content-type", "audio/wav".to_string()), ("cache-control", "no-store".into()), ("x-speech-pieces", pieces.to_string())];
    Ok((headers, cedar_voice::wav::encode(&audio)).into_response())
}

/// Choose where text is read aloud: `{"mode": "off" | "local" | "remote", "voice"?, "base_url"?,
/// "model"?, "api_key"?}`. `202` while the model for this computer is still being downloaded.
async fn put_tts(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<crate::integrations::TtsSpec>,
) -> Result<(StatusCode, Json<serde_json::Value>), AppError> {
    require_admin(admin)?;
    state.integrations.set_tts(body).await?;
    let status = state.integrations.tts_status();
    let code = match status["local"]["state"].as_str() {
        Some("installing") => StatusCode::ACCEPTED,
        _ => StatusCode::OK,
    };
    Ok((code, Json(status)))
}

/// Delete the text-to-speech model that was downloaded for this computer.
async fn delete_local_tts(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    state.integrations.remove_local_tts().await?;
    Ok(Json(state.integrations.tts_status()))
}

/// The server-wide settings an admin can change (`GET`/`PUT /v1/admin/settings`). A field left
/// out keeps its value; `null` goes back to the default.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsBody {
    /// The longer side, in pixels, attached images are downscaled to.
    #[serde(default, deserialize_with = "crate::integrations::present")]
    max_image_side: Option<Option<u32>>,
    /// How many minutes a conversation's sandbox keeps running after a turn before it is paused.
    #[serde(default, deserialize_with = "crate::integrations::present")]
    sandbox_idle_minutes: Option<Option<u32>>,
    /// What runs conversations' sandboxes: `docker` (the default) or `openshell`.
    #[serde(default, deserialize_with = "crate::integrations::present")]
    sandbox_runtime: Option<Option<String>>,
    /// The longest a run may take, in seconds (waits for the client not counted). Unset:
    /// `RUN_TIMEOUT_SECS`.
    #[serde(default, deserialize_with = "crate::integrations::present")]
    run_timeout_secs: Option<Option<u64>>,
    /// What the `computer` tool works: `docker` (a desktop in a container) or `native` (the
    /// computer cedar runs on). Unset: `COMPUTER_RUNTIME`.
    #[serde(default, deserialize_with = "crate::integrations::present")]
    computer_runtime: Option<Option<String>>,
    /// Whether users choose the model of a run themselves. Off (the default), cedar chooses
    /// among the registered models by their size (see [`crate::routing`]).
    #[serde(default, deserialize_with = "crate::integrations::present")]
    model_selection: Option<Option<bool>>,
    /// The folder skills are read from: an absolute path to a folder on the computer cedar runs
    /// on (the desktop app's folder picker sets it). `null` goes back to `SKILLS_DIR`.
    #[serde(default, deserialize_with = "crate::integrations::present")]
    skills_dir: Option<Option<String>>,
}

async fn settings_json(state: &AppState) -> Result<serde_json::Value, AppError> {
    Ok(json!({
        "max_image_side": images::saved_max_side(&state.store).await?,
        "sandbox_idle_minutes": manager::saved_idle_minutes(&state.store).await?,
        "sandbox_runtime": sandbox::saved_runtime(&state.store).await?.map(sandbox::Runtime::as_str),
        "run_timeout_secs": manager::saved_run_timeout_secs(&state.store).await?,
        "computer_runtime": computer::saved_runtime(&state.store).await?.map(ComputerRuntime::as_str),
        // Whether the `computer` tool is on at all (`COMPUTER`), and whether this cedar can
        // drive the computer it runs on (built with the `native-computer` feature).
        "computer_enabled": state.computers.is_some(),
        "native_computer_supported": state.computers.as_ref().is_some_and(|c| c.native_supported()),
        "model_selection": routing::selection_on(&state.store).await?,
        // The folder an admin chose for skills; null while `SKILLS_DIR` applies.
        "skills_dir": crate::skills::saved_dir(&state.store).await?.map(|d| d.to_string_lossy().into_owned()),
        // Where OpenShell can't run (Windows), sandboxes always run on Docker.
        "openshell_supported": sandbox::OPENSHELL_SUPPORTED,
        // With encryption on, sandboxes run on Docker and OpenShell can't be chosen (why:
        // `sandbox::OPENSHELL_WITH_ENCRYPTION`).
        "openshell_blocked_by_encryption": state.sandboxes.sealing(),
        // The OS cedar runs on (`linux`, `macos`, `windows`), for the steps that set OpenShell up.
        "server_os": std::env::consts::OS,
        "defaults": {
            "sandbox_runtime": sandbox::Runtime::Docker.as_str(),
            // `COMPUTER_RUNTIME`, which applies while no admin has saved `computer_runtime`.
            "computer_runtime": state.cfg.computer.runtime.as_str(),
            "max_image_side": images::DEFAULT_MAX_SIDE,
            "min_max_image_side": images::MIN_MAX_SIDE,
            "max_max_image_side": images::MAX_MAX_SIDE,
            "sandbox_idle_minutes": manager::DEFAULT_IDLE_MINUTES,
            "max_sandbox_idle_minutes": manager::MAX_IDLE_MINUTES,
            // `RUN_TIMEOUT_SECS`, which applies while no admin has saved `run_timeout_secs`.
            "run_timeout_secs": state.cfg.run_timeout.as_secs(),
            "min_run_timeout_secs": manager::MIN_RUN_TIMEOUT_SECS,
            "max_run_timeout_secs": manager::MAX_RUN_TIMEOUT_SECS,
            "model_selection": false,
            // `SKILLS_DIR`, which applies while no admin has chosen a folder.
            "skills_dir": state.cfg.skills_dir.as_ref().map(|d| d.to_string_lossy().into_owned()),
        },
    }))
}

async fn get_settings(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(settings_json(&state).await?))
}

async fn put_settings(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<SettingsBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    // Everything is checked before anything is saved.
    if let Some(Some(side)) = body.max_image_side {
        images::check_max_side(side).map_err(AppError::BadRequest)?;
    }
    if let Some(Some(minutes)) = body.sandbox_idle_minutes {
        manager::check_idle_minutes(minutes).map_err(AppError::BadRequest)?;
    }
    if let Some(Some(secs)) = body.run_timeout_secs {
        manager::check_run_timeout_secs(secs).map_err(AppError::BadRequest)?;
    }
    let skills_dir = match &body.skills_dir {
        None => None,
        Some(None) => Some(None),
        Some(Some(path)) => {
            if !state.cfg.skills {
                return Err(AppError::BadRequest("skills are turned off on the server (SKILLS=off)".into()));
            }
            Some(Some(crate::skills::check_dir(path).map_err(AppError::BadRequest)?))
        }
    };
    let runtime = match &body.sandbox_runtime {
        None => None,
        Some(None) => Some(None),
        Some(Some(name)) => {
            let runtime = sandbox::Runtime::parse(name).ok_or_else(|| {
                AppError::BadRequest("sandbox_runtime must be \"docker\" or \"openshell\"".into())
            })?;
            sandbox::check_platform(runtime).map_err(AppError::BadRequest)?;
            if runtime == sandbox::Runtime::OpenShell && state.sandboxes.sealing() {
                return Err(AppError::BadRequest(sandbox::OPENSHELL_WITH_ENCRYPTION.into()));
            }
            // Switching to a runtime that can't start a sandbox would fail every run after it.
            if let Err(e) = state.sandboxes.check_runtime(runtime).await {
                tracing::warn!(error = %format!("{e:#}"), runtime = runtime.as_str(), "refused to switch the sandbox runtime");
                return Err(AppError::BadRequest(format!(
                    "{} can't run sandboxes here yet: {e:#}",
                    if runtime == sandbox::Runtime::OpenShell {
                        "OpenShell"
                    } else {
                        "Docker"
                    }
                )));
            }
            Some(Some(runtime))
        }
    };
    let computer_runtime = match &body.computer_runtime {
        None => None,
        Some(None) => Some(None),
        Some(Some(name)) => {
            let runtime = ComputerRuntime::parse(name).ok_or_else(|| {
                AppError::BadRequest("computer_runtime must be \"docker\" or \"native\"".into())
            })?;
            let Some(computers) = &state.computers else {
                return Err(AppError::BadRequest(
                    "the computer tool is turned off on the server (COMPUTER=off)".into(),
                ));
            };
            // Switching to a runtime that can't start would fail every computer call after it.
            if let Err(e) = computers.check(runtime).await {
                tracing::warn!(error = %format!("{e:#}"), runtime = runtime.as_str(), "refused to switch the computer runtime");
                return Err(AppError::BadRequest(match runtime {
                    ComputerRuntime::Docker => format!("the desktop in a container can't run here yet: {e:#}"),
                    ComputerRuntime::Native => format!("this computer can't be used: {e:#}"),
                }));
            }
            Some(Some(runtime))
        }
    };
    if let Some(side) = body.max_image_side {
        images::set_max_side(&state.store, side).await?;
    }
    if let Some(runtime) = computer_runtime {
        // `COMPUTER_RUNTIME` is the default, so it is saved as no setting at all.
        let runtime = runtime.filter(|r| *r != state.cfg.computer.runtime);
        computer::set_runtime(&state.store, runtime).await?;
    }
    if let Some(minutes) = body.sandbox_idle_minutes {
        manager::set_idle_minutes(&state.store, minutes).await?;
    }
    if let Some(secs) = body.run_timeout_secs {
        manager::set_run_timeout_secs(&state.store, secs).await?;
    }
    if let Some(on) = body.model_selection {
        routing::set_selection(&state.store, on.unwrap_or(false)).await?;
    }
    if let Some(dir) = skills_dir {
        crate::skills::save_dir(&state.store, dir.as_deref()).await?;
        // At once, for the next run and the next list: no restart.
        state.skills.set_dir(dir.or_else(|| state.cfg.skills_dir.clone()));
        state.skills.check();
    }
    if let Some(runtime) = runtime {
        // Docker is the default, so it is saved as no setting at all.
        let runtime = runtime.filter(|r| *r != sandbox::Runtime::Docker);
        sandbox::set_runtime(&state.store, runtime).await?;
    }
    Ok(Json(settings_json(&state).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BraveKeyBody {
    api_key: String,
}

async fn put_brave_key(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<BraveKeyBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    state.integrations.set_brave_key(&body.api_key).await?;
    Ok(Json(state.integrations.status().await?))
}

/// Every personal tool in `TOOLS_DIR`: where it comes from, what it asks for, and which of its
/// secrets are saved.
async fn get_personal_tools(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(state.integrations.personal_tools().await?))
}

/// Install a personal tool's `pip` packages into its environment (again).
async fn setup_personal_tool(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(name): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(
        Marketplace::setup(&state.integrations, state.sandboxes.as_ref(), &name).await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolSecretBody {
    value: String,
}

/// Save a secret a personal tool declares (`{"value"}`); its calls get it as an environment
/// variable.
async fn put_tool_secret(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path((name, secret)): Path<(String, String)>,
    ApiJson(body): ApiJson<ToolSecretBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    state
        .integrations
        .set_tool_secret(&name, &secret, &body.value)
        .await?;
    Ok(Json(state.integrations.personal_tools().await?))
}

async fn delete_tool_secret(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path((name, secret)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    require_admin(admin)?;
    state
        .integrations
        .remove_tool_secret(&name, &secret)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct BrowseQuery {
    #[serde(default)]
    refresh: bool,
}

/// The community registry's tools, with what is installed here.
async fn browse_marketplace(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    axum::extract::Query(q): axum::extract::Query<BrowseQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(
        state
            .marketplace
            .browse(&state.integrations, q.refresh)
            .await?,
    ))
}

/// Install or update a community tool. The body (`{"accept": {network, secrets, pip,
/// health_data}}`) must repeat the permissions the release asks for.
async fn list_mcp_servers(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(state.integrations.mcp_servers_status().await?))
}

async fn probe_mcp_server(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<ProbeServer>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(state.integrations.probe_mcp_server(body).await?))
}

async fn put_mcp_server(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<PutServer>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(state.integrations.set_mcp_server(&id, body).await?))
}

async fn delete_mcp_server(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    require_admin(admin)?;
    state.integrations.remove_mcp_server(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn refresh_mcp_server(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(state.integrations.refresh_mcp_server(&id).await?))
}

/// `POST /v1/admin/mcp/{id}/authorize`: the link that signs cedar in to a server asking for OAuth.
async fn authorize_mcp_server(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<AuthorizeBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(state.integrations.authorize_mcp_server(&id, &body.redirect_uri).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct McpCallbackBody {
    state: String,
    code: String,
    /// The authorization server's name in its answer (RFC 9207), when it gave it.
    iss: Option<String>,
}

/// `POST /v1/admin/mcp/{id}/callback`: finish that sign-in with what the browser brought back.
async fn mcp_server_callback(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<McpCallbackBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(
        state
            .integrations
            .mcp_server_callback(&id, &body.state, &body.code, body.iss.as_deref())
            .await?,
    ))
}

async fn list_mcp_tools(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(state.integrations.mcp_tools_status(&id).await?))
}

async fn review_mcp_tool(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Extension(owner): Extension<Owner>,
    Path((id, remote)): Path<(String, String)>,
    ApiJson(body): ApiJson<ReviewTool>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(state.integrations.review_mcp_tool(&id, &remote, body, &owner.0).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApproveTools {
    tools: Vec<ApproveTool>,
}

async fn approve_mcp_tools(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<ApproveTools>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(state.integrations.approve_mcp_tools(&id, &body.tools, &owner.0).await?))
}

async fn list_mcp_reviews(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(state.integrations.mcp_reviews_status(&id).await?))
}

async fn install_tool(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(name): Path<String>,
    ApiJson(body): ApiJson<InstallRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(
        state
            .marketplace
            .install(&state.integrations, state.sandboxes.as_ref(), &name, body)
            .await?,
    ))
}

async fn uninstall_tool(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(name): Path<String>,
) -> Result<StatusCode, AppError> {
    require_admin(admin)?;
    state
        .marketplace
        .uninstall(&state.integrations, state.sandboxes.as_ref(), &name)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_brave_key(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<StatusCode, AppError> {
    require_admin(admin)?;
    state.integrations.remove_brave_key().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchEngineBody {
    engine: EngineId,
}

/// Choose the engine `web_search` uses (`{"engine": "searxng"}`, `"linkup"` or `"brave"`).
async fn put_search_engine(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<SearchEngineBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    state.integrations.set_search_engine(body.engine).await?;
    Ok(Json(state.integrations.status().await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearxngBody {
    url: String,
}

/// Save the address of a SearXNG instance (`{"url"}`) once one search works.
async fn put_searxng_url(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<SearxngBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    state.integrations.set_searxng_url(&body.url).await?;
    Ok(Json(state.integrations.status().await?))
}

async fn delete_searxng_url(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<StatusCode, AppError> {
    require_admin(admin)?;
    state.integrations.remove_searxng_url().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Save a Linkup key (`{"api_key"}`, the same body as the Brave key's) once one search works.
async fn put_linkup_key(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<BraveKeyBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    state.integrations.set_linkup_key(&body.api_key).await?;
    Ok(Json(state.integrations.status().await?))
}

async fn delete_linkup_key(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<StatusCode, AppError> {
    require_admin(admin)?;
    state.integrations.remove_linkup_key().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Save a Best Buy key (`{"api_key"}`, the same body as the Brave key's) once one search works.
async fn put_bestbuy_key(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<BraveKeyBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    state.integrations.set_bestbuy_key(&body.api_key).await?;
    Ok(Json(state.integrations.status().await?))
}

async fn delete_bestbuy_key(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<StatusCode, AppError> {
    require_admin(admin)?;
    state.integrations.remove_bestbuy_key().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Save a SerpApi key (`{"api_key"}`, the same body as the Brave key's) once SerpApi knows it.
async fn put_serpapi_key(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<BraveKeyBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    state.integrations.set_serpapi_key(&body.api_key).await?;
    Ok(Json(state.integrations.status().await?))
}

async fn delete_serpapi_key(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<StatusCode, AppError> {
    require_admin(admin)?;
    state.integrations.remove_serpapi_key().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Save a Slack bot token (`{"api_key"}`, the same body as the Brave key's) once Slack knows it.
async fn put_slack_token(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<BraveKeyBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    state.integrations.set_slack_token(&body.api_key).await?;
    Ok(Json(state.integrations.status().await?))
}

async fn delete_slack_token(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<StatusCode, AppError> {
    require_admin(admin)?;
    state.integrations.remove_slack_token().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_models(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(state.integrations.models_status().await?))
}

async fn list_server_models(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(query): ApiJson<ServerModelsQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(state.integrations.server_models(query).await?))
}

async fn put_model(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<String>,
    ApiJson(spec): ApiJson<ModelSpec>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(state.integrations.set_model(&id, spec).await?))
}

async fn get_model_stats(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(state.integrations.model_stats(&id).await?))
}

async fn delete_model(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    require_admin(admin)?;
    state.integrations.remove_model(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OAuthClientBody {
    client_id: String,
    client_secret: String,
}

async fn put_google_client(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<OAuthClientBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    state
        .integrations
        .set_google_client(&body.client_id, &body.client_secret)
        .await?;
    Ok(Json(state.integrations.status().await?))
}

async fn delete_google_client(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<StatusCode, AppError> {
    require_admin(admin)?;
    state.integrations.remove_google_client().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthorizeBody {
    redirect_uri: String,
}

async fn authorize_google(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<AuthorizeBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    let url = state.integrations.google_authorize(&body.redirect_uri, None)?;
    Ok(Json(json!({ "url": url })))
}

/// `GET /v1/google`: the caller's own Google account, the one their runs act for.
async fn get_own_google(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<Json<serde_json::Value>, AppError> {
    Ok(Json(state.integrations.google_status_for(&owner.0).await?))
}

/// Only a user a service key acts for has an account of their own; a key's runs use the
/// server's, which the admin routes manage.
fn own_account(owner: &Owner) -> Result<&str, AppError> {
    if Owner::is_user(&owner.0) {
        Ok(&owner.0)
    } else {
        Err(AppError::Conflict(
            "this key's runs use the server's Google account; an admin connects it (/v1/admin/integrations/google)".into(),
        ))
    }
}

/// `POST /v1/google/authorize`: start connecting the user's own Google account.
async fn authorize_own_google(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    ApiJson(body): ApiJson<AuthorizeBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    let user = own_account(&owner)?;
    let url = state
        .integrations
        .google_authorize(&body.redirect_uri, Some(user))?;
    Ok(Json(json!({ "url": url })))
}

/// `POST /v1/google/callback`: finish a sign-in with what Google sent back. The `state` names
/// whose account it is, so the service in front can carry it back without knowing who that is
/// (the browser comes back from Google without the user's token). The server's account still
/// takes an admin key.
async fn own_google_callback(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<CallbackBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    Ok(Json(
        state
            .integrations
            .google_callback(&body.state, &body.code, admin.0)
            .await?,
    ))
}

/// `DELETE /v1/google`: disconnect the user's own Google account.
async fn delete_own_google(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<StatusCode, AppError> {
    state.integrations.remove_google_for(own_account(&owner)?).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/google/accounts/authorize`: start connecting another Google account of the user's
/// own, through the server's client or one of its own. It ends at the same callback.
async fn authorize_more_google(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    ApiJson(body): ApiJson<AddGoogleAccount>,
) -> Result<Json<serde_json::Value>, AppError> {
    let url = state.integrations.google_authorize_more(body, Some(own_account(&owner)?)).await?;
    Ok(Json(json!({ "url": url })))
}

async fn delete_more_google(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    state.integrations.remove_more_google(&id, Some(own_account(&owner)?)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The same for the server's, which its keys' runs use.
async fn authorize_server_google(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<AddGoogleAccount>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    let url = state.integrations.google_authorize_more(body, None).await?;
    Ok(Json(json!({ "url": url })))
}

async fn delete_server_google(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    require_admin(admin)?;
    state.integrations.remove_more_google(&id, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallbackBody {
    state: String,
    code: String,
}

/// `GET /v1/slack`: the caller's own Slack account, the one their runs act for.
async fn get_own_slack(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<Json<serde_json::Value>, AppError> {
    Ok(Json(state.integrations.slack_status_for(&owner.0).await?))
}

/// `POST /v1/slack/authorize`: start connecting the caller's own Slack account.
async fn authorize_own_slack(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    ApiJson(body): ApiJson<AuthorizeBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    let url = state.integrations.slack_authorize(&owner.0, &body.redirect_uri).await?;
    Ok(Json(json!({ "url": url })))
}

/// `POST /v1/slack/callback`: finish a sign-in with what Slack sent back. As for Google, the
/// `state` names whose account it is.
async fn own_slack_callback(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<CallbackBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    Ok(Json(state.integrations.slack_callback(&body.state, &body.code).await?))
}

/// `DELETE /v1/slack`: disconnect the caller's own Slack account.
async fn delete_own_slack(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<StatusCode, AppError> {
    state.integrations.remove_slack_for(&owner.0).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn put_slack_client(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<OAuthClientBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    state.integrations.set_slack_client(&body.client_id, &body.client_secret).await?;
    Ok(Json(state.integrations.status().await?))
}

async fn delete_slack_client(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<StatusCode, AppError> {
    require_admin(admin)?;
    state.integrations.remove_slack_client().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn google_callback(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<CallbackBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    require_admin(admin)?;
    Ok(Json(
        state
            .integrations
            .google_callback(&body.state, &body.code, true)
            .await?,
    ))
}

async fn delete_google(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<StatusCode, AppError> {
    require_admin(admin)?;
    state.integrations.remove_google().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct ListParams {
    status: Option<String>,
    limit: Option<u32>,
    before: Option<String>,
}

#[derive(Serialize)]
struct RunList {
    runs: Vec<Run>,
    /// Pass as `before` to fetch the next (older) page; absent on the last page.
    next_before: Option<Uuid>,
}

async fn list_runs(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    ApiQuery(params): ApiQuery<ListParams>,
) -> Result<Json<RunList>, AppError> {
    let status = params
        .status
        .as_deref()
        .map(|s| {
            RunStatus::parse(s).ok_or_else(|| AppError::BadRequest(format!("unknown status {s:?}")))
        })
        .transpose()?;
    let before = params
        .before
        .as_deref()
        .map(|b| {
            Uuid::parse_str(b).map_err(|_| AppError::BadRequest("before must be a run id".into()))
        })
        .transpose()?;
    let limit = params.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE);

    let runs = state
        .store
        .list_runs(&owner.0, status, before, limit)
        .await?;
    let next_before = (runs.len() as u32 == limit)
        .then(|| runs.last().map(|r| r.id))
        .flatten();
    Ok(Json(RunList { runs, next_before }))
}

async fn get_run(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    let run = owned_run(&state, &owner, &id).await?;
    let mut body = serde_json::to_value(&run).map_err(anyhow::Error::from)?;
    // Asked after the run was read: a completed one was marked before its status changed.
    body["noting"] = json!(state.manager.is_noting(run.id));
    Ok(Json(body))
}

async fn get_messages(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    let run = owned_run(&state, &owner, &id).await?;
    let messages: Vec<StoredMessage> = state.store.list_messages(run.id).await?;
    Ok(Json(json!({ "messages": messages })))
}

async fn get_trace(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    let run = owned_run(&state, &owner, &id).await?;
    if run.private {
        return Err(AppError::NotFound("a private run keeps no trace"));
    }
    Ok(Json(crate::trace::build(&state.store, &run).await?))
}

async fn cancel_run(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<Run>), AppError> {
    let run = owned_run(&state, &owner, &id).await?;
    if run.status.is_terminal() {
        return Err(AppError::Conflict(format!(
            "run already {}",
            run.status.as_str()
        )));
    }
    if !state.manager.cancel(run.id) {
        return Err(AppError::Conflict("run is not active".into()));
    }
    // Cancellation is asynchronous; follow the event stream or poll the run for the final state.
    Ok((StatusCode::ACCEPTED, Json(run)))
}

/// Agree to the plan an interactive run is waiting on: the steps it proposed, or edited ones.
async fn answer_plan(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<serde_json::Value>,
) -> Result<(StatusCode, Json<serde_json::Value>), AppError> {
    let run = owned_run(&state, &owner, &id).await?;
    let steps = crate::plan::parse_answer(&body).map_err(AppError::BadRequest)?;
    let answer = json!({ "steps": steps });
    if !state.manager.answer(run.id, "plan", answer.clone()) {
        return Err(AppError::Conflict("the run is not waiting for its plan to be agreed".into()));
    }
    Ok((StatusCode::ACCEPTED, Json(answer)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalDecision {
    decision: String,
}

/// Answer an `approval.required` event: `allow`, `allow_always` (and remember its scope for
/// this API key), or `deny`.
async fn decide_approval(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path((id, approval_id)): Path<(String, String)>,
    ApiJson(body): ApiJson<ApprovalDecision>,
) -> Result<(StatusCode, Json<serde_json::Value>), AppError> {
    let run = owned_run(&state, &owner, &id).await?;
    if !matches!(body.decision.as_str(), "allow" | "allow_always" | "deny") {
        return Err(AppError::BadRequest(
            "decision must be allow, allow_always or deny".into(),
        ));
    }
    let answer = json!({ "decision": body.decision });
    if !state
        .manager
        .answer(run.id, &format!("approval:{approval_id}"), answer.clone())
    {
        return Err(AppError::Conflict("the run is not waiting for that approval".into()));
    }
    Ok((StatusCode::ACCEPTED, Json(answer)))
}

/// Whether a run can show its user how on the computer cedar runs on (`guide`).
fn guide_supported(state: &AppState) -> bool {
    state.computers.as_ref().is_some_and(|c| c.native_supported())
}

/// The longest note a user may send with "I'm stuck".
const MAX_GUIDE_NOTE_CHARS: usize = 300;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GuideAnswer {
    answer: String,
    note: Option<String>,
}

/// Answer a `guide.step` event: `done` (the user did the step) or `stuck` (they couldn't, with a
/// `note` saying why if they wrote one).
async fn answer_guide_step(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path((id, step_id)): Path<(String, String)>,
    ApiJson(body): ApiJson<GuideAnswer>,
) -> Result<(StatusCode, Json<serde_json::Value>), AppError> {
    let run = owned_run(&state, &owner, &id).await?;
    if !matches!(body.answer.as_str(), "done" | "stuck") {
        return Err(AppError::BadRequest("answer must be done or stuck".into()));
    }
    let note: Option<String> = body
        .note
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty() && body.answer == "stuck")
        .map(|n| n.chars().take(MAX_GUIDE_NOTE_CHARS).collect());
    let answer = json!({ "answer": body.answer, "note": note });
    if !state.manager.answer(run.id, &format!("guide:{step_id}"), answer.clone()) {
        return Err(AppError::Conflict("the run is not waiting for that step".into()));
    }
    Ok((StatusCode::ACCEPTED, Json(answer)))
}

// -- the outbox -----------------------------------------------------------------------------

/// At most this many held calls in one listing.
const MAX_HELD_LISTED: u32 = 200;
/// The largest input an edited held call may be sent with.
const MAX_HELD_INPUT_BYTES: usize = 256 * 1024;

#[derive(Deserialize, Default)]
struct HeldQuery {
    /// `pending`, `sent`, `failed`, `discarded` or `sending`; absent for all.
    status: Option<String>,
    run_id: Option<Uuid>,
}

/// `GET /v1/held`: the calls waiting in the caller's outbox (or, by `status`, what became of
/// earlier ones), newest first.
async fn list_held(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    ApiQuery(q): ApiQuery<HeldQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let status = q.status.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(s) = status {
        if !matches!(s, "pending" | "sending" | "sent" | "failed" | "unknown" | "discarded") {
            return Err(AppError::BadRequest(
                "status must be pending, sending, sent, failed, unknown or discarded".into(),
            ));
        }
    }
    let held = state.store.list_held(&owner.0, status, q.run_id, MAX_HELD_LISTED).await?;
    Ok(Json(json!({ "held": held })))
}

fn held_id(raw: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(raw).map_err(|_| AppError::NotFound("no such held call"))
}

async fn get_held(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
) -> Result<Json<HeldCall>, AppError> {
    let held = state.store.get_held(&owner.0, held_id(&id)?).await?;
    Ok(Json(held.ok_or(AppError::NotFound("no such held call"))?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HeldDecision {
    /// `approve` or `discard`.
    decision: String,
    /// For `approve`: the input to make the call with instead of the one the model wrote.
    input: Option<serde_json::Value>,
    /// For `approve` of a call whose outcome is `unknown`: send it again anyway.
    #[serde(default)]
    force: bool,
}

/// `POST /v1/held/{id}`: decide about a held call. `approve` makes the call now, exactly as it
/// was written or with the `input` given instead, and answers with what became of it (`sent`,
/// or `failed` with the tool's error, which can be approved again); `discard` drops it. No
/// model is involved either way. `409` for a call that was already sent or discarded, or is
/// being sent right now.
async fn decide_held(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<HeldDecision>,
) -> Result<Json<HeldCall>, AppError> {
    let id = held_id(&id)?;
    let held = state
        .store
        .get_held(&owner.0, id)
        .await?
        .ok_or(AppError::NotFound("no such held call"))?;
    let settled = || AppError::Conflict(format!("this call is already {}", held.status));
    match body.decision.as_str() {
        "discard" => {
            if body.input.is_some() {
                return Err(AppError::BadRequest("input goes with approve, not discard".into()));
            }
            if !state.store.discard_held(&owner.0, id).await? {
                return Err(settled());
            }
        }
        "approve" => {
            let edited = body.input.as_ref().is_some_and(|input| *input != held.input);
            let input = body.input.unwrap_or_else(|| held.input.clone());
            if !input.is_object() {
                return Err(AppError::BadRequest("input must be an object".into()));
            }
            if input.to_string().len() > MAX_HELD_INPUT_BYTES {
                return Err(AppError::BadRequest(format!(
                    "input is larger than {} KiB",
                    MAX_HELD_INPUT_BYTES / 1024
                )));
            }
            // The owner's tools as they are now: an account disconnected since can't send.
            let tools = state.integrations.tools_ready(&owner.0).await;
            if held.status == "unknown" && !body.force {
                return Err(AppError::Conflict(crate::mcp::MSG_HELD_UNKNOWN.into()));
            }
            let Some(tool) = tools.get(&held.tool).filter(|t| t.holdable()) else {
                return Err(AppError::Conflict(format!(
                    "{} is not available any more (is the account still connected?); the call stays in the outbox",
                    held.tool
                )));
            };
            // I8: the call goes to the server and the definition it was held for, or not at all.
            if let Some(server) = &held.server {
                let same = tool
                    .mcp()
                    .is_some_and(|o| &o.server_id == server && Some(&o.sha) == held.definition_sha.as_ref());
                if !same {
                    return Err(AppError::Conflict(format!(
                        "{} changed since this call was held (its server or its definition); the call stays in the outbox",
                        held.tool
                    )));
                }
            }
            if !state.store.claim_held(&owner.0, id).await? {
                return Err(settled());
            }
            let started = chrono::Utc::now();
            let clock = std::time::Instant::now();
            let result = polls::call_without_run(&state.cfg, tool, &input).await;
            let error = result.as_ref().err().map(|e| format!("{e:#}"));
            let lost = result.as_ref().err().is_some_and(|e| {
                e.chain().any(|c| matches!(c.downcast_ref::<crate::mcp::McpError>(), Some(crate::mcp::McpError::Lost(_))))
            });
            tracing::info!(owner = %owner.0, tool = %held.tool, held = %id, edited,
                failed = error.is_some(), "held call approved and made");
            if let Err(e) = state
                .store
                .record_tool_call(&owner.0, &held.tool, started, clock.elapsed(), error.as_deref(), polls::KEEP_CALLS)
                .await
            {
                tracing::warn!(error = %format!("{e:#}"), "could not record a tool call");
            }
            let (status, output) = match (result, error) {
                (Ok(output), _) => ("sent", output),
                (Err(_), error) if lost => ("unknown", error.unwrap_or_default()),
                (Err(_), error) => ("failed", error.unwrap_or_default()),
            };
            state.store.settle_held(id, status, &input, edited, &output).await?;
        }
        _ => return Err(AppError::BadRequest("decision must be approve or discard".into())),
    }
    let held = state.store.get_held(&owner.0, id).await?;
    Ok(Json(held.ok_or(AppError::NotFound("no such held call"))?))
}

async fn delete_run(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let run = owned_run(&state, &owner, &id).await?;
    if !state.store.delete_finished_run(run.id).await? {
        return Err(AppError::Conflict(
            "run is still active; cancel it first".into(),
        ));
    }
    // The workspace goes with the last run that uses it.
    if state
        .store
        .release_workspace_if_unused(run.workspace_id)
        .await?
    {
        state.manager.remove_workspace(run.workspace_id).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct EventsParams {
    after: Option<i64>,
    /// `all`, from a service key: the finished runs of every user it may act for, and its own.
    users: Option<String>,
}

async fn stream_events(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
    ApiQuery(params): ApiQuery<EventsParams>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<axum::response::sse::Event, Infallible>>>, AppError> {
    let run = owned_run(&state, &owner, &id).await?;
    // EventSource reconnects send the last seen id in this header.
    let after = params
        .after
        .or_else(|| {
            headers
                .get("last-event-id")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse().ok())
        })
        .unwrap_or(0)
        .max(0);
    Ok(sse::event_stream(
        state.store.clone(),
        state.hub.clone(),
        run.id,
        after,
    ))
}

/// `GET /v1/events`: the key's finished runs as Server-Sent Events, from after `after` (or the
/// `Last-Event-ID` header) onwards, live. See [`sse::notification_stream`]. With `?users=all`, a
/// service key gets its users' as well, in one stream.
async fn stream_notifications(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Extension(service): Extension<crate::auth::Service>,
    ApiQuery(params): ApiQuery<EventsParams>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<axum::response::sse::Event, Infallible>>>, AppError> {
    let users = match params.users.as_deref() {
        None => false,
        Some("all") if service.0 => true,
        Some("all") => {
            return Err(AppError::Forbidden(
                "this API key may not follow users' runs (see CEDAR_SERVICE_KEYS)",
            ))
        }
        Some(_) => return Err(AppError::BadRequest("users must be \"all\"".into())),
    };
    let after = params
        .after
        .or_else(|| {
            headers
                .get("last-event-id")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse().ok())
        })
        .unwrap_or(0)
        .max(0);
    Ok(sse::notification_stream(
        state.store.clone(),
        state.hub.clone(),
        owner.0,
        users,
        after,
        state.manager.stopping(),
    ))
}

// -- compaction -----------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompactRequest {
    /// A finished run of the caller's: its stored conversation is compacted.
    run_id: Option<Uuid>,
    /// A plain-text transcript to compact instead (for conversations cedar no longer has).
    transcript: Option<String>,
    model: Option<String>,
}

#[derive(Serialize)]
struct CompactResponse {
    prompt: String,
    model: String,
    model_id: String,
    usage: crate::models::Usage,
}

/// One tool-free model call that turns a conversation into a single self-contained prompt.
async fn compact_conversation(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    ApiJson(req): ApiJson<CompactRequest>,
) -> Result<Json<CompactResponse>, AppError> {
    let (messages, run) = match (req.run_id, req.transcript) {
        (Some(id), None) => {
            let run = owned_run(&state, &owner, &id.to_string()).await?;
            if !run.status.is_terminal() {
                return Err(AppError::Conflict("the run has not finished yet".into()));
            }
            let stored = state.store.list_messages(run.id).await?;
            if stored.is_empty() {
                return Err(AppError::Conflict("the run has no conversation yet".into()));
            }
            (compact::messages_for_run(stored), Some(run))
        }
        (None, Some(transcript)) => {
            if transcript.trim().is_empty() {
                return Err(AppError::BadRequest("transcript must not be empty".into()));
            }
            if transcript.len() > MAX_PROMPT_BYTES {
                return Err(AppError::BadRequest(format!(
                    "transcript is longer than {MAX_PROMPT_BYTES} bytes"
                )));
            }
            (compact::messages_for_transcript(&transcript), None)
        }
        _ => {
            return Err(AppError::BadRequest(
                "give exactly one of run_id and transcript".into(),
            ))
        }
    };
    // Compaction takes no reasoning level: one plain call is enough. Reviewing a whole
    // conversation is for the biggest model when cedar chooses (see `routing`).
    let model = if leaves_model_to_cedar(&state, req.model.as_deref(), None).await? {
        routed_model(&state.integrations.models(), false, true)
    } else {
        resolve_model(
            &state.integrations.models(),
            req.model.as_deref(),
            Some(""),
            run.as_ref(),
        )
    }
    .map(|m| ResolvedModel {
        reasoning: None,
        ..m
    })?;
    let llm = state.llm.client_for(&model.id).ok_or_else(|| {
        AppError::Conflict(format!("model {:?} is no longer registered", model.id))
    })?;
    let done = compact::compact(llm.as_ref(), &model.name, model.max_tokens, &messages)
        .await
        .map_err(|e| AppError::BadGateway(format!("could not compact the conversation: {e:#}")))?;
    Ok(Json(CompactResponse {
        prompt: done.prompt,
        model: model.name,
        model_id: model.id,
        usage: done.usage,
    }))
}

// -- workspace files ------------------------------------------------------------------------

#[derive(Serialize)]
struct FileList {
    workspace_id: Uuid,
    #[serde(flatten)]
    listing: WorkspaceListing,
}

/// The caller's run, if its workspace files still exist. Expired workspaces look like missing ones.
async fn owned_live_workspace(
    state: &AppState,
    owner: &Owner,
    raw_id: &str,
) -> Result<Uuid, AppError> {
    let run = owned_run(state, owner, raw_id).await?;
    if !state.store.workspace_is_live(run.workspace_id).await? {
        return Err(AppError::NotFound("the run's workspace no longer exists"));
    }
    Ok(run.workspace_id)
}

/// A missing volume is a 404 (it can expire between the database check and the docker call);
/// anything else is an internal error, logged with its detail.
fn workspace_error(e: anyhow::Error) -> AppError {
    if e.downcast_ref::<WorkspaceMissing>().is_some() {
        AppError::NotFound("the run's workspace no longer exists")
    } else {
        AppError::Internal(e)
    }
}

async fn list_files(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<String>,
) -> Result<Json<FileList>, AppError> {
    let workspace_id = owned_live_workspace(&state, &owner, &id).await?;
    let listing = state
        .sandboxes
        .list_workspace_files(workspace_id)
        .await
        .map_err(workspace_error)?;
    Ok(Json(FileList {
        workspace_id,
        listing,
    }))
}

async fn download_file(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path((id, path)): Path<(String, String)>,
) -> Result<Response, AppError> {
    check_workspace_path(&path).map_err(|e| AppError::BadRequest(e.to_string()))?;
    let workspace_id = owned_live_workspace(&state, &owner, &id).await?;
    let file = state
        .sandboxes
        .read_workspace_file(workspace_id, &path, MAX_DOWNLOAD_BYTES)
        .await
        .map_err(workspace_error)?
        .ok_or(AppError::NotFound("no such file in the workspace"))?;
    if file.truncated {
        return Err(AppError::BadRequest(format!(
            "{path} is larger than the {MAX_DOWNLOAD_BYTES} byte download limit"
        )));
    }
    let name = path.rsplit('/').next().unwrap_or(&path);
    let mime = mime_guess::from_path(name)
        .first_raw()
        .unwrap_or("application/octet-stream");
    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(mime)),
            (header::CONTENT_DISPOSITION, attachment(name)),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        file.bytes,
    )
        .into_response())
}

/// `attachment; filename="<ascii>"; filename*=UTF-8''<percent-encoded>` for a file name.
fn attachment(name: &str) -> HeaderValue {
    let ascii: String = name
        .chars()
        .map(|c| match c {
            '"' | '\\' => '_',
            c if c.is_ascii_graphic() || c == ' ' => c,
            _ => '_',
        })
        .collect();
    let mut encoded = String::new();
    for b in name.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(b as char)
            }
            _ => encoded.push_str(&format!("%{b:02X}")),
        }
    }
    HeaderValue::from_str(&format!(
        "attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}"
    ))
    .expect("ascii header value")
}

// -- health ---------------------------------------------------------------------------------

async fn healthz() -> &'static str {
    "ok"
}

/// Ready when the database answers and the sandbox runtime (and, if they are on, the browser and
/// computer images) are usable. Details go to the log, not to this unauthenticated endpoint.
async fn readyz(State(state): State<AppState>) -> (StatusCode, Json<serde_json::Value>) {
    let mut checks = vec![
        ("database", state.store.ping().await),
        ("sandbox", state.sandboxes.health().await),
    ];
    if let Some(browsers) = &state.browsers {
        checks.push(("browser", browsers.health().await));
    }
    if let Some(computers) = &state.computers {
        checks.push(("computer", computers.health().await));
    }
    for (name, result) in &checks {
        if let Err(e) = result {
            tracing::warn!(check = name, error = %format!("{e:#}"), "readiness check failed");
        }
    }
    let ready = checks.iter().all(|(_, r)| r.is_ok());
    let summary: serde_json::Map<String, serde_json::Value> = checks
        .iter()
        .map(|(name, r)| {
            (
                name.to_string(),
                json!(if r.is_ok() { "ok" } else { "failed" }),
            )
        })
        .collect();
    // Informational: a server with no model registered is up, but runs are refused until an
    // admin adds one.
    let models = state.integrations.models().len();
    (
        if ready {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        Json(json!({
            "status": if ready { "ok" } else { "unavailable" },
            "checks": summary,
            "models": models,
        })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn att(name: &str, media_type: &str, data: &str) -> Attachment {
        Attachment {
            name: name.into(),
            media_type: media_type.into(),
            data: data.into(),
        }
    }

    #[test]
    fn attachments_are_validated() {
        let ok = att("a.png", "image/png", "iVBORw0KGgo=");
        assert!(validate_attachments(&[], false).is_ok());
        assert!(
            validate_attachments(&[ok.clone(), att("b.pdf", "application/pdf", "JVBERi0=")], false)
                .is_ok()
        );

        let message = |atts: &[Attachment]| match validate_attachments(atts, false) {
            Err(AppError::BadRequest(m)) => m,
            other => panic!("expected a bad request, got {other:?}"),
        };
        assert!(message(&vec![ok.clone(); MAX_ATTACHMENTS + 1]).contains("at most"));
        assert!(message(&[att(" ", "image/png", "aGk=")]).contains("name must not be empty"));
        assert!(message(&[att("a\nb", "image/png", "aGk=")]).contains("name is malformed"));
        assert!(message(&[att("a.txt", "text/plain", "aGk=")]).contains("not supported"));
        assert!(message(&[att("a.png", "image/png", "")]).contains("data is empty"));
        // A recording is taken only while the agent can write it down.
        let memo = att("memo.m4a", "audio/mp4", "AAAA");
        assert!(message(std::slice::from_ref(&memo)).contains("once speech to text is turned on"));
        assert!(validate_attachments(&[memo], true).is_ok());
        assert!(!attachment_types(false).contains(&"audio/mpeg") && attachment_types(true).contains(&"audio/mpeg"));
        assert!(validate_attachments(&[att("clip.mov", "video/quicktime", "AAAA")], true).is_err());
        assert!(message(&[att("a.png", "image/png", "not base64!")]).contains("not valid base64"));
        let huge = "A".repeat(base64::encoded_len(MAX_ATTACHMENT_BYTES + 3, true).unwrap());
        assert!(message(&[att("a.png", "image/png", &huge)]).contains("larger than"));
    }
}
