//! `cedar_help`: what Cedar can do and how it is set up, looked up in Cedar's own documentation.
//!
//! The two READMEs (the server's and the chat's) are compiled in, so the answer is the one for
//! the version that is running and nothing is fetched. A question finds the paragraphs that
//! answer it ([`Docs::search`]); a section's name reads it whole. Beside that there is a short
//! list of the things a person sets up ([`FEATURES`]), each with where that is done and, where
//! the server knows it, how it stands here ([`Setup`]).
//!
//! The tool changes nothing. Asked to set a feature up, it answers with `{"setup": {...}}`,
//! which the chat front end draws as a card with a button that opens that page of Settings and,
//! for what this computer can run itself, one that turns it on. A page or an email the run read
//! can therefore make the model suggest a setting, but never change one.

use super::{Tool, ToolContext};
use crate::media::speech::{Mode, State};
use crate::media::Media;
use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

/// The tool's name. Clients draw a `setup` in its result as a card.
pub const NAME: &str = "cedar_help";
/// Its group.
pub const GROUP: &str = "help";

/// The documentation, each with the name its sections are quoted under.
const SOURCES: &[(&str, &str)] = &[
    ("Cedar", include_str!("../../README.md")),
    ("Cedar chat", include_str!("../../chat/README.md")),
];

/// How many passages a question gets, and how much text in all and of each.
const MAX_PASSAGES: usize = 6;
const MAX_ANSWER_CHARS: usize = 6_000;
const MAX_PASSAGE_CHARS: usize = 1_500;
/// How much of a section read whole comes back.
const MAX_SECTION_CHARS: usize = 12_000;
const MAX_QUESTION_CHARS: usize = 500;
/// At most this many features are named for one question.
const MAX_FEATURES: usize = 3;

const NOTE_ANSWER: &str = "These are passages of Cedar's own documentation, for the version that \
    is running; answer from them and say so when they don't cover the question. Most of it is \
    written for whoever runs the server: tell the user what to do in the app (`settings` says \
    where), and leave out environment variables and API routes unless they ask. To read a \
    section whole, call again with `section`. A feature you have tools for in this run is on, \
    whatever `state` says. To have something set up, call again with `set_up`.";

const NOTE_SETUP: &str = "The user is shown this as a card with a button that opens that page of \
    Settings. Nothing is changed unless they press a button. Tell them in a sentence or two what \
    it takes and what it does; don't say it is set up.";

const NOTE_ONE_CLICK: &str = "The user is shown this as a card with a button that turns it on, \
    and one that opens that page of Settings. Nothing is changed or downloaded unless they \
    press a button. Tell them in a sentence or two what it does and what pressing it downloads; \
    don't say it is set up.";

const NOTE_ON: &str = "This is already on. Say so, and how to use it; the user is shown a card \
    with a button that opens that page of Settings, in case they want to change it.";

/// Something a person sets up.
struct Feature {
    id: &'static str,
    title: &'static str,
    /// Words of a question that bring it up, as [`terms`] leaves them.
    words: &'static [&'static str],
    /// Where it is set up in the chat, as its Settings name the page. Empty when only whoever
    /// runs the server can.
    settings: &'static str,
    /// What it takes.
    how: &'static str,
    /// The section that says more.
    section: &'static str,
}

