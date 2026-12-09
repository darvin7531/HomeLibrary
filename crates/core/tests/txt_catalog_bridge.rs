use homelibrary_core::{Library,Runtime,RuntimeConfig,Book,catalog::*,history::*};
use rusqlite::Connection;
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet},fs,path::Path};
use tempfile::tempdir;
use uuid::Uuid;
const TEXT:&str="Hello, мир!";
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn space(book:&Book)->TextSpace{TextSpace{edition:Uuid::parse_str(&book.edition_id).unwrap(),
    resource_hash:Sha256::digest(TEXT.as_bytes()).into(),byte_len:book.bytes as u64}}
fn fixture(root:&Path)->(Library,Scope,Book,TextSpace){
    let source=root.join("book.txt");fs::write(&source,TEXT).unwrap();
    let mut lib=Library::open(root.join("live")).unwrap();
    let book=lib.import_txt(&source).unwrap();let s=space(&book);
    let scope=lib.init_history().unwrap();(lib,scope,book,s)
}
fn key(kind:EntityKind,id:Uuid)->EntityId{EntityId{kind,id}}
fn count(db:&Connection,table:&str)->i64{db.query_row(&format!("SELECT count(*) FROM {table}"),[],|r|r.get(0)).unwrap()}

#[test]
fn existing_txt_publication_preserves_coordinate_checkpoint_and_shared_sequence(){
    let dir=tempdir().unwrap();let (mut lib,scope,book,s)=fixture(dir.path());
    let saved=lib.save_checkpoint(&book.edition_id,7,0).unwrap();
    let profile=Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap();
    let run=lib.history_append(scope,u(10),&LocalHistoryCommand::Record(Event::RunStarted{
        profile,run:u(500),kind:RunKind::Initial,space:s.clone()})).unwrap();
    assert!(lib.txt_catalog_link(scope,s.edition).unwrap().is_none());
    assert!(lib.read_catalog_txt(scope,s.edition).is_err());
    let link=lib.publish_txt_catalog(scope,&s,u(1),u(2)).unwrap();
    assert_eq!(link.space,s);assert_eq!((link.work_creation.seq,link.edition_creation.seq),(2,3));
    assert_eq!(lib.read_catalog_txt(scope,s.edition).unwrap(),TEXT);
    assert_eq!(lib.resume(&book.edition_id).unwrap(),saved);
    assert_eq!(lib.list().unwrap(),vec![book.clone()]);
    assert_eq!(lib.import_txt(dir.path().join("book.txt")).unwrap(),book);
    let db=Connection::open(dir.path().join("live/library.db")).unwrap();
    assert_eq!(count(&db,"asset"),1);assert_eq!(count(&db,"edition"),1);
    assert_eq!(count(&db,"txt_catalog_link"),1);drop(db);
    let state=lib.mixed_replay(scope).unwrap();assert!(state.is_complete());
    assert!(state.accepted().contains_key(&run.id));
    assert_eq!(state.catalog().unwrap().entities[&key(EntityKind::Edition,s.edition)].parent,Some(key(EntityKind::Work,link.work)));
    drop(lib);
    let mut lib=Library::open(dir.path().join("live")).unwrap();
    assert_eq!(lib.publish_txt_catalog(scope,&s,u(1),u(2)).unwrap(),link);
    assert_eq!(lib.txt_catalog_link(scope,s.edition).unwrap(),Some(link));
    assert!(lib.publish_txt_catalog(scope,&s,u(3),u(4)).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap().len(),3);
}

#[test]
fn metadata_edits_and_delete_do_not_remove_physical_asset_or_original_receipt(){
    let dir=tempdir().unwrap();let (mut lib,scope,book,s)=fixture(dir.path());
    let link=lib.publish_txt_catalog(scope,&s,u(1),u(2)).unwrap();
    let entity=key(EntityKind::Work,link.work);
    lib.catalog_append(scope,u(3),&LocalCatalogCommand::Patch{target:EditTarget{entity,
        generation:link.work_creation,parent_generation:None},
        fields:BTreeMap::from([(Field::Title,FieldPatch{value:Some(Value::Text("renamed".into())),
            observed:BTreeSet::from([link.work_creation])})])}).unwrap();
    assert_eq!(lib.read_catalog_txt(scope,s.edition).unwrap(),TEXT);
    let state=lib.mixed_replay(scope).unwrap();
    let e=&state.catalog().unwrap().entities[&entity];
    lib.catalog_append(scope,u(4),&LocalCatalogCommand::Delete{
        target:EditTarget{entity,generation:link.work_creation,parent_generation:None},
        expected:e.generation_context()}).unwrap();
    assert!(lib.read_catalog_txt(scope,s.edition).is_err());
    assert_eq!(lib.publish_txt_catalog(scope,&s,u(1),u(2)).unwrap(),link);
    assert_eq!(lib.read_text(&book.edition_id).unwrap(),TEXT);
    assert_eq!(lib.list().unwrap(),vec![book]);
    lib.backup(dir.path().join("snap")).unwrap();
}

