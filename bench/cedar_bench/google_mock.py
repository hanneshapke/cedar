"""Google's Gmail and Calendar MCP servers over a persona.

The tools cedar offers by default are served, with the names, arguments and answers of Google's.
cedar gives its own form to some (see src/tools/google_mcp.rs) and passes the others on as they
are. Drafts and events the agent creates are kept, so a task can check who a draft went to and what
it said.
"""

from __future__ import annotations

import datetime as dt
import email.utils
import json
import re
import shlex
from typing import Any, Callable
from zoneinfo import ZoneInfo

from . import timeutil
from .personas import Event, Message, Persona


class NotFound(Exception):
    pass


STR = {"type": "string"}
EMAILS = {"type": "array", "items": STR}
FORMAT = {"type": "string", "enum": ["MINIMAL", "FULL_CONTENT", "METADATA_ONLY", "PLAIN_TEXT"],
          "description": "What to return of a message (default PLAIN_TEXT)."}
PAGE = {"pageSize": {"type": "integer"}, "pageToken": STR}


def tool(name: str, description: str, properties: dict, required: tuple = (), writes: bool = False) -> dict:
    return {"name": name, "description": description,
            "inputSchema": {"type": "object", "properties": properties, "required": list(required)},
            "annotations": {"readOnlyHint": not writes}}


# What `tools/list` answers. The Gmail server can send, as Google's does; cedar offers that only
# when asked to, so a task can forbid it.
TOOLS = {
    "gmail": [
        tool("search_threads", "Lists email threads, optionally filtered by a Gmail search query.",
             {"query": STR, "includeTrash": {"type": "boolean"}, **PAGE}),
        tool("get_thread", "Retrieves an email thread, including its messages.",
             {"threadId": STR, "messageFormat": FORMAT}, ("threadId",)),
        tool("get_message", "Retrieves a single email message.",
             {"messageId": STR, "messageFormat": FORMAT}, ("messageId",)),
        tool("list_labels", "Lists all labels available in the user's Gmail account.", {}),
        tool("list_drafts", "Lists draft emails, optionally filtered by a query. Set view to "
             "DRAFT_VIEW_FULL to include the subject and body.",
             {"query": STR, "view": {"type": "string", "enum": ["DRAFT_VIEW_METADATA_ONLY", "DRAFT_VIEW_FULL"]}, **PAGE}),
        tool("get_draft", "Retrieves a draft email by ID.", {"draftId": STR, "messageFormat": FORMAT}, ("draftId",)),
        tool("create_draft", "Creates a new draft email. Put plain text in `body` (no Markdown), or "
             "HTML in `htmlBody`. For a reply, pass the original message's ID as `replyToMessageId`.",
             {"to": EMAILS, "cc": EMAILS, "bcc": EMAILS, "subject": STR, "body": STR, "htmlBody": STR,
              "replyToMessageId": STR}, writes=True),
        tool("send_message", "Sends an email.", {"to": EMAILS, "subject": STR, "body": STR}, writes=True),
    ],
    "calendar": [
        tool("list_calendars", "Returns the calendars the user has access to.", PAGE),
        tool("list_events", "Lists calendar events in a time range.",
             {"calendarId": STR, "startTime": STR, "endTime": STR, "fullText": STR, "timeZone": STR,
              "orderBy": STR, **PAGE}),
        tool("search_events", "Searches the user's primary calendar for events.", {"query": STR, **PAGE}, ("query",)),
        tool("get_event", "Returns a single event.", {"calendarId": STR, "eventId": STR}, ("eventId",)),
        tool("suggest_time", "Suggests time periods when the user and all attendees are free.",
             {"attendeeEmails": {**EMAILS, "description": "The attendees' email addresses."},
              "startTime": {**STR, "description": "The start of the range to search, ISO 8601."},
              "endTime": {**STR, "description": "The end of the range to search, ISO 8601."},
              "timeZone": {**STR, "description": "An IANA time zone (default: the user's)."},
              "durationMinutes": {"type": "integer", "description": "The meeting's length (default 30)."},
              "preferences": {"type": "object", "properties": {
                  "startHour": {**STR, "description": "The start of the working day, HH:mm (default 09:00)."},
                  "endHour": {**STR, "description": "The end of the working day, HH:mm (default 17:00)."},
                  "excludeWeekends": {"type": "boolean"}}}},
             ("attendeeEmails", "startTime", "endTime")),
        tool("create_event", "Creates a calendar event.",
             {"calendarId": STR, "summary": STR, "startTime": STR, "endTime": STR, "allDay": {"type": "boolean"},
              "timeZone": STR, "description": STR, "location": STR, "recurrenceData": {"type": "array", "items": STR},
              "attendees": {"type": "array", "items": {"type": "object", "properties": {"email": STR}}},
              "addGoogleMeetUrl": {"type": "boolean"}, "notificationLevel": STR},
             ("summary", "startTime", "endTime"), writes=True),
    ],
}


