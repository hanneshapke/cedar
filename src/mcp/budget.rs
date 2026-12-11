//! How many of the admin's MCP tools a run's requests carry (PR 4): all of them when their
//! definitions fit in `SCHEMA_FRACTION` of the model's window, otherwise those the request needs
//! most, by BM25, with `mcp_search` to find the others. Results too large for the model are put
//! in the sandbox instead.

use crate::tools::{McpTool, Tool, ToolContext};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// The part of the window the definitions of MCP tools may take.
pub const SCHEMA_FRACTION: f64 = 0.15;
/// The user's last messages read with the prompt to choose tools.
pub const HISTORY_TURNS: usize = 3;
const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;
/// Tools `mcp_search` returns.
pub const SEARCH_RESULTS: usize = 5;
/// Identical calls of an MCP tool in a run after which the model is told so.
pub const REPEAT_LIMIT: u32 = 3;
/// Where in the sandbox results too large for the model are written.
pub const OFFLOAD_DIR: &str = ".cedar/mcp";
pub const SEARCH_TOOL: &str = "mcp_search";

pub const MSG_SEARCH_DESCRIPTION: &str = "Find tools of this run's MCP servers that are not listed here. Say what you need to do in a few words; the tools found can be called right after.";
pub const MSG_SEARCH_FOOTER: &str = "These tools can now be called.";

const STOP_WORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "can", "do", "for", "from", "has", "have", "how", "i",
    "if", "in", "into", "is", "it", "its", "me", "my", "of", "on", "or", "please", "so", "that", "the",
    "this", "to", "use", "was", "what", "when", "with", "you", "your",
];

/// Lowercase words: cut on anything that is not a letter or a digit (`_` too), stop words out.
pub fn tokens(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !STOP_WORDS.contains(w))
        .map(str::to_string)
        .collect()
}

/// The words a tool is found by: its name three times, its title twice, its description and its
/// parameters' names and descriptions once.
fn document(t: &dyn Tool) -> Vec<String> {
    let mut words = Vec::new();
    for _ in 0..3 {
        words.extend(tokens(t.name()));
    }
    if let Some(o) = t.mcp() {
        for _ in 0..2 {
            words.extend(tokens(&o.title));
        }
    }
    words.extend(tokens(t.description()));
    if let Some(props) = t.schema()["properties"].as_object() {
        for (name, p) in props {
            words.extend(tokens(name));
            words.extend(tokens(p["description"].as_str().unwrap_or_default()));
        }
    }
    words
}

/// An Okapi BM25 index of tools.
pub struct Bm25 {
    docs: Vec<(String, HashMap<String, u32>, usize)>,
    df: HashMap<String, u32>,
    avg_len: f64,
}

