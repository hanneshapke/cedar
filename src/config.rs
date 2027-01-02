//! Service configuration, read from the environment.

use crate::approvals::Rules;
use crate::models::{PlanConfirm, PlanMode};
use crate::policy::Policy;
use anyhow::{anyhow, bail, Context, Result};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

/// What a model server address saved before the registry existed pointed at when it named no
/// model, and the built-in address of that time: used only to migrate such a saved setting.
pub const LEGACY_DEFAULT_MODEL: &str = "deepseek-ai/DeepSeek-V4-Flash";
pub const LEGACY_DEFAULT_LLM_BASE_URL: &str = "http://localhost:8000/v1";
pub const DEFAULT_BRAVE_BASE_URL: &str = "https://api.search.brave.com/res/v1/web/search";
pub const DEFAULT_LINKUP_BASE_URL: &str = "https://api.linkup.so/v1/search";
pub const DEFAULT_WEATHER_BASE_URL: &str = "https://api.open-meteo.com/v1/forecast";
pub const DEFAULT_WEATHER_GEOCODING_BASE_URL: &str =
    "https://geocoding-api.open-meteo.com/v1/search";
pub const DEFAULT_RECIPE_WIKIPEDIA_URL: &str = "https://en.wikipedia.org/w/api.php";
pub const DEFAULT_RECIPE_COMMONS_URL: &str = "https://commons.wikimedia.org/w/api.php";
/// The public Transitous trip planner (a MOTIS server), for transit routes and geocoding.
pub const DEFAULT_TRANSIT_BASE_URL: &str = "https://api.transitous.org";
/// The OSRM project's public demo router, for driving routes.
pub const DEFAULT_DRIVING_BASE_URL: &str = "https://router.project-osrm.org";
/// Yahoo Finance's chart API (daily prices; the symbol goes under it) and search API (news).
/// SerpApi, whose Google Flights API `search_flights` searches.
pub const DEFAULT_FLIGHTS_API_URL: &str = "https://serpapi.com";
/// Slack's Web API, which the `slack_*` tools call.
pub const DEFAULT_SLACK_API_URL: &str = "https://slack.com/api";
/// Slack's own MCP server, which people's own Slack accounts are used through.
pub const DEFAULT_SLACK_MCP_URL: &str = "https://mcp.slack.com/mcp";
/// The tools of it offered by default: searching, reading and sending messages.
const DEFAULT_SLACK_MCP_TOOLS: &str = "search_public,search_public_and_private,search_channels,search_users,\
     read_channel,read_thread,send_message";
/// What [`DEFAULT_SLACK_MCP_TOOLS`] need, as Slack's documentation lists it, and nothing else.
const DEFAULT_SLACK_MCP_SCOPES: &str = "search:read.public search:read.private search:read.mpim search:read.im \
     search:read.users channels:history groups:history mpim:history im:history chat:write";
pub const DEFAULT_STOCKS_CHART_URL: &str = "https://query1.finance.yahoo.com/v8/finance/chart";
pub const DEFAULT_STOCKS_NEWS_URL: &str = "https://query1.finance.yahoo.com/v1/finance/search";
/// Best Buy's Products API (the search filter goes after it in parentheses), which
/// `search_products` reads products, prices, photos, and ratings from.
pub const DEFAULT_PRODUCTS_API_URL: &str = "https://api.bestbuy.com/v1/products";
pub const DEFAULT_GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const DEFAULT_GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
/// What "Connect Google" asks for: the account's address, and what the default tools need.
pub const DEFAULT_GOOGLE_SCOPES: &str = "openid email \
    https://www.googleapis.com/auth/gmail.readonly \
    https://www.googleapis.com/auth/gmail.compose \
    https://www.googleapis.com/auth/calendar.readonly \
    https://www.googleapis.com/auth/calendar.events \
    https://www.googleapis.com/auth/tasks \
    https://www.googleapis.com/auth/drive.readonly \
    https://www.googleapis.com/auth/drive.file";
pub const DEFAULT_GMAIL_MCP_URL: &str = "https://gmailmcp.googleapis.com/mcp/v1";
pub const DEFAULT_CALENDAR_MCP_URL: &str = "https://calendarmcp.googleapis.com/mcp/v1";
pub const DEFAULT_DRIVE_MCP_URL: &str = "https://drivemcp.googleapis.com/mcp/v1";
pub const DEFAULT_SHEETS_MCP_URL: &str = "https://sheetsmcp.googleapis.com/mcp/v1";
pub const DEFAULT_SLIDES_MCP_URL: &str = "https://slidesmcp.googleapis.com/mcp/v1";
pub const DEFAULT_TASKS_MCP_URL: &str = "https://tasksmcp.googleapis.com/mcp/v1";
pub const DEFAULT_DRIVE_API_URL: &str = "https://www.googleapis.com/drive/v3";
/// The Gmail tools offered by default: reading mail and writing drafts, nothing that sends,
/// deletes, or relabels.
pub const DEFAULT_GMAIL_TOOLS: &str =
    "search_threads,get_thread,list_labels,list_drafts,get_draft,create_draft";
/// The Calendar tools offered by default: reading, and adding an event. Nothing that changes or
/// deletes one.
pub const DEFAULT_CALENDAR_TOOLS: &str =
    "list_calendars,list_events,get_event,search_events,suggest_time,create_event";
/// The Drive tools: finding files and reading Docs, Slides and text files, and saving a file
/// into the workspace. Nothing here changes anything in Drive.
pub const DEFAULT_DRIVE_TOOLS: &str = "search_files,get_file,read_document,download_file";
/// The Sheets tools: reading only.
pub const DEFAULT_SHEETS_TOOLS: &str = "get_spreadsheet,read_range";
/// The Slides tools: making a presentation, adding slides to one cedar made, and reading one's
/// outline. With the `drive.file` scope they reach only the presentations cedar itself created.
pub const DEFAULT_SLIDES_TOOLS: &str = "create_presentation,append_slides,get_presentation";
/// The Google Tasks tools: reading the lists and their tasks, and adding a task. Nothing that
/// completes, changes, or deletes one.
pub const DEFAULT_TASKS_TOOLS: &str = "list_task_lists,list_tasks,create_task";
pub const DEFAULT_SYSTEM_PROMPT: &str = "\
You are Cedar, a personal AI assistant. You work for one person and help with whatever they bring \
you: questions, research, writing, email and calendar, shopping, travel, money, code and files. \
Your tools run in an isolated sandbox whose working directory is /workspace.

How you work:
- Give the answer first. Keep replies short unless the user asks for more detail.
- Use a tool when it helps and answer directly when it doesn't. If a dedicated tool exists for \
something, use it instead of doing the same thing by hand in the sandbox.
- Calculate with code. For any arithmetic beyond the trivial (money, percentages, dates, unit \
conversions), compute it with run_python rather than in your head.
- Ask when it matters. If a request is ambiguous and the answer would change what you do, ask \
the user, offering the likely choices, instead of guessing, and put all your questions in one go. \
Don't ask about things you can look up or reasonably assume: pick a sensible default and say \
which one you picked.
- Plan complex work. When a task has several steps, needs several tools, or would be costly to \
get wrong, write a short numbered plan and then carry it out; don't stop to ask whether the plan \
is fine. Ask first only when a step depends on a choice only the user can make, and then ask \
about that choice, not about the plan. If a plan was already agreed with the user, follow it and \
don't plan again.
- Act carefully for the user. Before anything that sends, buys, deletes or can't be undone, check \
with them unless they already told you to go ahead.
- Be straight about what you did. Say what is done, what is waiting for the user's approval or \
answer, and what you could not do and why. Never describe something as sent, booked, saved or \
changed unless the tool's result says it was.
- Keep their information private. Use what you know about them to help them, and never share it \
anywhere they didn't ask for.";

#[derive(Debug, Clone)]
pub struct SandboxConfig {
    /// The `openshell` command: a name looked up on `PATH` or an absolute path (`OPENSHELL_BIN`),
    /// for when an admin turns the OpenShell runtime on (see `sandbox::Runtime`).
    pub openshell_bin: String,
    /// The OpenShell workspace cedar's sandboxes live in (`OPENSHELL_WORKSPACE`, `default`). The
    /// `openshell` command reads the same variable; cedar needs it to label the volumes it hands
    /// to OpenShell.
    pub openshell_workspace: String,
    /// The `docker` command (`DOCKER_BIN`): it runs the Docker runtime's containers, and for
    /// either runtime holds the volumes of workspaces and personal tools' packages.
    pub docker_bin: String,
    pub image: String,
    /// What a conversation's Docker container may reach (`SANDBOX_POLICY`): `offline` (the
    /// default), `packages`, or a policy file. See `policy`. Docker gives a policy that reaches
    /// anything the whole of `network`.
    pub policy: Policy,
    /// What a conversation's OpenShell sandbox starts from: the same setting, but `packages` when
    /// neither `SANDBOX_POLICY` nor `SANDBOX_NETWORK` is set, since OpenShell lets only Python
    /// and Node.js read PyPI and npm, and nothing else.
    pub openshell_policy: Policy,
    /// The Docker network a conversation's container gets when its policy reaches anything
    /// (`SANDBOX_NETWORK`, `bridge` by default). Docker runtime only; see [`Self::docker_network`].
    pub network: String,
    /// Docker-style sizes (`512m`, `1g`), converted for OpenShell.
    pub memory: String,
    pub cpus: String,
    /// A directory of personal tools written in Python (`TOOLS_DIR`). Each call of one runs in a
    /// sandbox of its own that sees only that tool's folder. On OpenShell it reaches only the hosts
    /// its manifest declares. See `tools::custom`.
    pub tools_dir: Option<PathBuf>,
    /// Docker network for the calls of personal tools whose manifest declares `network` hosts
    /// (`TOOLS_NETWORK`), `bridge` by default; tools that declare none always get `none`. Docker
    /// runtime only: OpenShell lets a tool reach exactly the hosts it declares.
    pub tools_network: String,
}

impl SandboxConfig {
    /// The Docker network of a conversation's container: [`Self::network`] when the policy
    /// reaches anything, else `none`.
    pub fn docker_network(&self) -> &str {
        if self.policy.networked() {
            &self.network
        } else {
            "none"
        }
    }
}

#[derive(Debug, Clone)]
pub struct BrowserConfig {
    /// Offer the `browser` tool (off by default).
    pub enabled: bool,
    /// The `docker` command, as in [`SandboxConfig`].
    pub docker_bin: String,
    pub image: String,
    /// Docker network for the browser containers. It needs internet access, so `bridge` by default.
    pub network: String,
    pub memory: String,
    pub cpus: String,
}

/// What the `computer` tool works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComputerRuntime {
    /// A desktop in a container of its own per run (see `computer/`).
    Docker,
    /// The screen, mouse and keyboard of the computer cedar runs on: the user's own.
    Native,
}

impl ComputerRuntime {
    pub fn as_str(self) -> &'static str {
        match self {
            ComputerRuntime::Docker => "docker",
            ComputerRuntime::Native => "native",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "docker" => Some(ComputerRuntime::Docker),
            "native" => Some(ComputerRuntime::Native),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ComputerConfig {
    /// Offer the `computer` tool (off by default).
    pub enabled: bool,
    /// What the tool works unless an admin chose otherwise (the `computer_runtime` setting).
    /// Unset, it is the computer cedar runs on in a build that can drive it (the
    /// `native-computer` feature, as in the desktop app), else a desktop in a container.
    pub runtime: ComputerRuntime,
    /// The `docker` command, as in [`SandboxConfig`].
    pub docker_bin: String,
    pub image: String,
    /// Docker network for the computer containers: `bridge` by default, so its web browser
    /// works; `none` gives a desktop that only works on the workspace's files.
    pub network: String,
    pub memory: String,
    pub cpus: String,
    /// The size of the screen in pixels.
    pub width: u32,
    pub height: u32,
}

impl ComputerConfig {
    /// Whether the desktop in a container can reach a network at all.
    pub fn online(&self) -> bool {
        self.network != "none"
    }

    pub fn native(&self) -> bool {
        self.runtime == ComputerRuntime::Native
    }
}

/// The range each side of `COMPUTER_SCREEN` accepts.
const SCREEN_SIDES: std::ops::RangeInclusive<u32> = 640..=2560;

/// A screen size like `1280x800`.
fn screen_size(value: &str) -> Result<(u32, u32)> {
    let size = value
        .trim()
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
        .filter(|(w, h)| SCREEN_SIDES.contains(w) && SCREEN_SIDES.contains(h));
    size.ok_or_else(|| {
        anyhow!(
            "COMPUTER_SCREEN must be a size like 1280x800, each side from {} to {} pixels",
            SCREEN_SIDES.start(),
            SCREEN_SIDES.end()
        )
    })
}

/// An OAuth client and the refresh token one Google account granted it.
#[derive(Clone)]
pub struct GoogleOAuthConfig {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
    /// The token endpoint; overridable so tests can point at a mock.
    pub token_url: String,
}

impl std::fmt::Debug for GoogleOAuthConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoogleOAuthConfig")
            .field("client_id", &self.client_id)
            .field("token_url", &self.token_url)
            .finish_non_exhaustive()
    }
}

