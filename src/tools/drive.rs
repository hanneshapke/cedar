//! cedar's own Google Drive tools, as the model sees them: finding the user's files, reading them as
//! text, and saving one into the workspace for the sandbox tools. Google's Drive MCP server answers
//! them (see `google_mcp`), except for [`DownloadDriveFile`].
//!
//! Only reading; nothing here creates, changes, shares, or deletes a file. Spreadsheets have their
//! own tools (see `sheets`).

use super::google::{required_str, str_arg, GoogleApi};
use super::{Tool, ToolContext};
use crate::mcp::GoogleOAuth;
use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;

/// The Drive tools that `DRIVE_TOOLS=*` stands for.
pub(super) const TOOLS: &[&str] = &["search_files", "get_file", "read_document", DOWNLOAD];
/// The tool of [`DownloadDriveFile`], without the prefix.
pub(crate) const DOWNLOAD: &str = "download_file";
/// Largest file [`DownloadDriveFile`] saves (Google's own export limit is 10 MB).
const MAX_DOWNLOAD_BYTES: usize = 25 * 1024 * 1024;
/// How much of a document `read_document` returns at once unless asked otherwise.
pub(super) const DEFAULT_MAX_CHARS: usize = 40_000;
const MAX_CHARS: usize = 200_000;

const MIME_DOCUMENT: &str = "application/vnd.google-apps.document";
const MIME_SPREADSHEET: &str = "application/vnd.google-apps.spreadsheet";
pub(super) const MIME_PRESENTATION: &str = "application/vnd.google-apps.presentation";
const MIME_FOLDER: &str = "application/vnd.google-apps.folder";
const MIME_SHORTCUT: &str = "application/vnd.google-apps.shortcut";

/// What the model is told a tool does.
pub(super) fn description_of(op: &str) -> &'static str {
    match op {
        "search_files" => {
            "Find files in the user's Google Drive (their own and ones shared with them) by \
             words in the name or the content, by kind (Google Doc, Sheet, Slides, folder, \
             PDF, ...), folder and modification date, newest first. Returns each file's ID, \
             which the other drive_ and sheets_ tools take."
        }
        "get_file" => {
            "Details of one Drive file by ID: name, kind, size, owner, who last changed it \
             and when, its folder and link."
        }
        "read_document" => {
            "Read a file in the user's Google Drive as text: a Google Doc, Sheet or Slides \
             file, a PDF, a Word, Excel or PowerPoint file, or a text file. Use \
             sheets_get_spreadsheet and sheets_read_range for a spreadsheet's tabs and cells. \
             Long documents come in parts: the result says where to continue with offset."
        }
        DOWNLOAD => {
            "Save a Drive file into the workspace so the sandbox tools can work on it: a \
             Google Doc as docx, PDF, Markdown or text, a Sheet as xlsx or CSV, Slides as \
             pptx or PDF, any other file as it is (up to 25 MB). Then use read_document, \
             run_python, or the other sandbox tools on the saved file."
        }
        _ => unreachable!("not a Drive tool: {}", op),
    }
}

