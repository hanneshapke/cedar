//! cedar's own Google tools, answered by Google's MCP servers instead of the REST APIs.
//!
//! A tool keeps its name, input and result whichever backend it uses, so what refers to one keeps
//! working when a server moves to MCP: an agent's selection, a tool somebody switched off, a call
//! held in the outbox, a saved check, and the chat's mail, calendar and Drive triggers, which read
//! the results. An [`Adapter`] is what differs: the server's name for the tool, its arguments and
//! its answer. What a server offers beyond these is passed on as the server describes it.

use super::calendar::{self, created_note, date_only, parse_time, parse_zone, recurrence, render_event};
use super::google::{page_size, required_str, str_arg, without_empty};
use super::{drive, gmail, sheets, slides, tasks};
use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Duration, NaiveDate, SecondsFormat, Utc};
use chrono_tz::Tz;
use serde_json::{json, Map, Value};

/// One of cedar's tools, and the tool of the service's MCP server that answers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Adapter {
    prefix: &'static str,
    /// cedar's name for the tool, without the prefix.
    op: &'static str,
    /// The server's.
    pub remote: &'static str,
}

const fn a(prefix: &'static str, op: &'static str, remote: &'static str) -> Adapter {
    Adapter { prefix, op, remote }
}

const ADAPTERS: &[Adapter] = &[
    a("gmail", "search_threads", "search_threads"),
    a("calendar", "list_calendars", "list_calendars"),
    a("calendar", "list_events", "list_events"),
    a("calendar", "get_event", "get_event"),
    a("calendar", "search_events", "search_events"),
    a("calendar", "suggest_time", "suggest_time"),
    a("calendar", "create_event", "create_event"),
    a("drive", "search_files", "search_files"),
    a("drive", "get_file", "get_file_metadata"),
    a("drive", "read_document", "read_file_content"),
    a("sheets", "get_spreadsheet", "get_spreadsheet"),
    a("sheets", "read_range", "get_values"),
    a("tasks", "list_task_lists", "list_task_lists"),
    a("tasks", "list_tasks", "list_tasks"),
    a("tasks", "create_task", "create_task"),
];

/// The most events or threads Google's servers return at once.
const SEARCH_PAGE_MAX: u64 = 50;
/// The ID Google's Tasks server gives everybody's default list, `@default` over REST.
const DEFAULT_TASK_LIST: &str = "~default";
const SPREADSHEET_FIELDS: &[&str] = &[
    "spreadsheetId",
    "spreadsheetUrl",
    "properties.title",
    "properties.locale",
    "properties.timeZone",
    "sheets.properties.sheetId",
    "sheets.properties.title",
    "sheets.properties.index",
    "sheets.properties.hidden",
    "sheets.properties.gridProperties.rowCount",
    "sheets.properties.gridProperties.columnCount",
];

/// The tools cedar has for a service over the REST API.
pub fn rest_tools(prefix: &str) -> &'static [&'static str] {
    match prefix {
        "gmail" => gmail::TOOLS,
        "calendar" => calendar::TOOLS,
        "drive" => drive::TOOLS,
        "sheets" => sheets::TOOLS,
        "slides" => slides::TOOLS,
        "tasks" => tasks::TOOLS,
        _ => &[],
    }
}

/// The tools of a service that stay on the REST API whatever the backend. `drive_download_file`
/// puts files of up to 25 MB in the workspace; the MCP server sends a file as base64 text, more
/// than cedar takes of an answer.
pub fn rest_only(prefix: &str) -> &'static [&'static str] {
    match prefix {
        "drive" => &["download_file"],
        _ => &[],
    }
}

/// The adapters of a service's tools.
pub fn adapters(prefix: &str) -> impl Iterator<Item = Adapter> + '_ {
    ADAPTERS.iter().copied().filter(move |a| a.prefix == prefix)
}

