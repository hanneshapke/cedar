//! `saved_credentials` and `api_request`: what a run does with its owner's saved credentials
//! (see [`crate::credentials`]) besides typing them into a page, which is the browser's.
//!
//! Neither ever returns a value. `saved_credentials` lists what is there and where each may be
//! used; `api_request` makes an HTTP request to a credential's own host with the key added by
//! cedar, and returns the answer with the key taken out should the answer repeat it.

use super::{Tool, ToolContext};
use crate::credentials::broker::{self, Outgoing};
use crate::credentials::CredentialsContext;
use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use serde_json::{json, Value};

pub const SAVED_CREDENTIALS: &str = "saved_credentials";
pub const API_REQUEST: &str = broker::TOOL;
/// The group both tools form, for a run that selects its tools.
pub const GROUP: &str = "credentials";

fn credentials(ctx: &ToolContext) -> Result<&CredentialsContext> {
    ctx.credentials.as_ref().ok_or_else(|| anyhow!("saved credentials are not available in this run"))
}

pub struct SavedCredentials;

#[async_trait]
impl Tool for SavedCredentials {
    fn name(&self) -> &str {
        SAVED_CREDENTIALS
    }

    fn description(&self) -> &str {
        "List the credentials the user saved for you to use: API keys, logins, cards. For each: \
         its name, what it is, what the user noted about it (a username, an address), the names \
         of its secret fields, the hosts it may be used on, and how (typed by the browser, or \
         sent by api_request). Values are never returned, and you must not ask the user for \
         them or guess them. Use it before you say you can't sign in somewhere or lack an API key."
    }

    fn schema(&self) -> Value {
        json!({ "type": "object", "properties": {} })
    }

    async fn call(&self, ctx: &ToolContext, _input: &Value) -> Result<String> {
        let c = credentials(ctx)?;
        let list: Vec<Value> = c.credentials.for_runs(&c.owner).await?.iter().map(|x| x.for_model()).collect();
        Ok(json!({ "credentials": list }).to_string())
    }
}

pub struct ApiRequest;

#[async_trait]
impl Tool for ApiRequest {
    fn name(&self) -> &str {
        API_REQUEST
    }

    fn description(&self) -> &str {
        "Make an HTTPS request to an API with one of the user's saved credentials (see \
         saved_credentials). You name the credential; its key is added to the request for you \
         (as the header or parameter its owner set, by default `Authorization: Bearer`), so do \
         not add an authorization header or a key yourself. The request only goes to the \
         credential's own hosts, and redirects are returned, not followed. Returns the status \
         and the body."
    }

    fn schema(&self) -> Value {
        json!({ "type": "object",
                "properties": {
                    "credential": { "type": "string", "description": "The saved credential's name, as saved_credentials gives it (\"name\", or \"name/field\" when it has several fields)." },
                    "url": { "type": "string", "description": "The https address, on one of the credential's hosts." },
                    "method": { "type": "string", "enum": ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"], "description": "Default GET." },
                    "headers": { "type": "object", "description": "Other headers to send, such as Accept.", "additionalProperties": { "type": "string" } },
                    "json": { "description": "A JSON body (sets Content-Type: application/json)." },
                    "body": { "type": "string", "description": "A text body, instead of `json`." }
                },
                "required": ["credential", "url"] })
    }

    /// Never held for later: the answer is what the run is waiting for.
    fn holdable(&self) -> bool {
        false
    }

    async fn call(&self, ctx: &ToolContext, input: &Value) -> Result<String> {
        let c = credentials(ctx)?;
        let reference = input["credential"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("credential is missing"))?;
        let url = input["url"].as_str().ok_or_else(|| anyhow!("url is missing"))?;
        let method = input["method"].as_str().unwrap_or("GET");
        let mut headers: Vec<(String, String)> = Vec::new();
        match &input["headers"] {
            Value::Null => {}
            Value::Object(map) => {
                for (name, value) in map {
                    let Some(value) = value.as_str() else { bail!("the header {name} must be text") };
                    headers.push((name.clone(), value.to_string()));
                }
            }
            _ => bail!("headers must be an object"),
        }
        let body = match (&input["json"], &input["body"]) {
            (Value::Null, Value::Null) => None,
            (json, Value::Null) => {
                if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("content-type")) {
                    headers.push(("content-type".into(), "application/json".into()));
                }
                Some(json.to_string().into_bytes())
            }
            (Value::Null, Value::String(text)) => Some(text.clone().into_bytes()),
            (Value::Null, _) => bail!("body must be text"),
            _ => bail!("give either json or body, not both"),
        };
        let request = Outgoing { method: method.to_string(), url: url.to_string(), headers, body };
        let answer = c.broker.send(&c.owner, reference, API_REQUEST, c.run_id, request).await.map_err(|e| anyhow!("{}", e.0))?;
        let mut out = format!("HTTP {}", answer.status);
        if !answer.content_type.is_empty() {
            out.push_str(&format!(" ({})", answer.content_type));
        }
        if let Some(location) = &answer.location {
            out.push_str(&format!("\nLocation: {location} (not followed)"));
        }
        out.push_str("\n\n");
        match std::str::from_utf8(&answer.body) {
            Ok(text) => out.push_str(&super::truncate_with_total(text, answer.body.len(), ctx.max_output)),
            Err(_) => out.push_str(&format!("<{} bytes that are not text>", answer.body.len())),
        }
        if answer.truncated {
            out.push_str("\n[the answer was longer and was cut]");
        }
        Ok(out)
    }
}
