//! Service configuration, from the environment.

use anyhow::{anyhow, bail, Result};
use std::net::SocketAddr;

#[derive(Debug, Clone)]
pub struct Config {
    /// `SHARE_BIND_ADDR`; Cloud Run's `PORT` is honoured when set.
    pub bind_addr: SocketAddr,
    /// `SHARE_DB`: the SQLite file. Everything the program knows is in it, so it has to be on a
    /// disk that outlives the process, and only one instance may run.
    pub db_path: String,
    /// `SHARE_SECRET`: signs sign-in states, encrypts the stored voucher codes and keys the
    /// fingerprints of deleted accounts. At least 32 characters. Never change it once people
    /// have joined: stored codes stop decrypting and fingerprints stop matching.
    pub secret: Vec<u8>,
    /// `SHARE_SITE_URL`: where the share page is, e.g. `https://hanneshapke.github.io/cedar/share.html`.
    /// Sign-in returns there, a post has to link there, and its origin is the only one the
    /// browser may call this service from.
    pub site_url: String,
    /// `SHARE_PUBLIC_URL`: this service's own address as browsers reach it (for the sign-in
    /// callback registered with the GitHub OAuth app).
    pub public_url: String,
    /// `SHARE_REPO`: `owner/name` of the repository to star.
    pub repo: String,
    /// `SHARE_GITHUB_CLIENT_ID`, `SHARE_GITHUB_CLIENT_SECRET`: the GitHub OAuth app people sign in
    /// with. It asks for no scopes: all it learns is who signed in.
    pub github_client_id: String,
    pub github_client_secret: String,
    /// `SHARE_DOUBLEWORD_URL`: the management API (`…/admin/api/v1`).
    pub doubleword_url: String,
    /// `SHARE_DOUBLEWORD_KEY`: a platform key made while the organization that pays was
    /// selected at Doubleword. It issues and revokes credit vouchers on that organization.
    pub doubleword_key: String,
    /// `SHARE_VOUCHER_DESCRIPTION`: the message Doubleword shows on a voucher's claim page.
    /// The service adds a reference (`[cedar-share <n>]`) that it uses to find its own vouchers.
    pub voucher_description: String,
    /// `SHARE_REWARD_CENTS`: what a star or a post is worth, and what each friend is worth.
    /// Friends are paid in steps, see `friend_milestones`.
    pub reward_cents: i64,
    /// `SHARE_MAX_FRIENDS`: how many friends one person can be credited for.
    pub max_friends: i64,
    /// `SHARE_FRIEND_MILESTONES`: an inviter is paid for friends in steps, not one by one: with
    /// `3,5`, nothing for the first two friends, three credits when the third counts, two more
    /// when the fifth does. Ascending, the last one `SHARE_MAX_FRIENDS`. `1,2,3,4,5` pays each
    /// friend as they come.
    pub friend_milestones: Vec<i64>,
    /// `SHARE_CLAIM_DAYS`: how long a voucher can be claimed. After that the service revokes
    /// it and its amount goes back into the budget (Doubleword does not refund an expired
    /// voucher by itself).
    pub claim_days: i64,
    /// `SHARE_MODEL_NAME`, `SHARE_MODEL_CENTS_PER_MTOK`: the model the page counts tokens in, and
    /// its price per million input tokens in cents. The page says "up to N million tokens",
    /// which is the credit divided by this price.
    pub model_name: String,
    pub model_cents_per_mtok: i64,
    /// `SHARE_BUDGET_CENTS`: the most this program ever hands out. Once promised credits reach
    /// it, nothing more is earned. Revoked vouchers go back into it. (Doubleword also caps an
    /// organization's unclaimed vouchers at $10,000.)
    pub budget_cents: i64,
    /// `SHARE_MIN_ACCOUNT_AGE_DAYS`: a GitHub account younger than this earns nothing (and earns
    /// nobody a friend credit). The main defence against accounts made for the dollar.
    pub min_account_age_days: i64,
    /// `SHARE_MIN_ACTIVITY`: public repositories plus followers a GitHub account needs.
    pub min_activity: i64,
    /// `SHARE_OWN_HOLD_HOURS`: how long a star or post has to stay up before its own credit is paid.
    pub own_hold_hours: i64,
    /// `SHARE_FRIEND_HOLD_HOURS`: how long a friend's star or post has to stay up before the
    /// person who invited them is paid.
    pub friend_hold_hours: i64,
    /// `SHARE_GRACE_HOURS`: how long a star or post may be missing before the account is
    /// revoked and its unclaimed vouchers with it.
    pub grace_hours: i64,
    /// `SHARE_SWEEP_MINUTES`: how often every star and post is checked again. 0 turns the
    /// built-in loop off (run `cedar-share sweep` from a scheduler instead).
    pub sweep_minutes: u64,
    /// `SHARE_IP_PER_MINUTE`: requests per client address per minute.
    pub ip_per_minute: u32,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let get = |k: &str| {
            get(k)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let need = |k: &str| get(k).ok_or_else(|| anyhow!("{k} must be set"));
        let num = |k: &str, default: i64| -> Result<i64> {
            match get(k) {
                None => Ok(default),
                Some(s) => s
                    .parse::<i64>()
                    .ok()
                    .filter(|n| *n >= 0)
                    .ok_or_else(|| anyhow!("invalid {k}={s:?}")),
            }
        };
        let bind_addr: SocketAddr = match (get("SHARE_BIND_ADDR"), get("PORT")) {
            (Some(a), _) => a
                .parse()
                .map_err(|e| anyhow!("invalid SHARE_BIND_ADDR: {e}"))?,
            (None, Some(p)) => format!("0.0.0.0:{p}")
                .parse()
                .map_err(|e| anyhow!("invalid PORT: {e}"))?,
            (None, None) => "127.0.0.1:8091".parse().unwrap(),
        };
        let secret = need("SHARE_SECRET")?;
        if secret.len() < 32 {
            bail!("SHARE_SECRET must be at least 32 characters");
        }
        let site_url = need("SHARE_SITE_URL")?;
        let public_url = need("SHARE_PUBLIC_URL")?.trim_end_matches('/').to_string();
        for (name, url) in [
            ("SHARE_SITE_URL", &site_url),
            ("SHARE_PUBLIC_URL", &public_url),
        ] {
            if !(url.starts_with("https://")
                || url.starts_with("http://localhost")
                || url.starts_with("http://127.0.0.1"))
            {
                bail!("{name} must be an https:// address (http:// only for localhost)");
            }
        }
        let repo = get("SHARE_REPO").unwrap_or_else(|| "hanneshapke/cedar".into());
        if repo.split('/').count() != 2 {
            bail!("SHARE_REPO must be owner/name");
        }
        let max_friends = num("SHARE_MAX_FRIENDS", 5)?;
        let friend_milestones: Vec<i64> = match get("SHARE_FRIEND_MILESTONES") {
            None => [3, max_friends]
                .into_iter()
                .filter(|m| *m <= max_friends)
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect(),
            Some(s) => s
                .split(',')
                .map(|m| {
                    m.trim()
                        .parse::<i64>()
                        .map_err(|_| anyhow!("invalid SHARE_FRIEND_MILESTONES={s:?}"))
                })
                .collect::<Result<_>>()?,
        };
        if friend_milestones.is_empty()
            || friend_milestones[0] < 1
            || friend_milestones.windows(2).any(|w| w[0] >= w[1])
            || friend_milestones.last() != Some(&max_friends)
        {
            bail!(
                "SHARE_FRIEND_MILESTONES must ascend and end at SHARE_MAX_FRIENDS ({max_friends})"
            );
        }
        let reward_cents = num("SHARE_REWARD_CENTS", 100)?;
        // The most one voucher can carry: a person's own reward and every friend at once.
        // Doubleword takes 0.01 to 100.00 per voucher.
        if reward_cents == 0 || reward_cents * (max_friends + 1) > 10_000 {
            bail!("SHARE_REWARD_CENTS × (SHARE_MAX_FRIENDS + 1) must be between 1 and 10000: one voucher carries at most $100");
        }
        let claim_days = num("SHARE_CLAIM_DAYS", 30)?;
        if claim_days == 0 {
            bail!("SHARE_CLAIM_DAYS must be at least 1");
        }
        let model_cents_per_mtok = num("SHARE_MODEL_CENTS_PER_MTOK", 12)?;
        if model_cents_per_mtok == 0 {
            bail!("SHARE_MODEL_CENTS_PER_MTOK must be more than 0");
        }
        Ok(Config {
            bind_addr,
            db_path: get("SHARE_DB").unwrap_or_else(|| "cedar-share.db".into()),
            secret: secret.into_bytes(),
            site_url,
            public_url,
            repo,
            github_client_id: need("SHARE_GITHUB_CLIENT_ID")?,
            github_client_secret: need("SHARE_GITHUB_CLIENT_SECRET")?,
            doubleword_url: get("SHARE_DOUBLEWORD_URL")
                .unwrap_or_else(|| "https://app.doubleword.ai/admin/api/v1".into())
                .trim_end_matches('/')
                .to_string(),
            doubleword_key: need("SHARE_DOUBLEWORD_KEY")?,
            voucher_description: get("SHARE_VOUCHER_DESCRIPTION")
                .unwrap_or_else(|| "Thanks for sharing Cedar!".into()),
            reward_cents,
            max_friends,
            friend_milestones,
            claim_days,
            model_name: get("SHARE_MODEL_NAME").unwrap_or_else(|| "Gemma 4 31B".into()),
            model_cents_per_mtok,
            budget_cents: num("SHARE_BUDGET_CENTS", 50_000)?,
            min_account_age_days: num("SHARE_MIN_ACCOUNT_AGE_DAYS", 30)?,
            min_activity: num("SHARE_MIN_ACTIVITY", 1)?,
            own_hold_hours: num("SHARE_OWN_HOLD_HOURS", 0)?,
            friend_hold_hours: num("SHARE_FRIEND_HOLD_HOURS", 72)?,
            grace_hours: num("SHARE_GRACE_HOURS", 24)?,
            sweep_minutes: num("SHARE_SWEEP_MINUTES", 360)? as u64,
            ip_per_minute: num("SHARE_IP_PER_MINUTE", 60)? as u32,
        })
    }