#[test]
fn stale_or_corrupt_file_and_coincident_catalog_identity_are_not_attached(){
    let dir=tempdir().unwrap();let (mut lib,scope,book,s)=fixture(dir.path());
    let mut bad=s.clone();bad.resource_hash[0]^=1;
    assert!(lib.publish_txt_catalog(scope,&bad,u(1),u(2)).is_err());
    assert!(lib.publish_txt_catalog(scope,&s,u(1),u(1)).is_err());
    let path=dir.path().join("live/objects").join(&book.hash);
    fs::write(&path,vec![b'x';book.bytes as usize]).unwrap();
    assert!(lib.publish_txt_catalog(scope,&s,u(1),u(2)).is_err());
    assert!(lib.mixed_records(scope).unwrap().is_empty());
    fs::write(&path,TEXT).unwrap();
    let work:String=Connection::open(dir.path().join("live/library.db")).unwrap()
        .query_row("SELECT work_id FROM edition",[],|r|r.get(0)).unwrap();
    lib.catalog_append(scope,u(3),&LocalCatalogCommand::Create{
        entity:key(EntityKind::Work,Uuid::parse_str(&work).unwrap()),parent:None,
        fields:BTreeMap::from([(Field::Title,Value::Text(book.title))])}).unwrap();
    assert!(lib.publish_txt_catalog(scope,&s,u(1),u(2)).is_err());
    assert!(lib.txt_catalog_link(scope,s.edition).unwrap().is_none());
    assert_eq!(lib.mixed_records(scope).unwrap().len(),1);
}

#[test]
fn link_insert_failure_rolls_back_both_catalog_operations_and_receipts(){
    let dir=tempdir().unwrap();let (mut lib,scope,_,s)=fixture(dir.path());
    let db=Connection::open(dir.path().join("live/library.db")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_link BEFORE INSERT ON txt_catalog_link
        BEGIN SELECT RAISE(ABORT,'link failure'); END;").unwrap();
    assert!(lib.publish_txt_catalog(scope,&s,u(1),u(2)).is_err());
    assert!(lib.mixed_records(scope).unwrap().is_empty());
    assert_eq!(count(&db,"history_local_request"),0);assert_eq!(count(&db,"catalog_local_request"),0);
    db.execute_batch("DROP TRIGGER reject_link").unwrap();drop(db);
    assert_eq!(lib.publish_txt_catalog(scope,&s,u(1),u(2)).unwrap().work_creation.seq,1);
}

#[test]
fn verified_restore_archives_link_and_can_republish_without_reimport(){
    let dir=tempdir().unwrap();let (mut lib,scope,book,s)=fixture(dir.path());
    let link=lib.publish_txt_catalog(scope,&s,u(1),u(2)).unwrap();
    let records=lib.mixed_records(scope).unwrap();let snap=dir.path().join("snap");
    lib.backup(&snap).unwrap();Library::verify_backup(&snap).unwrap();
    let target=dir.path().join("restored");Library::restore_backup(&snap,&target).unwrap();
    let mut copy=Library::open(target).unwrap();
    assert_eq!(copy.txt_catalog_link(scope,s.edition).unwrap(),Some(link));
    assert!(copy.read_catalog_txt(scope,s.edition).is_err());
    assert!(copy.publish_txt_catalog(scope,&s,u(1),u(2)).is_err());
    let new=copy.init_history().unwrap();
    assert!(copy.txt_catalog_link(new,s.edition).unwrap().is_none());
    let new_link=copy.publish_txt_catalog(new,&s,u(1),u(2)).unwrap();
    assert_eq!(new_link.space,s);assert_eq!(copy.mixed_records(scope).unwrap(),records);
    assert_eq!(copy.list().unwrap(),vec![book]);assert_eq!(copy.read_catalog_txt(new,s.edition).unwrap(),TEXT);
    copy.backup(dir.path().join("next")).unwrap();
}

#[test]
fn link_corruption_blocks_read_and_backup(){
    let dir=tempdir().unwrap();let (mut lib,scope,_,s)=fixture(dir.path());
    lib.publish_txt_catalog(scope,&s,u(1),u(2)).unwrap();
    let db=Connection::open(dir.path().join("live/library.db")).unwrap();
    db.execute("UPDATE txt_catalog_link SET resource_hash=zeroblob(32)",[]).unwrap();drop(db);
    assert!(lib.txt_catalog_link(scope,s.edition).is_err());assert!(lib.read_catalog_txt(scope,s.edition).is_err());
    assert!(lib.backup(dir.path().join("invalid")).is_err());
}

#[test]
fn runtime_and_v12_upgrade_do_not_automatically_publish(){
    let dir=tempdir().unwrap();let (mut lib,scope,book,s)=fixture(dir.path());
    let saved=lib.save_checkpoint(&book.edition_id,7,0).unwrap();drop(lib);
    let root=dir.path().join("live");let db=Connection::open(root.join("library.db")).unwrap();
    db.execute_batch("BEGIN; DROP TABLE IF EXISTS journal_capacity_profile; DROP TABLE txt_catalog_link; DELETE FROM migration WHERE version>=13; PRAGMA user_version=12; COMMIT;").unwrap();drop(db);
    let rt=Runtime::start(&root,RuntimeConfig::default()).unwrap();let h=rt.handle();
    assert!(h.txt_catalog_link(scope,s.edition).unwrap().wait().unwrap().is_none());
    assert!(h.mixed_records(scope).unwrap().wait().unwrap().is_empty());
    let link=h.publish_txt_catalog(scope,s.clone(),u(1),u(2)).unwrap().wait().unwrap();
    assert_eq!(h.txt_catalog_link(scope,s.edition).unwrap().wait().unwrap(),Some(link));
    assert_eq!(h.read_catalog_txt(scope,s.edition).unwrap().wait().unwrap(),TEXT);
    rt.shutdown().unwrap();
    let lib=Library::open(&root).unwrap();assert_eq!(lib.resume(&book.edition_id).unwrap(),saved);
    let snap=fs::read_dir(root.join(".migration-backups")).unwrap().next().unwrap().unwrap().path();
    Library::verify_backup(snap).unwrap();
}
