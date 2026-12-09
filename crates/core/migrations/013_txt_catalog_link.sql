-- Local attachment of an immutable verified TXT coordinate to two explicit
-- catalog creation receipts. No automatic backfill from coincident UUIDs.
CREATE TABLE txt_catalog_link (
    library BLOB NOT NULL,
    epoch BLOB NOT NULL,
    edition_id TEXT NOT NULL REFERENCES edition(id),
    work_id TEXT NOT NULL REFERENCES work(id),
    resource_hash BLOB NOT NULL CHECK(length(resource_hash)=32),
    byte_len INTEGER NOT NULL CHECK(byte_len>0),
    origin BLOB NOT NULL CHECK(length(origin)=16),
    work_request BLOB NOT NULL CHECK(length(work_request)=16),
    edition_request BLOB NOT NULL CHECK(length(edition_request)=16 AND edition_request!=work_request),
    PRIMARY KEY(library,epoch,edition_id),
    UNIQUE(library,epoch,work_id),
    UNIQUE(library,epoch,work_request),
    UNIQUE(library,epoch,edition_request),
    FOREIGN KEY(library,epoch,work_request) REFERENCES catalog_local_request(library,epoch,request),
    FOREIGN KEY(library,epoch,edition_request) REFERENCES catalog_local_request(library,epoch,request)
) STRICT, WITHOUT ROWID;