impl Adapter {
    pub fn op(&self) -> &'static str {
        self.op
    }

    /// Whether the tool may be called outside a run, as over REST.
    pub fn pollable(&self) -> bool {
        matches!(
            (self.prefix, self.op),
            ("gmail", "search_threads")
                | ("calendar", "list_calendars" | "list_events" | "search_events")
                | ("drive", "search_files")
                | ("tasks", "list_task_lists" | "list_tasks")
        )
    }

    /// The tool's description and input schema, or `None` to offer the server's own.
    pub fn definition(&self) -> Option<(&'static str, Value)> {
        let (description, mut schema) = match self.prefix {
            "gmail" => (gmail::description_of(self.op), gmail::schema_of(self.op)),
            "calendar" if self.op == "suggest_time" => return None,
            "calendar" => (calendar::description_of(self.op), calendar::schema_of(self.op)),
            "drive" => (drive::description_of(self.op), drive::schema_of(self.op)),
            "sheets" => (sheets::description_of(self.op), sheets::schema_of(self.op)),
            _ => (tasks::description_of(self.op), tasks::schema_of(self.op)),
        };
        // Where Google's server can't do what the REST API does, or does more.
        let mut drop = |key: &str| {
            if let Some(properties) = schema["properties"].as_object_mut() {
                properties.remove(key);
            }
        };
        let description = match (self.prefix, self.op) {
            ("calendar", "list_events") => {
                schema["properties"]["endTime"]["description"] = json!(
                    "The end of the range (default: 7 days after the start), ISO 8601 (e.g. \
                     2026-04-30T09:00:00). Without a UTC offset it is in the user's time zone."
                );
                description
            }
            ("calendar", "get_event") => {
                drop("timeZone");
                description
            }
            ("calendar", "search_events") => {
                "Search the user's Google Calendar for events about something: words or a short \
                 description. With calendarId, startTime or endTime, only events that contain the \
                 words, from 180 days ago onward unless startTime is given."
            }
            ("drive", "read_document") => {
                drop("format");
                "Read a file in the user's Google Drive as text: a Google Doc, Sheet or Slides \
                 file, a PDF, a Word, Excel or PowerPoint file, or a text file. Use \
                 sheets_get_spreadsheet and sheets_read_range for a spreadsheet's tabs and cells. \
                 Long documents come in parts: the result says where to continue with offset."
            }
            ("sheets", "read_range") => {
                drop("valueRender");
                "Read cells from a Google Sheets spreadsheet as rows: a whole tab (by name) or an \
                 A1 range like 'Budget'!A1:F40. Large tabs come in parts: the result says where \
                 to continue with startRow."
            }
            ("tasks", "list_task_lists") => {
                drop("pageToken");
                description
            }
            _ => description,
        };
        Some((description, schema))
    }

    /// The server's tool to call for `input`, and its arguments. `zone`: the run's time zone.
    pub fn request(&self, input: &Value, zone: Option<&str>, now: DateTime<Utc>) -> Result<(&'static str, Map<String, Value>)> {
        let mut remote = self.remote;
        let args = match (self.prefix, self.op) {
            ("gmail", _) => json!({
                "query": input["query"],
                "pageSize": page_size(input, 10, SEARCH_PAGE_MAX),
                "pageToken": input["pageToken"],
                "includeTrash": input["includeTrash"],
            }),
            ("calendar", "list_calendars") => json!({
                "pageSize": page_size(input, 100, 250),
                "pageToken": input["pageToken"],
            }),
            ("calendar", "list_events") => list_events(input, str_arg(input, "fullText"), 50, now)?,
            ("calendar", "search_events") => {
                let query = required_str(input, "query")?;
                // The server's search takes words only, and looks at the primary calendar.
                if ["calendarId", "startTime", "endTime"].iter().any(|k| str_arg(input, k).is_some()) {
                    remote = "list_events";
                    let mut bounded = input.clone();
                    let end = str_arg(input, "endTime").map(|s| parse_time(s, Tz::UTC)).transpose()?;
                    if str_arg(input, "startTime").is_none() {
                        let from = end.unwrap_or(now).min(now) - Duration::days(calendar::SEARCH_LOOKBACK_DAYS);
                        bounded["startTime"] = json!(stamp(from));
                    }
                    if end.is_none() {
                        let from = parse_time(required_str(&bounded, "startTime")?, Tz::UTC)?;
                        bounded["endTime"] = json!(stamp(from.max(now) + Duration::days(365)));
                    }
                    list_events(&bounded, Some(query), 25, now)?
                } else {
                    json!({
                        "query": query,
                        "pageSize": page_size(input, 25, SEARCH_PAGE_MAX),
                        "pageToken": input["pageToken"],
                    })
                }
            }
            ("calendar", "get_event") => json!({
                "calendarId": input["calendarId"],
                "eventId": required_str(input, "eventId")?,
            }),
            ("calendar", "create_event") => create_event(input)?,
            ("calendar", _) => {
                // Required by the server, empty too when only the user takes part.
                let mut args = input.as_object().cloned().unwrap_or_default();
                args.entry("attendeeEmails").or_insert_with(|| json!([]));
                return Ok((remote, args));
            }
            ("drive", "search_files") => {
                let terms = drive::search_terms(input, "title", |folder| format!("parentId = '{folder}'"))?;
                json!({
                    "query": terms.join(" and "),
                    "pageSize": page_size(input, 20, 100),
                    "pageToken": input["pageToken"],
                    // Matches of words come by relevance; ordering by date would hide that.
                    "orderBy": str_arg(input, "query").is_none().then_some("modifiedTime desc"),
                    "includeRichMetadata": true,
                    "excludeContentSnippets": true,
                })
            }
            ("drive", "get_file") => json!({
                "fileId": required_str(input, "fileId")?,
                "includeRichMetadata": true,
                "excludeContentSnippets": true,
            }),
            ("drive", _) => json!({ "fileId": required_str(input, "fileId")? }),
            ("sheets", "get_spreadsheet") => json!({
                "spreadsheetId": required_str(input, "spreadsheetId")?,
                "fields": SPREADSHEET_FIELDS,
            }),
            ("sheets", _) => {
                if str_arg(input, "valueRender").is_some_and(|r| r != "formatted") {
                    bail!("valueRender is not available through Google's MCP server: values come as the server gives them");
                }
                json!({
                    "spreadsheetId": required_str(input, "spreadsheetId")?,
                    "range": rows_wanted(input).0,
                })
            }
            ("tasks", "list_task_lists") => json!({}),
            ("tasks", "list_tasks") => {
                let day = |key| str_arg(input, key).map(|d| tasks::parse_day(d, key)).transpose();
                let (after, before) = (day("dueAfter")?, day("dueBefore")?);
                let mut filter = json!({
                    "taskListId": task_list(input),
                    "state": if input["showCompleted"].as_bool() == Some(true) { "ALL" } else { "UNCOMPLETED" },
                });
                if after.is_some() || before.is_some() {
                    filter["timeFilter"] = without_empty(json!({
                        "property": "SCHEDULED_TIME",
                        "startDate": after.map(|d| d.to_string()),
                        "endDate": before.map(|d| d.to_string()),
                    }));
                }
                json!({
                    "filter": filter,
                    "pageSize": page_size(input, 50, 100),
                    "pageToken": input["pageToken"],
                })
            }
            _ => {
                let due = str_arg(input, "due").map(|d| tasks::parse_day(d, "due")).transpose()?;
                json!({
                    "title": required_str(input, "title")?,
                    "description": input["notes"],
                    "taskListId": task_list(input),
                    "scheduledDate": due.map(|d| d.to_string()),
                    "timeZone": due.and(zone),
                })
            }
        };
        let Value::Object(args) = without_empty(args) else { unreachable!("arguments are an object") };
        Ok((remote, args))
    }

    /// The server's answer in the form the tool gives over REST. `result` is a JSON object;
    /// `Err` when it says the call could not be answered.
    pub fn reply(&self, input: &Value, result: &Value, zone: Option<&str>, now: DateTime<Utc>, max_output: usize) -> Result<Value> {
        let list = |key: &str, f: &dyn Fn(&Value) -> Value| -> Vec<Value> {
            result[key].as_array().into_iter().flatten().map(f).collect()
        };
        let mut out = match (self.prefix, self.op) {
            ("gmail", _) => json!({
                "threads": list("threads", &thread),
                "nextPageToken": result["nextPageToken"],
                // What Google left out, and why (spam, suspected prompt injection...).
                "omitted": result["omittedContent"]["omittedReasonCounts"],
            }),
            ("calendar", "list_calendars") => json!({
                "calendars": list("calendars", &|c| json!({
                    "id": c["id"], "name": c["summary"], "timeZone": c["timeZone"], "description": c["description"],
                })),
                "nextPageToken": result["nextPageToken"],
            }),
            ("calendar", "list_events" | "search_events") => json!({
                "calendarId": str_arg(input, "calendarId").unwrap_or("primary"),
                "events": list("events", &|e| render_event(&event(e), false)),
                "nextPageToken": result["nextPageToken"],
            }),
            ("calendar", "get_event") => json!({ "event": render_event(&event(result), true) }),
            ("calendar", "create_event") => json!({
                "calendarId": str_arg(input, "calendarId").unwrap_or("primary"),
                "event": render_event(&event(result), true),
                "note": created_note(guests(input)?.len()),
            }),
            ("calendar", _) => result.clone(),
            ("drive", "search_files") => json!({
                "files": list("files", &|f| drive::render_file(&file(f))),
                "nextPageToken": result["nextPageToken"],
            }),
            ("drive", "get_file") => json!({ "file": drive::render_file(&file(result)) }),
            ("drive", _) => {
                let title = result["title"].as_str().unwrap_or("the file");
                if result["textFormattingNotSupported"].as_bool() == Some(true) {
                    bail!("{title} can't be read as text; save it with drive_download_file and then use read_document on the saved file");
                }
                let mut out = drive::part_of(result["fileContent"].as_str().unwrap_or_default(), input, max_output)?;
                out["file"] = json!({ "id": input["fileId"], "name": result["title"], "link": result["viewUrl"] });
                out
            }
            ("sheets", "get_spreadsheet") => sheets::render_spreadsheet(&result["content"]),
            ("sheets", _) => {
                let (_, max_rows) = sheets::row_window(input);
                sheets::render_rows(result, rows_wanted(input).1, max_rows)
            }
            ("tasks", "list_task_lists") => json!({
                "taskLists": list("taskLists", &|l| json!({ "id": l["id"], "title": l["title"], "updated": l["lastModified"] })),
                "more": result["hasMoreItems"].as_bool().filter(|m| *m),
            }),
            ("tasks", "list_tasks") => json!({
                "taskListId": task_list(input),
                "tasks": list("tasks", &task),
                "nextPageToken": result["nextPageToken"],
            }),
            _ => json!({ "task": task(result), "note": "The task is on the list." }),
        };
        if self.prefix == "calendar" {
            // The model has no clock, and needs one for "this week".
            let zone = [str_arg(input, "timeZone"), result["timeZone"].as_str(), zone]
                .into_iter()
                .flatten()
                .find_map(|z| parse_zone(z).ok())
                .unwrap_or(Tz::UTC);
            calendar::add_now(&mut out, zone, now);
        }
        Ok(without_empty(out))
    }
}

