//! What a server says, turned into what cedar takes: tool names a chat-completions API accepts,
//! object schemas, bounded descriptions, what a call does, and results as text and images. Pure
//! functions, so what an untrusted server can make cedar do is decided here, testably.

use super::transport::{Annotations, Block, RemoteResult};
use super::{MAX_DESCRIPTION_BYTES, MAX_SCHEMA_BYTES, TOOL_NAME_MAX};
use sha2::{Digest, Sha256};
use crate::tools::{truncate_output, Effects, ToolImage, ToolOutput};
use base64::Engine;
use serde_json::{json, Value};

/// The most images one result hands the model.
const MAX_IMAGES: usize = 4;
/// Images larger than this, decoded, are left out.
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
/// The image types cedar decodes.
const IMAGE_TYPES: &[&str] = &["image/png", "image/jpeg", "image/gif", "image/webp"];

/// `<prefix>_<name>` for an account's server (Gmail, Calendar), as it has always been: anything a
/// function name may not contain replaced by `_`, cut to 64 characters.
pub fn account_tool_name(prefix: &str, remote: &str) -> String {
    sanitize(&format!("{prefix}_{remote}")).chars().take(64).collect()
}

/// The part of a remote name a function name can carry: `[A-Za-z0-9_-]`, anything else `_`.
pub fn sanitize(remote: &str) -> String {
    remote
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect()
}

/// The name a server's tool gets the first time cedar sees it: `<id>__<remote>`, cut to 64
/// characters, or, when `taken` says that is used (by any MCP tool, stored, or any tool of the
/// set), the same cut shorter with a suffix from the remote name. Stored once and never computed
/// again for that tool (I10).
pub fn server_tool_name(id: &str, remote: &str, taken: impl Fn(&str) -> bool) -> String {
    let base: String = format!("{id}__{}", sanitize(remote)).chars().take(TOOL_NAME_MAX).collect();
    if !taken(&base) {
        return base;
    }
    let short: String = base.chars().take(TOOL_NAME_MAX - 7).collect();
    (0u64..)
        .map(|n| {
            let suffix = &hex::encode(Sha256::digest(format!("{remote}#{n}").as_bytes()))[..6];
            format!("{short}_{suffix}")
        })
        .find(|cand| !taken(cand))
        .expect("an endless supply of suffixes")
}

/// A server's tool's description as the model reads it: where it comes from first, then the
/// admin's override or the server's own (cut).
pub fn server_description(label: &str, remote: &str, admin: Option<&str>) -> String {
    let label: String = label.chars().filter(|c| !matches!(c, '[' | ']') && !c.is_control()).collect();
    let body = admin.map(str::to_string).unwrap_or_else(|| description(remote));
    format!("[{label}, third-party MCP server] {body}")
}

/// The input schema as chat-completions APIs take it: an object with `type: object` and
/// `properties`. `Err` when it is not a JSON object or is larger than `MAX_SCHEMA_BYTES`.
pub fn input_schema(raw: &Value) -> Result<Value, &'static str> {
    if raw.to_string().len() > MAX_SCHEMA_BYTES {
        return Err("schema_too_large");
    }
    match raw {
        Value::Object(obj) => {
            let mut obj = obj.clone();
            obj.entry("type").or_insert_with(|| json!("object"));
            obj.entry("properties").or_insert_with(|| json!({}));
            Ok(Value::Object(obj))
        }
        Value::Null => Ok(json!({ "type": "object", "properties": {} })),
        _ => Err("schema_not_object"),
    }
}

/// A description trimmed and cut to `MAX_DESCRIPTION_BYTES`, on a character boundary, with `…`
/// where it was cut.
pub fn description(raw: &str) -> String {
    let mut description = raw.trim().to_string();
    if description.len() > MAX_DESCRIPTION_BYTES {
        let mut end = MAX_DESCRIPTION_BYTES;
        while !description.is_char_boundary(end) {
            end -= 1;
        }
        description.truncate(end);
        description.push('…');
    }
    description
}

