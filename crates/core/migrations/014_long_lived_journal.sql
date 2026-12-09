-- Incompatible storage capability boundary. v13 readers must reject this
-- database before mutation even if it has not yet crossed 4096 records.
-- This is a fixed format capability, not a configurable runtime quota.
CREATE TABLE journal_capacity_profile (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    max_records INTEGER NOT NULL CHECK(max_records=32768)
) STRICT;
INSERT INTO journal_capacity_profile(singleton,max_records) VALUES (1,32768);
