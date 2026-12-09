-- The durable request is separate from the verified import intent.
-- No absolute source paths are persisted or replayed after restore.
CREATE TABLE durable_job (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK(kind = 'import_txt'),
    title TEXT NOT NULL CHECK(length(title) BETWEEN 1 AND 1024),
    cancelled INTEGER NOT NULL DEFAULT 0 CHECK(cancelled IN (0,1))
) STRICT;