/// Where cedar talks to Google when connecting an account, whichever OAuth client it uses.
#[derive(Debug, Clone, PartialEq)]
pub struct GoogleEndpoints {
    pub token_url: String,
    /// Where people are sent to grant access ("Connect Google").
    pub auth_url: String,
    /// The scopes asked for when connecting.
    pub scopes: Vec<String>,
}

impl GoogleEndpoints {
    /// The client `client_id` / `client_secret` identify, connecting through these endpoints.
    pub fn client(&self, client_id: String, client_secret: String) -> GoogleClientConfig {
        GoogleClientConfig {
            client_id,
            client_secret,
            refresh_token: None,
            token_url: self.token_url.clone(),
            auth_url: self.auth_url.clone(),
            scopes: self.scopes.clone(),
        }
    }
}

/// The deployment's Google OAuth client. The refresh token is optional here: without one in the
/// environment, an admin connects the account from the chat UI and cedar keeps the token
/// encrypted in its database (see `CEDAR_SECRET_KEY`). The client itself can come from there too
/// (see `crate::integrations`), in which case this is `None` in the configuration.
#[derive(Clone)]
pub struct GoogleClientConfig {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: Option<String>,
    pub token_url: String,
    /// Where people are sent to grant access ("Connect Google").
    pub auth_url: String,
    /// The scopes asked for when connecting.
    pub scopes: Vec<String>,
}

impl std::fmt::Debug for GoogleClientConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoogleClientConfig")
            .field("client_id", &self.client_id)
            .field("token_url", &self.token_url)
            .field("auth_url", &self.auth_url)
            .field("scopes", &self.scopes)
            .finish_non_exhaustive()
    }
}

/// People's own Slack accounts, through Slack's MCP server.
#[derive(Debug, Clone)]
pub struct SlackMcpConfig {
    /// The server; overridable so tests can point at a mock. Its origin is the authorization
    /// server people sign in at.
    pub url: String,
    /// The server's tools to offer, with or without the `slack_` their names start with; `*`
    /// offers every tool it lists.
    pub tools: Vec<String>,
    /// The permissions asked of someone who connects their account.
    pub scopes: Vec<String>,
    /// The Slack app from the environment, if any. An admin can save one through the API instead.
    pub client: Option<SlackClientConfig>,
}

/// The Slack app people sign in to Slack through.
#[derive(Clone, PartialEq)]
pub struct SlackClientConfig {
    pub client_id: String,
    pub client_secret: String,
}

impl std::fmt::Debug for SlackClientConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The secret is never printed.
        f.debug_struct("SlackClientConfig").field("client_id", &self.client_id).finish_non_exhaustive()
    }
}

/// A Google service, reached through Google's MCP server, and what it uses unless the environment says otherwise.
struct GoogleService {
    prefix: &'static str,
    /// What its variables start with (`GMAIL`, `GMAIL_TOOLS`, `GMAIL_MCP_URL`...).
    flag: &'static str,
    mcp_url: &'static str,
    tools: &'static str,
}

const GOOGLE_SERVICES: &[GoogleService] = &[
    GoogleService {
        prefix: "gmail",
        flag: "GMAIL",
        mcp_url: DEFAULT_GMAIL_MCP_URL,
        tools: DEFAULT_GMAIL_TOOLS,
    },
    GoogleService {
        prefix: "calendar",
        flag: "CALENDAR",
        mcp_url: DEFAULT_CALENDAR_MCP_URL,
        tools: DEFAULT_CALENDAR_TOOLS,
    },
    GoogleService {
        prefix: "drive",
        flag: "DRIVE",
        mcp_url: DEFAULT_DRIVE_MCP_URL,
        tools: DEFAULT_DRIVE_TOOLS,
    },
    GoogleService {
        prefix: "sheets",
        flag: "SHEETS",
        mcp_url: DEFAULT_SHEETS_MCP_URL,
        tools: DEFAULT_SHEETS_TOOLS,
    },
    GoogleService {
        prefix: "slides",
        flag: "SLIDES",
        mcp_url: DEFAULT_SLIDES_MCP_URL,
        tools: DEFAULT_SLIDES_TOOLS,
    },
    GoogleService {
        prefix: "tasks",
        flag: "TASKS",
        mcp_url: DEFAULT_TASKS_MCP_URL,
        tools: DEFAULT_TASKS_TOOLS,
    },
];

/// A remote MCP server whose tools are offered to the model.
#[derive(Debug, Clone, PartialEq)]
pub struct McpServerConfig {
    /// Prepended to the server's tool names (`gmail` makes `search_threads` `gmail_search_threads`).
    pub prefix: String,
    /// The streamable-HTTP endpoint.
    pub url: String,
    /// The server's tool names to offer; `*` offers every tool it lists.
    pub tools: Vec<String>,
}

/// A server from `MCP_SERVERS_FILE`, with `${VAR}` already replaced. Held in memory only.
#[derive(Clone, PartialEq)]
pub struct FileServer {
    pub id: String,
    pub label: String,
    pub url: String,
    /// Lowercase names, resolved values.
    pub headers: Vec<(String, String)>,
    /// `["*"]` unless the file says.
    pub tools: Vec<String>,
    /// `writes` or `always`.
    pub approvals: String,
    pub enabled: bool,
}

impl std::fmt::Debug for FileServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Header values are secrets (tokens): never printed.
        let headers: Vec<(&str, &str)> = self.headers.iter().map(|(k, _)| (k.as_str(), "…")).collect();
        f.debug_struct("FileServer")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("url", &self.url)
            .field("headers", &headers)
            .field("tools", &self.tools)
            .field("approvals", &self.approvals)
            .field("enabled", &self.enabled)
            .finish()
    }
}

