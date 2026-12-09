-- Disposable single-scope derived database, format 2. No canonical payload.
CREATE TABLE manifest(
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    version INTEGER NOT NULL CHECK(version=2),
    library BLOB NOT NULL CHECK(length(library)=16),
    epoch BLOB NOT NULL CHECK(length(epoch)=16),
    digest BLOB NOT NULL CHECK(length(digest)=32),
    records INTEGER NOT NULL,
    encoded_bytes INTEGER NOT NULL,
    value_bytes INTEGER NOT NULL,
    catalog_edges INTEGER NOT NULL,
    required_edges INTEGER NOT NULL,
    catalog_records INTEGER NOT NULL,
    fits_budget INTEGER NOT NULL CHECK(fits_budget IN(0,1))
) STRICT;
CREATE TABLE fact(
    origin BLOB NOT NULL CHECK(length(origin)=16),
    seq INTEGER NOT NULL CHECK(seq>0),
    tag INTEGER NOT NULL CHECK(tag IN(1,2,3,4,5,11,12,13,14)),
    digest BLOB NOT NULL CHECK(length(digest)=32),
    encoded_bytes INTEGER NOT NULL CHECK(encoded_bytes>0),
    value_bytes INTEGER NOT NULL CHECK(value_bytes>=0),
    catalog_edges INTEGER NOT NULL CHECK(catalog_edges>=0),
    required_edges INTEGER NOT NULL CHECK(required_edges>=0),
    entity_kind INTEGER,
    entity_id BLOB,
    run_origin BLOB,
    run_seq INTEGER,
    run_uuid BLOB,
    PRIMARY KEY(origin,seq),
    CHECK((tag>=11 AND entity_kind IN(1,2) AND length(entity_id)=16 AND run_origin IS NULL AND run_seq IS NULL AND run_uuid IS NULL)
        OR (tag<11 AND entity_kind IS NULL AND entity_id IS NULL AND length(run_origin)=16 AND run_seq>0
        AND ((tag=1 AND length(run_uuid)=16) OR (tag!=1 AND run_uuid IS NULL))))
) STRICT, WITHOUT ROWID;
CREATE INDEX fact_entity ON fact(entity_kind,entity_id,tag,origin,seq) WHERE entity_kind IS NOT NULL;
CREATE INDEX fact_run ON fact(run_origin,run_seq,origin,seq) WHERE run_origin IS NOT NULL;
CREATE TABLE edge(
    origin BLOB NOT NULL,
    seq INTEGER NOT NULL,
    target_origin BLOB NOT NULL CHECK(length(target_origin)=16),
    target_seq INTEGER NOT NULL CHECK(target_seq>0),
    flags INTEGER NOT NULL CHECK(flags BETWEEN 1 AND 3),
    PRIMARY KEY(origin,seq,target_origin,target_seq),
    FOREIGN KEY(origin,seq) REFERENCES fact(origin,seq)
) STRICT, WITHOUT ROWID;
-- A target can be missing. Reverse lookup must retain that dependency.
CREATE INDEX edge_reverse ON edge(target_origin,target_seq,origin,seq);