fn stamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// A time as given, `by` later, with its UTC offset if it had one: without one, the server reads
/// it in the user's time zone. A bare date is its midnight.
fn shifted(s: &str, by: Duration) -> Result<String> {
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Ok((t + by).to_rfc3339());
    }
    Ok((parse_time(s, Tz::UTC)? + by).format("%Y-%m-%dT%H:%M:%S").to_string())
}

fn list_events(input: &Value, words: Option<&str>, page: u64, now: DateTime<Utc>) -> Result<Value> {
    let time = |key| str_arg(input, key).map(|s| shifted(s, Duration::zero())).transpose();
    let end = time("endTime")?;
    let start = match (time("startTime")?, &end) {
        // The server starts now by default; a range that ended in the past wants what was before.
        (None, Some(e)) if parse_time(e, Tz::UTC)? <= now => Some(shifted(e, -Duration::days(30))?),
        (start, _) => start,
    };
    Ok(json!({
        "calendarId": input["calendarId"],
        "startTime": start,
        "endTime": end,
        "fullText": words,
        "pageSize": page_size(input, page, 250),
        "pageToken": input["pageToken"],
        "timeZone": input["timeZone"],
        "orderBy": "startTime",
    }))
}

fn create_event(input: &Value) -> Result<Value> {
    let start = required_str(input, "startTime")?;
    let end = str_arg(input, "endTime");
    let all_day = input["allDay"].as_bool().unwrap_or(date_only(start).is_some());
    let (from, to) = if all_day {
        let first = day(start)?;
        let last = end.map(day).transpose()?.unwrap_or(first);
        if last < first {
            bail!("endTime must not be before startTime");
        }
        // The server's end is the day after the last one; cedar's is the last one.
        let after = last.succ_opt().ok_or_else(|| anyhow!("endTime is out of range"))?;
        (format!("{first}T00:00:00"), format!("{after}T00:00:00"))
    } else {
        let to = match end {
            Some(end) => shifted(end, Duration::zero())?,
            None => shifted(start, Duration::hours(1))?,
        };
        (shifted(start, Duration::zero())?, to)
    };
    let guests = guests(input)?;
    Ok(json!({
        "summary": required_str(input, "summary")?,
        "startTime": from,
        "endTime": to,
        "allDay": all_day.then_some(true),
        "description": input["description"],
        "location": input["location"],
        "attendees": guests.iter().map(|email| json!({ "email": email })).collect::<Vec<_>>(),
        "notificationLevel": (!guests.is_empty()).then_some("ALL"),
        "addGoogleMeetUrl": input["addGoogleMeetUrl"],
        "recurrenceData": recurrence(input)?,
        "calendarId": input["calendarId"],
        "timeZone": input["timeZone"],
    }))
}

