use super::{truncate_output, Tool, ToolContext};
use crate::media::provider::root_cause;
use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use chrono::{Days, Months, NaiveDate};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

const DEFAULT_COUNT: u64 = 5;
const MAX_COUNT: u64 = 20;
/// Brave's free plan allows one request per second, so one retry after this pause is enough.
const RATE_LIMIT_PAUSE: Duration = Duration::from_secs(1);

/// The `web_search` tool: one search engine answers, a SearXNG instance, Linkup or Brave Search,
/// and its results reach the model as the same numbered list.
///
/// Unlike the other tools this one runs in the cedar process, not in the sandbox: the container has
/// no network, and an engine's API key must stay out of it.
pub(crate) struct WebSearch {
    engine: Box<dyn SearchEngine>,
    description: String,
}

impl WebSearch {
    pub(crate) fn new(engine: Box<dyn SearchEngine>) -> Self {
        let description = format!(
            "Search the web with {} and return the top results as titles, URLs, and snippets. \
             Use it for current information or facts you are unsure about. It does not fetch full pages.",
            engine.id().name()
        );
        Self {
            engine,
            description,
        }
    }
}

/// Which engine it is, as the admin API and the saved choice write it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EngineId {
    Searxng,
    Linkup,
    Brave,
}

impl EngineId {
    /// The engine's name, as the tool's description gives it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Searxng => "SearXNG",
            Self::Linkup => "Linkup",
            Self::Brave => "Brave Search",
        }
    }
}

/// A search engine `web_search` can send its searches to.
#[async_trait]
pub(crate) trait SearchEngine: Send + Sync {
    fn id(&self) -> EngineId;

    /// The results of `search`, best first; there may be more than `search.count`.
    async fn search(&self, search: &Search<'_>, timeout: Duration) -> Result<Vec<Hit>>;
}

/// Check `engine` with one small search, before its key or address is saved.
pub(crate) async fn check_engine(engine: &dyn SearchEngine, timeout: Duration) -> Result<()> {
    let search = Search {
        query: "cedar",
        count: 1,
        freshness: None,
    };
    engine.search(&search, timeout).await.map(drop)
}

/// One search result, whichever engine found it.
#[derive(Debug)]
pub(crate) struct Hit {
    title: String,
    url: String,
    /// How old the page is, as the engine says: "3 days ago", or a day such as "2026-12-21".
    age: Option<String>,
    snippet: String,
}

/// Brave Search, through its API: an engine of `web_search`, and where `search_products` searches
/// the web.
pub struct BraveSearch {
    http: reqwest::Client,
    api_key: String,
    base_url: String,
}

impl BraveSearch {
    /// `base_url` is the full web search endpoint (see `DEFAULT_BRAVE_BASE_URL`).
    pub fn new(api_key: String, base_url: String) -> Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .context("building HTTP client")?;
        Ok(Self {
            http,
            api_key,
            base_url,
        })
    }

    /// Check the key with one small search, before it is saved. Being rate limited counts as
    /// accepted: Brave only says so to a key it knows.
    pub async fn check_key(&self, timeout: Duration) -> Result<()> {
        let search = Search {
            query: "cedar",
            count: 1,
            freshness: None,
        };
        let resp = self.send(&search, timeout).await?;
        let status = resp.status();
        match status {
            s if s.is_success() || s == StatusCode::TOO_MANY_REQUESTS => Ok(()),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                bail!("Brave Search rejected the API key ({status})")
            }
            _ => {
                let text = resp.text().await.unwrap_or_default();
                bail!("Brave Search error {status}: {}", error_message(&text))
            }
        }
    }

    /// The `web.results` of a search for `query`, as Brave sends them, for tools that read more
    /// than the snippets (`search_products`). A rate-limited search is retried once.
    pub(crate) async fn results(
        &self,
        query: &str,
        count: u64,
        timeout: Duration,
    ) -> Result<Vec<Value>> {
        let search = Search {
            query,
            count: count.clamp(1, MAX_COUNT),
            freshness: None,
        };
        let mut resp = self.send(&search, timeout).await?;
        if resp.status() == StatusCode::TOO_MANY_REQUESTS {
            tokio::time::sleep(RATE_LIMIT_PAUSE).await;
            resp = self.send(&search, timeout).await?;
        }
        let status = resp.status();
        let text = resp.text().await.context("reading Brave Search response")?;
        match status {
            s if s.is_success() => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                bail!("Brave Search rejected the API key ({status})")
            }
            StatusCode::TOO_MANY_REQUESTS => bail!("Brave Search is rate limited"),
            _ => bail!("Brave Search error {status}: {}", error_message(&text)),
        }
        let body: Value = serde_json::from_str(&text).context("parsing Brave Search response")?;
        Ok(body["web"]["results"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }

    async fn send(&self, search: &Search<'_>, timeout: Duration) -> Result<reqwest::Response> {
        let mut params = vec![
            ("q", search.query.to_string()),
            ("count", search.count.to_string()),
        ];
        if let Some(freshness) = search.freshness {
            params.push(("freshness", freshness.code().to_string()));
        }
        cedar_egress::send("Brave Search", self.http
            .get(&self.base_url)
            .header("Accept", "application/json")
            .header("X-Subscription-Token", &self.api_key)
            .query(&params)
            .timeout(timeout)
        )
            .await
            .context("sending Brave Search request")
    }
}