const FEATURES: &[Feature] = &[
    Feature {
        id: "voice_input",
        title: "Voice input (speech to text)",
        words: &["voice", "speech", "dictate", "dictation", "microphone", "mic", "transcribe", "transcription", "talk", "speak", "recording"],
        settings: "Settings → Voice",
        how: "Off until someone chooses where recordings are written down: on this computer (Cedar \
              downloads a speech model of about 700 MB, and recordings stay on the computer), or \
              by a provider that speaks OpenAI's audio API (its address, a model and a key). Then \
              the message box has a microphone, and Cedar can write down audio files.",
        section: "Voice input",
    },
    Feature {
        id: "read_aloud",
        title: "Reading aloud (text to speech)",
        words: &["voice", "aloud", "tts", "speech", "speak", "narrate", "audio", "listen"],
        settings: "Settings → Voice → Text to speech",
        how: "Off until someone chooses where text is read aloud: on this computer (Cedar downloads \
              a model of about 180 MB; the text and the sound stay on the computer), or by a \
              provider (ElevenLabs, or one that speaks OpenAI's audio API). Then answers can be \
              read aloud and Cedar can make audio files.",
        section: "Text to speech",
    },
    Feature {
        id: "pictures",
        title: "Making pictures (image generation)",
        words: &["picture", "image", "draw", "drawing", "illustration", "photo"],
        settings: "Settings → Pictures",
        how: "Off until someone chooses where pictures are made: on this computer (a download of \
              about 6.7 GB, offered only on an Apple Silicon Mac with 16 GB of memory or a \
              graphics card of 6 GB or more), or by a provider that speaks OpenAI's images API \
              (its address, a model and a key).",
        section: "Pictures",
    },
    Feature {
        id: "web_search",
        title: "Web search",
        words: &["search", "web", "internet", "google", "brave", "searxng", "linkup", "online", "lookup"],
        settings: "Settings → Tools → Web search",
        how: "Needs a search engine: the address of a SearXNG instance, or an API key from Linkup \
              or Brave Search. The Tools page has a Connect button beside Web search that opens \
              the form; the admin password is asked for first.",
        section: "Integrations",
    },
    Feature {
        id: "google",
        title: "Gmail, Calendar, Drive, Docs, Sheets, Slides and Tasks",
        words: &["google", "gmail", "email", "mail", "calendar", "drive", "doc", "sheet", "slide", "task", "inbox", "event", "appointment"],
        settings: "Settings → Tools → Google",
        how: "Needs a Google OAuth client from your own Google Cloud project, saved once by \
              whoever runs the server (Settings → MCP servers walks through making one), and \
              then Connect, which signs in at Google. Each person can connect an account of \
              their own.",
        section: "Gmail and Calendar",
    },
    Feature {
        id: "slack",
        title: "Slack",
        words: &["slack", "channel", "workspace"],
        settings: "Settings → Slack",
        how: "Two things, apart: Cedar's own Slack tools need a bot token of a Slack app \
              installed to the workspace (or each person connects their own Slack account under \
              Settings → Tools), and talking to Cedar from Slack is set up on the Slack page.",
        section: "Slack",
    },
    Feature {
        id: "mcp",
        title: "MCP servers",
        words: &["mcp", "connector", "integration", "linear", "notion", "github", "plugin", "extension"],
        settings: "Settings → MCP servers",
        how: "Whoever runs the server adds an MCP server by its address, tests it, and approves \
              each of its tools before Cedar may use it. A server that asks to sign in does so \
              with OAuth.",
        section: "MCP servers",
    },
    Feature {
        id: "skills",
        title: "Skills",
        words: &["skill", "instruction", "playbook"],
        settings: "Settings → Skills",
        how: "A skill is a folder with instructions for a kind of task and the scripts they use. \
              Whoever runs the server installs them on the Skills page, or names a folder of them.",
        section: "Skills",
    },
    Feature {
        id: "models",
        title: "Models",
        words: &["model", "llm", "vllm", "ollama", "openai", "anthropic", "gpu"],
        settings: "Settings → Models",
        how: "Cedar answers with the models registered here: each is a server that runs one (its \
              address, the model's name and, where it asks for one, a key). Cedar checks the \
              address before it saves it.",
        section: "Models",
    },
    Feature {
        id: "memory",
        title: "Memory",
        words: &["memory", "remember", "forget", "preference"],
        settings: "Settings → Memory",
        how: "On by default. Cedar keeps the facts and preferences you state, what each \
              conversation was about and ways of working that went well. The Memory page lists \
              every one, and each can be pinned, archived or removed there.",
        section: "Memory",
    },
    Feature {
        id: "agents",
        title: "Agents (runs on a schedule)",
        words: &["agent", "schedule", "recurring", "daily", "weekly", "remind", "reminder", "cron", "automatic", "automation", "later", "trigger"],
        settings: "Agents",
        how: "An agent is a prompt that runs on a schedule, or when something outside starts it, \
              and tells you when it is done. Make one on the Agents page, or from a conversation \
              that did the work once. For a single later run, ask Cedar to check again at that \
              time.",
        section: "Agents",
    },
    Feature {
        id: "actions",
        title: "Saved actions",
        words: &["action", "teach", "workflow", "form", "booking"],
        settings: "Actions",
        how: "An action is something you showed Cedar how to do by recording your screen while \
              you do it, which it can then follow. Record one on the Actions page, in the \
              sidebar.",
        section: "Actions",
    },
    Feature {
        id: "credentials",
        title: "Saved credentials",
        words: &["credential", "password", "login", "key", "token", "secret", "vault", "bank", "card", "totp", "2fa"],
        settings: "Settings → Credentials",
        how: "Settings → Credentials keeps the API keys, logins, cards and bank details Cedar may \
              use for you. The model never sees a value: \
              Cedar types it on the site it belongs to, or adds it to a request to the host it \
              belongs to. Logins, cards and bank details need encryption turned on first \
              (Settings → Encryption); while it is on, Show values reads one back with the \
              password that unlocks Cedar.",
        section: "Credentials",
    },
    Feature {
        id: "phone",
        title: "The iOS and Android apps",
        words: &["phone", "iphone", "ios", "ipad", "android", "mobile", "pair", "pairing", "qr"],
        settings: "Settings → Phone",
        how: "The Phone page shows a QR code that the iOS and Android apps scan, which gives them \
              this server's address and access token. The apps connect over HTTPS only, for \
              example through Tailscale; the page lists what is still missing for that.",
        section: "Pairing the iOS and Android apps",
    },
    Feature {
        id: "notifications",
        title: "Notifications",
        words: &["notification", "notify", "alert", "push", "ping"],
        settings: "Settings → Notifications",
        how: "Cedar can tell you when a response is done or waits for you: in the app, and, once \
              allowed in the browser or the phone app, out of it.",
        section: "Notifications",
    },
    Feature {
        id: "encryption",
        title: "Lock and encryption",
        words: &["encryption", "encrypt", "lock", "password", "secure", "security"],
        settings: "Settings → Encryption",
        how: "Encrypts what Cedar keeps on its computer and puts a password in front of it. \
              Setting the password shows a recovery key once; from then on Cedar starts locked \
              until one of the two is entered.",
        section: "Lock and encryption",
    },
    Feature {
        id: "language",
        title: "Language",
        words: &["language", "german", "french", "spanish", "english", "translate", "locale"],
        settings: "Settings → Language",
        how: "The app and Cedar's answers are in English, German, French or Spanish; the Language \
              page changes it.",
        section: "Languages",
    },
    Feature {
        id: "browser",
        title: "A browser of Cedar's own",
        words: &["browser", "browse", "click", "website", "javascript", "chromium"],
        settings: "",
        how: "Only whoever runs the server can turn it on: BROWSER=on in cedar's environment, \
              with the browser image built, then a restart.",
        section: "The browser",
    },
    Feature {
        id: "computer",
        title: "Computer use",
        words: &["computer", "desktop", "screen", "mouse", "keyboard", "operate", "application"],
        settings: "",
        how: "Only whoever runs the server can turn it on: COMPUTER=on in cedar's environment, \
              then a restart. Cedar then works a desktop of its own, or, in the desktop app, \
              shows you steps on your screen or does them while you watch.",
        section: "The computer",
    },
];

