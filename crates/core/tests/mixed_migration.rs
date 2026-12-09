use homelibrary_core::{Library, history::*, catalog::*, mixed_journal::*};
use rusqlite::{Connection, OpenFlags, params, types::Value as SqlValue};
use sha2::{Digest,Sha256};
use std::{fs,path::Path,collections::BTreeMap};
use tempfile::tempdir;
use uuid::Uuid;

const V10: [&str;10] = [
    include_str!("../migrations/001_initial.sql"), include_str!("../migrations/002_import_recovery.sql"),
    include_str!("../migrations/003_durable_jobs.sql"), include_str!("../migrations/004_recovery_cursor.sql"),
    include_str!("../migrations/005_catalog_indexes.sql"), include_str!("../migrations/006_history_journal.sql"),
    include_str!("../migrations/007_history_local_requests.sql"), include_str!("../migrations/008_history_drafts.sql"),
    include_str!("../migrations/009_history_freeze.sql"), include_str!("../migrations/010_history_producer.sql"),
];
const TABLES: [&str;7] = ["history_scope","history_operation","history_local_request",
    "history_draft","history_freeze","history_producer","checkpoint"];
fn u(n:u128)->Uuid { Uuid::from_u128(n) }
fn version(db:&Connection)->i64 { db.pragma_query_value(None,"user_version",|r|r.get(0)).unwrap() }
fn fk(db:&Connection) {
    let count:i64=db.query_row("SELECT count(*) FROM pragma_foreign_key_check",[],|r|r.get(0)).unwrap();
    assert_eq!(count,0);
}
fn rows(db:&Connection,table:&str)->Vec<Vec<SqlValue>> {
    let mut stmt=db.prepare(&format!("SELECT * FROM {table} ORDER BY 1,2")).unwrap();
    let cols=stmt.column_count();
    let result=stmt.query_map([],|r|(0..cols).map(|i|r.get(i)).collect::<rusqlite::Result<Vec<SqlValue>>>()).unwrap()
        .collect::<rusqlite::Result<Vec<_>>>().unwrap();
    // Some tables share the first two columns, so compare full row multisets.
    result
}
fn assert_rows(a:&Connection,b:&Connection,table:&str) {
    let mut left=rows(a,table);let mut right=rows(b,table);
    left.sort_by_cached_key(|r|format!("{r:?}"));right.sort_by_cached_key(|r|format!("{r:?}"));
    assert_eq!(left,right,"{table}");
}
fn store(db:&Connection,op:&Operation,request:Option<Uuid>) {
    let bytes=encode_operation(op).unwrap();let digest=Sha256::digest(&bytes);
    db.execute("INSERT INTO history_operation VALUES (?1,?2,?3,?4,?5,?6)",
        params![op.scope.library.as_bytes().as_slice(),op.scope.epoch.as_bytes().as_slice(),
            op.id.origin.as_bytes().as_slice(),op.id.seq as i64,bytes,digest.as_slice()]).unwrap();
    if let Some(req)=request {
        db.execute("INSERT INTO history_local_request VALUES (?1,?2,?3,?4,?5)",
            params![op.scope.library.as_bytes().as_slice(),op.scope.epoch.as_bytes().as_slice(),
                req.as_bytes().as_slice(),op.id.origin.as_bytes().as_slice(),op.id.seq as i64]).unwrap();
    }
}
struct Fixture { scope:Scope, edition:Uuid, run:OpId, session:Uuid, origin:Uuid, frozen:Operation }
/// Create a genuine v10 database using the original migration bytes, not a
/// v11 database with user_version lowered. Include all dependent tables.
fn fixture(root:&Path)->Fixture {
    fs::create_dir_all(root.join("objects")).unwrap();
    let db=Connection::open(root.join("library.db")).unwrap();
    db.pragma_update(None,"foreign_keys","ON").unwrap();
    for (i,sql) in V10.iter().enumerate() {
        db.execute_batch(sql).unwrap();
        db.execute("INSERT INTO migration VALUES (?1,?2)",params![i as i64+1,format!("{:x}",Sha256::digest(sql.as_bytes()))]).unwrap();
    }
    db.pragma_update(None,"user_version",10).unwrap();
    let scope=Scope{library:u(1),epoch:u(2)};let profile=u(3);let origin=u(4);
    let edition=u(5);let session=u(6);let work=u(7);
    db.execute("INSERT INTO identity VALUES (1,?1,?2,?3)",params![scope.library.to_string(),profile.to_string(),origin.to_string()]).unwrap();
    let data=b"abcdefghij";let hash=format!("{:x}",Sha256::digest(data));
    fs::write(root.join("objects").join(&hash),data).unwrap();
    db.execute("INSERT INTO asset VALUES (?1,10)",[&hash]).unwrap();
    db.execute("INSERT INTO work VALUES (?1,'Book')",[work.to_string()]).unwrap();
    db.execute("INSERT INTO edition VALUES (?1,?2,?3,'txt')",params![edition.to_string(),work.to_string(),hash]).unwrap();
    db.execute("INSERT INTO checkpoint VALUES (?1,7,2)",[edition.to_string()]).unwrap();
    db.execute("INSERT INTO history_scope VALUES (?1,?2,1)",params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice()]).unwrap();
    let run=OpId{origin,seq:1};
    let start=Operation{scope,id:run,schema:OP_SCHEMA,delivery:BTreeMap::new(),
        event:Event::RunStarted{profile,run:u(8),kind:RunKind::Initial,
            space:TextSpace{edition,resource_hash:Sha256::digest(data).into(),byte_len:10}}};
    store(&db,&start,Some(u(10)));
    let frozen=Operation{scope,id:OpId{origin,seq:2},schema:OP_SCHEMA,delivery:BTreeMap::new(),
        event:Event::PositionRecorded{run_start:run,session,byte_offset:5,kind:PositionKind::Active,supersedes:None}};
    store(&db,&frozen,Some(u(11)));
    db.execute("INSERT INTO history_freeze VALUES (?1,?2,?3,?4,1)",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),u(11).as_bytes().as_slice(),edition.to_string()]).unwrap();
    db.execute("INSERT INTO history_draft VALUES (?1,?2,?3,?4,1,?5,7,2)",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),edition.to_string(),origin.as_bytes().as_slice(),session.as_bytes().as_slice()]).unwrap();
    db.execute("INSERT INTO history_producer VALUES (?1,?2,?3,?4,1,?5,3)",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),edition.to_string(),origin.as_bytes().as_slice(),session.as_bytes().as_slice()]).unwrap();
    // An archived epoch with its own immutable history and receipt.
    let archived=Scope{epoch:u(20),..scope};
    db.execute("INSERT INTO history_scope VALUES (?1,?2,0)",params![archived.library.as_bytes().as_slice(),archived.epoch.as_bytes().as_slice()]).unwrap();
    let archived_start=Operation{scope:archived,id:OpId{origin:u(21),seq:1},..start};
    store(&db,&archived_start,Some(u(22)));
    fk(&db);
    Fixture{scope,edition,run,session,origin,frozen}
}
fn snapshot(root:&Path)->std::path::PathBuf {
    fs::read_dir(root.join(".migration-backups")).unwrap().next().unwrap().unwrap().path()
}
fn read(path:&Path)->Connection { Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap() }

