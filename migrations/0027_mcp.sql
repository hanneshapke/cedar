-- MCP servers an admin added, through the API or MCP_SERVERS_FILE, and what cedar knows of
-- each one's tools. A tool is offered to the model only once an admin approved its definition as
-- it is now (see src/mcp/review.rs): `approved_sha` must equal `definition_sha`.

CREATE TABLE mcp_servers (
    id              TEXT PRIMARY KEY,           -- ^[a-z][a-z0-9_]{1,23}$, see src/mcp/mod.rs
    label           TEXT NOT NULL,
    url             TEXT NOT NULL,
    header_names    TEXT NOT NULL DEFAULT '[]', -- JSON array of lowercase names; values are secrets
    tool_filter     TEXT NOT NULL DEFAULT '["*"]',
    approvals       TEXT NOT NULL DEFAULT 'writes',   -- 'writes' | 'always'
    enabled         INTEGER NOT NULL DEFAULT 1,
    source          TEXT NOT NULL,              -- 'api' | 'file'
    fingerprint     TEXT NOT NULL,              -- hex sha-256, see fingerprint() in src/mcp/review.rs
    era             TEXT,                       -- 'modern' | 'legacy', from the last check
    protocol_version TEXT,
    server_name     TEXT,
    server_version  TEXT,
    last_checked_at INTEGER,                    -- unix milliseconds
    last_error      TEXT,
    last_error_kind TEXT,                       -- 'unauthorized' | 'unreachable' | 'protocol'
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE mcp_tools (
    server_id           TEXT NOT NULL REFERENCES mcp_servers (id) ON DELETE CASCADE,
    remote_name         TEXT NOT NULL,
    name                TEXT NOT NULL UNIQUE,   -- given once, never given to another tool
    definition          TEXT NOT NULL,          -- canonical JSON, see definition() in review.rs
    definition_sha      TEXT NOT NULL,
    approved_sha        TEXT,
    approved_definition TEXT,                   -- what was approved, to show what changed
    status              TEXT NOT NULL,          -- 'pending' | 'approved' | 'blocked' | 'gone'
    problem             TEXT,                   -- 'schema_too_large' | 'schema_not_object' | NULL
    writes_override     INTEGER,                -- NULL: from annotations; 1: writes; 0: reads
    description_override TEXT,
    first_seen_at       INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL,
    reviewed_at         INTEGER,
    reviewed_by         TEXT,
    PRIMARY KEY (server_id, remote_name)
) WITHOUT ROWID;

-- Every change of a tool's review status, by an admin or by cedar itself ('cedar').
CREATE TABLE mcp_reviews (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    server_id   TEXT NOT NULL,                  -- no foreign key: kept after the server is removed
    remote_name TEXT NOT NULL,
    from_status TEXT,
    to_status   TEXT NOT NULL,
    sha         TEXT NOT NULL,
    by          TEXT NOT NULL,
    at          INTEGER NOT NULL
);
CREATE INDEX mcp_reviews_server ON mcp_reviews (server_id, at);

-- A held call of an MCP server's tool remembers which server and which definition it was made
-- for, so approving it later can't send it to a server or a tool that changed since.
ALTER TABLE held_calls ADD COLUMN server_id TEXT;
ALTER TABLE held_calls ADD COLUMN definition_sha TEXT;
-- held_calls.status gains 'unknown': the call may or may not have reached the server.
