//! cedar's own Google Calendar tools, as the model sees them: what they take and what they give.
//! Google's Calendar MCP server answers them (see `google_mcp`).
//!
//! Reading, and `create_event`, which adds an event; nothing here changes, deletes, or answers
//! one. An event with guests makes Google email them an invitation, so such a call waits for the
//! user's OK like mail does (see [`crate::approvals`]).
//!
//! Times without a UTC offset are read in the user's calendar time zone, and results are given
//! together with the current time: the model has no clock of its own, and needs one to resolve
//! "this week".

use super::fetch::html_to_text;
use super::google::str_list;
use super::truncate_output;
use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::{json, Value};

/// The Calendar tools that `CALENDAR_TOOLS=*` stands for.
pub(super) const TOOLS: &[&str] = &[
    "list_calendars",
    "list_events",
    "get_event",
    "search_events",
    "suggest_time",
    "create_event",
];
/// Event descriptions in a list are cut to this many bytes; get_event gives them in full.
const LIST_DESCRIPTION_MAX: usize = 300;
/// search_events looks back this far unless given a start.
pub(super) const SEARCH_LOOKBACK_DAYS: i64 = 180;
/// What the model is told a tool does.
pub(super) fn description_of(op: &str) -> &'static str {
    match op {
        "list_calendars" => {
            "List the user's Google calendars (their own and those they subscribe to) with \
             IDs and time zones. Also returns the current date and time in the user's time \
             zone: call it first if you need today's date."
        }
        "list_events" => {
            "List events on one of the user's Google calendars in a time range, in start \
             order, with recurring events expanded. Times without a UTC offset (e.g. \
             2026-04-30T09:00:00, or just 2026-04-30 for midnight) are in the user's time \
             zone. startTime defaults to now. Also returns the current date and time."
        }
        "get_event" => {
            "Get one calendar event in full: description, attendees and their responses, \
             meeting link, and recurrence. Get event IDs from list_events or search_events."
        }
        "search_events" => {
            "Search the user's Google Calendar for events about something: words or a short \
             description. With calendarId, startTime or endTime, only events that contain the \
             words, from 180 days ago onward unless startTime is given."
        }
        "create_event" => {
            "Add an event to one of the user's Google calendars. Times without a UTC offset \
             are in the user's time zone; get today's date from list_calendars or list_events \
             first rather than guessing it. Without endTime a timed event lasts an hour. For \
             an all-day event give dates (2026-04-30) as startTime and, if it spans several \
             days, the last day as endTime. Google emails an invitation to everyone in \
             attendeeEmails, so name guests only when the user asked for them. Returns the \
             event with its link; it is created once per call, so don't repeat a call that \
             succeeded."
        }
        _ => unreachable!("not a Calendar tool: {}", op),
    }
}

/// What a tool takes.
pub(super) fn schema_of(op: &str) -> Value {
    let calendar_id = json!({ "type": "string",
        "description": "The calendar's ID, from list_calendars (default: the user's primary calendar)." });
    let time = |what: &str| {
        json!({ "type": "string", "description": format!(
            "{what}, ISO 8601 (e.g. 2026-04-30T09:00:00). Without a UTC offset it is in the user's time zone.") })
    };
    let zone = json!({ "type": "string",
        "description": "An IANA time zone (e.g. Europe/Zurich) for times without an offset and for the results; only if the user names one. Default: the user's calendar time zone." });
    let page = |default: u64, max: u64| {
        json!({ "type": "integer", "minimum": 1, "maximum": max,
                "description": format!("How many to return (default {default}, at most {max}).") })
    };
    let page_token = json!({ "type": "string",
        "description": "The nextPageToken of a previous call, to get the next page." });
    match op {
        "list_calendars" => json!({ "type": "object", "properties": {
            "pageSize": page(100, 250),
            "pageToken": page_token,
        } }),
        "list_events" => json!({ "type": "object", "properties": {
            "calendarId": calendar_id,
            "startTime": time("The start of the range (default: now)"),
            "endTime": time("The end of the range (default: 7 days after the start)"),
            "fullText": { "type": "string", "description": "Only events containing these words." },
            "pageSize": page(50, 250),
            "pageToken": page_token,
            "timeZone": zone,
        } }),
        "get_event" => json!({ "type": "object", "properties": {
            "calendarId": calendar_id,
            "eventId": { "type": "string", "description": "The event's ID." },
        }, "required": ["eventId"] }),
        "search_events" => json!({ "type": "object", "properties": {
            "query": { "type": "string", "description": "Words to search for." },
            "calendarId": calendar_id,
            "startTime": time("Only events after this time (default: 180 days ago)"),
            "endTime": time("Only events before this time"),
            "pageSize": page(25, 250),
            "pageToken": page_token,
            "timeZone": zone,
        }, "required": ["query"] }),
        "create_event" => json!({ "type": "object", "properties": {
            "summary": { "type": "string", "description": "The event's title." },
            "startTime": time("When it starts; a date alone (2026-04-30) makes an all-day event"),
            "endTime": time("When it ends (default: an hour after the start); for an all-day event its last day (default: the same day)"),
            "allDay": { "type": "boolean", "description": "An all-day event; only the dates of startTime and endTime count. Default: true when startTime is a date without a time." },
            "description": { "type": "string", "description": "Notes for the event." },
            "location": { "type": "string", "description": "Where it takes place: an address or a place's name." },
            "attendeeEmails": { "type": "array", "items": { "type": "string" },
                "description": "Email addresses of guests. Google sends each an invitation. Leave out for an event that is only the user's." },
            "addGoogleMeetUrl": { "type": "boolean", "description": "Add a Google Meet video call (default false)." },
            "recurrence": { "type": "array", "items": { "type": "string" },
                "description": "For a repeating event, iCalendar rules, e.g. [\"RRULE:FREQ=WEEKLY;BYDAY=TU;COUNT=10\"]." },
            "calendarId": calendar_id,
            "timeZone": zone,
        }, "required": ["summary", "startTime"] }),
        _ => unreachable!("not a Calendar tool: {}", op),
    }
}