#[test]
fn populated_v10_upgrade_preserves_every_row_and_old_snapshot_then_continues() {
    let dir=tempdir().unwrap();let root=dir.path().join("live");let f=fixture(&root);
    let mut lib=Library::open(&root).unwrap();
    let snap=snapshot(&root);
    assert_eq!(Library::verify_backup(&snap).unwrap().books,1);
    let old=read(&snap.join("library.db"));let live=read(&root.join("library.db"));
    assert_eq!(version(&old),10);assert_eq!(version(&live),if cfg!(feature="long-lived-journal"){14}else{13});fk(&live);
    for table in TABLES { assert_rows(&old,&live,table); }
    assert_eq!(live.query_row("SELECT count(*) FROM migration",[],|r|r.get::<_,i64>(0)).unwrap(),if cfg!(feature="long-lived-journal"){14}else{13});
    for (i,sql) in V10.iter().enumerate() {
        assert_eq!(live.query_row("SELECT checksum FROM migration WHERE version=?1",[i as i64+1],|r|r.get::<_,String>(0)).unwrap(),
            format!("{:x}",Sha256::digest(sql.as_bytes())));
    }
    drop(live);drop(old);
    let lease=lib.history_producer(f.scope,f.edition).unwrap().unwrap();
    assert_eq!(lease.generation,3);assert_eq!(lease.run_start,f.run);
    let draft=lib.history_draft(f.scope,f.edition).unwrap().unwrap();
    assert_eq!(draft.checkpoint.revision,2);
    // Retry an old freeze (no new publication), then freeze current draft.
    let old_command=FreezeDraft{request:u(11),expected:ProgressDraft{scope:f.scope,edition:f.edition,
        run_start:f.run,session:f.session,checkpoint:homelibrary_core::Checkpoint{byte_offset:5,revision:1}},supersedes:None};
    assert_eq!(lib.freeze_fenced_draft(&lease,&old_command).unwrap(),f.frozen);
    let next=lib.freeze_fenced_draft(&lease,&FreezeDraft{request:u(12),expected:draft,supersedes:Some(f.frozen.id)}).unwrap();
    assert_eq!(next.id,OpId{origin:f.origin,seq:3});
    assert_eq!(lib.history_draft(f.scope,f.edition).unwrap(),None);
    let fresh=dir.path().join("new-snapshot");lib.backup(&fresh).unwrap();Library::verify_backup(&fresh).unwrap();
    let restored=dir.path().join("restore-v10");Library::restore_backup(&snap,&restored).unwrap();
    let mut copy=Library::open(&restored).unwrap();
    assert_eq!(copy.history_draft(f.scope,f.edition).unwrap().unwrap().checkpoint.revision,2);
    assert!(copy.history_producer(f.scope,f.edition).is_err());
    assert_ne!(copy.init_history().unwrap(),f.scope);
    copy.backup(dir.path().join("restored-v11-snapshot")).unwrap();
}

