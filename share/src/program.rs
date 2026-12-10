//! The rules of the share program, and the SQLite file they are kept in.
//!
//! - An **account** is a GitHub account that signed in. It *qualifies* once, with a star on the
//!   repository or a post on X that links to the share page with its code, if it is eligible
//!   (old and used enough, see `Config`). Qualifying earns one credit.
//! - An account names up to `max_friends` GitHub accounts that have not joined yet (or they join
//!   through its link). When such a friend qualifies, the account earns one credit, paid after
//!   the friend's star or post has stayed up for the hold. A friend counts for one person only,
//!   and a friend named by handle has to star or post *after* being named, so naming people who
//!   have starred already earns nothing.
//! - Friends pay in steps (`friend_milestones`, by default 3 and 5): nothing for the first two,
//!   three credits at once when the third has stood for the hold, two more with the fifth.
//! - Credit reaches people as **vouchers** at Doubleword: each payment (an own reward, or the
//!   friends' credits a milestone releases) is one voucher, a single-use claim link that puts
//!   the credit into the claimer's own Doubleword account. Its amount leaves the paying
//!   organization's balance when it is issued.
//! - A voucher nobody claims within `claim_days` is revoked and its amount goes back into the
//!   budget. A claimed voucher cannot be taken back.
//! - Every credit is a row in `credits`, unique per (account, kind, friend): nothing can be
//!   earned twice. The sum of all credits never passes the budget.
//! - The sweep re-checks every star and post. One that is missing for longer than the grace
//!   period is `gone`; an account with nothing left standing is **revoked**: its unclaimed
//!   vouchers are revoked (their amounts come back), and unpaid credits it would have earned
//!   others are cancelled. What was claimed stays claimed. Revoked is final.
//! - Anyone can **delete** their account. Its unclaimed vouchers are revoked and every row
//!   about it is deleted. What stays is in `departed`: a keyed fingerprint of the GitHub
//!   account and of the X name, so neither can be used to earn again, and what the account had
//!   claimed, so the budget still counts it.
//! - Issuing is the one call whose answer can be lost after Doubleword has acted. A voucher is
//!   recorded as `issuing` before it is asked for; if no clear answer comes, the sweep looks
//!   for it in Doubleword's list (by its amount, its claim deadline, which is unique, and the
//!   `[cedar-share <n>]` reference in its description), revokes it if it exists, and issues
//!   again. Nothing is issued twice for the same credits.
//!
//! All changes run under one lock, and the service runs as one instance.

