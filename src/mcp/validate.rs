//! What an admin may give for a server, checked the same way for the API and `MCP_SERVERS_FILE`.
//! Pure, except [`url_public`], which resolves the host.

use super::{MAX_HEADERS, MAX_HEADER_VALUE, MAX_LABEL, MAX_TOOLS_PER_SERVER, MSG_BAD_ID};
use reqwest::header::{HeaderName, HeaderValue};
use std::sync::LazyLock;

/// A server's id: what its tools' names start with.
static SERVER_ID_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^[a-z][a-z0-9_]{1,23}$").unwrap());
static HEADER_NAME_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^[A-Za-z0-9-]{1,64}$").unwrap());

/// What a server id may not start with, so `group_of` never puts one of its tools in a group of
/// cedar's own (see `src/tools/mod.rs`).
pub(crate) const RESERVED_ID_PREFIXES: &[&str] = &[
    "mcp", "gmail", "calendar", "drive", "sheets", "slides", "tasks", "slack", "records", "custom",
    "core", "google",
];

/// Headers cedar or rmcp set themselves; an admin can't.
const FORBIDDEN_HEADERS: &[&str] = &[
    "host",
    "content-length",
    "content-type",
    "accept",
    "mcp-session-id",
    "mcp-protocol-version",
    "mcp-method",
    "mcp-name",
    "last-event-id",
    "connection",
    "transfer-encoding",
];

/// Whether `id` has the shape of a server id, prefixes aside.
pub fn server_id_shape(id: &str) -> bool {
    SERVER_ID_RE.is_match(id)
}

pub fn server_id(id: &str) -> Result<(), String> {
    if SERVER_ID_RE.is_match(id) && !RESERVED_ID_PREFIXES.iter().any(|p| id.starts_with(p)) {
        Ok(())
    } else {
        Err(MSG_BAD_ID.into())
    }
}

pub fn label(label: &str) -> Result<(), String> {
    let n = label.chars().count();
    if n == 0 || n > MAX_LABEL || label.chars().any(char::is_control) || label.trim().is_empty() {
        return Err(format!("label must be 1 to {MAX_LABEL} characters, without control characters"));
    }
    Ok(())
}

/// The URL's form: https (or http with `allow_private`), no credentials in it, and no IP literal
/// outside the public internet unless `allow_private`. Names are resolved by [`url_public`].
pub fn url_syntax(raw: &str, allow_private: bool) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(raw.trim()).map_err(|e| format!("invalid url {raw:?}: {e}"))?;
    match url.scheme() {
        "https" => {}
        "http" if allow_private => {}
        _ => return Err("the URL must use https (or set MCP_ALLOW_PRIVATE=on for http)".into()),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("the URL must not contain a user name or password".into());
    }
    // The URL is shown in answers and logs; a credential belongs in a header, stored encrypted.
    if let Some((name, _)) = url.query_pairs().find(|(name, _)| looks_like_a_credential(name)) {
        return Err(format!("the URL's parameter {name:?} looks like a credential: give it as a header"));
    }
    let Some(host) = url.host_str() else {
        return Err("url has no host".into());
    };
    ip_literal(host, allow_private)?;
    Ok(url)
}

/// A host given as an IP address must be a public one, unless `allow_private`: reqwest connects
/// to an IP literal without asking the resolver, so `PublicOnly` never sees it.
pub(crate) fn ip_literal(host: &str, allow_private: bool) -> Result<(), String> {
    if !allow_private {
        if let Ok(ip) = host.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>() {
            if !crate::tools::fetch::is_public(ip) {
                return Err(format!("{ip} is not a public address (set MCP_ALLOW_PRIVATE=on to allow it)"));
            }
        }
    }
    Ok(())
}

/// Whether a query parameter's name is one credentials go by (`api_key`, `access-token`, `sig`…).
fn looks_like_a_credential(name: &str) -> bool {
    let n: String = name.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
    matches!(n.as_str(), "key" | "auth" | "sig" | "signature" | "pass" | "pwd" | "code")
        || ["token", "secret", "password", "apikey", "accesskey", "credential", "authorization"]
            .iter()
            .any(|w| n.contains(w))
}

/// [`url_syntax`], then the host resolved now: refused unless every address is public (with
/// `allow_private` off). Connections are checked again when made (see `mcp_http_client`).
pub async fn url_public(raw: &str, allow_private: bool) -> Result<reqwest::Url, String> {
    let url = url_syntax(raw, allow_private)?;
    crate::tools::fetch::check_public_url(url.as_str(), allow_private)
        .await
        .map_err(|e| format!("{e:#}"))
}