/// The guests of a new event, each checked to look like an address.
pub(super) fn guests(input: &Value) -> Result<Vec<String>> {
    let guests = str_list(input, "attendeeEmails");
    for email in &guests {
        let (name, domain) = email.split_once('@').unwrap_or_default();
        if name.is_empty() || domain.is_empty() || email.contains(char::is_whitespace) {
            bail!("attendeeEmails: {email:?} is not an email address");
        }
    }
    Ok(guests)
}

/// The recurrence rules of a new event, each checked to be one.
pub(super) fn recurrence(input: &Value) -> Result<Vec<String>> {
    let rules = str_list_exact(input, "recurrence");
    for rule in &rules {
        let known = ["RRULE:", "EXRULE:", "RDATE", "EXDATE"];
        if !known.iter().any(|p| rule.starts_with(p)) {
            bail!("recurrence: {rule:?} is not an iCalendar rule; use e.g. RRULE:FREQ=WEEKLY;BYDAY=TU");
        }
    }
    Ok(rules)
}

/// What to tell the model about the invitations of an event it just made.
pub(super) fn created_note(guests: usize) -> String {
    match guests {
        0 => "The event is on the calendar.".to_string(),
        1 => "The event is on the calendar, and Google emailed the guest an invitation.".into(),
        n => format!("The event is on the calendar, and Google emailed the {n} guests an invitation."),
    }
}

/// The recurrence rules as given: unlike [`str_list`], a single string is one rule, since a
/// rule contains commas (`BYDAY=MO,WE`).
fn str_list_exact(input: &Value, key: &str) -> Vec<String> {
    match &input[key] {
        Value::String(s) if !s.trim().is_empty() => vec![s.trim().to_string()],
        Value::Array(_) => str_list(input, key),
        _ => Vec::new(),
    }
}

/// Say what time it is in `zone`, for a model without a clock.
pub(super) fn add_now(out: &mut Value, zone: Tz, now: DateTime<Utc>) {
    out["now"] = json!(now.with_timezone(&zone).format("%A, %Y-%m-%dT%H:%M:%S%:z").to_string());
    out["timeZone"] = json!(zone.name());
}

/// `s` as a date, if it is one without a time.
pub(super) fn date_only(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}

fn items<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v[key].as_array().into_iter().flatten()
}

pub(super) fn parse_zone(name: &str) -> Result<Tz> {
    name.parse()
        .map_err(|_| anyhow!("unknown time zone {name:?}: use an IANA name like Europe/Zurich"))
}

/// An ISO 8601 time: with an offset as given, without one in `zone`, a bare date at midnight.
pub(super) fn parse_time(s: &str, zone: Tz) -> Result<DateTime<Utc>> {
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Ok(t.with_timezone(&Utc));
    }
    let naive = [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
    ]
    .iter()
    .find_map(|f| NaiveDateTime::parse_from_str(s, f).ok())
    .or_else(|| {
        NaiveDate::parse_from_str(s, "%Y-%m-%d")
            .ok()
            .map(|d| d.and_time(NaiveTime::MIN))
    })
    .ok_or_else(|| anyhow!("invalid time {s:?}: use ISO 8601, e.g. 2026-04-30T09:00:00"))?;
    in_zone(naive, zone)
}

/// A wall-clock time in `zone`. A time skipped by a daylight-saving change moves an hour later.
fn in_zone(naive: NaiveDateTime, zone: Tz) -> Result<DateTime<Utc>> {
    zone.from_local_datetime(&naive)
        .earliest()
        .or_else(|| {
            zone.from_local_datetime(&(naive + chrono::Duration::hours(1)))
                .earliest()
        })
        .map(|t| t.with_timezone(&Utc))
        .ok_or_else(|| anyhow!("{naive} does not exist in {}", zone.name()))
}