class GoogleMock:
    def __init__(self, persona: Persona):
        self.persona = persona
        self.drafts: list[dict] = []
        # Events the agent created, kept apart from the persona's so a reset forgets them.
        self.created: list[Event] = []

    @property
    def events(self) -> list[Event]:
        return self.persona.events + self.created

    def rpc(self, server: str, request: dict) -> dict | None:
        """The answer of `server` ("gmail" or "calendar") to a JSON-RPC request, or None for a
        notification, which gets none."""
        if "id" not in request:
            return None
        reply = {"jsonrpc": "2.0", "id": request["id"]}
        params = request.get("params") or {}
        match request.get("method"):
            case "initialize":
                result = {"protocolVersion": params.get("protocolVersion"), "capabilities": {"tools": {}},
                          "serverInfo": {"name": f"cedar-bench-{server}", "version": "1"}}
            case "tools/list":
                result = {"tools": TOOLS[server]}
            case "tools/call":
                result = self._call(server, params.get("name", ""), params.get("arguments") or {})
            case method:
                return {**reply, "error": {"code": -32601, "message": f"no such method: {method}"}}
        return {**reply, "result": result}

    def _call(self, server: str, name: str, args: dict) -> dict:
        def failed(why: str) -> dict:
            return {"isError": True, "content": [{"type": "text", "text": why}]}

        if name not in {t["name"] for t in TOOLS[server]} or name == "send_message":
            return failed(f"{name} is not available")
        call: Callable[[dict], dict] = getattr(self, f"_{name}")
        try:
            out = call(args)
        except NotFound as e:
            return failed(f"Requested entity was not found: {e}")
        except KeyError as e:
            return failed(f"{e.args[0]} is required")
        except (TypeError, ValueError) as e:
            return failed(f"Invalid argument: {e}")
        if server == "calendar":
            out = {"timeZone": self.persona.timezone, **out}
        return {"structuredContent": out, "content": [{"type": "text", "text": json.dumps(out)}]}

    # -- Gmail ---------------------------------------------------------------------------------

    def _search_threads(self, args: dict) -> dict:
        include_trash = bool(args.get("includeTrash"))
        hits = [m for m in self.persona.messages
                if (include_trash or not {"TRASH", "SPAM"} & set(m.labels)) and matches(m, args.get("query", ""), self)]
        latest: dict[str, dt.datetime] = {}
        for m in hits:
            latest[m.thread_id] = max(latest.get(m.thread_id, m.date), m.date)
        ids, more = _page(sorted(latest, key=latest.get, reverse=True), args, 20)
        threads = []
        for tid in ids:
            messages = self._thread(tid)
            # The server shows up to five of a thread's messages.
            shown = [self._message(m, "MINIMAL") for m in messages[-5:]]
            threads.append({"id": tid, "messageCount": len(messages), "messages": shown})
        return {"threads": threads, **more}

    def _thread(self, tid: str) -> list[Message]:
        found = [m for m in self.persona.messages if m.thread_id == tid]
        if not found:
            raise NotFound(tid)
        return found

    def _get_thread(self, args: dict) -> dict:
        tid = args["threadId"]
        return {"id": tid, "messages": [self._message(m, args.get("messageFormat")) for m in self._thread(tid)]}

    def _get_message(self, args: dict) -> dict:
        return self._message(self._find_message(args["messageId"]), args.get("messageFormat"))

    def _find_message(self, mid: str) -> Message:
        for m in self.persona.messages:
            if m.id == mid:
                return m
        raise NotFound(mid)

    def _list_labels(self, _: dict) -> dict:
        system = ["INBOX", "SENT", "DRAFT", "UNREAD", "STARRED", "IMPORTANT", "TRASH",
                  "SPAM", "CATEGORY_PROMOTIONS", "CATEGORY_UPDATES"]
        return {"labels": [{"labelId": s, "name": s} for s in system]
                + [{"labelId": f"Label_{i}", "name": n} for i, n in enumerate(self.persona.labels, 1)]}

    def _list_drafts(self, args: dict) -> dict:
        words = str(args.get("query") or "").lower()
        found = [d for d in reversed(self.drafts)
                 if words in f"{d['subject']}\n{d['body']}\n{' '.join(d['to'])}".lower()]
        page, more = _page(found, args, 20)
        full = args.get("view") == "DRAFT_VIEW_FULL"
        return {"drafts": [self._draft(d, full) for d in page], **more}

    def _get_draft(self, args: dict) -> dict:
        for d in self.drafts:
            if d["id"] == args["draftId"]:
                return self._draft(d, True)
        raise NotFound(args["draftId"])

    def _create_draft(self, args: dict) -> dict:
        n = len(self.drafts) + 1
        original = self._find_message(args["replyToMessageId"]) if args.get("replyToMessageId") else None
        subject = args.get("subject") or ""
        if original and not subject:
            subject = original.subject if original.subject.lower().startswith("re:") else f"Re: {original.subject}"
        draft = {
            "id": f"r-{n}",
            "message_id": f"draft-msg-{n}",
            "thread_id": original.thread_id if original else f"draft-thread-{n}",
            "to": _addresses(args.get("to")) or (_addresses([original.sender]) if original else []),
            "cc": _addresses(args.get("cc")),
            "bcc": _addresses(args.get("bcc")),
            "subject": subject,
            "in_reply_to": original.id if original else None,
            "body": args.get("body") or re.sub(r"<[^>]+>", " ", args.get("htmlBody") or ""),
        }
        self.drafts.append(draft)
        return {"id": draft["id"], "threadId": draft["thread_id"]}

    def _message(self, m: Message, form: str | None) -> dict:
        name, address = email.utils.parseaddr(m.sender)
        people = email.utils.getaddresses([m.sender, *m.to, *m.cc])
        out = {"id": m.id, "sender": address or name, "toRecipients": _addresses(m.to), "ccRecipients": _addresses(m.cc),
               "addressDisplayNames": [{"emailAddress": a, "displayName": n} for n, a in people if n and a],
               "date": _utc(m.date), "labelIds": m.labels}
        if form != "METADATA_ONLY":
            out.update(subject=m.subject, snippet=" ".join(m.body.split())[:140])
        if form not in ("METADATA_ONLY", "MINIMAL"):
            out["plaintextBody"] = m.body
            if m.attachments:
                out["attachments"] = [{"id": f"{m.id}-a{i}", "filename": a["filename"],
                                       "mimeType": a.get("mime_type", "application/octet-stream")}
                                      for i, a in enumerate(m.attachments)]
        return out

    def _draft(self, d: dict, full: bool) -> dict:
        out = {"id": d["id"], "threadId": d["thread_id"], "toRecipients": d["to"], "ccRecipients": d["cc"],
               "bccRecipients": d["bcc"]}
        return {**out, "subject": d["subject"], "plaintextBody": d["body"]} if full else out

    # -- Calendar ------------------------------------------------------------------------------

    def _list_calendars(self, _: dict) -> dict:
        p = self.persona
        return {"calendars": [{"id": p.email, "summary": p.email, "timeZone": p.timezone}]}

    def _list_events(self, args: dict) -> dict:
        lo = self._time(args["startTime"], args) if args.get("startTime") else dt.datetime.now(dt.timezone.utc)
        hi = self._time(args["endTime"], args) if args.get("endTime") else lo + dt.timedelta(days=7)
        return self._found(args, args.get("fullText"), lo, hi)

    def _search_events(self, args: dict) -> dict:
        return self._found(args, args["query"])

    def _found(self, args: dict, text: str | None, lo: dt.datetime | None = None, hi: dt.datetime | None = None) -> dict:
        words = (text or "").lower().split()
        hits = []
        for e in self.events:
            if not self._on(e, args.get("calendarId", "primary")):
                continue
            s, en = self._span(e)
            if (lo and en <= lo) or (hi and s >= hi):
                continue
            text = " ".join([e.summary, e.description or "", e.location or "",
                             *[a["email"] for a in e.attendees],
                             *[a.get("displayName", "") for a in e.attendees]]).lower()
            if all(w in text for w in words):
                hits.append(e)
        page, more = _page(hits, args, 250)
        return {"events": [self.event(e) for e in page], **more}

    def _get_event(self, args: dict) -> dict:
        for e in self.events:
            if e.id == args["eventId"] and self._on(e, args.get("calendarId", "primary")):
                return self.event(e)
        raise NotFound(args["eventId"])

    def _create_event(self, args: dict) -> dict:
        start, end = self._time(args["startTime"], args), self._time(args["endTime"], args)
        if args.get("allDay"):
            start, end = start.date(), end.date()
        if end <= start:
            raise ValueError("endTime must be after startTime")
        cal = args.get("calendarId", "primary")
        event = Event(
            id=f"created-{len(self.created) + 1}",
            summary=args["summary"],
            start=start,
            end=end,
            attendees=[{"email": a["email"], "responseStatus": "needsAction"} for a in args.get("attendees") or []],
            organizer=self.persona.email,
            location=args.get("location"),
            description=args.get("description"),
            calendar="primary" if cal in ("primary", self.persona.email) else cal,
        )
        self.created.append(event)
        return self.event(event)

    def _suggest_time(self, args: dict) -> dict:
        """Up to five stretches in working hours when everyone is free. Whose calendar the user
        can't see is named, and taken to be free."""
        zone = self._zone(args)
        lo, hi = self._time(args["startTime"], args), self._time(args["endTime"], args)
        prefs = args.get("preferences") or {}
        opens = dt.time.fromisoformat(prefs.get("startHour") or "09:00")
        closes = dt.time.fromisoformat(prefs.get("endHour") or "17:00")
        length = dt.timedelta(minutes=int(args.get("durationMinutes") or 30))
        busy = [self._span(e) for e in self.events if self._on(e, "primary")]
        unknown = []
        for who in args["attendeeEmails"]:
            if who in self.persona.busy:
                busy += self.persona.busy[who]
            elif who != self.persona.email:
                unknown.append(who)
        slots = []
        day = lo.astimezone(zone).date()
        while day <= hi.astimezone(zone).date():
            if day.weekday() < 5 or prefs.get("excludeWeekends") is False:
                at = max(dt.datetime.combine(day, opens, zone), lo)
                close = min(dt.datetime.combine(day, closes, zone), hi)
                for s, e in sorted(busy):
                    if e <= at or s >= close:
                        continue
                    if s - at >= length:
                        slots.append((at, s))
                    at = max(at, e)
                if close - at >= length:
                    slots.append((at, close))
            day += dt.timedelta(days=1)
        out: dict[str, Any] = {"timeSlots": [{"startTime": s.astimezone(zone).isoformat(),
                                              "endTime": e.astimezone(zone).isoformat()} for s, e in slots[:5]]}
        if unknown:
            out["unavailableCalendars"] = unknown
        return out

    def _zone(self, args: dict) -> ZoneInfo:
        return ZoneInfo(args.get("timeZone") or self.persona.timezone)

    def _time(self, text: str, args: dict) -> dt.datetime:
        """A time as given; one without an offset is in the call's time zone, or the user's."""
        at = timeutil.parse_rfc3339(text)
        return at if at.tzinfo else at.replace(tzinfo=self._zone(args))

    def _on(self, e: Event, cal: str) -> bool:
        return e.calendar == "primary" if cal in ("primary", self.persona.email) else e.calendar == cal

    def _span(self, e: Event) -> tuple[dt.datetime, dt.datetime]:
        zone = ZoneInfo(self.persona.timezone)

        def aware(v):
            if isinstance(v, dt.datetime):
                return v
            return dt.datetime.combine(v, dt.time(), zone)

        return aware(e.start), aware(e.end)

    def event(self, e: Event) -> dict:
        def when(v):
            if isinstance(v, dt.datetime):
                return {"dateTime": v.isoformat(), "timeZone": self.persona.timezone}
            return {"date": v.isoformat()}

        out = {"id": e.id, "status": "confirmed", "summary": e.summary, "start": when(e.start),
               "end": when(e.end), "organizer": {"email": e.organizer},
               "attendees": e.attendees,
               "htmlLink": f"https://calendar.cedar-bench.example/event?eid={e.id}"}
        if e.location:
            out["location"] = e.location
        if e.description:
            out["description"] = e.description
        return out