/// A header's name, lowercased, if an admin may set it.
pub fn header_name(name: &str) -> Result<String, String> {
    let lower = name.to_ascii_lowercase();
    if !HEADER_NAME_RE.is_match(name) {
        return Err(format!("{name:?} is not a header name"));
    }
    if FORBIDDEN_HEADERS.contains(&lower.as_str()) || lower.starts_with("mcp-param-") {
        return Err(format!("the header {lower} is set by cedar itself"));
    }
    Ok(lower)
}

pub fn header_value(name: &str, value: &str) -> Result<(), String> {
    if value.len() > MAX_HEADER_VALUE || value.chars().any(char::is_control) {
        return Err(format!(
            "the value of {name} must be at most {MAX_HEADER_VALUE} bytes, without control characters"
        ));
    }
    Ok(())
}

pub fn header_count(n: usize) -> Result<(), String> {
    if n > MAX_HEADERS {
        return Err(format!("at most {MAX_HEADERS} headers"));
    }
    Ok(())
}

/// Headers as reqwest sends them: every value marked sensitive by `StaticHeaders::new`.
pub fn headers(pairs: &[(String, String)]) -> Result<Vec<(HeaderName, HeaderValue)>, String> {
    pairs
        .iter()
        .map(|(k, v)| {
            let name = HeaderName::from_bytes(k.as_bytes()).map_err(|_| format!("{k:?} is not a header name"))?;
            let value = HeaderValue::from_str(v).map_err(|_| format!("the value of {k} can't be sent in a header"))?;
            Ok((name, value))
        })
        .collect()
}

/// The tools of a server to keep: `*` or exact names.
pub fn tool_filter(tools: &[String]) -> Result<(), String> {
    if tools.is_empty() || tools.len() > MAX_TOOLS_PER_SERVER {
        return Err(format!("tools must have 1 to {MAX_TOOLS_PER_SERVER} entries"));
    }
    if let Some(bad) = tools.iter().find(|t| t.is_empty() || t.chars().count() > 128) {
        return Err(format!("{bad:?} is not a tool name"));
    }
    Ok(())
}

pub fn approvals(value: &str) -> Result<super::Approvals, String> {
    match value {
        "writes" => Ok(super::Approvals::Writes),
        "always" => Ok(super::Approvals::Always),
        _ => Err("approvals must be writes or always".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids() {
        assert!(server_id("linear").is_ok());
        assert!(server_id("my_crm2").is_ok());
        for bad in ["l", "Linear", "2fa", "gmail2", "mcpx", "core_tools", "google_x", "a-b", &"a".repeat(25)] {
            assert!(server_id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn urls() {
        assert!(url_syntax("https://mcp.linear.app/mcp", false).is_ok());
        assert!(url_syntax("http://mcp.linear.app/mcp", false).is_err());
        assert!(url_syntax("http://127.0.0.1:3000/mcp", true).is_ok());
        assert_eq!(
            url_syntax("https://u:p@example.com/mcp", false).unwrap_err(),
            "the URL must not contain a user name or password"
        );
        assert!(url_syntax("ftp://example.com", true).is_err());
        for private in ["https://10.0.0.5/mcp", "https://169.254.169.254/", "https://127.0.0.1:8443/mcp", "https://[::1]/mcp"] {
            assert!(url_syntax(private, false).is_err(), "{private}");
            assert!(url_syntax(private, true).is_ok(), "{private}");
        }
        assert!(url_syntax("https://1.1.1.1/mcp", false).is_ok());
        for secret in ["?api_key=x", "?token=x", "?a=1&Access-Token=x", "?key=x", "?client_secret=x", "?sig=x"] {
            let url = format!("https://example.com/mcp{secret}");
            assert!(url_syntax(&url, false).unwrap_err().contains("give it as a header"), "{url}");
        }
        assert!(url_syntax("https://example.com/mcp?workspace=acme&monkey=1", false).is_ok());
    }

    #[test]
    fn header_names() {
        assert_eq!(header_name("Authorization").unwrap(), "authorization");
        assert_eq!(header_name("X-Api-Key").unwrap(), "x-api-key");
        for bad in ["Host", "MCP-Session-Id", "mcp-param-foo", "x y", "", "accept"] {
            assert!(header_name(bad).is_err(), "{bad}");
        }
        assert!(header_value("x", "ok").is_ok());
        assert!(header_value("x", "a\nb").is_err());
        assert!(header_value("x", &"a".repeat(MAX_HEADER_VALUE + 1)).is_err());
    }
}