    /// The origin browsers call from (`https://host[:port]` of the share page).
    pub fn site_origin(&self) -> String {
        let (scheme, rest) = self
            .site_url
            .split_once("://")
            .unwrap_or(("https", &self.site_url));
        format!("{scheme}://{}", rest.split('/').next().unwrap_or(rest))
    }

    /// The share page's address without scheme, query or fragment: what a post's link has to start with.
    pub fn site_link(&self) -> String {
        let rest = self
            .site_url
            .split_once("://")
            .map(|p| p.1)
            .unwrap_or(&self.site_url);
        rest.split(['?', '#'])
            .next()
            .unwrap_or(rest)
            .trim_end_matches('/')
            .to_lowercase()
    }
}

#[cfg(test)]
pub fn test_config() -> Config {
    let pairs = [
        ("SHARE_SECRET", "0123456789abcdef0123456789abcdef"),
        ("SHARE_SITE_URL", "https://example.org/cedar/share.html"),
        ("SHARE_PUBLIC_URL", "https://share.example.org/"),
        ("SHARE_GITHUB_CLIENT_ID", "id"),
        ("SHARE_GITHUB_CLIENT_SECRET", "secret"),
        ("SHARE_DOUBLEWORD_KEY", "platform"),
    ];
    Config::from_lookup(|k| pairs.iter().find(|p| p.0 == k).map(|p| p.1.to_string())).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_derived_addresses() {
        let c = test_config();
        assert_eq!(c.site_origin(), "https://example.org");
        assert_eq!(c.site_link(), "example.org/cedar/share.html");
        assert_eq!(c.public_url, "https://share.example.org");
        assert_eq!(
            (c.reward_cents, c.max_friends, c.friend_hold_hours),
            (100, 5, 72)
        );
        assert_eq!(
            (
                c.friend_milestones.clone(),
                c.claim_days,
                c.model_cents_per_mtok
            ),
            (vec![3, 5], 30, 12)
        );
        assert!(Config::from_lookup(|_| None).is_err());
    }
}