/// What a tool takes.
pub(super) fn schema_of(op: &str) -> Value {
    let file_id =
        json!({ "type": "string", "description": "The file's ID, from drive_search_files." });
    match op {
        "search_files" => json!({ "type": "object", "properties": {
            "query": { "type": "string",
                "description": "Words to look for in the files' content (and names)." },
            "name": { "type": "string",
                "description": "Words the file name contains." },
            "kind": { "type": "string",
                "enum": ["any", "document", "spreadsheet", "presentation", "folder", "pdf", "image"],
                "description": "Only files of this kind (default any)." },
            "folderId": { "type": "string",
                "description": "Only files directly in this folder (a folder's ID from an earlier search)." },
            "modifiedAfter": { "type": "string",
                "description": "Only files changed after this time, ISO 8601 (e.g. 2026-04-01 or 2026-04-01T09:00:00Z)." },
            "pageSize": { "type": "integer", "minimum": 1, "maximum": 100,
                "description": "How many to return (default 20, at most 100)." },
            "pageToken": { "type": "string",
                "description": "The nextPageToken of a previous call, to get the next page." },
        } }),
        "get_file" => json!({ "type": "object", "properties": {
            "fileId": file_id,
        }, "required": ["fileId"] }),
        "read_document" => json!({ "type": "object", "properties": {
            "fileId": file_id,
            "offset": { "type": "integer", "minimum": 0,
                "description": "Start this many characters into the document (default 0), to read the next part of a long one." },
            "maxChars": { "type": "integer", "minimum": 1000, "maximum": MAX_CHARS,
                "description": format!("How many characters to return (default {DEFAULT_MAX_CHARS}).") },
        }, "required": ["fileId"] }),
        DOWNLOAD => json!({ "type": "object", "properties": {
            "fileId": file_id,
            "path": { "type": "string",
                "description": "Where to save the file, relative to /workspace. Parent directories are created." },
            "format": { "type": "string",
                "enum": ["docx", "pdf", "markdown", "txt", "html", "xlsx", "csv", "ods", "pptx"],
                "description": "For a Google Doc, Sheet or Slides file: what to export it as (default docx, xlsx, pptx). Ignored for other files, which are saved as they are." },
        }, "required": ["fileId", "path"] }),
        _ => unreachable!("not a Drive tool: {}", op),
    }
}

/// `drive_download_file`: the one Google tool that asks a REST API, Drive's at `url`. The MCP server
/// puts a file in its answer as base64 text, more than cedar takes of one.
pub struct DownloadDriveFile {
    api: GoogleApi,
}

impl DownloadDriveFile {
    pub fn new(url: &str, auth: Arc<GoogleOAuth>) -> Result<Self> {
        Ok(Self { api: GoogleApi::new(url, auth, "Drive")? })
    }
}

#[async_trait]
impl Tool for DownloadDriveFile {
    fn name(&self) -> &str {
        "drive_download_file"
    }

    fn description(&self) -> &str {
        description_of(DOWNLOAD)
    }

    fn schema(&self) -> Value {
        schema_of(DOWNLOAD)
    }

    async fn call(&self, ctx: &ToolContext, input: &Value) -> Result<String> {
        let t = ctx.timeout;
        let id = required_str(input, "fileId")?;
        let path = required_str(input, "path")?;
        if path.contains('\0') {
            bail!("path must not contain NUL bytes");
        }
        if path.ends_with('/') {
            bail!("path must name a file, not a directory");
        }
        let fields = [("fields", "name,mimeType".to_string()), ("supportsAllDrives", "true".to_string())];
        let file = self.api.get(&["files", id], &fields, t).await?;
        let mime = file["mimeType"].as_str().unwrap_or_default();
        let name = file["name"].as_str().unwrap_or("the file");
        let format = str_arg(input, "format");
        let (bytes, content_type) = if mime.starts_with("application/vnd.google-apps.") {
            let export_as = export_mime(mime, format).ok_or_else(|| match format {
                Some(f) => anyhow!("a {} can't be exported as {f}", kind_of(mime)),
                None => anyhow!("{name} is a {} and can't be downloaded", kind_of(mime)),
            })?;
            self.api
                .get_bytes(
                    &["files", id, "export"],
                    &[("mimeType", export_as.to_string())],
                    MAX_DOWNLOAD_BYTES,
                    t,
                )
                .await?
        } else {
            self.api
                .get_bytes(
                    &["files", id],
                    &[
                        ("alt", "media".to_string()),
                        ("supportsAllDrives", "true".to_string()),
                    ],
                    MAX_DOWNLOAD_BYTES,
                    t,
                )
                .await?
        };
        ctx.sandbox
            .write_file(path, &bytes)
            .await
            .with_context(|| format!("saving {path}"))?;
        let media = content_type.split(';').next().unwrap_or_default().trim();
        let mut msg = format!("saved {name} to {path}: {} bytes", bytes.len());
        if !media.is_empty() {
            msg.push_str(&format!(", {media}"));
        }
        Ok(msg)
    }
}

