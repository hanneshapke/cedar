//! GitHub, X and Doubleword in memory, for the tests and for `examples/demo.rs` (the share page
//! against a service that needs no accounts anywhere). The real service never uses these.

use crate::doubleword::Doubleword;
use crate::github::{GhUser, GitHub};
use crate::x::{Post, X};
use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Mutex;

/// GitHub: `users` by login, and who has starred (account id → when). Signing in with code
/// `<login>` signs in as that user.
#[derive(Default)]
pub struct FakeGitHub {
    pub users: Mutex<HashMap<String, GhUser>>,
    pub stars: Mutex<HashMap<i64, i64>>,
    /// Makes the stargazer listing fail, as an outage would.
    pub listing_down: Mutex<bool>,
    /// With an address here, "GitHub" sends the visitor straight back to it, signed in as `demo`.
    pub callback: Mutex<String>,
}

impl FakeGitHub {
    pub fn add(&self, id: i64, login: &str, created_at: i64) -> GhUser {
        let u = GhUser {
            id,
            login: login.into(),
            created_at,
            followers: 3,
            public_repos: 2,
            is_user: true,
        };
        self.users
            .lock()
            .unwrap()
            .insert(login.to_lowercase(), u.clone());
        u
    }
}

#[async_trait]
impl GitHub for FakeGitHub {
    fn authorize_url(&self, state: &str) -> String {
        let callback = self.callback.lock().unwrap();
        if callback.is_empty() {
            format!("https://github.example/authorize?state={state}")
        } else {
            format!("{callback}?code=demo&state={state}")
        }
    }

    async fn exchange(&self, code: &str) -> Result<GhUser> {
        self.users
            .lock()
            .unwrap()
            .get(&code.to_lowercase())
            .cloned()
            .ok_or_else(|| anyhow!("bad code"))
    }

    async fn user(&self, login: &str) -> Result<Option<GhUser>> {
        Ok(self
            .users
            .lock()
            .unwrap()
            .get(&login.to_lowercase())
            .cloned())
    }

    async fn recent_star(&self, login: &str) -> Result<Option<i64>> {
        let id = self
            .users
            .lock()
            .unwrap()
            .get(&login.to_lowercase())
            .map(|u| u.id);
        Ok(id.and_then(|id| self.stars.lock().unwrap().get(&id).copied()))
    }

    async fn stargazers(&self) -> Result<HashMap<i64, i64>> {
        if *self.listing_down.lock().unwrap() {
            bail!("GitHub is down");
        }
        Ok(self.stars.lock().unwrap().clone())
    }
}

/// X: posts by id.
#[derive(Default)]
pub struct FakeX {
    pub posts: Mutex<HashMap<String, Post>>,
}

#[async_trait]
impl X for FakeX {
    async fn post(&self, _handle: &str, id: &str) -> Post {
        self.posts
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .unwrap_or(Post::Gone)
    }
}

/// Doubleword: balances in cents by user id, the keys that exist, and every grant's source id.
#[derive(Default)]
pub struct FakeDoubleword {
    pub balances: Mutex<HashMap<String, i64>>,
    pub keys: Mutex<HashMap<String, String>>,
    pub sources: Mutex<Vec<String>>,
    pub deleted_users: Mutex<Vec<String>>,
    pub down: Mutex<bool>,
}

#[async_trait]
impl Doubleword for FakeDoubleword {
    async fn ensure_user(&self, github_id: i64, _login: &str) -> Result<String> {
        if *self.down.lock().unwrap() {
            bail!("Doubleword is down");
        }
        let id = format!("dw-{github_id}");
        self.balances.lock().unwrap().entry(id.clone()).or_insert(0);
        Ok(id)
    }

    async fn create_key(&self, user_id: &str) -> Result<(String, String)> {
        let key_id = format!("key-{user_id}");
        self.keys
            .lock()
            .unwrap()
            .insert(key_id.clone(), user_id.to_string());
        Ok((key_id, format!("sk-demo-{user_id}")))
    }

    async fn grant(&self, user_id: &str, cents: i64, source_id: &str) -> Result<()> {
        if *self.down.lock().unwrap() {
            bail!("Doubleword is down");
        }
        let mut sources = self.sources.lock().unwrap();
        if !sources.iter().any(|s| s == source_id) {
            sources.push(source_id.to_string());
            *self
                .balances
                .lock()
                .unwrap()
                .entry(user_id.to_string())
                .or_insert(0) += cents;
        }
        Ok(())
    }

    async fn delete_key(&self, _user_id: &str, key_id: &str) -> Result<()> {
        self.keys.lock().unwrap().remove(key_id);
        Ok(())
    }

    async fn reclaim(&self, user_id: &str, max_cents: i64, _source_id: &str) -> Result<i64> {
        let mut balances = self.balances.lock().unwrap();
        let b = balances.entry(user_id.to_string()).or_insert(0);
        let taken = (*b).min(max_cents).max(0);
        *b -= taken;
        Ok(taken)
    }

    async fn delete_user(&self, user_id: &str) -> Result<()> {
        if *self.down.lock().unwrap() {
            bail!("Doubleword is down");
        }
        self.deleted_users.lock().unwrap().push(user_id.to_string());
        Ok(())
    }
}
