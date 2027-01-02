//! Which tool calls wait for the user's OK before they run, in runs whose client answers
//! (`interactive`). The rules are a heuristic on the tool and its input: sending email, inviting
//! guests to a calendar event, posting to Slack, saving files from the web, installing packages (when the sandbox reaches a network
//! at all), deleting files, every call of a community tool installed from the marketplace, and
//! every `computer` call on the user's own computer (`COMPUTER_RUNTIME=native`).
//! The `network` rule
//! depends on the sandbox's runtime: a Docker sandbox with a network asks before running any code,
//! since that code can reach anything; an OpenShell sandbox asks afterwards, when its policy
//! refused a connection, whether to let that program reach that host from then on.
//! `TOOL_APPROVALS` picks the rules; `off` turns the gate off.

use crate::policy::Endpoint;
use crate::sandbox::Reach;
use crate::mcp::Approvals;
use crate::tools::{group_of, writes, PythonTool, ServerOrigin};
use anyhow::{bail, Result};
use serde_json::Value;
use std::collections::BTreeSet;

/// A kind of call that needs approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rule {
    /// Gmail tools that send, draft or change mail, and Calendar tools that invite guests, whom
    /// Google emails.
    Email,
    /// Slack tools that post a message.
    Slack,
    /// `download_file`.
    Downloads,
    /// `pip install`, `npm i`, `apt install`, ... in `bash` or `run_python`.
    Installs,
    /// `rm` and friends in `bash`.
    Deletes,
    /// Docker: any `bash` or `run_python` call while the sandbox has a network. OpenShell: a
    /// connection the sandbox's policy refused, which the user may allow from then on.
    Network,
    /// A community tool installed from the marketplace. "Always" covers that release only, so an
    /// update asks again.
    Community,
    /// A `computer` call on the user's own computer. "Always" lasts for the rest of that run and
    /// is not remembered.
    Computer,
    /// A tool of an MCP server an admin added that writes, or any of its tools when the server
    /// says `approvals: always`. "Always" covers that tool's current definition only.
    Mcp,
    /// Once a run read what others wrote (mail, web pages, an MCP server's results), "always"
    /// answers for MCP tools stop counting and are not offered.
    Taint,
    /// A saved credential whose owner wants to be asked before it is used (see
    /// [`crate::credentials`]). Not one of `TOOL_APPROVALS`' rules: each credential says for
    /// itself whether to ask, and "always" covers that credential with that tool.
    Credentials,
}

impl Rule {
    pub const ALL: [Rule; 10] = [
        Rule::Email,
        Rule::Slack,
        Rule::Downloads,
        Rule::Installs,
        Rule::Deletes,
        Rule::Network,
        Rule::Community,
        Rule::Computer,
        Rule::Mcp,
        Rule::Taint,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Rule::Email => "email",
            Rule::Slack => "slack",
            Rule::Downloads => "downloads",
            Rule::Installs => "installs",
            Rule::Deletes => "deletes",
            Rule::Network => "network",
            Rule::Community => "community",
            Rule::Computer => "computer",
            Rule::Mcp => "mcp",
            Rule::Taint => "taint",
            Rule::Credentials => crate::credentials::GRANT_RULE,
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Rule::ALL.into_iter().find(|r| r.as_str() == s)
    }
}

/// The rules in force, from `TOOL_APPROVALS`: `on` (the default) for all of them, `off` for none,
/// or a comma-separated list of rule names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules(BTreeSet<Rule>);

impl Default for Rules {
    fn default() -> Self {
        Rules(Rule::ALL.into_iter().collect())
    }
}

impl Rules {
    pub fn none() -> Self {
        Rules(BTreeSet::new())
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let raw = raw.trim().to_ascii_lowercase();
        match raw.as_str() {
            "" | "on" | "all" => return Ok(Self::default()),
            "off" | "none" => return Ok(Self::none()),
            _ => {}
        }
        let mut rules = BTreeSet::new();
        for name in raw.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            match Rule::parse(name) {
                Some(rule) => {
                    rules.insert(rule);
                }
                None => bail!(
                    "TOOL_APPROVALS: unknown rule {name:?} (use on, off, or a list of: {})",
                    Rule::ALL.map(Rule::as_str).join(", ")
                ),
            }
        }
        Ok(Rules(rules))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn has(&self, rule: Rule) -> bool {
        self.0.contains(&rule)
    }
}

/// Why a call waits, as shown on the approval card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gate {
    pub rule: Rule,
    /// One line on what the call will do.
    pub reason: String,
    /// What "Always for ..." would allow from now on (a host, package names), as shown. `None`:
    /// this kind of call is asked about every time.
    pub scope: Option<String>,
    /// The scope, split into what is remembered: one entry per host or package.
    pub grants: Vec<String>,
}

