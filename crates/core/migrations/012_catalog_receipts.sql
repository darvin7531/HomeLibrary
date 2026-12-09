-- Full local intent is distinct from the replicated event. Bind a versioned
-- command digest and its immutable operation to the existing shared receipt.
CREATE TABLE catalog_local_request (
    library BLOB NOT NULL,
    epoch BLOB NOT NULL,
    request BLOB NOT NULL CHECK(length(request)=16),
    command_digest BLOB NOT NULL CHECK(length(command_digest)=32),
    binding_digest BLOB NOT NULL CHECK(length(binding_digest)=32),
    PRIMARY KEY(library,epoch,request),
    FOREIGN KEY(library,epoch,request)
        REFERENCES history_local_request(library,epoch,request)
) STRICT, WITHOUT ROWID;
-- v11 had no supported catalog author. Never invent fingerprints for
-- externally injected catalog receipts; fail atomically if any exist.
INSERT INTO catalog_local_request(library,epoch,request,command_digest,binding_digest)
SELECT r.library,r.epoch,r.request,NULL,NULL
FROM history_local_request r JOIN history_operation o USING(library,epoch,origin,seq)
WHERE substr(o.record,1,4)=X'484C4331';