/// The ids of [`FEATURES`], for the schema.
fn feature_ids() -> Vec<&'static str> {
    FEATURES.iter().map(|f| f.id).collect()
}

/// How the server stands, for what the tool can say about a feature: the media models as they
/// are when it is asked, and what else was known when the tools were put together.
#[derive(Clone, Default)]
pub struct Setup {
    pub media: Option<Media>,
    /// A feature's id, and why it is off (`None`: it is on). A feature not listed is one the
    /// server can't speak for: it may be set up per person.
    pub known: Vec<(&'static str, Option<String>)>,
}

/// How one feature stands.
#[derive(Debug, Default, PartialEq)]
struct Standing {
    /// `on`, `off` or `installing`; `None` when not known.
    state: Option<&'static str>,
    why: Option<String>,
    /// Whether this computer can run it itself, so turning it on takes one button.
    here: bool,
}

impl Setup {
    fn standing(&self, id: &str) -> Standing {
        let media = |offered: bool, installing: bool, here: bool, nobody: &str| Standing {
            state: Some(if !offered { "off" } else if installing { "installing" } else { "on" }),
            why: (!offered).then(|| nobody.to_string()),
            here,
        };
        match (id, &self.media) {
            ("voice_input", Some(m)) => {
                let installing = m.speech.choice().mode == Mode::Local && m.speech.local.status().state == State::Installing;
                media(m.speech.enabled(), installing, m.speech.local.available(), "Nobody chose where recordings are written down")
            }
            ("read_aloud", Some(m)) => {
                let installing = m.tts.choice().mode == Mode::Local && m.tts.local.installing();
                media(m.tts.offered(), installing, m.tts.local.supported(), "Nobody chose where text is read aloud")
            }
            ("pictures", Some(m)) => media(m.images.offered(), false, m.images.local.supported(), "Nobody chose where pictures are made"),
            _ => match self.known.iter().find(|(known, _)| *known == id) {
                Some((_, None)) => Standing { state: Some("on"), ..Standing::default() },
                Some((_, Some(why))) => Standing { state: Some("off"), why: Some(why.clone()), here: false },
                None => Standing::default(),
            },
        }
    }