/// Whether a call of an admin-added MCP tool needs the user's OK under `rules`. `tainted`: the
/// run has read what other people wrote, so "always" isn't offered.
pub fn check_mcp(rules: &Rules, o: &ServerOrigin, tainted: bool) -> Option<Gate> {
    if !rules.has(Rule::Mcp) {
        return None;
    }
    if !o.effects.is_write() && o.approvals != Approvals::Always {
        return None;
    }
    let remembered = !(tainted && rules.has(Rule::Taint));
    Some(Gate {
        rule: Rule::Mcp,
        reason: format!("{} on {} (MCP server).", one_line(&o.title), one_line(&o.label)),
        scope: remembered.then(|| format!("{} on {}, this version", o.title, o.label)),
        // The whole sha: a prefix could be matched by a definition made to collide with it.
        grants: vec![format!("{}/{}@{}", o.server_id, o.remote_name, o.sha)],
    })
}

/// Whether calling `name` with `input` needs the user's OK under `rules`, given what the run's
/// sandbox can reach.
pub fn check(rules: &Rules, name: &str, input: &Value, reach: &Reach) -> Option<Gate> {
    check_as(rules, name, writes(name), input, reach)
}

/// [`check`], told by the tool itself whether it changes something (`writes`) instead of by its
/// name: a tool of one of Google's MCP servers says so in its annotations.
pub fn check_as(rules: &Rules, name: &str, writes: bool, input: &Value, reach: &Reach) -> Option<Gate> {
    match name {
        "download_file" if rules.has(Rule::Downloads) => {
            let url = input["url"].as_str().unwrap_or_default();
            let host = host_of(url);
            let file = input["path"]
                .as_str()
                .filter(|p| !p.is_empty())
                .or_else(|| url.rsplit('/').next().filter(|f| !f.is_empty()))
                .unwrap_or("a file");
            let from = host
                .as_deref()
                .map_or(String::new(), |h| format!(" from {h}"));
            Some(Gate {
                rule: Rule::Downloads,
                reason: format!("Save {file}{from} to the workspace."),
                grants: host.iter().cloned().collect(),
                scope: host,
            })
        }
        "bash" | "run_python" => {
            let code = input[if name == "bash" { "command" } else { "code" }]
                .as_str()
                .unwrap_or_default();
            if name == "bash" && rules.has(Rule::Deletes) && deletes(code) {
                return Some(Gate {
                    rule: Rule::Deletes,
                    reason: format!("Delete files in the workspace: {}", one_line(code)),
                    scope: None,
                    grants: vec![],
                });
            }
            // Without a network an install can't fetch anything, so there is nothing to ask.
            let packages = installs(code);
            if reach.any() && rules.has(Rule::Installs) && !packages.is_empty() {
                return Some(Gate {
                    rule: Rule::Installs,
                    reason: format!("Install {} from the internet.", packages.join(", ")),
                    scope: Some(packages.join(", ")),
                    grants: packages,
                });
            }
            // On Docker the code can reach the whole network, so it is asked about up front.
            if matches!(reach, Reach::Network(_)) && rules.has(Rule::Network) {
                let what = if name == "bash" {
                    "Run a command"
                } else {
                    "Run Python"
                };
                return Some(Gate {
                    rule: Rule::Network,
                    reason: format!("{what} with internet access: {}", one_line(code)),
                    scope: Some("code with internet access".into()),
                    grants: vec!["sandbox".into()],
                });
            }
            None
        }
        _ if rules.has(Rule::Email) && group_of(name) == "gmail" && writes => {
            let to = ["to", "recipient", "recipients"]
                .iter()
                .find_map(|k| match &input[k] {
                    Value::String(s) if !s.is_empty() => Some(s.clone()),
                    Value::Array(a) if !a.is_empty() => Some(
                        a.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", "),
                    ),
                    _ => None,
                });
            let subject = input["subject"].as_str().filter(|s| !s.is_empty());
            let mut reason = format!("{} in your Gmail{}", humanize(name), account(input));
            if let Some(to) = to {
                reason.push_str(&format!(" to {to}"));
            }
            if let Some(subject) = subject {
                reason.push_str(&format!(": \"{}\"", one_line(subject)));
            }
            reason.push('.');
            Some(Gate {
                rule: Rule::Email,
                reason,
                scope: None,
                grants: vec![],
            })
        }
        // An event with guests is mail to them: Google sends the invitations.
        _ if rules.has(Rule::Email)
            && group_of(name) == "calendar"
            && writes
            && (!guests(input).is_empty() || changes_event(name)) =>
        {
            let guests = guests(input);
            let mut reason = format!("{} in your calendar{}", humanize(name), account(input));
            if guests.is_empty() {
                // The event may have guests already, whom the call doesn't name.
                reason.push_str(", which may email its guests");
            } else {
                reason.push_str(&format!(" and invite {}", guests.join(", ")));
            }
            if let Some(summary) = input["summary"].as_str().filter(|s| !s.trim().is_empty()) {
                reason.push_str(&format!(": \"{}\"", one_line(summary)));
            }
            reason.push('.');
            Some(Gate {
                rule: Rule::Email,
                reason,
                scope: None,
                grants: vec![],
            })
        }
        // Google emails the person a file is shared with, or asked for.
        "drive_share_file" | "drive_request_access" if rules.has(Rule::Email) && writes => {
            let mut reason = format!("{} in your Google Drive{}", humanize(name), account(input));
            if let Some(to) = input["emailAddress"].as_str().filter(|s| !s.trim().is_empty()) {
                reason.push_str(&format!(" with {}", one_line(to)));
            }
            reason.push('.');
            Some(Gate { rule: Rule::Email, reason, scope: None, grants: vec![] })
        }
        _ if rules.has(Rule::Slack) && group_of(name) == "slack" && writes => {
            // Slack's MCP server calls the channel and the text otherwise than the bot's tools do.
            let given = |keys: [&str; 2]| keys.into_iter().find_map(|k| input[k].as_str().filter(|v| !v.is_empty()));
            let mut reason = match name.strip_prefix(crate::tools::slack::AS_USER) {
                Some(op) => format!("{} in Slack as you", humanize(op)),
                None => format!("{} in Slack", humanize(name)),
            };
            if let Some(channel) = given(["channel", "channel_id"]) {
                reason.push_str(&format!(" to {}", one_line(channel)));
            }
            if input["thread_ts"].as_str().is_some_and(|t| !t.is_empty()) {
                reason.push_str(" (in a thread)");
            }
            if let Some(text) = given(["text", "message"]) {
                reason.push_str(&format!(": \"{}\"", one_line(text)));
            }
            reason.push('.');
            Some(Gate {
                rule: Rule::Slack,
                reason,
                scope: None,
                grants: vec![],
            })
        }
        _ => None,
    }
}

