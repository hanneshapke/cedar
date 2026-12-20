-- What left this server: one row per request cedar-chat itself made to an outside API (a push
-- service, Pushover, a mail server, the corpus, Slack, the update check), with what was sent and
-- what came back cut down for reading (no headers, credentials replaced, the start of each body;
-- see the cedar-egress crate). Settings -> External requests shows a user theirs beside what
-- cedar recorded of its tools (`GET /api/egress`). What the server does for no one (the update
-- check) is the primary user's. Rows older than a month are dropped as new ones come in.
CREATE TABLE egress_calls (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id     TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    api         TEXT NOT NULL,    -- the API's name as people know it
    host        TEXT NOT NULL,
    method      TEXT NOT NULL,
    url         TEXT NOT NULL,
    request     TEXT,
    status      INTEGER,          -- NULL when no answer came
    response    TEXT,
    error       TEXT,
    started_at  INTEGER NOT NULL, -- unix milliseconds
    duration_ms INTEGER NOT NULL
);

CREATE INDEX egress_calls_user ON egress_calls (user_id, started_at);
CREATE INDEX egress_calls_started ON egress_calls (started_at);