#[async_trait]
impl SearchEngine for BraveSearch {
    fn id(&self) -> EngineId {
        EngineId::Brave
    }

    async fn search(&self, search: &Search<'_>, timeout: Duration) -> Result<Vec<Hit>> {
        let mut resp = self.send(search, timeout).await?;
        if resp.status() == StatusCode::TOO_MANY_REQUESTS {
            tokio::time::sleep(RATE_LIMIT_PAUSE).await;
            resp = self.send(search, timeout).await?;
        }
        let status = resp.status();
        let text = resp.text().await.context("reading Brave Search response")?;
        match status {
            s if s.is_success() => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                bail!("Brave Search rejected the API key ({status})")
            }
            StatusCode::TOO_MANY_REQUESTS => {
                bail!("Brave Search is rate limited; wait a moment before searching again")
            }
            _ => bail!("Brave Search error {status}: {}", error_message(&text)),
        }
        let body: Value = serde_json::from_str(&text).context("parsing Brave Search response")?;
        Ok(brave_hits(&body))
    }
}

/// A SearXNG instance (<https://docs.searxng.org>), through its JSON API. It needs no key, but
/// the instance's `settings.yml` must list `json` under `search.formats`.
pub(crate) struct Searxng {
    http: reqwest::Client,
    endpoint: String,
}

impl Searxng {
    /// `address` is the instance's, such as `http://localhost:8888`.
    pub(crate) fn new(address: &str) -> Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .context("building HTTP client")?;
        Ok(Self {
            http,
            endpoint: format!("{}/search", address.trim_end_matches('/')),
        })
    }
}

#[async_trait]
impl SearchEngine for Searxng {
    fn id(&self) -> EngineId {
        EngineId::Searxng
    }

    async fn search(&self, search: &Search<'_>, timeout: Duration) -> Result<Vec<Hit>> {
        let mut params = vec![("q", search.query), ("format", "json")];
        if let Some(freshness) = search.freshness {
            let range = match freshness {
                Freshness::Day => "day",
                Freshness::Week => "week",
                Freshness::Month => "month",
                Freshness::Year => "year",
            };
            params.push(("time_range", range));
        }
        let resp = cedar_egress::send("SearXNG", self.http
            .get(&self.endpoint)
            .header("Accept", "application/json")
            .query(&params)
            .timeout(timeout)
        )
            .await
            .map_err(|e| anyhow!("could not reach SearXNG: {}", root_cause(&e)))?;
        let status = resp.status();
        let text = resp.text().await.context("reading SearXNG response")?;
        match status {
            s if s.is_success() => {}
            StatusCode::FORBIDDEN => bail!(
                "SearXNG refused to answer in JSON ({status}): its settings.yml must list json \
                 under search.formats"
            ),
            StatusCode::TOO_MANY_REQUESTS => bail!(
                "SearXNG refused the search ({status}): its limiter takes cedar for a bot; turn \
                 server.limiter off in its settings.yml, or let cedar's address through in its \
                 limiter.toml"
            ),
            StatusCode::NOT_FOUND => {
                bail!("SearXNG error {status}: check the address of the instance")
            }
            // Without the page that came with it: a web server in front of the instance may name
            // an internal address there.
            _ => bail!("SearXNG error {status}"),
        }
        // Another service at a mistyped address answers with a page, or with JSON of its own.
        let body: Value = serde_json::from_str(&text).unwrap_or_default();
        if !body["results"].is_array() {
            bail!("the answer is not SearXNG's: check the address of the instance");
        }
        let hits = searxng_hits(&body);
        let unanswered = unresponsive_engines(&body);
        if hits.is_empty() && !unanswered.is_empty() {
            bail!(
                "SearXNG found nothing, and some of its engines did not answer: {}",
                truncate_output(&unanswered.join(", "), 300)
            );
        }
        Ok(hits)
    }
}

