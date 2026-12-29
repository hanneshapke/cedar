//! SQLite persistence for conversations and their turns.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow};
use sqlx::{Row, SqlitePool};
use std::str::FromStr;
use std::time::Duration;
use uuid::Uuid;

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn to_dt(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap_or_default()
}

/// Someone who uses this server. See `migrations/0016_users.sql`.
#[derive(Debug, Clone, Serialize)]
pub struct User {
    pub id: Uuid,
    pub name: String,
    /// Who the server belonged to before it had users: whoever presents `CHAT_ACCESS_TOKEN`.
    pub primary: bool,
    /// Whether the user has an access token of their own (never the token).
    pub has_token: bool,
    pub created_at: DateTime<Utc>,
}

fn user_from_row(r: &SqliteRow) -> Result<User> {
    Ok(User {
        id: Uuid::parse_str(r.try_get("id")?)?,
        name: r.try_get("name")?,
        primary: r.try_get::<i64, _>("is_primary")? != 0,
        has_token: r.try_get::<Option<String>, _>("token_sha256")?.is_some(),
        created_at: to_dt(r.try_get("created_at")?),
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct Conversation {
    pub id: Uuid,
    /// Whose it is. Not part of the API: a user only ever sees their own.
    #[serde(skip)]
    pub user_id: Uuid,
    pub title: Option<String>,
    /// The model (a cedar registry id) and reasoning level used most recently, so the pickers
    /// can restore them.
    pub model: Option<String>,
    pub reasoning: Option<String>,
    /// Set on conversations a schedule created; they are listed under it, not in the main list.
    pub schedule_id: Option<Uuid>,
    /// The tools this conversation uses instead of the default ones.
    pub tools: Option<Vec<String>>,
    /// A response finished (or failed) that nobody has looked at yet.
    pub unread: bool,
    /// The last response ended with a question (`ask_user`) that has not been answered.
    pub needs_answer: bool,
    /// When the user starred it; `None` when it is not starred.
    pub starred_at: Option<DateTime<Utc>>,
    /// A private conversation: in no list, search or inbox, kept out of memory, records and
    /// traces, announced nowhere, and deleted when the person leaves it.
    pub private: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A starred conversation as the Starred list shows it: scheduled runs' conversations carry the
/// title of the schedule they belong to.
#[derive(Debug, Clone, Serialize)]
pub struct StarredConversation {
    #[serde(flatten)]
    pub conversation: Conversation,
    pub schedule_title: Option<String>,
}

/// A conversation a search found, with the passage of a message that matched.
#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    #[serde(flatten)]
    pub conversation: Conversation,
    /// The schedule a scheduled run's conversation belongs to.
    pub schedule_title: Option<String>,
    /// An excerpt of the first message (the user's or cedar's) the search matched; `None` when
    /// only the title did.
    pub snippet: Option<String>,
}

/// The most words of a search that count; the rest are ignored.
const MAX_SEARCH_TERMS: usize = 8;
/// How much of a matching message a snippet shows before and after the match, in characters.
const SNIPPET_BEFORE: usize = 40;
const SNIPPET_AFTER: usize = 120;

/// The words of a search, lowercased: a conversation matches when it has every one of them.
pub fn search_terms(query: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    for word in query.split_whitespace() {
        let word = word.to_lowercase();
        if !terms.contains(&word) {
            terms.push(word);
        }
        if terms.len() == MAX_SEARCH_TERMS {
            break;
        }
    }
    terms
}

/// The `LIKE` patterns that find `term` anywhere in a text. SQLite's `LIKE` ignores the case of
/// ASCII letters only, so a term with other letters is also looked for in upper case and with a
/// capital first letter ("ärzte" finds "Ärzte" and "ÄRZTE").
fn like_patterns(term: &str) -> Vec<String> {
    let mut forms = vec![term.to_string()];
    if !term.is_ascii() {
        let mut chars = term.chars();
        let capitalized = chars.next().map(|c| c.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default();
        for form in [term.to_uppercase(), capitalized] {
            if !forms.contains(&form) {
                forms.push(form);
            }
        }
    }
    forms
        .iter()
        .map(|f| {
            let mut pattern = String::from("%");
            for c in f.chars() {
                if matches!(c, '%' | '_' | '\\') {
                    pattern.push('\\');
                }
                pattern.push(c);
            }
            pattern.push('%');
            pattern
        })
        .collect()
}

/// Where the earliest of `terms` (lowercase) starts in `text`, as a character index, whatever
/// the case of `text`.
fn find_term(text: &[char], terms: &[String]) -> Option<usize> {
    let lower: Vec<char> = text.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    terms
        .iter()
        .filter_map(|term| {
            let term: Vec<char> = term.chars().collect();
            lower.windows(term.len().max(1)).position(|w| w == term.as_slice())
        })
        .min()
}

/// The part of `text` around the first of `terms`, on one line, with "…" where it is cut off.
/// `None` when none of them is in it.
pub fn snippet(text: &str, terms: &[String]) -> Option<String> {
    // One line, so a match in a table or a list reads as a sentence.
    let chars: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    let at = find_term(&chars, terms)?;
    let mut start = at.saturating_sub(SNIPPET_BEFORE);
    // Start at a word rather than in the middle of one.
    if start > 0 {
        if let Some(space) = chars[start..at].iter().position(|c| *c == ' ') {
            start += space + 1;
        }
    }
    let end = (at + SNIPPET_AFTER).min(chars.len());
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    Some(out)
}

/// A browser that turned on Web Push: where its push service takes messages, and the keys
/// they are encrypted with (see `channels`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PushSubscription {
    pub id: Uuid,
    #[serde(skip)]
    pub endpoint: String,
    #[serde(skip)]
    pub p256dh: String,
    #[serde(skip)]
    pub auth: String,
    pub user_agent: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

fn push_subscription_from_row(r: &SqliteRow) -> Result<PushSubscription> {
    Ok(PushSubscription {
        id: Uuid::parse_str(r.try_get("id")?)?,
        endpoint: r.try_get("endpoint")?,
        p256dh: r.try_get("p256dh")?,
        auth: r.try_get("auth")?,
        user_agent: r.try_get("user_agent")?,
        created_at: to_dt(r.try_get("created_at")?),
        last_used_at: r.try_get::<Option<i64>, _>("last_used_at")?.map(to_dt),
    })
}

/// An iPhone that registered for push through the iOS app: the device token APNs gave it
/// (never shown to the page) and a name for Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApnsDevice {
    pub id: Uuid,
    #[serde(skip)]
    pub token: String,
    pub name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

fn apns_device_from_row(r: &SqliteRow) -> Result<ApnsDevice> {
    Ok(ApnsDevice {
        id: Uuid::parse_str(r.try_get("id")?)?,
        token: r.try_get("token")?,
        name: r.try_get("name")?,
        created_at: to_dt(r.try_get("created_at")?),
        last_used_at: r.try_get::<Option<i64>, _>("last_used_at")?.map(to_dt),
    })
}

/// An Android phone that registered for push through the Android app: `fcm` with the
/// registration token Firebase gave it, or `unifiedpush` with the endpoint URL its distributor
/// (ntfy, say) gave it. The token is never shown to the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AndroidDevice {
    pub id: Uuid,
    pub transport: String,
    #[serde(skip)]
    pub token: String,
    pub name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

fn android_device_from_row(r: &SqliteRow) -> Result<AndroidDevice> {
    Ok(AndroidDevice {
        id: Uuid::parse_str(r.try_get("id")?)?,
        transport: r.try_get("transport")?,
        token: r.try_get("token")?,
        name: r.try_get("name")?,
        created_at: to_dt(r.try_get("created_at")?),
        last_used_at: r.try_get::<Option<i64>, _>("last_used_at")?.map(to_dt),
    })
}

/// A finished response nobody has looked at, as the page's inbox lists it.
#[derive(Debug, Clone, Serialize)]
pub struct InboxItem {
    pub turn_id: Uuid,
    pub conversation_id: Uuid,
    pub title: Option<String>,
    pub schedule_id: Option<Uuid>,
    pub status: String,
    pub stop_reason: Option<String>,
    pub needs_answer: bool,
    pub finished_at: DateTime<Utc>,
}

/// What a turn's run waits on from the person while it goes: its plan to be agreed to
/// (`kind: plan`), or a risky call to be approved (`kind: approval`, keyed `approval:<id>`).
#[derive(Debug, Clone, Serialize)]
pub struct Wait {
    pub kind: String,
    pub key: String,
    pub reason: Option<String>,
    /// A plan's steps, `[{id, title}]`, as cedar proposed them.
    pub steps: Option<Value>,
    pub since: DateTime<Utc>,
}

/// The agent a timeline turn is a run of.
#[derive(Debug, Clone, Serialize)]
pub struct TimelineAgent {
    pub id: Uuid,
    pub title: String,
    pub trigger_kind: String,
}

/// A turn as the timeline (`/api/timeline`) shows it: what was asked, how it went, what it
/// belongs to, and what it waits on.
#[derive(Debug, Clone)]
pub struct TimelineTurn {
    pub turn_id: Uuid,
    pub conversation_id: Uuid,
    pub title: Option<String>,
    pub prompt: String,
    pub status: String,
    pub stop_reason: Option<String>,
    pub final_text: Option<String>,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub seen: bool,
    /// The last turn of its conversation ended with a question that is not answered yet.
    pub needs_answer: bool,
    pub agent: Option<TimelineAgent>,
    /// Open waits; only a turn still going has any.
    pub waits: Vec<Wait>,
    /// How many tool calls the run has started, and the latest one's name, while it is followed.
    pub progress_steps: i64,
    pub progress_doing: Option<String>,
}

/// The columns [`timeline_turn_from_row`] reads, for turns `t` of conversations `c`.
const TIMELINE_SELECT: &str = "SELECT t.id, t.conversation_id, t.prompt, t.status, t.stop_reason, t.final_text, t.error, \
    t.created_at, t.finished_at, t.seen, t.progress_steps, t.progress_doing, c.title, s.id AS agent_id, s.title AS agent_title, s.trigger_kind, \
    (t.status = 'completed' AND t.stop_reason = 'ask_user' \
     AND t.seq = (SELECT MAX(t2.seq) FROM turns t2 WHERE t2.conversation_id = t.conversation_id)) AS needs_answer \
    FROM turns t JOIN conversations c ON c.id = t.conversation_id LEFT JOIN schedules s ON s.id = c.schedule_id";

/// A wait counts while its turn is going: one left open by a restart is over with its run.
const OPEN_WAIT: &str = "EXISTS (SELECT 1 FROM waits w WHERE w.turn_id = t.id AND w.resolved_at IS NULL) AND t.status IN ('queued', 'running')";

fn timeline_turn_from_row(r: &SqliteRow) -> Result<TimelineTurn> {
    let agent = match opt_uuid(r, "agent_id")? {
        Some(id) => Some(TimelineAgent { id, title: r.try_get("agent_title")?, trigger_kind: r.try_get("trigger_kind")? }),
        None => None,
    };
    Ok(TimelineTurn {
        turn_id: Uuid::parse_str(r.try_get("id")?)?,
        conversation_id: Uuid::parse_str(r.try_get("conversation_id")?)?,
        title: r.try_get("title")?,
        prompt: r.try_get("prompt")?,
        status: r.try_get("status")?,
        stop_reason: r.try_get("stop_reason")?,
        final_text: r.try_get("final_text")?,
        error: r.try_get("error")?,
        created_at: to_dt(r.try_get("created_at")?),
        finished_at: r.try_get::<Option<i64>, _>("finished_at")?.map(to_dt),
        seen: r.try_get::<i64, _>("seen")? != 0,
        needs_answer: r.try_get::<Option<i64>, _>("needs_answer")?.unwrap_or(0) != 0,
        agent,
        waits: Vec::new(),
        progress_steps: r.try_get("progress_steps")?,
        progress_doing: r.try_get("progress_doing")?,
    })
}

/// A prompt that runs on its own at a local time of day. `frequency`, `weekday`, `time_of_day`
/// and `timezone` are kept as the API received them; `schedule::Timing` interprets them.
#[derive(Debug, Clone, Serialize)]
pub struct Schedule {
    pub id: Uuid,
    /// Whose it is: its runs are that user's.
    #[serde(skip)]
    pub user_id: Uuid,
    pub title: String,
    pub prompt: String,
    pub model: Option<String>,
    /// The reasoning level its runs ask for; `None` means the model's default.
    pub reasoning: Option<String>,
    pub source_conversation_id: Option<Uuid>,
    /// The tools the schedule's runs use; `None` means the defaults at the time of the run.
    pub tools: Option<Vec<String>>,
    /// How a finished run is announced out of the app: a method from `channels` (`pushover`,
    /// `browser`, `email`), `none`, or `None` for the default method in Settings.
    pub notify: Option<String>,
    pub frequency: String,
    pub weekday: Option<u8>,
    pub time_of_day: String,
    pub timezone: String,
    pub enabled: bool,
    pub next_run_at: DateTime<Utc>,
    pub last_run_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    // What makes it an agent with a trigger (see `trigger`). None of it is part of the
    // `/api/schedules` shape, which older apps read; `/api/agents` builds its own.
    /// `time` for a schedule as above, else the kind of [`crate::trigger::Trigger`] in `trigger`.
    #[serde(skip)]
    pub trigger_kind: String,
    /// The trigger's settings; `None` for a `time` trigger kept in the columns above.
    #[serde(skip)]
    pub trigger: Option<Value>,
    #[serde(skip)]
    pub trigger_rev: i64,
    /// What the last check saw, and a delivery held back (see `trigger`).
    #[serde(skip)]
    pub state: Option<Value>,
    #[serde(skip)]
    pub hook_id: Option<String>,
    #[serde(skip)]
    pub hook_secret: Option<String>,
    #[serde(skip)]
    pub min_interval_secs: Option<u32>,
    #[serde(skip)]
    pub max_runs_per_day: Option<u32>,
    /// Whether its runs hold what they would send or change in the person's accounts for them
    /// to approve (the outbox), instead of doing it.
    #[serde(skip)]
    pub hold_writes: bool,
    #[serde(skip)]
    pub last_checked_at: Option<DateTime<Utc>>,
    /// Why the last check failed; `None` once one works again.
    #[serde(skip)]
    pub last_error: Option<String>,
    /// How many checks failed in a row.
    #[serde(skip)]
    pub failures: u32,
}

/// What the user decided about a follow-up the model suggested in a turn.
#[derive(Debug, Clone, Serialize)]
pub struct Followup {
    pub turn_id: Uuid,
    /// The id of the `suggest_follow_up` call in the turn's run.
    pub call_id: String,
    /// `accepted` or `dismissed`.
    pub status: String,
    /// The agent an accepted suggestion became, while it exists.
    pub agent_id: Option<Uuid>,
    pub decided_at: DateTime<Utc>,
}

/// What the user decided about something the model reported it could not do in a turn (cedar's
/// `report_limitation`): sent as feedback, or dismissed.
#[derive(Debug, Clone, Serialize)]
pub struct Feedback {
    pub id: Uuid,
    /// The turn it was reported in; `None` once that conversation is deleted.
    pub turn_id: Option<Uuid>,
    /// The id of the `report_limitation` call in the turn's run.
    pub call_id: String,
    /// `sent` or `dismissed`.
    pub status: String,
    /// What could not be done, as sent. `None` for a dismissed report: nothing of it is kept.
    pub summary: Option<String>,
    pub category: Option<String>,
    pub needed: Option<String>,
    /// What the person added.
    pub comment: Option<String>,
    pub created_at: DateTime<Utc>,
    /// Whose it is, when an admin lists everyone's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_name: Option<String>,
}

/// What a report is sent with (see [`Store::decide_feedback`]).
pub struct NewFeedback<'a> {
    pub summary: &'a str,
    pub category: &'a str,
    pub needed: Option<&'a str>,
    pub comment: Option<&'a str>,
}

/// `next_run_at` of an agent nothing is due for: a webhook, or a one-off that has run.
pub const NEVER_MS: i64 = 253_402_300_799_000;

pub fn never() -> DateTime<Utc> {
    to_dt(NEVER_MS)
}

/// What a check came to, written back unless the trigger was edited meanwhile.
pub struct Polled<'a> {
    pub rev: i64,
    pub state: Option<&'a Value>,
    pub next_run_at: DateTime<Utc>,
    pub checked_at: DateTime<Utc>,
    pub error: Option<&'a str>,
    pub failures: u32,
}

/// One row of the activity feed: a run with the agent it belongs to.
#[derive(Debug, Clone)]
pub struct ActivityRow {
    pub run: ScheduleRun,
    pub agent_title: String,
    pub trigger_kind: String,
}

pub struct NewSchedule<'a> {
    pub title: &'a str,
    pub prompt: &'a str,
    pub model: Option<&'a str>,
    pub reasoning: Option<&'a str>,
    pub source_conversation_id: Option<Uuid>,
    pub tools: Option<&'a [String]>,
    pub notify: Option<&'a str>,
    pub frequency: &'a str,
    pub weekday: Option<u8>,
    pub time_of_day: &'a str,
    pub timezone: &'a str,
    pub next_run_at: DateTime<Utc>,
    pub trigger_kind: &'a str,
    pub trigger: Option<&'a Value>,
    pub hook_id: Option<&'a str>,
    pub hook_secret: Option<&'a str>,
    pub min_interval_secs: Option<u32>,
    pub max_runs_per_day: Option<u32>,
    pub hold_writes: bool,
}

/// One firing of a schedule. `conversation_id` and `turn_id` are `None` when the cedar run could
/// not be started; `error` then says why.
#[derive(Debug, Clone, Serialize)]
pub struct ScheduleRun {
    pub id: Uuid,
    pub schedule_id: Uuid,
    pub conversation_id: Option<Uuid>,
    pub turn_id: Option<Uuid>,
    pub due_at: DateTime<Utc>,
    pub started_at: DateTime<Utc>,
    pub manual: bool,
    pub error: Option<String>,
    /// What started it: `{kind, summary, excerpt?}`. `None` for "run now" and older runs.
    pub cause: Option<Value>,
}

pub struct NewScheduleRun {
    pub schedule_id: Uuid,
    pub conversation_id: Option<Uuid>,
    pub turn_id: Option<Uuid>,
    pub due_at: DateTime<Utc>,
    pub manual: bool,
    pub error: Option<String>,
    pub cause: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Turn {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub seq: i64,
    pub run_id: Uuid,
    pub prompt: String,
    pub status: String,
    pub final_text: Option<String>,
    pub error: Option<String>,
    /// Why a completed run stopped; `ask_user` means it is waiting for an answer.
    pub stop_reason: Option<String>,
    /// When this service saw the run end; `None` while it is going.
    pub finished_at: Option<DateTime<Utc>>,
    /// Whether the conversation was looked at after the response finished.
    pub seen: bool,
    /// The files sent with the message (name, type and size only; the bytes are in cedar's run).
    pub attachments: Vec<AttachmentInfo>,
    /// The person's thumbs on the response: 1, -1, or none.
    pub rating: Option<i8>,
    pub created_at: DateTime<Utc>,
}

/// What is remembered about a file sent with a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentInfo {
    pub name: String,
    pub media_type: String,
    /// Decoded size in bytes.
    pub size: u64,
}

fn opt_uuid(r: &SqliteRow, col: &str) -> Result<Option<Uuid>> {
    r.try_get::<Option<&str>, _>(col)?.map(Uuid::parse_str).transpose().map_err(Into::into)
}

fn opt_json<T: serde::de::DeserializeOwned>(r: &SqliteRow, col: &str) -> Result<Option<T>> {
    r.try_get::<Option<&str>, _>(col)?.map(serde_json::from_str).transpose().map_err(Into::into)
}

fn to_json<T: Serialize + ?Sized>(v: Option<&T>) -> Result<Option<String>> {
    v.map(serde_json::to_string).transpose().map_err(Into::into)
}

/// Defaults for new runs, set in the Settings dialog. Each `None` leaves cedar's own default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Preferences {
    /// Tool groups and tool names; `None` means every tool cedar offers.
    pub tools: Option<Vec<String>>,
    pub model: Option<String>,
    pub system: Option<String>,
    pub max_turns: Option<u32>,
    /// Whether a message's run plans: `off`, `on`, `auto` or `tool`. `None` is `auto`.
    #[serde(default)]
    pub plan: Option<String>,
    /// Which plans a message's run waits on for the user's OK: `auto` (those that leave them
    /// something to decide) or `always`. `None` leaves it to cedar (`PLAN_CONFIRM`).
    #[serde(default)]
    pub plan_confirm: Option<String>,
    /// The user's language and region (a BCP 47 tag such as `de-CH`), for runs that don't name
    /// one (scheduled runs) and for notifications. `None` leaves it to cedar (`DEFAULT_LOCALE`).
    #[serde(default)]
    pub locale: Option<String>,
    /// The user's time zone (an IANA name such as `America/Los_Angeles`), as the page or app
    /// last sent it with a message: for runs that don't name one (scheduled runs, Slack).
    /// `None` leaves it to cedar (`DEFAULT_TIMEZONE`, else unknown).
    #[serde(default)]
    pub timezone: Option<String>,
}

