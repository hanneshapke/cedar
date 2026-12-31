//! Signing cedar in to an MCP server that asks for OAuth, as the MCP authorization spec says: the
//! server names its authorization server (RFC 9728), whose metadata cedar reads (RFC 8414, or
//! OpenID Connect discovery); an admin approves in their browser a request made with PKCE (S256)
//! and the server named as the token's resource (RFC 8707); cedar trades the code for tokens,
//! keeps them encrypted, and renews the access token as it expires ([`OAuthAuth`]).
//!
//! The client is one the admin registered with the authorization server (its id, the server's
//! issuer, and its secret when it has one): cedar signs in only with that authorization server,
//! which the MCP server must name. The browser comes back to a redirect URI the caller gives.

use super::auth::to_the_end;
use super::{cut, McpAuth, Prepared, AUTH_TIMEOUT};
use crate::secrets::{self, SecretStore};
use crate::store::now_ms;
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use base64::Engine;
use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::OsRng;
use futures_util::StreamExt;
use reqwest::header::{HeaderName, HeaderValue, ACCEPT, CONTENT_TYPE, WWW_AUTHENTICATE};
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Renew the access token this long before it expires.
const EXPIRY_MARGIN_MS: i64 = 60_000;
/// The most a metadata document or a token answer may weigh.
const MAX_DOCUMENT_BYTES: usize = 256 * 1024;
/// The longest scope an admin may give.
const MAX_SCOPE_LEN: usize = 1000;

/// The client cedar is at the authorization server, as the admin registered it.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthClient {
    pub id: String,
    /// None for a public client, which proves itself with PKCE alone.
    pub secret: Option<String>,
    /// The authorization server the client is registered with: the only one cedar signs in to as
    /// this client, so its secret goes nowhere else (see [`issuer`]).
    pub issuer: String,
    /// What signing in asks for (see [`scope`]). None: what the server names.
    pub scope: Option<String>,
}

impl std::fmt::Debug for OAuthClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The secret is never printed.
        f.debug_struct("OAuthClient")
            .field("id", &self.id)
            .field("secret", &self.secret.as_ref().map(|_| "…"))
            .field("issuer", &self.issuer)
            .field("scope", &self.scope)
            .finish()
    }
}

/// An authorization server's issuer as an admin gives it (RFC 8414 §2): https, or http where
/// private addresses are allowed, with no user name, query or fragment.
pub fn issuer(raw: &str, allow_private: bool) -> Result<String, String> {
    let url = endpoint(Some(raw), "issuer", allow_private)?;
    if url.query().is_some() || url.fragment().is_some() {
        return Err("the authorization server's issuer has no query or fragment".into());
    }
    Ok(raw.to_string())
}

/// A scope as an admin gives it (RFC 6749 §3.3): names separated by spaces. None when it has none.
pub fn scope(raw: &str) -> Result<Option<String>, String> {
    let names: Vec<&str> = raw.split_whitespace().collect();
    let allowed = |c: char| matches!(c, '!' | '#'..='[' | ']'..='~');
    if raw.len() > MAX_SCOPE_LEN || !names.iter().all(|n| n.chars().all(allowed)) {
        return Err(format!(
            "oauth.scope must be at most {MAX_SCOPE_LEN} characters: names separated by spaces, without accents, double quotes or backslashes"
        ));
    }
    Ok((!names.is_empty()).then(|| names.join(" ")))
}

/// What cedar keeps of a sign-in, encrypted (see [`secrets::mcp_oauth_tokens`]).
#[derive(Clone, Serialize, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Unix milliseconds, when the authorization server said.
    pub expires_at: Option<i64>,
    pub token_endpoint: String,
    /// What the tokens are for (RFC 8707), sent again when they are renewed.
    pub resource: String,
    pub client_id: String,
    /// The authorization server that gave them: they are renewed only as its client. Empty for
    /// tokens saved before it was noted, which are not renewed.
    #[serde(default)]
    pub issuer: String,
    /// The client secret goes in Basic authentication rather than in the form (see
    /// [`Pending::basic_auth`]).
    #[serde(default)]
    pub basic_auth: bool,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The tokens themselves are never printed.
        f.debug_struct("Tokens")
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| "…"))
            .field("expires_at", &self.expires_at)
            .field("token_endpoint", &self.token_endpoint)
            .field("resource", &self.resource)
            .field("client_id", &self.client_id)
            .field("issuer", &self.issuer)
            .field("basic_auth", &self.basic_auth)
            .finish_non_exhaustive()
    }
}

/// A sign-in under way: what finishing it needs, kept until the browser comes back.
#[derive(Clone)]
pub struct Pending {
    /// The server's URL when the sign-in started: the tokens are for it alone.
    pub server_url: String,
    pub redirect_uri: String,
    verifier: String,
    token_endpoint: String,
    /// The authorization server asked: the code goes back there only.
    pub issuer: String,
    /// The authorization server says it names itself in its answer (RFC 9207): it must.
    iss_required: bool,
    pub resource: String,
    pub client_id: String,
    /// The client's [`OAuthClient::scope`] when the sign-in started.
    pub scope: Option<String>,
    /// The client secret goes in Basic authentication: the token endpoint lists no way for a
    /// client to prove itself, so it takes that one (RFC 8414 §2), or lists it and not the form.
    basic_auth: bool,
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The PKCE verifier is never printed.
        f.debug_struct("Pending")
            .field("server_url", &self.server_url)
            .field("redirect_uri", &self.redirect_uri)
            .field("token_endpoint", &self.token_endpoint)
            .field("issuer", &self.issuer)
            .field("iss_required", &self.iss_required)
            .field("resource", &self.resource)
            .field("client_id", &self.client_id)
            .field("scope", &self.scope)
            .field("basic_auth", &self.basic_auth)
            .finish_non_exhaustive()
    }
}