/// Whether the user is asked to let `endpoint.binary` reach `endpoint.host:port` after the
/// sandbox's policy refused it.
pub fn check_connection(rules: &Rules, endpoint: &Endpoint) -> Option<Gate> {
    if !rules.has(Rule::Network) {
        return None;
    }
    let program = endpoint
        .binary
        .rsplit('/')
        .next()
        .unwrap_or(&endpoint.binary);
    let target = format!("{}:{}", endpoint.host, endpoint.port);
    Some(Gate {
        rule: Rule::Network,
        reason: format!(
            "Let {program} connect to {target}. The sandbox's network policy blocked it."
        ),
        scope: Some(format!("{program} → {target}")),
        grants: vec![endpoint.grant()],
    })
}

/// Whether a call of the personal tool `tool` needs the user's OK under `rules`: every call of
/// one installed from the marketplace does, until the user always allows that release.
pub fn check_personal(rules: &Rules, tool: &PythonTool) -> Option<Gate> {
    use crate::tools::Tool;
    let installed = tool.installed()?;
    if !rules.has(Rule::Community) {
        return None;
    }
    let name = tool.name();
    let mut reason = format!(
        "Run {name} {}, a community tool from the marketplace that this server's operator didn't write",
        installed.version
    );
    if !tool.network().is_empty() {
        reason.push_str(&format!(
            ", with internet access to {}",
            tool.network().join(", ")
        ));
    }
    if !tool.secrets().is_empty() {
        let names: Vec<&str> = tool.secrets().iter().map(|s| s.name.as_str()).collect();
        reason.push_str(&format!(", using the saved {}", names.join(", ")));
    }
    if tool.health_data() {
        reason.push_str(", on your health data");
    }
    reason.push('.');
    Some(Gate {
        rule: Rule::Community,
        reason,
        scope: Some(format!("{name} {}", installed.version)),
        grants: vec![format!("{name}@{}", installed.digest)],
    })
}

/// What "Always" covers on a [`Rule::Computer`] card.
pub const COMPUTER_SCOPE: &str = "the rest of this reply";