fn conversation_from_row(r: &SqliteRow) -> Result<Conversation> {
    Ok(Conversation {
        id: Uuid::parse_str(r.try_get("id")?)?,
        user_id: Uuid::parse_str(r.try_get("user_id")?)?,
        title: r.try_get("title")?,
        model: r.try_get("model")?,
        reasoning: r.try_get("reasoning")?,
        schedule_id: opt_uuid(r, "schedule_id")?,
        tools: opt_json(r, "tools")?,
        unread: r.try_get::<i64, _>("unread")? != 0,
        needs_answer: r.try_get::<i64, _>("needs_answer")? != 0,
        starred_at: r.try_get::<Option<i64>, _>("starred_at")?.map(to_dt),
        private: r.try_get::<i64, _>("private")? != 0,
        created_at: to_dt(r.try_get("created_at")?),
        updated_at: to_dt(r.try_get("updated_at")?),
    })
}

fn inbox_item_from_row(r: &SqliteRow) -> Result<InboxItem> {
    let status: String = r.try_get("status")?;
    let stop_reason: Option<String> = r.try_get("stop_reason")?;
    Ok(InboxItem {
        turn_id: Uuid::parse_str(r.try_get("turn_id")?)?,
        conversation_id: Uuid::parse_str(r.try_get("conversation_id")?)?,
        title: r.try_get("title")?,
        schedule_id: opt_uuid(r, "schedule_id")?,
        needs_answer: status == "completed" && stop_reason.as_deref() == Some("ask_user"),
        status,
        stop_reason,
        finished_at: to_dt(r.try_get::<Option<i64>, _>("finished_at")?.unwrap_or_default()),
    })
}

/// A conversation with what the page marks it with: `unread` (a finished or failed response
/// nobody looked at) and `needs_answer` (its last response is a question awaiting an answer).
const CONVERSATION_SELECT: &str = "SELECT c.*, \
    EXISTS (SELECT 1 FROM turns t WHERE t.conversation_id = c.id AND t.seen = 0 \
            AND t.status IN ('completed', 'failed')) AS unread, \
    COALESCE((SELECT t.status = 'completed' AND t.stop_reason = 'ask_user' FROM turns t \
              WHERE t.conversation_id = c.id ORDER BY t.seq DESC LIMIT 1), 0) AS needs_answer \
    FROM conversations c";

/// Runs that ended as `completed` or `failed` are worth telling about; a `cancelled` one was
/// stopped by the user.
const NOTEWORTHY: &str = "('completed', 'failed')";

fn schedule_from_row(r: &SqliteRow) -> Result<Schedule> {
    Ok(Schedule {
        id: Uuid::parse_str(r.try_get("id")?)?,
        user_id: Uuid::parse_str(r.try_get("user_id")?)?,
        title: r.try_get("title")?,
        prompt: r.try_get("prompt")?,
        model: r.try_get("model")?,
        reasoning: r.try_get("reasoning")?,
        source_conversation_id: opt_uuid(r, "source_conversation_id")?,
        tools: opt_json(r, "tools")?,
        notify: r.try_get("notify")?,
        frequency: r.try_get("frequency")?,
        weekday: r.try_get::<Option<i64>, _>("weekday")?.map(|d| d as u8),
        time_of_day: r.try_get("time_of_day")?,
        timezone: r.try_get("timezone")?,
        enabled: r.try_get::<i64, _>("enabled")? != 0,
        next_run_at: to_dt(r.try_get("next_run_at")?),
        last_run_at: r.try_get::<Option<i64>, _>("last_run_at")?.map(to_dt),
        created_at: to_dt(r.try_get("created_at")?),
        updated_at: to_dt(r.try_get("updated_at")?),
        trigger_kind: r.try_get("trigger_kind")?,
        trigger: opt_json(r, "trigger")?,
        trigger_rev: r.try_get("trigger_rev")?,
        state: opt_json(r, "state")?,
        hook_id: r.try_get("hook_id")?,
        hook_secret: r.try_get("hook_secret")?,
        min_interval_secs: r.try_get::<Option<i64>, _>("min_interval_secs")?.map(|n| n as u32),
        max_runs_per_day: r.try_get::<Option<i64>, _>("max_runs_per_day")?.map(|n| n as u32),
        hold_writes: r.try_get::<i64, _>("hold_writes")? != 0,
        last_checked_at: r.try_get::<Option<i64>, _>("last_checked_at")?.map(to_dt),
        last_error: r.try_get("last_error")?,
        failures: r.try_get::<i64, _>("failures")? as u32,
    })
}

fn followup_from_row(r: &SqliteRow) -> Result<Followup> {
    Ok(Followup {
        turn_id: Uuid::parse_str(r.try_get("turn_id")?)?,
        call_id: r.try_get("call_id")?,
        status: r.try_get("status")?,
        agent_id: opt_uuid(r, "schedule_id")?,
        decided_at: to_dt(r.try_get("decided_at")?),
    })
}

fn feedback_from_row(r: &SqliteRow) -> Result<Feedback> {
    Ok(Feedback {
        id: Uuid::parse_str(r.try_get("id")?)?,
        turn_id: opt_uuid(r, "turn_id")?,
        call_id: r.try_get("call_id")?,
        status: r.try_get("status")?,
        summary: r.try_get("summary")?,
        category: r.try_get("category")?,
        needed: r.try_get("needed")?,
        comment: r.try_get("comment")?,
        created_at: to_dt(r.try_get("created_at")?),
        user_name: r.try_get("user_name").ok(),
    })
}

fn schedule_run_from_row(r: &SqliteRow) -> Result<ScheduleRun> {
    Ok(ScheduleRun {
        id: Uuid::parse_str(r.try_get("id")?)?,
        schedule_id: Uuid::parse_str(r.try_get("schedule_id")?)?,
        conversation_id: opt_uuid(r, "conversation_id")?,
        turn_id: opt_uuid(r, "turn_id")?,
        due_at: to_dt(r.try_get("due_at")?),
        started_at: to_dt(r.try_get("started_at")?),
        manual: r.try_get::<i64, _>("manual")? != 0,
        error: r.try_get("error")?,
        cause: opt_json(r, "cause")?,
    })
}

fn turn_from_row(r: &SqliteRow) -> Result<Turn> {
    Ok(Turn {
        id: Uuid::parse_str(r.try_get("id")?)?,
        conversation_id: Uuid::parse_str(r.try_get("conversation_id")?)?,
        seq: r.try_get("seq")?,
        run_id: Uuid::parse_str(r.try_get("run_id")?)?,
        prompt: r.try_get("prompt")?,
        status: r.try_get("status")?,
        final_text: r.try_get("final_text")?,
        error: r.try_get("error")?,
        stop_reason: r.try_get("stop_reason")?,
        finished_at: r.try_get::<Option<i64>, _>("finished_at")?.map(to_dt),
        seen: r.try_get::<i64, _>("seen")? != 0,
        attachments: opt_json(r, "attachments")?.unwrap_or_default(),
        rating: r.try_get::<Option<i64>, _>("rating")?.map(|n| n as i8),
        created_at: to_dt(r.try_get("created_at")?),
    })
}

const TURN_COLS: &str =
    "id, conversation_id, seq, run_id, prompt, status, final_text, error, stop_reason, finished_at, seen, attachments, rating, created_at";

/// What the person chose, once, in Settings → Contribute (the `contributions` settings key).
/// Nothing is sent until `accepted_at` is set, which the page does when they save it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContributionSettings {
    /// `cc0` or `cc-by-4.0`.
    pub license: String,
    /// A random id generated here, or `None` to send unlinked contributions.
    #[serde(default)]
    pub pseudonym: Option<String>,
    #[serde(default)]
    pub include_reasoning: bool,
    #[serde(default)]
    pub include_fetched: bool,
    /// When the person read the explanation and turned contributing on; `None` means off.
    #[serde(default)]
    pub accepted_at: Option<DateTime<Utc>>,
}

impl Default for ContributionSettings {
    fn default() -> Self {
        ContributionSettings { license: "cc0".into(), pseudonym: None, include_reasoning: false, include_fetched: false, accepted_at: None }
    }
}

/// A conversation sent to the corpus: the receipt the ingest answered with.
#[derive(Debug, Clone, Serialize)]
pub struct Contribution {
    pub id: String,
    pub conversation_id: Option<Uuid>,
    pub title: Option<String>,
    /// Never serialized: it withdraws the contribution.
    #[serde(skip)]
    pub withdraw_token: String,
    pub content_sha256: String,
    pub license: String,
    pub url: String,
    pub submitted_at: DateTime<Utc>,
    pub withdrawn_at: Option<DateTime<Utc>>,
    /// What the corpus last said: `quarantined`, `accepted`, `held`, `rejected`, `released`.
    pub status: Option<String>,
    pub released_in: Vec<String>,
    pub checked_at: Option<DateTime<Utc>>,
}

fn contribution_from_row(r: &SqliteRow) -> Result<Contribution> {
    Ok(Contribution {
        id: r.try_get("id")?,
        conversation_id: opt_uuid(r, "conversation_id")?,
        title: r.try_get("title")?,
        withdraw_token: r.try_get("withdraw_token")?,
        content_sha256: r.try_get("content_sha256")?,
        license: r.try_get("license")?,
        url: r.try_get("url")?,
        submitted_at: to_dt(r.try_get("submitted_at")?),
        withdrawn_at: r.try_get::<Option<i64>, _>("withdrawn_at")?.map(to_dt),
        status: r.try_get("status")?,
        released_in: opt_json(r, "released_in")?.unwrap_or_default(),
        checked_at: r.try_get::<Option<i64>, _>("checked_at")?.map(to_dt),
    })
}

/// A handle on the database for one user: what it lists, finds, changes and adds is that user's
/// (another user's conversation is not found). [`Store::connect`] gives the primary user's;
/// [`Store::as_user`] another's. The few methods that look across users, for the background
/// work that serves all of them, say so.
#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
    user: Uuid,
}

impl Store {
    pub async fn connect(url: &str) -> Result<Self> {
        Self::connect_keyed(url, None).await
    }

