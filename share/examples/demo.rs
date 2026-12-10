//! The share page's service with GitHub, X and Doubleword faked in memory, to look at the page
//! without any account anywhere:
//!
//!   cargo run -p cedar-share --example demo            # the service, on 127.0.0.1:8091
//!   python3 -m http.server 8000 -d docs/landing        # the site
//!
//! then set `window.CEDAR_SHARE_API = 'http://127.0.0.1:8091'` in docs/landing/share-config.js
//! (don't commit that) and open http://localhost:8000/share.html. Signing in makes you `demo`.
//! `POST /demo/star`, `/demo/unstar`, `/demo/friend` (a friend joins through demo's link and
//! stars), `/demo/claim` (every open voucher is claimed, as if its link had been opened at
//! Doubleword), `/demo/sweep` and `/demo/later?hours=N` play the rest. Any post address is
//! accepted as demo's own. The claim links on the page point at the real Doubleword, where the
//! demo's codes do not exist.

use axum::extract::{Query, State};
use axum::routing::post;
use cedar_share::config::Config;
use cedar_share::fakes::{FakeDoubleword, FakeGitHub};
use cedar_share::program::Program;
use cedar_share::x::{Post, X};
use cedar_share::{router, AppState};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

/// Every post exists, is demo's, and links to the share page with demo's code.
struct AnyPost(Arc<OnceLock<Arc<Program>>>);

#[async_trait::async_trait]
impl X for AnyPost {
    async fn post(&self, handle: &str, _id: &str) -> Post {
        let me = self.0.get().unwrap().me(1).await.unwrap();
        Post::Found {
            handle: handle.into(),
            links: vec![me["link"].as_str().unwrap_or_default().to_string()],
        }
    }
}

#[derive(Clone)]
struct Demo {
    p: Arc<Program>,
    gh: Arc<FakeGitHub>,
    dw: Arc<FakeDoubleword>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let site =
        std::env::var("DEMO_SITE").unwrap_or_else(|_| "http://localhost:8000/share.html".into());
    let pairs = [
        (
            "SHARE_SECRET",
            "demo demo demo demo demo demo demo demo".to_string(),
        ),
        ("SHARE_SITE_URL", site),
        ("SHARE_PUBLIC_URL", "http://127.0.0.1:8091".to_string()),
        ("SHARE_GITHUB_CLIENT_ID", "demo".to_string()),
        ("SHARE_GITHUB_CLIENT_SECRET", "demo".to_string()),
        ("SHARE_DOUBLEWORD_KEY", "demo".to_string()),
        ("SHARE_DB", ":memory:".to_string()),
        ("SHARE_SWEEP_MINUTES", "0".to_string()),
    ];
    let cfg = Config::from_lookup(|k| pairs.iter().find(|p| p.0 == k).map(|p| p.1.clone()))?;
    let gh = Arc::new(FakeGitHub::default());
    let dw = Arc::new(FakeDoubleword::default());
    *gh.callback.lock().unwrap() = format!("{}/v1/auth/github/callback", cfg.public_url);
    gh.add(1, "demo", 0);
    for (i, name) in ["ada", "grace", "linus", "margaret", "dennis"]
        .iter()
        .enumerate()
    {
        gh.add(10 + i as i64, name, 0);
    }
    let bind = cfg.bind_addr;
    let slot = Arc::new(OnceLock::new());
    let p = Arc::new(
        Program::open(cfg, gh.clone(), Arc::new(AnyPost(slot.clone())), dw.clone()).await?,
    );
    let _ = slot.set(p.clone());
    let demo = Demo {
        p: p.clone(),
        gh,
        dw,
    };
    let extra = axum::Router::new()
        .route(
            "/demo/star",
            post(|State(d): State<Demo>| async move {
                d.gh.stars.lock().unwrap().insert(1, d.p.now());
            }),
        )
        .route(
            "/demo/unstar",
            post(|State(d): State<Demo>| async move {
                d.gh.stars.lock().unwrap().remove(&1);
            }),
        )
        .route(
            "/demo/friend",
            post(|State(d): State<Demo>| async move {
                // The next seeded friend who has not joined signs in through demo's link and stars.
                let code =
                    d.p.me(1)
                        .await
                        .ok()
                        .and_then(|m| m["code"].as_str().map(String::from))
                        .unwrap_or_default();
                for id in 10..15 {
                    let user =
                        d.gh.users
                            .lock()
                            .unwrap()
                            .values()
                            .find(|u| u.id == id)
                            .cloned()
                            .unwrap();
                    if d.gh.stars.lock().unwrap().contains_key(&id) {
                        continue;
                    }
                    d.p.sign_in_as(&user, Some(&code)).await.ok();
                    d.gh.stars.lock().unwrap().insert(id, d.p.now());
                    d.p.check_star(id).await.ok();
                    return user.login;
                }
                String::new()
            }),
        )
        .route(
            "/demo/claim",
            post(|State(d): State<Demo>| async move {
                let codes: Vec<String> =
                    d.dw.vouchers
                        .lock()
                        .unwrap()
                        .iter()
                        .map(|v| v.code.clone())
                        .collect();
                codes.iter().filter(|c| d.dw.claim(c)).count().to_string()
            }),
        )
        .route(
            "/demo/sweep",
            post(|State(d): State<Demo>| async move {
                d.p.sweep()
                    .await
                    .map(|v| v.to_string())
                    .unwrap_or_else(|e| e.to_string())
            }),
        )
        .route(
            "/demo/later",
            post(
                |State(d): State<Demo>, Query(q): Query<HashMap<String, i64>>| async move {
                    d.p.clock_shift.fetch_add(
                        q.get("hours").copied().unwrap_or(1) * 3600,
                        Ordering::Relaxed,
                    );
                },
            ),
        )
        .with_state(demo);
    let listener = tokio::net::TcpListener::bind(bind).await?;
    println!("demo service on http://{bind}");
    axum::serve(
        listener,
        router(AppState::new(p))
            .merge(extra)
            .into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}