/// Whether a `computer` call on the user's own computer needs their OK under `rules`: every one
/// does, looking included, since a screenshot shows the model whatever is on the screen.
pub fn check_computer(rules: &Rules, input: &Value) -> Option<Gate> {
    if !rules.has(Rule::Computer) {
        return None;
    }
    let at = |x: &str, y: &str| format!("({}, {})", input[x], input[y]);
    let what = match input["action"].as_str().unwrap_or_default() {
        "screenshot" => "Look at your screen".to_string(),
        "click" => {
            let button = match input["button"].as_str() {
                Some("right") => "Right-click",
                Some("middle") => "Middle-click",
                _ => match input["count"].as_u64() {
                    Some(2) => "Double-click",
                    Some(3) => "Triple-click",
                    _ => "Click",
                },
            };
            format!("{button} at {}", at("x", "y"))
        }
        "move" => format!("Move the pointer to {}", at("x", "y")),
        "drag" => format!("Drag from {} to {}", at("x", "y"), at("to_x", "to_y")),
        "type" => format!("Type \"{}\"", one_line(input["text"].as_str().unwrap_or_default())),
        "key" => format!("Press {}", one_line(input["keys"].as_str().unwrap_or_default())),
        "scroll" => format!("Scroll {}", input["direction"].as_str().unwrap_or("down")),
        "wait" => "Wait, then look at your screen".to_string(),
        other => format!("Do {other:?}"),
    };
    Some(Gate {
        rule: Rule::Computer,
        reason: format!("{what} on this computer. Cedar then sees a screenshot of your screen."),
        scope: Some(COMPUTER_SCOPE.into()),
        grants: vec![],
    })
}

/// The card a run that shows the user how starts with: asked once, since every step after it
/// is theirs to do. Unlike [`check_computer`] it doesn't depend on the rules, because a
/// screenshot shows the model whatever is on the screen.
pub fn guide_gate() -> Gate {
    Gate {
        rule: Rule::Computer,
        reason: "Look at your screen to show you each step, until this reply is finished. Cedar \
                 sees screenshots of your screen while it does. It does not use your mouse or \
                 keyboard: you do every step yourself."
            .into(),
        scope: None,
        grants: vec![],
    }
}

/// The card a run that does it while the user watches starts with: asked once for the whole
/// reply, since a card per click would be in the way of watching. What it says about asking
/// first is what the model is told, not something cedar can hold it to.
pub fn operate_gate() -> Gate {
    Gate {
        rule: Rule::Computer,
        reason: "Use your mouse and keyboard on this computer until this reply is finished. \
                 Cedar sees screenshots of your screen while it does, and marks each action on \
                 the screen before it makes it. Moving your pointer pauses it, and Stop ends it. \
                 Cedar is told to ask you before anything that sends, buys, deletes or \
                 overwrites; it is not held to that."
            .into(),
        scope: None,
        grants: vec![],
    }
}

/// How many `computer` calls an OK for a saved action of `steps` steps covers: room to look
/// between steps and to try one again, and an end to it, so a run can't keep working the user's
/// computer under one action's name.
pub fn action_calls(steps: usize) -> u32 {
    (steps as u32).saturating_mul(4).saturating_add(10)
}

/// The card for carrying out a whole saved action on the user's own computer: what it is and
/// its steps, as the user saved them. Asked once per action in a run (see [`action_calls`]).
pub fn computer_action_gate(title: &str, steps: &[String]) -> Gate {
    const SHOWN: usize = 12;
    let mut reason = format!(
        "Carry out your saved action \"{}\" on this computer ({} {}). Cedar sees screenshots of your screen while it does.",
        one_line(title),
        steps.len(),
        if steps.len() == 1 { "step" } else { "steps" }
    );
    for (i, step) in steps.iter().take(SHOWN).enumerate() {
        reason.push_str(&format!("\n{}. {}", i + 1, one_line(step)));
    }
    if steps.len() > SHOWN {
        reason.push_str(&format!("\n… and {} more", steps.len() - SHOWN));
    }
    Gate {
        rule: Rule::Computer,
        reason,
        scope: Some(COMPUTER_SCOPE.into()),
        grants: vec![],
    }
}

/// Which Google account a call is for, where the user has several: ` ("Personal")`.
fn account(input: &Value) -> String {
    match input[crate::tools::accounts::ACCOUNT].as_str().map(one_line).filter(|a| !a.is_empty()) {
        Some(account) => format!(" (\"{account}\")"),
        None => String::new(),
    }
}

