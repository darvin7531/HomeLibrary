-- Root-local round-robin recovery cursor; retain identity, not transient rowid.
CREATE TABLE recovery_cursor (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    last_import_id TEXT REFERENCES import_job(id)
) STRICT;
INSERT INTO recovery_cursor(singleton,last_import_id) VALUES (1,NULL);