#[test]
fn migration_rolls_back_after_partial_ddl_and_preserves_backup() {
    let dir=tempdir().unwrap();let root=dir.path().join("live");fixture(&root);
    let db=Connection::open(root.join("library.db")).unwrap();
    // The last replacement table collides after four successful CREATEs.
    db.execute_batch("CREATE TABLE history_producer_v11(dummy INTEGER) STRICT;").unwrap();drop(db);
    assert!(Library::open(&root).is_err());
    let snap=snapshot(&root);Library::verify_backup(&snap).unwrap();
    let old=read(&snap.join("library.db"));let live=read(&root.join("library.db"));
    assert_eq!(version(&live),10);fk(&live);
    for table in TABLES { assert_rows(&old,&live,table); }
    assert_eq!(live.query_row("SELECT count(*) FROM sqlite_schema WHERE name IN ('history_operation_v11','history_local_request_v11','history_draft_v11','history_freeze_v11')",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    assert_eq!(live.query_row("SELECT count(*) FROM migration",[],|r|r.get::<_,i64>(0)).unwrap(),10);
}

#[test]
fn corrupt_legacy_record_blocks_upgrade_before_ddl() {
    let dir=tempdir().unwrap();let root=dir.path().join("live");fixture(&root);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute("UPDATE history_operation SET digest=zeroblob(32)",[]).unwrap();drop(db);
    assert!(Library::open(&root).is_err());
    let db=read(&root.join("library.db"));
    assert_eq!(version(&db),10);
    assert_eq!(db.query_row("SELECT count(*) FROM history_operation",[],|r|r.get::<_,i64>(0)).unwrap(),3);
    assert_eq!(db.query_row("SELECT count(*) FROM migration",[],|r|r.get::<_,i64>(0)).unwrap(),10);
}

#[test]
fn v11_constraints_accept_bounded_formats_but_legacy_api_rejects_catalog() {
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let mut lib=Library::open(&root).unwrap();let scope=lib.init_history().unwrap();
    let op=MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
        fact:CatalogFact{scope,id:OpId{origin:u(99),seq:1},event:CatalogEvent::Create{
            entity:EntityId{kind:EntityKind::Work,id:u(98)},parent:None,
            fields:BTreeMap::from([(Field::Title,Value::Text("x".repeat(MAX_METADATA_TEXT_BYTES)))])}},
        delivery:BTreeMap::new()});
    let record=encode_mixed(&op).unwrap();assert!(record.len()>4096);
    assert!(lib.history_store(scope,std::slice::from_ref(&record)).is_err());
    assert!(lib.history_records(scope).unwrap().is_empty());drop(lib);
    let db=Connection::open(root.join("library.db")).unwrap();
    db.pragma_update(None,"foreign_keys","ON").unwrap();assert_eq!(version(&db),if cfg!(feature="long-lived-journal"){14}else{13});
    // Isolated transaction: DDL capacity only; no supported HLC1 writer yet.
    db.execute_batch("BEGIN").unwrap();
    let insert=|seq:i64,bytes:&[u8]|db.execute("INSERT INTO history_operation VALUES (?1,?2,?3,?4,?5,zeroblob(32))",
        params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice(),u(99).as_bytes().as_slice(),seq,bytes]);
    for (i,magic,len,valid) in [(1,b"HLJ1",4096,true),(2,b"HLJ1",4097,false),(3,b"HLC1",32768,true),
        (4,b"HLC1",32769,false),(5,b"NOPE",4,false)] {
        let mut bytes=vec![0;len];bytes[..4].copy_from_slice(magic);assert_eq!(insert(i,&bytes).is_ok(),valid);
    }
    assert!(insert(6,&record).is_ok());assert!(insert(7,b"HLJ").is_err());
    fk(&db);db.execute_batch("ROLLBACK").unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM history_operation",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    drop(db);assert!(Library::open(&root).unwrap().history_records(scope).unwrap().is_empty());
}
