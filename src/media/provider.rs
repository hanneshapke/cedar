//! What the media models share when an admin has them run by a provider instead of on this
//! computer: where the choice stands ([`Mode`], [`Choice`]), the provider itself ([`Remote`]),
//! and how it is asked whether it answers at all. Speech to text, text to speech and image
//! generation each keep their own choice, address and key.

use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Where a media model runs, if anywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Off,
    /// On this computer: a model cedar downloads, or a program the server's owner names.
    Local,
    /// By a provider that speaks OpenAI's API for it.
    Remote,
}

/// A server that runs the model over OpenAI's API, hosted or the owner's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    /// Without a trailing slash, e.g. `https://api.together.ai/v1`.
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
}

impl Remote {
    /// The server's host, as people are told where things are sent.
    pub fn host(&self) -> String {
        reqwest::Url::parse(&self.base_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default()
    }

    /// Whether the server is this computer itself (a loopback address).
    pub fn is_loopback(&self) -> bool {
        let Ok(url) = reqwest::Url::parse(&self.base_url) else { return false };
        let Some(host) = url.host_str() else { return false };
        let host = host.trim_matches(['[', ']']);
        host == "localhost"
            || host.ends_with(".localhost")
            || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
    }
}

/// What an admin chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub mode: Mode,
    /// The provider, kept while another mode is chosen so that switching back needs no retyping.
    pub remote: Option<Remote>,
}

impl Default for Choice {
    fn default() -> Self {
        Self { mode: Mode::Off, remote: None }
    }
}

impl Choice {
    /// Whether what the model is given goes to another computer: a provider is chosen, and it
    /// is not this computer itself.
    pub fn leaves_computer(&self) -> bool {
        self.mode == Mode::Remote && self.remote.as_ref().is_some_and(|r| !r.is_loopback())
    }
}

/// Asks a provider for its models, to learn before saving that the address answers and the key
/// is taken, without paying for any work. A server without such a list (404, 405) is believed;
/// one that refuses the key or can't be reached is not.
pub async fn check(http: &reqwest::Client, remote: &Remote) -> Result<(), String> {
    let mut req = http.get(format!("{}/models", remote.base_url)).timeout(Duration::from_secs(20));
    if let Some(key) = &remote.api_key {
        req = req.bearer_auth(key);
    }
    let resp = cedar_egress::send("Media provider", req)
        .await
        .map_err(|e| format!("could not reach {}: {}", remote.host(), root_cause(&e)))?;
    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(format!("{} refused the API key ({status})", remote.host()));
    }
    if status.is_server_error() {
        return Err(format!("{} answered {status}", remote.host()));
    }
    Ok(())
}

/// The innermost cause of a failed request, which says what went wrong ("connection refused").
pub fn root_cause(e: &reqwest::Error) -> String {
    let mut source: &dyn std::error::Error = e;
    while let Some(next) = source.source() {
        source = next;
    }
    source.to_string()
}

/// What a provider said went wrong, from its answer: OpenAI's `{"error": {"message"}}`, or a
/// plain `{"error"}` / `{"detail"}` / `{"message"}`, cut short.
pub fn error_text(body: &str) -> String {
    let said = serde_json::from_str::<serde_json::Value>(body).ok().and_then(|v| {
        [&v["error"]["message"], &v["error"], &v["detail"], &v["message"]]
            .into_iter()
            .find_map(|m| m.as_str().map(str::to_string))
    });
    let text = said.unwrap_or_else(|| body.trim().to_string());
    text.chars().take(300).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(base_url: &str) -> Remote {
        Remote { base_url: base_url.into(), model: "m".into(), api_key: None }
    }

    #[test]
    fn where_things_go() {
        assert_eq!(remote("https://api.together.ai/v1").host(), "api.together.ai");
        assert!(!remote("https://api.together.ai/v1").is_loopback());
        assert!(!remote("http://10.0.0.5:8000/v1").is_loopback());
        for own in ["http://127.0.0.1:8000/v1", "http://localhost:1234/v1", "http://[::1]:9/v1"] {
            assert!(remote(own).is_loopback(), "{own}");
        }
        let away = Choice { mode: Mode::Remote, remote: Some(remote("https://api.groq.com/openai/v1")) };
        assert!(away.leaves_computer());
        assert!(!Choice { mode: Mode::Local, ..away.clone() }.leaves_computer());
        assert!(!Choice { mode: Mode::Remote, remote: Some(remote("http://localhost:8000/v1")) }.leaves_computer());
    }

    #[test]
    fn what_a_provider_says_went_wrong() {
        assert_eq!(error_text(r#"{"error": {"message": "model not found", "type": "x"}}"#), "model not found");
        assert_eq!(error_text(r#"{"error": "out of credit"}"#), "out of credit");
        assert_eq!(error_text(r#"{"detail": "bad size"}"#), "bad size");
        assert_eq!(error_text(" nope \n"), "nope");
        assert_eq!(error_text(&"x".repeat(1000)).len(), 300);
    }
}
