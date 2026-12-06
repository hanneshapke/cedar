//! Making pictures from a description, for the agent's `generate_image`. Off until an admin
//! chooses where pictures are made (`PUT /v1/admin/images`):
//!
//! - **on this computer** ([`Mode::Local`]): a model cedar downloads and runs here (see
//!   [`local`]). The description never leaves the computer.
//! - **by a provider** ([`Mode::Remote`]): a server that speaks OpenAI's images API
//!   (`POST {base_url}/images/generations`), a hosted one for larger models than this computer
//!   holds, or one of the owner's own. The description of each picture is sent there, and
//!   nothing else of the conversation is; a private run does not use it (see
//!   [`Images::leaves_computer`]).
//!
//! The choice is the server's. It is kept in the `settings` table, the provider's key encrypted
//! with the other saved credentials. Neither descriptions nor pictures are logged here.

pub mod local;

use anyhow::{anyhow, bail, Context, Result};
use arc_swap::ArcSwap;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

/// Where the choice is saved in the settings table: `{"mode", "base_url"?, "model"?}`.
pub const SETTING: &str = "image_generation";
/// How long a provider gets for one picture.
const REMOTE_TIMEOUT: Duration = Duration::from_secs(180);
/// The largest picture taken from a provider.
const MAX_PICTURE_BYTES: usize = 32 << 20;
pub const MAX_PROMPT_CHARS: usize = 4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Off,
    Local,
    Remote,
}

/// A server that makes pictures over OpenAI's images API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    /// Without a trailing slash, e.g. `https://api.together.ai/v1`.
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
}

impl Remote {
    /// The server's host, as people are told where descriptions go.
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

/// The shape of a picture, as the tool offers it. The sizes are ones the open models were
/// trained on: about a megapixel, sides that divide by 64.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aspect {
    Square,
    Landscape,
    Portrait,
}

impl Aspect {
    pub const NAMES: [&'static str; 3] = ["square", "landscape", "portrait"];

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "square" => Some(Self::Square),
            "landscape" => Some(Self::Landscape),
            "portrait" => Some(Self::Portrait),
            _ => None,
        }
    }

    /// Width and height in pixels.
    pub fn size(self) -> (u32, u32) {
        match self {
            Self::Square => (1024, 1024),
            Self::Landscape => (1216, 832),
            Self::Portrait => (832, 1216),
        }
    }
}

/// One picture to make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub prompt: String,
    pub aspect: Aspect,
    /// The same seed and description give the same picture again, where the model allows.
    pub seed: Option<u64>,
}

/// A picture as it was made: an image file's bytes (PNG, JPEG or WebP), not yet looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub bytes: Vec<u8>,
    /// What made it, for the tool's answer: the model, and where it ran.
    pub made_by: String,
}

/// The server's image generation.
pub struct Images {
    http: reqwest::Client,
    choice: ArcSwap<Choice>,
    pub local: Arc<local::Local>,
}

impl Images {
    pub fn new(local: local::Local) -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .build()
                .context("building the HTTP client for image generation")?,
            choice: ArcSwap::from_pointee(Choice::default()),
            local: Arc::new(local),
        })
    }

    pub fn choice(&self) -> Arc<Choice> {
        self.choice.load_full()
    }

    /// Takes the choice as it was loaded from the database (see
    /// [`crate::integrations::Integrations::reload`]).
    pub fn set_choice(&self, choice: Choice) {
        self.choice.store(Arc::new(choice));
    }

    /// Whether `generate_image` is offered: a place to make pictures was chosen and can be used.
    pub fn offered(&self) -> bool {
        let choice = self.choice.load();
        match choice.mode {
            Mode::Off => false,
            Mode::Local => self.local.enabled(),
            Mode::Remote => choice.remote.is_some(),
        }
    }

    /// Whether a picture's description is sent to another computer: a provider is chosen, and
    /// it is not this computer itself. A private run gets no `generate_image` then.
    pub fn leaves_computer(&self) -> bool {
        let choice = self.choice.load();
        choice.mode == Mode::Remote && choice.remote.as_ref().is_some_and(|r| !r.is_loopback())
    }

    /// Makes one picture where the admin chose.
    pub async fn generate(&self, request: &Request) -> Result<Picture> {
        let choice = self.choice.load_full();
        match choice.mode {
            Mode::Off => bail!("image generation is turned off on this server"),
            Mode::Local => self.local.generate(request).await,
            Mode::Remote => {
                let remote = choice
                    .remote
                    .as_ref()
                    .ok_or_else(|| anyhow!("no provider is set up for image generation"))?;
                generate_remote(&self.http, remote, request).await
            }
        }
    }

    /// Asks a provider for its models, to learn before saving that the address answers and the
    /// key is taken, without paying for a picture. A server without such a list (404, 405) is
    /// believed; one that refuses the key or can't be reached is not.
    pub async fn check_remote(&self, remote: &Remote) -> Result<(), String> {
        let mut req = self
            .http
            .get(format!("{}/models", remote.base_url))
            .timeout(Duration::from_secs(20));
        if let Some(key) = &remote.api_key {
            req = req.bearer_auth(key);
        }
        let resp = req
            .send()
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
}

