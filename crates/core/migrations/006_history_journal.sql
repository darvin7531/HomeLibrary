-- Experimental local E1 journal. Stored records are NOT accepted/ACKed facts.
CREATE TABLE history_scope (
    library BLOB NOT NULL CHECK(length(library)=16),
    epoch BLOB NOT NULL CHECK(length(epoch)=16),
    active INTEGER NOT NULL CHECK(active IN (0,1)),
    PRIMARY KEY(library,epoch)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX history_one_active ON history_scope(active) WHERE active=1;
CREATE TABLE history_operation (
    library BLOB NOT NULL,
    epoch BLOB NOT NULL,
    origin BLOB NOT NULL CHECK(length(origin)=16),
    seq INTEGER NOT NULL CHECK(seq>0),
    record BLOB NOT NULL CHECK(length(record) BETWEEN 1 AND 4096),
    digest BLOB NOT NULL CHECK(length(digest)=32),
    PRIMARY KEY(library,epoch,origin,seq),
    FOREIGN KEY(library,epoch) REFERENCES history_scope(library,epoch)
) STRICT, WITHOUT ROWID;
