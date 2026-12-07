//! The HTTP API the share page calls.
//!
//! | Route | |
//! | --- | --- |
//! | `GET /v1/campaign` | What the program gives, and whether it still does. Public. |
//! | `GET /v1/auth/github?r=<code>` | Start signing in with GitHub (`r`: whose link brought the visitor). |
//! | `GET /v1/auth/github/callback` | GitHub returns here; the visitor goes back to the page with `#session=…`. |
//! | `GET /v1/me` | The signed-in account: star, post, credits, friends, link. |
//! | `DELETE /v1/me` | Delete the account and everything kept about it (see `Program::delete_account`). |
//! | `POST /v1/me/star` | Look for the star now. |
//! | `POST /v1/me/post` `{url}` | Claim a post on X. |
//! | `POST /v1/me/friends` `{login}`, `DELETE /v1/me/friends/{login}` | Name a friend, take one off. |
//! | `GET /v1/me/key` | The Doubleword API key. |
//! | `POST /v1/signout` | End the session. |
//!
//! Everything under `/v1/me` wants `Authorization: Bearer <session>`. Refusals are JSON
//! `{code}`. Only the share page's origin may call from a browser.

use crate::program::{valid_code, Program, Refused};
use crate::ratelimit::RateLimit;
use axum::extract::{ConnectInfo, FromRequestParts, Path, Query, Request, State};
use axum::http::header::{self, HeaderMap, HeaderValue};
use axum::http::request::Parts;
use axum::http::{Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Sha256;
use std::net::SocketAddr;
use std::sync::Arc;
use subtle::ConstantTimeEq;

/// Where the keys this program hands out are used.
const INFERENCE_URL: &str = "https://api.doubleword.ai/v1";
const STATE_COOKIE: &str = "cedar_share_state";
const STATE_SECONDS: i64 = 600;

#[derive(Clone)]
pub struct AppState {
    pub program: Arc<Program>,
    by_ip: Arc<RateLimit>,
    /// Star and post checks reach GitHub and X: a few a minute per account.
    by_account: Arc<RateLimit>,
}

impl AppState {
    pub fn new(program: Arc<Program>) -> Self {
        let per_minute = program.cfg.ip_per_minute;
        AppState {
            program,
            by_ip: Arc::new(RateLimit::new(per_minute)),
            by_account: Arc::new(RateLimit::new(6)),
        }
    }
}

pub struct ApiError(StatusCode, &'static str);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "code": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        tracing::error!("request failed: {e:#}");
        ApiError(StatusCode::BAD_GATEWAY, "unavailable")
    }
}

impl From<Refused> for ApiError {
    fn from(r: Refused) -> Self {
        ApiError(StatusCode::CONFLICT, r.0)
    }
}

type Api<T> = Result<T, ApiError>;

/// The signed-in account, from the session in `Authorization`.
pub struct Session {
    account: i64,
    token: String,
}

impl FromRequestParts<AppState> for Session {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .unwrap_or("");
        if token.len() != 64 {
            return Err(ApiError(StatusCode::UNAUTHORIZED, "signed_out"));
        }
        match state.program.session(token).await? {
            Some(account) => Ok(Session {
                account,
                token: token.to_string(),
            }),
            None => Err(ApiError(StatusCode::UNAUTHORIZED, "signed_out")),
        }
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/v1/campaign", get(campaign))
        .route("/v1/auth/github", get(auth_start))
        .route("/v1/auth/github/callback", get(auth_callback))
        .route("/v1/me", get(me).delete(delete_me))
        .route("/v1/me/star", post(star))
        .route("/v1/me/post", post(claim_post))
        .route("/v1/me/friends", post(add_friend))
        .route("/v1/me/friends/{login}", delete(remove_friend))
        .route("/v1/me/key", get(key))
        .route("/v1/signout", post(sign_out))
        .route("/healthz", get(|| async { "ok" }))
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .with_state(state)
}

/// The rate limit per client address, and the cross-origin answer for the share page only.
async fn guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    // The last `X-Forwarded-For` entry is what the front end (Cloud Run, a load balancer) saw.
    let client = req
        .headers()
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .map(|s| s.trim().to_string())
        .or_else(|| {
            req.extensions()
                .get::<ConnectInfo<SocketAddr>>()
                .map(|c| c.0.ip().to_string())
        })
        .unwrap_or_else(|| "unknown".into());
    let mut resp = if req.method() == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else if !state.by_ip.allow(&client) {
        ApiError(StatusCode::TOO_MANY_REQUESTS, "rate_limited").into_response()
    } else {
        next.run(req).await
    };
    let h = resp.headers_mut();
    if let Ok(origin) = HeaderValue::from_str(&state.program.cfg.site_origin()) {
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    }
    h.insert(header::VARY, HeaderValue::from_static("Origin"));
    h.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, DELETE"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("Authorization, Content-Type"),
    );
    h.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

async fn campaign(State(s): State<AppState>) -> Api<Json<Value>> {
    Ok(Json(s.program.campaign().await?))
}

// ----- signing in -----

