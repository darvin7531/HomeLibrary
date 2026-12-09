-- Prepare a shared immutable operation table for HLJ1 and HLC1.
-- The migration runner owns the transaction and keeps foreign_keys ON.
-- Application APIs still accept HLJ1 only until all readers are migrated.
CREATE TABLE history_operation_v11 (
    library BLOB NOT NULL,
    epoch BLOB NOT NULL,
    origin BLOB NOT NULL CHECK(length(origin)=16),
    seq INTEGER NOT NULL CHECK(seq>0),
    record BLOB NOT NULL CHECK((substr(record,1,4)=X'484C4A31' AND length(record) BETWEEN 4 AND 4096)
        OR (substr(record,1,4)=X'484C4331' AND length(record) BETWEEN 4 AND 32768)),
    digest BLOB NOT NULL CHECK(length(digest)=32),
    PRIMARY KEY(library,epoch,origin,seq),
    FOREIGN KEY(library,epoch) REFERENCES history_scope(library,epoch)
) STRICT, WITHOUT ROWID;
-- A local command receipt and its immutable operation commit together.
CREATE TABLE history_local_request_v11 (
    library BLOB NOT NULL,
    epoch BLOB NOT NULL,
    request BLOB NOT NULL CHECK(length(request)=16),
    origin BLOB NOT NULL CHECK(length(origin)=16),
    seq INTEGER NOT NULL CHECK(seq>0),
    PRIMARY KEY(library,epoch,request),
    UNIQUE(library,epoch,origin,seq),
    FOREIGN KEY(library,epoch,origin,seq)
        REFERENCES history_operation_v11(library,epoch,origin,seq)
) STRICT, WITHOUT ROWID;

-- Unpublished local position; checkpoint and draft update together.
-- Isolated restore archives the scope, preserving the original draft.
CREATE TABLE history_draft_v11 (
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
        REFERENCES history_operation_v11(library,epoch,origin,seq)
) STRICT, WITHOUT ROWID;

-- Freeze receipt binds the request to the exact consumed checkpoint version.
CREATE TABLE history_freeze_v11 (
    library BLOB NOT NULL,
    epoch BLOB NOT NULL,
    request BLOB NOT NULL CHECK(length(request)=16),
    edition_id TEXT NOT NULL REFERENCES edition(id),
    revision INTEGER NOT NULL CHECK(revision>0),
    PRIMARY KEY(library,epoch,request),
    UNIQUE(library,epoch,edition_id,revision),
    FOREIGN KEY(library,epoch,request)
        REFERENCES history_local_request_v11(library,epoch,request)
) STRICT, WITHOUT ROWID;

-- Durable writer fence, not a replicated session or authentication secret.
CREATE TABLE history_producer_v11 (
    library BLOB NOT NULL,
    epoch BLOB NOT NULL,
    edition_id TEXT NOT NULL REFERENCES edition(id),
    run_origin BLOB NOT NULL CHECK(length(run_origin)=16),
    run_seq INTEGER NOT NULL CHECK(run_seq>0),
    session BLOB NOT NULL CHECK(length(session)=16),
    generation INTEGER NOT NULL CHECK(generation>0),
    PRIMARY KEY(library,epoch,edition_id),
    FOREIGN KEY(library,epoch,run_origin,run_seq)
        REFERENCES history_operation_v11(library,epoch,origin,seq)
) STRICT, WITHOUT ROWID;

-- Copy original values exactly; no regenerated IDs, receipts or digests.
INSERT INTO history_operation_v11 SELECT * FROM history_operation;
INSERT INTO history_local_request_v11 SELECT * FROM history_local_request;
INSERT INTO history_draft_v11 SELECT * FROM history_draft;
INSERT INTO history_freeze_v11 SELECT * FROM history_freeze;
INSERT INTO history_producer_v11 SELECT * FROM history_producer;

-- Drop children before parents. Rename with foreign keys enabled.
DROP TABLE history_freeze;
DROP TABLE history_draft;
DROP TABLE history_producer;
DROP TABLE history_local_request;
DROP TABLE history_operation;
ALTER TABLE history_operation_v11 RENAME TO history_operation;
ALTER TABLE history_local_request_v11 RENAME TO history_local_request;
ALTER TABLE history_draft_v11 RENAME TO history_draft;
ALTER TABLE history_freeze_v11 RENAME TO history_freeze;
ALTER TABLE history_producer_v11 RENAME TO history_producer;
