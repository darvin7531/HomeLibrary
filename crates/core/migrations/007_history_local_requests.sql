-- A local command receipt and its immutable operation commit together.
CREATE TABLE history_local_request (
    library BLOB NOT NULL,
    epoch BLOB NOT NULL,
    request BLOB NOT NULL CHECK(length(request)=16),
    origin BLOB NOT NULL CHECK(length(origin)=16),
    seq INTEGER NOT NULL CHECK(seq>0),
    PRIMARY KEY(library,epoch,request),
    UNIQUE(library,epoch,origin,seq),
    FOREIGN KEY(library,epoch,origin,seq)
        REFERENCES history_operation(library,epoch,origin,seq)
) STRICT, WITHOUT ROWID;
