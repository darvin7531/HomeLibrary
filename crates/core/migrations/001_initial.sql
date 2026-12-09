CREATE TABLE migration (
    version INTEGER PRIMARY KEY,
    checksum TEXT NOT NULL
) STRICT;
CREATE TABLE identity (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    library_id TEXT NOT NULL,
    profile_id TEXT NOT NULL,
    origin_id TEXT NOT NULL
) STRICT;
CREATE TABLE asset (
    hash TEXT PRIMARY KEY CHECK(length(hash) = 64),
    bytes INTEGER NOT NULL CHECK(bytes > 0)
) STRICT;
CREATE TABLE work (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL CHECK(length(title) > 0)
) STRICT;
CREATE TABLE edition (
    id TEXT PRIMARY KEY,
    work_id TEXT NOT NULL REFERENCES work(id),
    asset_hash TEXT NOT NULL UNIQUE REFERENCES asset(hash),
    format TEXT NOT NULL CHECK(format = 'txt')
) STRICT;
CREATE TABLE checkpoint (
    edition_id TEXT PRIMARY KEY REFERENCES edition(id),
    byte_offset INTEGER NOT NULL CHECK(byte_offset >= 0),
    revision INTEGER NOT NULL CHECK(revision > 0)
) STRICT;
CREATE TABLE import_job (
    id TEXT PRIMARY KEY,
    hash TEXT NOT NULL CHECK(length(hash) = 64),
    bytes INTEGER NOT NULL CHECK(bytes > 0),
    state TEXT NOT NULL CHECK(state IN ('pending','completed','interrupted'))
) STRICT;