fn root_cause(e: &reqwest::Error) -> String {
    let mut source: &dyn std::error::Error = e;
    while let Some(next) = source.source() {
        source = next;
    }
    source.to_string()
}

/// The body of `POST {base_url}/images/generations` for one picture. The path is the same
/// everywhere, the fields are not, and a server may refuse a field it does not know, so each
/// gets only its own:
///
/// - Together reads `width` and `height`, and calls base64 `"base64"`;
/// - OpenAI reads `size` (of three it knows), always answers in base64 and takes no seed;
/// - everyone else gets OpenAI's older shape: `size` and `response_format: "b64_json"`.
///
/// Whichever is asked for, the answer is read the same way: `b64_json` or `url`.
pub fn remote_body(remote: &Remote, request: &Request) -> Value {
    let (width, height) = request.aspect.size();
    let host = remote.host();
    let is = |name: &str| host == name || host.ends_with(&format!(".{name}"));
    let mut body = json!({ "model": remote.model, "prompt": request.prompt, "n": 1 });
    if is("together.ai") || is("together.xyz") {
        body["width"] = json!(width);
        body["height"] = json!(height);
        body["response_format"] = json!("base64");
        body["output_format"] = json!("png");
    } else if is("openai.com") {
        body["size"] = json!(match request.aspect {
            Aspect::Square => "1024x1024",
            Aspect::Landscape => "1536x1024",
            Aspect::Portrait => "1024x1536",
        });
        return body;
    } else {
        body["size"] = json!(format!("{width}x{height}"));
        body["response_format"] = json!("b64_json");
    }
    if let Some(seed) = request.seed {
        body["seed"] = json!(seed);
    }
    body
}

/// What a provider said went wrong, from its answer: OpenAI's `{"error": {"message"}}`, or a
/// plain `{"error"}` / `{"detail"}` / `{"message"}`, cut short.
fn remote_error(body: &str) -> String {
    let said = serde_json::from_str::<Value>(body).ok().and_then(|v| {
        [&v["error"]["message"], &v["error"], &v["detail"], &v["message"]]
            .into_iter()
            .find_map(|m| m.as_str().map(str::to_string))
    });
    let text = said.unwrap_or_else(|| body.trim().to_string());
    text.chars().take(300).collect()
}

