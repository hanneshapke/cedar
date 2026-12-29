//! cedar's own Google Sheets tools, as the model sees them: the tabs of a spreadsheet and the values
//! in a range. Google's Sheets MCP server answers them (see `google_mcp`). Only reading; nothing
//! here writes a cell.

use serde_json::{json, Value};

/// The Sheets tools that `SHEETS_TOOLS=*` stands for.
pub(super) const TOOLS: &[&str] = &["get_spreadsheet", "read_range"];
/// How many rows `read_range` returns unless asked otherwise, and at most.
const DEFAULT_MAX_ROWS: u64 = 100;
const MAX_ROWS: u64 = 1000;
/// What the model is told a tool does.
pub(super) fn description_of(op: &str) -> &'static str {
    match op {
        "get_spreadsheet" => {
            "The tabs (sheets) of a Google Sheets spreadsheet with their names and sizes, \
             and its title, locale and link. Find spreadsheets with drive_search_files \
             (kind spreadsheet); the file's ID is the spreadsheet ID."
        }
        "read_range" => {
            "Read cells from a Google Sheets spreadsheet as rows: a whole tab (by name) or \
             an A1 range like 'Budget'!A1:F40. Large tabs come in parts: the \
             result says where to continue with startRow."
        }
        _ => unreachable!("not a Sheets tool: {}", op),
    }
}

/// What a tool takes.
pub(super) fn schema_of(op: &str) -> Value {
    let id = json!({ "type": "string",
        "description": "The spreadsheet's ID (its Drive file ID, from drive_search_files)." });
    match op {
        "get_spreadsheet" => json!({ "type": "object", "properties": {
            "spreadsheetId": id,
        }, "required": ["spreadsheetId"] }),
        "read_range" => json!({ "type": "object", "properties": {
            "spreadsheetId": id,
            "range": { "type": "string",
                "description": "A tab's name (e.g. Budget), or an A1 range (e.g. Budget!A1:F40, or A1:F40 on the first tab). Default: the first tab." },
            "startRow": { "type": "integer", "minimum": 1,
                "description": "For a tab given by name: the first row to return (default 1), to read the next part of a long tab." },
            "maxRows": { "type": "integer", "minimum": 1, "maximum": MAX_ROWS,
                "description": format!("How many rows to return (default {DEFAULT_MAX_ROWS}, at most {MAX_ROWS}).") },
        }, "required": ["spreadsheetId"] }),
        _ => unreachable!("not a Sheets tool: {}", op),
    }
}

/// The first row read_range's `input` asks for, and how many.
pub(super) fn row_window(input: &Value) -> (u64, u64) {
    let max_rows = input["maxRows"].as_u64().unwrap_or(DEFAULT_MAX_ROWS).clamp(1, MAX_ROWS);
    (input["startRow"].as_u64().unwrap_or(1).max(1), max_rows)
}

/// The rows of a `ValueRange`, at most `max_rows`. `window`: the row a window of a tab started
/// at, when a tab was read rather than an explicit range.
pub(super) fn render_rows(values: &Value, window: Option<u64>, max_rows: u64) -> Value {
    let mut rows: Vec<Value> = values["values"].as_array().cloned().unwrap_or_default();
    let total = rows.len() as u64;
    let truncated = total > max_rows;
    rows.truncate(max_rows as usize);
    // A window that came back full may have more below it.
    let more = if window.is_some() { total == max_rows } else { truncated };
    json!({
        "range": values["range"],
        "rows": rows,
        "rowCount": rows.len(),
        "more": more,
        "nextStartRow": window.filter(|_| more).map(|start| start + max_rows),
        "note": (window.is_none() && truncated).then(|| format!(
            "Only the first {max_rows} rows of the range are shown; read a smaller range, or the tab by name with startRow."
        )),
    })
}

/// Whether `s` names cells (`A1:F40`, `Sheet!A1:F40`, `Sheet!3:10`) rather than just a tab.
pub(super) fn is_a1_range(s: &str) -> bool {
    match s.split_once('!') {
        Some((_, cells)) => !cells.is_empty(),
        None => {
            s.contains(':')
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == ':' || c == '$')
        }
    }
}

/// A tab name in A1 notation: quoted, with quotes doubled.
pub(super) fn quote_tab(name: &str) -> String {
    format!("'{}'", name.trim_matches('\'').replace('\'', "''"))
}

pub(super) fn render_spreadsheet(s: &Value) -> Value {
    let sheets: Vec<Value> = s["sheets"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|sheet| {
                    let p = &sheet["properties"];
                    json!({
                        "title": p["title"],
                        "sheetId": p["sheetId"],
                        "index": p["index"],
                        "rows": p["gridProperties"]["rowCount"],
                        "columns": p["gridProperties"]["columnCount"],
                        "hidden": p["hidden"].as_bool().filter(|h| *h),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "spreadsheetId": s["spreadsheetId"],
        "title": s["properties"]["title"],
        "locale": s["properties"]["locale"],
        "timeZone": s["properties"]["timeZone"],
        "link": s["spreadsheetUrl"],
        "sheets": sheets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_and_tabs_are_told_apart() {
        assert!(is_a1_range("A1:F40"));
        assert!(is_a1_range("Budget!A1:F40"));
        assert!(is_a1_range("'Q1 2026'!3:10"));
        assert!(!is_a1_range("Budget"));
        assert!(!is_a1_range("Q1 2026"));
        assert!(!is_a1_range("Budget!"));
    }

    #[test]
    fn tab_names_are_quoted() {
        assert_eq!(quote_tab("Budget"), "'Budget'");
        assert_eq!(quote_tab("Ana's"), "'Ana''s'");
        assert_eq!(quote_tab("'Budget'"), "'Budget'");
    }

    #[test]
    fn spreadsheets_are_rendered_for_the_model() {
        let s = render_spreadsheet(&json!({
            "spreadsheetId": "s1", "spreadsheetUrl": "https://docs.google.com/x",
            "properties": { "title": "Budget", "locale": "en_US", "timeZone": "Europe/Zurich" },
            "sheets": [{ "properties": { "sheetId": 0, "title": "2026", "index": 0,
                "gridProperties": { "rowCount": 1000, "columnCount": 26 } } }],
        }));
        assert_eq!(s["title"], "Budget");
        assert_eq!(s["sheets"][0]["title"], "2026");
        assert_eq!(s["sheets"][0]["rows"], 1000);
        assert!(s["sheets"][0]["hidden"].is_null());
    }
}