    fn describe(&self, feature: &Feature) -> Value {
        let standing = self.standing(feature.id);
        let mut v = json!({ "feature": feature.id, "title": feature.title, "how": feature.how, "section": feature.section });
        if !feature.settings.is_empty() {
            v["settings"] = json!(feature.settings);
        }
        if let Some(state) = standing.state {
            v["state"] = json!(state);
        }
        if let Some(why) = standing.why {
            v["why"] = json!(why);
        }
        // Only what stays on the computer is offered with one button, and only while it is off.
        if standing.here && standing.state == Some("off") {
            v["one_click"] = json!(true);
        }
        v
    }
}

/// Looks things up in Cedar's documentation, and says where a feature is set up.
pub struct CedarHelp {
    setup: Setup,
}

impl CedarHelp {
    pub fn new(setup: Setup) -> Self {
        Self { setup }
    }
}

#[async_trait]
impl Tool for CedarHelp {
    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        "Look up Cedar itself: what it can do, how a feature works, where a setting is and how \
         something is set up. Use it whenever the user asks about Cedar (\"can Cedar read my \
         email?\", \"how do I set up voice?\", \"why is there no web search?\", \"where are my \
         memories kept?\") instead of answering from what you remember, which may be about \
         another version. With `question`, returns the passages of Cedar's documentation that \
         answer it, and the features it touches with where each is set up and how it stands on \
         this server. With `section`, returns that section whole. With `set_up`, when the user \
         wants a feature turned on, connected or changed, shows them a card with the button \
         that does it or opens the right page of Settings; you can't change settings yourself, \
         and nothing changes unless they press it. `question` and `set_up` go together in one \
         call. Without any of them, lists the features and the documentation's sections."
    }

    fn schema(&self) -> Value {
        json!({ "type": "object",
                "properties": {
                    "question": { "type": "string",
                                  "description": "What the user wants to know, in a few plain English words, e.g. \"dictate messages with the microphone\" or \"connect a Google account\"." },
                    "section": { "type": "string",
                                 "description": "The name of a section to read whole, as an earlier answer gave it, e.g. \"Voice input\"." },
                    "set_up": { "type": "string", "enum": feature_ids(),
                                "description": "The feature the user wants set up, turned on or changed: they get a card with the button for it." }
                } })
    }

    /// It reads only what was compiled in.
    fn pollable(&self) -> bool {
        true
    }

