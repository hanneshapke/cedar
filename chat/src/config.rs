//! Service configuration, read from the environment.

use anyhow::{anyhow, bail, Result};
use std::net::SocketAddr;
use std::str::FromStr;

#[derive(Debug, Clone)]
pub struct Config {
    /// Base URL of the cedar server.
    pub cedar_url: String,
    /// The bearer key this service uses for cedar. Never sent to the browser.
    pub cedar_api_key: String,
    pub bind_addr: SocketAddr,
    pub database_url: String,
    /// If set, the browser must present this token. Without it, anyone who can reach
    /// `bind_addr` can use the agent, so only leave it unset on a loopback address.
    pub access_token: Option<String>,
    /// If set, the Integrations settings (API keys, the Google account) are offered to whoever
    /// presents this token as well. Without it they are hidden.
    pub admin_token: Option<String>,
    /// Who may manage cedar's models (`CHAT_MODELS_ACCESS`): everyone the access token lets in
    /// (the default), or admins only. The integration secrets and the Google account stay with
    /// admins either way.
    pub models_access: ModelsAccess,
    /// This server's address as the browser reaches it, for the "Connect Google" redirect URI.
    pub public_url: String,
    /// How much earlier conversation is inlined into the prompt when the previous cedar run is gone
    /// and can't be continued.
    pub history_max_bytes: usize,
    /// How long a private conversation may sit idle before it is deleted for the person who
    /// didn't end it (`CHAT_PRIVATE_TTL_SECS`, a day).
    pub private_ttl: std::time::Duration,
    /// How long a response may wait for the person (an approval, a plan to agree to) before they
    /// are told out of the app (`CHAT_ATTENTION_DELAY_SECS`, 20): long enough that whoever is
    /// looking at the page answers first.
    pub attention_delay: std::time::Duration,
    /// Where Pushover messages are POSTed; overridable so tests can point at a mock.
    pub pushover_url: String,
    /// Where iPhone pushes are POSTed, when set: overrides the production and sandbox APNs
    /// addresses (for a mock in tests, or a relay).
    pub apns_url: Option<String>,
    /// Where Android pushes through Firebase go (`{fcm_url}/v1/projects/{project}/messages:send`),
    /// and where the Firebase service account's signed assertion is traded for an access token;
    /// overridable so tests can point at a mock.
    pub fcm_url: String,
    pub google_token_url: String,
    /// The tailscale CLI Settings -> Phone asks about Tailscale, when it isn't in the usual places
    /// (or, in tests, a fake).
    pub tailscale_cli: Option<String>,
    /// Whether to look for a newer release every few hours (`CHAT_UPDATE_CHECK`, on by default;
    /// the desktop app turns it off, it updates itself).
    pub update_check: bool,
    /// Where the latest release is looked up; overridable so tests can point at a mock.
    pub update_url: String,
    /// The directory the root `cedar-update` unit watches (see `update`); without it the page
    /// only shows how to update by hand.
    pub update_dir: Option<std::path::PathBuf>,
    /// The corpus a conversation can be contributed to (`CHAT_CONTRIBUTIONS_URL`, the base URL
    /// of a cedar-contrib ingest; see `contrib`): `DEFAULT_CONTRIBUTIONS_URL` unless another is
    /// named. `off`, and nothing can be sent; the review dialog still exports a bundle to a file.
    pub contributions_url: Option<String>,
    /// Where a person can report, as an issue they file themselves, something Cedar could not do
    /// (`CHAT_FEEDBACK_ISSUES_URL`): the "new issue" address of a repository, which the page
    /// opens with the report filled in. The project's own unless another is named; `off`, and
    /// the link isn't offered. This server sends nothing there itself.
    pub feedback_issues_url: Option<String>,
    /// The Slack app people talk to Cedar through (see `slack`): its app-level token
    /// (`CHAT_SLACK_APP_TOKEN`, `xapp-...`), which opens the Socket Mode connection events come
    /// over, and its bot token (`CHAT_SLACK_BOT_TOKEN`, `xoxb-...`), which answers. Both or neither.
    pub slack: Option<SlackConfig>,
    /// The root of Slack's Web API (`CHAT_SLACK_API_URL`), for an app set in the environment or
    /// in Settings -> Slack; overridable so tests can point at a mock.
    pub slack_api_url: String,
    /// The control listener of the attesting proxy (`pap serve --control`) the model is reached
    /// through (`CHAT_CONFIDENTIAL_PROXY`, such as `http://127.0.0.1:4183`): when set, the page
    /// shows whether the model's answers came from the attested confidential VM, from the
    /// proxy's audit of each answer's receipt (see `api::confidential`). Unset: nothing is shown.
    pub confidential_proxy: Option<String>,
    /// Where pap's own verification of the VM is served (`CHAT_CONFIDENTIAL_STATUS`, `GET
    /// /attestation`), since pap 0.12.2 reports it only in its event log. With it the badge
    /// shows that check, and messages are held back while it fails; without it only the
    /// receipts' audits count.
    pub confidential_status: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SlackConfig {
    pub app_token: String,
    pub bot_token: String,
    /// The root of Slack's Web API (`CHAT_SLACK_API_URL`); overridable so tests can point at a mock.
    pub api_url: String,
}

/// Where Slack's Web API is unless `CHAT_SLACK_API_URL` says.
pub const DEFAULT_SLACK_API_URL: &str = "https://slack.com/api";

/// The corpus a chat contributes to unless `CHAT_CONTRIBUTIONS_URL` names another or is `off`:
/// the project's own cedar-contrib ingest. Nothing goes there until a person turns contributing
/// on in Settings and sends a conversation.
pub const DEFAULT_CONTRIBUTIONS_URL: &str = "https://contrib-api-7fdw4asdra-uw.a.run.app";

/// Where "Report it to the project" opens an issue unless `CHAT_FEEDBACK_ISSUES_URL` names another
/// repository's or is `off`.
pub const DEFAULT_FEEDBACK_ISSUES_URL: &str = "https://github.com/hanneshapke/cedar/issues/new";

/// Who may add, change and remove models in Settings -> Server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelsAccess {
    /// Only with the admin token (`CHAT_ADMIN_TOKEN`), for a server several people use.
    Admins,
    /// Anyone who passes the access token. The default: on a personal setup (the desktop app, a
    /// household's stack) whoever chats also picks the models.
    Users,
}

