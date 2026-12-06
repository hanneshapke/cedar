//! Whether a post on X is still up, who wrote it and where its links go, without an X API key:
//! the public oEmbed endpoint answers for any public post, and each `t.co` link in it says where
//! it leads. A post that was deleted, or whose account was made private, is `Gone`.

use anyhow::Result;
use async_trait::async_trait;
use regex::Regex;
use reqwest::StatusCode;
use serde_json::Value;
use std::sync::OnceLock;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum Post {
    /// The post is public. `handle` is its author's, as X spells it; `links` are where its links lead.
    Found {
        handle: String,
        links: Vec<String>,
    },
    Gone,
    /// X did not give a clear answer (an error, a rate limit). Nothing is decided on this.
    Unknown,
}

#[async_trait]
pub trait X: Send + Sync {
    async fn post(&self, handle: &str, id: &str) -> Post;
}

/// `(handle, id)` from a post's address on x.com or twitter.com.
pub fn parse_post_url(url: &str) -> Option<(String, String)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^https://(?:www\.|mobile\.)?(?:x|twitter)\.com/([A-Za-z0-9_]{1,15})/status/([0-9]{5,20})(?:[/?#].*)?$").unwrap());
    let c = re.captures(url.trim())?;
    Some((c[1].to_string(), c[2].to_string()))
}

/// When a post was made (Unix seconds), which its id encodes.
pub fn posted_at(id: &str) -> i64 {
    id.parse::<u64>()
        .map(|n| (((n >> 22) + 1_288_834_974_657) / 1000) as i64)
        .unwrap_or(0)
}

/// Whether `link` leads to the share page with this person's code (`…/share.html?r=<code>`).
pub fn links_to(link: &str, site_link: &str, code: &str) -> bool {
    let rest = link.split_once("://").map(|p| p.1).unwrap_or(link);
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let query = query.split('#').next().unwrap_or("");
    path.trim_end_matches('/').eq_ignore_ascii_case(site_link)
        && query
            .split('&')
            .any(|kv| kv.strip_prefix("r=") == Some(code))
}

pub struct OEmbedX {
    http: reqwest::Client,
}

impl OEmbedX {
    pub fn new() -> Result<Self> {
        // No redirects: a t.co link's target is read from its answer, never fetched.
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("curl/8.5.0")
            .build()?;
        Ok(OEmbedX { http })
    }

    async fn resolve(&self, short: &str) -> Option<String> {
        let resp = self.http.get(short).send().await.ok()?;
        if let Some(loc) = resp.headers().get("location").and_then(|v| v.to_str().ok()) {
            return Some(loc.to_string());
        }
        // Browsers get a page that redirects by script instead.
        let body = resp.text().await.ok()?;
        static RE: OnceLock<Regex> = OnceLock::new();
        let re = RE.get_or_init(|| Regex::new(r#"(?i)URL=([^"'>\s]+)"#).unwrap());
        re.captures(&body).map(|c| c[1].to_string())
    }
}

/// The author's handle and the `t.co` links of an oEmbed answer.
pub fn parse_oembed(v: &Value) -> Option<(String, Vec<String>)> {
    let handle = v["author_url"]
        .as_str()?
        .trim_end_matches('/')
        .rsplit('/')
        .next()?
        .to_string();
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r#"href="(https://t\.co/[A-Za-z0-9]+)""#).unwrap());
    let html = v["html"].as_str().unwrap_or("");
    Some((
        handle,
        re.captures_iter(html)
            .map(|c| c[1].to_string())
            .take(6)
            .collect(),
    ))
}

#[async_trait]
impl X for OEmbedX {
    async fn post(&self, handle: &str, id: &str) -> Post {
        let url = format!("https://publish.twitter.com/oembed?url=https%3A%2F%2Ftwitter.com%2F{handle}%2Fstatus%2F{id}&omit_script=true&dnt=true");
        let resp = match self.http.get(url).send().await {
            Ok(r) => r,
            Err(_) => return Post::Unknown,
        };
        match resp.status() {
            StatusCode::OK => {}
            // 404: deleted (or never there). 403: the account is private now.
            StatusCode::NOT_FOUND | StatusCode::FORBIDDEN => return Post::Gone,
            _ => return Post::Unknown,
        }
        let Some((handle, short)) = resp
            .json::<Value>()
            .await
            .ok()
            .as_ref()
            .and_then(parse_oembed)
        else {
            return Post::Unknown;
        };
        let mut links = Vec::new();
        for s in &short {
            if let Some(l) = self.resolve(s).await {
                links.push(l);
            }
        }
        Post::Found { handle, links }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn addresses_ids_and_links() {
        assert_eq!(
            parse_post_url("https://x.com/ada_l/status/1790000000000000000?s=20"),
            Some(("ada_l".into(), "1790000000000000000".into()))
        );
        assert_eq!(
            parse_post_url("https://twitter.com/ada/status/1790000000000000000"),
            Some(("ada".into(), "1790000000000000000".into()))
        );
        assert_eq!(
            parse_post_url("https://x.com.evil.example/ada/status/1790000000000000000"),
            None
        );
        assert_eq!(
            parse_post_url("http://x.com/ada/status/1790000000000000000"),
            None
        );
        // 2024-05-13
        assert_eq!(posted_at("1790000000000000000") / 86_400, 19_856);
        let site = "example.org/cedar/share.html";
        assert!(links_to(
            "https://example.org/cedar/share.html?r=abc123",
            site,
            "abc123"
        ));
        assert!(links_to(
            "https://Example.org/cedar/share.html?lang=de&r=abc123#top",
            site,
            "abc123"
        ));
        assert!(!links_to(
            "https://example.org/cedar/share.html?r=abc1234",
            site,
            "abc123"
        ));
        assert!(!links_to(
            "https://evil.example/?u=example.org/cedar/share.html?r=abc123",
            site,
            "abc123"
        ));
    }

    #[test]
    fn an_oembed_answer() {
        let v = json!({
            "author_url": "https://twitter.com/Ada_L",
            "html": "<blockquote class=\"twitter-tweet\"><p lang=\"en\" dir=\"ltr\">Trying Cedar <a href=\"https://t.co/AbC123xyZ9\">example.org/cedar/share.h…</a></p>&mdash; Ada (@Ada_L) <a href=\"https://twitter.com/Ada_L/status/1790000000000000000?ref_src=twsrc%5Etfw\">May 13, 2024</a></blockquote>"
        });
        assert_eq!(
            parse_oembed(&v),
            Some(("Ada_L".into(), vec!["https://t.co/AbC123xyZ9".into()]))
        );
    }
}