    async fn call(&self, ctx: &ToolContext, input: &Value) -> Result<String> {
        let question = text(input, "question", MAX_QUESTION_CHARS)?;
        let section = text(input, "section", 200)?;
        let set_up = text(input, "set_up", 64)?;
        let docs = Docs::get();
        let mut out = json!({});

        if let Some(id) = &set_up {
            let feature = FEATURES
                .iter()
                .find(|f| f.id == id)
                .ok_or_else(|| anyhow!("there is no feature {id:?}; the features are: {}", feature_ids().join(", ")))?;
            let described = self.setup.describe(feature);
            out["note"] = json!(match (described["state"].as_str(), described["one_click"].as_bool()) {
                (Some("on" | "installing"), _) => NOTE_ON,
                (_, Some(true)) => NOTE_ONE_CLICK,
                _ if feature.settings.is_empty() => "The user can't set this up in the app: it is for whoever runs the server. Tell them what it takes.",
                _ => NOTE_SETUP,
            });
            out["setup"] = described;
        }

        if let Some(name) = &section {
            let (title, body) = docs.section(name).ok_or_else(|| {
                anyhow!("there is no section named {name:?}; ask with `question`, or call without arguments for the list of sections")
            })?;
            let max = MAX_SECTION_CHARS.min(ctx.max_output);
            out["section"] = json!({ "title": title, "text": clip(&body, max), "truncated": body.chars().count() > max });
        }

        if let Some(question) = &question {
            let words = terms(question);
            if words.is_empty() {
                bail!("the question has no word to look for; say what the user wants to know in a few words");
            }
            let features: Vec<Value> = features_for(&words).into_iter().map(|f| self.setup.describe(f)).collect();
            let passages = docs.search(&words);
            if passages.is_empty() && features.is_empty() {
                out["answer"] = json!("Nothing in Cedar's documentation matches these words. Try other words, or call without arguments for the list of sections; if it isn't there, Cedar most likely can't do it, and you should say that you don't know rather than guess.");
            }
            out["passages"] = json!(passages);
            if !features.is_empty() {
                out["features"] = json!(features);
            }
        }

        if question.is_none() && section.is_none() && set_up.is_none() {
            out["features"] = json!(FEATURES.iter().map(|f| self.setup.describe(f)).collect::<Vec<_>>());
            out["sections"] = json!(docs.contents());
        }
        if out.get("note").is_none() {
            out["note"] = json!(NOTE_ANSWER);
        }
        Ok(out.to_string())
    }
}

/// A text argument, trimmed; `None` when it is left out or empty.
fn text(input: &Value, key: &str, max: usize) -> Result<Option<String>> {
    match &input[key] {
        Value::Null => Ok(None),
        v => {
            let s = v.as_str().ok_or_else(|| anyhow!("{key} must be text"))?.trim();
            if s.chars().count() > max {
                bail!("{key} is longer than {max} characters");
            }
            Ok(Some(s.to_string()).filter(|s| !s.is_empty()))
        }
    }
}

/// The first `max` characters of `s`.
fn clip(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", s[..at].trim_end()),
        None => s.to_string(),
    }
}

/// Words that say nothing about what is asked.
const STOP: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "can", "cedar", "could", "do", "doe", "for", "from", "get",
    "has", "have", "how", "i", "if", "in", "into", "is", "it", "its", "me", "my", "of", "on", "or", "possible",
    "set", "setup", "should", "so", "that", "the", "their", "then", "there", "thi", "to", "up", "use", "using",
    "was", "want", "what", "when", "where", "which", "who", "why", "will", "with", "would", "you", "your",
];

/// Other words for the same thing, as the documentation says it.
const ALSO: &[(&str, &[&str])] = &[
    ("voice", &["speech", "microphone", "dictate"]),
    ("mic", &["microphone"]),
    ("tts", &["aloud", "speech"]),
    ("picture", &["image"]),
    ("image", &["picture"]),
    ("photo", &["picture", "image"]),
    ("email", &["gmail"]),
    ("mail", &["gmail"]),
    ("remind", &["follow", "agent"]),
    ("reminder", &["follow", "agent"]),
    ("schedule", &["agent"]),
    ("phone", &["ios", "android"]),
    ("iphone", &["ios"]),
    ("password", &["encryption", "lock"]),
    ("llm", &["model"]),
    ("plugin", &["mcp", "skill"]),
];

/// One word as it is compared: lower case, without a plural's `s`.
fn stem(word: &str) -> String {
    let w = word.to_lowercase();
    if let Some(base) = w.strip_suffix("ies").filter(|base| base.chars().count() >= 2) {
        return format!("{base}y");
    }
    match w.strip_suffix('s') {
        Some(base) if base.chars().count() >= 3 && !base.ends_with('s') => base.to_string(),
        _ => w,
    }
}

/// Every word of `s`, as [`stem`] leaves it.
fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(stem)
}

/// The words of a question worth looking for, each with its weight: the ones asked count
/// whole, other words for them half.
fn terms(question: &str) -> Vec<(String, f64)> {
    let mut out: Vec<(String, f64)> = Vec::new();
    for word in words(question) {
        if STOP.contains(&word.as_str()) || out.iter().any(|(w, _)| *w == word) {
            continue;
        }
        out.push((word, 1.0));
    }
    let asked: Vec<String> = out.iter().map(|(w, _)| w.clone()).collect();
    for word in &asked {
        for other in ALSO.iter().filter(|(w, _)| w == word).flat_map(|(_, others)| others.iter()) {
            if !out.iter().any(|(w, _)| w == other) {
                out.push((other.to_string(), 0.5));
            }
        }
    }
    out
}