impl ModelsAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admins => "admins",
            Self::Users => "users",
        }
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let get = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        fn parse<T: FromStr>(name: &str, raw: Option<String>, default: T) -> Result<T>
        where
            T::Err: std::fmt::Display,
        {
            match raw {
                None => Ok(default),
                Some(s) => s.trim().parse().map_err(|e| anyhow!("invalid {name}={s:?}: {e}")),
            }
        }

        let slack_api_url = get("CHAT_SLACK_API_URL")
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .unwrap_or_else(|| DEFAULT_SLACK_API_URL.into());
        let bind_addr: SocketAddr = parse("CHAT_BIND_ADDR", get("CHAT_BIND_ADDR"), "127.0.0.1:3000".parse().unwrap())?;
        let database_url = get("CHAT_DATABASE_URL").unwrap_or_else(|| "sqlite://cedar-chat.db".into());
        let cfg = Config {
            cedar_url: get("CEDAR_URL").unwrap_or_else(|| "http://127.0.0.1:8080".into()),
            cedar_api_key: get("CEDAR_API_KEY").ok_or_else(|| anyhow!("CEDAR_API_KEY must be set"))?,
            bind_addr,
            database_url,
            access_token: get("CHAT_ACCESS_TOKEN").map(|t| t.trim().to_string()),
            admin_token: get("CHAT_ADMIN_TOKEN").map(|t| t.trim().to_string()),
            models_access: match get("CHAT_MODELS_ACCESS").as_deref().map(|v| v.trim().to_ascii_lowercase()).as_deref() {
                None | Some("users") => ModelsAccess::Users,
                Some("admins") => ModelsAccess::Admins,
                Some(other) => bail!("CHAT_MODELS_ACCESS must be admins or users, not {other:?}"),
            },
            public_url: get("CHAT_PUBLIC_URL")
                .map(|u| u.trim().trim_end_matches('/').to_string())
                .unwrap_or_else(|| format!("http://{bind_addr}")),
            history_max_bytes: parse("CHAT_HISTORY_MAX_BYTES", get("CHAT_HISTORY_MAX_BYTES"), 40_000)?,
            private_ttl: std::time::Duration::from_secs(parse("CHAT_PRIVATE_TTL_SECS", get("CHAT_PRIVATE_TTL_SECS"), 86_400)?),
            attention_delay: std::time::Duration::from_secs(parse("CHAT_ATTENTION_DELAY_SECS", get("CHAT_ATTENTION_DELAY_SECS"), 20)?),
            pushover_url: get("CHAT_PUSHOVER_URL").unwrap_or_else(|| crate::channels::PUSHOVER_URL.into()),
            apns_url: get("CHAT_APNS_URL").map(|u| u.trim().trim_end_matches('/').to_string()),
            fcm_url: get("CHAT_FCM_URL")
                .map(|u| u.trim().trim_end_matches('/').to_string())
                .unwrap_or_else(|| crate::channels::FCM_URL.into()),
            google_token_url: get("CHAT_GOOGLE_TOKEN_URL")
                .map(|u| u.trim().to_string())
                .unwrap_or_else(|| crate::channels::GOOGLE_TOKEN_URL.into()),
            tailscale_cli: get("CHAT_TAILSCALE_CLI").map(|p| p.trim().to_string()),
            update_check: match get("CHAT_UPDATE_CHECK").as_deref().map(|v| v.trim().to_ascii_lowercase()).as_deref() {
                None | Some("on" | "true" | "1" | "yes") => true,
                Some("off" | "false" | "0" | "no") => false,
                Some(other) => bail!("CHAT_UPDATE_CHECK must be on or off, not {other:?}"),
            },
            update_url: get("CHAT_UPDATE_URL").map(|u| u.trim().to_string()).unwrap_or_else(|| crate::update::DEFAULT_URL.into()),
            update_dir: get("CHAT_UPDATE_DIR").map(|d| std::path::PathBuf::from(d.trim())),
            contributions_url: match get("CHAT_CONTRIBUTIONS_URL").map(|u| u.trim().trim_end_matches('/').to_string()) {
                None => Some(DEFAULT_CONTRIBUTIONS_URL.into()),
                Some(v) if matches!(v.to_ascii_lowercase().as_str(), "off" | "none" | "no" | "false" | "0") => None,
                Some(v) => Some(v),
            },
            feedback_issues_url: match get("CHAT_FEEDBACK_ISSUES_URL").map(|u| u.trim().to_string()) {
                None => Some(DEFAULT_FEEDBACK_ISSUES_URL.into()),
                Some(v) if matches!(v.to_ascii_lowercase().as_str(), "off" | "none" | "no" | "false" | "0") => None,
                Some(v) => Some(v),
            },
            slack: match (get("CHAT_SLACK_APP_TOKEN"), get("CHAT_SLACK_BOT_TOKEN")) {
                (None, None) => None,
                (Some(app), Some(bot)) => Some(SlackConfig {
                    app_token: app.trim().to_string(),
                    bot_token: bot.trim().to_string(),
                    api_url: slack_api_url.clone(),
                }),
                _ => bail!("set both CHAT_SLACK_APP_TOKEN and CHAT_SLACK_BOT_TOKEN for Slack, or neither"),
            },
            slack_api_url,
            confidential_proxy: get("CHAT_CONFIDENTIAL_PROXY").map(|u| u.trim().trim_end_matches('/').to_string()),
            confidential_status: get("CHAT_CONFIDENTIAL_STATUS").map(|u| u.trim().trim_end_matches('/').to_string()),
        };
        if let Some(u) = &cfg.confidential_proxy {
            if !(u.starts_with("http://") || u.starts_with("https://")) {
                bail!("CHAT_CONFIDENTIAL_PROXY must start with http:// or https://");
            }
        }
        if let Some(u) = &cfg.confidential_status {
            if !(u.starts_with("http://") || u.starts_with("https://")) {
                bail!("CHAT_CONFIDENTIAL_STATUS must start with http:// or https://");
            }
            if cfg.confidential_proxy.is_none() {
                bail!("CHAT_CONFIDENTIAL_STATUS needs CHAT_CONFIDENTIAL_PROXY");
            }
        }
        if let Some(slack) = &cfg.slack {
            if !slack.app_token.starts_with("xapp-") {
                bail!("CHAT_SLACK_APP_TOKEN must be a Slack app-level token (xapp-...)");
            }
            if !slack.bot_token.starts_with("xoxb-") {
                bail!("CHAT_SLACK_BOT_TOKEN must be a Slack bot token (xoxb-...)");
            }
        }
        if !(cfg.slack_api_url.starts_with("http://") || cfg.slack_api_url.starts_with("https://")) {
            bail!("CHAT_SLACK_API_URL must start with http:// or https://");
        }
        if let Some(u) = &cfg.feedback_issues_url {
            // The page opens it as a link, so nothing but a plain https address without a query.
            if !u.starts_with("https://") || u.contains(['?', '#', '"', '<', '>', ' ']) {
                bail!("CHAT_FEEDBACK_ISSUES_URL must be an https:// address without a query, such as https://github.com/owner/repo/issues/new");
            }
        }
        if let Some(u) = &cfg.contributions_url {
            if !(u.starts_with("http://") || u.starts_with("https://")) {
                bail!("CHAT_CONTRIBUTIONS_URL must start with http:// or https://");
            }
        }
        if cfg.history_max_bytes > 60_000 {
            // cedar rejects prompts over 100 KB; leave room for the new message itself.
            bail!("CHAT_HISTORY_MAX_BYTES must be at most 60000");
        }
        if !(cfg.public_url.starts_with("http://") || cfg.public_url.starts_with("https://")) {
            bail!("CHAT_PUBLIC_URL must start with http:// or https://");
        }
        if let Some(u) = &cfg.apns_url {
            if !(u.starts_with("http://") || u.starts_with("https://")) {
                bail!("CHAT_APNS_URL must start with http:// or https://");
            }
        }
        for (name, u) in [("CHAT_FCM_URL", &cfg.fcm_url), ("CHAT_GOOGLE_TOKEN_URL", &cfg.google_token_url), ("CHAT_UPDATE_URL", &cfg.update_url)] {
            if !(u.starts_with("http://") || u.starts_with("https://")) {
                bail!("{name} must start with http:// or https://");
            }
        }
        if cfg.admin_token.is_some() && cfg.admin_token == cfg.access_token {
            bail!("CHAT_ADMIN_TOKEN must differ from CHAT_ACCESS_TOKEN");
        }
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn defaults_and_required() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k")])).unwrap();
        assert_eq!(cfg.cedar_url, "http://127.0.0.1:8080");
        assert!(cfg.access_token.is_none());
        assert!(cfg.admin_token.is_none());
        assert_eq!(cfg.public_url, "http://127.0.0.1:3000");
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_PUBLIC_URL", "https://chat.example/")])).unwrap();
        assert_eq!(cfg.public_url, "https://chat.example");
        assert!(Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_PUBLIC_URL", "chat.example")])).is_err());
        assert!(Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_ACCESS_TOKEN", "t"), ("CHAT_ADMIN_TOKEN", "t")])).is_err());
        assert!(Config::from_lookup(lookup(&[])).is_err());
        assert!(Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_HISTORY_MAX_BYTES", "999999")])).is_err());
        assert!(cfg.apns_url.is_none());
        assert!(cfg.tailscale_cli.is_none());
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_APNS_URL", "http://127.0.0.1:1/apns/")])).unwrap();
        assert_eq!(cfg.apns_url.as_deref(), Some("http://127.0.0.1:1/apns"));
        assert!(Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_APNS_URL", "apns.example")])).is_err());
        assert_eq!(cfg.fcm_url, "https://fcm.googleapis.com");
        assert_eq!(cfg.google_token_url, "https://oauth2.googleapis.com/token");
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_FCM_URL", "http://127.0.0.1:1/fcm/"), ("CHAT_GOOGLE_TOKEN_URL", "http://127.0.0.1:1/token")])).unwrap();
        assert_eq!((cfg.fcm_url.as_str(), cfg.google_token_url.as_str()), ("http://127.0.0.1:1/fcm", "http://127.0.0.1:1/token"));
        assert!(Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_FCM_URL", "fcm.example")])).is_err());
    }

    #[test]
    fn update_settings() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k")])).unwrap();
        assert!(cfg.update_check);
        assert_eq!(cfg.update_url, crate::update::DEFAULT_URL);
        assert!(cfg.update_dir.is_none());
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_UPDATE_CHECK", "OFF"), ("CHAT_UPDATE_DIR", "/var/lib/cedar/update")])).unwrap();
        assert!(!cfg.update_check);
        assert_eq!(cfg.update_dir.as_deref(), Some(std::path::Path::new("/var/lib/cedar/update")));
        assert!(Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_UPDATE_CHECK", "sometimes")])).is_err());
        assert!(Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_UPDATE_URL", "api.github.com")])).is_err());
    }

    #[test]
    fn feedback_issues_url() {
        let cfg = |v: Option<&str>| {
            Config::from_lookup(|k| match k {
                "CEDAR_API_KEY" => Some("k".to_string()),
                "CHAT_FEEDBACK_ISSUES_URL" => v.map(String::from),
                _ => None,
            })
        };
        assert_eq!(cfg(None).unwrap().feedback_issues_url.as_deref(), Some(DEFAULT_FEEDBACK_ISSUES_URL));
        assert!(cfg(Some("off")).unwrap().feedback_issues_url.is_none());
        assert_eq!(cfg(Some("https://git.example/acme/cedar/issues/new")).unwrap().feedback_issues_url.as_deref(), Some("https://git.example/acme/cedar/issues/new"));
        for bad in ["http://git.example/issues/new", "javascript:alert(1)", "https://git.example/issues/new?title=x"] {
            assert!(cfg(Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn contributions_url() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k")])).unwrap();
        assert_eq!(cfg.contributions_url.as_deref(), Some(DEFAULT_CONTRIBUTIONS_URL));
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_CONTRIBUTIONS_URL", "OFF")])).unwrap();
        assert!(cfg.contributions_url.is_none());
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_CONTRIBUTIONS_URL", "http://127.0.0.1:8090/")])).unwrap();
        assert_eq!(cfg.contributions_url.as_deref(), Some("http://127.0.0.1:8090"));
        assert!(Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_CONTRIBUTIONS_URL", "contrib.example")])).is_err());
    }

    #[test]
    fn slack_needs_both_tokens() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k")])).unwrap();
        assert!(cfg.slack.is_none());
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_SLACK_APP_TOKEN", "xapp-1"), ("CHAT_SLACK_BOT_TOKEN", " xoxb-2 ")])).unwrap();
        let slack = cfg.slack.unwrap();
        assert_eq!((slack.app_token.as_str(), slack.bot_token.as_str(), slack.api_url.as_str()), ("xapp-1", "xoxb-2", DEFAULT_SLACK_API_URL));
        assert!(Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_SLACK_APP_TOKEN", "xapp-1")])).is_err());
        assert!(Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_SLACK_APP_TOKEN", "xoxb-1"), ("CHAT_SLACK_BOT_TOKEN", "xoxb-2")])).is_err());
        assert!(Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_SLACK_APP_TOKEN", "xapp-1"), ("CHAT_SLACK_BOT_TOKEN", "xapp-2")])).is_err());
    }

    #[test]
    fn models_access() {
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k")])).unwrap();
        assert_eq!(cfg.models_access, ModelsAccess::Users);
        assert_eq!(cfg.models_access.as_str(), "users");
        let cfg = Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_MODELS_ACCESS", "Admins")])).unwrap();
        assert_eq!(cfg.models_access, ModelsAccess::Admins);
        assert!(Config::from_lookup(lookup(&[("CEDAR_API_KEY", "k"), ("CHAT_MODELS_ACCESS", "everyone")])).is_err());
    }
}
