-- What left: one row per request cedar made to an outside API (a tool's, a model provider's, a
-- webhook), with what was sent and what came back cut down for reading (no headers, credentials
-- replaced, the start of each body; see the cedar-egress crate). Settings -> External requests
-- shows an owner theirs (`GET /v1/egress`). `owner` is empty for what the server did for no one.
-- Rows older than a month are dropped as new ones come in.
CREATE TABLE egress_calls (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    owner       TEXT NOT NULL,
    run_id      TEXT,
    tool        TEXT,             -- the tool that made the call, when one did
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

CREATE INDEX egress_calls_owner ON egress_calls (owner, id);
CREATE INDEX egress_calls_started ON egress_calls (started_at);

-- Tools an owner switched off (`PUT /v1/tools/{name}/off`): their runs are not offered them,
-- whatever a run selects, and can't call them outside a run. A row per switched-off tool;
-- switching it on again deletes the row. Kept when the tool goes (a key is removed), so a tool
-- that comes back stays off.
CREATE TABLE tools_off (
    owner      TEXT NOT NULL,
    name       TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (owner, name)
);