/// The part of a document's `text` that `offset` and `maxChars` ask for, and where the next starts.
pub(super) fn part_of(text: &str, input: &Value, max_output: usize) -> Result<Value> {
    let total = text.chars().count();
    let offset = input["offset"].as_u64().unwrap_or(0) as usize;
    if offset > 0 && offset >= total {
        bail!("offset {offset} is past the end of the document ({total} characters)");
    }
    let wanted = (input["maxChars"].as_u64().unwrap_or(DEFAULT_MAX_CHARS as u64) as usize).clamp(1000, MAX_CHARS);
    // The whole result must fit the output cap, with room for the metadata around the text.
    let fit = max_output.saturating_sub(2000).max(1000);
    let content: String = text.chars().skip(offset).take(wanted.min(fit)).collect();
    let end = offset + content.chars().count();
    let truncated = end < total;
    Ok(json!({
        "content": content,
        "offset": offset,
        "totalChars": total,
        "truncated": truncated,
        "nextOffset": truncated.then_some(end),
    }))
}

/// The terms of the Drive query that search_files's `input` asks for.
pub(super) fn search_terms(input: &Value) -> Result<Vec<String>> {
    let mut terms = Vec::new();
    if let Some(words) = str_arg(input, "query") {
        terms.push(format!("fullText contains '{}'", escape(words)));
    }
    if let Some(name) = str_arg(input, "name") {
        terms.push(format!("title contains '{}'", escape(name)));
    }
    match str_arg(input, "kind").unwrap_or("any") {
        "any" => {}
        "document" => terms.push(format!("mimeType = '{MIME_DOCUMENT}'")),
        "spreadsheet" => terms.push(format!("mimeType = '{MIME_SPREADSHEET}'")),
        "presentation" => terms.push(format!("mimeType = '{MIME_PRESENTATION}'")),
        "folder" => terms.push(format!("mimeType = '{MIME_FOLDER}'")),
        "pdf" => terms.push("mimeType = 'application/pdf'".to_string()),
        "image" => terms.push("mimeType contains 'image/'".to_string()),
        other => bail!("unknown kind {other:?}"),
    }
    if let Some(folder) = str_arg(input, "folderId") {
        terms.push(format!("parentId = '{}'", escape(folder)));
    }
    if let Some(after) = str_arg(input, "modifiedAfter") {
        terms.push(format!(
            "modifiedTime > '{}'",
            escape(&normalize_time(after))
        ));
    }
    Ok(terms)
}

/// What a Google Doc, Sheet or Slides file is exported as: the `format` asked for, else the
/// Office format of its kind. `None` when the kind can't be exported that way.
fn export_mime(mime: &str, format: Option<&str>) -> Option<&'static str> {
    match (mime, format) {
        (MIME_DOCUMENT, None | Some("docx")) => {
            Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document")
        }
        (MIME_DOCUMENT, Some("pdf")) => Some("application/pdf"),
        (MIME_DOCUMENT, Some("markdown")) => Some("text/markdown"),
        (MIME_DOCUMENT, Some("txt")) => Some("text/plain"),
        (MIME_DOCUMENT, Some("html")) => Some("text/html"),
        (MIME_SPREADSHEET, None | Some("xlsx")) => {
            Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet")
        }
        (MIME_SPREADSHEET, Some("csv")) => Some("text/csv"),
        (MIME_SPREADSHEET, Some("pdf")) => Some("application/pdf"),
        (MIME_SPREADSHEET, Some("ods")) => Some("application/vnd.oasis.opendocument.spreadsheet"),
        (MIME_PRESENTATION, None | Some("pptx")) => {
            Some("application/vnd.openxmlformats-officedocument.presentationml.presentation")
        }
        (MIME_PRESENTATION, Some("pdf")) => Some("application/pdf"),
        (MIME_PRESENTATION, Some("txt")) => Some("text/plain"),
        _ => None,
    }
}