/// Linkup (<https://www.linkup.so>), a search API from a French company, with an API key: its
/// standard search, which answers with the results alone.
pub(crate) struct Linkup {
    http: reqwest::Client,
    api_key: String,
    endpoint: String,
}

impl Linkup {
    /// `endpoint` is Linkup's search endpoint (see `DEFAULT_LINKUP_BASE_URL`).
    pub(crate) fn new(api_key: String, endpoint: String) -> Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .context("building HTTP client")?;
        Ok(Self {
            http,
            api_key,
            endpoint,
        })
    }
}

#[async_trait]
impl SearchEngine for Linkup {
    fn id(&self) -> EngineId {
        EngineId::Linkup
    }

    async fn search(&self, search: &Search<'_>, timeout: Duration) -> Result<Vec<Hit>> {
        let mut body = json!({
            "q": search.query,
            "depth": "standard",
            "outputType": "searchResults",
            "maxResults": search.count,
        });
        if let Some(freshness) = search.freshness {
            body["fromDate"] = json!(since(freshness, chrono::Utc::now().date_naive()));
        }
        let resp = cedar_egress::send("Linkup", self.http
            .post(&self.endpoint)
            .bearer_auth(&self.api_key)
            .json(&body)
            .timeout(timeout)
        )
            .await
            .map_err(|e| anyhow!("could not reach Linkup: {}", root_cause(&e)))?;
        let status = resp.status();
        let text = resp.text().await.context("reading Linkup response")?;
        match status {
            s if s.is_success() => {}
            StatusCode::UNAUTHORIZED => bail!("Linkup rejected the API key ({status})"),
            StatusCode::TOO_MANY_REQUESTS => bail!(
                "Linkup refused the search ({status}): the account is out of credits, or searching \
                 too fast"
            ),
            _ => bail!("Linkup error {status}: {}", truncate_output(text.trim(), 300)),
        }
        let body: Value = serde_json::from_str(&text).context("parsing Linkup response")?;
        Ok(linkup_hits(&body))
    }
}

/// The first day of the results `freshness` asks for, counted back from `today`, as Linkup's
/// `fromDate` takes it.
fn since(freshness: Freshness, today: NaiveDate) -> String {
    let day = match freshness {
        Freshness::Day => today - Days::new(1),
        Freshness::Week => today - Days::new(7),
        Freshness::Month => today - Months::new(1),
        Freshness::Year => today - Months::new(12),
    };
    day.format("%Y-%m-%d").to_string()
}

#[async_trait]
impl Tool for WebSearch {
    fn name(&self) -> &str {
        "web_search"
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn schema(&self) -> Value {
        json!({ "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "The search query." },
                    "count": { "type": "integer", "minimum": 1, "maximum": MAX_COUNT,
                               "description": "How many results to return (default 5)." },
                    "freshness": { "type": "string", "enum": Freshness::ALL.map(Freshness::code),
                                   "description": "Only results from the past day (pd), week (pw), month (pm), or year (py)." }
                },
                "required": ["query"] })
    }

    async fn call(&self, ctx: &ToolContext, input: &Value) -> Result<String> {
        let search = parse_input(input)?;
        let hits = self.engine.search(&search, ctx.timeout).await?;
        Ok(truncate_output(
            &format_hits(&hits, search.count as usize),
            ctx.max_output,
        ))
    }
}

/// What the model asked `web_search` for.
#[derive(Debug)]
pub(crate) struct Search<'a> {
    query: &'a str,
    count: u64,
    freshness: Option<Freshness>,
}