/// The features a question touches, the ones more of its words name first.
fn features_for(question: &[(String, f64)]) -> Vec<&'static Feature> {
    let mut hits: Vec<(usize, &Feature)> = FEATURES
        .iter()
        .map(|f| (question.iter().filter(|(w, weight)| *weight == 1.0 && f.words.contains(&w.as_str())).count(), f))
        .filter(|(n, _)| *n > 0)
        .collect();
    hits.sort_by_key(|hit| std::cmp::Reverse(hit.0));
    hits.into_iter().take(MAX_FEATURES).map(|(_, f)| f).collect()
}

/// The sections that list every route and variable: looked up by name more than read.
const REFERENCE: &[&str] = &["API", "Configuration"];

/// A paragraph, a list, a code block or a row of a table, under its headings.
struct Passage {
    /// Which of [`SOURCES`].
    source: usize,
    /// The headings above it, outermost first.
    path: Vec<String>,
    text: String,
    /// How often each word is in it; the words of its headings count too.
    counts: HashMap<String, f64>,
    len: f64,
}

/// The documentation, cut into passages.
struct Docs {
    passages: Vec<Passage>,
    /// In how many passages each word is.
    spread: HashMap<String, f64>,
    mean_len: f64,
}

impl Docs {
    fn get() -> &'static Docs {
        static DOCS: OnceLock<Docs> = OnceLock::new();
        DOCS.get_or_init(|| Docs::parse(SOURCES))
    }

    fn parse(sources: &[(&str, &str)]) -> Docs {
        let mut passages = Vec::new();
        for (source, (_, markdown)) in sources.iter().enumerate() {
            let mut path: Vec<(usize, String)> = Vec::new();
            let mut block = String::new();
            let mut fenced = false;
            let mut flush = |block: &mut String, path: &[(usize, String)]| {
                let text = block.trim().to_string();
                block.clear();
                // A picture, a rule or a table's ruler says nothing.
                if text.chars().filter(|c| c.is_alphanumeric()).count() < 12 || text.starts_with("<") {
                    return;
                }
                let path: Vec<String> = path.iter().map(|(_, title)| title.clone()).collect();
                let mut counts: HashMap<String, f64> = HashMap::new();
                for word in words(&text) {
                    *counts.entry(word).or_default() += 1.0;
                }
                let len = counts.values().sum();
                // What a passage is about is mostly said by the headings above it.
                for (depth, title) in path.iter().rev().enumerate() {
                    for word in words(title) {
                        *counts.entry(word).or_default() += if depth == 0 { 3.0 } else { 1.0 };
                    }
                }
                passages.push(Passage { source, path, text, counts, len });
            };
            for line in markdown.lines() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("```") {
                    fenced = !fenced;
                    block.push_str(line);
                    block.push('\n');
                    if !fenced {
                        flush(&mut block, &path);
                    }
                    continue;
                }
                if fenced {
                    block.push_str(line);
                    block.push('\n');
                    continue;
                }
                let level = trimmed.chars().take_while(|c| *c == '#').count();
                if (1..=4).contains(&level) && trimmed[level..].starts_with(' ') {
                    flush(&mut block, &path);
                    path.retain(|(l, _)| *l < level);
                    path.push((level, trimmed[level..].trim().to_string()));
                } else if trimmed.is_empty() {
                    flush(&mut block, &path);
                } else if trimmed.starts_with('|') {
                    // Each row of a table stands for itself (a setting, a tool, a route).
                    flush(&mut block, &path);
                    block.push_str(trimmed);
                    flush(&mut block, &path);
                } else {
                    block.push_str(line);
                    block.push('\n');
                }
            }
            flush(&mut block, &path);
        }
        let mut spread: HashMap<String, f64> = HashMap::new();
        for p in &passages {
            for word in p.counts.keys() {
                *spread.entry(word.clone()).or_default() += 1.0;
            }
        }
        let mean_len = passages.iter().map(|p| p.len).sum::<f64>() / passages.len().max(1) as f64;
        Docs { passages, spread, mean_len }
    }

    /// The passages that best answer a question (BM25 over its words), best first.
    fn search(&self, question: &[(String, f64)]) -> Vec<Value> {
        const K1: f64 = 1.2;
        const B: f64 = 0.75;
        let n = self.passages.len() as f64;
        let mut scored: Vec<(f64, &Passage)> = self
            .passages
            .iter()
            .filter_map(|p| {
                let mut score = 0.0;
                let mut asked = false;
                for (word, weight) in question {
                    let Some(count) = p.counts.get(word) else { continue };
                    asked |= *weight == 1.0;
                    let spread = self.spread.get(word).copied().unwrap_or(0.0);
                    let rarity = ((n - spread + 0.5) / (spread + 0.5) + 1.0).ln();
                    score += weight * rarity * count * (K1 + 1.0) / (count + K1 * (1.0 - B + B * p.len / self.mean_len));
                }
                // The lists of routes and of variables are for whoever runs the server; what a
                // person asks is mostly answered in the text.
                if p.path.iter().any(|title| REFERENCE.contains(&title.as_str())) {
                    score *= 0.5;
                }
                // Another word for what was asked is not enough by itself.
                (asked && score > 0.0).then_some((score, p))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut left = MAX_ANSWER_CHARS;
        let mut out = Vec::new();
        for (_, p) in scored.into_iter().take(MAX_PASSAGES) {
            let text = clip(&p.text, MAX_PASSAGE_CHARS.min(left));
            left = left.saturating_sub(text.chars().count());
            out.push(json!({ "from": self.from(p), "section": p.path.last(), "text": text }));
            if left < 200 {
                break;
            }
        }
        out
    }

    /// Where a passage is: its document and the headings above it.
    fn from(&self, p: &Passage) -> String {
        // The first heading of a document is its own name.
        let path: Vec<&str> = p.path.iter().skip(1).map(String::as_str).collect();
        match path.is_empty() {
            true => SOURCES[p.source].0.to_string(),
            false => format!("{}: {}", SOURCES[p.source].0, path.join(" › ")),
        }
    }

    /// A section by its heading, with the sections under it: the chat's before the server's,
    /// since that is the one written for whoever uses the app.
    fn section(&self, name: &str) -> Option<(String, String)> {
        let wanted = name.trim().trim_start_matches('#').trim().to_lowercase();
        let found = self
            .passages
            .iter()
            .rev()
            .find(|p| p.path.iter().any(|title| title.to_lowercase() == wanted))?;
        let depth = found.path.iter().position(|title| title.to_lowercase() == wanted)?;
        let under = &found.path[..=depth];
        let mut body = String::new();
        let mut last: &[String] = under;
        for p in self.passages.iter().filter(|p| p.source == found.source && p.path.starts_with(under)) {
            if p.path != last {
                if let Some(title) = p.path.last().filter(|_| p.path.len() > under.len()) {
                    body.push_str(&format!("## {title}\n\n"));
                }
                last = &p.path;
            }
            body.push_str(&p.text);
            body.push_str("\n\n");
        }
        Some((format!("{}: {}", SOURCES[found.source].0, found.path[depth]), body.trim_end().to_string()))
    }

    /// The sections there are, by document: the headings of the first two levels under its name.
    fn contents(&self) -> Value {
        let mut out = serde_json::Map::new();
        for (source, (name, _)) in SOURCES.iter().enumerate() {
            let mut titles: Vec<&str> = Vec::new();
            for p in self.passages.iter().filter(|p| p.source == source) {
                for title in p.path.iter().skip(1).take(2) {
                    if !titles.contains(&title.as_str()) {
                        titles.push(title);
                    }
                }
            }
            out.insert(name.to_string(), json!(titles));
        }
        Value::Object(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(question: &str) -> Vec<Value> {
        Docs::get().search(&terms(question))
    }

    fn sections(passages: &[Value]) -> Vec<&str> {
        passages.iter().filter_map(|p| p["section"].as_str()).collect()
    }

    #[test]
    fn a_question_keeps_the_words_that_matter() {
        let asked: Vec<String> = terms("How do I set up voice?").into_iter().filter(|(_, w)| *w == 1.0).map(|(w, _)| w).collect();
        assert_eq!(asked, ["voice"]);
        let also: Vec<String> = terms("How do I set up voice?").into_iter().filter(|(_, w)| *w < 1.0).map(|(w, _)| w).collect();
        assert_eq!(also, ["speech", "microphone", "dictate"]);
        assert_eq!(stem("Pictures"), "picture");
        assert_eq!(stem("address"), "address");
        assert_eq!(stem("memories"), "memory");
        assert_eq!(stem("iOS"), "ios");
        assert!(terms("how do I do it").is_empty());
    }

    #[test]
    fn the_documentation_answers_what_people_ask() {
        for (question, section) in [
            ("how do I set up voice input", "Voice input"),
            ("read answers aloud", "Text to speech"),
            ("can Cedar make pictures", "Pictures"),
            ("connect my Gmail account", "Gmail and Calendar"),
            ("add an MCP server", "MCP servers"),
            ("encrypt what is stored with a password", "Lock and encryption"),
            ("pair the iPhone app", "Pairing the iOS and Android apps"),
        ] {
            let found = ask(question);
            assert!(!found.is_empty(), "{question}: nothing found");
            assert!(sections(&found).contains(&section), "{question}: got {:?}", sections(&found));
        }
    }

    #[test]
    fn a_setting_is_found_by_its_name() {
        let found = ask("WEB_FETCH_ALLOW_PRIVATE");
        assert!(found[0]["text"].as_str().unwrap().contains("WEB_FETCH_ALLOW_PRIVATE"), "{found:?}");
    }

    #[test]
    fn an_answer_stays_within_its_size() {
        let found = ask("tools model server settings run");
        assert!(found.len() <= MAX_PASSAGES);
        let total: usize = found.iter().map(|p| p["text"].as_str().unwrap().chars().count()).sum();
        assert!(total <= MAX_ANSWER_CHARS + MAX_PASSAGES, "{total}");
        assert!(ask("xyzzy quux").is_empty());
    }

    #[test]
    fn a_section_is_read_whole_with_what_is_under_it() {
        let docs = Docs::get();
        let (title, body) = docs.section("voice input").expect("the section is there");
        assert_eq!(title, "Cedar chat: Voice input");
        assert!(body.contains("microphone"), "{body}");
        // One with sections under it carries them, each under its heading.
        let (_, tools) = docs.section("Tools and settings").unwrap();
        assert!(tools.contains("## Skills") && tools.contains("## Memory"));
        assert!(docs.section("No such section").is_none());
        // Every feature names a section that is there.
        for f in FEATURES {
            assert!(docs.section(f.section).is_some(), "{}: no section {:?}", f.id, f.section);
        }
    }

    #[test]
    fn the_contents_list_both_documents() {
        let contents = Docs::get().contents();
        assert!(contents["Cedar"].as_array().unwrap().iter().any(|t| t == "Memory"));
        assert!(contents["Cedar chat"].as_array().unwrap().iter().any(|t| t == "Voice input"));
    }

    #[test]
    fn a_question_names_the_features_it_touches() {
        let ids = |q: &str| features_for(&terms(q)).into_iter().map(|f| f.id).collect::<Vec<_>>();
        assert_eq!(ids("how to set up voice"), ["voice_input", "read_aloud"]);
        assert_eq!(ids("can Cedar read my email and calendar"), ["google"]);
        assert_eq!(ids("generate a picture"), ["pictures"]);
        assert!(ids("what is the weather").is_empty());
        // Feature words are written the way a question's words are compared.
        for f in FEATURES {
            for word in f.words {
                assert_eq!(stem(word), *word, "{}: write {word:?} as its stem", f.id);
            }
        }
    }

    #[test]
    fn a_feature_says_how_it_stands_where_that_is_known() {
        let setup = Setup {
            media: None,
            known: vec![("web_search", Some("Needs a search engine".into())), ("memory", None)],
        };
        let feature = |id: &str| FEATURES.iter().find(|f| f.id == id).unwrap();
        let search = setup.describe(feature("web_search"));
        assert_eq!(search["state"], "off");
        assert_eq!(search["why"], "Needs a search engine");
        assert_eq!(search["settings"], "Settings → Tools → Web search");
        assert!(search.get("one_click").is_none());
        assert_eq!(setup.describe(feature("memory"))["state"], "on");
        // Nothing is said about what the server can't speak for, nor about media without it.
        assert!(setup.describe(feature("google")).get("state").is_none());
        assert!(setup.describe(feature("voice_input")).get("state").is_none());
        // What only the server's owner can turn on has no page.
        assert!(setup.describe(feature("browser")).get("settings").is_none());
    }
}
