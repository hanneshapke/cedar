//! GitHub, X and Doubleword in memory, for the tests and for `examples/demo.rs` (the share page
//! against a service that needs no accounts anywhere). The real service never uses these.

use crate::doubleword::{Doubleword, Issue, Issued, Listed, Revoked, LIST_LIMIT};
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

/// Doubleword: the organization's vouchers, in the order they were issued.
#[derive(Default)]
pub struct FakeDoubleword {
    pub vouchers: Mutex<Vec<FakeVoucher>>,
    /// Issuing gets no answer and creates nothing; revoking and listing fail.
    pub down: Mutex<bool>,
    /// Issuing creates the voucher but the answer is lost on the way back.
    pub lose_answers: Mutex<bool>,
    /// Issuing is refused (e.g. the organization's balance is too low).
    pub refusing: Mutex<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FakeVoucher {
    pub id: String,
    pub code: String,
    pub cents: i64,
    pub description: String,
    pub expires_at: i64,
    /// `open`, `redeemed` or `revoked`.
    pub status: &'static str,
}

impl FakeDoubleword {
    /// Someone opens the claim link and claims it. False if the code is not an open voucher.
    pub fn claim(&self, code: &str) -> bool {
        let mut v = self.vouchers.lock().unwrap();
        match v.iter_mut().find(|v| v.code == code && v.status == "open") {
            Some(v) => {
                v.status = "redeemed";
                true
            }
            None => false,
        }
    }

    /// The cents in vouchers with this status.
    pub fn cents(&self, status: &str) -> i64 {
        self.vouchers
            .lock()
            .unwrap()
            .iter()
            .filter(|v| v.status == status)
            .map(|v| v.cents)
            .sum()
    }
}

#[async_trait]
impl Doubleword for FakeDoubleword {
    async fn issue(&self, cents: i64, description: &str, expires_at: i64) -> Issue {
        if *self.down.lock().unwrap() {
            return Issue::Unsure("Doubleword is down".into());
        }
        if *self.refusing.lock().unwrap() {
            return Issue::Refused("Doubleword refused to issue a voucher (402)".into());
        }
        let mut v = self.vouchers.lock().unwrap();
        let n = v.len() + 1;
        let issued = Issued {
            id: format!("vch-{n}"),
            code: format!("CODE{n:04}"),
        };
        v.push(FakeVoucher {
            id: issued.id.clone(),
            code: issued.code.clone(),
            cents,
            description: description.into(),
            expires_at,
            status: "open",
        });
        if *self.lose_answers.lock().unwrap() {
            return Issue::Unsure("the answer was lost".into());
        }
        Issue::Issued(issued)
    }

    async fn revoke(&self, id: &str) -> Result<Revoked> {
        if *self.down.lock().unwrap() {
            bail!("Doubleword is down");
        }
        let mut v = self.vouchers.lock().unwrap();
        Ok(match v.iter_mut().find(|v| v.id == id) {
            None => Revoked::Unknown,
            Some(v) if v.status == "redeemed" => Revoked::Claimed,
            Some(v) => {
                v.status = "revoked";
                Revoked::Refunded
            }
        })
    }

    async fn list_open(&self) -> Result<Vec<Listed>> {
        if *self.down.lock().unwrap() {
            bail!("Doubleword is down");
        }
        Ok(self
            .vouchers
            .lock()
            .unwrap()
            .iter()
            .filter(|v| v.status == "open")
            .take(LIST_LIMIT)
            .map(|v| Listed {
                id: v.id.clone(),
                cents: v.cents,
                expires_at: Some(v.expires_at),
                description: Some(v.description.clone()),
            })
            .collect())
    }
}