/// Where to send the admin's browser, and what finishing needs.
pub struct SignIn {
    pub url: String,
    pub pending: Pending,
}

fn random_b64(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    OsRng.fill_bytes(&mut buf);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf)
}

/// A state no one can guess, that names the server it signs in to: `<server>.<random>`.
pub fn new_state(server: &str) -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    format!("{server}.{}", hex::encode(bytes))
}

/// The server a state was made for (see [`new_state`]).
pub fn state_server(state: &str) -> Option<&str> {
    state.split_once('.').map(|(server, _)| server)
}

/// The parameters of a `Bearer` challenge (RFC 6750 §3): `resource_metadata`, `scope`, `error`…
pub fn challenge_params(header: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(rest) = header.trim().strip_prefix("Bearer").or_else(|| header.trim().strip_prefix("bearer")) else {
        return out;
    };
    let mut s = rest.trim_start();
    while !s.is_empty() {
        let Some((name, after)) = s.split_once('=') else { break };
        let name = name.trim().trim_start_matches(',').trim().to_ascii_lowercase();
        let after = after.trim_start();
        let (value, next) = if let Some(quoted) = after.strip_prefix('"') {
            // A quoted string: up to the next quote not escaped.
            let mut value = String::new();
            let mut chars = quoted.char_indices();
            let mut end = quoted.len();
            while let Some((i, c)) = chars.next() {
                match c {
                    '\\' => {
                        if let Some((_, escaped)) = chars.next() {
                            value.push(escaped);
                        }
                    }
                    '"' => {
                        end = i + 1;
                        break;
                    }
                    c => value.push(c),
                }
            }
            (value, &quoted[end.min(quoted.len())..])
        } else {
            let end = after.find(',').unwrap_or(after.len());
            (after[..end].trim().to_string(), &after[end..])
        };
        if !name.is_empty() {
            out.insert(name, value);
        }
        s = next.trim_start().trim_start_matches(',').trim_start();
    }
    out
}

/// The URLs of a resource's metadata (RFC 9728 §3.1): with the server's path inserted after the
/// well-known prefix, then at the root.
fn resource_metadata_urls(server: &Url) -> Vec<Url> {
    let mut out = Vec::new();
    let path = server.path().trim_end_matches('/');
    let mut at = |p: String| {
        let mut u = server.clone();
        u.set_path(&p);
        u.set_query(None);
        u.set_fragment(None);
        out.push(u);
    };
    if !path.is_empty() {
        at(format!("/.well-known/oauth-protected-resource{path}"));
    }
    at("/.well-known/oauth-protected-resource".into());
    out
}

/// The URLs of an authorization server's metadata, in the order the MCP spec gives: RFC 8414,
/// then OpenID Connect discovery (path inserted, then appended).
fn server_metadata_urls(issuer: &Url) -> Vec<Url> {
    let path = issuer.path().trim_end_matches('/').to_string();
    let with = |p: String| {
        let mut u = issuer.clone();
        u.set_path(&p);
        u.set_query(None);
        u.set_fragment(None);
        u
    };
    if path.is_empty() {
        vec![
            with("/.well-known/oauth-authorization-server".into()),
            with("/.well-known/openid-configuration".into()),
        ]
    } else {
        vec![
            with(format!("/.well-known/oauth-authorization-server{path}")),
            with(format!("/.well-known/openid-configuration{path}")),
            with(format!("{path}/.well-known/openid-configuration")),
        ]
    }
}