/// One line on what a call that sends or changes something in a connected account does, for the
/// outbox (see [`crate::models::HeldCall`]): the line an approval would show for mail and Slack,
/// and the like of it for the calendar, Drive and Sheets, which no rule asks about.
pub fn describe(name: &str, input: &Value) -> String {
    // Only calls that change something are held.
    if let Some(gate) = check_as(&Rules::default(), name, true, input, &Reach::Nothing) {
        return gate.reason;
    }
    let service = match group_of(name) {
        "calendar" => "your calendar",
        "drive" => "your Google Drive",
        "sheets" => "your Google Sheets",
        "slides" => "your Google Slides",
        "tasks" => "your Google Tasks",
        "gmail" => "your Gmail",
        "slack" => "Slack",
        _ => "your account",
    };
    let account = if crate::tools::GOOGLE_GROUPS.contains(&group_of(name)) { account(input) } else { String::new() };
    let mut reason = format!("{} in {service}{account}", humanize(name));
    let what = ["summary", "title", "name", "subject", "range"]
        .iter()
        .find_map(|k| input[k].as_str().filter(|s| !s.trim().is_empty()));
    if let Some(what) = what {
        reason.push_str(&format!(": \"{}\"", one_line(what)));
    }
    reason.push('.');
    reason
}

/// The guests a Calendar call names: addresses in an array or one comma-separated string, or, as
/// Google's MCP server takes them, objects with an `email`. A guest given any other way still
/// counts, so that no invitation goes out unasked.
fn guests(input: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for key in ["attendees", "attendeeEmails", "addedAttendees", "addedAttendeeEmails"] {
        match &input[key] {
            Value::Null => {}
            Value::Array(a) => out.extend(a.iter().map(|g| match g.as_str().or_else(|| g["email"].as_str()) {
                Some(email) => email.trim().to_string(),
                None => g.to_string(),
            })),
            Value::String(s) => out.extend(s.split(',').map(|g| g.trim().to_string())),
            other => out.push(other.to_string()),
        }
    }
    out.retain(|g| !g.is_empty());
    out.dedup();
    out
}

/// Whether a Calendar tool changes an event that is already there (updates, deletes or answers
/// it): Google emails its guests, whom the call doesn't name.
fn changes_event(name: &str) -> bool {
    name.starts_with("calendar_") && !name.starts_with("calendar_create_")
}

/// `gmail_send_message` -> "Send message".
fn humanize(name: &str) -> String {
    let words: Vec<&str> = name.split('_').skip(1).collect();
    let mut s = words.join(" ");
    if let Some(first) = s.get(..1) {
        s = first.to_uppercase() + &s[1..];
    }
    s
}

fn host_of(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    Some(host.strip_prefix("www.").map(String::from).unwrap_or(host))
}

/// The first line of `s`, cut to a readable length.
fn one_line(s: &str) -> String {
    let line = s.trim().lines().next().unwrap_or_default();
    let mut out: String = line.chars().take(160).collect();
    if out.len() < line.len() || s.trim().lines().nth(1).is_some() {
        out.push('…');
    }
    out
}

