//! What is kept of an address and a body: enough to see what was sent, without the credentials.

use serde_json::Value;

/// The most of a body that is kept, in bytes.
pub const MAX_BODY: usize = 4096;

const REDACTED: &str = "[redacted]";

/// Whether a query or body field of this name carries a credential: `key`, `api_key`, `apiKey`,
/// `X-Api-Key`, `access_token`, `client_secret`, `password`, `signature`, `authorization`.
/// `max_tokens` and `keyword` do not.
fn secret_name(name: &str) -> bool {
    let n: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
    ["key", "token", "secret", "password", "passwd", "signature", "authorization", "credential", "credentials"]
        .iter()
        .any(|s| n.ends_with(s))
}

/// `url` as it is kept: without a user or password, and with the values of query fields named
/// like a credential replaced.
pub fn redact_url(url: &url::Url) -> String {
    let mut out = url.clone();
    let _ = out.set_username("");
    let _ = out.set_password(None);
    if url.query().is_some() {
        let pairs: Vec<(String, String)> = url
            .query_pairs()
            .map(|(k, v)| {
                let v = if secret_name(&k) { REDACTED.to_string() } else { v.into_owned() };
                (k.into_owned(), v)
            })
            .collect();
        out.query_pairs_mut().clear().extend_pairs(pairs);
    }
    out.to_string()
}

fn redact_json(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (name, v) in map.iter_mut() {
                if secret_name(name) && (v.is_string() || v.is_number()) {
                    *v = Value::String(REDACTED.into());
                } else {
                    redact_json(v);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact_json),
        _ => {}
    }
}

/// `text` cut to [`MAX_BODY`] bytes at a character, saying how much more there was.
fn cut(text: &str) -> String {
    if text.len() <= MAX_BODY {
        return text.to_string();
    }
    let mut end = MAX_BODY;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}… [{} more bytes]", &text[..end], text.len() - end)
}

/// What is kept of a body of `content_type` (lowercase, without parameters): JSON and form
/// fields named like a credential replaced, text cut to [`MAX_BODY`] bytes, and anything that
/// isn't text only named (`<image/png, 20481 bytes>`).
pub fn body_preview(content_type: &str, bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    let binary = || format!("<{}, {} bytes>", if content_type.is_empty() { "data" } else { content_type }, bytes.len());
    let textual = content_type.is_empty()
        || content_type.starts_with("text/")
        || ["json", "xml", "javascript", "x-www-form-urlencoded", "event-stream", "x-ndjson"].iter().any(|t| content_type.contains(t));
    if !textual {
        return binary();
    }
    let Ok(text) = std::str::from_utf8(bytes) else { return binary() };
    if content_type.contains("x-www-form-urlencoded") {
        let pairs: Vec<(String, String)> = url::form_urlencoded::parse(bytes)
            .map(|(k, v)| {
                // `code` is what an OAuth sign-in is exchanged for, with the PKCE verifier of its request.
                let v = if secret_name(&k) || k == "code" || k == "code_verifier" { REDACTED.to_string() } else { v.into_owned() };
                (k.into_owned(), v)
            })
            .collect();
        return cut(&url::form_urlencoded::Serializer::new(String::new()).extend_pairs(pairs).finish());
    }
    // JSON whatever the type says: some APIs answer it as text/plain.
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(mut value) = serde_json::from_str::<Value>(text) {
            redact_json(&mut value);
            return cut(&value.to_string());
        }
    }
    cut(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_credentials_are_known_and_others_left() {
        for name in ["key", "api_key", "apiKey", "X-Api-Key", "access_token", "refresh_token", "client_secret", "password", "Authorization"] {
            assert!(secret_name(name), "{name}");
        }
        for name in ["q", "max_tokens", "keyword", "keys_pressed", "tokens", "count", "secretary_of"] {
            assert!(!secret_name(name), "{name}");
        }
    }

    #[test]
    fn an_address_loses_its_credentials_only() {
        let url = url::Url::parse("https://user:pw@serpapi.com/search.json?engine=google_flights&api_key=abc&departure_id=SEA").unwrap();
        let kept = redact_url(&url);
        assert!(!kept.contains("abc") && !kept.contains("pw") && !kept.contains("user"), "{kept}");
        assert!(kept.contains("engine=google_flights") && kept.contains("departure_id=SEA"), "{kept}");
        let plain = url::Url::parse("https://api.open-meteo.com/v1/forecast").unwrap();
        assert_eq!(redact_url(&plain), "https://api.open-meteo.com/v1/forecast");
    }

    #[test]
    fn a_body_is_cut_and_binary_only_named() {
        let long = "é".repeat(MAX_BODY);
        let kept = body_preview("text/plain", long.as_bytes());
        assert!(kept.len() < long.len() && kept.contains("more bytes]"), "{}", kept.len());
        assert_eq!(body_preview("image/png", &[0, 159, 146, 150]), "<image/png, 4 bytes>");
        assert_eq!(body_preview("", &[0xff, 0xfe]), "<data, 2 bytes>");
        assert_eq!(body_preview("application/json", b""), "");
    }

    #[test]
    fn credentials_in_json_and_forms_are_replaced() {
        let json = body_preview("application/json", br#"{"model":"m","max_tokens":5,"auth":{"api_key":"abc","n":[{"token":"t"}]}}"#);
        assert!(!json.contains("abc") && !json.contains("\"t\"") && json.contains("\"max_tokens\":5"), "{json}");
        let form = body_preview("application/x-www-form-urlencoded", b"grant_type=refresh_token&refresh_token=abc&client_secret=xyz&code=4%2Fq");
        assert!(form.contains("grant_type=refresh_token") && !form.contains("abc") && !form.contains("xyz") && !form.contains("4%2Fq"), "{form}");
        let pkce = body_preview("application/x-www-form-urlencoded", b"grant_type=authorization_code&code=4%2Fq&code_verifier=v3r");
        assert!(pkce.contains("grant_type=authorization_code") && !pkce.contains("4%2Fq") && !pkce.contains("v3r"), "{pkce}");
    }
}