/// How recent the results must be: from the past day, week, month, or year.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Freshness {
    Day,
    Week,
    Month,
    Year,
}

impl Freshness {
    const ALL: [Self; 4] = [Self::Day, Self::Week, Self::Month, Self::Year];

    /// What the model writes, which is also what Brave takes.
    fn code(self) -> &'static str {
        match self {
            Self::Day => "pd",
            Self::Week => "pw",
            Self::Month => "pm",
            Self::Year => "py",
        }
    }
}

fn parse_input(input: &Value) -> Result<Search<'_>> {
    let query = input["query"]
        .as_str()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .ok_or_else(|| anyhow!("missing query"))?;
    let count = input["count"]
        .as_u64()
        .unwrap_or(DEFAULT_COUNT)
        .clamp(1, MAX_COUNT);
    let freshness = input["freshness"]
        .as_str()
        .map(|code| {
            Freshness::ALL
                .into_iter()
                .find(|f| f.code() == code)
                .ok_or_else(|| anyhow!("invalid freshness {code:?}; use one of pd, pw, pm, py"))
        })
        .transpose()?;
    Ok(Search {
        query,
        count,
        freshness,
    })
}

/// A numbered list of the first `count` hits, or a note that there were none.
fn format_hits(hits: &[Hit], count: usize) -> String {
    if hits.is_empty() {
        return "No results.".to_string();
    }
    hits.iter()
        .take(count)
        .enumerate()
        .map(|(i, hit)| {
            let mut entry = format!("{}. {}\n   {}", i + 1, hit.title, hit.url);
            if let Some(age) = &hit.age {
                entry.push_str(&format!(" ({age})"));
            }
            if !hit.snippet.is_empty() {
                entry.push_str("\n   ");
                entry.push_str(&hit.snippet);
            }
            entry
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Brave's `web.results` as hits, its markup turned into plain text.
fn brave_hits(body: &Value) -> Vec<Hit> {
    body["web"]["results"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| Hit {
            title: clean(r["title"].as_str().unwrap_or("(untitled)")),
            url: r["url"].as_str().unwrap_or_default().to_string(),
            age: r["age"].as_str().map(String::from),
            snippet: clean(r["description"].as_str().unwrap_or_default()),
        })
        .collect()
}

/// SearXNG's `results` as hits. Their text is plain, not HTML, so what looks like a tag in it is
/// kept. Some carry the time they were published, of which the day is kept; those without a URL
/// are left out.
fn searxng_hits(body: &Value) -> Vec<Hit> {
    body["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some(Hit {
                title: one_line(r["title"].as_str().unwrap_or("(untitled)")),
                url: r["url"].as_str()?.to_string(),
                age: r["publishedDate"]
                    .as_str()
                    .and_then(|time| time.get(..10))
                    .map(String::from),
                snippet: one_line(r["content"].as_str().unwrap_or_default()),
            })
        })
        .collect()
}

/// The engines a SearXNG instance got no answer from, each with why: "duckduckgo (CAPTCHA)".
fn unresponsive_engines(body: &Value) -> Vec<String> {
    body["unresponsive_engines"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| Some(format!("{} ({})", e[0].as_str()?, e[1].as_str()?)))
        .collect()
}

/// Linkup's text `results` as hits, with the day some were published; image results are left out.
/// Their text is plain too.
fn linkup_hits(body: &Value) -> Vec<Hit> {
    body["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["type"].as_str() == Some("text"))
        .filter_map(|r| {
            Some(Hit {
                title: one_line(r["name"].as_str().unwrap_or("(untitled)")),
                url: r["url"].as_str()?.to_string(),
                age: r["publishedAt"].as_str().map(String::from),
                snippet: one_line(r["content"].as_str().unwrap_or_default()),
            })
        })
        .collect()
}

/// Brave marks matched terms with `<strong>` and HTML-escapes the rest; turn that into plain text.
pub(crate) fn clean(s: &str) -> String {
    let mut text = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        // Only treat `<` as a tag when a tag name follows, so "a < b" survives.
        if c == '<'
            && chars
                .peek()
                .is_some_and(|n| n.is_ascii_alphabetic() || *n == '/')
        {
            for t in chars.by_ref() {
                if t == '>' {
                    break;
                }
            }
        } else {
            text.push(c);
        }
    }
    one_line(
        &text
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#x27;", "'")
            .replace("&#39;", "'")
            .replace("&amp;", "&"),
    )
}