/// The commands in a script, each as its words: split at `;`, `&&`, `||`, pipes, subshells and
/// line breaks, then at whitespace and quotes. Rough, but enough to find what runs.
fn commands(code: &str) -> Vec<Vec<&str>> {
    code.split(['\n', ';', '&', '|', '(', ')', '`'])
        .map(|cmd| {
            cmd.split(|c: char| c.is_whitespace() || c == '"' || c == '\'')
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// A command's words without the wrappers that run it (`sudo`, `xargs`, `exec`, ...).
fn unwrapped<'a, 'b>(words: &'b [&'a str]) -> &'b [&'a str] {
    let skip = words
        .iter()
        .take_while(|w| {
            matches!(
                **w,
                "sudo" | "xargs" | "exec" | "then" | "do" | "else" | "env" | "time" | "nohup"
            )
        })
        .count();
    &words[skip..]
}

/// Whether a command removes files: `rm`, `rmdir`, `shred`, `unlink`, or `find ... -delete`.
fn deletes(code: &str) -> bool {
    commands(code).iter().any(|words| {
        let words = unwrapped(words);
        matches!(words.first(), Some(&("rm" | "rmdir" | "shred" | "unlink")))
            || words.contains(&"-delete")
            || words.windows(2).any(|w| w[0] == "-exec" && w[1] == "rm")
    })
}

/// The packages a command or script installs, by name, in order and without repeats.
fn installs(code: &str) -> Vec<String> {
    const MANAGERS: &[(&[&str], &[&str])] = &[
        (&["pip", "pip3"], &["install"]),
        (&["uv"], &["add"]),
        (&["npm", "pnpm"], &["i", "install", "add"]),
        (&["yarn"], &["add"]),
        (&["apt", "apt-get"], &["install"]),
        (&["cargo", "gem", "go", "conda", "brew"], &["install"]),
    ];
    let mut out: Vec<String> = Vec::new();
    for words in commands(code) {
        // Find the package manager anywhere in the command: `python -m pip install`, `!pip ...`,
        // `os.system('pip install ...')`.
        let Some(i) = words.iter().position(|w| {
            let w = w.trim_start_matches(['!', '%']);
            MANAGERS.iter().any(|(names, _)| names.contains(&w))
        }) else {
            continue;
        };
        let tool = words[i].trim_start_matches(['!', '%']);
        let (_, verbs) = MANAGERS
            .iter()
            .find(|(names, _)| names.contains(&tool))
            .unwrap();
        let mut j = i + 1;
        if tool == "uv" && words.get(j) == Some(&"pip") {
            j += 1;
        }
        let verb = words.get(j).copied().unwrap_or_default();
        if !(verbs.contains(&verb) || (tool == "uv" && verb == "install")) {
            continue;
        }
        for arg in &words[j + 1..] {
            if arg.starts_with('#') {
                break;
            }
            if arg.starts_with('-') {
                continue;
            }
            let name = if arg.starts_with('@') {
                arg.to_ascii_lowercase()
            } else {
                arg.split(['=', '<', '>', '[', '@', '~', '!'])
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
            };
            let valid = !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_./@".contains(c));
            if valid && !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts() -> Reach {
        Reach::Hosts(vec!["pypi.org".into()])
    }
    use serde_json::json;

    fn all() -> Rules {
        Rules::default()
    }

    #[test]
    fn rules_parse_from_the_setting() {
        assert_eq!(Rules::parse("on").unwrap(), Rules::default());
        assert!(Rules::parse("off").unwrap().is_empty());
        let some = Rules::parse("email, downloads").unwrap();
        assert!(some.has(Rule::Email) && some.has(Rule::Downloads) && !some.has(Rule::Network));
        assert!(Rules::parse("emails").is_err());
    }

    #[test]
    fn downloads_are_scoped_to_their_host() {
        let gate = check(
            &all(),
            "download_file",
            &json!({ "url": "https://www.example.com/r/x.pdf", "path": "attachments/x.pdf" }),
            &Reach::Nothing,
        )
        .unwrap();
        assert_eq!(gate.rule, Rule::Downloads);
        assert_eq!(gate.scope.as_deref(), Some("example.com"));
        assert_eq!(gate.grants, ["example.com"]);
        assert_eq!(
            gate.reason,
            "Save attachments/x.pdf from example.com to the workspace."
        );
    }

    #[test]
    fn a_tool_that_says_it_writes_asks_whatever_its_name() {
        // None of these has a verb `writes` knows.
        for name in ["gmail_unlabel_thread", "gmail_mark_thread_spam", "gmail_untrash_message"] {
            assert!(check_as(&all(), name, true, &json!({}), &Reach::Nothing).is_some(), "{name}");
        }
        assert!(check_as(&all(), "gmail_get_thread", false, &json!({}), &Reach::Nothing).is_none());
        let share = json!({ "fileId": "f", "emailAddress": "bo@x.org" });
        let gate = check_as(&all(), "drive_share_file", true, &share, &Reach::Nothing).unwrap();
        assert_eq!(gate.reason, "Share file in your Google Drive with bo@x.org.");
        // With several Google accounts, whose it is done in.
        let share = json!({ "fileId": "f", "emailAddress": "bo@x.org", "account": "Personal" });
        let gate = check_as(&all(), "drive_share_file", true, &share, &Reach::Nothing).unwrap();
        assert_eq!(gate.reason, "Share file in your Google Drive (\"Personal\") with bo@x.org.");
        let mail = json!({ "to": "a@x.org", "account": "Personal" });
        assert_eq!(describe("gmail_send_message", &mail), "Send message in your Gmail (\"Personal\") to a@x.org.");
        assert_eq!(describe("tasks_create_task", &json!({ "title": "x", "account": "Personal" })), "Create task in your Google Tasks (\"Personal\"): \"x\".");
    }

    #[test]
    fn sending_mail_asks_every_time_but_reading_does_not() {
        let gate = check(
            &all(),
            "gmail_send_message",
            &json!({ "to": ["a@x.org"], "subject": "Q3 numbers" }),
            &Reach::Nothing,
        )
        .unwrap();
        assert_eq!(gate.rule, Rule::Email);
        assert_eq!(gate.scope, None);
        assert_eq!(
            gate.reason,
            "Send message in your Gmail to a@x.org: \"Q3 numbers\"."
        );
        assert!(check(&all(), "gmail_search_threads", &json!({}), &Reach::Nothing).is_none());
        assert!(check(
            &Rules::parse("slack").unwrap(),
            "gmail_send_message",
            &json!({}),
            &Reach::Nothing
        )
        .is_none());
    }

    #[test]
    fn posting_to_slack_asks_every_time_but_reading_does_not() {
        let gate = check(
            &all(),
            "slack_send_message",
            &json!({ "channel": "#launch", "text": "We ship on Friday.\nDetails follow.",
                     "thread_ts": "1700000000.000200" }),
            &Reach::Nothing,
        )
        .unwrap();
        assert_eq!(gate.rule, Rule::Slack);
        assert_eq!(gate.scope, None);
        assert_eq!(
            gate.reason,
            "Send message in Slack to #launch (in a thread): \"We ship on Friday.…\"."
        );
        for read in ["slack_read_messages", "slack_list_channels", "slack_list_users"] {
            assert!(check(&all(), read, &json!({ "channel": "#launch" }), &Reach::Nothing).is_none());
        }
        let email_only = Rules::parse("email").unwrap();
        assert!(check(&email_only, "slack_send_message", &json!({}), &Reach::Nothing).is_none());
        assert!(check(&all(), "calendar_create_event", &json!({}), &Reach::Nothing).is_none());
    }

    #[test]
    fn an_event_with_guests_asks_like_mail() {
        let own = json!({ "summary": "Dentist", "startTime": "2026-10-12T09:00", "attendeeEmails": [] });
        assert!(check(&all(), "calendar_create_event", &own, &Reach::Nothing).is_none());
        let invite = json!({ "summary": "Sync", "attendeeEmails": ["bo@x.org", " cy@x.org "] });
        let gate = check(&all(), "calendar_create_event", &invite, &Reach::Nothing).unwrap();
        assert_eq!(gate.rule, Rule::Email);
        assert_eq!(
            gate.reason,
            "Create event in your calendar and invite bo@x.org, cy@x.org: \"Sync\"."
        );
        assert_eq!(describe("calendar_create_event", &invite), gate.reason);
        let slack_only = Rules::parse("slack").unwrap();
        assert!(check(&slack_only, "calendar_create_event", &invite, &Reach::Nothing).is_none());
        assert!(check(&all(), "calendar_list_events", &invite, &Reach::Nothing).is_none());

        // Guests the way Google's MCP server takes them, and ones added to an event.
        let guest = json!([{ "email": "bo@x.org" }]);
        for (name, input) in [
            ("calendar_create_event", json!({ "summary": "Sync", "attendees": guest })),
            ("calendar_update_event", json!({ "summary": "Sync", "addedAttendees": guest })),
            ("calendar_update_event", json!({ "summary": "Sync", "addedAttendeeEmails": ["bo@x.org"] })),
        ] {
            let gate = check(&all(), name, &input, &Reach::Nothing).unwrap();
            assert!(gate.reason.ends_with("and invite bo@x.org: \"Sync\"."), "{}", gate.reason);
        }
        let odd = json!({ "attendees": [{ "displayName": "Bo" }] });
        assert!(check(&all(), "calendar_create_event", &odd, &Reach::Nothing).is_some());
        // Changing an event tells the guests it has.
        for name in ["calendar_update_event", "calendar_delete_event", "calendar_respond_to_event"] {
            assert!(check(&all(), name, &json!({ "eventId": "e1" }), &Reach::Nothing).is_some(), "{name}");
        }
    }

    #[test]
    fn a_held_call_is_described_in_a_line() {
        assert_eq!(
            describe("gmail_send_message", &json!({ "to": "a@x.org", "subject": "Q3" })),
            "Send message in your Gmail to a@x.org: \"Q3\"."
        );
        assert_eq!(
            describe("calendar_create_event", &json!({ "summary": "Dentist" })),
            "Create event in your calendar: \"Dentist\"."
        );
        assert_eq!(describe("sheets_append_values", &json!({})), "Append values in your Google Sheets.");
        assert_eq!(
            describe("tasks_create_task", &json!({ "title": "Renew passport" })),
            "Create task in your Google Tasks: \"Renew passport\"."
        );
        assert_eq!(
            describe("slides_create_presentation", &json!({ "title": "Q3 review", "slides": [] })),
            "Create presentation in your Google Slides: \"Q3 review\"."
        );
    }

    #[test]
    fn deletes_are_caught_as_commands_only() {
        let rm = |c: &str| check(&all(), "bash", &json!({ "command": c }), &Reach::Nothing);
        assert_eq!(rm("rm -rf out/").unwrap().rule, Rule::Deletes);
        assert_eq!(rm("cd x && rm a.txt").unwrap().rule, Rule::Deletes);
        assert_eq!(
            rm("find . -name '*.tmp' -delete").unwrap().rule,
            Rule::Deletes
        );
        assert!(rm("grep rm notes.txt").is_none());
        assert!(rm("ls -la").is_none());
    }

    #[test]
    fn installs_need_a_network_and_name_their_packages() {
        let input = json!({ "command": "pip install -q pandas==2.2 'numpy>=1' && python a.py" });
        assert!(check(&all(), "bash", &input, &Reach::Nothing).is_none());
        let gate = check(&all(), "bash", &input, &hosts()).unwrap();
        assert_eq!(gate.rule, Rule::Installs);
        assert_eq!(gate.grants, ["pandas", "numpy"]);
        assert_eq!(gate.scope.as_deref(), Some("pandas, numpy"));
        assert_eq!(
            installs("npm i -D typescript @types/node"),
            ["typescript", "@types/node"]
        );
        assert_eq!(installs("uv pip install requests"), ["requests"]);
        assert_eq!(installs("sudo apt-get install -y jq"), ["jq"]);
        assert_eq!(
            installs("import os\nos.system('pip install rich')"),
            ["rich"]
        );
        assert!(installs("pip list").is_empty());
    }

    #[test]
    fn on_openshell_code_runs_without_asking_and_a_blocked_connection_asks_afterwards() {
        // The policy decides where code can go, so running it needs no OK of its own.
        let input = json!({ "code": "print(1)" });
        assert!(check(&all(), "run_python", &input, &hosts()).is_none());
        assert!(check(&all(), "run_python", &input, &Reach::Nothing).is_none());

        let blocked = Endpoint {
            binary: "/usr/bin/python3.11".into(),
            host: "api.example.com".into(),
            port: 443,
        };
        let gate = check_connection(&all(), &blocked).unwrap();
        assert_eq!(gate.rule, Rule::Network);
        assert_eq!(gate.grants, ["/usr/bin/python3.11 api.example.com:443"]);
        assert_eq!(
            gate.scope.as_deref(),
            Some("python3.11 → api.example.com:443")
        );
        assert!(gate
            .reason
            .contains("python3.11 connect to api.example.com:443"));
        let rules = Rules::parse("email,downloads,installs,deletes").unwrap();
        assert!(check_connection(&rules, &blocked).is_none());
    }

    #[test]
    fn on_docker_code_with_a_network_asks_unless_that_rule_is_off() {
        let input = json!({ "code": "print(1)" });
        let bridge = Reach::Network("bridge".into());
        let gate = check(&all(), "run_python", &input, &bridge).unwrap();
        assert_eq!(gate.rule, Rule::Network);
        assert_eq!(gate.grants, ["sandbox"]);
        assert!(check(&all(), "run_python", &input, &Reach::Nothing).is_none());
        let rules = Rules::parse("email,downloads,installs,deletes").unwrap();
        assert!(check(&rules, "run_python", &input, &bridge).is_none());
    }

    #[test]
    fn nothing_is_asked_with_the_gate_off() {
        let off = Rules::none();
        assert!(check(
            &off,
            "download_file",
            &json!({ "url": "https://a.b/c" }),
            &Reach::Nothing
        )
        .is_none());
        assert!(check(&off, "bash", &json!({ "command": "rm x" }), &Reach::Nothing).is_none());
    }

    #[test]
    fn a_community_tool_asks_for_each_release_and_a_local_one_never() {
        let dir = std::env::temp_dir().join(format!("cedar-approve-{}", uuid::Uuid::new_v4()));
        let write = |rel: &str, text: &str| {
            let p = dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        let manifest = r#"{"description": "d", "network": ["api.example.com"],
                           "secrets": ["KEY"], "health_data": true}"#;
        write("community/tool.json", manifest);
        write("community/tool.py", "");
        write(
            "community/.cedar-install.json",
            r#"{"version": "2.0.0", "registry": "r", "digest": "d1", "files": {}, "installed_at": 1}"#,
        );
        write("local/tool.json", manifest);
        write("local/tool.py", "");
        let load = |name: &str| {
            crate::tools::custom::load_folder(&dir.join(name), name)
                .unwrap()
                .unwrap()
        };

        let gate = check_personal(&all(), &load("community")).expect("community tools ask");
        assert_eq!(gate.rule, Rule::Community);
        assert_eq!(
            gate.grants,
            ["community@d1"],
            "always covers this release only"
        );
        assert_eq!(gate.scope.as_deref(), Some("community 2.0.0"));
        assert!(gate.reason.contains("api.example.com"), "{}", gate.reason);
        assert!(gate.reason.contains("KEY"), "{}", gate.reason);
        assert!(gate.reason.contains("health data"), "{}", gate.reason);
        assert!(check_personal(&all(), &load("local")).is_none());
        let rules = Rules::parse("email").unwrap();
        assert!(check_personal(&rules, &load("community")).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