/// The guests of a new event: cedar's `attendeeEmails`, or `attendees` as Google's server names
/// them, which a call held before cedar had its own inputs here may carry.
fn guests(input: &Value) -> Result<Vec<String>> {
    match input["attendees"].as_array() {
        Some(list) if !list.is_empty() => {
            let emails: Vec<&str> = list.iter().filter_map(|g| g["email"].as_str().or_else(|| g.as_str())).collect();
            if emails.len() < list.len() {
                bail!("attendees: every guest needs an email");
            }
            let mut all = calendar::guests(&json!({ "attendeeEmails": emails }))?;
            all.extend(calendar::guests(input)?.into_iter().filter(|g| !emails.contains(&g.as_str())));
            Ok(all)
        }
        _ => calendar::guests(input),
    }
}

/// The date of a date or a time, as written.
fn day(s: &str) -> Result<NaiveDate> {
    s.get(..10)
        .and_then(date_only)
        .ok_or_else(|| anyhow!("invalid date {s:?}: use ISO 8601, e.g. 2026-04-30"))
}

/// An event of the MCP server's with the REST API's names, for [`render_event`].
fn event(e: &Value) -> Value {
    let mut out = e.clone();
    if !out.is_object() {
        return json!({});
    }
    if let Some(kind) = e["eventType"].as_str() {
        out["eventType"] = json!(kind.to_ascii_lowercase());
    }
    let video = &e["conferenceData"]["videoEntryPoint"]["uri"];
    let link = if video.is_string() { video } else { &e["conferenceUrl"] };
    if link.is_string() {
        out["hangoutLink"] = link.clone();
    }
    for guest in out["attendees"].as_array_mut().into_iter().flatten() {
        if guest["optionalAttendee"] == true {
            guest["optional"] = json!(true);
        }
    }
    out
}