/// An event as the model sees it. `full` adds the attendee list, recurrence, the link, and the
/// whole description.
pub(super) fn render_event(e: &Value, full: bool) -> Value {
    let when = |k: &str| e[k].get("dateTime").or_else(|| e[k].get("date")).cloned();
    let attendees: Vec<&Value> = items(e, "attendees").collect();
    let me = attendees.iter().find(|a| a["self"] == true);
    let meeting = e.get("hangoutLink").cloned().or_else(|| {
        items(&e["conferenceData"], "entryPoints")
            .find(|p| p["entryPointType"] == "video")
            .map(|p| p["uri"].clone())
    });
    let mut description = e["description"].as_str().unwrap_or_default().to_string();
    if description.contains('<') {
        description = html_to_text(description.as_bytes())
            .unwrap_or(description)
            .trim()
            .to_string();
    }
    if !full {
        description = truncate_output(&description, LIST_DESCRIPTION_MAX);
    }
    let mut out = json!({
        "id": e["id"],
        "summary": e["summary"],
        "start": when("start"),
        "end": when("end"),
        "allDay": e["start"].get("date").map(|_| true),
        "location": e["location"],
        "status": e["status"].as_str().filter(|s| *s != "confirmed"),
        "eventType": e["eventType"].as_str().filter(|s| *s != "default"),
        "organizer": e["organizer"]["email"],
        "myResponse": me.map(|a| a["responseStatus"].clone()),
        "meetingLink": meeting,
        "description": description,
        "created": e["created"],
        "updated": e["updated"],
    });
    if full {
        out["attendees"] = json!(attendees
            .iter()
            .map(|a| json!({
                "email": a["email"],
                "name": a["displayName"],
                "response": a["responseStatus"],
                "optional": a["optional"],
                "organizer": a["organizer"],
            }))
            .collect::<Vec<_>>());
        out["recurrence"] = e["recurrence"].clone();
        out["recurringEventId"] = e["recurringEventId"].clone();
        out["link"] = e["htmlLink"].clone();
    } else if !attendees.is_empty() {
        out["attendeeCount"] = json!(attendees.len());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::google::without_empty;
    use super::*;

    const LA: Tz = chrono_tz::America::Los_Angeles;

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn times_without_an_offset_are_in_the_zone() {
        assert_eq!(
            parse_time("2026-10-12T09:00:00", LA).unwrap(),
            utc("2026-10-12T16:00:00Z")
        );
        assert_eq!(
            parse_time("2026-10-12T09:00", LA).unwrap(),
            utc("2026-10-12T16:00:00Z")
        );
        assert_eq!(
            parse_time("2026-12-01", LA).unwrap(),
            utc("2026-12-01T08:00:00Z")
        );
        assert_eq!(
            parse_time("2026-10-12T09:00:00+02:00", LA).unwrap(),
            utc("2026-10-12T07:00:00Z")
        );
        assert_eq!(
            parse_time("2026-10-12T09:00:00Z", LA).unwrap(),
            utc("2026-10-12T09:00:00Z")
        );
        // 02:30 doesn't exist on the morning clocks spring forward.
        assert_eq!(
            parse_time("2026-03-08T02:30:00", LA).unwrap(),
            utc("2026-03-08T10:30:00Z")
        );
        assert!(parse_time("next tuesday", LA).is_err());
        assert!(parse_zone("Mars/Olympus").is_err());
    }

    #[test]
    fn events_are_summarized_for_lists() {
        let event = json!({
            "id": "e1", "summary": "Standup", "status": "confirmed", "eventType": "default",
            "start": { "dateTime": "2026-10-13T09:00:00-07:00" },
            "end": { "dateTime": "2026-10-13T09:15:00-07:00" },
            "description": format!("<p>{}</p>", "agenda ".repeat(100)),
            "hangoutLink": "https://meet.google.com/abc",
            "attendees": [{ "email": "me@x.com", "self": true, "responseStatus": "accepted" },
                          { "email": "bo@x.com", "responseStatus": "needsAction" }],
        });
        let short = without_empty(render_event(&event, false));
        assert_eq!(short["start"], "2026-10-13T09:00:00-07:00");
        assert_eq!(short["myResponse"], "accepted");
        assert_eq!(short["attendeeCount"], 2);
        assert_eq!(short["meetingLink"], "https://meet.google.com/abc");
        assert!(short.get("status").is_none() && short.get("eventType").is_none());
        assert!(short["description"]
            .as_str()
            .unwrap()
            .starts_with("agenda agenda"));
        assert!(short["description"].as_str().unwrap().len() < 400);

        let full = without_empty(render_event(&event, true));
        assert_eq!(full["attendees"][1]["email"], "bo@x.com");
        assert!(full.get("attendeeCount").is_none());

        let all_day = render_event(
            &json!({ "start": { "date": "2026-10-13" }, "end": { "date": "2026-10-14" } }),
            false,
        );
        assert_eq!(all_day["allDay"], true);
        assert_eq!(all_day["start"], "2026-10-13");
    }
}
