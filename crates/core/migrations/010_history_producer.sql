-- Durable writer fence, not a replicated session or authentication secret.
CREATE TABLE history_producer (
    library BLOB NOT NULL,
    epoch BLOB NOT NULL,
    edition_id TEXT NOT NULL REFERENCES edition(id),
    run_origin BLOB NOT NULL CHECK(length(run_origin)=16),
    run_seq INTEGER NOT NULL CHECK(run_seq>0),
    session BLOB NOT NULL CHECK(length(session)=16),
    generation INTEGER NOT NULL CHECK(generation>0),
    PRIMARY KEY(library,epoch,edition_id),
    FOREIGN KEY(library,epoch,run_origin,run_seq)
        REFERENCES history_operation(library,epoch,origin,seq)
) STRICT, WITHOUT ROWID;