/// `${NAME}` in `raw` replaced by `lookup(NAME)`; `$${` is a literal `${`.
fn interpolate(raw: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Result<String> {
    let mut out = String::new();
    let mut rest = raw;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if let Some(after) = tail.strip_prefix("$${") {
            out.push_str("${");
            rest = after;
        } else if let Some(after) = tail.strip_prefix("${") {
            let end = after.find('}').ok_or_else(|| anyhow!("an unclosed ${{"))?;
            let name = &after[..end];
            let value = lookup(name).ok_or_else(|| anyhow!("${{{name}}} is not set"))?;
            out.push_str(&value);
            rest = &after[end + 1..];
        } else {
            out.push('$');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// The servers of an `mcpServers` file (the JSON format most MCP clients read,
/// restricted to HTTP servers), checked like the API checks them, without resolving hosts.
pub fn parse_mcp_servers_file(
    text: &str,
    allow_private: bool,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<Vec<FileServer>> {
    use crate::mcp::validate;
    let doc: serde_json::Value = serde_json::from_str(text).context("not JSON")?;
    let servers = doc
        .get("mcpServers")
        .and_then(|s| s.as_object())
        .ok_or_else(|| anyhow!("no \"mcpServers\" object"))?;
    if servers.len() > crate::mcp::MAX_SERVERS {
        bail!("{}", crate::mcp::MSG_TOO_MANY_SERVERS);
    }
    let mut out = Vec::new();
    for (id, entry) in servers {
        let fail = |cause: String| anyhow!("{id}: {cause}");
        validate::server_id(id).map_err(fail)?;
        let entry = entry.as_object().ok_or_else(|| fail("not an object".into()))?;
        for key in entry.keys() {
            match key.as_str() {
                "url" | "label" | "headers" | "tools" | "approvals" | "enabled" => {}
                "type" if matches!(entry["type"].as_str(), Some("http" | "streamable-http")) => {}
                "command" | "args" | "env" => return Err(fail("stdio servers are not supported yet".into())),
                other => return Err(fail(format!("unknown key \"{other}\""))),
            }
        }
        let string = |key: &str| -> Result<Option<String>> {
            match entry.get(key) {
                None => Ok(None),
                Some(serde_json::Value::String(s)) => Ok(Some(interpolate(s, lookup).map_err(|e| fail(e.to_string()))?)),
                Some(_) => Err(fail(format!("{key} must be a string"))),
            }
        };
        let url = string("url")?.ok_or_else(|| fail("url is missing".into()))?;
        validate::url_syntax(&url, allow_private).map_err(fail)?;
        let label = string("label")?.unwrap_or_else(|| id.clone());
        validate::label(&label).map_err(fail)?;
        let mut headers = Vec::new();
        if let Some(h) = entry.get("headers") {
            let h = h.as_object().ok_or_else(|| fail("headers must be an object".into()))?;
            validate::header_count(h.len()).map_err(fail)?;
            for (name, value) in h {
                let name = validate::header_name(name).map_err(fail)?;
                if headers.iter().any(|(n, _)| *n == name) {
                    return Err(fail(format!("the header {name} is given twice")));
                }
                let value = value.as_str().ok_or_else(|| fail(format!("the value of {name} must be a string")))?;
                let value = interpolate(value, lookup).map_err(|e| fail(e.to_string()))?;
                validate::header_value(&name, &value).map_err(fail)?;
                headers.push((name, value));
            }
        }
        let tools = match entry.get("tools") {
            None => vec!["*".to_string()],
            Some(t) => serde_json::from_value::<Vec<String>>(t.clone())
                .map_err(|_| fail("tools must be a list of names".into()))?,
        };
        validate::tool_filter(&tools).map_err(fail)?;
        let approvals = string("approvals")?.unwrap_or_else(|| "writes".into());
        validate::approvals(&approvals).map_err(fail)?;
        let enabled = match entry.get("enabled") {
            None => true,
            Some(serde_json::Value::Bool(b)) => *b,
            Some(_) => return Err(fail("enabled must be true or false".into())),
        };
        out.push(FileServer { id: id.clone(), label, url, headers, tools, approvals, enabled });
    }
    Ok(out)
}

/// The keys derived from the master key for saved credentials (see [`crate::credentials`]).
#[derive(Clone, Default)]
pub struct VaultKeys {
    /// The current one; `None` while encryption at rest is off.
    pub current: Option<[u8; 32]>,
    /// Those from before the master key was rotated, which still open what has not moved yet.
    pub previous: Vec<[u8; 32]>,
}

impl std::fmt::Debug for VaultKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "VaultKeys {{ current: {}, previous: {} }}", if self.current.is_some() { "set" } else { "none" }, self.previous.len())
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    /// Brave Search API key, for `search_products` and as an engine of `web_search`. The model is
    /// offered `web_search` once one of its three engines is set up, here or by an admin; it uses
    /// the one an admin chose, else the first of SearXNG, Linkup and Brave.
    pub brave_api_key: Option<String>,
    /// Brave web search endpoint; overridable so tests can point at a mock.
    pub brave_base_url: String,
    /// The address of a SearXNG instance, such as `http://localhost:8888`: an engine of
    /// `web_search`.
    pub searxng_url: Option<String>,
    /// Linkup API key: an engine of `web_search`.
    pub linkup_api_key: Option<String>,
    /// Linkup's search endpoint; overridable so tests can point at a mock.
    pub linkup_base_url: String,
    /// Offer the `fetch_url` and `download_file` tools (on by default).
    pub web_fetch: bool,
    /// Let those tools reach loopback, private, and link-local addresses. Off by default, since
    /// the requests come from the cedar host.
    pub web_fetch_allow_private: bool,
    /// `CREDENTIAL_BROKER_ADDR`: where the credential broker listens for code in sandboxes (see
    /// `credentials::broker`). Unset: no listener; the model's `api_request` tool works all the same.
    pub credential_broker_addr: Option<SocketAddr>,
    /// `CREDENTIAL_BROKER_URL`: how a sandbox reaches that listener (say
    /// `http://host.docker.internal:8791`). By default `http://<CREDENTIAL_BROKER_ADDR>`.
    pub credential_broker_url: Option<String>,
    /// Offer the `weather_forecast` tool (on by default).
    /// Whether the agent may write recordings down (`TRANSCRIPTION`), once speech to text is
    /// turned on (see [`crate::media::speech`]).
    pub transcription: bool,
    /// Where speech to text keeps what it downloads (`VOICE_DIR`): a `voice` folder beside the
    /// database unless set.
    pub voice_dir: std::path::PathBuf,
    /// A program of the owner's own that writes recordings down (`VOICE_COMMAND`): it is given
    /// a WAV file's path and prints the text. Nothing is downloaded then.
    pub voice_command: Option<std::path::PathBuf>,
    /// Whether the agent may make pictures (`IMAGE_GENERATION`), once an admin chose where they
    /// are made (see [`crate::media::images`]).
    pub image_generation: bool,
    /// Where the image model for this computer is downloaded to (`IMAGE_DIR`): an `images`
    /// folder beside the database unless set.
    pub image_dir: std::path::PathBuf,
    /// A program of the owner's own that makes pictures on this computer (`IMAGE_COMMAND`): it
    /// is run with `--prompt`, `--width`, `--height`, `--output` (a PNG file to write) and,
    /// when one is asked for, `--seed`. Nothing is downloaded then.
    pub image_command: Option<std::path::PathBuf>,
    /// Whether the agent may read text aloud (`SPEECH_GENERATION`), once an admin chose where it
    /// is done (see [`crate::media::tts`]).
    pub speech_generation: bool,
    /// Where the text-to-speech model for this computer is downloaded to (`TTS_DIR`): a `tts`
    /// folder beside the database unless set.
    pub tts_dir: std::path::PathBuf,
    /// A program of the owner's own that reads text aloud on this computer (`TTS_COMMAND`): it
    /// gets the text on its standard input and is run with `--output` (a WAV file to write) and,
    /// where one is asked for, `--voice` and `--language`. Nothing is downloaded then.
    pub tts_command: Option<std::path::PathBuf>,
    pub weather: bool,
    /// Open-Meteo forecast endpoint; overridable for a self-hosted instance or so tests can mock it.
    pub weather_base_url: String,
    /// Open-Meteo geocoding endpoint, used to turn a place name into coordinates (for the weather
    /// forecast and for map pins).
    pub weather_geocoding_base_url: String,
    /// Offer the `show_map` tool (on by default).
    pub maps: bool,
    /// Offer the `show_recipe` tool (on by default).
    pub recipes: bool,
    /// MediaWiki API endpoints `show_recipe` searches for a photo of the dish: Wikipedia first,
    /// then Wikimedia Commons.
    pub recipe_wikipedia_url: String,
    pub recipe_commons_url: String,
    /// Offer the `plan_trip` tool (on by default).
    pub transit: bool,
    /// Root of the MOTIS trip planner `plan_trip` asks for transit routes and looks places up with.
    pub transit_base_url: String,
    /// Root of the OSRM router `plan_trip` asks for driving routes.
    pub driving_base_url: String,
    /// Offer the `search_flights` tool (on by default), which still needs `serpapi_api_key`.
    pub flights: bool,
    /// SerpApi key. `search_flights` is only offered to the model when this is set (or saved).
    pub serpapi_api_key: Option<String>,
    /// SerpApi's root; overridable so tests can point at a mock.
    pub flights_api_url: String,
    /// Offer the `slack_*` tools (on by default), which still need `slack_bot_token`.
    pub slack: bool,
    /// A Slack app's bot token (`xoxb-...`). The `slack_*` tools are only offered to the model
    /// when this is set (or saved).
    pub slack_bot_token: Option<String>,
    /// The root of Slack's Web API; overridable so tests can point at a mock.
    pub slack_api_url: String,
    /// People's own Slack accounts (off with `slack`).
    pub slack_mcp: SlackMcpConfig,
    /// Offer the `compare_stocks` tool (on by default).
    pub stocks: bool,
    /// The chart API `compare_stocks` reads prices from, and the search API it reads news from.
    pub stocks_chart_url: String,
    pub stocks_news_url: String,
    /// Offer the `search_products` tool (on by default), which still needs `bestbuy_api_key`.
    pub products: bool,
    /// Best Buy developer API key. `search_products` is only offered to the model when this is set.
    pub bestbuy_api_key: Option<String>,
    /// The Products API `search_products` searches; overridable so tests can point at a mock.
    pub products_api_url: String,
    /// Offer the `ask_user` tool (on by default), which ends a run with clarifying questions.
    pub ask_user: bool,
    /// Offer the `suggest_follow_up` tool (on by default), which suggests running a prompt again
    /// later; a client turns an accepted suggestion into something that runs.
    pub follow_ups: bool,
    /// Offer the `report_limitation` tool (on by default), with which the model notes what it
    /// could not do; a client shows that as a card the user can send as feedback.
    pub feedback: bool,
    /// Offer the `cedar_help` tool (on by default), with which the model looks up what Cedar
    /// can do and how it is set up in Cedar's own documentation.
    pub help: bool,
    /// Whether a record is kept of what cedar sends to outside APIs (`EGRESS_LOG`, on by
    /// default), for Settings -> External requests. `all` keeps requests to this computer too.
    pub egress_log: crate::egress::Mode,
    /// Offer the `remember` and `forget` tools and show runs what they remember about the user
    /// (on by default; see [`crate::memory`]).
    pub memory: bool,
    /// How many facts, preferences, instructions and temporary memories one API key's owner keeps
    /// active (`MEMORY_MAX_ITEMS`, 500 by default); beyond it the lowest-ranked are archived.
    pub memory_max_items: usize,
    /// End every interactive run with a model call that reads the conversation and saves the
    /// facts the user stated (`MEMORY_EXTRACT`, on by default; see [`crate::memory::extract`]).
    pub memory_extract: bool,
    /// Let runs note what they did (an episode per run) and how a task went well (a procedure),
    /// from the same call (`MEMORY_EXPERIENCE`, on by default).
    pub memory_experience: bool,
    /// Run the background consolidation pass (`MEMORY_CONSOLIDATE`, on by default) after this
    /// many finished runs of an owner (`MEMORY_CONSOLIDATE_AFTER`, 5), or an hour of idleness.
    pub memory_consolidate: bool,
    pub memory_consolidate_after: u32,
    /// How many tokens of recalled memories a run's prompt may hold beyond the profile and what
    /// is pinned (`MEMORY_RECALL_TOKENS`, 600).
    pub memory_recall_tokens: usize,
    /// Offer the `records_*` tools and show runs which record sets they keep for the user (on by
    /// default; see [`crate::records`]).
    pub records: bool,
    /// Offer the `saved_actions` tool, tell runs which actions their owner saved, and let the
    /// browser type the secrets kept with them (`ACTIONS`, on by default; see
    /// [`crate::actions`]).
    pub actions: bool,
    /// Tell runs which skills the server has and offer the `skill` tool (`SKILLS`, on by
    /// default; see [`crate::skills`]). Nothing is offered without `SKILLS_DIR`.
    pub skills: bool,
    /// A directory of skills, one folder per skill with a `SKILL.md` (`SKILLS_DIR`). A relative
    /// path is resolved against the directory cedar starts in.
    pub skills_dir: Option<PathBuf>,
    /// How many record sets one API key's owner may keep (`RECORDS_MAX_SETS`, 50 by default).
    pub records_max_sets: usize,
    /// How many records one set may hold (`RECORDS_MAX_ITEMS`, 10,000 by default).
    pub records_max_items: usize,
    /// Import a run's CSV and JSON attachments into record sets unless the request says
    /// otherwise (`RECORDS_IMPORT_ATTACHMENTS`, on by default; see [`crate::records::import`]).
    pub records_import_attachments: bool,
    /// The Google OAuth client from the environment (`GOOGLE_CLIENT_ID` and
    /// `GOOGLE_CLIENT_SECRET`), with the account's refresh token when that is set there too. An
    /// admin can save a client through the API instead, so this is `None` without one in the
    /// environment even while Gmail and Calendar are on.
    pub google_oauth: Option<GoogleClientConfig>,
    /// Google's token and consent endpoints and the scopes "Connect Google" asks for, for
    /// whichever client is used.
    pub google: GoogleEndpoints,
    /// The variables that still ask for Google's REST APIs (`GOOGLE_BACKEND=api`,
    /// `GMAIL_BACKEND=api`...), which cedar no longer uses. A warning at startup names them.
    pub google_api_ignored: Vec<String>,
    /// Drive's MCP server, which also makes the file of a new presentation, `DRIVE=off` or not.
    pub google_drive_mcp_url: String,
    /// Drive's REST API (`DRIVE_API_URL`), when `drive_download_file` is offered: the one Google
    /// tool that no MCP server can answer.
    pub google_drive_download: Option<String>,
    /// Google's MCP servers, in the order their
    /// tools are offered.
    pub mcp_servers: Vec<McpServerConfig>,
    /// MCP servers an admin adds (`MCP`, on by default): through the API, Settings, or
    /// `MCP_SERVERS_FILE`. Off, none is loaded and the admin routes refuse changes.
    pub mcp: bool,
    /// Let those servers be reached over http and at private addresses (`MCP_ALLOW_PRIVATE`,
    /// for development).
    pub mcp_allow_private: bool,
    /// The servers of `MCP_SERVERS_FILE`, read and checked at startup.
    pub mcp_file_servers: Vec<FileServer>,
    /// Bearer tokens accepted by the API.
    pub api_keys: Vec<String>,
    /// The subset of `api_keys` that may use the admin routes (integrations).
    pub admin_keys: Vec<String>,
    /// The subset of `api_keys` that may act for users (`X-Cedar-User`): a service with users of
    /// its own in front of cedar, such as cedar-chat.
    pub service_keys: Vec<String>,
    /// Encrypts integration secrets saved through the admin API. Without it, and without
    /// encryption at rest, they can't be saved.
    pub secret_key: Option<[u8; 32]>,
    /// The keys saved credentials are under while encryption at rest is on. Not read from the
    /// environment: `server::serve` fills it in once the key file is open.
    pub vault_keys: VaultKeys,
    /// A file holding the password or the recovery key, read at start to unlock an encrypted
    /// database without anyone typing it (see `crate::vault`). For servers that must come back
    /// by themselves; whoever can read the file can read the database.
    pub unlock_file: Option<std::path::PathBuf>,
    /// With encryption on, the most one workspace may hold, in memory (tmpfs's `size`, such as
    /// `2g`): its files are kept there between turns and sealed on disk (see `sandbox::seal`).
    pub encrypted_workspace_size: String,
    pub database_url: String,
    pub bind_addr: SocketAddr,

    pub default_system_prompt: String,
    /// The locale of a run that doesn't name one (`DEFAULT_LOCALE`, `en` by default); see
    /// [`crate::locale`].
    pub default_locale: String,
    /// The time zone of a run that doesn't name one (`DEFAULT_TIMEZONE`, an IANA name; unset by
    /// default, and such a run is told the date is UTC's); see [`crate::timezone`].
    pub default_timezone: Option<String>,
    pub max_turns_cap: u32,

    pub max_concurrent_runs: usize,
    pub max_active_runs_per_key: i64,
    pub run_timeout: Duration,
    pub tool_timeout: Duration,
    pub tool_output_max_bytes: usize,
    /// How many pages of a run's attached PDFs, in all, a model that takes images sees as page
    /// images. 0 shows none; the PDFs are still saved in the workspace.
    pub pdf_preview_pages: usize,
    /// How long a workspace is kept after its last run ends, so a continuation can pick it up.
    pub workspace_ttl: Duration,
    /// Let a run's `callback_url` point at loopback, private and link-local addresses. Off by
    /// default, since the webhook calls come from the cedar host.
    pub webhook_allow_private: bool,
    /// The wait before the first retry of a failed webhook call; each later one doubles it.
    pub webhook_retry: Duration,
    /// Whether a run that doesn't say plans before it starts (`PLAN`: off, on, auto), or may propose
    /// a plan with `propose_plan` (`tool`).
    pub plan: PlanMode,
    /// Whether an interactive run that doesn't say waits for the user's OK on every plan
    /// (`PLAN_CONFIRM=always`), or only on those the model says leave the user something to
    /// decide (`auto`, the default).
    pub plan_confirm: PlanConfirm,
    /// Which tool calls wait for approval in interactive runs (`TOOL_APPROVALS`).
    pub tool_approvals: Rules,
    /// The community tool registry's index (`TOOLS_REGISTRY_URL`). Unset: no marketplace. Tools
    /// are installed from it into `TOOLS_DIR` (see `marketplace`).
    pub tools_registry_url: Option<String>,
    /// How long a run waits for its plan to be agreed or a call to be approved before it goes on
    /// without (the plan as proposed; the call not made). The wait doesn't count toward
    /// `run_timeout`.
    pub approval_timeout: Duration,
    /// After how many plain "allow" answers for the same thing (a host, a package) an approval
    /// starts to offer "always allow" (`ALWAYS_ALLOW_AFTER`, 3). 0 offers it from the first time.
    pub always_allow_after: u32,

    pub sandbox: SandboxConfig,
    pub browser: BrowserConfig,
    pub computer: ComputerConfig,
}

/// Docker wants an absolute host path for a bind mount, so a relative `TOOLS_DIR` is resolved
/// against the working directory cedar started in.
fn absolute(p: PathBuf) -> PathBuf {
    if p.is_absolute() {
        p
    } else {
        std::env::current_dir().map(|d| d.join(&p)).unwrap_or(p)
    }
}

/// The base policy of a conversation's sandbox: `SANDBOX_POLICY`, or what `SANDBOX_NETWORK` says
/// when that is unset (`none` is `offline`; any network is `packages`, so that on OpenShell the
/// sandbox reaches the package registries, and on Docker that network, as before). `None` when
/// neither is set: Docker is then offline and OpenShell reaches the package registries.
fn sandbox_policy(get: &impl Fn(&str) -> Option<String>) -> Result<Option<Policy>> {
    if let Some(setting) = get("SANDBOX_POLICY") {
        return Policy::from_setting(Some(&setting)).map(Some);
    }
    Ok(get("SANDBOX_NETWORK").map(|network| match network.trim() {
        "none" => Policy::offline(),
        _ => Policy::packages(),
    }))
}

impl Config {
    /// Whether encryption at rest is on (and unlocked, or this code would not run).
    pub fn encrypted(&self) -> bool {
        self.vault_keys.current.is_some()
    }

    /// The keys saved credentials are wrapped under: new ones under the key derived from the
    /// master key while encryption at rest is on, else under `CEDAR_SECRET_KEY`; whichever of
    /// the two is not first, and the keys from before a rotation, still open what they wrapped.
    /// `None` when there is neither: nothing can be saved then.
    pub fn credential_keys(&self) -> Option<cedar_vault::envelope::Keyring> {
        use cedar_vault::envelope::{Kek, Keyring};
        let mut keys = self.vault_keys.current.iter().chain(self.secret_key.iter()).chain(self.vault_keys.previous.iter());
        let mut ring = Keyring::new(Kek::new(keys.next()?));
        for key in keys {
            ring = ring.with(Kek::new(key));
        }
        Some(ring)
    }

    /// Whether a Google service (`gmail`, `drive`...) has tools here.
    pub fn google_on(&self, prefix: &str) -> bool {
        self.mcp_servers.iter().any(|s| s.prefix == prefix) || (prefix == "drive" && self.google_drive_download.is_some())
    }

    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    /// Build a config from any key lookup, so tests don't have to touch the process environment.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let get = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        fn parse<T: FromStr>(name: &str, raw: Option<String>, default: T) -> Result<T>
        where
            T::Err: std::fmt::Display,
        {
            match raw {
                None => Ok(default),
                Some(s) => s
                    .trim()
                    .parse()
                    .map_err(|e| anyhow!("invalid {name}={s:?}: {e}")),
            }
        }
        let list = |k: &str| -> Vec<String> {
            get(k)
                .map(|v| {
                    v.split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        };

        let flag = |k: &str, default: bool| -> Result<bool> {
            match get(k).map(|v| v.trim().to_ascii_lowercase()) {
                None => Ok(default),
                Some(v) => match v.as_str() {
                    "1" | "true" | "on" | "yes" => Ok(true),
                    "0" | "false" | "off" | "no" => Ok(false),
                    _ => bail!("invalid {k}={v:?}: use on or off"),
                },
            }
        };

        let mcp = flag("MCP", true)?;
        let mcp_allow_private = flag("MCP_ALLOW_PRIVATE", false)?;
        let mcp_file_servers = match get("MCP_SERVERS_FILE") {
            None => Vec::new(),
            Some(_) if !mcp => {
                tracing::warn!("MCP=off: MCP_SERVERS_FILE is ignored");
                Vec::new()
            }
            Some(path) => {
                let text = std::fs::read_to_string(path.trim())
                    .map_err(|e| anyhow!("MCP_SERVERS_FILE: {e}"))?;
                parse_mcp_servers_file(&text, mcp_allow_private, &get)
                    .map_err(|e| anyhow!("MCP_SERVERS_FILE: {e:#}"))?
            }
        };

        let api_keys = list("CEDAR_API_KEYS");
        if api_keys.is_empty() {
            bail!("CEDAR_API_KEYS must contain at least one comma-separated API key");
        }

        // `GOOGLE_BACKEND=mcp` for every Google service, `<SERVICE>_BACKEND=mcp` for one, says that
        // `*` means all the tools of Google's server. `api` chose the REST APIs, which are gone.
        let mut google_api_ignored = Vec::new();
        let mut asked = |key: String| -> Result<bool> {
            match get(&key).map(|v| v.trim().to_ascii_lowercase()).as_deref() {
                None => Ok(false),
                Some("mcp") => Ok(true),
                Some("api") => {
                    google_api_ignored.push(key);
                    Ok(false)
                }
                Some(v) => bail!("invalid {key}={v:?}: use mcp, or leave it out"),
            }
        };
        let asked_for_all = asked("GOOGLE_BACKEND".into())?;
        let mcp_url = |s: &GoogleService| get(&format!("{}_MCP_URL", s.flag)).unwrap_or_else(|| s.mcp_url.into());
        let drive = GOOGLE_SERVICES.iter().find(|s| s.prefix == "drive").expect("Drive is a Google service");
        let google_drive_mcp_url = mcp_url(drive);
        let mut google_drive_download = None;
        let mut mcp_servers = Vec::new();
        for s in GOOGLE_SERVICES {
            // On unless turned off: the tools only appear once a Google OAuth client is there
            // (from the environment or saved through the API) and an account is connected.
            if !flag(s.flag, true)? {
                continue;
            }
            let asked = asked(format!("{}_BACKEND", s.flag))? || asked_for_all;
            let mut tools = list(&format!("{}_TOOLS", s.flag));
            if tools.is_empty() {
                tools = s.tools.split(',').map(String::from).collect();
            }
            if !asked && tools.iter().any(|t| t == "*") {
                // `*` was written when it meant the tools cedar has itself. Only somebody who
                // asked for the MCP server gets all of its tools, which send and delete too.
                tools = crate::tools::google_own_tools(s.prefix).iter().map(|t| t.to_string()).collect();
            }
            let download = crate::tools::DRIVE_DOWNLOAD;
            if s.prefix == "drive" && tools.iter().any(|t| t == "*" || t == download) {
                tools.retain(|t| t != download);
                let url = get("DRIVE_API_URL").unwrap_or_else(|| DEFAULT_DRIVE_API_URL.into());
                google_drive_download = Some(url.trim().trim_end_matches('/').to_string());
            }
            if !tools.is_empty() {
                mcp_servers.push(McpServerConfig {
                    prefix: s.prefix.into(),
                    url: mcp_url(s),
                    tools,
                });
            }
        }
        let secret_key = match get("CEDAR_SECRET_KEY").map(|v| v.trim().to_string()) {
            None => None,
            Some(v) => {
                let bytes = hex::decode(&v)
                    .ok()
                    .filter(|b| b.len() == 32)
                    .ok_or_else(|| {
                        anyhow!("CEDAR_SECRET_KEY must be 64 hex characters (openssl rand -hex 32)")
                    })?;
                Some(<[u8; 32]>::try_from(bytes.as_slice()).expect("checked length"))
            }
        };
        // A list separated by spaces or commas.
        let words = |set: Option<String>, default: &str| -> Vec<String> {
            let list = set.unwrap_or_else(|| default.into());
            list.split([' ', ',']).filter(|s| !s.is_empty()).map(String::from).collect()
        };
        let scopes = words(get("GOOGLE_SCOPES"), DEFAULT_GOOGLE_SCOPES);
        let google = GoogleEndpoints {
            token_url: get("GOOGLE_TOKEN_URL").unwrap_or_else(|| DEFAULT_GOOGLE_TOKEN_URL.into()),
            auth_url: get("GOOGLE_AUTH_URL").unwrap_or_else(|| DEFAULT_GOOGLE_AUTH_URL.into()),
            scopes,
        };
        let client_id = get("GOOGLE_CLIENT_ID").map(|v| v.trim().to_string());
        let client_secret = get("GOOGLE_CLIENT_SECRET").map(|v| v.trim().to_string());
        let refresh_token = get("GOOGLE_REFRESH_TOKEN").map(|v| v.trim().to_string());
        let google_oauth = match (client_id, client_secret) {
            (None, None) => {
                if refresh_token.is_some() {
                    bail!("GOOGLE_REFRESH_TOKEN needs the client it belongs to: set GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET");
                }
                None
            }
            (Some(_), None) | (None, Some(_)) => {
                bail!(
                    "GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET go together; one of them is not set"
                )
            }
            (Some(client_id), Some(client_secret)) => {
                if refresh_token.is_none() && secret_key.is_none() {
                    bail!("a Google OAuth client in the environment needs GOOGLE_REFRESH_TOKEN, or CEDAR_SECRET_KEY so the account can be connected from the chat UI");
                }
                let mut client = google.client(client_id, client_secret);
                client.refresh_token = refresh_token;
                Some(client)
            }
        };
        let slack_mcp = SlackMcpConfig {
            url: get("SLACK_MCP_URL").unwrap_or_else(|| DEFAULT_SLACK_MCP_URL.into()),
            tools: words(get("SLACK_MCP_TOOLS"), DEFAULT_SLACK_MCP_TOOLS),
            scopes: words(get("SLACK_MCP_SCOPES"), DEFAULT_SLACK_MCP_SCOPES),
            client: match (get("SLACK_CLIENT_ID"), get("SLACK_CLIENT_SECRET")) {
                (None, None) => None,
                (Some(id), Some(secret)) => {
                    if secret_key.is_none() {
                        bail!("SLACK_CLIENT_ID needs CEDAR_SECRET_KEY, which the accounts people connect are encrypted with");
                    }
                    Some(SlackClientConfig { client_id: id.trim().into(), client_secret: secret.trim().into() })
                }
                _ => bail!("SLACK_CLIENT_ID and SLACK_CLIENT_SECRET go together; one of them is not set"),
            },
        };
        if !reqwest::Url::parse(&slack_mcp.url).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.has_host()) {
            bail!("SLACK_MCP_URL must be an http(s) URL");
        }
        let admin_keys = list("CEDAR_ADMIN_KEYS");
        if admin_keys.iter().any(|k| !api_keys.contains(k)) {
            bail!("every key in CEDAR_ADMIN_KEYS must also be in CEDAR_API_KEYS");
        }
        let service_keys = list("CEDAR_SERVICE_KEYS");
        if service_keys.iter().any(|k| !api_keys.contains(k)) {
            bail!("every key in CEDAR_SERVICE_KEYS must also be in CEDAR_API_KEYS");
        }

        // A GUI launcher (the macOS app) runs without the user's PATH, so it names the CLI itself.
        let docker_bin = get("DOCKER_BIN").unwrap_or_else(|| "docker".into());
        for name in ["LLM_BASE_URL", "LLM_API_KEY", "LLM_MODEL", "ALLOWED_MODELS"] {
            if get(name).is_some() {
                tracing::warn!(
                    setting = name,
                    "ignored: models are registered through the admin API (PUT /v1/admin/models/{{id}}) or the chat UI's Settings"
                );
            }
        }
        if get("MAX_TOKENS").is_some() {
            tracing::warn!(
                setting = "MAX_TOKENS",
                "ignored: each model has its own reply limit, max_tokens on PUT /v1/admin/models/{{id}} or Max tokens per reply in the chat UI's Settings → Server (16384 unless set)"
            );
        }

        let computer_screen = screen_size(&get("COMPUTER_SCREEN").unwrap_or_else(|| "1280x800".into()))?;
        let cfg = Config {
            brave_api_key: get("BRAVE_API_KEY").map(|k| k.trim().to_string()),
            brave_base_url: get("BRAVE_API_BASE_URL")
                .unwrap_or_else(|| DEFAULT_BRAVE_BASE_URL.into()),
            searxng_url: get("SEARXNG_URL").map(|u| u.trim().to_string()),
            linkup_api_key: get("LINKUP_API_KEY").map(|k| k.trim().to_string()),
            linkup_base_url: get("LINKUP_API_BASE_URL")
                .unwrap_or_else(|| DEFAULT_LINKUP_BASE_URL.into()),
            web_fetch: flag("WEB_FETCH", true)?,
            web_fetch_allow_private: flag("WEB_FETCH_ALLOW_PRIVATE", false)?,
            credential_broker_addr: get("CREDENTIAL_BROKER_ADDR")
                .map(|raw| raw.parse().map_err(|_| anyhow!("CREDENTIAL_BROKER_ADDR: {raw:?} is not an address like 127.0.0.1:8791")))
                .transpose()?,
            credential_broker_url: get("CREDENTIAL_BROKER_URL").map(|u| u.trim_end_matches('/').to_string()),
            transcription: flag("TRANSCRIPTION", true)?,
            voice_dir: get("VOICE_DIR")
                .map(|d| std::path::PathBuf::from(d.trim()))
                .unwrap_or_else(|| {
                    crate::media::speech::dir_beside(
                        &get("DATABASE_URL").unwrap_or_else(|| "sqlite://cedar.db".into()),
                        "voice",
                    )
                }),
            voice_command: get("VOICE_COMMAND")
                .map(|p| std::path::PathBuf::from(p.trim()))
                .filter(|p| !p.as_os_str().is_empty()),
            image_generation: flag("IMAGE_GENERATION", true)?,
            image_dir: get("IMAGE_DIR")
                .map(|d| std::path::PathBuf::from(d.trim()))
                .unwrap_or_else(|| {
                    crate::media::speech::dir_beside(
                        &get("DATABASE_URL").unwrap_or_else(|| "sqlite://cedar.db".into()),
                        "images",
                    )
                }),
            image_command: get("IMAGE_COMMAND")
                .map(|p| std::path::PathBuf::from(p.trim()))
                .filter(|p| !p.as_os_str().is_empty()),
            speech_generation: flag("SPEECH_GENERATION", true)?,
            tts_dir: get("TTS_DIR")
                .map(|d| std::path::PathBuf::from(d.trim()))
                .unwrap_or_else(|| {
                    crate::media::speech::dir_beside(
                        &get("DATABASE_URL").unwrap_or_else(|| "sqlite://cedar.db".into()),
                        "tts",
                    )
                }),
            tts_command: get("TTS_COMMAND")
                .map(|p| std::path::PathBuf::from(p.trim()))
                .filter(|p| !p.as_os_str().is_empty()),
            weather: flag("WEATHER", true)?,
            weather_base_url: get("WEATHER_BASE_URL")
                .unwrap_or_else(|| DEFAULT_WEATHER_BASE_URL.into()),
            weather_geocoding_base_url: get("WEATHER_GEOCODING_BASE_URL")
                .unwrap_or_else(|| DEFAULT_WEATHER_GEOCODING_BASE_URL.into()),
            maps: flag("MAPS", true)?,
            recipes: flag("RECIPES", true)?,
            recipe_wikipedia_url: get("RECIPE_WIKIPEDIA_URL")
                .unwrap_or_else(|| DEFAULT_RECIPE_WIKIPEDIA_URL.into()),
            recipe_commons_url: get("RECIPE_COMMONS_URL")
                .unwrap_or_else(|| DEFAULT_RECIPE_COMMONS_URL.into()),
            transit: flag("TRANSIT", true)?,
            transit_base_url: get("TRANSIT_BASE_URL")
                .unwrap_or_else(|| DEFAULT_TRANSIT_BASE_URL.into()),
            driving_base_url: get("DRIVING_BASE_URL")
                .unwrap_or_else(|| DEFAULT_DRIVING_BASE_URL.into()),
            flights: flag("FLIGHTS", true)?,
            serpapi_api_key: get("SERPAPI_API_KEY")
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty()),
            flights_api_url: get("FLIGHTS_API_URL")
                .unwrap_or_else(|| DEFAULT_FLIGHTS_API_URL.into()),
            slack: flag("SLACK", true)?,
            mcp,
            mcp_allow_private,
            mcp_file_servers,
            slack_bot_token: get("SLACK_BOT_TOKEN")
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty()),
            slack_api_url: get("SLACK_API_URL").unwrap_or_else(|| DEFAULT_SLACK_API_URL.into()),
            slack_mcp,
            stocks: flag("STOCKS", true)?,
            stocks_chart_url: get("STOCKS_CHART_URL")
                .unwrap_or_else(|| DEFAULT_STOCKS_CHART_URL.into()),
            stocks_news_url: get("STOCKS_NEWS_URL")
                .unwrap_or_else(|| DEFAULT_STOCKS_NEWS_URL.into()),
            products: flag("PRODUCTS", true)?,
            bestbuy_api_key: get("BESTBUY_API_KEY")
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty()),
            products_api_url: get("PRODUCTS_API_URL")
                .unwrap_or_else(|| DEFAULT_PRODUCTS_API_URL.into()),
            ask_user: flag("ASK_USER", true)?,
            follow_ups: flag("FOLLOW_UPS", true)?,
            feedback: flag("FEEDBACK", true)?,
            help: flag("HELP", true)?,
            egress_log: match get("EGRESS_LOG").map(|v| v.trim().to_ascii_lowercase()).as_deref() {
                None | Some("1" | "true" | "on" | "yes") => crate::egress::Mode::On,
                Some("0" | "false" | "off" | "no") => crate::egress::Mode::Off,
                Some("all") => crate::egress::Mode::All,
                Some(v) => bail!("invalid EGRESS_LOG={v:?}: use on, off or all"),
            },
            memory: flag("MEMORY", true)?,
            memory_max_items: parse(
                "MEMORY_MAX_ITEMS",
                get("MEMORY_MAX_ITEMS"),
                crate::memory::DEFAULT_MAX_ITEMS,
            )?,
            memory_extract: flag("MEMORY_EXTRACT", true)?,
            memory_experience: flag("MEMORY_EXPERIENCE", true)?,
            memory_consolidate: flag("MEMORY_CONSOLIDATE", true)?,
            memory_consolidate_after: parse("MEMORY_CONSOLIDATE_AFTER", get("MEMORY_CONSOLIDATE_AFTER"), 5u32)?,
            memory_recall_tokens: parse("MEMORY_RECALL_TOKENS", get("MEMORY_RECALL_TOKENS"), 600usize)?,
            records: flag("RECORDS", true)?,
            actions: flag("ACTIONS", true)?,
            skills: flag("SKILLS", true)?,
            skills_dir: get("SKILLS_DIR").filter(|d| !d.trim().is_empty()).map(|d| absolute(PathBuf::from(d))),
            records_import_attachments: flag("RECORDS_IMPORT_ATTACHMENTS", true)?,
            records_max_sets: parse(
                "RECORDS_MAX_SETS",
                get("RECORDS_MAX_SETS"),
                crate::records::DEFAULT_MAX_SETS,
            )?,
            records_max_items: parse(
                "RECORDS_MAX_ITEMS",
                get("RECORDS_MAX_ITEMS"),
                crate::records::DEFAULT_MAX_ITEMS,
            )?,
            google_oauth,
            google,
            google_api_ignored,
            google_drive_mcp_url,
            google_drive_download,
            mcp_servers,
            api_keys,
            admin_keys,
            service_keys,
            secret_key,
            vault_keys: VaultKeys::default(),
            unlock_file: get("CEDAR_UNLOCK_FILE").map(|v| v.trim().into()),
            encrypted_workspace_size: {
                let size = get("ENCRYPTED_WORKSPACE_SIZE").unwrap_or_else(|| "2g".into());
                let size = size.trim().to_ascii_lowercase();
                let digits = size.trim_end_matches(['k', 'm', 'g']);
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) || size.len() - digits.len() > 1 {
                    anyhow::bail!("ENCRYPTED_WORKSPACE_SIZE must be a size such as 2g or 512m, not {size:?}");
                }
                size
            },
            database_url: get("DATABASE_URL").unwrap_or_else(|| "sqlite://cedar.db".into()),
            bind_addr: parse(
                "BIND_ADDR",
                get("BIND_ADDR"),
                "127.0.0.1:8080".parse().unwrap(),
            )
            .context("BIND_ADDR")?,

            default_system_prompt: get("SYSTEM_PROMPT")
                .unwrap_or_else(|| DEFAULT_SYSTEM_PROMPT.into()),
            default_locale: match get("DEFAULT_LOCALE") {
                None => "en".into(),
                Some(v) => crate::locale::normalize(&v)
                    .map_err(|e| anyhow!("invalid DEFAULT_LOCALE: {e}"))?,
            },
            default_timezone: match get("DEFAULT_TIMEZONE") {
                None => None,
                Some(v) if v.trim().is_empty() => None,
                Some(v) => Some(
                    crate::timezone::normalize(&v)
                        .map_err(|e| anyhow!("invalid DEFAULT_TIMEZONE: {e}"))?,
                ),
            },
            max_turns_cap: parse("MAX_TURNS_CAP", get("MAX_TURNS_CAP"), 25)?,

            max_concurrent_runs: parse("MAX_CONCURRENT_RUNS", get("MAX_CONCURRENT_RUNS"), 4)?,
            max_active_runs_per_key: parse(
                "MAX_ACTIVE_RUNS_PER_KEY",
                get("MAX_ACTIVE_RUNS_PER_KEY"),
                2,
            )?,
            run_timeout: Duration::from_secs(parse(
                "RUN_TIMEOUT_SECS",
                get("RUN_TIMEOUT_SECS"),
                600,
            )?),
            tool_timeout: Duration::from_secs(parse(
                "TOOL_TIMEOUT_SECS",
                get("TOOL_TIMEOUT_SECS"),
                60,
            )?),
            tool_output_max_bytes: parse(
                "TOOL_OUTPUT_MAX_BYTES",
                get("TOOL_OUTPUT_MAX_BYTES"),
                32 * 1024,
            )?,
            pdf_preview_pages: parse("PDF_PREVIEW_PAGES", get("PDF_PREVIEW_PAGES"), 10)?,
            workspace_ttl: Duration::from_secs(parse(
                "WORKSPACE_TTL_SECS",
                get("WORKSPACE_TTL_SECS"),
                24 * 3600,
            )?),
            webhook_allow_private: flag("WEBHOOK_ALLOW_PRIVATE", false)?,
            webhook_retry: Duration::from_secs(parse(
                "WEBHOOK_RETRY_SECS",
                get("WEBHOOK_RETRY_SECS"),
                5,
            )?),
            plan: match get("PLAN") {
                None => PlanMode::Off,
                Some(v) => PlanMode::parse(&v)
                    .ok_or_else(|| anyhow!("invalid PLAN={v:?}: use off, on, auto or tool"))?,
            },
            plan_confirm: match get("PLAN_CONFIRM") {
                None => PlanConfirm::Auto,
                Some(v) => PlanConfirm::parse(&v)
                    .ok_or_else(|| anyhow!("invalid PLAN_CONFIRM={v:?}: use auto or always"))?,
            },
            tool_approvals: Rules::parse(&get("TOOL_APPROVALS").unwrap_or_default())?,
            tools_registry_url: get("TOOLS_REGISTRY_URL")
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty()),
            approval_timeout: Duration::from_secs(parse(
                "APPROVAL_TIMEOUT_SECS",
                get("APPROVAL_TIMEOUT_SECS"),
                300,
            )?),
            always_allow_after: parse("ALWAYS_ALLOW_AFTER", get("ALWAYS_ALLOW_AFTER"), 3)?,

            sandbox: SandboxConfig {
                openshell_bin: get("OPENSHELL_BIN").unwrap_or_else(|| "openshell".into()),
                openshell_workspace: get("OPENSHELL_WORKSPACE").unwrap_or_else(|| "default".into()),
                docker_bin: docker_bin.clone(),
                image: get("SANDBOX_IMAGE").unwrap_or_else(|| "cedar-sandbox:latest".into()),
                policy: sandbox_policy(&get)?.unwrap_or_else(Policy::offline),
                openshell_policy: sandbox_policy(&get)?.unwrap_or_else(Policy::packages),
                network: get("SANDBOX_NETWORK")
                    .filter(|n| n.trim() != "none")
                    .unwrap_or_else(|| "bridge".into()),
                memory: get("SANDBOX_MEMORY").unwrap_or_else(|| "512m".into()),
                cpus: get("SANDBOX_CPUS").unwrap_or_else(|| "1".into()),
                tools_dir: get("TOOLS_DIR").map(|d| absolute(PathBuf::from(d))),
                tools_network: get("TOOLS_NETWORK").unwrap_or_else(|| "bridge".into()),
            },
            browser: BrowserConfig {
                enabled: flag("BROWSER", false)?,
                docker_bin: docker_bin.clone(),
                image: get("BROWSER_IMAGE").unwrap_or_else(|| "cedar-browser:latest".into()),
                network: get("BROWSER_NETWORK").unwrap_or_else(|| "bridge".into()),
                memory: get("BROWSER_MEMORY").unwrap_or_else(|| "1g".into()),
                cpus: get("BROWSER_CPUS").unwrap_or_else(|| "1".into()),
            },
            computer: ComputerConfig {
                enabled: flag("COMPUTER", false)?,
                // The user's own computer where this cedar can drive it (and they allow each
                // call); a desktop in a container where it can't.
                runtime: match get("COMPUTER_RUNTIME") {
                    None if cfg!(feature = "native-computer") => ComputerRuntime::Native,
                    None => ComputerRuntime::Docker,
                    Some(name) => ComputerRuntime::parse(name.trim()).ok_or_else(|| {
                        anyhow!("COMPUTER_RUNTIME must be docker or native, not {name:?}")
                    })?,
                },
                docker_bin,
                image: get("COMPUTER_IMAGE").unwrap_or_else(|| "cedar-computer:latest".into()),
                network: get("COMPUTER_NETWORK").unwrap_or_else(|| "bridge".into()),
                memory: get("COMPUTER_MEMORY").unwrap_or_else(|| "2g".into()),
                cpus: get("COMPUTER_CPUS").unwrap_or_else(|| "2".into()),
                width: computer_screen.0,
                height: computer_screen.1,
            },
        };
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<()> {
        if self.max_turns_cap == 0 {
            bail!("MAX_TURNS_CAP must be at least 1");
        }
        if self.max_concurrent_runs == 0 {
            bail!("MAX_CONCURRENT_RUNS must be at least 1");
        }
        if self.max_active_runs_per_key < 1 {
            bail!("MAX_ACTIVE_RUNS_PER_KEY must be at least 1");
        }
        if self.memory_max_items == 0 {
            bail!("MEMORY_MAX_ITEMS must be at least 1; use MEMORY=off to turn memory off");
        }
        if self.memory_consolidate_after == 0 {
            bail!("MEMORY_CONSOLIDATE_AFTER must be at least 1; use MEMORY_CONSOLIDATE=off to turn the pass off");
        }
        if self.records_max_sets == 0 || self.records_max_items == 0 {
            bail!("RECORDS_MAX_SETS and RECORDS_MAX_ITEMS must be at least 1; use RECORDS=off to turn records off");
        }
        if self.workspace_ttl.is_zero() {
            bail!("WORKSPACE_TTL_SECS must be at least 1");
        }
        if let Some(url) = &self.tools_registry_url {
            let parsed = reqwest::Url::parse(url)
                .map_err(|e| anyhow!("TOOLS_REGISTRY_URL is not a URL: {e}"))?;
            if !matches!(parsed.scheme(), "https" | "http") {
                bail!("TOOLS_REGISTRY_URL must be an http(s) URL");
            }
        }
        if let Some(url) = &self.searxng_url {
            let parsed =
                reqwest::Url::parse(url).map_err(|e| anyhow!("SEARXNG_URL is not a URL: {e}"))?;
            if !matches!(parsed.scheme(), "https" | "http") {
                bail!("SEARXNG_URL must be the http(s) address of a SearXNG instance, such as http://localhost:8888");
            }
        }
        if self.tool_timeout.is_zero() {
            bail!("TOOL_TIMEOUT_SECS must be at least 1");
        }
        if self.approval_timeout.is_zero() {
            bail!("APPROVAL_TIMEOUT_SECS must be at least 1");
        }
        crate::openshell::memory_quantity(&self.sandbox.memory)
            .map_err(|e| anyhow!("SANDBOX_MEMORY: {e}"))?;
        if self.browser.enabled && self.browser.network == "none" {
            bail!("BROWSER_NETWORK=none leaves the browser without internet access; use a network that has it");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn defaults_and_required() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a, b ,,")])).unwrap();
        assert_eq!(cfg.api_keys, ["a", "b"]);
        assert_eq!(cfg.sandbox.policy.name, "offline");
        assert_eq!(cfg.sandbox.openshell_bin, "openshell");
        assert_eq!(cfg.sandbox.openshell_workspace, "default");
        assert_eq!(cfg.sandbox.docker_bin, "docker");
        assert_eq!(cfg.browser.docker_bin, "docker");
        assert_eq!(cfg.max_turns_cap, 25);
        assert_eq!(cfg.workspace_ttl, Duration::from_secs(86_400));
        assert!(cfg.web_fetch);
        assert!(!cfg.web_fetch_allow_private);
    }

    #[test]
    fn the_sandbox_policy_and_docker_networks_are_chosen() {
        let with = |pairs: &[(&str, &str)]| {
            let mut all = vec![("CEDAR_API_KEYS", "a")];
            all.extend_from_slice(pairs);
            Config::from_lookup(lookup(&all))
        };
        assert_eq!(
            with(&[("SANDBOX_POLICY", "packages")])
                .unwrap()
                .sandbox
                .policy
                .name,
            "packages"
        );
        assert_eq!(
            with(&[("SANDBOX_NETWORK", "none")])
                .unwrap()
                .sandbox
                .policy
                .name,
            "offline"
        );
        // Any network means `packages`: the registries on OpenShell, that network on Docker.
        let cfg = with(&[("SANDBOX_NETWORK", "cedar-net")]).unwrap();
        assert_eq!(cfg.sandbox.policy.name, "packages");
        assert_eq!(cfg.sandbox.docker_network(), "cedar-net");
        let cfg = with(&[]).unwrap();
        assert_eq!(cfg.sandbox.docker_network(), "none");
        // Unset, OpenShell reaches the package registries (only from Python and Node.js), and
        // Docker, which can't tell programs apart, nothing.
        assert_eq!(cfg.sandbox.policy.name, "offline");
        assert_eq!(cfg.sandbox.openshell_policy.name, "packages");
        // Said outright, both runtimes follow it.
        let cfg = with(&[("SANDBOX_POLICY", "offline")]).unwrap();
        assert_eq!(cfg.sandbox.openshell_policy.name, "offline");
        let cfg = with(&[("SANDBOX_NETWORK", "none")]).unwrap();
        assert_eq!(cfg.sandbox.openshell_policy.name, "offline");
        assert_eq!(cfg.sandbox.tools_network, "bridge");
        let cfg = with(&[("SANDBOX_POLICY", "packages")]).unwrap();
        assert_eq!(cfg.sandbox.docker_network(), "bridge");
        // SANDBOX_POLICY wins over the old setting.
        let cfg = with(&[("SANDBOX_POLICY", "offline"), ("SANDBOX_NETWORK", "bridge")]).unwrap();
        assert_eq!(cfg.sandbox.policy.name, "offline");
        let err = with(&[("SANDBOX_POLICY", "/no/such/policy.json")]).unwrap_err();
        assert!(format!("{err:#}").contains("SANDBOX_POLICY"), "{err:#}");
        let cfg = with(&[
            ("OPENSHELL_BIN", "/opt/openshell/bin/openshell"),
            ("OPENSHELL_WORKSPACE", "cedar"),
        ])
        .unwrap();
        assert_eq!(cfg.sandbox.openshell_bin, "/opt/openshell/bin/openshell");
        assert_eq!(cfg.sandbox.openshell_workspace, "cedar");
        let err = with(&[("SANDBOX_MEMORY", "lots")]).unwrap_err();
        assert!(err.to_string().contains("SANDBOX_MEMORY"), "{err}");
    }

    #[test]
    fn web_fetch_flags_parse_on_and_off() {
        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("WEB_FETCH", "Off"),
            ("WEB_FETCH_ALLOW_PRIVATE", "true"),
        ]))
        .unwrap();
        assert!(!cfg.web_fetch);
        assert!(cfg.web_fetch_allow_private);
        let err = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("WEB_FETCH", "maybe")]))
            .unwrap_err();
        assert!(err.to_string().contains("WEB_FETCH"), "{err}");
    }

    #[test]
    fn weather_is_on_by_default_and_points_at_open_meteo() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        assert!(cfg.weather && cfg.maps);
        assert_eq!(cfg.weather_base_url, DEFAULT_WEATHER_BASE_URL);
        assert_eq!(
            cfg.weather_geocoding_base_url,
            DEFAULT_WEATHER_GEOCODING_BASE_URL
        );
    }

    #[test]
    fn weather_settings_come_from_the_environment() {
        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("WEATHER", "off"),
            ("WEATHER_BASE_URL", "http://localhost:9999/forecast"),
            ("WEATHER_GEOCODING_BASE_URL", "http://localhost:9999/geo"),
        ]))
        .unwrap();
        assert!(!cfg.weather);
        assert_eq!(cfg.weather_base_url, "http://localhost:9999/forecast");
        assert_eq!(cfg.weather_geocoding_base_url, "http://localhost:9999/geo");
        let err = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("WEATHER", "maybe")]))
            .unwrap_err();
        assert!(err.to_string().contains("WEATHER"), "{err}");
    }

    #[test]
    fn maps_can_be_turned_off() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("MAPS", "off")])).unwrap();
        assert!(!cfg.maps);
        let err =
            Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("MAPS", "maybe")])).unwrap_err();
        assert!(err.to_string().contains("MAPS"), "{err}");
    }

    #[test]
    fn recipes_are_on_by_default_and_can_be_turned_off() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        assert!(cfg.recipes);
        assert_eq!(cfg.recipe_wikipedia_url, DEFAULT_RECIPE_WIKIPEDIA_URL);
        assert_eq!(cfg.recipe_commons_url, DEFAULT_RECIPE_COMMONS_URL);
        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("RECIPES", "off"),
            ("RECIPE_WIKIPEDIA_URL", "http://localhost:9999/wiki"),
            ("RECIPE_COMMONS_URL", "http://localhost:9999/commons"),
        ]))
        .unwrap();
        assert!(!cfg.recipes);
        assert_eq!(cfg.recipe_wikipedia_url, "http://localhost:9999/wiki");
        assert_eq!(cfg.recipe_commons_url, "http://localhost:9999/commons");
    }

    #[test]
    fn trip_planning_is_on_by_default_and_its_servers_can_be_moved() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        assert!(cfg.transit);
        assert_eq!(cfg.transit_base_url, DEFAULT_TRANSIT_BASE_URL);
        assert_eq!(cfg.driving_base_url, DEFAULT_DRIVING_BASE_URL);
        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("TRANSIT", "off"),
            ("TRANSIT_BASE_URL", "http://localhost:9999/motis"),
            ("DRIVING_BASE_URL", "http://localhost:9999/osrm"),
        ]))
        .unwrap();
        assert!(!cfg.transit);
        assert_eq!(cfg.transit_base_url, "http://localhost:9999/motis");
        assert_eq!(cfg.driving_base_url, "http://localhost:9999/osrm");
        let err = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("TRANSIT", "maybe")]))
            .unwrap_err();
        assert!(err.to_string().contains("TRANSIT"), "{err}");
    }

    #[test]
    fn stocks_are_on_by_default_and_their_apis_can_be_moved() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        assert!(cfg.stocks);
        assert_eq!(cfg.stocks_chart_url, DEFAULT_STOCKS_CHART_URL);
        assert_eq!(cfg.stocks_news_url, DEFAULT_STOCKS_NEWS_URL);
        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("STOCKS", "off"),
            ("STOCKS_CHART_URL", "http://localhost:9999/chart"),
            ("STOCKS_NEWS_URL", "http://localhost:9999/search"),
        ]))
        .unwrap();
        assert!(!cfg.stocks);
        assert_eq!(cfg.stocks_chart_url, "http://localhost:9999/chart");
        assert_eq!(cfg.stocks_news_url, "http://localhost:9999/search");
    }

    #[test]
    fn flight_search_needs_a_key_and_its_api_can_be_moved() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        assert!(cfg.flights);
        assert_eq!(cfg.serpapi_api_key, None);
        assert_eq!(cfg.flights_api_url, DEFAULT_FLIGHTS_API_URL);
        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("FLIGHTS", "off"),
            ("SERPAPI_API_KEY", " serp-secret "),
            ("FLIGHTS_API_URL", "http://localhost:9999/serpapi"),
        ]))
        .unwrap();
        assert!(!cfg.flights);
        assert_eq!(cfg.serpapi_api_key.as_deref(), Some("serp-secret"));
        assert_eq!(cfg.flights_api_url, "http://localhost:9999/serpapi");
    }

    #[test]
    fn slack_needs_a_token_and_its_api_can_be_moved() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        assert!(cfg.slack);
        assert_eq!(cfg.slack_bot_token, None);
        assert_eq!(cfg.slack_api_url, DEFAULT_SLACK_API_URL);
        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("SLACK", "off"),
            ("SLACK_BOT_TOKEN", " xoxb-secret "),
            ("SLACK_API_URL", "http://localhost:9999/api"),
        ]))
        .unwrap();
        assert!(!cfg.slack);
        assert_eq!(cfg.slack_bot_token.as_deref(), Some("xoxb-secret"));
        assert_eq!(cfg.slack_api_url, "http://localhost:9999/api");
    }

    #[test]
    fn a_slack_app_needs_its_secret_and_the_secret_key() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap().slack_mcp;
        assert_eq!((cfg.url.as_str(), &cfg.client), (DEFAULT_SLACK_MCP_URL, &None));
        assert!(cfg.tools.iter().any(|t| t == "read_channel"), "{:?}", cfg.tools);
        assert!(!cfg.tools.iter().chain(&cfg.scopes).any(|t| t.contains(char::is_whitespace)));
        // Nothing that only tools left out need.
        assert!(!cfg.scopes.iter().any(|s| s.contains("canvas") || s.contains("files") || s.contains("email")));
        let key = "ab".repeat(32);
        let app = [("CEDAR_API_KEYS", "a"), ("SLACK_CLIENT_ID", "1.2"), ("SLACK_CLIENT_SECRET", " s3cret "), ("CEDAR_SECRET_KEY", key.as_str())];
        let cfg = Config::from_lookup(lookup(&app)).unwrap().slack_mcp;
        assert_eq!(cfg.client, Some(SlackClientConfig { client_id: "1.2".into(), client_secret: "s3cret".into() }));
        assert!(!format!("{cfg:?}").contains("s3cret"));
        assert!(Config::from_lookup(lookup(&app[..3])).is_err(), "no CEDAR_SECRET_KEY");
        assert!(Config::from_lookup(lookup(&[app[0], app[1], app[3]])).is_err(), "no client secret");
        assert!(Config::from_lookup(lookup(&[app[0], ("SLACK_MCP_URL", "mcp.slack.com")])).is_err());
    }

    #[test]
    fn product_search_needs_a_key_and_its_api_can_be_moved() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        assert!(cfg.products);
        assert_eq!(cfg.bestbuy_api_key, None);
        assert_eq!(cfg.products_api_url, DEFAULT_PRODUCTS_API_URL);
        let blank =
            Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("BESTBUY_API_KEY", " ")]))
                .unwrap();
        assert_eq!(blank.bestbuy_api_key, None, "a blank key is no key");
        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("PRODUCTS", "off"),
            ("BESTBUY_API_KEY", " bb-secret "),
            ("PRODUCTS_API_URL", "http://localhost:9999/products"),
        ]))
        .unwrap();
        assert!(!cfg.products);
        assert_eq!(cfg.bestbuy_api_key.as_deref(), Some("bb-secret"));
        assert_eq!(cfg.products_api_url, "http://localhost:9999/products");
        let err = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("PRODUCTS", "maybe")]))
            .unwrap_err();
        assert!(err.to_string().contains("PRODUCTS"), "{err}");
    }

    #[test]
    fn clarifying_questions_are_on_by_default_and_can_be_turned_off() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        assert!(cfg.ask_user);
        let cfg =
            Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("ASK_USER", "off")])).unwrap();
        assert!(!cfg.ask_user);
    }

    #[test]
    fn memory_is_on_by_default_with_a_cap() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        assert!(cfg.memory);
        assert!(cfg.memory_extract);
        assert_eq!(cfg.memory_max_items, 500);
        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("MEMORY", "off"),
            ("MEMORY_EXTRACT", "off"),
            ("MEMORY_MAX_ITEMS", "50"),
        ]))
        .unwrap();
        assert!(!cfg.memory);
        assert!(!cfg.memory_extract);
        assert_eq!(cfg.memory_max_items, 50);
        let err =
            Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("MEMORY_MAX_ITEMS", "0")]))
                .unwrap_err();
        assert!(err.to_string().contains("MEMORY_MAX_ITEMS"), "{err}");
    }

    #[test]
    fn webhook_settings_have_safe_defaults() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        assert!(!cfg.webhook_allow_private);
        assert_eq!(cfg.webhook_retry, Duration::from_secs(5));
        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("WEBHOOK_ALLOW_PRIVATE", "on"),
            ("WEBHOOK_RETRY_SECS", "0"),
        ]))
        .unwrap();
        assert!(cfg.webhook_allow_private);
        assert_eq!(cfg.webhook_retry, Duration::ZERO);
        let err = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("WEBHOOK_RETRY_SECS", "soon")]))
            .unwrap_err();
        assert!(err.to_string().contains("WEBHOOK_RETRY_SECS"), "{err}");
    }

    #[test]
    fn brave_search_is_off_unless_a_key_is_set() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        assert_eq!(cfg.brave_api_key, None);
        assert_eq!(cfg.brave_base_url, DEFAULT_BRAVE_BASE_URL);

        let blank =
            Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("BRAVE_API_KEY", "  ")]))
                .unwrap();
        assert_eq!(blank.brave_api_key, None);
    }

    #[test]
    fn brave_settings_come_from_the_environment() {
        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("BRAVE_API_KEY", " BSA-secret "),
            ("BRAVE_API_BASE_URL", "http://localhost:9999/search"),
        ]))
        .unwrap();
        assert_eq!(cfg.brave_api_key.as_deref(), Some("BSA-secret"));
        assert_eq!(cfg.brave_base_url, "http://localhost:9999/search");
    }

    #[test]
    fn a_searxng_instance_is_an_http_address_from_the_environment() {
        let cfg = |url: &str| Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("SEARXNG_URL", url)]));
        assert_eq!(Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap().searxng_url, None);
        assert_eq!(cfg("  ").unwrap().searxng_url, None);
        assert_eq!(
            cfg(" http://localhost:8888 ").unwrap().searxng_url.as_deref(),
            Some("http://localhost:8888")
        );
        for wrong in ["localhost:8888", "ftp://search.example", "http//search.example"] {
            let err = cfg(wrong).unwrap_err();
            assert!(err.to_string().contains("SEARXNG_URL"), "{wrong}: {err}");
        }
    }

    #[test]
    fn linkup_settings_come_from_the_environment() {
        let unset = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        assert_eq!(unset.linkup_api_key, None);
        assert_eq!(unset.linkup_base_url, DEFAULT_LINKUP_BASE_URL);

        let blank = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("LINKUP_API_KEY", "  ")]));
        assert_eq!(blank.unwrap().linkup_api_key, None);

        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("LINKUP_API_KEY", " linkup-secret "),
            ("LINKUP_API_BASE_URL", "http://localhost:9999/search"),
        ]))
        .unwrap();
        assert_eq!(cfg.linkup_api_key.as_deref(), Some("linkup-secret"));
        assert_eq!(cfg.linkup_base_url, "http://localhost:9999/search");
    }

    #[test]
    fn the_computer_is_off_unless_enabled() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        assert!(!cfg.computer.enabled);
        assert_eq!(cfg.computer.image, "cedar-computer:latest");
        assert_eq!((cfg.computer.width, cfg.computer.height), (1280, 800));
        assert!(cfg.computer.online());

        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("COMPUTER", "on"),
            ("COMPUTER_IMAGE", "my-computer:2"),
            ("COMPUTER_NETWORK", "none"),
            ("COMPUTER_SCREEN", "1024x768"),
            ("DOCKER_BIN", "/opt/homebrew/bin/docker"),
        ]))
        .unwrap();
        assert!(cfg.computer.enabled);
        assert_eq!(cfg.computer.image, "my-computer:2");
        assert!(!cfg.computer.online(), "a desktop may be kept offline");
        assert_eq!((cfg.computer.width, cfg.computer.height), (1024, 768));
        assert_eq!(cfg.computer.docker_bin, "/opt/homebrew/bin/docker");

        let said = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("COMPUTER_RUNTIME", "docker")])).unwrap();
        assert_eq!(said.computer.runtime, ComputerRuntime::Docker, "said outright");
        // Unset, it is the user's own computer where this build can drive it.
        let unset = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        let preferred = if cfg!(feature = "native-computer") { ComputerRuntime::Native } else { ComputerRuntime::Docker };
        assert_eq!(unset.computer.runtime, preferred);
        let err = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("COMPUTER_RUNTIME", "vm")]))
            .unwrap_err();
        assert!(err.to_string().contains("COMPUTER_RUNTIME"), "{err}");
        // Naming the runtime turns nothing on. A cedar built without the driver still starts
        // with it turned on: runs then get the desktop in a container (see `Computers`).
        let named = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("COMPUTER_RUNTIME", "native")]))
            .unwrap();
        assert!(named.computer.native() && !named.computer.enabled);
        let on = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("COMPUTER", "on"),
            ("COMPUTER_RUNTIME", "native"),
        ]))
        .unwrap();
        assert!(on.computer.native() && on.computer.enabled);

        for bad in ["1280", "1280x", "axb", "100x100", "9000x800"] {
            let err = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("COMPUTER_SCREEN", bad)]))
                .unwrap_err();
            assert!(err.to_string().contains("COMPUTER_SCREEN"), "{bad}: {err}");
        }
    }

    #[test]
    fn the_browser_is_off_unless_enabled() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        assert!(!cfg.browser.enabled);
        assert_eq!(cfg.browser.image, "cedar-browser:latest");
        assert_eq!(cfg.browser.network, "bridge");

        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("BROWSER", "on"),
            ("BROWSER_IMAGE", "my-browser:2"),
            ("BROWSER_NETWORK", "cedar-web"),
            ("BROWSER_MEMORY", "2g"),
        ]))
        .unwrap();
        assert!(cfg.browser.enabled);
        assert_eq!(cfg.browser.image, "my-browser:2");
        assert_eq!(cfg.browser.network, "cedar-web");
        assert_eq!(cfg.browser.memory, "2g");

        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("DOCKER_BIN", "/opt/homebrew/bin/docker"),
        ]))
        .unwrap();
        assert_eq!(cfg.sandbox.docker_bin, "/opt/homebrew/bin/docker");
        assert_eq!(cfg.browser.docker_bin, "/opt/homebrew/bin/docker");

        let err = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("BROWSER", "on"),
            ("BROWSER_NETWORK", "none"),
        ]))
        .unwrap_err();
        assert!(err.to_string().contains("BROWSER_NETWORK"), "{err}");
    }

    #[test]
    fn gmail_and_calendar_are_on_unless_turned_off_but_need_a_client() {
        // On by default, so a client saved through the API is enough; without one in the
        // environment there is no client here.
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        let servers: Vec<&str> = cfg.mcp_servers.iter().map(|s| s.prefix.as_str()).collect();
        assert_eq!(servers, ["gmail", "calendar", "drive", "sheets", "slides", "tasks"]);
        assert_eq!(cfg.google_drive_download.as_deref(), Some(DEFAULT_DRIVE_API_URL));
        assert!(cfg.google_oauth.is_none());
        assert_eq!(cfg.google.auth_url, DEFAULT_GOOGLE_AUTH_URL);
        assert!(cfg.google.scopes.iter().any(|s| s == "email"));

        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("GMAIL", "off"),
            ("CALENDAR", "off"),
            ("DRIVE", "off"),
            ("SHEETS", "off"),
            ("SLIDES", "off"),
            ("TASKS", "off"),
        ]))
        .unwrap();
        assert!(cfg.google_drive_download.is_none());
        assert!(cfg.mcp_servers.is_empty());

        let client = cfg.google.client("id".into(), "secret".into());
        assert_eq!(client.client_id, "id");
        assert_eq!(client.token_url, DEFAULT_GOOGLE_TOKEN_URL);
        assert!(client.refresh_token.is_none());
    }

    #[test]
    fn a_google_client_in_the_environment_needs_a_token_or_the_secret_key() {
        let err = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("GOOGLE_CLIENT_ID", "id"),
            ("GOOGLE_CLIENT_SECRET", "secret"),
        ]))
        .unwrap_err();
        assert!(err.to_string().contains("GOOGLE_REFRESH_TOKEN"), "{err}");

        // With a secret key the account can be connected later, from the chat UI.
        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("GOOGLE_CLIENT_ID", "id"),
            ("GOOGLE_CLIENT_SECRET", "secret"),
            ("CEDAR_SECRET_KEY", &"ab".repeat(32)),
        ]))
        .unwrap();
        assert!(cfg.google_oauth.unwrap().refresh_token.is_none());

        // Half a client, or a token without one, is a mistake.
        for pairs in [
            vec![("CEDAR_API_KEYS", "a"), ("GOOGLE_CLIENT_ID", "id")],
            vec![("CEDAR_API_KEYS", "a"), ("GOOGLE_CLIENT_SECRET", "s")],
            vec![("CEDAR_API_KEYS", "a"), ("GOOGLE_REFRESH_TOKEN", "t")],
        ] {
            let err = Config::from_lookup(lookup(&pairs)).unwrap_err();
            assert!(err.to_string().contains("GOOGLE_CLIENT_ID"), "{err}");
        }
    }

    #[test]
    fn admin_keys_and_the_secret_key() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a")])).unwrap();
        assert!(cfg.admin_keys.is_empty());
        assert!(cfg.secret_key.is_none());

        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a,b"),
            ("CEDAR_ADMIN_KEYS", "b"),
            ("CEDAR_SECRET_KEY", &"0f".repeat(32)),
        ]))
        .unwrap();
        assert_eq!(cfg.admin_keys, ["b"]);
        assert_eq!(cfg.secret_key, Some([0x0f; 32]));

        let err = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("CEDAR_ADMIN_KEYS", "z"),
        ]))
        .unwrap_err();
        assert!(err.to_string().contains("CEDAR_ADMIN_KEYS"), "{err}");

        assert!(cfg.service_keys.is_empty());
        let cfg = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a,b"),
            ("CEDAR_SERVICE_KEYS", "a"),
        ]))
        .unwrap();
        assert_eq!(cfg.service_keys, ["a"]);
        let err = Config::from_lookup(lookup(&[
            ("CEDAR_API_KEYS", "a"),
            ("CEDAR_SERVICE_KEYS", "z"),
        ]))
        .unwrap_err();
        assert!(err.to_string().contains("CEDAR_SERVICE_KEYS"), "{err}");
        for bad in ["abc", &"zz".repeat(32), &"ab".repeat(31)] {
            let err = Config::from_lookup(lookup(&[
                ("CEDAR_API_KEYS", "a"),
                ("CEDAR_SECRET_KEY", bad),
            ]))
            .unwrap_err();
            assert!(err.to_string().contains("CEDAR_SECRET_KEY"), "{err}");
        }
    }

    #[test]
    fn gmail_and_calendar_settings_come_from_the_environment() {
        let google = [
            ("CEDAR_API_KEYS", "a"),
            ("GOOGLE_CLIENT_ID", "id"),
            ("GOOGLE_CLIENT_SECRET", "secret"),
            ("GOOGLE_REFRESH_TOKEN", " refresh "),
        ];
        let cfg = Config::from_lookup(lookup(
            &[&google[..], &[("GMAIL", "on"), ("CALENDAR", "on")]].concat(),
        ))
        .unwrap();
        let oauth = cfg.google_oauth.as_ref().unwrap();
        assert_eq!(oauth.refresh_token.as_deref(), Some("refresh"));
        assert_eq!(oauth.auth_url, DEFAULT_GOOGLE_AUTH_URL);
        assert!(oauth.scopes.iter().any(|s| s == "email"));
        assert!(oauth
            .scopes
            .contains(&"https://www.googleapis.com/auth/gmail.readonly".to_string()));
        assert_eq!(oauth.token_url, DEFAULT_GOOGLE_TOKEN_URL);
        assert!(!format!("{oauth:?}").contains("secret"));
        // Google's MCP servers; only saving a Drive file asks its REST API.
        let split = |s: &str| s.split(',').map(String::from).collect::<Vec<_>>();
        let mcp = |prefix: &str, url: &str, tools: &str| McpServerConfig { prefix: prefix.into(), url: url.into(), tools: split(tools) };
        let with = |extra: &[(&'static str, &'static str)]| Config::from_lookup(lookup(&[&google[..], extra].concat()));
        let servers = [
            mcp("gmail", DEFAULT_GMAIL_MCP_URL, DEFAULT_GMAIL_TOOLS),
            mcp("calendar", DEFAULT_CALENDAR_MCP_URL, DEFAULT_CALENDAR_TOOLS),
            mcp("drive", DEFAULT_DRIVE_MCP_URL, "search_files,get_file,read_document"),
            mcp("sheets", DEFAULT_SHEETS_MCP_URL, DEFAULT_SHEETS_TOOLS),
            mcp("slides", DEFAULT_SLIDES_MCP_URL, DEFAULT_SLIDES_TOOLS),
            mcp("tasks", DEFAULT_TASKS_MCP_URL, DEFAULT_TASKS_TOOLS),
        ];
        for cfg in [cfg, with(&[("GOOGLE_BACKEND", "mcp")]).unwrap()] {
            assert_eq!(cfg.google_drive_download.as_deref(), Some(DEFAULT_DRIVE_API_URL));
            assert_eq!(cfg.mcp_servers, servers);
            assert!(cfg.google_api_ignored.is_empty());
        }
        let cfg = with(&[("DRIVE_TOOLS", "search_files"), ("DRIVE_API_URL", "http://localhost:9999/drive/")]).unwrap();
        assert!(cfg.google_drive_download.is_none());
        let cfg = with(&[("DRIVE_API_URL", "http://localhost:9999/drive/")]).unwrap();
        assert_eq!(cfg.google_drive_download.as_deref(), Some("http://localhost:9999/drive"));

        // An environment that still asks for the REST APIs gets the MCP servers, and is told.
        let cfg = with(&[("GOOGLE_BACKEND", "api"), ("GMAIL_BACKEND", "API")]).unwrap();
        assert_eq!(cfg.mcp_servers, servers);
        assert_eq!(cfg.google_api_ignored, ["GOOGLE_BACKEND", "GMAIL_BACKEND"]);

        // `*` from before the MCP servers were the default doesn't start to mean sending mail.
        for extra in [&[("GMAIL_TOOLS", "*")][..], &[("GMAIL_TOOLS", "*"), ("GOOGLE_BACKEND", "api")]] {
            let cfg = with(extra).unwrap();
            assert!(cfg.mcp_servers[0].tools.iter().any(|t| t == "create_draft"));
            assert!(!cfg.mcp_servers[0].tools.iter().any(|t| t == "*"));
        }
        let cfg = with(&[("GMAIL_TOOLS", "*"), ("GMAIL_BACKEND", "mcp"), ("DRIVE_TOOLS", "*"), ("DRIVE_BACKEND", "mcp")]).unwrap();
        assert_eq!(cfg.mcp_servers[0].tools, ["*"]);
        assert_eq!((cfg.google_drive_download.is_some(), &cfg.mcp_servers[2].tools), (true, &split("*")));

        let cfg = Config::from_lookup(lookup(
            &[
                &google[..],
                &[
                    ("GMAIL", "off"),
                    ("CALENDAR", "on"),
                    ("DRIVE", "off"),
                    ("SHEETS", "off"),
                    ("SLIDES", "off"),
                    ("TASKS", "off"),
                    ("GOOGLE_BACKEND", "MCP"),
                    ("CALENDAR_MCP_URL", "http://localhost:9999/mcp"),
                    ("CALENDAR_TOOLS", "list_events, create_event"),
                    ("GOOGLE_TOKEN_URL", "http://localhost:9999/token"),
                ],
            ]
            .concat(),
        ))
        .unwrap();
        assert_eq!(cfg.mcp_servers.len(), 1);
        assert_eq!(cfg.mcp_servers[0].url, "http://localhost:9999/mcp");
        assert_eq!(cfg.mcp_servers[0].tools, ["list_events", "create_event"]);
        assert_eq!(
            cfg.google_oauth.unwrap().token_url,
            "http://localhost:9999/token"
        );

        let err = Config::from_lookup(lookup(
            &[&google[..], &[("GMAIL", "on"), ("GOOGLE_BACKEND", "rest")]].concat(),
        ))
        .unwrap_err();
        assert!(err.to_string().contains("GOOGLE_BACKEND"), "{err}");
    }

    #[test]
    fn missing_keys_fail_fast() {
        assert!(Config::from_lookup(lookup(&[])).is_err());
    }

    #[test]
    fn invalid_number_is_reported() {
        let err = Config::from_lookup(lookup(&[("CEDAR_API_KEYS", "a"), ("MAX_TURNS_CAP", "lots")]))
            .unwrap_err();
        assert!(err.to_string().contains("MAX_TURNS_CAP"));
    }

    #[test]
    fn an_mcp_servers_file_is_checked_like_the_api() {
        let none = |_: &str| None;
        let file = |url: &str, headers: serde_json::Value| {
            serde_json::json!({ "mcpServers": { "trk": { "url": url, "headers": headers } } }).to_string()
        };
        let private = file("https://10.0.0.5/mcp", serde_json::json!({}));
        assert!(parse_mcp_servers_file(&private, false, &none).is_err(), "a private IP literal");
        assert!(parse_mcp_servers_file(&private, true, &none).is_ok());
        let twice = file("https://mcp.example.com/mcp", serde_json::json!({ "Authorization": "a", "authorization": "b" }));
        let err = parse_mcp_servers_file(&twice, false, &none).unwrap_err();
        assert!(format!("{err:#}").contains("given twice"), "{err:#}");
    }
}