impl Bm25 {
    pub fn new<'a>(tools: impl IntoIterator<Item = &'a dyn Tool>) -> Self {
        let mut docs = Vec::new();
        let mut df: HashMap<String, u32> = HashMap::new();
        for t in tools {
            let words = document(t);
            let mut tf: HashMap<String, u32> = HashMap::new();
            for w in &words {
                *tf.entry(w.clone()).or_default() += 1;
            }
            for w in tf.keys() {
                *df.entry(w.clone()).or_default() += 1;
            }
            docs.push((t.name().to_string(), tf, words.len()));
        }
        let avg_len = if docs.is_empty() { 0.0 } else { docs.iter().map(|d| d.2 as f64).sum::<f64>() / docs.len() as f64 };
        Self { docs, df, avg_len }
    }

    /// Every tool with a score above zero, best first (equal scores: by name).
    pub fn rank(&self, query: &str) -> Vec<(String, f64)> {
        let q: HashSet<String> = tokens(query).into_iter().collect();
        let n = self.docs.len() as f64;
        let mut out: Vec<(String, f64)> = self
            .docs
            .iter()
            .map(|(name, tf, len)| {
                let score = q
                    .iter()
                    .filter_map(|w| {
                        let f = f64::from(*tf.get(w)?);
                        let df = f64::from(self.df[w]);
                        let idf = ((n - df + 0.5) / (df + 0.5) + 1.0).ln();
                        let norm = 1.0 - BM25_B + BM25_B * (*len as f64) / self.avg_len.max(1.0);
                        Some(idf * f * (BM25_K1 + 1.0) / (f + BM25_K1 * norm))
                    })
                    .sum::<f64>();
                (name.clone(), score)
            })
            .filter(|(_, s)| *s > 0.0)
            .collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        out
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Selection {
    /// In name order, so the prompt's prefix stays the same from one request to the next.
    pub offered: Vec<String>,
    pub deferred: Vec<String>,
    pub search_offered: bool,
}

/// Which MCP tools a run's requests carry: those `query` needs most, within `max_tokens`, `pinned`
/// first.
pub fn select(
    index: &Bm25,
    tools: &[&dyn Tool],
    pinned: &[String],
    query: &str,
    max_tokens: u32,
    cost: impl Fn(&dyn Tool) -> u32,
    search_cost: u32,
) -> Selection {
    let total: u64 = tools.iter().map(|t| u64::from(cost(*t))).sum();
    let mut names: Vec<String> = tools.iter().map(|t| t.name().to_string()).collect();
    names.sort();
    if total <= u64::from(max_tokens) {
        return Selection { offered: names, deferred: Vec::new(), search_offered: false };
    }
    let by_name: HashMap<&str, &dyn Tool> = tools.iter().map(|t| (t.name(), *t)).collect();
    let mut offered: Vec<String> = Vec::new();
    let mut used = u64::from(search_cost);
    for p in pinned {
        if let Some(t) = by_name.get(p.as_str()) {
            if !offered.contains(p) {
                used += u64::from(cost(*t));
                offered.push(p.clone());
            }
        }
    }
    for (name, _) in index.rank(query) {
        let Some(t) = by_name.get(name.as_str()) else { continue };
        if offered.contains(&name) {
            continue;
        }
        let c = u64::from(cost(*t));
        if used + c <= u64::from(max_tokens) {
            used += c;
            offered.push(name);
        }
    }
    offered.sort();
    let deferred: Vec<String> = names.into_iter().filter(|n| !offered.contains(n)).collect();
    Selection { search_offered: !deferred.is_empty(), offered, deferred }
}

/// `mcp_search`: finds the run's deferred MCP tools, which its next requests then carry.
pub struct McpSearch {
    index: Bm25,
    deferred: Vec<Arc<McpTool>>,
    /// Names loaded by searches (and calls), oldest first.
    pub loaded: Arc<Mutex<Vec<String>>>,
    costs: HashMap<String, u32>,
    max_tokens: u32,
}

impl McpSearch {
    pub fn new(deferred: Vec<Arc<McpTool>>, costs: HashMap<String, u32>, max_tokens: u32) -> Self {
        let index = Bm25::new(deferred.iter().map(|t| t.as_ref() as &dyn Tool));
        Self { index, deferred, loaded: Arc::default(), costs, max_tokens }
    }

    /// Carry `name` in the next requests, dropping the oldest loaded tools past the budget.
    pub fn load(&self, name: &str) {
        let mut loaded = self.loaded.lock().unwrap();
        if loaded.iter().any(|n| n == name) {
            return;
        }
        loaded.push(name.to_string());
        let cost = |n: &String| u64::from(*self.costs.get(n).unwrap_or(&0));
        while loaded.len() > 1 && loaded.iter().map(cost).sum::<u64>() > u64::from(self.max_tokens) {
            loaded.remove(0);
        }
    }

    pub fn defers(&self, name: &str) -> bool {
        self.deferred.iter().any(|t| t.name() == name)
    }
}

#[async_trait]
impl Tool for McpSearch {
    fn name(&self) -> &str {
        SEARCH_TOOL
    }

    fn description(&self) -> &str {
        MSG_SEARCH_DESCRIPTION
    }

    fn schema(&self) -> Value {
        json!({ "type": "object", "properties": { "query": { "type": "string", "description": "What you need to do, in a few words." } }, "required": ["query"] })
    }

    async fn call(&self, _: &ToolContext, input: &Value) -> Result<String> {
        let query = input["query"].as_str().unwrap_or_default();
        let found: Vec<String> = self.index.rank(query).into_iter().take(SEARCH_RESULTS).map(|(n, _)| n).collect();
        if found.is_empty() {
            return Ok("No tool matches; try other words.".into());
        }
        let mut lines = Vec::new();
        for name in &found {
            self.load(name);
            let t = self.deferred.iter().find(|t| t.name() == name).expect("ranked from these");
            let description: String = t.description().chars().take(200).collect();
            lines.push(format!("{name}: {description}"));
        }
        lines.push(MSG_SEARCH_FOOTER.into());
        Ok(lines.join("\n"))
    }
}

/// What the model reads of a result longer than `max`: its start and end, and where the whole
/// of it is.
pub fn offloaded(full: &str, max: usize, note: &str) -> String {
    let head = floor(full, max * 2 / 5);
    let tail_len = max / 5;
    let mut start = full.len().saturating_sub(tail_len);
    while !full.is_char_boundary(start) {
        start += 1;
    }
    format!("{}\n…\n{}\n\n{note}", &full[..head], &full[start..])
}

fn floor(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

pub fn offload_note(bytes: usize, path: &str, json: Option<(&str, &Value)>) -> String {
    let json = match json {
        Some((p, v)) => {
            let keys: Vec<&str> = v.as_object().map(|m| m.keys().map(String::as_str).collect()).unwrap_or_default();
            format!(", and its structured content at {p} (top-level keys: {})", keys.join(", "))
        }
        None => String::new(),
    };
    format!("[The whole result ({bytes} bytes) is in the workspace at {path}{json}. Read parts of it with read_file, or work on it with run_python, rather than making the call again.]")
}

pub fn repeated_note(n: u32) -> String {
    format!("[You made this exact call {n} times in this run. If the result isn't what you need, change the arguments or try something else.]")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::ToolOutput;

    struct T(String, String);

    #[async_trait]
    impl Tool for T {
        fn name(&self) -> &str {
            &self.0
        }
        fn description(&self) -> &str {
            &self.1
        }
        fn schema(&self) -> Value {
            json!({ "type": "object", "properties": {} })
        }
        async fn call(&self, _: &ToolContext, _: &Value) -> Result<String> {
            Ok(String::new())
        }
        async fn call_output(&self, _: &ToolContext, _: &Value) -> Result<ToolOutput> {
            Ok(ToolOutput::from(String::new()))
        }
    }

    fn synthetic() -> Vec<T> {
        let verbs = ["create", "list", "get", "update", "delete"];
        let things = ["issue", "page", "event", "file", "comment", "user", "project", "label", "team", "doc"];
        let mut out = Vec::new();
        for (i, thing) in things.iter().enumerate() {
            let server = ["linear", "notion", "jira", "drive", "slackish"][i % 5];
            for v in verbs {
                out.push(T(format!("{server}__{v}_{thing}"), format!("{v} a {thing} in {server}.")));
            }
        }
        out
    }

    #[test]
    fn bm25_ranks_the_obvious_tool_first() {
        let tools = synthetic();
        assert_eq!(tools.len(), 50);
        let index = Bm25::new(tools.iter().map(|t| t as &dyn Tool));
        assert_eq!(index.rank("create a linear issue")[0].0, "linear__create_issue");
        assert!(index.rank("the of and").is_empty());
    }

    #[test]
    fn selection_respects_the_budget_and_is_stable() {
        let tools = synthetic();
        let refs: Vec<&dyn Tool> = tools.iter().map(|t| t as &dyn Tool).collect();
        let index = Bm25::new(refs.iter().copied());
        let max = (32_768.0 * SCHEMA_FRACTION) as u32;
        let cost = |_: &dyn Tool| 400;
        let a = select(&index, &refs, &[], "create a linear issue", max, cost, 100);
        let b = select(&index, &refs, &[], "create a linear issue", max, cost, 100);
        assert_eq!(a, b);
        assert!(a.search_offered);
        assert!(a.offered.len() as u32 * 400 + 100 <= max, "{a:?}");
        assert!(a.offered.contains(&"linear__create_issue".to_string()));
        let mut sorted = a.offered.clone();
        sorted.sort();
        assert_eq!(a.offered, sorted);
        assert_eq!(a.offered.len() + a.deferred.len(), 50);
    }

    #[test]
    fn pinned_tools_come_first_and_everything_that_fits_is_offered() {
        let tools = synthetic();
        let refs: Vec<&dyn Tool> = tools.iter().map(|t| t as &dyn Tool).collect();
        let index = Bm25::new(refs.iter().copied());
        let s = select(&index, &refs, &["jira__delete_event".into()], "zzz", 1000, |_| 400, 100);
        assert_eq!(s.offered, ["jira__delete_event"], "a score of zero is never added, a pinned tool is");
        let small = &refs[..3];
        let s = select(&index, small, &[], "anything", 1000, |_| 10, 100);
        assert_eq!(s.offered.len(), 3);
        assert!(!s.search_offered);
    }

    #[test]
    fn offloaded_keeps_the_ends() {
        let full = format!("{}{}", "a".repeat(1000), "é".repeat(500));
        let out = offloaded(&full, 100, "[note]");
        assert!(out.starts_with(&"a".repeat(40)));
        assert!(out.contains("é") && out.ends_with("[note]"));
        assert!(out.len() < 200);
    }
}
