-- Freeze receipt binds the request to the exact consumed checkpoint version.
CREATE TABLE history_freeze (
    library BLOB NOT NULL,
    epoch BLOB NOT NULL,
    request BLOB NOT NULL CHECK(length(request)=16),
    edition_id TEXT NOT NULL REFERENCES edition(id),
    revision INTEGER NOT NULL CHECK(revision>0),
    PRIMARY KEY(library,epoch,request),
    UNIQUE(library,epoch,edition_id,revision),
    FOREIGN KEY(library,epoch,request)
        REFERENCES history_local_request(library,epoch,request)
) STRICT, WITHOUT ROWID;
