//! Slash commands in a prompt: `/csv-report` names the skill of that name, wherever it is in the
//! text. The rule is the clients' (the web chat's `skills.js`, the phone apps' `SlashCommands`):
//! the `/` starts a word (at the start of the text or after whitespace), and the name, lowercase
//! letters, digits and hyphens, ends the text or is followed by whitespace or one of `.,;:!?)`.
//! So `a/b`, `/usr/bin` and `/csv-reports` name nothing.
//!
//! A message gets its skills from the client (`skills`). An agent's prompt is read here at each
//! run instead, against the skills cedar has then, so an agent keeps working when a skill it
//! names is added or deleted later.

use crate::cedar::CedarClient;

/// As many skills as cedar lets one run name.
pub const MAX_PER_RUN: usize = 5;

/// What may follow a command's name, besides whitespace and the end of the text.
const AFTER_NAME: &[char] = &['.', ',', ';', ':', '!', '?', ')'];

fn is_name_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'
}

/// The skills `text` names with `/name` words, in order and each once, keeping only those in
/// `installed`; at most [`MAX_PER_RUN`], the first ones.
pub fn named(text: &str, installed: &[String]) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '/' || (i > 0 && !chars[i - 1].is_whitespace()) {
            i += 1;
            continue;
        }
        let mut end = i + 1;
        while end < chars.len() && is_name_char(chars[end]) {
            end += 1;
        }
        let name: String = chars[i + 1..end].iter().collect();
        let ended = end == chars.len() || chars[end].is_whitespace() || AFTER_NAME.contains(&chars[end]);
        if !name.is_empty() && ended && installed.contains(&name) && !out.contains(&name) && out.len() < MAX_PER_RUN {
            out.push(name);
        }
        i = end.max(i + 1);
    }
    out
}

/// Whether `text` could name a skill at all: a cheap check before asking cedar for its skills.
fn may_name_one(text: &str) -> bool {
    text.split_whitespace().any(|w| w.starts_with('/'))
}

/// The skills an agent's prompt names, of those cedar has now. Without any `/word`, cedar isn't
/// asked; when cedar can't say, the run goes ahead without skills (and the reason is logged).
pub async fn in_prompt(cedar: &CedarClient, prompt: &str) -> Vec<String> {
    if !may_name_one(prompt) {
        return Vec::new();
    }
    let list = match cedar.skills().await {
        Ok(list) => list,
        Err(e) => {
            tracing::warn!(error = %e, "could not list cedar's skills for an agent's run; it runs without them");
            return Vec::new();
        }
    };
    let installed: Vec<String> = list["skills"]
        .as_array()
        .map(|skills| skills.iter().filter_map(|s| s["name"].as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    named(prompt, &installed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed() -> Vec<String> {
        ["csv-report", "brief-messages", "a", "b", "c", "d", "e"].map(String::from).to_vec()
    }

    #[test]
    fn a_skill_is_named_anywhere_in_the_text() {
        assert_eq!(named("/csv-report profile it", &installed()), ["csv-report"]);
        assert_eq!(named("Schreibe eine Zusammenfassung, /brief-messages", &installed()), ["brief-messages"]);
        assert_eq!(named("line one\nuse /brief-messages. And /csv-report!", &installed()), ["brief-messages", "csv-report"]);
        // Each once, unknown names skipped.
        assert_eq!(named("/nope /csv-report /csv-report", &installed()), ["csv-report"]);
    }

    #[test]
    fn only_whole_names_that_start_a_word() {
        for text in ["a/csv-report", "/csv-reports", "/csv-report/x", "/usr/bin", "/CSV-REPORT", "csv-report"] {
            assert!(named(text, &installed()).is_empty(), "{text}");
        }
        assert!(named("/csv-report", &[]).is_empty(), "nothing installed");
    }

    #[test]
    fn no_more_than_a_run_may_name() {
        assert_eq!(named("/a /b /c /d /e /csv-report", &installed()), ["a", "b", "c", "d", "e"]);
    }

    #[test]
    fn cedar_is_asked_only_when_a_word_starts_with_a_slash() {
        assert!(may_name_one("/csv-report"));
        assert!(may_name_one("do it\n/csv-report"));
        assert!(!may_name_one("Check the news at 7"));
        assert!(!may_name_one("and/or"));
    }
}
