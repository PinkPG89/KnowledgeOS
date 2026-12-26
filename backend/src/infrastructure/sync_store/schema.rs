pub(super) const SYNC_DB_FILE: &str = "sync-state.sqlite";

pub(super) const INIT_SCHEMA_SQL: &str = r"
PRAGMA foreign_keys = ON;
PRAGMA journal_mode = WAL;
PRAGMA synchronous = FULL;
PRAGMA busy_timeout = 5000;

CREATE TABLE IF NOT EXISTS sync_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    sync_vault_id TEXT NOT NULL,
    log_generation TEXT NOT NULL,
    created_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS sync_devices (
    device_id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL,
    device_name TEXT NOT NULL,
    token_sha256 TEXT NOT NULL UNIQUE,
    revoked_at TEXT,
    created_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS sync_entities (
    entity_id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    path TEXT NOT NULL,
    case_path_key TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    content_hash TEXT,
    size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
    deleted INTEGER NOT NULL CHECK (deleted IN (0, 1)),
    trashed_path TEXT,
    updated_at TEXT NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS idx_sync_entities_path
    ON sync_entities (deleted, case_path_key);

CREATE TABLE IF NOT EXISTS sync_changes (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    entity_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    path TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    content_hash TEXT,
    size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
    deleted INTEGER NOT NULL CHECK (deleted IN (0, 1)),
    trashed_path TEXT,
    operation_id TEXT,
    device_id TEXT,
    recorded_at TEXT NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS idx_sync_changes_entity
    ON sync_changes (entity_id, seq);

CREATE TABLE IF NOT EXISTS sync_receipts (
    account_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    payload_sha256 TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    path TEXT NOT NULL,
    content_hash TEXT,
    deleted INTEGER NOT NULL CHECK (deleted IN (0, 1)),
    trashed_path TEXT,
    change_seq INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (account_id, device_id, operation_id)
) STRICT;

CREATE TABLE IF NOT EXISTS local_sync_cursor (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    sync_vault_id TEXT NOT NULL,
    log_generation TEXT NOT NULL,
    last_seq INTEGER NOT NULL CHECK (last_seq >= 0),
    updated_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS local_entities (
    entity_id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    path TEXT NOT NULL,
    base_revision INTEGER NOT NULL CHECK (base_revision >= 0),
    base_hash TEXT,
    working_hash TEXT,
    deleted INTEGER NOT NULL CHECK (deleted IN (0, 1)),
    updated_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS local_outbox (
    operation_id TEXT PRIMARY KEY,
    entity_id TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    base_content TEXT,
    submitted_content TEXT,
    submitted INTEGER NOT NULL CHECK (submitted IN (0, 1)),
    created_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS local_journal (
    journal_id TEXT PRIMARY KEY,
    operation_kind TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    path TEXT NOT NULL DEFAULT '',
    expected_hash TEXT,
    target_hash TEXT,
    backup_content TEXT,
    status TEXT NOT NULL,
    updated_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS local_conflicts (
    conflict_id TEXT PRIMARY KEY,
    entity_id TEXT NOT NULL,
    path TEXT NOT NULL,
    reason TEXT NOT NULL,
    base_revision INTEGER,
    base_content TEXT,
    local_content TEXT,
    server_revision INTEGER,
    server_hash TEXT,
    server_content TEXT,
    created_at TEXT NOT NULL,
    resolved INTEGER NOT NULL CHECK (resolved IN (0, 1))
) STRICT;
";
