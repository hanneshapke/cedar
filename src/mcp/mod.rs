//! cedar as an MCP client. The protocol itself (both eras: 2026-07-28 without sessions, and the
//! `initialize` handshake of 2025) is rmcp's; this module keeps rmcp behind two ports, so the rest
//! of cedar never sees an rmcp type:
//!
//! - [`McpTransport`] (`transport.rs`): discover a server, list its tools, call one. Errors say
//!   what cedar may do next ([`McpError`]): retry, or never, when the call may have been made.
//! - [`McpAuth`] (`auth.rs`): the headers every request carries, and what to do when the server
//!   refuses them (a fresh Google token, or nothing for fixed headers).
//!
//! `http.rs` is the HTTP backend rmcp speaks over: cedar's own reqwest client, so there is one
//! HTTP and TLS stack. `acl.rs` turns what a server says (names, schemas, descriptions, content)
//! into what cedar's tools and models take.

pub mod acl;
pub mod auth;
pub mod http;
pub mod transport;

pub use auth::{GoogleAuth, GoogleOAuth, McpAuth, NoAuth, StaticHeaders};
pub use transport::*;

use anyhow::{Context, Result};
use std::time::Duration;

/// Pages of `tools/list` followed before giving up on a server that never stops.
pub(crate) const MAX_LIST_PAGES: usize = 50;
/// An `inputSchema` larger than this, serialized, is not offered to a model.
pub(crate) const MAX_SCHEMA_BYTES: usize = 32 * 1024;
/// Tool descriptions longer than this are cut, to keep the prompt small.
pub(crate) const MAX_DESCRIPTION_BYTES: usize = 2000;
/// The most an answer of a server may carry, as one JSON body or across an event stream.
pub(crate) const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// How long reaching a server may take.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long getting a Google access token may take.
pub(crate) const AUTH_TIMEOUT: Duration = Duration::from_secs(20);
/// How long connecting to a server and listing its tools may take. Connecting can wait 10
/// seconds on `server/discover` before rmcp falls back to `initialize`, so this is longer.
pub(crate) const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
/// Error bodies are cut to this many bytes before they reach the model or the log.
const ERROR_BODY_MAX: usize = 500;

/// What the model is told when a call may or may not have been made.
pub(crate) const MSG_LOST: &str = "The MCP server did not answer in time, or the connection broke after the call was sent, so it may or may not have been done. Do not make this call again; tell the user to check.";
/// What the model is told when a server asks for input cedar can't give.
pub(crate) const MSG_INPUT_REQUIRED: &str = "This MCP server asked for input cedar can't give it (a form or a sign-in), so the call was not completed. Tell the user.";

pub(crate) fn http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .context("building HTTP client")
}

/// The client Google's MCP servers are reached with: [`http_client`] without redirects, so a
/// server can't send the request, and its token, somewhere else.
pub(crate) fn google_mcp_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("building HTTP client")
}

pub(crate) fn cut(s: &str) -> String {
    crate::tools::truncate_output(s.trim(), ERROR_BODY_MAX)
}

/// A reqwest error without the URL it carries.
pub(crate) fn without_url(e: reqwest::Error) -> String {
    if e.is_timeout() {
        "the request timed out".into()
    } else if e.is_connect() {
        "could not connect".into()
    } else {
        e.without_url().to_string()
    }
}

/// [`without_url`] for an error that is only borrowed.
pub(crate) fn without_url_ref(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "the request timed out".into()
    } else if e.is_connect() {
        "could not connect".into()
    } else {
        let mut s = e.to_string();
        if let Some(url) = e.url() {
            s = s.replace(&format!(" for url ({url})"), "").replace(url.as_str(), "<url>");
        }
        s
    }
}