async fn generate_remote(http: &reqwest::Client, remote: &Remote, request: &Request) -> Result<Picture> {
    let host = remote.host();
    let mut req = http
        .post(format!("{}/images/generations", remote.base_url))
        .timeout(REMOTE_TIMEOUT)
        .json(&remote_body(remote, request));
    if let Some(key) = &remote.api_key {
        req = req.bearer_auth(key);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| anyhow!("could not reach {host}: {}", root_cause(&e)))?;
    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| anyhow!("{host} did not finish its answer: {}", root_cause(&e)))?;
    if !status.is_success() {
        bail!("{host} refused the picture ({status}): {}", remote_error(&body));
    }
    let answer: Value = serde_json::from_str(&body).map_err(|_| anyhow!("{host} answered something that is not JSON"))?;
    let first = &answer["data"][0];
    let bytes = if let Some(b64) = first["b64_json"].as_str() {
        // Some servers put a data: URL's prefix before it.
        let b64 = b64.rsplit(',').next().unwrap_or(b64).trim();
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|_| anyhow!("{host} sent a picture that is not valid base64"))?
    } else if let Some(link) = first["url"].as_str() {
        // The picture is at an address the provider names; fetched without the key.
        let link = reqwest::Url::parse(link).map_err(|_| anyhow!("{host} sent a link that is not a URL"))?;
        if !matches!(link.scheme(), "http" | "https") {
            bail!("{host} sent a link that is not an http(s) URL");
        }
        let resp = http
            .get(link)
            .timeout(REMOTE_TIMEOUT)
            .send()
            .await
            .map_err(|e| anyhow!("could not fetch the picture {host} made: {}", root_cause(&e)))?;
        if !resp.status().is_success() {
            bail!("could not fetch the picture {host} made ({})", resp.status());
        }
        if resp.content_length().is_some_and(|n| n > MAX_PICTURE_BYTES as u64) {
            bail!("the picture {host} made is larger than {} MB", MAX_PICTURE_BYTES >> 20);
        }
        resp.bytes()
            .await
            .map_err(|e| anyhow!("could not fetch the picture {host} made: {}", root_cause(&e)))?
            .to_vec()
    } else {
        bail!("{host} answered without a picture");
    };
    if bytes.is_empty() || bytes.len() > MAX_PICTURE_BYTES {
        bail!("the picture {host} made is empty or larger than {} MB", MAX_PICTURE_BYTES >> 20);
    }
    Ok(Picture { bytes, made_by: format!("{} at {host}", remote.model) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(base_url: &str) -> Remote {
        Remote { base_url: base_url.into(), model: "black-forest-labs/FLUX.1-schnell".into(), api_key: None }
    }

    #[test]
    fn where_a_description_goes() {
        assert_eq!(remote("https://api.together.ai/v1").host(), "api.together.ai");
        assert!(!remote("https://api.together.ai/v1").is_loopback());
        assert!(!remote("http://10.0.0.5:8000/v1").is_loopback());
        for own in ["http://127.0.0.1:8000/v1", "http://localhost:1234/v1", "http://[::1]:9/v1"] {
            assert!(remote(own).is_loopback(), "{own}");
        }
    }

    #[test]
    fn the_request_a_provider_gets() {
        let request = Request { prompt: "a red fox in snow".into(), aspect: Aspect::Landscape, seed: Some(7) };
        let model = "black-forest-labs/FLUX.1-schnell";
        assert_eq!(
            remote_body(&remote("https://x.test/v1"), &request),
            json!({ "model": model, "prompt": "a red fox in snow", "n": 1,
                    "size": "1216x832", "response_format": "b64_json", "seed": 7 })
        );
        assert_eq!(
            remote_body(&remote("https://api.together.ai/v1"), &request),
            json!({ "model": model, "prompt": "a red fox in snow", "n": 1, "width": 1216, "height": 832,
                    "response_format": "base64", "output_format": "png", "seed": 7 })
        );
        assert_eq!(
            remote_body(&remote("https://api.openai.com/v1"), &request),
            json!({ "model": model, "prompt": "a red fox in snow", "n": 1, "size": "1536x1024" })
        );
        // A name that only ends like a provider's is not that provider.
        assert!(remote_body(&remote("https://notopenai.com/v1"), &request)["seed"].is_u64());
        let unseeded = Request { seed: None, aspect: Aspect::Square, ..request };
        let body = remote_body(&remote("https://x.test/v1"), &unseeded);
        assert_eq!((body.get("seed"), body["size"].as_str()), (None, Some("1024x1024")));
        assert_eq!(Aspect::parse("portrait").map(Aspect::size), Some((832, 1216)));
        assert_eq!(Aspect::parse("tall"), None);
    }

    #[test]
    fn what_a_provider_says_went_wrong() {
        assert_eq!(remote_error(r#"{"error": {"message": "model not found", "type": "x"}}"#), "model not found");
        assert_eq!(remote_error(r#"{"error": "out of credit"}"#), "out of credit");
        assert_eq!(remote_error(r#"{"detail": "bad size"}"#), "bad size");
        assert_eq!(remote_error(" nope \n"), "nope");
        assert_eq!(remote_error(&"x".repeat(1000)).len(), 300);
    }
}