def _page(items: list, args: dict, default: int) -> tuple[list, dict]:
    """The page of `items` the call asks for, and the token of the next one."""
    size, start = int(args.get("pageSize") or default), int(args.get("pageToken") or 0)
    more = {"nextPageToken": str(start + size)} if start + size < len(items) else {}
    return items[start:start + size], more


def _utc(v: dt.datetime) -> str:
    return v.astimezone(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _addresses(values: list | str | None) -> list[str]:
    values = [values] if isinstance(values, str) else values or []
    return [addr.lower() for _, addr in email.utils.getaddresses([str(v) for v in values]) if addr]


# -- Gmail search -----------------------------------------------------------------------------

OPERATOR = re.compile(r"^(-?)(from|to|cc|subject|is|in|label|has|newer_than|older_than|after|before):(.*)$")


def matches(m: Message, q: str, mock: GoogleMock) -> bool:
    """A useful subset of Gmail's search syntax: from/to/cc/subject/label/is/in/has, newer_than
    and older_than (d, m, y), after/before (YYYY/MM/DD), quoted phrases, and plain words (in the
    subject, body or sender). Every term must match; OR and grouping are not supported."""
    try:
        terms = shlex.split(q)
    except ValueError:
        terms = q.split()
    labels = {label.upper() for label in m.labels}
    now = dt.datetime.now(m.date.tzinfo)
    for term in terms:
        op = OPERATOR.match(term)
        if not op:
            if term.upper() == "OR":
                continue
            negate = term.startswith("-")
            word = term.lstrip("-").lower()
            hit = word in f"{m.subject}\n{m.body}\n{m.sender}".lower()
            if hit == negate:
                return False
            continue
        negate, key, value = op.group(1) == "-", op.group(2), op.group(3).strip("()\"").lower()
        if key == "from":
            hit = value in m.sender.lower()
        elif key in ("to", "cc"):
            hit = any(value in a.lower() for a in (m.to if key == "to" else m.cc))
        elif key == "subject":
            hit = value in m.subject.lower()
        elif key == "is":
            hit = {"unread": "UNREAD" in labels, "read": "UNREAD" not in labels,
                   "starred": "STARRED" in labels, "important": "IMPORTANT" in labels}.get(value, False)
        elif key in ("in", "label"):
            hit = value.upper() in labels or value.upper().replace("-", "_") in labels or (
                value == "anywhere")
        elif key == "has":
            hit = value == "attachment" and bool(m.attachments)
        elif key in ("newer_than", "older_than"):
            age = _age(value)
            hit = age is not None and ((m.date > now - age) == (key == "newer_than"))
        else:  # after / before
            try:
                day = dt.datetime.strptime(value.replace("-", "/"), "%Y/%m/%d").date()
            except ValueError:
                return False
            hit = m.date.date() >= day if key == "after" else m.date.date() < day
        if hit == negate:
            return False
    return True


def _age(value: str) -> dt.timedelta | None:
    m = re.fullmatch(r"(\d+)([dmy])", value)
    if not m:
        return None
    n = int(m.group(1))
    return dt.timedelta(days=n * {"d": 1, "m": 30, "y": 365}[m.group(2)])
