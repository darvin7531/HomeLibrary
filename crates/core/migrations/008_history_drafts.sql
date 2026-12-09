-- Unpublished local position; checkpoint and draft update together.
-- Isolated restore archives the scope, preserving the original draft.
CREATE TABLE history_draft (
    library BLOB NOT NULL,
    epoch BLOB NOT NULL,
    edition_id TEXT NOT NULL REFERENCES edition(id),
    run_origin BLOB NOT NULL CHECK(length(run_origin)=16),
    run_seq INTEGER NOT NULL CHECK(run_seq>0),
    session BLOB NOT NULL CHECK(length(session)=16),
    byte_offset INTEGER NOT NULL CHECK(byte_offset>=0),
    revision INTEGER NOT NULL CHECK(revision>0),
    PRIMARY KEY(library,epoch,edition_id),
    FOREIGN KEY(library,epoch,run_origin,run_seq)
        REFERENCES history_operation(library,epoch,origin,seq)
) STRICT, WITHOUT ROWID;