use crate::config::Config;
use crate::doubleword::{Doubleword, Issue, Revoked, LIST_LIMIT};
use crate::github::{GhUser, GitHub};
use crate::x::{self, Post, X};
use anyhow::{anyhow, Result};
use chacha20poly1305::aead::{Aead, AeadCore, KeyInit, OsRng};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Row, SqlitePool};
use std::str::FromStr;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS accounts (
  id INTEGER PRIMARY KEY,
  login TEXT NOT NULL,
  code TEXT NOT NULL UNIQUE,
  gh_created_at INTEGER NOT NULL,
  eligible INTEGER NOT NULL,
  joined_at INTEGER NOT NULL,
  status TEXT NOT NULL DEFAULT 'active',
  star_state TEXT NOT NULL DEFAULT 'none',
  star_at INTEGER,
  star_missing_since INTEGER,
  post_state TEXT NOT NULL DEFAULT 'none',
  post_id TEXT UNIQUE,
  x_handle TEXT UNIQUE,
  post_at INTEGER,
  post_missing_since INTEGER,
  qualified_at INTEGER,
  nominations_made INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS sessions (
  token_hash TEXT PRIMARY KEY,
  account_id INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS nominations (
  nominee_id INTEGER PRIMARY KEY,
  nominee_login TEXT NOT NULL,
  nominator_id INTEGER NOT NULL,
  via TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS credits (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id INTEGER NOT NULL,
  kind TEXT NOT NULL,
  source_id INTEGER NOT NULL,
  cents INTEGER NOT NULL,
  status TEXT NOT NULL,
  available_at INTEGER NOT NULL,
  paid_at INTEGER,
  voucher_id INTEGER,
  UNIQUE (account_id, kind, source_id)
);
-- state: issuing (asked for, no clear answer yet), open (issued, not claimed), claimed,
-- refunded (revoked: the amount came back), void (never issued, or found and revoked after a
-- lost answer; its credits were released to be paid again).
CREATE TABLE IF NOT EXISTS vouchers (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id INTEGER NOT NULL,
  cents INTEGER NOT NULL,
  state TEXT NOT NULL,
  dw_id TEXT UNIQUE,
  code_enc BLOB,
  issued_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL UNIQUE,
  settled_at INTEGER
);
CREATE TABLE IF NOT EXISTS stargazers (
  id INTEGER PRIMARY KEY,
  starred_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS departed (
  fingerprint TEXT PRIMARY KEY,
  left_at INTEGER NOT NULL,
  kept_cents INTEGER NOT NULL DEFAULT 0
);
"#;

/// Why a request was refused, as the code the page translates.
#[derive(Debug, PartialEq)]
pub struct Refused(pub &'static str);

pub type Outcome<T> = Result<std::result::Result<T, Refused>>;

fn refuse<T>(code: &'static str) -> Outcome<T> {
    Ok(Err(Refused(code)))
}

/// How many friends an account may name over its lifetime, removals included.
const NOMINATIONS_EVER: i64 = 20;
const SESSION_DAYS: i64 = 30;
const HOUR: i64 = 3600;

pub struct Program {
    pub cfg: Config,
    pub db: SqlitePool,
    github: Arc<dyn GitHub>,
    x: Arc<dyn X>,
    dw: Arc<dyn Doubleword>,
    lock: tokio::sync::Mutex<()>,
    /// Seconds added to the clock (tests move time with it).
    pub clock_shift: AtomicI64,
}

fn sha(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

fn random_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// A referral code: 10 characters that survive being read aloud.
fn new_code() -> String {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    uuid::Uuid::new_v4()
        .as_bytes()
        .iter()
        .take(10)
        .map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char)
        .collect()
}

pub fn valid_code(s: &str) -> bool {
    s.len() == 10
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

impl Program {
    pub async fn open(
        cfg: Config,
        github: Arc<dyn GitHub>,
        x: Arc<dyn X>,
        dw: Arc<dyn Doubleword>,
    ) -> Result<Self> {
        let memory = cfg.db_path == ":memory:";
        let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}", cfg.db_path))?
            .create_if_missing(true)
            .busy_timeout(std::time::Duration::from_secs(10));
        // One connection for an in-memory database (each connection would get its own).
        let db = SqlitePoolOptions::new()
            .max_connections(if memory { 1 } else { 4 })
            .connect_with(opts)
            .await?;
        sqlx::raw_sql(SCHEMA).execute(&db).await?;
        Ok(Program {
            cfg,
            db,
            github,
            x,
            dw,
            lock: tokio::sync::Mutex::new(()),
            clock_shift: AtomicI64::new(0),
        })
    }

    pub fn now(&self) -> i64 {
        chrono::Utc::now().timestamp() + self.clock_shift.load(Ordering::Relaxed)
    }

    pub fn authorize_url(&self, state: &str) -> String {
        self.github.authorize_url(state)
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        let mut h = Sha256::new();
        h.update(b"cedar-share key encryption\0");
        h.update(&self.cfg.secret);
        XChaCha20Poly1305::new(&h.finalize())
    }

    fn seal(&self, plain: &str) -> Result<Vec<u8>> {
        let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
        let mut out = nonce.to_vec();
        out.extend(
            self.cipher()
                .encrypt(&nonce, plain.as_bytes())
                .map_err(|_| anyhow!("encrypting a key failed"))?,
        );
        Ok(out)
    }

    fn unseal(&self, sealed: &[u8]) -> Result<String> {
        if sealed.len() < 24 {
            return Err(anyhow!("stored key is too short"));
        }
        let (nonce, body) = sealed.split_at(24);
        let plain = self
            .cipher()
            .decrypt(XNonce::from_slice(nonce), body)
            .map_err(|_| anyhow!("stored key does not decrypt (was SHARE_SECRET changed?)"))?;
        Ok(String::from_utf8(plain)?)
    }

    /// A keyed one-way fingerprint, kept after an account is deleted: `kind` is `github` (the
    /// account number) or `x` (the name, lower case).
    fn fingerprint(&self, kind: &str, value: &str) -> String {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(&self.cfg.secret).expect("any key length");
        mac.update(b"cedar-share departed\0");
        mac.update(kind.as_bytes());
        mac.update(b"\0");
        mac.update(value.as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }

    async fn departed(&self, kind: &str, value: &str) -> Result<bool> {
        Ok(sqlx::query("SELECT 1 FROM departed WHERE fingerprint = ?")
            .bind(self.fingerprint(kind, value))
            .fetch_optional(&self.db)
            .await?
            .is_some())
    }

    fn eligible(&self, u: &GhUser) -> bool {
        u.is_user
            && self.now() - u.created_at >= self.cfg.min_account_age_days * 86_400
            && u.followers + u.public_repos >= self.cfg.min_activity
    }

    // ----- signing in -----

    /// Finish a sign-in: exchange GitHub's code, create or refresh the account, and open a session.
    pub async fn sign_in(&self, code: &str, ref_code: Option<&str>) -> Outcome<String> {
        let user = self.github.exchange(code).await?;
        self.sign_in_as(&user, ref_code).await
    }

    /// Refused (`left`) for an account that was deleted: it cannot join again.
    pub async fn sign_in_as(&self, user: &GhUser, ref_code: Option<&str>) -> Outcome<String> {
        let now = self.now();
        let eligible = self.eligible(user);
        {
            let _g = self.lock.lock().await;
            let known = sqlx::query("SELECT id FROM accounts WHERE id = ?")
                .bind(user.id)
                .fetch_optional(&self.db)
                .await?
                .is_some();
            if !known && self.departed("github", &user.id.to_string()).await? {
                return refuse("left");
            }
            if known {
                // An account only ever becomes eligible (it ages); it never stops being so.
                sqlx::query(
                    "UPDATE accounts SET login = ?, eligible = MAX(eligible, ?) WHERE id = ?",
                )
                .bind(&user.login)
                .bind(eligible)
                .bind(user.id)
                .execute(&self.db)
                .await?;
            } else {
                sqlx::query("INSERT INTO accounts (id, login, code, gh_created_at, eligible, joined_at) VALUES (?, ?, ?, ?, ?, ?)")
                    .bind(user.id)
                    .bind(&user.login)
                    .bind(new_code())
                    .bind(user.created_at)
                    .bind(eligible)
                    .bind(now)
                    .execute(&self.db)
                    .await?;
                if let Some(r) = ref_code.filter(|r| valid_code(r)) {
                    self.joined_through_link(user, r, now).await?;
                }
            }
        }
        // Someone who has starred already is recognised right away.
        if let Err(e) = self.check_star(user.id).await {
            tracing::warn!("star check at sign-in failed: {e:#}");
        }
        let token = random_token();
        sqlx::query("INSERT INTO sessions (token_hash, account_id, expires_at) VALUES (?, ?, ?)")
            .bind(sha(&token))
            .bind(user.id)
            .bind(now + SESSION_DAYS * 86_400)
            .execute(&self.db)
            .await?;
        sqlx::query("DELETE FROM sessions WHERE expires_at < ?")
            .bind(now)
            .execute(&self.db)
            .await?;
        Ok(Ok(token))
    }

    /// A new account arrived with someone's code: it becomes that person's friend, if they have
    /// room and nobody else named it first.
    async fn joined_through_link(&self, user: &GhUser, code: &str, now: i64) -> Result<()> {
        let Some(row) =
            sqlx::query("SELECT id FROM accounts WHERE code = ? AND status = 'active' AND id != ?")
                .bind(code)
                .bind(user.id)
                .fetch_optional(&self.db)
                .await?
        else {
            return Ok(());
        };
        let referrer: i64 = row.get(0);
        if let Some(n) = sqlx::query("SELECT nominator_id FROM nominations WHERE nominee_id = ?")
            .bind(user.id)
            .fetch_optional(&self.db)
            .await?
        {
            if n.get::<i64, _>(0) == referrer {
                sqlx::query("UPDATE nominations SET via = 'link' WHERE nominee_id = ?")
                    .bind(user.id)
                    .execute(&self.db)
                    .await?;
            }
            return Ok(());
        }
        let used: i64 = sqlx::query("SELECT COUNT(*) FROM nominations WHERE nominator_id = ?")
            .bind(referrer)
            .fetch_one(&self.db)
            .await?
            .get(0);
        if used < self.cfg.max_friends {
            sqlx::query("INSERT INTO nominations (nominee_id, nominee_login, nominator_id, via, created_at) VALUES (?, ?, ?, 'link', ?)").bind(user.id).bind(&user.login).bind(referrer).bind(now).execute(&self.db).await?;
        }
        Ok(())
    }

    pub async fn session(&self, token: &str) -> Result<Option<i64>> {
        let row =
            sqlx::query("SELECT account_id FROM sessions WHERE token_hash = ? AND expires_at > ?")
                .bind(sha(token))
                .bind(self.now())
                .fetch_optional(&self.db)
                .await?;
        Ok(row.map(|r| r.get(0)))
    }

    pub async fn sign_out(&self, token: &str) -> Result<()> {
        sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(sha(token))
            .execute(&self.db)
            .await?;
        Ok(())
    }

    // ----- a star, a post -----

    /// Look for the account's star now. Returns whether it is there.
    pub async fn check_star(&self, id: i64) -> Result<bool> {
        let login: String = sqlx::query("SELECT login FROM accounts WHERE id = ?")
            .bind(id)
            .fetch_one(&self.db)
            .await?
            .get(0);
        let mut at = self.github.recent_star(&login).await?;
        if at.is_none() {
            // Starred long ago: the last sweep's list knows.
            at = sqlx::query("SELECT starred_at FROM stargazers WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.db)
                .await?
                .map(|r| r.get(0));
        }
        let Some(at) = at else { return Ok(false) };
        let _g = self.lock.lock().await;
        sqlx::query("UPDATE accounts SET star_state = 'ok', star_at = ?, star_missing_since = NULL WHERE id = ? AND status = 'active' AND star_state != 'gone'").bind(at).bind(id).execute(&self.db).await?;
        self.try_qualify(id).await?;
        Ok(true)
    }

    /// Take a post's address as this account's post, if it is theirs to claim.
    pub async fn submit_post(&self, id: i64, url: &str) -> Outcome<()> {
        let Some((handle, post_id)) = x::parse_post_url(url) else {
            return refuse("post_url");
        };
        let row = sqlx::query("SELECT code, status, post_state FROM accounts WHERE id = ?")
            .bind(id)
            .fetch_one(&self.db)
            .await?;
        let (code, status, state): (String, String, String) = (row.get(0), row.get(1), row.get(2));
        if status != "active" {
            return refuse("revoked");
        }
        if state == "ok" || state == "missing" {
            return refuse("post_already");
        }
        let (handle, links) = match self.x.post(&handle, &post_id).await {
            Post::Found { handle, links } => (handle.to_lowercase(), links),
            Post::Gone => return refuse("post_not_found"),
            Post::Unknown => return refuse("post_unavailable"),
        };
        if !links
            .iter()
            .any(|l| x::links_to(l, &self.cfg.site_link(), &code))
        {
            return refuse("post_no_link");
        }
        let _g = self.lock.lock().await;
        let taken =
            sqlx::query("SELECT 1 FROM accounts WHERE id != ? AND (post_id = ? OR x_handle = ?)")
                .bind(id)
                .bind(&post_id)
                .bind(&handle)
                .fetch_optional(&self.db)
                .await?;
        if taken.is_some() || self.departed("x", &handle).await? {
            return refuse("post_taken");
        }
        // A post that was deleted once cannot be swapped for the same one again.
        let same: Option<String> = sqlx::query("SELECT post_id FROM accounts WHERE id = ?")
            .bind(id)
            .fetch_one(&self.db)
            .await?
            .get(0);
        if same.as_deref() == Some(post_id.as_str()) {
            return refuse("post_already");
        }
        sqlx::query("UPDATE accounts SET post_state = 'ok', post_id = ?, x_handle = ?, post_at = ?, post_missing_since = NULL WHERE id = ?")
            .bind(&post_id)
            .bind(&handle)
            .bind(x::posted_at(&post_id))
            .bind(id)
            .execute(&self.db)
            .await?;
        self.try_qualify(id).await?;
        Ok(Ok(()))
    }

    /// What the program has given or still owes: every credit paid or pending, less what came
    /// back from revoked vouchers, plus what deleted accounts had claimed. This is what the
    /// budget limits.
    async fn promised(&self) -> Result<i64> {
        let credits: i64 = sqlx::query(
            "SELECT COALESCE(SUM(cents), 0) FROM credits WHERE status IN ('pending', 'paid')",
        )
        .fetch_one(&self.db)
        .await?
        .get(0);
        let back: i64 =
            sqlx::query("SELECT COALESCE(SUM(cents), 0) FROM vouchers WHERE state = 'refunded'")
                .fetch_one(&self.db)
                .await?
                .get(0);
        let departed: i64 = sqlx::query("SELECT COALESCE(SUM(kept_cents), 0) FROM departed")
            .fetch_one(&self.db)
            .await?
            .get(0);
        Ok(credits - back + departed)
    }

    /// The first time an eligible account has a star or a post standing: its own credit, and the
    /// credit of whoever invited it. Called with the lock held.
    async fn try_qualify(&self, id: i64) -> Result<()> {
        let now = self.now();
        let done = sqlx::query(
            "UPDATE accounts SET qualified_at = ? WHERE id = ? AND qualified_at IS NULL AND eligible = 1 AND status = 'active' AND (star_state = 'ok' OR post_state = 'ok')",
        )
        .bind(now)
        .bind(id)
        .execute(&self.db)
        .await?;
        if done.rows_affected() == 1 {
            let reward = self.cfg.reward_cents;
            if self.promised().await? + reward <= self.cfg.budget_cents {
                sqlx::query("INSERT OR IGNORE INTO credits (account_id, kind, source_id, cents, status, available_at) VALUES (?, 'own', 0, ?, 'pending', ?)")
                    .bind(id)
                    .bind(reward)
                    .bind(now + self.cfg.own_hold_hours * HOUR)
                    .execute(&self.db)
                    .await?;
            }
            self.credit_inviter(id, now).await?;
        }
        self.pay_due().await
    }

    async fn credit_inviter(&self, friend: i64, now: i64) -> Result<()> {
        let Some(n) = sqlx::query(
            "SELECT nominator_id, via, created_at FROM nominations WHERE nominee_id = ?",
        )
        .bind(friend)
        .fetch_optional(&self.db)
        .await?
        else {
            return Ok(());
        };
        let (inviter, via, named_at): (i64, String, i64) = (n.get(0), n.get(1), n.get(2));
        let f = sqlx::query(
            "SELECT star_state, star_at, post_state, post_at FROM accounts WHERE id = ?",
        )
        .bind(friend)
        .fetch_one(&self.db)
        .await?;
        let after = |state: String, at: Option<i64>| state == "ok" && at.unwrap_or(0) >= named_at;
        // Named by handle: only a star or post made after being named counts.
        if via != "link" && !after(f.get(0), f.get(1)) && !after(f.get(2), f.get(3)) {
            return Ok(());
        }
        let ok = sqlx::query(
            "SELECT 1 FROM accounts WHERE id = ? AND status = 'active' AND eligible = 1",
        )
        .bind(inviter)
        .fetch_optional(&self.db)
        .await?
        .is_some();
        let have: i64 = sqlx::query("SELECT COUNT(*) FROM credits WHERE account_id = ? AND kind = 'friend' AND status != 'cancelled'").bind(inviter).fetch_one(&self.db).await?.get(0);
        if ok
            && have < self.cfg.max_friends
            && self.promised().await? + self.cfg.reward_cents <= self.cfg.budget_cents
        {
            sqlx::query("INSERT OR IGNORE INTO credits (account_id, kind, source_id, cents, status, available_at) VALUES (?, 'friend', ?, ?, 'pending', ?)")
                .bind(inviter)
                .bind(friend)
                .bind(self.cfg.reward_cents)
                .bind(now + self.cfg.friend_hold_hours * HOUR)
                .execute(&self.db)
                .await?;
        }
        Ok(())
    }

    /// Pay every credit whose hold is over, to accounts that qualified and still have something
    /// standing (and, for a friend's credit, whose friend does too). Friends' credits are paid
    /// only up to the last milestone the account has reached. What an account is due is paid
    /// as one voucher. Called with the lock held.
    async fn pay_due(&self) -> Result<()> {
        const STANDING: &str = "status = 'active' AND qualified_at IS NOT NULL AND (star_state = 'ok' OR post_state = 'ok')";
        let due = sqlx::query(&format!(
            "SELECT c.id, c.account_id, c.cents, c.kind FROM credits c WHERE c.status = 'pending' AND c.voucher_id IS NULL AND c.available_at <= ?
               AND c.account_id IN (SELECT id FROM accounts WHERE {STANDING})
               AND (c.kind = 'own' OR c.source_id IN (SELECT id FROM accounts WHERE {STANDING}))
             ORDER BY c.account_id, c.id"
        ))
        .bind(self.now())
        .fetch_all(&self.db)
        .await?;
        // Per account: how many friends' credits are paid (or being paid), and how many may be.
        let mut friends: std::collections::HashMap<i64, (i64, i64)> =
            std::collections::HashMap::new();
        for c in &due {
            if c.get::<String, _>(3) == "friend" {
                friends.entry(c.get(1)).or_insert((0, 0)).1 += 1;
            }
        }
        for (account, (paid, allowed)) in friends.iter_mut() {
            *paid = sqlx::query("SELECT COUNT(*) FROM credits WHERE account_id = ? AND kind = 'friend' AND (status = 'paid' OR (status = 'pending' AND voucher_id IS NOT NULL))").bind(account).fetch_one(&self.db).await?.get(0);
            let ready = *paid + *allowed;
            let reached = self
                .cfg
                .friend_milestones
                .iter()
                .copied()
                .filter(|m| *m <= ready)
                .max()
                .unwrap_or(0);
            *allowed = (reached - *paid).max(0);
        }
        let mut payments: std::collections::BTreeMap<i64, (Vec<i64>, i64)> =
            std::collections::BTreeMap::new();
        for c in due {
            let (credit, account, cents): (i64, i64, i64) = (c.get(0), c.get(1), c.get(2));
            if c.get::<String, _>(3) == "friend" {
                let left = &mut friends.get_mut(&account).unwrap().1;
                if *left == 0 {
                    continue;
                }
                *left -= 1;
            }
            let p = payments.entry(account).or_default();
            p.0.push(credit);
            p.1 += cents;
        }
        for (account, (credits, cents)) in payments {
            if let Err(e) = self.issue_voucher(account, &credits, cents).await {
                tracing::error!(
                    account,
                    "issuing a voucher failed, its credits stay pending: {e:#}"
                );
            }
        }
        Ok(())
    }

    /// One voucher for `credits`, worth `cents`. Recorded as `issuing` first, so a lost answer
    /// is found again by the sweep instead of paid twice.
    async fn issue_voucher(&self, account: i64, credits: &[i64], cents: i64) -> Result<()> {
        let now = self.now();
        // The claim deadline doubles as the voucher's mark in Doubleword's list: a second later
        // than any other this service has issued.
        let last: Option<i64> = sqlx::query("SELECT MAX(expires_at) FROM vouchers")
            .fetch_one(&self.db)
            .await?
            .get(0);
        let expires = (now + self.cfg.claim_days * 86_400).max(last.map_or(0, |l| l + 1));
        let voucher = sqlx::query("INSERT INTO vouchers (account_id, cents, state, issued_at, expires_at) VALUES (?, ?, 'issuing', ?, ?)")
            .bind(account)
            .bind(cents)
            .bind(now)
            .bind(expires)
            .execute(&self.db)
            .await?
            .last_insert_rowid();
        for c in credits {
            sqlx::query("UPDATE credits SET voucher_id = ? WHERE id = ?")
                .bind(voucher)
                .bind(c)
                .execute(&self.db)
                .await?;
        }
        let description = format!("{} [cedar-share {voucher}]", self.cfg.voucher_description);
        match self.dw.issue(cents, &description, expires).await {
            Issue::Issued(v) => {
                sqlx::query(
                    "UPDATE vouchers SET state = 'open', dw_id = ?, code_enc = ? WHERE id = ?",
                )
                .bind(&v.id)
                .bind(self.seal(&v.code)?)
                .bind(voucher)
                .execute(&self.db)
                .await?;
                sqlx::query("UPDATE credits SET status = 'paid', paid_at = ? WHERE voucher_id = ? AND status = 'pending'")
                    .bind(now)
                    .bind(voucher)
                    .execute(&self.db)
                    .await?;
            }
            Issue::Refused(why) => {
                self.void(voucher).await?;
                anyhow::bail!(why);
            }
            Issue::Unsure(why) => {
                tracing::warn!(
                    voucher,
                    "no clear answer to issuing a voucher; the sweep settles it: {why}"
                );
            }
        }
        Ok(())
    }

    /// A voucher that does not exist (any more): its credits can be paid again.
    async fn void(&self, voucher: i64) -> Result<()> {
        sqlx::query(
            "UPDATE vouchers SET state = 'void', code_enc = NULL, settled_at = ? WHERE id = ?",
        )
        .bind(self.now())
        .bind(voucher)
        .execute(&self.db)
        .await?;
        sqlx::query("UPDATE credits SET voucher_id = NULL WHERE voucher_id = ?")
            .bind(voucher)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// Revoke an issued voucher at Doubleword and record what became of it. One Doubleword no
    /// longer knows is counted as claimed: the budget never counts on money it cannot see.
    async fn take_back(&self, voucher: i64, dw_id: &str) -> Result<Revoked> {
        let outcome = self.dw.revoke(dw_id).await?;
        let state = match outcome {
            Revoked::Refunded => "refunded",
            Revoked::Claimed => "claimed",
            Revoked::Unknown => {
                tracing::warn!(
                    voucher,
                    "Doubleword does not know this voucher; it is counted as claimed"
                );
                "claimed"
            }
        };
        sqlx::query("UPDATE vouchers SET state = ?, code_enc = NULL, settled_at = ? WHERE id = ?")
            .bind(state)
            .bind(self.now())
            .bind(voucher)
            .execute(&self.db)
            .await?;
        Ok(outcome)
    }

    /// Bring the vouchers up to date with Doubleword: note the ones claimed since, settle the
    /// ones whose issuing got no clear answer, and revoke the ones nobody claimed in time.
    /// Returns (claimed, revoked as expired). Called with the lock held.
    async fn upkeep(&self) -> Result<(usize, usize)> {
        let now = self.now();
        let mut claimed = 0;
        match self.dw.list_open().await {
            Err(e) => {
                tracing::error!("listing vouchers failed, they are looked at next sweep: {e:#}")
            }
            Ok(listed) => {
                // A full page may not be all of them: then nothing is concluded from absence.
                let complete = listed.len() < LIST_LIMIT;
                let open = sqlx::query("SELECT id, dw_id FROM vouchers WHERE state = 'open'")
                    .fetch_all(&self.db)
                    .await?;
                for v in &open {
                    let (id, dw_id): (i64, String) = (v.get(0), v.get(1));
                    if complete && !listed.iter().any(|l| l.id == dw_id) {
                        sqlx::query("UPDATE vouchers SET state = 'claimed', code_enc = NULL, settled_at = ? WHERE id = ?")
                            .bind(now)
                            .bind(id)
                            .execute(&self.db)
                            .await?;
                        claimed += 1;
                    }
                }
                let unsure = sqlx::query(
                    "SELECT id, cents, expires_at FROM vouchers WHERE state = 'issuing'",
                )
                .fetch_all(&self.db)
                .await?;
                for v in &unsure {
                    let (id, cents, expires): (i64, i64, i64) = (v.get(0), v.get(1), v.get(2));
                    let tag = format!("[cedar-share {id}]");
                    let found: Vec<_> = listed
                        .iter()
                        .filter(|l| l.cents == cents && l.expires_at == Some(expires))
                        .filter(|l| l.description.as_ref().is_none_or(|d| d.contains(&tag)))
                        .collect();
                    match found[..] {
                        // Issued, but its code was lost: nobody can claim it. Take it back.
                        [l] => match self.dw.revoke(&l.id).await {
                            Ok(Revoked::Refunded | Revoked::Unknown) => self.void(id).await?,
                            Ok(Revoked::Claimed) => {
                                sqlx::query("UPDATE vouchers SET state = 'claimed', dw_id = ?, settled_at = ? WHERE id = ?").bind(&l.id).bind(now).bind(id).execute(&self.db).await?;
                                sqlx::query("UPDATE credits SET status = 'paid', paid_at = ? WHERE voucher_id = ? AND status = 'pending'").bind(now).bind(id).execute(&self.db).await?;
                            }
                            Err(e) => tracing::error!(voucher = id, "revoking a voucher whose code was lost failed: {e:#}"),
                        },
                        [] if complete => self.void(id).await?,
                        [] => {}
                        _ => tracing::error!(voucher = id, "more than one voucher at Doubleword looks like this one; settle it by hand"),
                    }
                }
            }
        }
        let late =
            sqlx::query("SELECT id, dw_id FROM vouchers WHERE state = 'open' AND expires_at <= ?")
                .bind(now)
                .fetch_all(&self.db)
                .await?;
        let mut expired = 0;
        for v in &late {
            let (id, dw_id): (i64, String) = (v.get(0), v.get(1));
            match self.take_back(id, &dw_id).await {
                Ok(Revoked::Refunded) => expired += 1,
                Ok(_) => claimed += 1,
                Err(e) => tracing::error!(
                    voucher = id,
                    "revoking an expired voucher failed, it is tried again next sweep: {e:#}"
                ),
            }
        }
        Ok((claimed, expired))
    }

    // ----- friends -----

    pub async fn nominate(&self, id: i64, login: &str) -> Outcome<()> {
        let login = login.trim().trim_start_matches('@');
        if !crate::github::valid_login(login) {
            return refuse("friend_name");
        }
        let me = sqlx::query("SELECT status, nominations_made FROM accounts WHERE id = ?")
            .bind(id)
            .fetch_one(&self.db)
            .await?;
        if me.get::<String, _>(0) != "active" {
            return refuse("revoked");
        }
        if me.get::<i64, _>(1) >= NOMINATIONS_EVER {
            return refuse("friend_too_many_changes");
        }
        let Some(friend) = self.github.user(login).await? else {
            return refuse("friend_unknown");
        };
        if !friend.is_user {
            return refuse("friend_unknown");
        }
        if friend.id == id {
            return refuse("friend_self");
        }
        let _g = self.lock.lock().await;
        let used: i64 = sqlx::query("SELECT COUNT(*) FROM nominations WHERE nominator_id = ?")
            .bind(id)
            .fetch_one(&self.db)
            .await?
            .get(0);
        if used >= self.cfg.max_friends {
            return refuse("friend_full");
        }
        if sqlx::query("SELECT 1 FROM accounts WHERE id = ?")
            .bind(friend.id)
            .fetch_optional(&self.db)
            .await?
            .is_some()
        {
            return refuse("friend_joined");
        }
        if self.departed("github", &friend.id.to_string()).await? {
            return refuse("friend_left");
        }
        if sqlx::query("SELECT 1 FROM nominations WHERE nominee_id = ?")
            .bind(friend.id)
            .fetch_optional(&self.db)
            .await?
            .is_some()
        {
            return refuse("friend_taken");
        }
        sqlx::query("INSERT INTO nominations (nominee_id, nominee_login, nominator_id, via, created_at) VALUES (?, ?, ?, 'handle', ?)").bind(friend.id).bind(&friend.login).bind(id).bind(self.now()).execute(&self.db).await?;
        sqlx::query("UPDATE accounts SET nominations_made = nominations_made + 1 WHERE id = ?")
            .bind(id)
            .execute(&self.db)
            .await?;
        Ok(Ok(()))
    }

    /// Take a friend off the list, as long as they have not earned (or started earning) a credit.
    pub async fn remove_nomination(&self, id: i64, login: &str) -> Outcome<()> {
        let _g = self.lock.lock().await;
        let Some(n) = sqlx::query("SELECT nominee_id FROM nominations WHERE nominator_id = ? AND nominee_login = ? COLLATE NOCASE").bind(id).bind(login).fetch_optional(&self.db).await? else {
            return refuse("friend_unknown");
        };
        let friend: i64 = n.get(0);
        if sqlx::query(
            "SELECT 1 FROM credits WHERE account_id = ? AND kind = 'friend' AND source_id = ?",
        )
        .bind(id)
        .bind(friend)
        .fetch_optional(&self.db)
        .await?
        .is_some()
        {
            return refuse("friend_counted");
        }
        sqlx::query("DELETE FROM nominations WHERE nominee_id = ?")
            .bind(friend)
            .execute(&self.db)
            .await?;
        Ok(Ok(()))
    }

    // ----- leaving -----

    /// Delete an account and what it holds: its unclaimed vouchers (revoked, the amounts come
    /// back), its sessions, credits and friends, and its place on anyone's list. Credits still
    /// on hold that it would have earned whoever invited it are cancelled; credits already paid
    /// stay paid. Kept: the fingerprints of its GitHub account and X name, and what it claimed.
    /// If Doubleword fails, nothing here is deleted and it can be tried again.
    pub async fn delete_account(&self, id: i64) -> Result<()> {
        let _g = self.lock.lock().await;
        let Some(a) = sqlx::query("SELECT x_handle FROM accounts WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.db)
            .await?
        else {
            return Ok(());
        };
        let handle: Option<String> = a.get(0);
        let unsure: i64 =
            sqlx::query("SELECT COUNT(*) FROM vouchers WHERE account_id = ? AND state = 'issuing'")
                .bind(id)
                .fetch_one(&self.db)
                .await?
                .get(0);
        if unsure > 0 {
            anyhow::bail!("a voucher of this account is still being settled with Doubleword");
        }
        let open =
            sqlx::query("SELECT id, dw_id FROM vouchers WHERE account_id = ? AND state = 'open'")
                .bind(id)
                .fetch_all(&self.db)
                .await?;
        for v in &open {
            self.take_back(v.get(0), &v.get::<String, _>(1)).await?;
        }
        let kept: i64 = sqlx::query("SELECT COALESCE(SUM(cents), 0) FROM vouchers WHERE account_id = ? AND state = 'claimed'")
            .bind(id)
            .fetch_one(&self.db)
            .await?
            .get(0);
        let now = self.now();
        let mut tx = self.db.begin().await?;
        sqlx::query(
            "INSERT OR REPLACE INTO departed (fingerprint, left_at, kept_cents) VALUES (?, ?, ?)",
        )
        .bind(self.fingerprint("github", &id.to_string()))
        .bind(now)
        .bind(kept)
        .execute(&mut *tx)
        .await?;
        if let Some(handle) = handle {
            sqlx::query("INSERT OR IGNORE INTO departed (fingerprint, left_at) VALUES (?, ?)")
                .bind(self.fingerprint("x", &handle))
                .bind(now)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("UPDATE credits SET status = 'cancelled' WHERE status = 'pending' AND kind = 'friend' AND source_id = ?").bind(id).execute(&mut *tx).await?;
        for q in [
            "DELETE FROM vouchers WHERE account_id = ?",
            "DELETE FROM credits WHERE account_id = ?",
            "DELETE FROM nominations WHERE nominator_id = ?1 OR nominee_id = ?1",
            "DELETE FROM sessions WHERE account_id = ?",
            "DELETE FROM accounts WHERE id = ?",
        ] {
            sqlx::query(q).bind(id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        tracing::info!("an account was deleted at its owner's request");
        Ok(())
    }

    // ----- what the page shows -----

    pub async fn campaign(&self) -> Result<Value> {
        let promised = self.promised().await?;
        let joined: i64 =
            sqlx::query("SELECT COUNT(*) FROM accounts WHERE qualified_at IS NOT NULL")
                .fetch_one(&self.db)
                .await?
                .get(0);
        Ok(json!({
            "repo": self.cfg.repo,
            "reward_cents": self.cfg.reward_cents,
            "max_friends": self.cfg.max_friends,
            "friend_hold_hours": self.cfg.friend_hold_hours,
            "friend_milestones": self.cfg.friend_milestones,
            "claim_days": self.cfg.claim_days,
            "model": self.cfg.model_name,
            "cents_per_million": self.cfg.model_cents_per_mtok,
            "grace_hours": self.cfg.grace_hours,
            "min_account_age_days": self.cfg.min_account_age_days,
            "open": promised + self.cfg.reward_cents <= self.cfg.budget_cents,
            "joined": joined,
            "given_cents": promised,
        }))
    }

    pub async fn me(&self, id: i64) -> Result<Value> {
        let a = sqlx::query("SELECT login, code, eligible, status, star_state, post_state, post_id, x_handle, qualified_at, star_missing_since, post_missing_since FROM accounts WHERE id = ?")
            .bind(id)
            .fetch_one(&self.db)
            .await?;
        let code: String = a.get(1);
        let now = self.now();
        let credits = sqlx::query(
            "SELECT kind, source_id, cents, status, available_at FROM credits WHERE account_id = ?",
        )
        .bind(id)
        .fetch_all(&self.db)
        .await?;
        let revoked = a.get::<String, _>(3) == "revoked";
        // The vouchers, newest first. What the page calls them: coming (being issued), open
        // (with its claim link), claimed, expired (not claimed in time), cancelled (revoked
        // with the account).
        let rows = sqlx::query("SELECT cents, state, issued_at, expires_at, code_enc FROM vouchers WHERE account_id = ? AND state != 'void' ORDER BY id DESC")
            .bind(id)
            .fetch_all(&self.db)
            .await?;
        let mut vouchers = Vec::new();
        let mut given = std::collections::HashMap::<&str, i64>::new();
        for v in &rows {
            let (cents, state, expires): (i64, String, i64) = (v.get(0), v.get(1), v.get(3));
            let shown = match state.as_str() {
                "issuing" => "coming",
                "open" if expires <= now => "expired",
                "open" => "open",
                "claimed" => "claimed",
                _ if revoked => "cancelled",
                _ => "expired",
            };
            *given.entry(shown).or_default() += cents;
            let link = match (shown, v.get::<Option<Vec<u8>>, _>(4)) {
                ("open", Some(sealed)) => Some(self.claim_link(&self.unseal(&sealed)?)),
                _ => None,
            };
            vouchers.push(json!({ "cents": cents, "state": shown, "issued_at": v.get::<i64, _>(2), "expires_at": expires, "link": link }));
        }
        let given = |state: &str| given.get(state).copied().unwrap_or(0);
        let pending_cents: i64 = credits
            .iter()
            .filter(|c| c.get::<String, _>(3) == "pending")
            .map(|c| c.get::<i64, _>(2))
            .sum::<i64>()
            - given("coming");
        let own = credits
            .iter()
            .find(|c| c.get::<String, _>(0) == "own")
            .map(|c| c.get::<String, _>(3));
        let friends = sqlx::query(
            "SELECT n.nominee_login, n.nominee_id, n.via, f.qualified_at, f.id FROM nominations n LEFT JOIN accounts f ON f.id = n.nominee_id WHERE n.nominator_id = ? ORDER BY n.created_at, n.nominee_id",
        )
        .bind(id)
        .fetch_all(&self.db)
        .await?;
        let friends: Vec<Value> = friends
            .iter()
            .map(|f| {
                let fid: i64 = f.get(1);
                let credit = credits.iter().find(|c| c.get::<String, _>(0) == "friend" && c.get::<i64, _>(1) == fid);
                // invited: not signed in yet. joined: signed in, no star or post yet. pending
                // (on hold) / counted (hold over, waiting for the next milestone) / paid /
                // cancelled: their credit. uncounted: they qualified without earning one.
                let state = match (credit, f.get::<Option<i64>, _>(4), f.get::<Option<i64>, _>(3)) {
                    (Some(c), _, _) if c.get::<String, _>(3) == "pending" && c.get::<i64, _>(4) <= now => "counted".into(),
                    (Some(c), _, _) => c.get::<String, _>(3),
                    (None, None, _) => "invited".into(),
                    (None, Some(_), None) => "joined".into(),
                    (None, Some(_), Some(_)) => "uncounted".into(),
                };
                json!({ "login": f.get::<String, _>(0), "via": f.get::<String, _>(2), "state": state, "available_at": credit.map(|c| c.get::<i64, _>(4)) })
            })
            .collect();
        let post_id: Option<String> = a.get(6);
        let handle: Option<String> = a.get(7);
        // When the account is revoked, if nothing is put back: only while nothing else is standing. The
        // sweep revokes once the last missing one is past its grace period.
        let (star, post): (String, String) = (a.get(4), a.get(5));
        let missing_since = if star == "ok" || post == "ok" {
            None
        } else {
            [(star, 9), (post, 10)]
                .into_iter()
                .filter(|(state, _)| state == "missing")
                .filter_map(|(_, col)| a.get::<Option<i64>, _>(col))
                .max()
        };
        Ok(json!({
            "login": a.get::<String, _>(0),
            "code": code,
            "link": format!("{}?r={code}", self.cfg.site_url.split(['?', '#']).next().unwrap_or(&self.cfg.site_url)),
            "eligible": a.get::<bool, _>(2),
            "status": a.get::<String, _>(3),
            "star": a.get::<String, _>(4),
            "post": a.get::<String, _>(5),
            "post_url": post_id.zip(handle).map(|(p, h)| format!("https://x.com/{h}/status/{p}")),
            "qualified": a.get::<Option<i64>, _>(8).is_some(),
            "own_credit": own,
            "paid_cents": given("coming") + given("open") + given("claimed"),
            "open_cents": given("open"),
            "claimed_cents": given("claimed"),
            "pending_cents": pending_cents,
            "friends_counted": credits.iter().filter(|c| c.get::<String, _>(0) == "friend" && c.get::<String, _>(3) != "cancelled").count(),
            "friends_paid": credits.iter().filter(|c| c.get::<String, _>(0) == "friend" && c.get::<String, _>(3) == "paid").count(),
            "vouchers": vouchers,
            "revoke_at": missing_since.map(|t| t + self.cfg.grace_hours * HOUR),
            "friends": friends,
        }))
    }

    /// Where a voucher is claimed: Doubleword's redeem page, with the code after `#` so it is
    /// never sent to a server.
    fn claim_link(&self, code: &str) -> String {
        let base = self
            .cfg
            .doubleword_url
            .split("/admin/")
            .next()
            .unwrap_or("https://app.doubleword.ai");
        let code: String = code
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect();
        format!("{base}/redeem#code={code}")
    }

    // ----- the sweep -----

    /// Check every star and post again, revoke what has nothing left standing, pay what is due.
    pub async fn sweep(&self) -> Result<Value> {
        let now = self.now();
        let grace = self.cfg.grace_hours * HOUR;
        // The stars, from one listing. If the listing fails, no star is judged this time.
        let stars = match self.github.stargazers().await {
            Ok(s) => Some(s),
            Err(e) => {
                tracing::error!(
                    "listing stargazers failed, stars are not checked this time: {e:#}"
                );
                None
            }
        };
        // The posts, one question each, asked before taking the lock.
        let posts = sqlx::query("SELECT id, x_handle, post_id, code FROM accounts WHERE status = 'active' AND post_state IN ('ok', 'missing')").fetch_all(&self.db).await?;
        let mut post_seen = Vec::new();
        for p in &posts {
            let (id, handle, post_id, code): (i64, String, String, String) =
                (p.get(0), p.get(1), p.get(2), p.get(3));
            let up = match self.x.post(&handle, &post_id).await {
                // Still theirs and still pointing here.
                Post::Found { handle: h, links } => Some(
                    h.to_lowercase() == handle
                        && links
                            .iter()
                            .any(|l| x::links_to(l, &self.cfg.site_link(), &code)),
                ),
                Post::Gone => Some(false),
                Post::Unknown => None,
            };
            if let Some(up) = up {
                post_seen.push((id, up));
            }
        }

        let _g = self.lock.lock().await;
        if let Some(stars) = &stars {
            let mut tx = self.db.begin().await?;
            sqlx::query("DELETE FROM stargazers")
                .execute(&mut *tx)
                .await?;
            for (id, at) in stars {
                sqlx::query("INSERT OR REPLACE INTO stargazers (id, starred_at) VALUES (?, ?)")
                    .bind(id)
                    .bind(at)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
            sqlx::query("UPDATE accounts SET star_state = 'ok', star_missing_since = NULL WHERE star_state = 'missing' AND id IN (SELECT id FROM stargazers)").execute(&self.db).await?;
            sqlx::query("UPDATE accounts SET star_state = 'gone' WHERE star_state = 'missing' AND star_missing_since <= ? AND id NOT IN (SELECT id FROM stargazers)").bind(now - grace).execute(&self.db).await?;
            sqlx::query("UPDATE accounts SET star_state = 'missing', star_missing_since = ? WHERE star_state = 'ok' AND id NOT IN (SELECT id FROM stargazers)").bind(now).execute(&self.db).await?;
        }
        for (id, up) in post_seen {
            if up {
                sqlx::query("UPDATE accounts SET post_state = 'ok', post_missing_since = NULL WHERE id = ? AND post_state = 'missing'").bind(id).execute(&self.db).await?;
            } else {
                sqlx::query("UPDATE accounts SET post_state = 'gone' WHERE id = ? AND post_state = 'missing' AND post_missing_since <= ?").bind(id).bind(now - grace).execute(&self.db).await?;
                sqlx::query("UPDATE accounts SET post_state = 'missing', post_missing_since = ? WHERE id = ? AND post_state = 'ok'").bind(now).bind(id).execute(&self.db).await?;
            }
        }
        // Qualified, and nothing standing or within its grace period.
        let lost = sqlx::query("SELECT id FROM accounts WHERE status = 'active' AND qualified_at IS NOT NULL AND star_state NOT IN ('ok', 'missing') AND post_state NOT IN ('ok', 'missing')").fetch_all(&self.db).await?;
        let mut revoked = 0;
        for row in &lost {
            let id: i64 = row.get(0);
            match self.revoke(id).await {
                Ok(()) => revoked += 1,
                Err(e) => tracing::error!(
                    account = id,
                    "revoking failed, it is tried again next sweep: {e:#}"
                ),
            }
        }
        let (claimed, expired) = self.upkeep().await?;
        self.pay_due().await?;
        Ok(
            json!({ "stars_checked": stars.is_some(), "posts_checked": posts.len(), "revoked": revoked, "claimed": claimed, "expired": expired }),
        )
    }

    async fn revoke(&self, id: i64) -> Result<()> {
        let open =
            sqlx::query("SELECT id, dw_id FROM vouchers WHERE account_id = ? AND state = 'open'")
                .bind(id)
                .fetch_all(&self.db)
                .await?;
        for v in &open {
            self.take_back(v.get(0), &v.get::<String, _>(1)).await?;
        }
        sqlx::query("UPDATE accounts SET status = 'revoked' WHERE id = ?")
            .bind(id)
            .execute(&self.db)
            .await?;
        // What it had coming, and what its star or post had coming to whoever invited it.
        sqlx::query("UPDATE credits SET status = 'cancelled' WHERE status = 'pending' AND (account_id = ? OR (kind = 'friend' AND source_id = ?))").bind(id).bind(id).execute(&self.db).await?;
        tracing::info!(account = id, "revoked: no star or post left standing");
        Ok(())
    }
}
