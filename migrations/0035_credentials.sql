-- The central store of credentials: API keys, logins, cards and whatever else a person or an
-- admin keeps for the agent to use (see src/credentials). It replaces `secrets`, whose rows move
-- here at the next start (they have to be decrypted and encrypted again, which SQL can't do).

-- One row per credential. Nothing in it is secret.
CREATE TABLE credentials (
    id TEXT PRIMARY KEY NOT NULL,
    -- Whose it is: an API key's hash or a user's id, or '' for the server's (admins manage those,
    -- every run may use them).
    owner TEXT NOT NULL,
    -- Set for what cedar keeps for itself (an integration's key, an MCP server's token): the name
    -- `SecretStore` knows it by. Such a row is not offered to the model.
    slot TEXT UNIQUE,
    -- api_key | login | card | bank | ssh_key | note | system
    kind TEXT NOT NULL,
    -- What the agent and the API call it: lowercase letters, digits, '-' and '_'.
    name TEXT NOT NULL,
    label TEXT NOT NULL DEFAULT '',
    -- JSON, shown to people and to the model: a username, an address, the last characters of a key.
    meta TEXT NOT NULL DEFAULT '{}',
    -- JSON: where it may be used, how, and whether the user is asked first.
    policy TEXT NOT NULL DEFAULT '{}',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    last_used_at INTEGER,
    expires_at INTEGER
);
CREATE UNIQUE INDEX credentials_owner_name ON credentials (owner, name) WHERE slot IS NULL;

-- The secret values, each encrypted under its credential's own key.
CREATE TABLE credential_fields (
    credential_id TEXT NOT NULL REFERENCES credentials (id) ON DELETE CASCADE,
    field TEXT NOT NULL,
    alg TEXT NOT NULL,
    nonce BLOB NOT NULL,
    ciphertext BLOB NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (credential_id, field)
);

-- A credential's key, wrapped once per recipient that may open it: 'kek' is the server's
-- key-encryption key (`key_id` says which).
CREATE TABLE credential_keys (
    credential_id TEXT NOT NULL REFERENCES credentials (id) ON DELETE CASCADE,
    recipient TEXT NOT NULL,
    alg TEXT NOT NULL,
    key_id TEXT NOT NULL,
    nonce BLOB NOT NULL,
    wrapped BLOB NOT NULL,
    PRIMARY KEY (credential_id, recipient)
);


-- Every change and every use, append-only. Each entry's hash covers the one before it, so an
-- entry can't be changed or removed without breaking the chain after it.
CREATE TABLE credential_audit (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    at INTEGER NOT NULL,
    owner TEXT NOT NULL,
    credential_id TEXT,
    credential_name TEXT NOT NULL,
    -- created | updated | deleted | revealed | used | refused | imported | granted | revoked
    event TEXT NOT NULL,
    run_id TEXT,
    -- JSON: the tool, the host, the field, why it was refused.
    detail TEXT NOT NULL DEFAULT '{}',
    prev_hash BLOB NOT NULL,
    hash BLOB NOT NULL
);
CREATE INDEX credential_audit_owner ON credential_audit (owner, seq);
CREATE INDEX credential_audit_credential ON credential_audit (credential_id, seq);

-- The head of the chain, signed now and then, so that a chain rewritten from some entry on is
-- noticed: only who has the signing key can make these.
CREATE TABLE credential_checkpoints (
    seq INTEGER PRIMARY KEY NOT NULL,
    at INTEGER NOT NULL,
    hash BLOB NOT NULL,
    key_id TEXT NOT NULL,
    signature BLOB NOT NULL
);

-- The server's key pairs: the one clients seal secrets to, and the one checkpoints are signed
-- with. The private halves are wrapped like a credential's key.
CREATE TABLE credential_keypairs (
    id TEXT PRIMARY KEY NOT NULL,
    -- seal | sign
    purpose TEXT NOT NULL,
    alg TEXT NOT NULL,
    public BLOB NOT NULL,
    kek_id TEXT NOT NULL,
    nonce BLOB NOT NULL,
    wrapped BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    -- Set once another pair took its place: it still opens and verifies what was made for it.
    retired_at INTEGER
);
