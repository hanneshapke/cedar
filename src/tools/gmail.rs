//! What the model is told of cedar's own Gmail tool, the search, which Google's MCP server answers
//! (see `google_mcp`). The others are offered as that server describes them.

use serde_json::{json, Value};

/// The Gmail tools that `GMAIL_TOOLS=*` stands for: reading and drafting, nothing that sends,
/// deletes, or relabels mail.
pub(super) const TOOLS: &[&str] = &[
    "search_threads",
    "get_thread",
    "get_message",
    "list_labels",
    "list_drafts",
    "get_draft",
    "create_draft",
];

pub(super) const SEARCH_DESCRIPTION: &str =
    "Search the user's Gmail and list matching threads, newest first, with subject, \
     sender, date, message count, and a snippet. `query` uses Gmail search syntax \
     (e.g. `from:alice@example.com is:unread newer_than:7d`, `subject:invoice \
     has:attachment`); convert natural-language requests into it. Read a thread with \
     get_thread.";

pub(super) fn search_schema() -> Value {
    json!({ "type": "object", "properties": {
        "query": { "type": "string", "description": "A Gmail search query. Omit to list the latest threads." },
        "pageSize": { "type": "integer", "minimum": 1, "maximum": 50, "description": "How many to return (default 10, at most 50)." },
        "pageToken": { "type": "string", "description": "The nextPageToken of a previous call, to get the next page." },
        "includeTrash": { "type": "boolean", "description": "Include threads in Trash and Spam (default false)." },
    } })
}