/// A thread as `gmail_search_threads` lists it over REST: described by its first message's
/// subject and sender and its last message's date. The server gives up to five of its messages.
fn thread(t: &Value) -> Value {
    let mut messages: Vec<&Value> = t["messages"].as_array().into_iter().flatten().collect();
    // RFC 3339 in UTC, so the text sorts by time.
    messages.sort_by_key(|m| m["date"].as_str().unwrap_or_default());
    let count = t["messageCount"].as_u64().unwrap_or(messages.len() as u64);
    let (Some(first), Some(last)) = (messages.first(), messages.last()) else {
        return json!({ "id": t["id"], "messageCount": count });
    };
    let sender = |m: &Value| {
        let address = m["sender"].as_str()?;
        let name = m["addressDisplayNames"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|n| n["emailAddress"] == address)
            .and_then(|n| n["displayName"].as_str());
        Some(name.map_or_else(|| address.to_string(), |n| format!("{n} <{address}>")))
    };
    let unread = messages.iter().any(|m| m["labelIds"].as_array().is_some_and(|l| l.iter().any(|l| l == "UNREAD")));
    json!({
        "id": t["id"],
        "subject": first["subject"],
        "from": sender(first),
        "lastFrom": (count > 1).then(|| sender(last)).flatten(),
        "date": last["date"],
        "messageCount": count,
        "unread": unread,
        "labels": last["labelIds"],
        "snippet": last["snippet"],
    })
}

