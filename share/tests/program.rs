//! The program's rules, against GitHub, X and Doubleword in memory: what earns a credit, what
//! does not, and what happens when a star or a post goes away.

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use cedar_share::config::Config;
use cedar_share::fakes::{FakeDoubleword, FakeGitHub, FakeX};
use cedar_share::program::{Program, Refused};
use cedar_share::x::Post;
use cedar_share::{router, AppState};
use http_body_util::BodyExt;
use serde_json::Value;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tower::ServiceExt;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

struct World {
    p: Arc<Program>,
    gh: Arc<FakeGitHub>,
    x: Arc<FakeX>,
    dw: Arc<FakeDoubleword>,
}

async fn world(extra: &[(&str, &str)]) -> World {
    let mut pairs = vec![
        ("SHARE_SECRET", "0123456789abcdef0123456789abcdef"),
        ("SHARE_SITE_URL", "https://example.org/cedar/share.html"),
        ("SHARE_PUBLIC_URL", "https://share.example.org"),
        ("SHARE_GITHUB_CLIENT_ID", "id"),
        ("SHARE_GITHUB_CLIENT_SECRET", "secret"),
        ("SHARE_DOUBLEWORD_KEY", "platform"),
        ("SHARE_DB", ":memory:"),
    ];
    pairs.extend_from_slice(extra);
    let cfg = Config::from_lookup(|k| {
        pairs
            .iter()
            .rev()
            .find(|p| p.0 == k)
            .map(|p| p.1.to_string())
    })
    .unwrap();
    let (gh, x, dw) = (
        Arc::new(FakeGitHub::default()),
        Arc::new(FakeX::default()),
        Arc::new(FakeDoubleword::default()),
    );
    let p = Arc::new(
        Program::open(cfg, gh.clone(), x.clone(), dw.clone())
            .await
            .unwrap(),
    );
    World { p, gh, x, dw }
}

impl World {
    /// A GitHub account old enough to earn, signed in (through `r`'s link, if given).
    async fn join(&self, id: i64, login: &str, r: Option<&str>) -> i64 {
        let u = self.gh.add(id, login, self.p.now() - 400 * DAY);
        self.p.sign_in_as(&u, r).await.unwrap().unwrap();
        id
    }
    async fn star(&self, id: i64) {
        self.gh.stars.lock().unwrap().insert(id, self.p.now());
        assert!(self.p.check_star(id).await.unwrap());
    }
    fn unstar(&self, id: i64) {
        self.gh.stars.lock().unwrap().remove(&id);
    }
    fn later(&self, seconds: i64) {
        self.p.clock_shift.fetch_add(seconds, Ordering::Relaxed);
    }
    async fn me(&self, id: i64) -> Value {
        self.p.me(id).await.unwrap()
    }
    /// What an account was given and still has: its vouchers that are open or claimed.
    async fn balance(&self, id: i64) -> i64 {
        sqlx::query_scalar("SELECT COALESCE(SUM(cents), 0) FROM vouchers WHERE account_id = ? AND state IN ('open', 'claimed')")
            .bind(id)
            .fetch_one(&self.p.db)
            .await
            .unwrap()
    }
    /// The account's vouchers as the page shows them: (cents, state), newest first.
    async fn vouchers(&self, id: i64) -> Vec<(i64, String)> {
        self.me(id).await["vouchers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                (
                    v["cents"].as_i64().unwrap(),
                    v["state"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }
    /// The account's newest open claim link, claimed by whoever opens it.
    async fn claim(&self, id: i64) {
        let me = self.me(id).await;
        let link = me["vouchers"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|v| v["link"].as_str())
            .unwrap()
            .to_string();
        let code = link.split("#code=").nth(1).unwrap();
        assert!(self.dw.claim(code));
    }
    async fn code(&self, id: i64) -> String {
        self.me(id).await["code"].as_str().unwrap().to_string()
    }
    /// A post by `handle` that links to the share page with `code`.
    fn tweet(&self, post_id: &str, handle: &str, code: &str) -> String {
        let link = format!("https://example.org/cedar/share.html?r={code}");
        self.x.posts.lock().unwrap().insert(
            post_id.into(),
            Post::Found {
                handle: handle.into(),
                links: vec![link],
            },
        );
        format!("https://x.com/{handle}/status/{post_id}")
    }
}

fn friend<'a>(me: &'a Value, login: &str) -> &'a Value {
    me["friends"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["login"] == login)
        .unwrap()
}