fn sign(secret: &[u8], text: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("any key length");
    mac.update(b"cedar-share sign-in state\0");
    mac.update(text.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

#[derive(Deserialize)]
struct StartQuery {
    r: Option<String>,
}

/// Send the visitor to GitHub. The state names a nonce this browser also holds in a cookie, so
/// a sign-in can only be finished by the browser that started it.
async fn auth_start(State(s): State<AppState>, Query(q): Query<StartQuery>) -> Response {
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let r = q.r.filter(|r| valid_code(r)).unwrap_or_default();
    let body = format!("{nonce}.{}.{r}", s.program.now());
    let state = format!("{body}.{}", sign(&s.program.cfg.secret, &body));
    let secure = if s.program.cfg.public_url.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    let cookie = format!("{STATE_COOKIE}={nonce}; Path=/v1/auth; Max-Age={STATE_SECONDS}; HttpOnly; SameSite=Lax{secure}");
    (
        [(header::SET_COOKIE, cookie)],
        Redirect::to(&s.program.authorize_url(&state)),
    )
        .into_response()
}

#[derive(Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
}

async fn auth_callback(
    State(s): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<CallbackQuery>,
) -> Response {
    let site = s
        .program
        .cfg
        .site_url
        .split('#')
        .next()
        .unwrap_or_default()
        .to_string();
    let back = |fragment: String| {
        let clear = format!("{STATE_COOKIE}=; Path=/v1/auth; Max-Age=0; HttpOnly; SameSite=Lax");
        (
            [(header::SET_COOKIE, clear)],
            Redirect::to(&format!("{site}#{fragment}")),
        )
            .into_response()
    };
    let (Some(code), Some(state)) = (q.code, q.state) else {
        return back("error=signin_cancelled".into());
    };
    let parts: Vec<&str> = state.split('.').collect();
    let [nonce, at, r, sig] = parts[..] else {
        return back("error=signin_failed".into());
    };
    let body = format!("{nonce}.{at}.{r}");
    let cookie = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| {
            kv.trim()
                .strip_prefix(&format!("{STATE_COOKIE}="))
                .map(str::to_string)
        })
        .unwrap_or_default();
    let fresh = at
        .parse::<i64>()
        .is_ok_and(|t| (0..=STATE_SECONDS).contains(&(s.program.now() - t)));
    let signed: bool = sign(&s.program.cfg.secret, &body)
        .as_bytes()
        .ct_eq(sig.as_bytes())
        .into();
    let same_browser: bool =
        !cookie.is_empty() && bool::from(cookie.as_bytes().ct_eq(nonce.as_bytes()));
    if !(fresh && signed && same_browser) {
        return back("error=signin_failed".into());
    }
    match s
        .program
        .sign_in(&code, Some(r).filter(|r| !r.is_empty()))
        .await
    {
        Ok(Ok(token)) => back(format!("session={token}")),
        Ok(Err(Refused(code))) => back(format!("error={code}")),
        Err(e) => {
            tracing::warn!("sign-in failed: {e:#}");
            back("error=signin_failed".into())
        }
    }
}

async fn sign_out(State(s): State<AppState>, session: Session) -> Api<StatusCode> {
    s.program.sign_out(&session.token).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ----- the account -----

async fn me(State(s): State<AppState>, session: Session) -> Api<Json<Value>> {
    Ok(Json(s.program.me(session.account).await?))
}

async fn delete_me(State(s): State<AppState>, session: Session) -> Api<StatusCode> {
    s.program.delete_account(session.account).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn slow_down(s: &AppState, session: &Session) -> Api<()> {
    if s.by_account.allow(&format!("account:{}", session.account)) {
        Ok(())
    } else {
        Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "rate_limited"))
    }
}

async fn star(State(s): State<AppState>, session: Session) -> Api<Json<Value>> {
    slow_down(&s, &session)?;
    let found = s.program.check_star(session.account).await?;
    let mut view = s.program.me(session.account).await?;
    view["star_found"] = json!(found);
    Ok(Json(view))
}

#[derive(Deserialize)]
struct PostBody {
    url: String,
}

async fn claim_post(
    State(s): State<AppState>,
    session: Session,
    Json(body): Json<PostBody>,
) -> Api<Json<Value>> {
    slow_down(&s, &session)?;
    s.program.submit_post(session.account, &body.url).await??;
    Ok(Json(s.program.me(session.account).await?))
}

#[derive(Deserialize)]
struct FriendBody {
    login: String,
}

async fn add_friend(
    State(s): State<AppState>,
    session: Session,
    Json(body): Json<FriendBody>,
) -> Api<Json<Value>> {
    slow_down(&s, &session)?;
    s.program.nominate(session.account, &body.login).await??;
    Ok(Json(s.program.me(session.account).await?))
}

async fn remove_friend(
    State(s): State<AppState>,
    session: Session,
    Path(login): Path<String>,
) -> Api<Json<Value>> {
    s.program
        .remove_nomination(session.account, &login)
        .await??;
    Ok(Json(s.program.me(session.account).await?))
}

async fn key(State(s): State<AppState>, session: Session) -> Api<Json<Value>> {
    let key = s.program.key(session.account).await??;
    Ok(Json(json!({ "key": key, "base_url": INFERENCE_URL })))
}