/// A file's kind for people: "Google Doc", "folder", "PDF", else its media type.
fn kind_of(mime: &str) -> &str {
    match mime {
        MIME_DOCUMENT => "Google Doc",
        MIME_SPREADSHEET => "Google Sheet",
        MIME_PRESENTATION => "Google Slides",
        MIME_FOLDER => "folder",
        MIME_SHORTCUT => "shortcut",
        "application/vnd.google-apps.form" => "Google Form",
        "application/vnd.google-apps.drawing" => "Google Drawing",
        "application/pdf" => "PDF",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => {
            "Word document"
        }
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "Excel workbook",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => {
            "PowerPoint presentation"
        }
        other => other,
    }
}

/// A value inside single quotes of a Drive query.
fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

/// `modifiedTime` comparisons need RFC 3339; a bare date means its midnight (UTC).
fn normalize_time(s: &str) -> String {
    if s.len() == 10 && s.chars().filter(|c| *c == '-').count() == 2 {
        format!("{s}T00:00:00Z")
    } else {
        s.to_string()
    }
}

/// A file as the model sees it.
pub(super) fn render_file(f: &Value) -> Value {
    let mime = f["mimeType"].as_str().unwrap_or_default();
    let person = |p: &Value| match (p["displayName"].as_str(), p["emailAddress"].as_str()) {
        (Some(n), Some(e)) => Some(format!("{n} <{e}>")),
        (Some(n), None) => Some(n.to_string()),
        (None, Some(e)) => Some(e.to_string()),
        (None, None) => None,
    };
    json!({
        "id": f["id"],
        "name": f["name"],
        "kind": kind_of(mime),
        "mimeType": mime,
        "size": f["size"].as_str().and_then(|s| s.parse::<u64>().ok()),
        "createdTime": f["createdTime"],
        "modifiedTime": f["modifiedTime"],
        "owner": f["owners"].as_array().and_then(|o| o.first()).and_then(person),
        "lastModifiedBy": person(&f["lastModifyingUser"]),
        "folderId": f["parents"].as_array().and_then(|p| p.first()).cloned(),
        "link": f["webViewLink"],
        "description": f["description"],
        "shared": f["shared"].as_bool().filter(|s| *s),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_are_escaped() {
        assert_eq!(escape(r"it's a \ test"), r"it\'s a \\ test");
    }

    #[test]
    fn dates_become_timestamps() {
        assert_eq!(normalize_time("2026-04-01"), "2026-04-01T00:00:00Z");
        assert_eq!(
            normalize_time("2026-04-01T09:00:00Z"),
            "2026-04-01T09:00:00Z"
        );
    }

    #[test]
    fn export_formats_follow_the_kind() {
        assert!(export_mime(MIME_DOCUMENT, None)
            .unwrap()
            .contains("wordprocessingml"));
        assert_eq!(export_mime(MIME_SPREADSHEET, Some("csv")), Some("text/csv"));
        assert_eq!(export_mime(MIME_SPREADSHEET, Some("docx")), None);
        assert_eq!(export_mime(MIME_FOLDER, None), None);
    }

    #[test]
    fn files_are_rendered_for_the_model() {
        let f = render_file(&json!({
            "id": "f1", "name": "Plan", "mimeType": MIME_DOCUMENT, "size": "1234",
            "owners": [{ "displayName": "Ana", "emailAddress": "ana@example.com" }],
            "parents": ["folder-1"], "shared": false,
        }));
        assert_eq!(f["kind"], "Google Doc");
        assert_eq!(f["size"], 1234);
        assert_eq!(f["owner"], "Ana <ana@example.com>");
        assert_eq!(f["folderId"], "folder-1");
        assert!(f["shared"].is_null());
    }
}