#[tokio::test]
async fn a_star_earns_one_dollar_as_a_voucher_once() {
    let w = world(&[]).await;
    let ada = w.join(1, "ada", None).await;
    assert_eq!(w.me(ada).await["qualified"], false);
    w.star(ada).await;
    let me = w.me(ada).await;
    assert_eq!(
        (me["paid_cents"].as_i64(), me["open_cents"].as_i64()),
        (Some(100), Some(100))
    );
    // One voucher at Doubleword: a dollar, claimable for 30 days, with the page's message.
    let v = w.dw.vouchers.lock().unwrap()[0].clone();
    assert_eq!(
        (v.cents, v.status, v.description.as_str()),
        (100, "open", "Thanks for sharing Cedar! [cedar-share 1]")
    );
    assert_eq!(v.expires_at, w.p.now() + 30 * DAY);
    assert_eq!(
        me["vouchers"][0]["link"],
        format!("https://app.doubleword.ai/redeem#code={}", v.code)
    );
    // Checking again, signing in again, posting as well and sweeping: still one dollar.
    w.star(ada).await;
    w.p.sign_in_as(&w.gh.add(1, "ada", 0), None)
        .await
        .unwrap()
        .unwrap();
    let url = w.tweet("1790000000000000001", "ada_x", &w.code(ada).await);
    assert_eq!(w.p.submit_post(ada, &url).await.unwrap(), Ok(()));
    w.p.sweep().await.unwrap();
    assert_eq!(w.balance(ada).await, 100);
    assert_eq!(w.dw.vouchers.lock().unwrap().len(), 1);
    // Claimed: the sweep sees it, and the link is gone from the page.
    w.claim(ada).await;
    assert_eq!(w.p.sweep().await.unwrap()["claimed"], 1);
    let me = w.me(ada).await;
    assert_eq!(
        (me["claimed_cents"].as_i64(), me["open_cents"].as_i64()),
        (Some(100), Some(0))
    );
    assert!(me["vouchers"][0]["link"].is_null());
}

#[tokio::test]
async fn a_new_or_empty_github_account_earns_nothing_for_anyone() {
    let w = world(&[("SHARE_FRIEND_HOLD_HOURS", "0")]).await;
    let ada = w.join(1, "ada", None).await;
    w.star(ada).await;
    let code = w.code(ada).await;
    // Made yesterday.
    let young = w.gh.add(2, "fresh", w.p.now() - DAY);
    w.p.sign_in_as(&young, Some(&code)).await.unwrap().unwrap();
    w.star(2).await;
    // Old, but nothing on it.
    let mut empty = w.gh.add(3, "empty", w.p.now() - 400 * DAY);
    (empty.followers, empty.public_repos) = (0, 0);
    w.p.sign_in_as(&empty, Some(&code)).await.unwrap().unwrap();
    w.star(3).await;
    w.p.sweep().await.unwrap();
    assert_eq!(
        (w.balance(2).await, w.balance(3).await, w.balance(ada).await),
        (0, 0, 100)
    );
    assert_eq!(w.me(2).await["eligible"], false);
    assert_eq!(friend(&w.me(ada).await, "fresh")["state"], "joined");
}

#[tokio::test]
async fn a_friend_through_the_link_pays_after_the_hold_and_five_is_the_most() {
    let w = world(&[]).await;
    let ada = w.join(1, "ada", None).await;
    w.star(ada).await;
    let code = w.code(ada).await;
    for i in 0..7 {
        let id = w.join(10 + i, &format!("friend{i}"), Some(&code)).await;
        w.star(id).await;
    }
    let me = w.me(ada).await;
    // Seven came through the link; five have a place, each with a credit on hold.
    assert_eq!(me["friends"].as_array().unwrap().len(), 5);
    assert_eq!(
        (me["paid_cents"].as_i64(), me["pending_cents"].as_i64()),
        (Some(100), Some(500))
    );
    assert_eq!(w.balance(ada).await, 100);
    w.later(71 * HOUR);
    w.p.sweep().await.unwrap();
    assert_eq!(w.balance(ada).await, 100);
    w.later(2 * HOUR);
    w.p.sweep().await.unwrap();
    assert_eq!(w.balance(ada).await, 600);
    // Each friend has their own dollar; nobody is paid twice by another sweep.
    w.p.sweep().await.unwrap();
    assert_eq!(
        (
            w.balance(10).await,
            w.balance(16).await,
            w.balance(ada).await
        ),
        (100, 100, 600)
    );
    // Ada's two payments are two vouchers: her own dollar, then the five friends at once.
    assert_eq!(
        w.vouchers(ada).await,
        [(500, "open".to_string()), (100, "open".to_string())]
    );
}