/// Two URLs that name the same thing, give or take a trailing slash.
fn same_url(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// An http(s) URL. A URL a server names is checked with this before its origin is looked at: the
/// origin of a `blob:` URL is that of the URL inside it, as deep as they nest, and `url` before
/// 2.5.9 runs out of stack on a deep one (RUSTSEC-2026-0592).
fn web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// Whether `resource` is the server at `server`, or one its URL is under (RFC 9728 §3.3).
fn covers(resource: &str, server: &Url) -> bool {
    let Ok(named) = Url::parse(resource) else { return false };
    if !web(&named) {
        return false;
    }
    let (np, sp) = (named.path().trim_end_matches('/'), server.path().trim_end_matches('/'));
    let under = named.origin() == server.origin() && (np.is_empty() || sp == np || sp.starts_with(&format!("{np}/")));
    same_url(resource, server.as_str()) || under
}

/// An endpoint the metadata names: https, or http where private addresses are allowed, and no
/// private address given as an IP where they aren't.
fn endpoint(raw: Option<&str>, what: &str, allow_private: bool) -> Result<Url, String> {
    let raw = raw.ok_or_else(|| format!("the authorization server's metadata has no {what}"))?;
    let url = Url::parse(raw).map_err(|_| format!("the authorization server's {what} is not a URL"))?;
    match url.scheme() {
        "https" => {}
        "http" if allow_private => {}
        _ => return Err(format!("the authorization server's {what} must use https")),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(format!("the authorization server's {what} carries a user name"));
    }
    let host = url.host_str().ok_or_else(|| format!("the authorization server's {what} has no host"))?;
    super::validate::ip_literal(host, allow_private).map_err(|e| format!("the authorization server's {what}: {e}"))?;
    Ok(url)
}

/// A JSON document, or None when the answer is not one (an error, or a page: some servers answer
/// an unknown well-known URL with their home page).
async fn json_document(http: &reqwest::Client, url: &Url) -> Result<Option<Value>, String> {
    let request = http.get(url.as_str()).header(ACCEPT, "application/json").timeout(AUTH_TIMEOUT);
    let (resp, mut record) = cedar_egress::send_streamed("MCP sign-in", request)
        .await
        .map_err(|e| format!("could not read {url}: {}", super::without_url(e)))?;
    let json = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/json"));
    if !resp.status().is_success() || !json {
        return Ok(None);
    }
    let body = bounded(resp).await?;
    record.body(&body);
    Ok(serde_json::from_slice::<Value>(&body).ok().filter(Value::is_object))
}

/// The body, refused once it passes [`MAX_DOCUMENT_BYTES`]. The requests of a sign-in are recorded
/// with `cedar_egress::send_streamed` because of it: `cedar_egress::send` reads a body whole.
async fn bounded(resp: reqwest::Response) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut s = resp.bytes_stream();
    while let Some(chunk) = s.next().await {
        let chunk = chunk.map_err(super::without_url)?;
        if out.len() + chunk.len() > MAX_DOCUMENT_BYTES {
            return Err("the authorization server's answer is too large".into());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// What the server answers a request without a token: the parameters of its challenge.
async fn challenge(http: &reqwest::Client, server: &Url) -> HashMap<String, String> {
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
    let request = http
        .post(server.as_str())
        .header(ACCEPT, "application/json, text/event-stream")
        .json(&ping)
        .timeout(AUTH_TIMEOUT);
    let Ok((resp, _)) = cedar_egress::send_streamed("MCP sign-in", request).await else {
        return HashMap::new();
    };
    if resp.status() != StatusCode::UNAUTHORIZED {
        return HashMap::new();
    }
    resp.headers()
        .get_all(WWW_AUTHENTICATE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(challenge_params)
        .find(|p| !p.is_empty())
        .unwrap_or_default()
}

/// Start signing in to the server at `server_url`: find its authorization server, check it takes
/// PKCE, and make the link the admin's browser goes to. `state` comes back with the code. With a
/// scope, the client asks for that one, whatever the server names.
pub async fn begin(
    http: &reqwest::Client,
    server_url: &str,
    client: &OAuthClient,
    redirect_uri: &str,
    state: &str,
    allow_private: bool,
) -> Result<SignIn, String> {
    let server = Url::parse(server_url).map_err(|_| "the server's URL is not valid".to_string())?;
    let asked = challenge(http, &server).await;

    // The resource's metadata: where its challenge says, else at the well-known URLs.
    let mut candidates = Vec::new();
    if let Some(given) = asked.get("resource_metadata") {
        let url = Url::parse(given).map_err(|_| "the server's challenge names metadata that is not a URL".to_string())?;
        if !web(&url) {
            return Err("the server's challenge names metadata that is not an http(s) URL".into());
        }
        if url.origin() != server.origin() {
            return Err("the server's challenge names metadata on another host".into());
        }
        candidates.push(url);
    } else {
        candidates = resource_metadata_urls(&server);
    }
    let mut metadata = None;
    for url in &candidates {
        if let Some(doc) = json_document(http, url).await? {
            metadata = Some(doc);
            break;
        }
    }
    let metadata = metadata.ok_or("the server does not say where to sign in (no OAuth protected resource metadata)")?;
    // RFC 9728 §3.3: the metadata is for this server, or for one its URL is under.
    let resource = match metadata["resource"].as_str() {
        Some(r) => {
            Url::parse(r).map_err(|_| "the server's metadata names a resource that is not a URL".to_string())?;
            if !covers(r, &server) {
                return Err(format!("the server's metadata is for another resource ({r})"));
            }
            r.to_string()
        }
        None => server.to_string(),
    };
    let named: Vec<&str> =
        metadata["authorization_servers"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    if named.is_empty() {
        return Err("the server's metadata names no authorization server".into());
    }
    // The client and its secret are the authorization server's the admin named: a server that
    // names only others gets neither. An issuer is compared as a string (RFC 8414 §2), trailing
    // slash and all.
    let issuer = named.iter().copied().find(|i| *i == client.issuer).ok_or_else(|| {
        format!(
            "the server names {} to sign in with, not {}, where the OAuth client is registered",
            named.join(", "),
            client.issuer
        )
    })?;
    let issuer_url = endpoint(Some(issuer), "address", allow_private)?;

    let mut found = None;
    for url in server_metadata_urls(&issuer_url) {
        if let Some(doc) = json_document(http, &url).await? {
            found = Some(doc);
            break;
        }
    }
    let auth = found.ok_or_else(|| format!("the authorization server {issuer} publishes no metadata"))?;
    // RFC 8414 §3.3: the metadata must be the issuer's own, its issuer identical.
    if auth["issuer"].as_str() != Some(issuer) {
        return Err(format!("the metadata found for {issuer} is another issuer's"));
    }
    // The MCP spec: no PKCE (S256), no sign-in.
    let s256 = auth["code_challenge_methods_supported"]
        .as_array()
        .is_some_and(|m| m.iter().any(|v| v == "S256"));
    if !s256 {
        return Err(format!("the authorization server {issuer} does not support PKCE with S256, which signing in requires"));
    }
    let authorization_endpoint = endpoint(auth["authorization_endpoint"].as_str(), "authorization endpoint", allow_private)?;
    let token_endpoint = endpoint(auth["token_endpoint"].as_str(), "token endpoint", allow_private)?;
    // How the client secret goes: in Basic authentication when the token endpoint lists no way
    // (RFC 8414 §2: then it takes client_secret_basic), or lists it and not the form; in the form
    // otherwise.
    let methods: Vec<&str> = auth["token_endpoint_auth_methods_supported"]
        .as_array()
        .map(|m| m.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let basic_auth = methods.is_empty() || (methods.contains(&"client_secret_basic") && !methods.contains(&"client_secret_post"));

    // The client's scope, else the one the challenge named, else every scope the server lists, else
    // none.
    let scope = client.scope.clone().or_else(|| asked.get("scope").cloned()).filter(|s| !s.trim().is_empty()).or_else(|| {
        let all: Vec<&str> = metadata["scopes_supported"].as_array()?.iter().filter_map(Value::as_str).collect();
        (!all.is_empty()).then(|| all.join(" "))
    });

    let verifier = random_b64(32);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = authorization_endpoint;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", &client.id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", state)
            .append_pair("resource", &resource);
        if let Some(scope) = &scope {
            q.append_pair("scope", scope);
            // OpenID Connect Core §11: access that outlasts the person's session is asked for with
            // their consent, or the authorization server may leave it out.
            if scope.split_whitespace().any(|name| name == "offline_access") {
                q.append_pair("prompt", "consent");
            }
        }
    }
    Ok(SignIn {
        url: url.into(),
        pending: Pending {
            server_url: server_url.into(),
            redirect_uri: redirect_uri.into(),
            verifier,
            token_endpoint: token_endpoint.into(),
            issuer: issuer.into(),
            iss_required: auth["authorization_response_iss_parameter_supported"] == true,
            resource,
            client_id: client.id.clone(),
            scope: client.scope.clone(),
            basic_auth,
        },
    })
}

#[derive(Deserialize)]
struct TokenAnswer {
    access_token: String,
    token_type: Option<String>,
    /// Seconds, as a number or, from some servers, a string.
    expires_in: Option<Value>,
    refresh_token: Option<String>,
}

/// The client as it proves itself at the token endpoint: its ID, and its secret if it has one,
/// in Basic authentication or in the form.
struct Credentials<'a> {
    id: &'a str,
    secret: Option<&'a str>,
    basic: bool,
}

/// `application/x-www-form-urlencoded` (RFC 6749 Appendix B), as a client ID and secret are
/// written before they go into Basic authentication.
fn form_encoded(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// One request to the token endpoint, its answer as [`Tokens`], with what else it says (never a
/// token). A refusal of the grant is `Refused`, so a refresh token the server no longer takes can
/// be forgotten, and one of the client `ClientRefused`; any other error, such as a request put off
/// (429), is worth trying again.
async fn token_request(
    http: &reqwest::Client,
    endpoint: &str,
    form: &[(&str, &str)],
    keep: Option<&Tokens>,
    resource: &str,
    client: Credentials<'_>,
    issuer: &str,
) -> Result<(Tokens, Value), TokenError> {
    let mut form = form.to_vec();
    let mut request = http.post(endpoint).header(ACCEPT, "application/json");
    match (client.secret, client.basic) {
        // RFC 6749 §2.3.1: in Basic authentication, the ID and the secret form-urlencoded first.
        (Some(secret), true) => request = request.basic_auth(form_encoded(client.id), Some(form_encoded(secret))),
        (Some(secret), false) => form.extend([("client_id", client.id), ("client_secret", secret)]),
        // A public client gives its ID alone.
        (None, _) => form.push(("client_id", client.id)),
    }
    let (resp, mut record) = cedar_egress::send_streamed("MCP sign-in", request.form(&form).timeout(AUTH_TIMEOUT))
        .await
        .map_err(|e| TokenError::Unreachable(format!("could not reach the authorization server: {}", super::without_url(e))))?;
    let status = resp.status();
    let body = bounded(resp).await.map_err(TokenError::Unreachable)?;
    record.body(&body);
    if !status.is_success() {
        let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let why = v["error_description"].as_str().or(v["error"].as_str()).map(cut).unwrap_or_else(|| cut(&String::from_utf8_lossy(&body)));
        let message = format!("the authorization server refused ({status}): {why}");
        // RFC 6749 §5.2: the grant or the client is no good, answered with 400, or 401 for a client.
        let refused = matches!(status, StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED);
        return Err(match v["error"].as_str() {
            Some("invalid_grant") if refused => TokenError::Refused(message),
            Some("invalid_client") if refused => TokenError::ClientRefused(message),
            _ => TokenError::Unreachable(message),
        });
    }
    let mut said: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    // Slack refuses with a success status: `{"ok": false, "error": "..."}`.
    if said["ok"] == false {
        let why = said["error"].as_str().unwrap_or("no reason given");
        let message = format!("the authorization server refused: {}", cut(why));
        return Err(match why {
            "invalid_grant" | "invalid_refresh_token" | "invalid_code" | "code_already_used" | "code_expired"
            | "token_revoked" | "token_expired" | "account_inactive" => TokenError::Refused(message),
            "invalid_client" | "invalid_client_id" | "bad_client_secret" => TokenError::ClientRefused(message),
            _ => TokenError::Declined(message),
        });
    }
    let answer: TokenAnswer = serde_json::from_value(said.clone())
        .map_err(|_| TokenError::Unreachable("the authorization server's answer has no access token".into()))?;
    if answer.token_type.as_deref().is_some_and(|t| !t.eq_ignore_ascii_case("bearer")) {
        // Neither the grant nor the client was refused: the refresh token is kept.
        return Err(TokenError::Unreachable("the authorization server gave a token that is not a bearer token".into()));
    }
    if let Some(said) = said.as_object_mut() {
        said.retain(|k, _| !k.ends_with("token"));
    }
    let tokens = Tokens {
        access_token: answer.access_token,
        // RFC 6749 §6: a renewal that gives no new refresh token leaves the old one valid.
        refresh_token: answer.refresh_token.or_else(|| keep.and_then(|t| t.refresh_token.clone())),
        expires_at: answer
            .expires_in
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.trim().parse().ok()))
            .map(|s: i64| now_ms().saturating_add(s.max(0).saturating_mul(1000))),
        token_endpoint: endpoint.into(),
        resource: resource.into(),
        client_id: client.id.into(),
        issuer: issuer.into(),
        basic_auth: client.basic,
    };
    Ok((tokens, said))
}

#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    /// The authorization server refused the grant (`invalid_grant`): signing in again is the only
    /// way on.
    #[error("{0}")]
    Refused(String),
    /// It refused the client (`invalid_client`): its secret, most likely. Signing in again as it
    /// is won't do either.
    #[error("{0}")]
    ClientRefused(String),
    /// It answered, and refused for a reason of its own that says neither: worth trying later.
    #[error("{0}")]
    Declined(String),
    /// It could not be asked, put the request off, or did not answer properly: worth trying later.
    #[error("{0}")]
    Unreachable(String),
}

/// Finish a sign-in: the code the browser brought back, for tokens. `iss` is what the
/// authorization server said it was, when it said. With the tokens comes what else the answer says
/// (whose they are, say), never a token.
pub async fn finish(
    http: &reqwest::Client,
    pending: &Pending,
    code: &str,
    iss: Option<&str>,
    client: &OAuthClient,
) -> Result<(Tokens, Value), TokenError> {
    // RFC 9207 §2.4: an answer from another authorization server than the one asked is not used;
    // `iss` is compared as a string.
    match iss {
        Some(iss) if iss != pending.issuer => {
            return Err(TokenError::Refused("the sign-in came back from another authorization server than the one asked".into()))
        }
        None if pending.iss_required => {
            return Err(TokenError::Refused("the authorization server did not say who it is in its answer".into()))
        }
        _ => {}
    }
    let form = [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", pending.redirect_uri.as_str()),
        ("code_verifier", pending.verifier.as_str()),
        ("resource", pending.resource.as_str()),
    ];
    let credentials = Credentials { id: &client.id, secret: client.secret.as_deref(), basic: pending.basic_auth };
    token_request(http, &pending.token_endpoint, &form, None, &pending.resource, credentials, &pending.issuer).await
}

/// New tokens from the refresh token, for the same resource.
pub async fn renew(http: &reqwest::Client, tokens: &Tokens, client_secret: Option<&str>) -> Result<Tokens, TokenError> {
    let refresh = tokens.refresh_token.as_deref().ok_or_else(|| TokenError::Refused("there is no refresh token".into()))?;
    let form = [("grant_type", "refresh_token"), ("refresh_token", refresh), ("resource", tokens.resource.as_str())];
    let credentials = Credentials { id: &tokens.client_id, secret: client_secret, basic: tokens.basic_auth };
    let renewed = token_request(http, &tokens.token_endpoint, &form, Some(tokens), &tokens.resource, credentials, &tokens.issuer);
    renewed.await.map(|(tokens, _)| tokens)
}

/// The client an admin saved for a server, if it signs in with OAuth.
pub async fn saved_client(secrets: &SecretStore, server: &str) -> Result<Option<OAuthClient>> {
    let name = secrets::mcp_oauth_client(server);
    let Some(meta) = secrets.meta(&name).await? else { return Ok(None) };
    let id = meta["client_id"].as_str().ok_or_else(|| anyhow!("the OAuth client of {server} has no id"))?;
    let issuer = meta["issuer"].as_str().ok_or_else(|| anyhow!("the OAuth client of {server} has no issuer"))?;
    let scope = meta["scope"].as_str().map(String::from);
    let secret = secrets.get(&name).await?.filter(|s| !s.is_empty());
    Ok(Some(OAuthClient { id: id.into(), secret, issuer: issuer.into(), scope }))
}

pub async fn save_client(secrets: &SecretStore, server: &str, client: &OAuthClient) -> Result<()> {
    let meta = json!({ "client_id": client.id, "issuer": client.issuer, "scope": client.scope });
    secrets.put(&secrets::mcp_oauth_client(server), client.secret.as_deref().unwrap_or(""), &meta).await
}

/// The tokens saved under the secret `name`.
async fn saved_tokens(secrets: &SecretStore, name: &str) -> Result<Option<Tokens>> {
    match secrets.get(name).await? {
        Some(raw) => Ok(Some(serde_json::from_str(&raw)?)),
        None => Ok(None),
    }
}

pub async fn save_tokens(secrets: &SecretStore, server: &str, tokens: &Tokens) -> Result<()> {
    save_tokens_as(secrets, &secrets::mcp_oauth_tokens(server), tokens, Value::Null).await
}

/// Save the tokens of a sign-in under the secret `name`. `about` (an object, or null) says whose
/// they are, for people to see.
pub async fn save_tokens_as(secrets: &SecretStore, name: &str, tokens: &Tokens, about: Value) -> Result<()> {
    let mut meta = if about.is_object() { about } else { json!({}) };
    meta["expires_at"] = json!(tokens.expires_at);
    meta["renewable"] = json!(tokens.refresh_token.is_some());
    secrets.put(name, &serde_json::to_string(tokens)?, &meta).await
}

/// The access token of a server cedar signed in to, as `Authorization: Bearer`, renewed with the
/// refresh token when it is about to expire or the server refused it. Without tokens (not signed
/// in yet, or signed out) nothing is added, and the server refuses: an admin signs in again.
pub struct OAuthAuth {
    /// The server, or whose account it is, for the log.
    server: String,
    /// The secret the tokens are saved under.
    tokens: String,
    /// The URL this transport sends to: tokens asked for another one are not sent there.
    url: String,
    secrets: SecretStore,
    http: reqwest::Client,
    /// Headers the admin gave besides.
    extra: Vec<(HeaderName, HeaderValue)>,
    /// The server's lock ([`crate::mcp::McpRegistry::oauth_lock`]): one renewal at a time,
    /// whichever `OAuthAuth` of the server makes it.
    renewing: Arc<tokio::sync::Mutex<()>>,
    /// The access token the server refused last: renewed before the next request, and not sent
    /// meanwhile.
    refused: Mutex<Option<String>>,
    /// The same whatever the token: the client given with [`Self::as_client`] is to be tried.
    renew_first: AtomicBool,
    /// The client to renew as, when it is not the saved one (yet): see [`Self::as_client`] and
    /// [`Self::for_account`].
    client: Option<OAuthClient>,
    /// The authorization server refused that client: see [`Self::refused_client`].
    client_refused: AtomicBool,
}

impl OAuthAuth {
    pub fn new(
        server: &str,
        url: &str,
        secrets: SecretStore,
        http: reqwest::Client,
        extra: Vec<(HeaderName, HeaderValue)>,
        renewing: Arc<tokio::sync::Mutex<()>>,
    ) -> Self {
        Self {
            server: server.into(),
            tokens: secrets::mcp_oauth_tokens(server),
            url: url.into(),
            secrets,
            http,
            extra,
            renewing,
            refused: Mutex::new(None),
            renew_first: AtomicBool::new(false),
            client: None,
            client_refused: AtomicBool::new(false),
        }
    }

    /// One person's account at the server at `url`, whose tokens are saved under the secret `tokens`
    /// and given to `client`. `renewing` is the account's own lock.
    pub fn for_account(
        tokens: &str,
        url: &str,
        client: OAuthClient,
        secrets: SecretStore,
        http: reqwest::Client,
        renewing: Arc<tokio::sync::Mutex<()>>,
    ) -> Self {
        let auth = Self::new(tokens, url, secrets, http, Vec::new(), renewing);
        Self { tokens: tokens.into(), client: Some(client), ..auth }
    }

    /// Renew as `client` rather than the saved client: for a server being saved, whose new
    /// client secret is saved only once it answers. The first request renews, even with a token
    /// that still holds, so that the authorization server says now whether it takes the secret.
    pub fn as_client(mut self, client: OAuthClient) -> Self {
        self.client = Some(client);
        self.renew_first = AtomicBool::new(true);
        self
    }

    /// The authorization server refused the client given with [`Self::as_client`] (its secret,
    /// most likely): the save it came with is refused.
    pub fn refused_client(&self) -> bool {
        self.client_refused.load(Ordering::SeqCst)
    }

    /// The tokens saved for the server, if they are for this transport's URL.
    async fn tokens_for_url(&self) -> Result<Option<Tokens>> {
        let Some(tokens) = saved_tokens(&self.secrets, &self.tokens).await? else { return Ok(None) };
        // A transport left from before the server moved, with a call under way, gets none of the
        // tokens of a sign-in at its new address.
        if !Url::parse(&self.url).is_ok_and(|url| covers(&tokens.resource, &url)) {
            return Err(anyhow!("the OAuth sign-in is for another address of this server"));
        }
        Ok(Some(tokens))
    }

    /// The access token to send, renewed first when it is due and can be: what
    /// [`McpAuth::prepare`] makes ready. A request that gives up while it waits for its turn has
    /// nothing renewed.
    async fn access_token(self: Arc<Self>) -> Result<Option<String>> {
        let turn = tokio::time::timeout(AUTH_TIMEOUT, self.renewing.clone().lock_owned()).await;
        let Some(tokens) = self.tokens_for_url().await? else { return Ok(None) };
        let expired = tokens.expires_at.is_some_and(|at| at - EXPIRY_MARGIN_MS <= now_ms());
        if !(expired || self.withheld(&tokens)) || tokens.refresh_token.is_none() {
            return Ok(Some(tokens.access_token));
        }
        let Ok(turn) = turn else {
            return self.not_renewed(tokens, "another request's renewal of it takes too long");
        };
        to_the_end(async move {
            let _turn = turn;
            self.renewed(tokens).await
        })
        .await
    }

    /// Whether the access token of `tokens` is not sent, even before it expires: the server
    /// refused it, or the client given with [`Self::as_client`] is to be tried first.
    fn withheld(&self, tokens: &Tokens) -> bool {
        self.renew_first.load(Ordering::SeqCst)
            || self.refused.lock().unwrap().as_deref() == Some(tokens.access_token.as_str())
    }

    /// The access token to send in place of that of `tokens`, which can't be renewed for now.
    /// Renewed a minute early: until it expires, it is sent meanwhile, and a later request renews
    /// it. Not one the server has refused already, nor in place of a new client's answer.
    fn not_renewed(&self, tokens: Tokens, why: &str) -> Result<Option<String>> {
        if self.withheld(&tokens) || tokens.expires_at.is_none_or(|at| at <= now_ms()) {
            return Err(anyhow!("renewing the OAuth token: {why}"));
        }
        tracing::warn!(server = %self.server, error = ?why, "renewing an MCP server's OAuth token; the current one is used meanwhile");
        Ok(Some(tokens.access_token))
    }

    /// The access token of `tokens`, renewed.
    async fn renewed(&self, tokens: Tokens) -> Result<Option<String>> {
        let client = match &self.client {
            Some(client) => Some(client.clone()),
            None => saved_client(&self.secrets, &self.server).await?,
        };
        // The tokens are renewed only as the client they were given to, at the authorization
        // server that gave them: whatever happened meanwhile, its secret goes nowhere else.
        let Some(client) = client.filter(|c| c.id == tokens.client_id && c.issuer == tokens.issuer) else {
            tracing::warn!(server = %self.server, "an MCP server's OAuth tokens are not its client's; it has to be signed in to again");
            self.secrets.delete(&self.tokens).await?;
            return Ok(None);
        };
        match renew(&self.http, &tokens, client.secret.as_deref()).await {
            Ok(fresh) => {
                // Whose account it is stays noted.
                let about = self.secrets.meta(&self.tokens).await?.unwrap_or_default();
                save_tokens_as(&self.secrets, &self.tokens, &fresh, about).await?;
                self.renew_first.store(false, Ordering::SeqCst);
                // The new token may be the same one, which the server is asked about again.
                *self.refused.lock().unwrap() = None;
                tracing::info!(server = %self.server, "MCP server's OAuth token renewed");
                Ok(Some(fresh.access_token))
            }
            // A secret not saved yet may be the one at fault (a mistyped one): the save it comes
            // with is refused, and the sign-in stays as it was.
            Err(TokenError::ClientRefused(why)) if self.client.is_some() => {
                self.client_refused.store(true, Ordering::SeqCst);
                Err(anyhow!("renewing the OAuth token: {why}"))
            }
            // A refresh token that is no good is no good whatever the secret.
            Err(TokenError::Refused(why) | TokenError::ClientRefused(why)) => {
                // The refresh token is no good any more: only signing in again helps.
                // `?`: what the authorization server says may run over several lines.
                tracing::warn!(server = %self.server, error = ?why, "an MCP server's OAuth sign-in has ended; it has to be signed in to again");
                self.secrets.delete(&self.tokens).await?;
                Ok(None)
            }
            Err(TokenError::Declined(why) | TokenError::Unreachable(why)) => self.not_renewed(tokens, &why),
        }
    }
}

#[async_trait]
impl McpAuth for OAuthAuth {
    async fn prepare(self: Arc<Self>) -> Result<Prepared> {
        let token = self.clone().access_token().await?;
        Prepared::new(self.extra.clone(), token)
    }

    async fn invalidate(&self, prepared: &Prepared) -> bool {
        // Read without the lock: a renewal under way replaces the token refused with another.
        let Ok(Some(tokens)) = saved_tokens(&self.secrets, &self.tokens).await else { return false };
        // Renewed since this request was made ready, for another: the new token goes next.
        if prepared.token() != Some(tokens.access_token.as_str()) {
            return true;
        }
        let renewable = tokens.refresh_token.is_some();
        if renewable {
            *self.refused.lock().unwrap() = Some(tokens.access_token);
        }
        renewable
    }
}

/// Whether cedar holds an access token for the server that has not expired, or one it can renew.
pub async fn signed_in(secrets: &SecretStore, server: &str) -> Result<bool> {
    Ok(secrets.meta(&secrets::mcp_oauth_tokens(server)).await?.is_some_and(|meta| {
        meta["renewable"] == true || meta["expires_at"].as_i64().is_none_or(|at| at > now_ms())
    }))
}

/// A server's OAuth sign-in as an admin sees it: never a token.
pub async fn status(secrets: Option<&SecretStore>, server: &str) -> Result<Value> {
    let Some(secrets) = secrets else { return Ok(Value::Null) };
    let Some(client) = saved_client(secrets, server).await? else { return Ok(Value::Null) };
    Ok(json!({
        "client_id": client.id,
        "issuer": client.issuer,
        "scope": client.scope,
        "secret_saved": client.secret.is_some(),
        "signed_in": signed_in(secrets, server).await?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_challenge_gives_its_parameters() {
        let p = challenge_params(r#"Bearer error="invalid_token", scope="a b", resource_metadata="https://x/.well-known/oauth-protected-resource/mcp""#);
        assert_eq!(p["error"], "invalid_token");
        assert_eq!(p["scope"], "a b");
        assert_eq!(p["resource_metadata"], "https://x/.well-known/oauth-protected-resource/mcp");
        assert_eq!(challenge_params(r#"Bearer realm=x, scope="q\"uote""#)["scope"], "q\"uote");
        assert!(challenge_params("Basic realm=\"x\"").is_empty());
    }

    #[test]
    fn metadata_is_looked_for_where_the_specs_say() {
        let server = Url::parse("https://mcp.example.com/tenant/mcp").unwrap();
        let urls: Vec<String> = resource_metadata_urls(&server).into_iter().map(String::from).collect();
        assert_eq!(
            urls,
            [
                "https://mcp.example.com/.well-known/oauth-protected-resource/tenant/mcp",
                "https://mcp.example.com/.well-known/oauth-protected-resource"
            ]
        );
        let issuer = Url::parse("https://auth.example.com/tenant1").unwrap();
        let urls: Vec<String> = server_metadata_urls(&issuer).into_iter().map(String::from).collect();
        assert_eq!(
            urls,
            [
                "https://auth.example.com/.well-known/oauth-authorization-server/tenant1",
                "https://auth.example.com/.well-known/openid-configuration/tenant1",
                "https://auth.example.com/tenant1/.well-known/openid-configuration"
            ]
        );
        let root = Url::parse("https://auth.example.com").unwrap();
        assert_eq!(server_metadata_urls(&root).len(), 2);
    }

    #[test]
    fn a_scope_is_names_separated_by_spaces() {
        assert_eq!(scope(" openid  offline_access\n").unwrap().as_deref(), Some("openid offline_access"));
        assert_eq!(scope("https://api.example.com/tracker:read").unwrap().as_deref(), Some("https://api.example.com/tracker:read"));
        assert_eq!(scope("  ").unwrap(), None);
        for wrong in ["a\"b", "a\\b", "lecture-privée", "a\u{7f}", &"a".repeat(MAX_SCOPE_LEN + 1)] {
            assert!(scope(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn a_state_names_its_server() {
        let state = new_state("trk");
        assert_eq!(state_server(&state), Some("trk"));
        assert_ne!(state, new_state("trk"));
    }

    #[test]
    fn secrets_and_tokens_stay_out_of_debug_output() {
        let client = OAuthClient {
            id: "cedar".into(),
            secret: Some("the-client-secret".into()),
            issuer: "https://sso.example.com".into(),
            scope: None,
        };
        let tokens = Tokens {
            access_token: "the-access-token".into(),
            refresh_token: Some("the-refresh-token".into()),
            expires_at: None,
            token_endpoint: "https://sso.example.com/token".into(),
            resource: "https://mcp.example.com/mcp".into(),
            client_id: "cedar".into(),
            issuer: "https://sso.example.com".into(),
            basic_auth: false,
        };
        let pending = Pending {
            server_url: "https://mcp.example.com/mcp".into(),
            redirect_uri: "http://localhost:13100/api/oauth/mcp/callback".into(),
            verifier: "the-pkce-verifier".into(),
            token_endpoint: "https://sso.example.com/token".into(),
            issuer: "https://sso.example.com".into(),
            iss_required: true,
            resource: "https://mcp.example.com/mcp".into(),
            client_id: "cedar".into(),
            scope: None,
            basic_auth: false,
        };
        let shown = format!("{client:?} {tokens:?} {pending:?}");
        for secret in ["the-client-secret", "the-access-token", "the-refresh-token", "the-pkce-verifier"] {
            assert!(!shown.contains(secret), "{secret} is shown: {shown}");
        }
        assert!(shown.contains("https://mcp.example.com/mcp"), "the rest is shown: {shown}");
    }
}
