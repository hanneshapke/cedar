//! cedar's own Google Tasks tools, as the model sees them: the user's task lists, the tasks on one,
//! and adding a task. Google's Tasks MCP server answers them (see `google_mcp`). Nothing here
//! completes, changes, or deletes a task.
//!
//! A task's due date is a day, not a time: Google keeps only the date, so the tools take and give
//! dates.

use anyhow::{anyhow, Result};
use chrono::NaiveDate;
use serde_json::{json, Value};

/// The Tasks tools that `TASKS_TOOLS=*` stands for.
pub(super) const TOOLS: &[&str] = &["list_task_lists", "list_tasks", "create_task"];
/// What the model is told a tool does.
pub(super) fn description_of(op: &str) -> &'static str {
    match op {
        "list_task_lists" => {
            "List the user's Google Tasks lists with their IDs. Most people have one; the \
             other tools use the default list unless given a taskListId."
        }
        "list_tasks" => {
            "List the tasks on one of the user's Google Tasks lists (their to-dos): title, \
             notes, due date and whether it is done. Open tasks only unless showCompleted \
             is true. A subtask names its parent."
        }
        "create_task" => {
            "Add a task to one of the user's Google Tasks lists, with optional notes and a \
             due date. It is created once per call, so don't repeat a call that succeeded."
        }
        _ => unreachable!("not a Tasks tool: {}", op),
    }
}

/// What a tool takes.
pub(super) fn schema_of(op: &str) -> Value {
    let list = json!({ "type": "string",
        "description": "The task list's ID, from list_task_lists (default: the user's default list)." });
    let date = |what: &str| {
        json!({ "type": "string", "description": format!("{what}, as a date (e.g. 2026-04-30).") })
    };
    let page_token = json!({ "type": "string",
        "description": "The nextPageToken of a previous call, to get the next page." });
    match op {
        "list_task_lists" => json!({ "type": "object", "properties": {} }),
        "list_tasks" => json!({ "type": "object", "properties": {
            "taskListId": list,
            "showCompleted": { "type": "boolean", "description": "Include tasks that are done (default false)." },
            "dueAfter": date("Only tasks due on or after this day"),
            "dueBefore": date("Only tasks due on or before this day"),
            "pageSize": { "type": "integer", "minimum": 1, "maximum": 100,
                "description": "How many to return (default 50, at most 100)." },
            "pageToken": page_token,
        } }),
        "create_task" => json!({ "type": "object", "properties": {
            "title": { "type": "string", "description": "What is to be done." },
            "notes": { "type": "string", "description": "Details for the task." },
            "due": date("The day it is due; tasks have no time of day"),
            "taskListId": list,
        }, "required": ["title"] }),
        _ => unreachable!("not a Tasks tool: {}", op),
    }
}

/// A day given as a date, or as a time whose date is taken (Tasks has no time of day).
pub(super) fn parse_day(s: &str, key: &str) -> Result<NaiveDate> {
    s.get(..10)
        .and_then(|day| NaiveDate::parse_from_str(day, "%Y-%m-%d").ok())
        .ok_or_else(|| anyhow!("{key}: invalid date {s:?}: use e.g. 2026-04-30"))
}