/// A file of the MCP server's with the REST API's names, for [`drive::render_file`].
fn file(f: &Value) -> Value {
    json!({
        "id": f["id"],
        "name": f["title"],
        "mimeType": f["mimeType"],
        "size": f["fileSize"],
        "createdTime": f["createdTime"],
        "modifiedTime": f["modifiedTime"],
        "owners": [{ "displayName": f["ownerName"], "emailAddress": f["owner"] }],
        "lastModifyingUser": { "displayName": f["lastModifyingUserName"], "emailAddress": f["lastModifyingUserEmail"] },
        "parents": [f["parentId"]],
        "webViewLink": f["viewUrl"],
        "description": f["description"],
    })
}

/// The range to read, and the row it starts at when it is a window of a tab.
fn rows_wanted(input: &Value) -> (String, Option<u64>) {
    let (start, max) = sheets::row_window(input);
    let rows = format!("{start}:{}", start + max - 1);
    match str_arg(input, "range") {
        Some(r) if sheets::is_a1_range(r) => (r.to_string(), None),
        Some(tab) => (format!("{}!{rows}", sheets::quote_tab(tab)), Some(start)),
        // Without a tab, A1 notation means the first one.
        None => (rows, Some(start)),
    }
}

fn task_list(input: &Value) -> &str {
    str_arg(input, "taskListId").filter(|l| *l != "@default").unwrap_or(DEFAULT_TASK_LIST)
}