    /// Open the database at `url`, encrypted under `key` if one is given (cedar hands it out, see
    /// `crate::vault`). A plain database is encrypted in place first if cedar says it may be plain,
    /// and refused if not: it is not the one that was encrypted. Without a key an encrypted one is
    /// refused rather than misread. One still under a key from before a rotation moves to the new.
    pub async fn connect_keyed(url: &str, key: Option<&crate::vault::ChatKey>) -> Result<Self> {
        use cedar_vault::db::{self, DbState};
        let opts = SqliteConnectOptions::from_str(url).with_context(|| format!("invalid CHAT_DATABASE_URL {url:?}"))?;
        let opts = match (key, db::db_path(url)?) {
            (Some(key), Some(path)) => {
                if db::db_state(&path)? == DbState::Plain {
                    anyhow::ensure!(
                        key.may_be_plain,
                        "{} is not encrypted, but cedar says it was: somebody may have put another database in its \
                         place. Put the encrypted one back (from a backup, say). If you do want to use this one, turn \
                         encryption off and on again at cedar (DELETE and POST /v1/vault), then start the chat",
                        path.display()
                    );
                    tracing::info!(database = %path.display(), "encrypting the database");
                    db::encrypt_file(&path, &key.key).await?;
                }
                if db::change_key(&path, &key.previous, &key.key).await? {
                    tracing::info!(database = %path.display(), "the database is encrypted under the new key");
                }
                db::keyed(opts, &key.key)
            }
            (Some(_), None) => anyhow::bail!("an in-memory database can't be encrypted"),
            (None, Some(path)) if db::db_state(&path)? == DbState::Encrypted => anyhow::bail!("{} is encrypted, and cedar gave no key for it", path.display()),
            (None, _) => opts,
        };
        let opts = opts
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(5))
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new().max_connections(4).connect_with(opts).await.context("opening database")?;
        Self::migrated(pool).await
    }

    /// Close every connection, for a server that is about to restart itself.
    pub async fn close(&self) {
        // Longer than a statement waits for another one's lock (see `busy_timeout`).
        let open = cedar_vault::db::close(&self.pool, Duration::from_secs(10)).await;
        if open > 0 {
            tracing::warn!(connections = open, "the database is still in use at the restart");
        }
    }

    pub async fn connect_memory() -> Result<Self> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(opts)
            .await?;
        Self::migrated(pool).await
    }

    async fn migrated(pool: SqlitePool) -> Result<Self> {
        sqlx::migrate!("./migrations").run(&pool).await.context("running migrations")?;
        let primary: String = sqlx::query_scalar("SELECT id FROM users WHERE is_primary = 1").fetch_one(&pool).await.context("reading the primary user")?;
        Ok(Self { pool, user: Uuid::parse_str(&primary)? })
    }

    // -- users ------------------------------------------------------------------------------

    /// The user this handle reads and writes for.
    pub fn user(&self) -> Uuid {
        self.user
    }

    /// The same database, for another user.
    pub fn as_user(&self, user: Uuid) -> Self {
        Self { pool: self.pool.clone(), user }
    }

    /// Across users: the primary user's id.
    pub async fn primary_user(&self) -> Result<Uuid> {
        let id: String = sqlx::query_scalar("SELECT id FROM users WHERE is_primary = 1").fetch_one(&self.pool).await?;
        Ok(Uuid::parse_str(&id)?)
    }

    /// Across users: everyone, the primary user first, then oldest first.
    pub async fn list_users(&self) -> Result<Vec<User>> {
        let rows = sqlx::query("SELECT * FROM users ORDER BY is_primary DESC, created_at, id").fetch_all(&self.pool).await?;
        rows.iter().map(user_from_row).collect()
    }

    /// Across users.
    pub async fn get_user(&self, id: Uuid) -> Result<Option<User>> {
        let row = sqlx::query("SELECT * FROM users WHERE id = ?").bind(id.to_string()).fetch_optional(&self.pool).await?;
        row.as_ref().map(user_from_row).transpose()
    }

    /// Across users: whose access token has this SHA-256 (hex).
    pub async fn user_by_token(&self, token_sha256: &str) -> Result<Option<User>> {
        let row = sqlx::query("SELECT * FROM users WHERE token_sha256 = ?").bind(token_sha256).fetch_optional(&self.pool).await?;
        row.as_ref().map(user_from_row).transpose()
    }

    /// Add a user who signs in with the token that has this SHA-256 (hex).
    pub async fn create_user(&self, name: &str, token_sha256: &str) -> Result<User> {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO users (id, name, token_sha256, created_at) VALUES (?, ?, ?, ?)")
            .bind(id.to_string())
            .bind(name)
            .bind(token_sha256)
            .bind(now_ms())
            .execute(&self.pool)
            .await?;
        Ok(self.get_user(id).await?.expect("just inserted"))
    }

    pub async fn rename_user(&self, id: Uuid, name: &str) -> Result<bool> {
        let res = sqlx::query("UPDATE users SET name = ? WHERE id = ?").bind(name).bind(id.to_string()).execute(&self.pool).await?;
        Ok(res.rows_affected() == 1)
    }

    /// Replace a user's access token; the old one stops working. The primary user has none.
    pub async fn set_user_token(&self, id: Uuid, token_sha256: &str) -> Result<bool> {
        let res = sqlx::query("UPDATE users SET token_sha256 = ? WHERE id = ? AND is_primary = 0")
            .bind(token_sha256)
            .bind(id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() == 1)
    }

    /// Remove a user and everything of theirs here. The primary user can't be removed.
    pub async fn delete_user(&self, id: Uuid) -> Result<bool> {
        let res = sqlx::query("DELETE FROM users WHERE id = ? AND is_primary = 0").bind(id.to_string()).execute(&self.pool).await?;
        Ok(res.rows_affected() == 1)
    }

    /// Every cedar run this user's conversations hold, so they can be deleted with the user.
    pub async fn list_run_ids(&self) -> Result<Vec<Uuid>> {
        let rows = sqlx::query("SELECT t.run_id FROM turns t JOIN conversations c ON c.id = t.conversation_id WHERE c.user_id = ?")
            .bind(self.user.to_string())
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(|r| Ok(Uuid::parse_str(r.try_get("run_id")?)?)).collect()
    }

    async fn setting<T: serde::de::DeserializeOwned + Default>(&self, key: &str) -> Result<T> {
        let row = sqlx::query("SELECT value FROM user_settings WHERE user_id = ? AND key = ?")
            .bind(self.user.to_string())
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            Some(r) => Ok(serde_json::from_str(r.try_get("value")?)?),
            None => Ok(T::default()),
        }
    }

    async fn set_setting<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        sqlx::query(
            "INSERT INTO user_settings (user_id, key, value) VALUES (?, ?, ?) \
             ON CONFLICT (user_id, key) DO UPDATE SET value = excluded.value",
        )
        .bind(self.user.to_string())
        .bind(key)
        .bind(serde_json::to_string(value)?)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // -- conversations ----------------------------------------------------------------------

    pub async fn create_conversation(&self, title: Option<&str>) -> Result<Conversation> {
        self.insert_conversation(title, false).await
    }

    /// A conversation that is in no list and is deleted when it is left (see `Conversation`).
    pub async fn create_private_conversation(&self, title: Option<&str>) -> Result<Conversation> {
        self.insert_conversation(title, true).await
    }

    async fn insert_conversation(&self, title: Option<&str>, private: bool) -> Result<Conversation> {
        let id = Uuid::now_v7();
        let now = now_ms();
        sqlx::query("INSERT INTO conversations (id, user_id, title, private, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)")
            .bind(id.to_string())
            .bind(self.user.to_string())
            .bind(title)
            .bind(private as i64)
            .bind(now)
            .bind(now)
            .execute(&self.pool)
            .await?;
        Ok(self.get_conversation(id).await?.expect("just inserted"))
    }

    pub async fn get_conversation(&self, id: Uuid) -> Result<Option<Conversation>> {
        let row = sqlx::query(&format!("{CONVERSATION_SELECT} WHERE c.id = ? AND c.user_id = ?"))
            .bind(id.to_string())
            .bind(self.user.to_string())
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(conversation_from_row).transpose()
    }

    /// Most recently active first. Conversations a schedule created are left out; they are
    /// listed under their schedule. Private ones are in no list. One without a title is still
    /// empty (its first message names it), as when that message was refused, and isn't listed.
    pub async fn list_conversations(&self, limit: u32) -> Result<Vec<Conversation>> {
        let rows = sqlx::query(&format!(
            "{CONVERSATION_SELECT} WHERE c.user_id = ? AND c.schedule_id IS NULL AND c.private = 0 AND c.title IS NOT NULL ORDER BY c.updated_at DESC, c.id DESC LIMIT ?"
        ))
        .bind(self.user.to_string())
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(conversation_from_row).collect()
    }

    /// Starred conversations, most recently starred first, scheduled runs' conversations included.
    pub async fn list_starred(&self, limit: u32) -> Result<Vec<StarredConversation>> {
        let select = CONVERSATION_SELECT.replace(
            "FROM conversations c",
            ", (SELECT s.title FROM schedules s WHERE s.id = c.schedule_id) AS schedule_title FROM conversations c",
        );
        let rows = sqlx::query(&format!(
            "{select} WHERE c.user_id = ? AND c.starred_at IS NOT NULL AND c.private = 0 ORDER BY c.starred_at DESC, c.id DESC LIMIT ?"
        ))
        .bind(self.user.to_string())
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(StarredConversation { conversation: conversation_from_row(r)?, schedule_title: r.try_get("schedule_title")? })
            })
            .collect()
    }

    /// The conversations whose title or messages (what the user wrote and what cedar answered)
    /// have every word of `query`, most recently active first, scheduled runs' conversations
    /// included. Each comes with the passage of its first matching message.
    pub async fn search_conversations(&self, query: &str, limit: u32) -> Result<Vec<SearchHit>> {
        let terms = search_terms(query);
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        // Every pattern is bound once and referred to by number (`?1`, `?2`, ...).
        let mut binds: Vec<String> = Vec::new();
        let mut like = |column: &str, term: &str| {
            let tests: Vec<String> = like_patterns(term)
                .into_iter()
                .map(|pattern| {
                    let n = binds.iter().position(|b| *b == pattern).unwrap_or_else(|| {
                        binds.push(pattern);
                        binds.len() - 1
                    });
                    format!("{column} LIKE ?{} ESCAPE '\\'", n + 1)
                })
                .collect();
            format!("({})", tests.join(" OR "))
        };
        let in_message = |like: &mut dyn FnMut(&str, &str) -> String, term: &str| format!("({} OR {})", like("t.prompt", term), like("t.final_text", term));
        let wanted: Vec<String> = terms
            .iter()
            .map(|term| {
                format!(
                    "({} OR EXISTS (SELECT 1 FROM turns t WHERE t.conversation_id = c.id AND {}))",
                    like("c.title", term),
                    in_message(&mut like, term)
                )
            })
            .collect();
        let message_tests: Vec<String> = terms.iter().map(|term| in_message(&mut like, term)).collect();
        // The user is bound like the patterns, after them.
        binds.push(self.user.to_string());
        // A private conversation is not found, whatever it says.
        let mine = format!("c.user_id = ?{} AND c.private = 0", binds.len());

        let select = CONVERSATION_SELECT.replace(
            "FROM conversations c",
            ", (SELECT s.title FROM schedules s WHERE s.id = c.schedule_id) AS schedule_title FROM conversations c",
        );
        let sql = format!("{select} WHERE {mine} AND {} ORDER BY c.updated_at DESC, c.id DESC LIMIT {limit}", wanted.join(" AND "));
        let mut found = sqlx::query(&sql);
        for pattern in &binds {
            found = found.bind(pattern);
        }
        let rows = found.fetch_all(&self.pool).await?;

        let mut hits = Vec::with_capacity(rows.len());
        for row in &rows {
            let conversation = conversation_from_row(row)?;
            // The passage shows what the title doesn't: the words the title lacks come first,
            // and the first message that has one of them is the one quoted.
            let title = conversation.title.as_deref().unwrap_or_default().to_lowercase();
            let (missing, missing_tests): (Vec<String>, Vec<&str>) =
                terms.iter().zip(&message_tests).filter(|(term, _)| !title.contains(term.as_str())).map(|(term, test)| (term.clone(), test.as_str())).unzip();
            let preferred = if missing_tests.is_empty() { "1".to_string() } else { missing_tests.join(" OR ") };
            let passage_sql = format!(
                "SELECT t.prompt, t.final_text FROM turns t WHERE t.conversation_id = ?{} AND ({}) ORDER BY ({preferred}) DESC, t.seq LIMIT 1",
                binds.len() + 1,
                message_tests.join(" OR ")
            );
            let mut passage = sqlx::query(&passage_sql);
            for pattern in &binds {
                passage = passage.bind(pattern);
            }
            let turn = passage.bind(conversation.id.to_string()).fetch_optional(&self.pool).await?;
            let snippet = match turn {
                Some(turn) => {
                    let prompt: String = turn.try_get("prompt")?;
                    let reply: String = turn.try_get::<Option<String>, _>("final_text")?.unwrap_or_default();
                    [&missing, &terms].into_iter().filter(|words| !words.is_empty()).find_map(|words| snippet(&prompt, words).or_else(|| snippet(&reply, words)))
                }
                None => None,
            };
            hits.push(SearchHit { conversation, schedule_title: row.try_get("schedule_title")?, snippet });
        }
        Ok(hits)
    }

    /// Star or unstar a conversation. Starring one that is already starred keeps the time it was
    /// first starred, so it doesn't jump to the top of the list. Returns whether it exists (a
    /// private one can't be starred, and counts as missing).
    pub async fn set_starred(&self, id: Uuid, starred: bool) -> Result<bool> {
        let res = if starred {
            sqlx::query("UPDATE conversations SET starred_at = COALESCE(starred_at, ?) WHERE id = ? AND user_id = ? AND private = 0").bind(now_ms())
        } else {
            sqlx::query("UPDATE conversations SET starred_at = NULL WHERE id = ? AND user_id = ?")
        }
        .bind(id.to_string())
        .bind(self.user.to_string())
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() == 1)
    }

    /// The conversation has been looked at: its finished responses are no longer unread. Returns
    /// how many were marked.
    pub async fn mark_seen(&self, conversation_id: Uuid) -> Result<u64> {
        let res = sqlx::query(
            "UPDATE turns SET seen = 1 WHERE conversation_id = ? AND seen = 0 \
             AND status NOT IN ('queued', 'running') \
             AND conversation_id IN (SELECT id FROM conversations WHERE user_id = ?)",
        )
        .bind(conversation_id.to_string())
        .bind(self.user.to_string())
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected())
    }

    /// Finished responses nobody has looked at, newest first, scheduled runs included.
    pub async fn inbox(&self, limit: u32) -> Result<Vec<InboxItem>> {
        let rows = sqlx::query(&format!(
            "SELECT t.id AS turn_id, t.conversation_id, t.status, t.stop_reason, t.finished_at, \
             c.title, c.schedule_id FROM turns t JOIN conversations c ON c.id = t.conversation_id \
             WHERE c.user_id = ? AND c.private = 0 AND t.seen = 0 AND t.status IN {NOTEWORTHY} \
             ORDER BY t.finished_at DESC, t.id DESC LIMIT ?"
        ))
        .bind(self.user.to_string())
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(inbox_item_from_row).collect()
    }

    /// How many responses the inbox holds.
    pub async fn count_unseen(&self) -> Result<i64> {
        let n: i64 = sqlx::query_scalar(&format!(
            "SELECT COUNT(*) FROM turns t JOIN conversations c ON c.id = t.conversation_id \
             WHERE c.user_id = ? AND c.private = 0 AND t.seen = 0 AND t.status IN {NOTEWORTHY}"
        ))
        .bind(self.user.to_string())
        .fetch_one(&self.pool)
        .await?;
        Ok(n)
    }

    /// Note that a turn's run waits on the person (see [`Wait`]). `false` when it was already
    /// noted, open or answered: a replayed event changes nothing.
    pub async fn open_wait(&self, turn_id: Uuid, key: &str, kind: &str, reason: Option<&str>, detail: Option<&Value>) -> Result<bool> {
        let res = sqlx::query(
            "INSERT OR IGNORE INTO waits (turn_id, key, kind, reason, detail, created_at) \
             SELECT t.id, ?, ?, ?, ?, ? FROM turns t JOIN conversations c ON c.id = t.conversation_id WHERE t.id = ? AND c.user_id = ?",
        )
        .bind(key)
        .bind(kind)
        .bind(reason)
        .bind(detail.map(Value::to_string))
        .bind(now_ms())
        .bind(turn_id.to_string())
        .bind(self.user.to_string())
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() == 1)
    }

    /// The run of a turn started another tool call: count it, and keep its name as what the
    /// response is doing now.
    pub async fn note_progress(&self, turn_id: Uuid, doing: &str) -> Result<()> {
        sqlx::query(
            "UPDATE turns SET progress_steps = progress_steps + 1, progress_doing = ? WHERE id = ? \
             AND conversation_id IN (SELECT id FROM conversations WHERE user_id = ?)",
        )
        .bind(doing)
        .bind(turn_id.to_string())
        .bind(self.user.to_string())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The agents whose title or prompt has every word of `query`, by title.
    pub async fn search_schedules(&self, query: &str, limit: u32) -> Result<Vec<Schedule>> {
        let terms = search_terms(query);
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let all = self.list_schedules().await?;
        let has = |s: &Schedule, term: &str| s.title.to_lowercase().contains(term) || s.prompt.to_lowercase().contains(term);
        Ok(all.into_iter().filter(|s| terms.iter().all(|t| has(s, t))).take(limit as usize).collect())
    }

    /// A wait was answered. With `key` `None`, every wait of the turn is over (its run ended).
    pub async fn resolve_waits(&self, turn_id: Uuid, key: Option<&str>) -> Result<()> {
        sqlx::query(
            "UPDATE waits SET resolved_at = ? WHERE turn_id = ? AND resolved_at IS NULL AND (? IS NULL OR key = ?) \
             AND turn_id IN (SELECT t.id FROM turns t JOIN conversations c ON c.id = t.conversation_id WHERE c.user_id = ?)",
        )
        .bind(now_ms())
        .bind(turn_id.to_string())
        .bind(key)
        .bind(key)
        .bind(self.user.to_string())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The turns sent between `start` and `end`, oldest first, agents' runs included and private
    /// conversations' left out.
    pub async fn timeline_between(&self, start: DateTime<Utc>, end: DateTime<Utc>, limit: u32) -> Result<Vec<TimelineTurn>> {
        let rows = sqlx::query(&format!(
            "{TIMELINE_SELECT} WHERE c.user_id = ? AND c.private = 0 AND t.created_at >= ? AND t.created_at < ? ORDER BY t.created_at, t.id LIMIT ?"
        ))
        .bind(self.user.to_string())
        .bind(start.timestamp_millis())
        .bind(end.timestamp_millis())
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await?;
        let turns = rows.iter().map(timeline_turn_from_row).collect::<Result<Vec<_>>>()?;
        self.with_waits(turns).await
    }

    /// The turns that are "now", whenever they were sent: still going, waiting on the person,
    /// or ended with a question nobody answered that was asked since `asked_since` (an older one
    /// is left where it was asked, so Now doesn't fill up with questions nobody will answer).
    /// Oldest first.
    pub async fn timeline_now(&self, limit: u32, asked_since: DateTime<Utc>) -> Result<Vec<TimelineTurn>> {
        let rows = sqlx::query(&format!(
            "{TIMELINE_SELECT} WHERE c.user_id = ? AND c.private = 0 AND (t.status IN ('queued', 'running') OR ({OPEN_WAIT}) \
             OR (t.status = 'completed' AND t.stop_reason = 'ask_user' AND COALESCE(t.finished_at, t.created_at) >= ? \
                 AND t.seq = (SELECT MAX(t2.seq) FROM turns t2 WHERE t2.conversation_id = t.conversation_id))) \
             ORDER BY t.created_at, t.id LIMIT ?"
        ))
        .bind(self.user.to_string())
        .bind(asked_since.timestamp_millis())
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await?;
        let turns = rows.iter().map(timeline_turn_from_row).collect::<Result<Vec<_>>>()?;
        self.with_waits(turns).await
    }

    /// One turn as the timeline has it, with what it waits on and where it is: for its outcome.
    pub async fn timeline_turn(&self, id: Uuid) -> Result<Option<TimelineTurn>> {
        let row = sqlx::query(&format!("{TIMELINE_SELECT} WHERE c.user_id = ? AND t.id = ?"))
            .bind(self.user.to_string())
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await?;
        let Some(turn) = row.as_ref().map(timeline_turn_from_row).transpose()? else { return Ok(None) };
        Ok(self.with_waits(vec![turn]).await?.pop())
    }

    /// Fill in the open waits of the turns that are still going.
    async fn with_waits(&self, mut turns: Vec<TimelineTurn>) -> Result<Vec<TimelineTurn>> {
        let going: Vec<String> = turns.iter().filter(|t| matches!(t.status.as_str(), "queued" | "running")).map(|t| t.turn_id.to_string()).collect();
        if going.is_empty() {
            return Ok(turns);
        }
        let rows = sqlx::query(
            "SELECT turn_id, key, kind, reason, detail, created_at FROM waits \
             WHERE resolved_at IS NULL AND turn_id IN (SELECT value FROM json_each(?)) ORDER BY created_at, key",
        )
        .bind(serde_json::to_string(&going)?)
        .fetch_all(&self.pool)
        .await?;
        for r in &rows {
            let turn_id = Uuid::parse_str(r.try_get("turn_id")?)?;
            let steps = r.try_get::<Option<String>, _>("detail")?.and_then(|d| serde_json::from_str(&d).ok());
            let wait = Wait { kind: r.try_get("kind")?, key: r.try_get("key")?, reason: r.try_get("reason")?, steps, since: to_dt(r.try_get("created_at")?) };
            if let Some(turn) = turns.iter_mut().find(|t| t.turn_id == turn_id) {
                turn.waits.push(wait);
            }
        }
        Ok(turns)
    }

    /// Set (or, with `None`, clear) the tools a conversation uses instead of the defaults.
    pub async fn set_conversation_tools(&self, id: Uuid, tools: Option<&[String]>) -> Result<bool> {
        let res = sqlx::query("UPDATE conversations SET tools = ? WHERE id = ? AND user_id = ?")
            .bind(to_json(tools)?)
            .bind(id.to_string())
            .bind(self.user.to_string())
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() == 1)
    }

    pub async fn rename_conversation(&self, id: Uuid, title: &str) -> Result<bool> {
        let res = sqlx::query("UPDATE conversations SET title = ? WHERE id = ? AND user_id = ?")
            .bind(title)
            .bind(id.to_string())
            .bind(self.user.to_string())
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() == 1)
    }

    pub async fn delete_conversation(&self, id: Uuid) -> Result<bool> {
        let res = sqlx::query("DELETE FROM conversations WHERE id = ? AND user_id = ?").bind(id.to_string()).bind(self.user.to_string()).execute(&self.pool).await?;
        Ok(res.rows_affected() == 1)
    }

    /// Across users: the private conversations nobody has written in since `cutoff`, with whose
    /// they are, oldest first. Whoever left them didn't end them (a closed tab, a lost phone).
    pub async fn idle_private_conversations(&self, cutoff: DateTime<Utc>, limit: u32) -> Result<Vec<(Uuid, Uuid)>> {
        let rows = sqlx::query("SELECT id, user_id FROM conversations WHERE private = 1 AND updated_at < ? ORDER BY updated_at LIMIT ?")
            .bind(cutoff.timestamp_millis())
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(|r| Ok((Uuid::parse_str(r.try_get("id")?)?, Uuid::parse_str(r.try_get("user_id")?)?))).collect()
    }

    // -- turns ------------------------------------------------------------------------------

    /// Append a turn, bump the conversation's activity time, remember the model and reasoning
    /// level, and name the conversation after its first message if it has no title yet. A
    /// private conversation's turn is seen from the start: it is never unread, never in the
    /// inbox, and nothing is sent out of the app about it.
    #[allow(clippy::too_many_arguments)]
    pub async fn insert_turn(
        &self,
        conversation_id: Uuid,
        run_id: Uuid,
        prompt: &str,
        status: &str,
        model: Option<&str>,
        reasoning: Option<&str>,
        attachments: &[AttachmentInfo],
    ) -> Result<Turn> {
        let id = Uuid::now_v7();
        let now = now_ms();
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO turns (id, conversation_id, seq, run_id, prompt, status, attachments, created_at, seen) \
             SELECT ?1, ?2, COALESCE(MAX(seq), 0) + 1, ?3, ?4, ?5, ?6, ?7, \
             COALESCE((SELECT private FROM conversations WHERE id = ?2), 0) FROM turns WHERE conversation_id = ?2",
        )
        .bind(id.to_string())
        .bind(conversation_id.to_string())
        .bind(run_id.to_string())
        .bind(prompt)
        .bind(status)
        .bind(to_json(if attachments.is_empty() { None } else { Some(attachments) })?)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE conversations SET updated_at = ?, model = ?, reasoning = ?, title = COALESCE(title, ?) WHERE id = ?",
        )
        .bind(now)
        .bind(model)
        .bind(reasoning)
        .bind(title_from(prompt))
        .bind(conversation_id.to_string())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(self.get_turn(id).await?.expect("just inserted"))
    }

    pub async fn get_turn(&self, id: Uuid) -> Result<Option<Turn>> {
        let row = sqlx::query(&format!("SELECT {TURN_COLS} FROM turns WHERE id = ? AND conversation_id IN (SELECT id FROM conversations WHERE user_id = ?)"))
            .bind(id.to_string())
            .bind(self.user.to_string())
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(turn_from_row).transpose()
    }

    /// Across users: the turn that holds a cedar run, if this service started it, and whose it
    /// is. For cedar's stream of finished runs, which names only the run.
    pub async fn get_turn_by_run(&self, run_id: Uuid) -> Result<Option<(Turn, Uuid)>> {
        let row = sqlx::query(&format!(
            "SELECT {}, c.user_id FROM turns t JOIN conversations c ON c.id = t.conversation_id WHERE t.run_id = ?",
            TURN_COLS.split(", ").map(|c| format!("t.{c}")).collect::<Vec<_>>().join(", ")
        ))
        .bind(run_id.to_string())
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(|r| Ok((turn_from_row(r)?, Uuid::parse_str(r.try_get("user_id")?)?))).transpose()
    }

    /// The conversation each of `run_ids` answered a message in, with its title, for the runs that
    /// still have a turn here. One query, however many runs.
    pub async fn conversations_of_runs(&self, run_ids: &[Uuid]) -> Result<std::collections::HashMap<Uuid, (Uuid, Option<String>)>> {
        let ids: Vec<String> = run_ids.iter().map(Uuid::to_string).collect();
        let rows = sqlx::query(
            "SELECT t.run_id, t.conversation_id, c.title FROM turns t JOIN conversations c ON c.id = t.conversation_id \
             WHERE t.run_id IN (SELECT value FROM json_each(?)) AND c.user_id = ?",
        )
        .bind(serde_json::to_string(&ids)?)
        .bind(self.user.to_string())
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                let run_id = Uuid::parse_str(r.try_get("run_id")?)?;
                let conversation_id = Uuid::parse_str(r.try_get("conversation_id")?)?;
                Ok((run_id, (conversation_id, r.try_get("title")?)))
            })
            .collect()
    }

    pub async fn list_turns(&self, conversation_id: Uuid) -> Result<Vec<Turn>> {
        let rows = sqlx::query(&format!("SELECT {TURN_COLS} FROM turns WHERE conversation_id = ? AND conversation_id IN (SELECT id FROM conversations WHERE user_id = ?) ORDER BY seq"))
            .bind(conversation_id.to_string())
            .bind(self.user.to_string())
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(turn_from_row).collect()
    }

    /// Bring a turn up to date with its run. A turn reaching a terminal status gets its
    /// `finished_at` now (kept on later updates); one still going has none.
    pub async fn update_turn(
        &self,
        id: Uuid,
        status: &str,
        final_text: Option<&str>,
        error: Option<&str>,
        stop_reason: Option<&str>,
    ) -> Result<()> {
        let terminal = !matches!(status, "queued" | "running");
        sqlx::query(
            "UPDATE turns SET status = ?, final_text = ?, error = ?, stop_reason = ?, \
             finished_at = CASE WHEN ? THEN COALESCE(finished_at, ?) ELSE NULL END WHERE id = ?",
        )
        .bind(status)
        .bind(final_text)
        .bind(error)
        .bind(stop_reason)
        .bind(terminal)
        .bind(now_ms())
        .bind(id.to_string())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The person's thumbs on a response; `None` clears it. False if there is no such turn.
    pub async fn set_turn_rating(&self, id: Uuid, rating: Option<i8>) -> Result<bool> {
        let done = sqlx::query("UPDATE turns SET rating = ? WHERE id = ? AND conversation_id IN (SELECT id FROM conversations WHERE user_id = ?)")
            .bind(rating.map(i64::from))
            .bind(id.to_string())
            .bind(self.user.to_string())
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected() > 0)
    }

    // -- contributions ----------------------------------------------------------------------

    pub async fn contribution_settings(&self) -> Result<ContributionSettings> {
        self.setting("contributions").await
    }

    pub async fn set_contribution_settings(&self, settings: &ContributionSettings) -> Result<()> {
        self.set_setting("contributions", settings).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn insert_contribution(
        &self,
        id: &str,
        conversation_id: Uuid,
        title: Option<&str>,
        withdraw_token: &str,
        content_sha256: &str,
        license: &str,
        url: &str,
    ) -> Result<Contribution> {
        sqlx::query(
            "INSERT INTO contributions (id, user_id, conversation_id, title, withdraw_token, content_sha256, license, url, submitted_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(self.user.to_string())
        .bind(conversation_id.to_string())
        .bind(title)
        .bind(withdraw_token)
        .bind(content_sha256)
        .bind(license)
        .bind(url)
        .bind(now_ms())
        .execute(&self.pool)
        .await?;
        Ok(self.get_contribution(id).await?.expect("just inserted"))
    }

    pub async fn get_contribution(&self, id: &str) -> Result<Option<Contribution>> {
        let row = sqlx::query("SELECT * FROM contributions WHERE id = ? AND user_id = ?").bind(id).bind(self.user.to_string()).fetch_optional(&self.pool).await?;
        row.as_ref().map(contribution_from_row).transpose()
    }

    /// Every contribution, newest first.
    pub async fn list_contributions(&self) -> Result<Vec<Contribution>> {
        let rows = sqlx::query("SELECT * FROM contributions WHERE user_id = ? ORDER BY submitted_at DESC, id DESC").bind(self.user.to_string()).fetch_all(&self.pool).await?;
        rows.iter().map(contribution_from_row).collect()
    }

    /// Keep the record of a request this server made to an outside API for this user, and drop
    /// everyone's older than `keep`.
    pub async fn insert_egress_call(&self, call: &cedar_egress::Call, keep: std::time::Duration) -> Result<()> {
        sqlx::query(
            "INSERT INTO egress_calls (user_id, api, host, method, url, request, status, response, error, started_at, duration_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(self.user.to_string())
        .bind(&call.api)
        .bind(&call.host)
        .bind(&call.method)
        .bind(&call.url)
        .bind(&call.request)
        .bind(call.status.map(i64::from))
        .bind(&call.response)
        .bind(&call.error)
        .bind(call.started_at)
        .bind(call.duration_ms)
        .execute(&self.pool)
        .await?;
        sqlx::query("DELETE FROM egress_calls WHERE started_at < ?").bind(call.started_at - keep.as_millis() as i64).execute(&self.pool).await?;
        Ok(())
    }

    /// This user's requests to outside APIs, newest first: at most `limit`, those that started
    /// before `before` (unix milliseconds) when given. Each with its row id.
    pub async fn list_egress_calls(&self, before: Option<i64>, limit: u32) -> Result<Vec<(i64, cedar_egress::Call)>> {
        let rows = sqlx::query(
            "SELECT id, api, host, method, url, request, status, response, error, started_at, duration_ms \
             FROM egress_calls WHERE user_id = ? AND started_at < ? ORDER BY started_at DESC, id DESC LIMIT ?",
        )
        .bind(self.user.to_string())
        .bind(before.unwrap_or(i64::MAX))
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok((
                    r.try_get("id")?,
                    cedar_egress::Call {
                        owner: self.user.to_string(),
                        run_id: None,
                        tool: None,
                        api: r.try_get("api")?,
                        host: r.try_get("host")?,
                        method: r.try_get("method")?,
                        url: r.try_get("url")?,
                        request: r.try_get("request")?,
                        status: r.try_get::<Option<i64>, _>("status")?.map(|s| s as u16),
                        response: r.try_get("response")?,
                        error: r.try_get("error")?,
                        started_at: r.try_get("started_at")?,
                        duration_ms: r.try_get("duration_ms")?,
                    },
                ))
            })
            .collect()
    }

    /// Forget this user's requests to outside APIs.
    pub async fn clear_egress_calls(&self) -> Result<()> {
        sqlx::query("DELETE FROM egress_calls WHERE user_id = ?").bind(self.user.to_string()).execute(&self.pool).await?;
        Ok(())
    }

    /// The contributions of one conversation that were not withdrawn.
    pub async fn contributions_of(&self, conversation_id: Uuid) -> Result<Vec<Contribution>> {
        let rows = sqlx::query("SELECT * FROM contributions WHERE conversation_id = ? AND user_id = ? AND withdrawn_at IS NULL ORDER BY submitted_at DESC")
            .bind(conversation_id.to_string())
            .bind(self.user.to_string())
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(contribution_from_row).collect()
    }

    /// What the corpus answered about a contribution.
    pub async fn set_contribution_status(&self, id: &str, status: &str, released_in: &[String]) -> Result<()> {
        sqlx::query("UPDATE contributions SET status = ?, released_in = ?, checked_at = ? WHERE id = ?")
            .bind(status)
            .bind(serde_json::to_string(released_in)?)
            .bind(now_ms())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn mark_withdrawn(&self, id: &str) -> Result<()> {
        sqlx::query("UPDATE contributions SET withdrawn_at = COALESCE(withdrawn_at, ?) WHERE id = ?")
            .bind(now_ms())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // -- settings ---------------------------------------------------------------------------

    pub async fn preferences(&self) -> Result<Preferences> {
        self.setting("preferences").await
    }

    pub async fn set_preferences(&self, prefs: &Preferences) -> Result<()> {
        self.set_setting("preferences", prefs).await
    }

    /// How the user is told out of the app when a response finishes (see `channels`).
    pub async fn notification_settings(&self) -> Result<crate::channels::NotificationSettings> {
        self.setting("notifications").await
    }

    pub async fn set_notification_settings(&self, settings: &crate::channels::NotificationSettings) -> Result<()> {
        self.set_setting("notifications", settings).await
    }

    // -- push subscriptions -----------------------------------------------------------------

    /// Oldest first.
    pub async fn push_subscriptions(&self) -> Result<Vec<PushSubscription>> {
        let rows = sqlx::query("SELECT * FROM push_subscriptions WHERE user_id = ? ORDER BY created_at, id").bind(self.user.to_string()).fetch_all(&self.pool).await?;
        rows.iter().map(push_subscription_from_row).collect()
    }

    /// Add a browser's subscription, or refresh the keys of one with the same endpoint.
    pub async fn add_push_subscription(&self, endpoint: &str, p256dh: &str, auth: &str, user_agent: Option<&str>) -> Result<PushSubscription> {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO push_subscriptions (id, endpoint, p256dh, auth, user_agent, created_at, user_id) VALUES (?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT (endpoint) DO UPDATE SET user_id = excluded.user_id, p256dh = excluded.p256dh, auth = excluded.auth, user_agent = excluded.user_agent",
        )
        .bind(id.to_string())
        .bind(endpoint)
        .bind(p256dh)
        .bind(auth)
        .bind(user_agent)
        .bind(now_ms())
        .bind(self.user.to_string())
        .execute(&self.pool)
        .await?;
        let row = sqlx::query("SELECT * FROM push_subscriptions WHERE endpoint = ?").bind(endpoint).fetch_one(&self.pool).await?;
        push_subscription_from_row(&row)
    }

    pub async fn delete_push_subscription(&self, id: Uuid) -> Result<bool> {
        let res = sqlx::query("DELETE FROM push_subscriptions WHERE id = ? AND user_id = ?").bind(id.to_string()).bind(self.user.to_string()).execute(&self.pool).await?;
        Ok(res.rows_affected() == 1)
    }

    /// The browser unsubscribed itself: forget its endpoint.
    pub async fn delete_push_subscription_by_endpoint(&self, endpoint: &str) -> Result<bool> {
        let res = sqlx::query("DELETE FROM push_subscriptions WHERE endpoint = ? AND user_id = ?").bind(endpoint).bind(self.user.to_string()).execute(&self.pool).await?;
        Ok(res.rows_affected() == 1)
    }

    pub async fn touch_push_subscription(&self, id: Uuid) -> Result<()> {
        sqlx::query("UPDATE push_subscriptions SET last_used_at = ? WHERE id = ?")
            .bind(now_ms())
            .bind(id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // -- iPhones (APNs) -----------------------------------------------------------------------

    /// Oldest first.
    pub async fn apns_devices(&self) -> Result<Vec<ApnsDevice>> {
        let rows = sqlx::query("SELECT * FROM apns_devices WHERE user_id = ? ORDER BY created_at, id").bind(self.user.to_string()).fetch_all(&self.pool).await?;
        rows.iter().map(apns_device_from_row).collect()
    }

    /// Add an iPhone's device token, or rename the one that already has it.
    pub async fn add_apns_device(&self, token: &str, name: Option<&str>) -> Result<ApnsDevice> {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO apns_devices (id, token, name, created_at, user_id) VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT (token) DO UPDATE SET user_id = excluded.user_id, name = excluded.name",
        )
        .bind(id.to_string())
        .bind(token)
        .bind(name)
        .bind(now_ms())
        .bind(self.user.to_string())
        .execute(&self.pool)
        .await?;
        let row = sqlx::query("SELECT * FROM apns_devices WHERE token = ?").bind(token).fetch_one(&self.pool).await?;
        apns_device_from_row(&row)
    }

    pub async fn delete_apns_device(&self, id: Uuid) -> Result<bool> {
        let res = sqlx::query("DELETE FROM apns_devices WHERE id = ? AND user_id = ?").bind(id.to_string()).bind(self.user.to_string()).execute(&self.pool).await?;
        Ok(res.rows_affected() == 1)
    }

    /// The app turned push off, or moved to another server: forget its token.
    pub async fn delete_apns_device_by_token(&self, token: &str) -> Result<bool> {
        let res = sqlx::query("DELETE FROM apns_devices WHERE token = ? AND user_id = ?").bind(token).bind(self.user.to_string()).execute(&self.pool).await?;
        Ok(res.rows_affected() == 1)
    }

    pub async fn touch_apns_device(&self, id: Uuid) -> Result<()> {
        sqlx::query("UPDATE apns_devices SET last_used_at = ? WHERE id = ?")
            .bind(now_ms())
            .bind(id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // -- Android phones (FCM, UnifiedPush) ----------------------------------------------------

    /// Oldest first.
    pub async fn android_devices(&self) -> Result<Vec<AndroidDevice>> {
        let rows = sqlx::query("SELECT * FROM android_devices WHERE user_id = ? ORDER BY created_at, id").bind(self.user.to_string()).fetch_all(&self.pool).await?;
        rows.iter().map(android_device_from_row).collect()
    }

    /// Add an Android phone's token or endpoint, or update the one that already has it.
    pub async fn add_android_device(&self, transport: &str, token: &str, name: Option<&str>) -> Result<AndroidDevice> {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO android_devices (id, transport, token, name, created_at, user_id) VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT (token) DO UPDATE SET user_id = excluded.user_id, transport = excluded.transport, name = excluded.name",
        )
        .bind(id.to_string())
        .bind(transport)
        .bind(token)
        .bind(name)
        .bind(now_ms())
        .bind(self.user.to_string())
        .execute(&self.pool)
        .await?;
        let row = sqlx::query("SELECT * FROM android_devices WHERE token = ?").bind(token).fetch_one(&self.pool).await?;
        android_device_from_row(&row)
    }

    pub async fn delete_android_device(&self, id: Uuid) -> Result<bool> {
        let res = sqlx::query("DELETE FROM android_devices WHERE id = ? AND user_id = ?").bind(id.to_string()).bind(self.user.to_string()).execute(&self.pool).await?;
        Ok(res.rows_affected() == 1)
    }

    /// The app turned push off, or moved to another server: forget its token.
    pub async fn delete_android_device_by_token(&self, token: &str) -> Result<bool> {
        let res = sqlx::query("DELETE FROM android_devices WHERE token = ? AND user_id = ?").bind(token).bind(self.user.to_string()).execute(&self.pool).await?;
        Ok(res.rows_affected() == 1)
    }

    pub async fn touch_android_device(&self, id: Uuid) -> Result<()> {
        sqlx::query("UPDATE android_devices SET last_used_at = ? WHERE id = ?")
            .bind(now_ms())
            .bind(id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// The server's, not a user's: the id of the last notification taken from cedar's event
    /// stream (0: none yet).
    pub async fn notifications_cursor(&self) -> Result<i64> {
        let row = sqlx::query("SELECT value FROM settings WHERE key = 'notifications_cursor'")
            .fetch_optional(&self.pool)
            .await?;
        match row {
            Some(r) => Ok(serde_json::from_str(r.try_get("value")?)?),
            None => Ok(0),
        }
    }

    pub async fn set_notifications_cursor(&self, id: i64) -> Result<()> {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES ('notifications_cursor', ?) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )
        .bind(id.to_string())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The server's: the Slack app's tokens as saved in Settings -> Slack (`slack`), `{app_token,
    /// bot_token}`, when they are saved there rather than set in the environment.
    pub async fn slack_app(&self) -> Result<Option<(String, String)>> {
        let raw: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = 'slack_app'").fetch_optional(&self.pool).await?;
        let Some(raw) = raw else { return Ok(None) };
        let v: Value = serde_json::from_str(&raw)?;
        match (v["app_token"].as_str(), v["bot_token"].as_str()) {
            (Some(app), Some(bot)) => Ok(Some((app.to_string(), bot.to_string()))),
            _ => Ok(None),
        }
    }

    /// Save the Slack app's tokens, or (`None`) forget them.
    pub async fn set_slack_app(&self, tokens: Option<(&str, &str)>) -> Result<()> {
        match tokens {
            Some((app, bot)) => {
                sqlx::query("INSERT INTO settings (key, value) VALUES ('slack_app', ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value")
                    .bind(serde_json::json!({ "app_token": app, "bot_token": bot }).to_string())
                    .execute(&self.pool)
                    .await?;
            }
            None => {
                sqlx::query("DELETE FROM settings WHERE key = 'slack_app'").execute(&self.pool).await?;
            }
        }
        Ok(())
    }

    // -- schedules --------------------------------------------------------------------------

    pub async fn create_schedule(&self, new: &NewSchedule<'_>) -> Result<Schedule> {
        let id = Uuid::now_v7();
        let now = now_ms();
        sqlx::query(
            "INSERT INTO schedules (id, user_id, title, prompt, model, reasoning, source_conversation_id, tools, notify, frequency, \
             weekday, time_of_day, timezone, enabled, next_run_at, created_at, updated_at, trigger_kind, trigger, hook_id, \
             hook_secret, min_interval_secs, max_runs_per_day, hold_writes) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id.to_string())
        .bind(self.user.to_string())
        .bind(new.title)
        .bind(new.prompt)
        .bind(new.model)
        .bind(new.reasoning)
        .bind(new.source_conversation_id.map(|c| c.to_string()))
        .bind(to_json(new.tools)?)
        .bind(new.notify)
        .bind(new.frequency)
        .bind(new.weekday.map(i64::from))
        .bind(new.time_of_day)
        .bind(new.timezone)
        .bind(new.next_run_at.timestamp_millis())
        .bind(now)
        .bind(now)
        .bind(new.trigger_kind)
        .bind(to_json(new.trigger)?)
        .bind(new.hook_id)
        .bind(new.hook_secret)
        .bind(new.min_interval_secs.map(i64::from))
        .bind(new.max_runs_per_day.map(i64::from))
        .bind(new.hold_writes as i64)
        .execute(&self.pool)
        .await?;
        Ok(self.get_schedule(id).await?.expect("just inserted"))
    }

    pub async fn get_schedule(&self, id: Uuid) -> Result<Option<Schedule>> {
        let row = sqlx::query("SELECT * FROM schedules WHERE id = ? AND user_id = ?").bind(id.to_string()).bind(self.user.to_string()).fetch_optional(&self.pool).await?;
        row.as_ref().map(schedule_from_row).transpose()
    }

    /// Enabled schedules first, soonest first.
    pub async fn list_schedules(&self) -> Result<Vec<Schedule>> {
        let rows = sqlx::query("SELECT * FROM schedules WHERE user_id = ? ORDER BY enabled DESC, next_run_at, id").bind(self.user.to_string()).fetch_all(&self.pool).await?;
        rows.iter().map(schedule_from_row).collect()
    }

    pub async fn count_schedules(&self) -> Result<i64> {
        Ok(sqlx::query("SELECT COUNT(*) AS n FROM schedules WHERE user_id = ?").bind(self.user.to_string()).fetch_one(&self.pool).await?.try_get("n")?)
    }

    /// The classic schedules (`time` triggers), as `/api/schedules` lists them for apps from
    /// before agents had other triggers.
    pub async fn list_time_schedules(&self) -> Result<Vec<Schedule>> {
        let rows = sqlx::query("SELECT * FROM schedules WHERE user_id = ? AND trigger_kind = 'time' ORDER BY enabled DESC, next_run_at, id").bind(self.user.to_string()).fetch_all(&self.pool).await?;
        rows.iter().map(schedule_from_row).collect()
    }

    /// Across users: a webhook's caller knows the hook, not whose agent it is.
    pub async fn get_schedule_by_hook(&self, hook_id: &str) -> Result<Option<Schedule>> {
        let row = sqlx::query("SELECT * FROM schedules WHERE hook_id = ?").bind(hook_id).fetch_optional(&self.pool).await?;
        row.as_ref().map(schedule_from_row).transpose()
    }

    /// Write back a schedule's editable fields (everything but its id, origin and timestamps).
    /// `retriggered` says the trigger itself changed: what the old one had seen is dropped, and a
    /// check of it that is still under way won't write its result.
    pub async fn update_schedule(&self, s: &Schedule, retriggered: bool) -> Result<bool> {
        let res = sqlx::query(
            "UPDATE schedules SET title = ?, prompt = ?, model = ?, reasoning = ?, tools = ?, notify = ?, frequency = ?, \
             weekday = ?, time_of_day = ?, timezone = ?, enabled = ?, next_run_at = ?, updated_at = ?, trigger_kind = ?, \
             trigger = ?, hook_id = ?, hook_secret = ?, min_interval_secs = ?, max_runs_per_day = ?, hold_writes = ? WHERE id = ?",
        )
        .bind(&s.title)
        .bind(&s.prompt)
        .bind(&s.model)
        .bind(&s.reasoning)
        .bind(to_json(s.tools.as_ref())?)
        .bind(&s.notify)
        .bind(&s.frequency)
        .bind(s.weekday.map(i64::from))
        .bind(&s.time_of_day)
        .bind(&s.timezone)
        .bind(s.enabled as i64)
        .bind(s.next_run_at.timestamp_millis())
        .bind(now_ms())
        .bind(&s.trigger_kind)
        .bind(to_json(s.trigger.as_ref())?)
        .bind(&s.hook_id)
        .bind(&s.hook_secret)
        .bind(s.min_interval_secs.map(i64::from))
        .bind(s.max_runs_per_day.map(i64::from))
        .bind(s.hold_writes as i64)
        .bind(s.id.to_string())
        .execute(&self.pool)
        .await?;
        if retriggered {
            sqlx::query("UPDATE schedules SET trigger_rev = trigger_rev + 1, state = NULL, last_error = NULL, failures = 0, last_checked_at = NULL WHERE id = ?")
                .bind(s.id.to_string())
                .execute(&self.pool)
                .await?;
        }
        Ok(res.rows_affected() == 1)
    }

    /// Record the user's decision on a suggested follow-up. The first decision stands: asking
    /// again returns it.
    pub async fn decide_followup(&self, turn_id: Uuid, call_id: &str, status: &str, schedule_id: Option<Uuid>) -> Result<Followup> {
        sqlx::query("INSERT OR IGNORE INTO followups (turn_id, call_id, status, schedule_id, decided_at) VALUES (?, ?, ?, ?, ?)")
            .bind(turn_id.to_string())
            .bind(call_id)
            .bind(status)
            .bind(schedule_id.map(|s| s.to_string()))
            .bind(now_ms())
            .execute(&self.pool)
            .await?;
        Ok(self.get_followup(turn_id, call_id).await?.expect("just inserted"))
    }

    pub async fn get_followup(&self, turn_id: Uuid, call_id: &str) -> Result<Option<Followup>> {
        let row = sqlx::query("SELECT * FROM followups WHERE turn_id = ? AND call_id = ?").bind(turn_id.to_string()).bind(call_id).fetch_optional(&self.pool).await?;
        row.as_ref().map(followup_from_row).transpose()
    }

    // -- feedback on what couldn't be done ------------------------------------------------------

    /// Record the user's decision on a report from a turn: `Some` sends it as feedback, `None`
    /// dismisses it. The first decision stands, as for follow-ups.
    pub async fn decide_feedback(&self, turn_id: Uuid, call_id: &str, sent: Option<&NewFeedback<'_>>) -> Result<Feedback> {
        sqlx::query(
            "INSERT OR IGNORE INTO feedback (id, user_id, turn_id, call_id, status, summary, category, needed, comment, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(self.user.to_string())
        .bind(turn_id.to_string())
        .bind(call_id)
        .bind(if sent.is_some() { "sent" } else { "dismissed" })
        .bind(sent.map(|f| f.summary))
        .bind(sent.map(|f| f.category))
        .bind(sent.and_then(|f| f.needed))
        .bind(sent.and_then(|f| f.comment))
        .bind(now_ms())
        .execute(&self.pool)
        .await?;
        Ok(self.get_feedback_of(turn_id, call_id).await?.expect("just inserted"))
    }

    pub async fn get_feedback_of(&self, turn_id: Uuid, call_id: &str) -> Result<Option<Feedback>> {
        let row = sqlx::query("SELECT * FROM feedback WHERE turn_id = ? AND call_id = ? AND user_id = ?")
            .bind(turn_id.to_string())
            .bind(call_id)
            .bind(self.user.to_string())
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(feedback_from_row).transpose()
    }

    /// The decisions made on the reports in a conversation's turns.
    pub async fn list_conversation_feedback(&self, conversation_id: Uuid) -> Result<Vec<Feedback>> {
        let rows = sqlx::query("SELECT f.* FROM feedback f JOIN turns t ON t.id = f.turn_id WHERE t.conversation_id = ? AND f.user_id = ? ORDER BY f.created_at, f.id")
            .bind(conversation_id.to_string())
            .bind(self.user.to_string())
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(feedback_from_row).collect()
    }

    /// The reports sent as feedback, newest first: this user's, or with `everyone` (for whoever
    /// runs the server) all users', each with its sender's name.
    pub async fn list_feedback(&self, everyone: bool, limit: u32) -> Result<Vec<Feedback>> {
        let rows = sqlx::query(
            "SELECT f.*, u.name AS user_name FROM feedback f JOIN users u ON u.id = f.user_id \
             WHERE f.status = 'sent' AND (?1 OR f.user_id = ?2) ORDER BY f.created_at DESC, f.id DESC LIMIT ?3",
        )
        .bind(everyone)
        .bind(self.user.to_string())
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await?;
        let mut out: Vec<Feedback> = rows.iter().map(feedback_from_row).collect::<Result<_>>()?;
        if !everyone {
            for f in &mut out {
                f.user_name = None;
            }
        }
        Ok(out)
    }

    /// Delete one sent report: one's own, or with `everyone` anyone's.
    pub async fn delete_feedback(&self, id: Uuid, everyone: bool) -> Result<bool> {
        let res = sqlx::query("DELETE FROM feedback WHERE id = ?1 AND status = 'sent' AND (?2 OR user_id = ?3)")
            .bind(id.to_string())
            .bind(everyone)
            .bind(self.user.to_string())
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() == 1)
    }

    /// The decisions made on the follow-ups suggested in a conversation's turns.
    pub async fn list_followups(&self, conversation_id: Uuid) -> Result<Vec<Followup>> {
        let rows = sqlx::query("SELECT f.* FROM followups f JOIN turns t ON t.id = f.turn_id WHERE t.conversation_id = ? ORDER BY f.decided_at, f.call_id")
            .bind(conversation_id.to_string())
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(followup_from_row).collect()
    }

    /// Record what a check came to. Nothing is written if the trigger was edited since the check
    /// began (`rev` no longer matches): the new trigger starts from scratch.
    pub async fn mark_polled(&self, id: Uuid, p: &Polled<'_>) -> Result<bool> {
        let res = sqlx::query(
            "UPDATE schedules SET state = ?, next_run_at = ?, last_checked_at = ?, last_error = ?, failures = ? \
             WHERE id = ? AND trigger_rev = ?",
        )
        .bind(to_json(p.state)?)
        .bind(p.next_run_at.timestamp_millis())
        .bind(p.checked_at.timestamp_millis())
        .bind(p.error)
        .bind(p.failures as i64)
        .bind(id.to_string())
        .bind(p.rev)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() == 1)
    }

    /// Switch an agent off without touching anything else (a one-off that has run).
    pub async fn disable_schedule(&self, id: Uuid) -> Result<()> {
        sqlx::query("UPDATE schedules SET enabled = 0, next_run_at = ? WHERE id = ?").bind(NEVER_MS).bind(id.to_string()).execute(&self.pool).await?;
        Ok(())
    }

    /// How many runs events started for an agent since `since` ("run now" doesn't count).
    pub async fn count_schedule_runs_since(&self, id: Uuid, since: DateTime<Utc>) -> Result<i64> {
        Ok(sqlx::query("SELECT COUNT(*) AS n FROM schedule_runs WHERE schedule_id = ? AND manual = 0 AND started_at >= ?")
            .bind(id.to_string())
            .bind(since.timestamp_millis())
            .fetch_one(&self.pool)
            .await?
            .try_get("n")?)
    }

    /// The latest runs of every agent, newest first; `before` (a run's `started_at`) pages back.
    pub async fn list_activity(&self, before: Option<DateTime<Utc>>, limit: u32) -> Result<Vec<ActivityRow>> {
        let rows = sqlx::query(
            "SELECT r.*, s.title AS agent_title, s.trigger_kind AS agent_kind FROM schedule_runs r \
             JOIN schedules s ON s.id = r.schedule_id WHERE s.user_id = ? AND r.started_at < ? ORDER BY r.started_at DESC, r.id DESC LIMIT ?",
        )
        .bind(self.user.to_string())
        .bind(before.map_or(i64::MAX, |t| t.timestamp_millis()))
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| Ok(ActivityRow { run: schedule_run_from_row(r)?, agent_title: r.try_get("agent_title")?, trigger_kind: r.try_get("agent_kind")? }))
            .collect()
    }

    /// Deleting a schedule takes its runs and the conversations they created with it.
    pub async fn delete_schedule(&self, id: Uuid) -> Result<bool> {
        let res = sqlx::query("DELETE FROM schedules WHERE id = ? AND user_id = ?").bind(id.to_string()).bind(self.user.to_string()).execute(&self.pool).await?;
        Ok(res.rows_affected() == 1)
    }

    /// Across users: enabled schedules whose next run is at or before `now`, earliest first.
    pub async fn due_schedules(&self, now: DateTime<Utc>) -> Result<Vec<Schedule>> {
        let rows = sqlx::query("SELECT * FROM schedules WHERE enabled = 1 AND next_run_at <= ? ORDER BY next_run_at, id")
            .bind(now.timestamp_millis())
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(schedule_from_row).collect()
    }

    /// Record a firing: when it ran and, unless `next_run_at` is `None` (a manual run), when the
    /// next one is due.
    pub async fn mark_fired(&self, id: Uuid, last_run_at: DateTime<Utc>, next_run_at: Option<DateTime<Utc>>) -> Result<()> {
        sqlx::query("UPDATE schedules SET last_run_at = ?, next_run_at = COALESCE(?, next_run_at) WHERE id = ?")
            .bind(last_run_at.timestamp_millis())
            .bind(next_run_at.map(|t| t.timestamp_millis()))
            .bind(id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// A conversation that belongs to a schedule: hidden from the main list, deleted with it.
    pub async fn create_scheduled_conversation(&self, schedule_id: Uuid, title: &str) -> Result<Conversation> {
        let id = Uuid::now_v7();
        let now = now_ms();
        sqlx::query("INSERT INTO conversations (id, user_id, title, schedule_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)")
            .bind(id.to_string())
            .bind(self.user.to_string())
            .bind(title)
            .bind(schedule_id.to_string())
            .bind(now)
            .bind(now)
            .execute(&self.pool)
            .await?;
        Ok(self.get_conversation(id).await?.expect("just inserted"))
    }

    pub async fn insert_schedule_run(&self, new: &NewScheduleRun) -> Result<ScheduleRun> {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO schedule_runs (id, schedule_id, conversation_id, turn_id, due_at, started_at, manual, error, cause) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id.to_string())
        .bind(new.schedule_id.to_string())
        .bind(new.conversation_id.map(|c| c.to_string()))
        .bind(new.turn_id.map(|t| t.to_string()))
        .bind(new.due_at.timestamp_millis())
        .bind(now_ms())
        .bind(new.manual as i64)
        .bind(&new.error)
        .bind(to_json(new.cause.as_ref())?)
        .execute(&self.pool)
        .await?;
        let row = sqlx::query("SELECT * FROM schedule_runs WHERE id = ?").bind(id.to_string()).fetch_one(&self.pool).await?;
        schedule_run_from_row(&row)
    }

    /// Newest first.
    pub async fn list_schedule_runs(&self, schedule_id: Uuid, limit: u32) -> Result<Vec<ScheduleRun>> {
        let rows = sqlx::query("SELECT * FROM schedule_runs WHERE schedule_id = ? ORDER BY started_at DESC, id DESC LIMIT ?")
            .bind(schedule_id.to_string())
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(schedule_run_from_row).collect()
    }

    /// Every turn of every conversation the schedule created, so their cedar runs can be deleted.
    pub async fn list_schedule_turns(&self, schedule_id: Uuid) -> Result<Vec<Turn>> {
        let rows = sqlx::query(&format!(
            "SELECT {} FROM turns t JOIN conversations c ON c.id = t.conversation_id WHERE c.schedule_id = ? ORDER BY t.created_at",
            TURN_COLS.split(", ").map(|c| format!("t.{c}")).collect::<Vec<_>>().join(", ")
        ))
        .bind(schedule_id.to_string())
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(turn_from_row).collect()
    }
}

/// A Slack account linked to a person here (`slack`).
#[derive(Debug, Clone, Serialize)]
pub struct SlackLink {
    pub team: String,
    pub team_name: Option<String>,
    pub slack_user: String,
    pub name: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// The conversation a Slack thread is, and who started it.
#[derive(Debug, Clone)]
pub struct SlackThread {
    pub conversation_id: Uuid,
    pub team: String,
    pub slack_user: String,
    /// The person here whose conversation it is.
    pub user_id: Uuid,
}

/// Where a turn a Slack message started is answered.
#[derive(Debug, Clone)]
pub struct SlackTurn {
    pub turn_id: Uuid,
    pub channel: String,
    pub thread_ts: String,
    pub message_ts: String,
    pub answered: bool,
}

fn slack_turn_from_row(r: &SqliteRow) -> Result<SlackTurn> {
    Ok(SlackTurn {
        turn_id: Uuid::parse_str(r.try_get("turn_id")?)?,
        channel: r.try_get("channel")?,
        thread_ts: r.try_get("thread_ts")?,
        message_ts: r.try_get("message_ts")?,
        answered: r.try_get::<i64, _>("answered")? != 0,
    })
}

impl Store {
    // -- Slack ------------------------------------------------------------------------------

    /// Across users: who a Slack account is here.
    pub async fn slack_user(&self, team: &str, slack_user: &str) -> Result<Option<Uuid>> {
        let id: Option<String> = sqlx::query_scalar("SELECT user_id FROM slack_links WHERE team = ? AND slack_user = ?")
            .bind(team)
            .bind(slack_user)
            .fetch_optional(&self.pool)
            .await?;
        id.map(|id| Ok(Uuid::parse_str(&id)?)).transpose()
    }

    /// Make a Slack account this user's, whoever's it was.
    pub async fn link_slack(&self, team: &str, team_name: Option<&str>, slack_user: &str, name: Option<&str>) -> Result<()> {
        sqlx::query(
            "INSERT INTO slack_links (team, slack_user, user_id, name, team_name, created_at) VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT (team, slack_user) DO UPDATE SET user_id = excluded.user_id, name = excluded.name, \
             team_name = excluded.team_name, created_at = excluded.created_at",
        )
        .bind(team)
        .bind(slack_user)
        .bind(self.user.to_string())
        .bind(name)
        .bind(team_name)
        .bind(now_ms())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// This user's Slack accounts, oldest link first.
    pub async fn slack_links(&self) -> Result<Vec<SlackLink>> {
        let rows = sqlx::query("SELECT * FROM slack_links WHERE user_id = ? ORDER BY created_at, team, slack_user")
            .bind(self.user.to_string())
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| {
                Ok(SlackLink {
                    team: r.try_get("team")?,
                    team_name: r.try_get("team_name")?,
                    slack_user: r.try_get("slack_user")?,
                    name: r.try_get("name")?,
                    created_at: to_dt(r.try_get("created_at")?),
                })
            })
            .collect()
    }

    /// Unlink one of this user's Slack accounts. Its threads stay this user's conversations,
    /// but nobody can continue them from Slack until the account is linked again.
    pub async fn unlink_slack(&self, team: &str, slack_user: &str) -> Result<bool> {
        let done = sqlx::query("DELETE FROM slack_links WHERE team = ? AND slack_user = ? AND user_id = ?")
            .bind(team)
            .bind(slack_user)
            .bind(self.user.to_string())
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Across users: the conversation a Slack thread is.
    pub async fn slack_thread(&self, channel: &str, thread_ts: &str) -> Result<Option<SlackThread>> {
        let row = sqlx::query(
            "SELECT s.conversation_id, s.team, s.slack_user, c.user_id FROM slack_threads s \
             JOIN conversations c ON c.id = s.conversation_id WHERE s.channel = ? AND s.thread_ts = ?",
        )
        .bind(channel)
        .bind(thread_ts)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|r| {
            Ok(SlackThread {
                conversation_id: Uuid::parse_str(r.try_get("conversation_id")?)?,
                team: r.try_get("team")?,
                slack_user: r.try_get("slack_user")?,
                user_id: Uuid::parse_str(r.try_get("user_id")?)?,
            })
        })
        .transpose()
    }

    /// Make a Slack thread one of this user's conversations.
    pub async fn add_slack_thread(&self, channel: &str, thread_ts: &str, conversation_id: Uuid, team: &str, slack_user: &str) -> Result<()> {
        sqlx::query(
            "INSERT OR REPLACE INTO slack_threads (channel, thread_ts, conversation_id, team, slack_user, created_at) \
             SELECT ?, ?, id, ?, ?, ? FROM conversations WHERE id = ? AND user_id = ?",
        )
        .bind(channel)
        .bind(thread_ts)
        .bind(team)
        .bind(slack_user)
        .bind(now_ms())
        .bind(conversation_id.to_string())
        .bind(self.user.to_string())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Whether one of this user's conversations is a Slack thread.
    pub async fn is_slack_conversation(&self, conversation_id: Uuid) -> Result<bool> {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM slack_threads s JOIN conversations c ON c.id = s.conversation_id \
             WHERE s.conversation_id = ? AND c.user_id = ?",
        )
        .bind(conversation_id.to_string())
        .bind(self.user.to_string())
        .fetch_one(&self.pool)
        .await?;
        Ok(n > 0)
    }

    /// Note that a Slack message started a turn, and where its answer goes.
    pub async fn add_slack_turn(&self, turn_id: Uuid, channel: &str, thread_ts: &str, message_ts: &str) -> Result<()> {
        sqlx::query("INSERT OR IGNORE INTO slack_turns (turn_id, channel, thread_ts, message_ts) VALUES (?, ?, ?, ?)")
            .bind(turn_id.to_string())
            .bind(channel)
            .bind(thread_ts)
            .bind(message_ts)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Across users: where a turn is answered, if a Slack message started it.
    pub async fn slack_turn(&self, turn_id: Uuid) -> Result<Option<SlackTurn>> {
        let row = sqlx::query("SELECT * FROM slack_turns WHERE turn_id = ?").bind(turn_id.to_string()).fetch_optional(&self.pool).await?;
        row.as_ref().map(slack_turn_from_row).transpose()
    }

    /// Across users: take the answering of a turn on. `true` once, for whoever takes it first, so
    /// an answer is posted once even when two things learn that the run ended.
    pub async fn claim_slack_answer(&self, turn_id: Uuid) -> Result<bool> {
        let done = sqlx::query("UPDATE slack_turns SET answered = 1 WHERE turn_id = ? AND answered = 0")
            .bind(turn_id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Across users: the Slack turns not answered yet, each with whose it is.
    pub async fn unanswered_slack_turns(&self) -> Result<Vec<(SlackTurn, Uuid)>> {
        let rows = sqlx::query(
            "SELECT s.*, c.user_id FROM slack_turns s JOIN turns t ON t.id = s.turn_id \
             JOIN conversations c ON c.id = t.conversation_id WHERE s.answered = 0",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(|r| Ok((slack_turn_from_row(r)?, Uuid::parse_str(r.try_get("user_id")?)?))).collect()
    }

    /// Across users: what was posted about a turn under `key`: its ts, and what it asked.
    pub async fn slack_prompt(&self, turn_id: Uuid, key: &str) -> Result<Option<(String, Option<Value>)>> {
        let row = sqlx::query("SELECT ts, data FROM slack_prompts WHERE turn_id = ? AND key = ?")
            .bind(turn_id.to_string())
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        row.map(|r| {
            let data: Option<String> = r.try_get("data")?;
            Ok((r.try_get("ts")?, data.and_then(|d| serde_json::from_str(&d).ok())))
        })
        .transpose()
    }

    pub async fn set_slack_prompt(&self, turn_id: Uuid, key: &str, ts: &str, data: Option<&Value>) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO slack_prompts (turn_id, key, ts, data) VALUES (?, ?, ?, ?)")
            .bind(turn_id.to_string())
            .bind(key)
            .bind(ts)
            .bind(data.map(Value::to_string))
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

/// A short title from the first line of a message. A line that leaves a quotation or a bracket
/// open (a pasted product name that begins on it, say) is not finished: the title goes on with
/// the next line.
pub fn title_from(prompt: &str) -> String {
    const MAX_CHARS: usize = 60;
    let open = |s: &str| {
        let n = |c: char| s.matches(c).count();
        n('"') % 2 == 1 || n('\u{201c}') > n('\u{201d}') || n('(') > n(')') || n('[') > n(']')
    };
    let mut lines = prompt.lines().map(str::trim).filter(|l| !l.is_empty());
    let mut joined = lines.next().unwrap_or("New chat").to_string();
    while open(&joined) && joined.chars().count() <= MAX_CHARS {
        let Some(next) = lines.next() else { break };
        joined.push(' ');
        joined.push_str(next);
    }
    let line = joined.as_str();
    if line.chars().count() <= MAX_CHARS {
        return line.to_string();
    }
    let cut: String = line.chars().take(MAX_CHARS).collect();
    let cut = cut.rsplit_once(' ').map(|(head, _)| head).filter(|h| h.len() > 20).unwrap_or(&cut);
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn turns_are_numbered_and_name_the_conversation() {
        let store = Store::connect_memory().await.unwrap();
        let c = store.create_conversation(None).await.unwrap();
        assert!(c.title.is_none());
        let t1 = store.insert_turn(c.id, Uuid::new_v4(), "\n  first question\nmore", "queued", Some("m"), Some("high"), &[]).await.unwrap();
        let t2 = store.insert_turn(c.id, Uuid::new_v4(), "second", "queued", None, None, &[]).await.unwrap();
        assert_eq!((t1.seq, t2.seq), (1, 2));
        let c = store.get_conversation(c.id).await.unwrap().unwrap();
        assert_eq!(c.title.as_deref(), Some("first question"));

        store.update_turn(t1.id, "completed", Some("answer"), None, Some("end_turn")).await.unwrap();
        let turns = store.list_turns(c.id).await.unwrap();
        assert_eq!(turns[0].final_text.as_deref(), Some("answer"));
        assert_eq!(turns[0].stop_reason.as_deref(), Some("end_turn"));
        assert!(turns[0].finished_at.is_some() && !turns[0].seen);
        assert!(turns[1].finished_at.is_none());
        let (found, owner) = store.get_turn_by_run(t1.run_id).await.unwrap().unwrap();
        assert_eq!((found.id, owner), (t1.id, store.user()));

        assert!(store.delete_conversation(c.id).await.unwrap());
        assert!(store.get_turn(t2.id).await.unwrap().is_none());
    }

    /// One database, two users: each handle lists, finds and changes only its own user's rows.
    #[tokio::test]
    async fn users_see_only_what_is_theirs() {
        let owner = Store::connect_memory().await.unwrap();
        assert_eq!(owner.user(), owner.primary_user().await.unwrap());
        let ada = owner.create_user("Ada", "aa").await.unwrap();
        assert!(!ada.primary && ada.has_token);
        assert_eq!(owner.user_by_token("aa").await.unwrap().unwrap().id, ada.id);
        assert!(owner.user_by_token("bb").await.unwrap().is_none());
        let ada = owner.as_user(ada.id);

        // Conversations and their turns.
        let mine = owner.create_conversation(Some("Mine")).await.unwrap();
        let hers = ada.create_conversation(Some("Hers")).await.unwrap();
        assert_eq!((mine.user_id, hers.user_id), (owner.user(), ada.user()));
        let turn = ada.insert_turn(hers.id, Uuid::new_v4(), "a secret plan", "queued", None, None, &[]).await.unwrap();
        ada.update_turn(turn.id, "completed", Some("done"), None, Some("end_turn")).await.unwrap();
        assert!(owner.get_conversation(hers.id).await.unwrap().is_none());
        assert!(owner.get_turn(turn.id).await.unwrap().is_none());
        assert!(owner.list_turns(hers.id).await.unwrap().is_empty());
        let titles = |list: Vec<Conversation>| list.into_iter().map(|c| c.title.unwrap()).collect::<Vec<_>>();
        assert_eq!(titles(owner.list_conversations(10).await.unwrap()), ["Mine"]);
        assert_eq!(titles(ada.list_conversations(10).await.unwrap()), ["Hers"]);
        assert!(owner.search_conversations("secret", 10).await.unwrap().is_empty());
        assert_eq!(ada.search_conversations("secret", 10).await.unwrap().len(), 1);
        assert_eq!((owner.count_unseen().await.unwrap(), ada.count_unseen().await.unwrap()), (0, 1));
        assert!(owner.inbox(10).await.unwrap().is_empty());
        // Another user's can't be changed, starred, marked or deleted either.
        assert!(!owner.rename_conversation(hers.id, "Taken").await.unwrap());
        assert!(!owner.set_starred(hers.id, true).await.unwrap());
        assert!(!owner.set_turn_rating(turn.id, Some(1)).await.unwrap());
        assert_eq!(owner.mark_seen(hers.id).await.unwrap(), 0);
        assert!(!owner.delete_conversation(hers.id).await.unwrap());
        assert_eq!(ada.list_run_ids().await.unwrap(), [turn.run_id]);
        // The run names its turn's owner, for cedar's stream of everyone's finished runs.
        assert_eq!(owner.get_turn_by_run(turn.run_id).await.unwrap().unwrap().1, ada.user());

        // Settings and devices.
        ada.set_preferences(&Preferences { locale: Some("de".into()), ..Default::default() }).await.unwrap();
        assert_eq!(owner.preferences().await.unwrap().locale, None);
        assert_eq!(ada.preferences().await.unwrap().locale.as_deref(), Some("de"));
        let phone = owner.add_apns_device("token-1", Some("Phone")).await.unwrap();
        assert!(ada.apns_devices().await.unwrap().is_empty());
        assert!(!ada.delete_apns_device(phone.id).await.unwrap());
        // A phone that signs in as someone else is theirs from then on.
        ada.add_apns_device("token-1", Some("Phone")).await.unwrap();
        assert!(owner.apns_devices().await.unwrap().is_empty());
        assert_eq!(ada.apns_devices().await.unwrap().len(), 1);

        // Removing a user takes what was theirs; the primary user stays.
        assert!(!owner.delete_user(owner.user()).await.unwrap());
        assert!(owner.delete_user(ada.user()).await.unwrap());
        assert!(owner.get_turn_by_run(turn.run_id).await.unwrap().is_none());
        assert_eq!(owner.list_users().await.unwrap().len(), 1);
        assert_eq!(titles(owner.list_conversations(10).await.unwrap()), ["Mine"]);
    }

    #[tokio::test]
    async fn renamed_conversations_keep_their_title() {
        let store = Store::connect_memory().await.unwrap();
        let c = store.create_conversation(Some("Mine")).await.unwrap();
        store.insert_turn(c.id, Uuid::new_v4(), "hello", "queued", None, None, &[]).await.unwrap();
        assert_eq!(store.get_conversation(c.id).await.unwrap().unwrap().title.as_deref(), Some("Mine"));
    }

    #[tokio::test]
    async fn scheduled_conversations_are_hidden_and_go_with_their_schedule() {
        let store = Store::connect_memory().await.unwrap();
        let s = store
            .create_schedule(&NewSchedule {
                title: "Daily digest",
                prompt: "summarize",
                model: None,
                reasoning: None,
                source_conversation_id: None,
                tools: Some(&["weather".to_string()]),
                notify: Some("email"),
                frequency: "daily",
                weekday: None,
                time_of_day: "09:00",
                timezone: "UTC",
                next_run_at: to_dt(1_000),
                trigger_kind: "time",
                trigger: None,
                hook_id: None,
                hook_secret: None,
                min_interval_secs: None,
                max_runs_per_day: None,
                hold_writes: true,
            })
            .await
            .unwrap();
        assert!(s.enabled && s.last_run_at.is_none());
        assert_eq!((s.trigger_kind.as_str(), s.trigger_rev, s.failures), ("time", 0, 0));
        assert_eq!(s.tools, Some(vec!["weather".to_string()]));
        assert_eq!(s.notify.as_deref(), Some("email"));
        let mut changed = s.clone();
        changed.notify = None;
        store.update_schedule(&changed, false).await.unwrap();
        assert_eq!(store.get_schedule(s.id).await.unwrap().unwrap().notify, None);

        // What a check saw is kept for the trigger it was seen for, and dropped with it.
        let seen = serde_json::json!({ "last": "41.5" });
        let polled = |rev| Polled { rev, state: Some(&seen), next_run_at: to_dt(2_000), checked_at: to_dt(1_500), error: Some("flaky"), failures: 2 };
        assert!(store.mark_polled(s.id, &polled(0)).await.unwrap());
        let after = store.get_schedule(s.id).await.unwrap().unwrap();
        assert_eq!((after.state.clone(), after.last_error.as_deref(), after.failures), (Some(seen.clone()), Some("flaky"), 2));
        assert_eq!(after.next_run_at, to_dt(2_000));
        store.update_schedule(&after, true).await.unwrap();
        let edited = store.get_schedule(s.id).await.unwrap().unwrap();
        assert_eq!((edited.state.clone(), edited.last_error.clone(), edited.failures, edited.trigger_rev), (None, None, 0, 1));
        assert!(!store.mark_polled(s.id, &polled(0)).await.unwrap(), "a check of the old trigger writes nothing");
        assert_eq!(store.get_schedule(s.id).await.unwrap().unwrap().state, None);
        let plain = store.create_conversation(Some("Mine")).await.unwrap();
        let c = store.create_scheduled_conversation(s.id, "Daily digest · Mon").await.unwrap();
        assert_eq!(c.schedule_id, Some(s.id));
        let t = store.insert_turn(c.id, Uuid::new_v4(), "summarize", "queued", None, None, &[]).await.unwrap();
        assert_eq!(store.get_conversation(c.id).await.unwrap().unwrap().title.as_deref(), Some("Daily digest · Mon"));
        let run = store
            .insert_schedule_run(&NewScheduleRun {
                schedule_id: s.id,
                conversation_id: Some(c.id),
                turn_id: Some(t.id),
                due_at: to_dt(1_000),
                manual: false,
                error: None,
                cause: Some(serde_json::json!({ "kind": "clock", "summary": "on schedule" })),
            })
            .await
            .unwrap();
        assert_eq!(run.cause.as_ref().unwrap()["kind"], "clock");
        let feed = store.list_activity(None, 10).await.unwrap();
        assert_eq!((feed.len(), feed[0].agent_title.as_str(), feed[0].trigger_kind.as_str()), (1, "Daily digest", "time"));
        assert!(store.list_activity(Some(feed[0].run.started_at), 10).await.unwrap().is_empty());
        assert_eq!(store.count_schedule_runs_since(s.id, to_dt(0)).await.unwrap(), 1);
        assert_eq!(run.turn_id, Some(t.id));

        let listed: Vec<Uuid> = store.list_conversations(10).await.unwrap().iter().map(|c| c.id).collect();
        assert_eq!(listed, [plain.id], "scheduled conversations stay out of the main list");
        assert_eq!(store.list_schedule_turns(s.id).await.unwrap().len(), 1);

        store.mark_fired(s.id, to_dt(2_000), Some(to_dt(90_000))).await.unwrap();
        assert!(store.due_schedules(to_dt(80_000)).await.unwrap().is_empty());
        assert_eq!(store.due_schedules(to_dt(90_000)).await.unwrap().len(), 1);
        store.mark_fired(s.id, to_dt(3_000), None).await.unwrap();
        let s = store.get_schedule(s.id).await.unwrap().unwrap();
        assert_eq!((s.last_run_at, s.next_run_at), (Some(to_dt(3_000)), to_dt(90_000)));

        assert!(store.delete_schedule(s.id).await.unwrap());
        assert!(store.get_conversation(c.id).await.unwrap().is_none(), "its conversations are deleted too");
        assert!(store.get_turn(t.id).await.unwrap().is_none());
        assert!(store.list_schedule_runs(s.id, 10).await.unwrap().is_empty());
        assert!(store.get_conversation(plain.id).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn only_recent_questions_wait_under_now() {
        let store = Store::connect_memory().await.unwrap();
        let c = store.create_conversation(None).await.unwrap();
        let t = store.insert_turn(c.id, Uuid::new_v4(), "one", "queued", None, None, &[]).await.unwrap();
        store.update_turn(t.id, "completed", Some("Which hotel?"), None, Some("ask_user")).await.unwrap();
        let ids = |turns: Vec<TimelineTurn>| turns.into_iter().map(|t| t.turn_id).collect::<Vec<_>>();
        let week_ago = Utc::now() - chrono::Duration::days(7);
        assert_eq!(ids(store.timeline_now(10, week_ago).await.unwrap()), vec![t.id], "asked just now");
        let later = Utc::now() + chrono::Duration::minutes(1);
        assert!(store.timeline_now(10, later).await.unwrap().is_empty(), "asked before the cutoff: not under now");
        assert!(store.get_conversation(c.id).await.unwrap().unwrap().needs_answer, "the conversation still waits for it");
    }

    #[tokio::test]
    async fn finished_responses_are_unread_until_the_conversation_is_seen() {
        let store = Store::connect_memory().await.unwrap();
        let c = store.create_conversation(None).await.unwrap();
        let t1 = store.insert_turn(c.id, Uuid::new_v4(), "one", "queued", None, None, &[]).await.unwrap();
        let conv = store.get_conversation(c.id).await.unwrap().unwrap();
        assert!(!conv.unread && !conv.needs_answer, "nothing has finished");
        assert!(store.inbox(10).await.unwrap().is_empty());

        store.update_turn(t1.id, "completed", Some("a"), None, Some("ask_user")).await.unwrap();
        let conv = store.get_conversation(c.id).await.unwrap().unwrap();
        assert!(conv.unread && conv.needs_answer);
        let inbox = store.inbox(10).await.unwrap();
        assert_eq!(inbox.len(), 1);
        assert_eq!((inbox[0].turn_id, inbox[0].conversation_id), (t1.id, c.id));
        assert!(inbox[0].needs_answer && inbox[0].title.is_some());
        assert_eq!(store.count_unseen().await.unwrap(), 1);
        let listed = store.list_conversations(10).await.unwrap();
        assert!(listed[0].unread, "the list carries the marks too");

        assert_eq!(store.mark_seen(c.id).await.unwrap(), 1);
        assert_eq!(store.mark_seen(c.id).await.unwrap(), 0);
        let conv = store.get_conversation(c.id).await.unwrap().unwrap();
        assert!(!conv.unread && conv.needs_answer, "seen, but still waiting for the answer");
        assert!(store.inbox(10).await.unwrap().is_empty());

        // The answer's turn: the question is answered, and a stopped run is not announced.
        let t2 = store.insert_turn(c.id, Uuid::new_v4(), "b", "running", None, None, &[]).await.unwrap();
        assert!(!store.get_conversation(c.id).await.unwrap().unwrap().needs_answer);
        assert_eq!(store.mark_seen(c.id).await.unwrap(), 0, "a running turn can't be seen yet");
        store.update_turn(t2.id, "cancelled", None, None, None).await.unwrap();
        assert!(!store.get_conversation(c.id).await.unwrap().unwrap().unread);
        assert!(store.inbox(10).await.unwrap().is_empty());
        // A failure is.
        let t3 = store.insert_turn(c.id, Uuid::new_v4(), "c", "running", None, None, &[]).await.unwrap();
        store.update_turn(t3.id, "failed", None, Some("boom"), None).await.unwrap();
        assert!(store.get_conversation(c.id).await.unwrap().unwrap().unread);
        assert_eq!(store.inbox(10).await.unwrap()[0].status, "failed");

        assert_eq!(store.notifications_cursor().await.unwrap(), 0);
        store.set_notifications_cursor(42).await.unwrap();
        store.set_notifications_cursor(43).await.unwrap();
        assert_eq!(store.notifications_cursor().await.unwrap(), 43);
    }

    #[tokio::test]
    async fn notification_settings_and_push_subscriptions_round_trip() {
        use crate::channels::{Method, NotificationSettings};
        let store = Store::connect_memory().await.unwrap();
        assert_eq!(store.notification_settings().await.unwrap(), NotificationSettings::default());
        let settings = NotificationSettings { default_method: Method::Pushover, ..Default::default() };
        store.set_notification_settings(&settings).await.unwrap();
        store.set_notification_settings(&settings).await.unwrap();
        assert_eq!(store.notification_settings().await.unwrap(), settings);

        let a = store.add_push_subscription("https://push.example/a", "pk-a", "auth-a", Some("Firefox")).await.unwrap();
        let again = store.add_push_subscription("https://push.example/a", "pk-a2", "auth-a2", None).await.unwrap();
        assert_eq!(a.id, again.id, "the same endpoint is one subscription");
        assert_eq!((again.p256dh.as_str(), again.user_agent), ("pk-a2", None));
        let b = store.add_push_subscription("https://push.example/b", "pk-b", "auth-b", Some("Chrome")).await.unwrap();
        let listed = store.push_subscriptions().await.unwrap();
        assert_eq!(listed.iter().map(|s| s.id).collect::<Vec<_>>(), [a.id, b.id]);
        assert!(listed[0].last_used_at.is_none());
        store.touch_push_subscription(a.id).await.unwrap();
        assert!(store.push_subscriptions().await.unwrap()[0].last_used_at.is_some());
        // The page never sees the keys.
        let json = serde_json::to_string(&listed).unwrap();
        assert!(!json.contains("pk-") && !json.contains("auth-") && !json.contains("push.example"));
        assert!(store.delete_push_subscription_by_endpoint("https://push.example/b").await.unwrap());
        assert!(store.delete_push_subscription(a.id).await.unwrap());
        assert!(!store.delete_push_subscription(a.id).await.unwrap());
        assert!(store.push_subscriptions().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn apns_devices_round_trip() {
        let store = Store::connect_memory().await.unwrap();
        let a = store.add_apns_device("aa".repeat(32).as_str(), Some("Hannes's iPhone")).await.unwrap();
        let again = store.add_apns_device("aa".repeat(32).as_str(), Some("iPhone 16")).await.unwrap();
        assert_eq!(a.id, again.id, "the same token is one device");
        assert_eq!(again.name.as_deref(), Some("iPhone 16"));
        let b = store.add_apns_device("bb".repeat(32).as_str(), None).await.unwrap();
        let listed = store.apns_devices().await.unwrap();
        assert_eq!(listed.iter().map(|d| d.id).collect::<Vec<_>>(), [a.id, b.id]);
        assert!(listed[0].last_used_at.is_none());
        store.touch_apns_device(a.id).await.unwrap();
        assert!(store.apns_devices().await.unwrap()[0].last_used_at.is_some());
        // The page never sees the tokens.
        let json = serde_json::to_string(&listed).unwrap();
        assert!(!json.contains("aaaa") && !json.contains("bbbb"));
        assert!(store.delete_apns_device_by_token(&"bb".repeat(32)).await.unwrap());
        assert!(store.delete_apns_device(a.id).await.unwrap());
        assert!(!store.delete_apns_device(a.id).await.unwrap());
        assert!(store.apns_devices().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn android_devices_round_trip() {
        let store = Store::connect_memory().await.unwrap();
        let a = store.add_android_device("fcm", "fcm-token-a", Some("Pixel 8")).await.unwrap();
        let again = store.add_android_device("fcm", "fcm-token-a", Some("Pixel 9")).await.unwrap();
        assert_eq!(a.id, again.id, "the same token is one device");
        assert_eq!(again.name.as_deref(), Some("Pixel 9"));
        let b = store.add_android_device("unifiedpush", "https://ntfy.example/upabc?up=1", None).await.unwrap();
        let listed = store.android_devices().await.unwrap();
        assert_eq!(listed.iter().map(|d| d.id).collect::<Vec<_>>(), [a.id, b.id]);
        assert_eq!(listed[1].transport, "unifiedpush");
        assert!(listed[0].last_used_at.is_none());
        store.touch_android_device(a.id).await.unwrap();
        assert!(store.android_devices().await.unwrap()[0].last_used_at.is_some());
        // The page never sees the tokens.
        let json = serde_json::to_string(&listed).unwrap();
        assert!(!json.contains("fcm-token") && !json.contains("ntfy.example"), "{json}");
        assert!(json.contains("\"transport\":\"fcm\""), "{json}");
        assert!(store.delete_android_device_by_token("https://ntfy.example/upabc?up=1").await.unwrap());
        assert!(store.delete_android_device(a.id).await.unwrap());
        assert!(!store.delete_android_device(a.id).await.unwrap());
        assert!(store.android_devices().await.unwrap().is_empty());
    }

    #[test]
    fn titles_are_shortened_on_a_word_boundary() {
        assert_eq!(title_from("   "), "New chat");
        let t = title_from(&"word ".repeat(30));
        assert!(t.ends_with('…') && t.chars().count() <= 61);
        assert!(!t.contains("wor…"));
        assert_eq!(title_from("Is the \"Logitech\nMX Brio\" worth it?"), "Is the \"Logitech MX Brio\" worth it?");
        assert_eq!(title_from("Is the \u{201c}Logitech\nMX Brio\u{201d}\nworth it?"), "Is the \u{201c}Logitech MX Brio\u{201d}");
        assert_eq!(title_from("Compare these (a\nb"), "Compare these (a b");
    }

    #[tokio::test]
    async fn preferences_and_conversation_tools_round_trip() {
        let store = Store::connect_memory().await.unwrap();
        assert_eq!(store.preferences().await.unwrap(), Preferences::default());
        let prefs = Preferences {
            tools: Some(vec!["maps".into()]),
            timezone: Some("Europe/Zurich".into()),
            model: Some("m".into()),
            system: Some("be brief".into()),
            max_turns: Some(5),
            plan: Some("off".into()),
            plan_confirm: Some("always".into()),
            locale: Some("de-CH".into()),
        };
        store.set_preferences(&prefs).await.unwrap();
        store.set_preferences(&prefs).await.unwrap();
        assert_eq!(store.preferences().await.unwrap(), prefs);

        let c = store.create_conversation(None).await.unwrap();
        assert_eq!(c.tools, None);
        assert!(store.set_conversation_tools(c.id, Some(&["web_search".to_string()])).await.unwrap());
        assert_eq!(store.get_conversation(c.id).await.unwrap().unwrap().tools, Some(vec!["web_search".to_string()]));
        store.set_conversation_tools(c.id, None).await.unwrap();
        assert_eq!(store.get_conversation(c.id).await.unwrap().unwrap().tools, None);
    }

    #[tokio::test]
    async fn turns_keep_attachment_metadata() {
        let store = Store::connect_memory().await.unwrap();
        let c = store.create_conversation(None).await.unwrap();
        let files = vec![AttachmentInfo { name: "a.png".into(), media_type: "image/png".into(), size: 3 }];
        let with = store.insert_turn(c.id, Uuid::new_v4(), "look", "queued", None, None, &files).await.unwrap();
        let without = store.insert_turn(c.id, Uuid::new_v4(), "next", "queued", None, None, &[]).await.unwrap();
        assert_eq!(store.get_turn(with.id).await.unwrap().unwrap().attachments, files);
        assert!(store.get_turn(without.id).await.unwrap().unwrap().attachments.is_empty());
        let turns = store.list_turns(c.id).await.unwrap();
        assert_eq!(turns.iter().map(|t| t.attachments.len()).collect::<Vec<_>>(), [1, 0]);
    }

    #[tokio::test]
    async fn search_finds_titles_and_messages() {
        let store = Store::connect_memory().await.unwrap();
        let trip = store.create_conversation(None).await.unwrap();
        let t = store.insert_turn(trip.id, Uuid::new_v4(), "Plan a weekend in Lisbon", "queued", None, None, &[]).await.unwrap();
        let reply = format!("{} Take tram 28 to the Alfama district.\n\nThen eat. {}", "Intro. ".repeat(20), "More. ".repeat(40));
        store.update_turn(t.id, "completed", Some(&reply), None, None).await.unwrap();
        let doctors = store.create_conversation(Some("Ärzte in Zürich")).await.unwrap();
        let odd = store.create_conversation(Some("100% done_now")).await.unwrap();

        let ids = |hits: &[SearchHit]| hits.iter().map(|h| h.conversation.id).collect::<Vec<_>>();
        // A word of the prompt: found, with the passage it is in.
        let hits = store.search_conversations("LISBON", 10).await.unwrap();
        assert_eq!(ids(&hits), [trip.id]);
        assert_eq!(hits[0].snippet.as_deref(), Some("Plan a weekend in Lisbon"));
        // A word of the reply: the passage is cut out of the middle, on one line.
        let hits = store.search_conversations("alfama", 10).await.unwrap();
        let passage = hits[0].snippet.clone().unwrap();
        assert!(passage.starts_with('…') && passage.ends_with('…'), "{passage}");
        assert!(passage.contains("tram 28 to the Alfama district. Then eat."), "{passage}");
        assert!(passage.chars().count() <= SNIPPET_BEFORE + SNIPPET_AFTER + 2, "{passage}");
        // Every word has to be there, in the title or any message.
        let hits = store.search_conversations("lisbon tram", 10).await.unwrap();
        assert_eq!(ids(&hits), [trip.id]);
        // The title has "Lisbon", so the passage is the one with the other word.
        assert!(hits[0].snippet.as_deref().unwrap().contains("tram 28"), "{:?}", hits[0].snippet);
        assert!(store.search_conversations("tram berlin", 10).await.unwrap().is_empty());
        // A title alone matches too, without a passage; letters outside ASCII in either case.
        let hits = store.search_conversations("ärzte zürich", 10).await.unwrap();
        assert_eq!(ids(&hits), [doctors.id]);
        assert_eq!(hits[0].snippet, None);
        // LIKE's wildcards are plain characters in a search.
        assert_eq!(ids(&store.search_conversations("100%", 10).await.unwrap()), [odd.id]);
        assert_eq!(ids(&store.search_conversations("done_now", 10).await.unwrap()), [odd.id]);
        assert!(store.search_conversations("1_0", 10).await.unwrap().is_empty());
        assert!(store.search_conversations("%", 10).await.unwrap().len() == 1);
        assert!(store.search_conversations("   ", 10).await.unwrap().is_empty());
    }
}
