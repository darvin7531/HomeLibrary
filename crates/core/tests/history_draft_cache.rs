use homelibrary_core::{Library,history::*};
use rusqlite::Connection;
use sha2::{Digest,Sha256};
use std::{collections::BTreeMap,fs};
use tempfile::tempdir;
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn setup(root:&std::path::Path,source:&std::path::Path)->(Library,DraftWrite,ProducerLease){
    fs::write(source,b"abcdefghij").unwrap();
    let mut lib=Library::open(root).unwrap();
    let book=lib.import_txt(source).unwrap();
    let edition=Uuid::parse_str(&book.edition_id).unwrap();
    let profile=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();
    let scope=lib.init_history().unwrap();
    let run=lib.history_append(scope,u(1),&LocalHistoryCommand::Record(Event::RunStarted{
        profile,run:u(100),kind:RunKind::Initial,
        space:TextSpace{edition,resource_hash:Sha256::digest(b"abcdefghij").into(),byte_len:10}
    })).unwrap();
    let claim=ProducerClaim{scope,edition,run_start:run.id,session:u(200),expected_generation:0};
    let lease=lib.claim_history_producer(&claim).unwrap();
    (lib,DraftWrite{scope,edition,run_start:run.id,session:u(200),byte_offset:3,expected_revision:0},lease)
}
fn remote(w:&DraftWrite,seq:u64)->Vec<u8>{
    encode_operation(&Operation{scope:w.scope,id:OpId{origin:u(300),seq},schema:OP_SCHEMA,
        delivery:BTreeMap::new(),event:Event::PositionRecorded{run_start:w.run_start,
            session:u(301),byte_offset:5,kind:PositionKind::Active,supersedes:None}}).unwrap()
}

#[test]
fn warm_save_still_validates_generation_revision_and_bounds(){
    let dir=tempdir().unwrap();
    let (mut lib,mut w,lease)=setup(&dir.path().join("live"),&dir.path().join("book.txt"));
    lib.save_fenced_checkpoint(&lease,&w).unwrap();
    w.expected_revision=1;w.byte_offset=4;
    let saved=lib.save_fenced_checkpoint(&lease,&w).unwrap();
    w.expected_revision=2;w.byte_offset=11;
    assert!(lib.save_fenced_checkpoint(&lease,&w).is_err());
    w.byte_offset=5;w.expected_revision=1;
    assert!(lib.save_fenced_checkpoint(&lease,&w).is_err());
    let mut wrong=lease.clone();wrong.generation+=1;w.expected_revision=2;
    assert!(lib.save_fenced_checkpoint(&wrong,&w).is_err());
    assert_eq!(lib.history_draft(w.scope,w.edition).unwrap(),Some(saved));
    assert_eq!(lib.save_fenced_checkpoint(&lease,&w).unwrap().checkpoint.revision,3);
}

#[test]
fn same_connection_history_write_invalidates_warm_cache(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let (mut lib,mut w,lease)=setup(&root,&dir.path().join("book.txt"));
    lib.save_fenced_checkpoint(&lease,&w).unwrap();
    // Fault trigger simulates stored-record damage caused by the next
    // journal mutation. Own writes do not advance PRAGMA data_version.
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("CREATE TRIGGER damage_record AFTER INSERT ON history_operation
        BEGIN UPDATE history_operation SET digest=zeroblob(32) WHERE origin=NEW.origin; END;").unwrap();
    drop(db);
    w.expected_revision=1;w.byte_offset=4;
    lib.save_fenced_checkpoint(&lease,&w).unwrap(); // recache after external commit
    lib.history_store(w.scope,&[remote(&w,1)]).unwrap();
    w.expected_revision=2;w.byte_offset=5;
    assert!(lib.save_fenced_checkpoint(&lease,&w).is_err());
    assert_eq!(lib.resume(&w.edition.to_string()).unwrap().revision,2);
}

#[test]
fn external_commit_with_unchanged_row_count_cannot_hide_corrupt_journal(){
    let dir=tempdir().unwrap();let root=dir.path().join("live");
    let (mut lib,mut w,lease)=setup(&root,&dir.path().join("book.txt"));
    lib.save_fenced_checkpoint(&lease,&w).unwrap();
    let db=Connection::open(root.join("library.db")).unwrap();
    db.execute("UPDATE history_operation SET digest=zeroblob(32)",[]).unwrap();drop(db);
    w.expected_revision=1;w.byte_offset=4;
    assert!(lib.save_fenced_checkpoint(&lease,&w).is_err());
    assert_eq!(lib.resume(&w.edition.to_string()).unwrap().revision,1);
}

#[test]
fn freeze_and_new_draft_preserve_history_and_revalidate(){
    let dir=tempdir().unwrap();
    let (mut lib,mut w,lease)=setup(&dir.path().join("live"),&dir.path().join("book.txt"));
    let first=lib.save_fenced_checkpoint(&lease,&w).unwrap();
    let op=lib.freeze_fenced_draft(&lease,&FreezeDraft{request:u(2),expected:first,supersedes:None}).unwrap();
    w.expected_revision=1;w.byte_offset=2;
    let d=lib.save_fenced_checkpoint(&lease,&w).unwrap();
    let next=lib.freeze_fenced_draft(&lease,&FreezeDraft{request:u(3),expected:d,supersedes:Some(op.id)}).unwrap();
    assert_eq!(next.id.seq,3);
    assert_eq!(lib.history_replay(w.scope).unwrap().accepted.len(),3);
}