fn task(t: &Value) -> Value {
    json!({
        "id": t["id"],
        "title": t["title"],
        "notes": t["description"],
        "due": if t["scheduledDate"].is_string() { &t["scheduledDate"] } else { &t["deadlineDate"] },
        "deadline": t["deadlineDate"],
        "done": t["completed"].as_bool().filter(|d| *d),
        "parentTaskId": t["parentTaskId"],
        "link": t["link"],
        "updated": t["lastModified"],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        "2026-10-12T16:00:00Z".parse().unwrap()
    }

    fn adapter(prefix: &str, op: &str) -> Adapter {
        adapters(prefix).find(|a| a.op == op).unwrap()
    }

    fn request(prefix: &str, op: &str, input: Value) -> (&'static str, Value) {
        let (remote, args) = adapter(prefix, op).request(&input, Some("Europe/Zurich"), now()).unwrap();
        (remote, Value::Object(args))
    }

    fn reply(prefix: &str, op: &str, input: Value, result: Value) -> Value {
        adapter(prefix, op).reply(&input, &result, Some("Europe/Zurich"), now(), 100_000).unwrap()
    }

    #[test]
    fn every_adapter_is_of_a_tool_cedar_has() {
        for a in ADAPTERS {
            assert!(rest_tools(a.prefix).contains(&a.op), "{a:?}");
            if let Some((description, schema)) = a.definition() {
                assert!(!description.is_empty());
                assert_eq!(schema["type"], "object", "{a:?}");
            }
        }
        // Every tool of a service whose names differ is adapted, or stays on REST.
        for prefix in ["calendar", "drive", "sheets", "tasks"] {
            for op in rest_tools(prefix) {
                assert!(rest_only(prefix).contains(op) || adapters(prefix).any(|a| a.op == *op), "{prefix}_{op}");
            }
        }
    }

    #[test]
    fn threads_look_as_they_do_over_rest() {
        let result = json!({ "threads": [{ "id": "t1", "messageCount": 7, "messages": [
            { "id": "m7", "date": "2026-10-12T09:00:00Z", "sender": "bo@x.org", "subject": "Re: Lunch", "snippet": "Yes", "labelIds": ["INBOX", "UNREAD"] },
            { "id": "m1", "date": "2026-10-11T09:00:00Z", "sender": "ana@x.org", "subject": "Lunch", "snippet": "Lunch?",
              "addressDisplayNames": [{ "displayName": "Ana", "emailAddress": "ana@x.org" }] },
        ] }], "nextPageToken": "p2" });
        assert_eq!(
            reply("gmail", "search_threads", json!({}), result),
            json!({ "threads": [{
                "id": "t1", "subject": "Lunch", "from": "Ana <ana@x.org>", "lastFrom": "bo@x.org",
                "date": "2026-10-12T09:00:00Z", "messageCount": 7, "unread": true,
                "labels": ["INBOX", "UNREAD"], "snippet": "Yes",
            }], "nextPageToken": "p2" })
        );
        // Google answers `{}` when nothing matches; the trigger still needs a list.
        assert_eq!(reply("gmail", "search_threads", json!({}), json!({})), json!({}));
    }

    #[test]
    fn events_are_asked_for_and_shown_as_over_rest() {
        let (remote, args) = request("calendar", "list_events", json!({ "startTime": "2026-10-13", "endTime": "2026-10-14T00:00:00+02:00" }));
        assert_eq!(remote, "list_events");
        assert_eq!(args, json!({ "startTime": "2026-10-13T00:00:00", "endTime": "2026-10-14T00:00:00+02:00", "pageSize": 50, "orderBy": "startTime" }));
        // Only an end, in the past: what came before it.
        let (_, args) = request("calendar", "list_events", json!({ "endTime": "2026-10-01" }));
        assert_eq!(args["startTime"], "2026-09-01T00:00:00");

        let out = reply("calendar", "list_events", json!({}), json!({ "timeZone": "America/Los_Angeles", "events": [
            { "id": "e1", "summary": "Standup", "status": "confirmed", "eventType": "DEFAULT",
              "created": "2026-10-01T00:00:00Z", "organizer": { "email": "ana@x.org" },
              "start": { "dateTime": "2026-10-13T09:00:00-07:00" }, "end": { "dateTime": "2026-10-13T09:15:00-07:00" },
              "conferenceData": { "videoEntryPoint": { "uri": "https://meet.google.com/x" } } },
            { "id": "e2", "summary": "Away", "eventType": "OUT_OF_OFFICE", "start": { "date": "2026-10-14" }, "end": { "date": "2026-10-15" } },
        ] }));
        assert_eq!(out["now"], "Monday, 2026-10-12T09:00:00-07:00");
        assert_eq!(out["timeZone"], "America/Los_Angeles");
        assert_eq!(out["events"][0], json!({
            "id": "e1", "summary": "Standup", "start": "2026-10-13T09:00:00-07:00", "end": "2026-10-13T09:15:00-07:00",
            "organizer": "ana@x.org", "meetingLink": "https://meet.google.com/x", "created": "2026-10-01T00:00:00Z",
        }));
        assert_eq!((&out["events"][1]["allDay"], &out["events"][1]["eventType"]), (&json!(true), &json!("out_of_office")));
    }

    #[test]
    fn a_search_with_bounds_lists_instead() {
        let (remote, args) = request("calendar", "search_events", json!({ "query": "dentist" }));
        assert_eq!((remote, args), ("search_events", json!({ "query": "dentist", "pageSize": 25 })));
        let (remote, args) = request("calendar", "search_events", json!({ "query": "dentist", "calendarId": "c1" }));
        assert_eq!(remote, "list_events");
        assert_eq!(args, json!({ "calendarId": "c1", "fullText": "dentist", "pageSize": 25, "orderBy": "startTime",
            "startTime": "2026-04-15T16:00:00+00:00", "endTime": "2027-10-12T16:00:00+00:00" }));
    }

    #[test]
    fn an_event_is_made_as_over_rest() {
        let (_, args) = request("calendar", "create_event", json!({ "summary": "Sync", "startTime": "2026-10-13T09:00", "attendeeEmails": ["bo@x.org"], "recurrence": "RRULE:FREQ=WEEKLY;BYDAY=MO,WE" }));
        assert_eq!(args, json!({ "summary": "Sync", "startTime": "2026-10-13T09:00:00", "endTime": "2026-10-13T10:00:00",
            "attendees": [{ "email": "bo@x.org" }], "notificationLevel": "ALL", "recurrenceData": ["RRULE:FREQ=WEEKLY;BYDAY=MO,WE"] }));
        // cedar's end of an all-day event is its last day, Google's the day after.
        let (_, args) = request("calendar", "create_event", json!({ "summary": "Trip", "startTime": "2026-10-13", "endTime": "2026-10-15" }));
        assert_eq!(args, json!({ "summary": "Trip", "startTime": "2026-10-13T00:00:00", "endTime": "2026-10-16T00:00:00", "allDay": true }));
        let (_, args) = request("calendar", "create_event", json!({ "summary": "Sync", "startTime": "2026-10-13T09:00", "attendees": [{ "email": "bo@x.org" }] }));
        assert_eq!(args["attendees"], json!([{ "email": "bo@x.org" }]));
        let bad = adapter("calendar", "create_event").request(&json!({ "summary": "x", "startTime": "2026-10-13", "attendeeEmails": ["bo"] }), None, now());
        assert!(bad.unwrap_err().to_string().contains("not an email address"));
    }

    #[test]
    fn drive_files_are_found_and_read() {
        let (remote, args) = request("drive", "search_files", json!({ "folderId": "it's", "kind": "pdf", "name": "Plan", "pageSize": 100 }));
        assert_eq!(remote, "search_files");
        assert_eq!(args["query"], r"title contains 'Plan' and mimeType = 'application/pdf' and parentId = 'it\'s'");
        assert_eq!((&args["orderBy"], &args["pageSize"]), (&json!("modifiedTime desc"), &json!(100)));
        let out = reply("drive", "search_files", json!({}), json!({ "files": [{ "id": "f1", "title": "Plan", "mimeType": "application/pdf",
            "fileSize": "12", "owner": "ana@x.org", "ownerName": "Ana", "parentId": "d1", "viewUrl": "https://x", "modifiedTime": "2026-10-01T00:00:00Z" }] }));
        assert_eq!(out["files"][0], json!({ "id": "f1", "name": "Plan", "kind": "PDF", "mimeType": "application/pdf", "size": 12,
            "owner": "Ana <ana@x.org>", "folderId": "d1", "link": "https://x", "modifiedTime": "2026-10-01T00:00:00Z" }));

        assert_eq!(request("drive", "read_document", json!({ "fileId": "f1", "offset": 5 })), ("read_file_content", json!({ "fileId": "f1" })));
        let out = reply("drive", "read_document", json!({ "fileId": "f1", "offset": 6 }), json!({ "title": "Plan", "fileContent": "Hello world" }));
        assert_eq!((&out["content"], &out["totalChars"], &out["file"]["name"]), (&json!("world"), &json!(11), &json!("Plan")));
        let unreadable = json!({ "title": "x.bin", "textFormattingNotSupported": true });
        let err = adapter("drive", "read_document").reply(&json!({}), &unreadable, None, now(), 1000).unwrap_err();
        assert!(err.to_string().contains("drive_download_file"), "{err}");
    }

    #[test]
    fn sheets_are_read_in_windows() {
        assert_eq!(request("sheets", "read_range", json!({ "spreadsheetId": "s", "range": "Ana's", "startRow": 11, "maxRows": 2 })),
            ("get_values", json!({ "spreadsheetId": "s", "range": "'Ana''s'!11:12" })));
        assert_eq!(request("sheets", "read_range", json!({ "spreadsheetId": "s" })).1["range"], "1:100");
        let out = reply("sheets", "read_range", json!({ "range": "Ana's", "startRow": 11, "maxRows": 2 }), json!({ "range": "x", "values": [["a"], ["b"]] }));
        assert_eq!((&out["more"], &out["nextStartRow"]), (&json!(true), &json!(13)));
        let out = reply("sheets", "get_spreadsheet", json!({}), json!({ "content": { "spreadsheetId": "s", "properties": { "title": "Budget" } } }));
        assert_eq!(out["title"], "Budget");
        let formula = adapter("sheets", "read_range").request(&json!({ "spreadsheetId": "s", "valueRender": "formula" }), None, now());
        assert!(formula.is_err(), "not silently answered with values");
    }

    #[test]
    fn tasks_are_listed_and_added() {
        let (_, args) = request("tasks", "list_tasks", json!({ "dueBefore": "2026-10-20", "taskListId": "@default" }));
        assert_eq!(args, json!({ "pageSize": 50, "filter": { "taskListId": "~default", "state": "UNCOMPLETED",
            "timeFilter": { "property": "SCHEDULED_TIME", "endDate": "2026-10-20" } } }));
        let (_, args) = request("tasks", "create_task", json!({ "title": "Renew passport", "notes": "DS-82", "due": "2026-12-01T17:00:00Z" }));
        assert_eq!(args, json!({ "title": "Renew passport", "description": "DS-82", "taskListId": "~default",
            "scheduledDate": "2026-12-01", "timeZone": "Europe/Zurich" }));
        let out = reply("tasks", "create_task", json!({}), json!({ "id": "t1", "title": "Renew passport", "scheduledDate": "2026-12-01" }));
        assert_eq!(out["task"], json!({ "id": "t1", "title": "Renew passport", "due": "2026-12-01" }));
    }
}