#[tokio::test]
async fn friends_pay_at_the_third_and_the_fifth() {
    let w = world(&[("SHARE_FRIEND_HOLD_HOURS", "0")]).await;
    let ada = w.join(1, "ada", None).await;
    w.star(ada).await;
    let code = w.code(ada).await;
    let mut balances = Vec::new();
    for i in 0..5 {
        let id = w.join(10 + i, &format!("friend{i}"), Some(&code)).await;
        w.star(id).await;
        w.p.sweep().await.unwrap();
        balances.push(w.balance(ada).await);
    }
    assert_eq!(balances, [100, 100, 400, 400, 600]);
    // Two friends in: they count, and wait for the third.
    let w = world(&[("SHARE_FRIEND_HOLD_HOURS", "0")]).await;
    let ada = w.join(1, "ada", None).await;
    w.star(ada).await;
    let id = w.join(10, "friend0", Some(&w.code(ada).await)).await;
    w.star(id).await;
    let me = w.me(ada).await;
    assert_eq!(
        (
            friend(&me, "friend0")["state"].as_str(),
            me["friends_counted"].as_i64(),
            me["friends_paid"].as_i64()
        ),
        (Some("counted"), Some(1), Some(0))
    );
}

#[tokio::test]
async fn a_voucher_nobody_claims_in_thirty_days_is_revoked_and_returns_to_the_budget() {
    let w = world(&[("SHARE_BUDGET_CENTS", "200")]).await;
    let ada = w.join(1, "ada", None).await;
    w.star(ada).await;
    let bob = w.join(2, "bob", None).await;
    w.star(bob).await;
    assert_eq!(w.p.campaign().await.unwrap()["open"], false);
    // Ada claims hers; bob never does.
    w.claim(ada).await;
    w.later(29 * DAY);
    let report = w.p.sweep().await.unwrap();
    assert_eq!(
        (report["expired"].as_i64(), report["claimed"].as_i64()),
        (Some(0), Some(1))
    );
    w.later(2 * DAY);
    // Bob's link is no longer offered once its time is up, even before the sweep.
    assert_eq!(w.vouchers(bob).await, [(100, "expired".to_string())]);
    assert!(w.me(bob).await["vouchers"][0]["link"].is_null());
    let report = w.p.sweep().await.unwrap();
    assert_eq!(
        (report["expired"].as_i64(), report["claimed"].as_i64()),
        (Some(1), Some(0))
    );
    assert_eq!((w.balance(ada).await, w.balance(bob).await), (100, 0));
    assert_eq!(
        (
            w.dw.cents("redeemed"),
            w.dw.cents("revoked"),
            w.dw.cents("open")
        ),
        (100, 100, 0)
    );
    // Nothing is revoked twice, and bob's dollar is there to give again.
    assert_eq!(w.p.sweep().await.unwrap()["expired"], 0);
    let c = w.p.campaign().await.unwrap();
    assert_eq!(
        (c["given_cents"].as_i64(), c["open"].as_bool()),
        (Some(100), Some(true))
    );
    let carol = w.join(3, "carol", None).await;
    w.star(carol).await;
    assert_eq!(w.balance(carol).await, 100);
}