/// `s` on one line, its runs of whitespace made one space: the list of results has a line per part.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The detail from Brave's `{"error": {"detail": ...}}` body, or a prefix of the raw body.
fn error_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v["error"]["detail"]
                .as_str()
                .or_else(|| v["error"]["message"].as_str())
                .map(String::from)
        })
        .unwrap_or_else(|| truncate_output(body.trim(), 300))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the model reads of a Brave answer.
    fn format_results(body: &Value, count: usize) -> String {
        format_hits(&brave_hits(body), count)
    }

    #[test]
    fn results_are_numbered_with_url_age_and_snippet() {
        let body = json!({ "web": { "results": [
            { "title": "Rust", "url": "https://rust-lang.org", "description": "A language", "age": "2 days ago" },
            { "title": "Crates", "url": "https://crates.io" },
        ] } });
        assert_eq!(
            format_results(&body, 5),
            "1. Rust\n   https://rust-lang.org (2 days ago)\n   A language\n\n2. Crates\n   https://crates.io"
        );
    }

    #[test]
    fn html_markup_and_entities_become_plain_text() {
        let body = json!({ "web": { "results": [
            { "title": "The <strong>Rust</strong> book", "url": "https://x.test",
              "description": "Tom &amp; Jerry&#x27;s <strong>guide</strong>\n to a &lt; b" },
        ] } });
        assert_eq!(
            format_results(&body, 5),
            "1. The Rust book\n   https://x.test\n   Tom & Jerry's guide to a < b"
        );
        assert_eq!(clean("1 < 2 and 3 > 2"), "1 < 2 and 3 > 2");
    }

    #[test]
    fn no_results_says_so() {
        assert_eq!(format_results(&json!({}), 5), "No results.");
        assert_eq!(
            format_results(&json!({ "web": { "results": [] } }), 5),
            "No results."
        );
    }

    #[test]
    fn extra_results_beyond_count_are_dropped() {
        let body = json!({ "web": { "results": [
            { "title": "a", "url": "u1" }, { "title": "b", "url": "u2" },
        ] } });
        assert!(!format_results(&body, 1).contains("u2"));
    }

    #[test]
    fn input_defaults_and_clamps() {
        let input = json!({ "query": "  rust  " });
        let s = parse_input(&input).unwrap();
        assert_eq!((s.query, s.count, s.freshness), ("rust", 5, None));

        let input = json!({ "query": "q", "count": 500, "freshness": "pw" });
        let s = parse_input(&input).unwrap();
        assert_eq!((s.count, s.freshness), (20, Some(Freshness::Week)));
        assert_eq!(
            parse_input(&json!({ "query": "q", "count": 0 }))
                .unwrap()
                .count,
            1
        );
    }

    #[test]
    fn bad_input_is_rejected() {
        assert!(parse_input(&json!({})).is_err());
        assert!(parse_input(&json!({ "query": "   " })).is_err());
        assert!(parse_input(&json!({ "query": 7 })).is_err());
        let err = parse_input(&json!({ "query": "q", "freshness": "decade" })).unwrap_err();
        assert!(err.to_string().contains("freshness"));
    }

    #[test]
    fn a_freshness_is_a_first_day_for_linkup() {
        let from = |freshness, today: &str| since(freshness, today.parse().unwrap());
        assert_eq!(from(Freshness::Day, "2027-01-01"), "2026-12-31");
        assert_eq!(from(Freshness::Week, "2026-12-24"), "2026-12-17");
        // The month before may be shorter, and so may the year before.
        assert_eq!(from(Freshness::Month, "2027-03-31"), "2027-02-28");
        assert_eq!(from(Freshness::Year, "2028-02-29"), "2027-02-28");
    }

    #[test]
    fn error_detail_is_extracted() {
        let body = r#"{"type":"ErrorResponse","error":{"code":"VALIDATION","detail":"query too long","status":422}}"#;
        assert_eq!(error_message(body), "query too long");
        assert_eq!(error_message("  upstream exploded "), "upstream exploded");
    }
}