/// What a call of a listed tool does, from the admin's say-so if any, else the server's
/// annotations. Without `readOnlyHint: true` a tool is taken to write.
pub fn effects(admin: Option<bool>, a: Option<&Annotations>) -> Effects {
    match admin {
        Some(true) => return Effects::UNKNOWN_WRITE,
        Some(false) => return Effects::Read,
        None => {}
    }
    let a = a.cloned().unwrap_or_default();
    if a.read_only == Some(true) {
        Effects::Read
    } else {
        Effects::Write {
            destructive: a.destructive.unwrap_or(true),
            idempotent: a.idempotent.unwrap_or(false),
        }
    }
}

/// A result as the model gets it, and whether the tool said it failed.
pub struct Shaped {
    pub output: ToolOutput,
    pub is_error: bool,
}

/// A result as text and, for a model that reads them, up to `MAX_IMAGES` images (as JPEG, longer
/// side at most `max_image_side`). Structured content is added as JSON unless a text block
/// already says the same.
pub fn shape(r: RemoteResult, reads_images: bool, max_image_side: u32, max_output: usize) -> Shaped {
    let mut parts: Vec<String> = Vec::new();
    let mut images: Vec<ToolImage> = Vec::new();
    for block in &r.content {
        match block {
            Block::Text(t) => parts.push(t.clone()),
            Block::Image { mime, data } => {
                if !reads_images || images.len() >= MAX_IMAGES || !IMAGE_TYPES.contains(&mime.as_str()) {
                    parts.push(format!("[{mime} image omitted]"));
                    continue;
                }
                let jpeg = base64::engine::general_purpose::STANDARD
                    .decode(data.trim())
                    .ok()
                    .filter(|bytes| bytes.len() <= MAX_IMAGE_BYTES)
                    .and_then(|bytes| crate::images::reference_jpeg(&bytes, max_image_side).ok());
                match jpeg {
                    Some(jpeg) => {
                        images.push(ToolImage {
                            media_type: "image/jpeg".into(),
                            data: base64::engine::general_purpose::STANDARD.encode(jpeg),
                            reference: false,
                        });
                        parts.push(format!("[image {}]", images.len()));
                    }
                    None => parts.push("[image could not be read]".into()),
                }
            }
            Block::Audio { mime, bytes } => parts.push(format!("[{mime} audio omitted, {bytes} bytes]")),
            Block::ResourceText { uri, text } => parts.push(format!("[resource {uri}]\n{text}")),
            Block::ResourceBlob { uri, mime, bytes } => parts.push(format!(
                "[resource {uri}: {} omitted, {bytes} bytes]",
                mime.as_deref().unwrap_or("binary")
            )),
            Block::Link { uri } => parts.push(format!("[link: {uri}]")),
        }
    }
    if let Some(v) = r.structured.as_ref().filter(|v| !v.is_null()) {
        let compact = v.to_string();
        let said = r
            .content
            .iter()
            .any(|b| matches!(b, Block::Text(t) if t.trim() == compact));
        if !said {
            parts.push(compact);
        }
    }
    Shaped {
        output: ToolOutput {
            text: truncate_output(&parts.join("\n"), max_output),
            images,
            reference: false,
        },
        is_error: r.is_error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_names_are_unchanged() {
        assert_eq!(account_tool_name("gmail", "search_threads"), "gmail_search_threads");
        assert_eq!(account_tool_name("calendar", "list.events v2"), "calendar_list_events_v2");
        assert_eq!(account_tool_name("x", &"a".repeat(100)).len(), 64);
        assert_eq!(sanitize("a.b/c-d_é"), "a_b_c-d__");
    }

    #[test]
    fn server_names_get_a_suffix_when_taken() {
        assert_eq!(server_tool_name("linear", "create issue", |_| false), "linear__create_issue");
        let taken = ["linear__a_b".to_string()];
        let other = server_tool_name("linear", "a.b", |n| taken.iter().any(|t| t == n));
        assert!(other.starts_with("linear__a_b_") && other.len() == "linear__a_b_".len() + 6, "{other}");
        let base: String = format!("linear__{}", "x".repeat(100)).chars().take(64).collect();
        let long = server_tool_name("linear", &"x".repeat(100), |n| n == base);
        assert_eq!(long.len(), 64);
        assert_ne!(long, base);
    }

    #[test]
    fn server_descriptions_say_where_they_come_from() {
        assert_eq!(
            server_description("Lin[ear]", " Make an issue. ", None),
            "[Linear, third-party MCP server] Make an issue."
        );
        assert_eq!(server_description("L", "x", Some("Mine.")), "[L, third-party MCP server] Mine.");
    }

    proptest::proptest! {
        #[test]
        fn server_names_are_safe_and_distinct(
            id in "[a-z][a-z0-9_]{1,23}", remotes in proptest::collection::vec(".{1,80}", 1..20),
        ) {
            proptest::prop_assume!(crate::mcp::validate::server_id(&id).is_ok());
            let mut given: Vec<String> = Vec::new();
            for r in &remotes {
                let name = server_tool_name(&id, r, |n| given.iter().any(|g| g == n));
                proptest::prop_assert!(name.len() <= 64);
                proptest::prop_assert!(name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'));
                // I9: never a tool of one of cedar's own groups.
                proptest::prop_assert_eq!(crate::tools::group_of(&name), "core");
                proptest::prop_assert_eq!(&name, &server_tool_name(&id, r, |n| given.iter().any(|g| g == n)));
                given.push(name);
            }
            let mut unique = given.clone();
            unique.sort();
            unique.dedup();
            proptest::prop_assert_eq!(unique.len(), given.len());
        }

        #[test]
        fn read_only_iff_the_hint_says_so(ro in proptest::option::of(proptest::bool::ANY), d in proptest::option::of(proptest::bool::ANY)) {
            let a = Annotations { read_only: ro, destructive: d, ..Default::default() };
            proptest::prop_assert_eq!(effects(None, Some(&a)) == Effects::Read, ro == Some(true));
        }
    }

    #[test]
    fn schema_rules() {
        let big = json!({ "type": "object", "description": "x".repeat(MAX_SCHEMA_BYTES) });
        assert_eq!(input_schema(&big), Err("schema_too_large"));
        assert_eq!(
            input_schema(&json!({ "properties": { "q": { "type": "string" } } })).unwrap(),
            json!({ "type": "object", "properties": { "q": { "type": "string" } } })
        );
        assert_eq!(input_schema(&json!({})).unwrap(), json!({ "type": "object", "properties": {} }));
        assert_eq!(input_schema(&Value::Null).unwrap(), json!({ "type": "object", "properties": {} }));
        assert_eq!(input_schema(&json!([1])), Err("schema_not_object"));
        assert_eq!(input_schema(&json!("x")), Err("schema_not_object"));
        // `$ref` and friends go through as they are.
        let refs = json!({ "type": "object", "properties": {}, "$defs": { "a": {} }, "$ref": "#/$defs/a" });
        assert_eq!(input_schema(&refs).unwrap(), refs);
    }

    #[test]
    fn descriptions_are_trimmed_and_cut() {
        assert_eq!(description("  Search mail. "), "Search mail.");
        let long = "é".repeat(MAX_DESCRIPTION_BYTES);
        let cut = description(&long);
        assert!(cut.ends_with('…'));
        assert!(cut.len() <= MAX_DESCRIPTION_BYTES + '…'.len_utf8());
    }

    #[test]
    fn effects_without_read_only_hint_is_a_write() {
        assert_eq!(effects(None, None), Effects::UNKNOWN_WRITE);
        let read = Annotations { read_only: Some(true), ..Default::default() };
        assert_eq!(effects(None, Some(&read)), Effects::Read);
        let gentle = Annotations {
            read_only: Some(false),
            destructive: Some(false),
            idempotent: Some(true),
            ..Default::default()
        };
        assert_eq!(effects(None, Some(&gentle)), Effects::Write { destructive: false, idempotent: true });
    }

    #[test]
    fn effects_admin_override_wins() {
        let read = Annotations { read_only: Some(true), ..Default::default() };
        assert_eq!(effects(Some(true), Some(&read)), Effects::UNKNOWN_WRITE);
        assert_eq!(effects(Some(false), None), Effects::Read);
    }

    fn png_2x2() -> String {
        let mut out = Vec::new();
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        base64::engine::general_purpose::STANDARD.encode(out)
    }

    fn result(content: Vec<Block>, structured: Option<Value>) -> RemoteResult {
        RemoteResult { content, structured, is_error: false }
    }

    #[test]
    fn content_mapping_table() {
        let text = |blocks: Vec<Block>, reads: bool| shape(result(blocks, None), reads, 512, 10_000).output;
        assert_eq!(text(vec![Block::Text("first".into())], false).text, "first");
        let png = Block::Image { mime: "image/png".into(), data: png_2x2() };
        // A model that reads images gets it, as a JPEG.
        let out = text(vec![png.clone()], true);
        assert_eq!(out.text, "[image 1]");
        assert_eq!(out.images.len(), 1);
        assert_eq!(out.images[0].media_type, "image/jpeg");
        // One that doesn't, or a type cedar doesn't decode, or more than four: a placeholder.
        assert_eq!(text(vec![png.clone()], false).text, "[image/png image omitted]");
        assert_eq!(
            text(vec![Block::Image { mime: "image/svg+xml".into(), data: "PHN2Zz4=".into() }], true).text,
            "[image/svg+xml image omitted]"
        );
        let five = text(vec![png.clone(), png.clone(), png.clone(), png.clone(), png.clone()], true);
        assert_eq!(five.images.len(), 4);
        assert!(five.text.ends_with("[image/png image omitted]"), "{}", five.text);
        assert_eq!(
            text(vec![Block::Image { mime: "image/png".into(), data: "not base64!".into() }], true).text,
            "[image could not be read]"
        );
        assert_eq!(
            text(vec![Block::Audio { mime: "audio/wav".into(), bytes: 12 }], true).text,
            "[audio/wav audio omitted, 12 bytes]"
        );
        assert_eq!(
            text(vec![Block::ResourceText { uri: "x".into(), text: "embedded".into() }], true).text,
            "[resource x]\nembedded"
        );
        assert_eq!(
            text(vec![Block::ResourceBlob { uri: "y".into(), mime: None, bytes: 3 }], true).text,
            "[resource y: binary omitted, 3 bytes]"
        );
        assert_eq!(
            text(vec![Block::Link { uri: "https://example.com/a".into() }], true).text,
            "[link: https://example.com/a]"
        );
        // Structured content, unless a text block already says it.
        let s = shape(result(vec![], Some(json!({ "n": 1 }))), false, 512, 10_000);
        assert_eq!(s.output.text, r#"{"n":1}"#);
        let s = shape(result(vec![Block::Text(r#" {"n":1} "#.into())], Some(json!({ "n": 1 }))), false, 512, 10_000);
        assert_eq!(s.output.text, r#" {"n":1} "#);
        let s = shape(result(vec![Block::Text("one".into())], Some(json!({ "n": 1 }))), false, 512, 10_000);
        assert_eq!(s.output.text, "one\n{\"n\":1}");
        // Cut to the run's limit, and the error flag carried.
        let long = shape(result(vec![Block::Text("abcdef".into())], None), false, 512, 3);
        assert_eq!(long.output.text, "abc\n[truncated 3 bytes]");
        let failed = shape(RemoteResult { content: vec![], structured: None, is_error: true }, false, 512, 10);
        assert!(failed.is_error);
    }
}