#[tokio::test]
async fn naming_friends_has_rules() {
    let w = world(&[
        ("SHARE_FRIEND_HOLD_HOURS", "0"),
        ("SHARE_FRIEND_MILESTONES", "1,5"),
    ])
    .await;
    let ada = w.join(1, "ada", None).await;
    w.star(ada).await;
    let bob = w.join(2, "bob", None).await;
    w.gh.add(3, "carol", 0);
    w.gh.add(4, "dave", 0);
    let refused = |r: Result<(), Refused>| r.unwrap_err().0;
    assert_eq!(
        refused(w.p.nominate(ada, "ada").await.unwrap()),
        "friend_self"
    );
    assert_eq!(
        refused(w.p.nominate(ada, "nobody-here").await.unwrap()),
        "friend_unknown"
    );
    assert_eq!(
        refused(w.p.nominate(ada, "bob").await.unwrap()),
        "friend_joined"
    );
    assert_eq!(w.p.nominate(ada, "@Carol").await.unwrap(), Ok(()));
    assert_eq!(
        refused(w.p.nominate(bob, "carol").await.unwrap()),
        "friend_taken"
    );

    // Dave starred before ada named him: naming people who already starred earns nothing.
    w.gh.stars.lock().unwrap().insert(4, w.p.now());
    w.later(HOUR);
    assert_eq!(w.p.nominate(ada, "dave").await.unwrap(), Ok(()));
    w.later(HOUR);
    w.join(4, "dave", None).await;
    assert_eq!(friend(&w.me(ada).await, "dave")["state"], "uncounted");
    assert_eq!(w.balance(4).await, 100);

    // Carol stars after being named.
    w.join(3, "carol", None).await;
    w.star(3).await;
    assert_eq!(friend(&w.me(ada).await, "carol")["state"], "paid");
    assert_eq!(w.balance(ada).await, 200);
    // A friend who counted stays; one who did not can make room.
    assert_eq!(
        refused(w.p.remove_nomination(ada, "carol").await.unwrap()),
        "friend_counted"
    );
    assert_eq!(w.p.remove_nomination(ada, "dave").await.unwrap(), Ok(()));
    // Your own code does nothing for you, and two people cannot invite each other.
    let code = w.code(ada).await;
    w.p.sign_in_as(&w.gh.add(1, "ada", 0), Some(&code))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        refused(w.p.nominate(3, "ada").await.unwrap()),
        "friend_joined"
    );
    assert_eq!(w.me(ada).await["friends"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn taking_the_star_back_revokes_the_voucher_and_the_inviters_credit() {
    let w = world(&[]).await;
    let ada = w.join(1, "ada", None).await;
    w.star(ada).await;
    let bob = w.join(2, "bob", Some(&w.code(ada).await)).await;
    w.star(bob).await;
    assert_eq!(w.balance(bob).await, 100);
    assert_eq!(friend(&w.me(ada).await, "bob")["state"], "pending");

    w.unstar(bob);
    w.p.sweep().await.unwrap();
    let me = w.me(bob).await;
    assert_eq!(
        (me["star"].as_str(), me["status"].as_str()),
        (Some("missing"), Some("active"))
    );
    assert!(me["revoke_at"].is_i64());
    // While it is missing nothing is paid on its account, even once the hold is over.
    w.later(73 * HOUR);
    w.p.sweep().await.unwrap();
    assert_eq!(w.balance(ada).await, 100);
    let me = w.me(bob).await;
    assert_eq!(
        (me["star"].as_str(), me["status"].as_str()),
        (Some("gone"), Some("revoked"))
    );
    // Bob's voucher was never claimed: it is revoked, and its dollar is back.
    assert_eq!(w.balance(bob).await, 0);
    assert_eq!(w.vouchers(bob).await, [(100, "cancelled".to_string())]);
    assert_eq!(w.dw.cents("revoked"), 100);
    assert_eq!(friend(&w.me(ada).await, "bob")["state"], "cancelled");
    // Starring again does not bring it back.
    w.star(bob).await;
    w.p.sweep().await.unwrap();
    assert_eq!(
        (
            w.me(bob).await["status"].as_str(),
            w.balance(bob).await,
            w.balance(ada).await
        ),
        (Some("revoked"), 0, 100)
    );
}

#[tokio::test]
async fn a_star_put_back_in_time_and_a_github_outage_cost_nothing() {
    let w = world(&[]).await;
    let ada = w.join(1, "ada", None).await;
    w.star(ada).await;
    w.unstar(ada);
    w.p.sweep().await.unwrap();
    assert_eq!(w.me(ada).await["star"], "missing");
    w.later(5 * HOUR);
    w.star(ada).await;
    w.later(30 * HOUR);
    w.p.sweep().await.unwrap();
    assert_eq!(
        (w.me(ada).await["star"].as_str(), w.balance(ada).await),
        (Some("ok"), 100)
    );

    *w.gh.listing_down.lock().unwrap() = true;
    for _ in 0..3 {
        w.later(30 * HOUR);
        assert_eq!(w.p.sweep().await.unwrap()["stars_checked"], false);
    }
    assert_eq!(
        (w.me(ada).await["status"].as_str(), w.balance(ada).await),
        (Some("active"), 100)
    );
}

#[tokio::test]
async fn a_post_has_to_be_your_own_link_and_stay_up() {
    let w = world(&[]).await;
    let ada = w.join(1, "ada", None).await;
    let bob = w.join(2, "bob", None).await;
    let refused = |r: Result<(), Refused>| r.unwrap_err().0;
    let adas = w.tweet("1790000000000000001", "ada_x", &w.code(ada).await);
    // Someone else's post carries someone else's code.
    assert_eq!(
        refused(w.p.submit_post(bob, &adas).await.unwrap()),
        "post_no_link"
    );
    assert_eq!(
        refused(
            w.p.submit_post(bob, "https://x.com/bob/status/1790000000000000009")
                .await
                .unwrap()
        ),
        "post_not_found"
    );
    assert_eq!(
        refused(
            w.p.submit_post(bob, "https://evil.example/bob/status/1790000000000000009")
                .await
                .unwrap()
        ),
        "post_url"
    );
    assert_eq!(w.p.submit_post(ada, &adas).await.unwrap(), Ok(()));
    assert_eq!(w.balance(ada).await, 100);
    // One X account serves one GitHub account.
    let second = w.tweet("1790000000000000002", "ADA_X", &w.code(bob).await);
    assert_eq!(
        refused(w.p.submit_post(bob, &second).await.unwrap()),
        "post_taken"
    );

    // X not answering decides nothing; a deleted post does, after the grace period.
    w.x.posts
        .lock()
        .unwrap()
        .insert("1790000000000000001".into(), Post::Unknown);
    w.later(30 * HOUR);
    w.p.sweep().await.unwrap();
    assert_eq!(w.me(ada).await["post"], "ok");
    w.x.posts.lock().unwrap().remove("1790000000000000001");
    w.p.sweep().await.unwrap();
    assert_eq!(w.me(ada).await["post"], "missing");
    w.later(25 * HOUR);
    w.p.sweep().await.unwrap();
    assert_eq!(
        (w.me(ada).await["status"].as_str(), w.balance(ada).await),
        (Some("revoked"), 0)
    );
}

#[tokio::test]
async fn a_star_keeps_the_key_when_the_post_goes() {
    let w = world(&[]).await;
    let ada = w.join(1, "ada", None).await;
    w.star(ada).await;
    let url = w.tweet("1790000000000000001", "ada_x", &w.code(ada).await);
    w.p.submit_post(ada, &url).await.unwrap().unwrap();
    w.x.posts.lock().unwrap().clear();
    w.p.sweep().await.unwrap();
    w.later(25 * HOUR);
    w.p.sweep().await.unwrap();
    let me = w.me(ada).await;
    assert_eq!(
        (
            me["post"].as_str(),
            me["status"].as_str(),
            w.balance(ada).await
        ),
        (Some("gone"), Some("active"), 100)
    );
}

#[tokio::test]
async fn the_budget_is_the_most_ever_given_and_an_outage_delays_but_keeps_a_credit() {
    let w = world(&[
        ("SHARE_BUDGET_CENTS", "250"),
        ("SHARE_FRIEND_HOLD_HOURS", "0"),
    ])
    .await;
    *w.dw.down.lock().unwrap() = true;
    let ada = w.join(1, "ada", None).await;
    w.star(ada).await;
    assert_eq!(w.vouchers(ada).await, [(100, "coming".to_string())]);
    assert_eq!(w.balance(ada).await, 0);
    *w.dw.down.lock().unwrap() = false;
    w.p.sweep().await.unwrap();
    assert_eq!(w.balance(ada).await, 100);

    let bob = w.join(2, "bob", Some(&w.code(ada).await)).await;
    w.star(bob).await;
    // Ada's own, bob's own: 200 of 250. Ada's credit for bob does not fit, and neither does carol.
    let carol = w.join(3, "carol", None).await;
    w.star(carol).await;
    assert_eq!(
        (
            w.balance(ada).await,
            w.balance(bob).await,
            w.balance(carol).await
        ),
        (100, 100, 0)
    );
    assert_eq!(w.p.campaign().await.unwrap()["open"], false);
}

#[tokio::test]
async fn a_lost_answer_is_found_revoked_and_issued_again_once() {
    let w = world(&[]).await;
    // Another campaign of the same organization has a voucher open: it is never touched.
    *w.dw.lose_answers.lock().unwrap() = false;
    w.dw.vouchers
        .lock()
        .unwrap()
        .push(cedar_share::fakes::FakeVoucher {
            id: "workshop-1".into(),
            code: "WORKSHOP".into(),
            cents: 100,
            description: "Thanks for joining our workshop!".into(),
            expires_at: w.p.now() + 30 * DAY,
            status: "open",
        });
    *w.dw.lose_answers.lock().unwrap() = true;
    let ada = w.join(1, "ada", None).await;
    w.star(ada).await;
    // Doubleword issued it, but the answer never came: the page says it is coming.
    assert_eq!(w.vouchers(ada).await, [(100, "coming".to_string())]);
    assert_eq!(w.dw.cents("open"), 200);
    // A sweep while answers are still lost: the stray one is revoked, the new one is lost too.
    w.p.sweep().await.unwrap();
    assert_eq!((w.dw.cents("revoked"), w.dw.cents("open")), (100, 200));
    *w.dw.lose_answers.lock().unwrap() = false;
    w.p.sweep().await.unwrap();
    // One voucher of ours open, every stray one revoked, the workshop's untouched.
    let v = w.dw.vouchers.lock().unwrap().clone();
    let open: Vec<_> = v
        .iter()
        .filter(|v| v.status == "open")
        .map(|v| v.id.as_str())
        .collect();
    assert_eq!(open, ["workshop-1", "vch-4"]);
    assert_eq!(w.dw.cents("revoked"), 200);
    assert_eq!(w.vouchers(ada).await, [(100, "open".to_string())]);
    assert_eq!(w.p.campaign().await.unwrap()["given_cents"], 100);
    // The workshop voucher is not mistaken for one of ours that was claimed.
    w.p.sweep().await.unwrap();
    assert_eq!(w.balance(ada).await, 100);
}

#[tokio::test]
async fn a_refused_voucher_is_asked_for_again_and_a_claimed_one_survives_revocation() {
    let w = world(&[]).await;
    *w.dw.refusing.lock().unwrap() = true;
    let ada = w.join(1, "ada", None).await;
    w.star(ada).await;
    let me = w.me(ada).await;
    assert_eq!(
        (me["pending_cents"].as_i64(), me["paid_cents"].as_i64()),
        (Some(100), Some(0))
    );
    assert!(w.vouchers(ada).await.is_empty());
    *w.dw.refusing.lock().unwrap() = false;
    w.p.sweep().await.unwrap();
    assert_eq!(w.balance(ada).await, 100);
    // Claimed, then unstarred: the account is revoked, the claimed dollar cannot come back.
    w.claim(ada).await;
    w.unstar(ada);
    w.p.sweep().await.unwrap();
    w.later(25 * HOUR);
    w.p.sweep().await.unwrap();
    assert_eq!(w.me(ada).await["status"], "revoked");
    assert_eq!(w.vouchers(ada).await, [(100, "claimed".to_string())]);
    assert_eq!(w.p.campaign().await.unwrap()["given_cents"], 100);
}

async fn call(
    app: &axum::Router,
    req: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, Value) {
    let resp = app.clone().oneshot(req).await.unwrap();
    let (status, headers) = (resp.status(), resp.headers().clone());
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn signing_in_over_http() {
    let w = world(&[]).await;
    w.gh.add(1, "ada", 0);
    let app = router(AppState::new(w.p.clone()));
    let get = |path: &str| Request::get(path.to_string());

    let (status, headers, body) = call(&app, get("/v1/me").body(Body::empty()).unwrap()).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("signed_out"))
    );
    assert_eq!(
        headers[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "https://example.org"
    );

    let (status, headers, _) =
        call(&app, get("/v1/auth/github").body(Body::empty()).unwrap()).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let state = headers[header::LOCATION]
        .to_str()
        .unwrap()
        .split("state=")
        .nth(1)
        .unwrap()
        .to_string();
    let cookie = headers[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let callback = format!("/v1/auth/github/callback?code=ada&state={state}");
    let where_to = |h: &axum::http::HeaderMap| h[header::LOCATION].to_str().unwrap().to_string();

    // Another browser (no cookie), and a state nobody signed, get nowhere.
    let (_, headers, _) = call(&app, get(&callback).body(Body::empty()).unwrap()).await;
    assert_eq!(
        where_to(&headers),
        "https://example.org/cedar/share.html#error=signin_failed"
    );
    let forged = format!(
        "/v1/auth/github/callback?code=ada&state={}",
        state.replace(&state[..4], "0000")
    );
    let (_, headers, _) = call(
        &app,
        get(&forged)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(where_to(&headers).ends_with("#error=signin_failed"));

    let (_, headers, _) = call(
        &app,
        get(&callback)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let session = where_to(&headers)
        .split("#session=")
        .nth(1)
        .unwrap()
        .to_string();
    let authed = |path: &str| {
        Request::get(path.to_string())
            .header(header::AUTHORIZATION, format!("Bearer {session}"))
            .body(Body::empty())
            .unwrap()
    };
    let (status, _, me) = call(&app, authed("/v1/me")).await;
    assert_eq!(
        (status, me["login"].as_str()),
        (StatusCode::OK, Some("ada"))
    );
    assert!(me["link"]
        .as_str()
        .unwrap()
        .starts_with("https://example.org/cedar/share.html?r="));
    assert_eq!(
        call(&app, authed("/v1/me/key")).await.0,
        StatusCode::NOT_FOUND
    );

    let out = Request::post("/v1/signout")
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(call(&app, out).await.0, StatusCode::NO_CONTENT);
    assert_eq!(
        call(&app, authed("/v1/me")).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn deleting_an_account_leaves_a_fingerprint_and_the_claimed_credit() {
    let w = world(&[
        ("SHARE_FRIEND_HOLD_HOURS", "0"),
        ("SHARE_BUDGET_CENTS", "1000"),
    ])
    .await;
    let ada = w.join(1, "ada", None).await;
    w.star(ada).await;
    let code = w.code(ada).await;
    // Three friends: ada is paid for them at the third. A fourth is still on hold.
    for i in 0..3 {
        let id = w.join(10 + i, &format!("friend{i}"), Some(&code)).await;
        w.star(id).await;
    }
    w.p.sweep().await.unwrap();
    assert_eq!(w.balance(ada).await, 400);
    let dora = w.join(20, "dora", Some(&code)).await;
    let url = w.tweet("1800000000000000020", "dora_x", &w.code(dora).await);
    w.p.submit_post(dora, &url).await.unwrap().unwrap();
    assert_eq!(friend(&w.me(ada).await, "dora")["state"], "counted");
    // Dora names a friend of her own, and claims her dollar.
    w.gh.add(30, "erin", w.p.now() - 400 * DAY);
    w.p.nominate(dora, "erin").await.unwrap().unwrap();
    w.claim(dora).await;
    w.p.sweep().await.unwrap();
    let given = w.p.campaign().await.unwrap()["given_cents"]
        .as_i64()
        .unwrap();

    w.p.delete_account(dora).await.unwrap();

    // The dollar she claimed is hers; nothing else of hers was open at Doubleword.
    assert_eq!((w.dw.cents("redeemed"), w.dw.cents("revoked")), (100, 0));
    // Nothing about her is left but the two fingerprints.
    for (table, column) in [
        ("accounts", "id"),
        ("sessions", "account_id"),
        ("credits", "account_id"),
        ("vouchers", "account_id"),
        ("nominations", "nominee_id"),
        ("nominations", "nominator_id"),
    ] {
        let n: i64 =
            sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table} WHERE {column} = 20"))
                .fetch_one(&w.p.db)
                .await
                .unwrap();
        assert_eq!(n, 0, "{table}.{column}");
    }
    let kept: Vec<(i64,)> = sqlx::query_as("SELECT kept_cents FROM departed ORDER BY kept_cents")
        .fetch_all(&w.p.db)
        .await
        .unwrap();
    assert_eq!(kept, [(0,), (100,)]);
    // The dollar she claimed still counts against the budget; ada's credit for her, on hold
    // until ada's next milestone, is cancelled, and what ada was paid stays.
    assert_eq!(
        w.p.campaign().await.unwrap()["given_cents"]
            .as_i64()
            .unwrap(),
        given - 100
    );
    let me = w.me(ada).await;
    assert_eq!(
        (
            me["paid_cents"].as_i64(),
            me["pending_cents"].as_i64(),
            me["friends"].as_array().unwrap().len()
        ),
        (Some(400), Some(0), 3)
    );
    assert_eq!(w.balance(ada).await, 400);

    // She cannot come back, her X name cannot be used again, and nobody can name her.
    let again = w.gh.add(20, "dora", w.p.now() - 400 * DAY);
    assert_eq!(
        w.p.sign_in_as(&again, None).await.unwrap(),
        Err(Refused("left"))
    );
    let bob = w.join(2, "bob", None).await;
    let url = w.tweet("1800000000000000021", "Dora_X", &w.code(bob).await);
    assert_eq!(
        w.p.submit_post(bob, &url).await.unwrap(),
        Err(Refused("post_taken"))
    );
    assert_eq!(
        w.p.nominate(bob, "dora").await.unwrap(),
        Err(Refused("friend_left"))
    );
    // Erin, whom she had named, is free to be named by someone else.
    w.p.nominate(bob, "erin").await.unwrap().unwrap();
    // Deleting twice does nothing more.
    w.p.delete_account(dora).await.unwrap();
}

#[tokio::test]
async fn a_doubleword_outage_keeps_the_account_until_deleting_works() {
    let w = world(&[]).await;
    let ada = w.join(1, "ada", None).await;
    w.star(ada).await;
    *w.dw.down.lock().unwrap() = true;
    assert!(w.p.delete_account(ada).await.is_err());
    assert_eq!(w.me(ada).await["login"], "ada");
    *w.dw.down.lock().unwrap() = false;
    w.p.delete_account(ada).await.unwrap();
    // Her voucher was never claimed: revoked, and the dollar is back.
    assert_eq!((w.dw.cents("revoked"), w.dw.cents("open")), (100, 0));
    let kept: i64 = sqlx::query_scalar("SELECT kept_cents FROM departed")
        .fetch_one(&w.p.db)
        .await
        .unwrap();
    assert_eq!(
        (kept, w.p.campaign().await.unwrap()["given_cents"].as_i64()),
        (0, Some(0))
    );
}

#[tokio::test]
async fn deleting_over_http() {
    let w = world(&[]).await;
    let u = w.gh.add(1, "ada", w.p.now() - 400 * DAY);
    let session = w.p.sign_in_as(&u, None).await.unwrap().unwrap();
    let app = router(AppState::new(w.p.clone()));
    let with = |req: axum::http::request::Builder| {
        req.header(header::AUTHORIZATION, format!("Bearer {session}"))
            .body(Body::empty())
            .unwrap()
    };

    assert_eq!(
        call(&app, Request::delete("/v1/me").body(Body::empty()).unwrap())
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&app, with(Request::delete("/v1/me"))).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&app, with(Request::get("/v1/me"))).await.0,
        StatusCode::UNAUTHORIZED
    );

    // Signing in again goes back to the page with the reason.
    let (_, headers, _) = call(
        &app,
        Request::get("/v1/auth/github").body(Body::empty()).unwrap(),
    )
    .await;
    let state = headers[header::LOCATION]
        .to_str()
        .unwrap()
        .split("state=")
        .nth(1)
        .unwrap()
        .to_string();
    let cookie = headers[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let back = Request::get(format!("/v1/auth/github/callback?code=ada&state={state}"))
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .unwrap();
    let (_, headers, _) = call(&app, back).await;
    assert!(headers[header::LOCATION]
        .to_str()
        .unwrap()
        .ends_with("#error=left"));
}
