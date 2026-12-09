use homelibrary_core::{Library,Book,catalog::*,history::*,mixed_journal::TxtCatalogLink};
use rusqlite::{Connection,params};
use sha2::{Digest,Sha256};
use std::{collections::BTreeMap,fs,path::Path};
use tempfile::tempdir;
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn work(n:u128)->LocalCatalogCommand{
    LocalCatalogCommand::Create{entity:EntityId{kind:EntityKind::Work,id:u(n)},parent:None,
        fields:BTreeMap::from([(Field::Title,Value::Text("book".into()))])}
}
fn start(lib:&Library,space:TextSpace)->LocalHistoryCommand{
    LocalHistoryCommand::Record(Event::RunStarted{profile:Uuid::parse_str(&lib.identity().unwrap().profile_id).unwrap(),
        run:u(900),kind:RunKind::Initial,space})
}
fn fixture(root:&Path)->(Library,Scope,Book,TextSpace){
    let source=root.join("book.txt");let text=b"Hello, world!";
    fs::write(&source,text).unwrap();let mut lib=Library::open(root.join("live")).unwrap();
    let book=lib.import_txt(&source).unwrap();
    let space=TextSpace{edition:Uuid::parse_str(&book.edition_id).unwrap(),resource_hash:Sha256::digest(text).into(),byte_len:book.bytes as u64};
    let scope=lib.init_history().unwrap();(lib,scope,book,space)
}
#[test]
fn corrupt_earlier_catalog_binding_refuses_new_history_and_catalog_authoring(){
    let dir=tempdir().unwrap();let (mut lib,scope,_,space)=fixture(dir.path());
    let a=work(50);let b=work(51);lib.catalog_append(scope,u(1),&a).unwrap();
    let good=lib.catalog_append(scope,u(2),&b).unwrap();
    let db=Connection::open(dir.path().join("live/library.db")).unwrap();
    db.execute("UPDATE catalog_local_request SET binding_digest=zeroblob(32) WHERE request=?1",[u(1).as_bytes().as_slice()]).unwrap();drop(db);
    let command=start(&lib,space);
    assert!(lib.history_append(scope,u(3),&command).is_err());
    assert!(lib.catalog_append(scope,u(4),&work(52)).is_err());
    assert!(lib.catalog_append(scope,u(1),&a).is_err());
    assert_eq!(lib.catalog_append(scope,u(2),&b).unwrap(),good);
    assert_eq!(lib.mixed_records(scope).unwrap().len(),2);
    assert!(lib.backup(dir.path().join("invalid")).is_err());
}
#[test]
fn missing_local_catalog_author_receipt_refuses_backup_and_append(){
    let dir=tempdir().unwrap();let (mut lib,scope,_,_)=fixture(dir.path());
    lib.catalog_append(scope,u(1),&work(50)).unwrap();
    let db=Connection::open(dir.path().join("live/library.db")).unwrap();
    db.execute_batch("DELETE FROM catalog_local_request; DELETE FROM history_local_request;").unwrap();drop(db);
    assert!(lib.catalog_append(scope,u(2),&work(51)).is_err());
    assert!(lib.backup(dir.path().join("invalid")).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap().len(),1);
}
#[test]
fn missing_known_archived_author_receipt_refuses_backup(){
    let dir=tempdir().unwrap();let (mut lib,scope,_,_)=fixture(dir.path());
    lib.catalog_append(scope,u(1),&work(50)).unwrap();lib.catalog_append(scope,u(2),&work(51)).unwrap();
    let snap=dir.path().join("snap");lib.backup(&snap).unwrap();drop(lib);
    let target=dir.path().join("restored");Library::restore_backup(&snap,&target).unwrap();
    let copy=Library::open(&target).unwrap();
    let db=Connection::open(target.join("library.db")).unwrap();
    db.execute("DELETE FROM catalog_local_request WHERE request=?1",[u(1).as_bytes().as_slice()]).unwrap();
    db.execute("DELETE FROM history_local_request WHERE request=?1",[u(1).as_bytes().as_slice()]).unwrap();drop(db);
    assert_eq!(copy.mixed_records(scope).unwrap().len(),2);
    assert!(copy.backup(dir.path().join("invalid")).is_err());
}
fn publish(lib:&mut Library,scope:Scope,space:&TextSpace)->TxtCatalogLink{
    lib.publish_txt_catalog(scope,space,u(1),u(2)).unwrap()
}
#[test]
fn missing_publication_link_is_detected_in_lookup_raw_start_and_snapshot(){
    let dir=tempdir().unwrap();let (mut lib,scope,book,space)=fixture(dir.path());publish(&mut lib,scope,&space);
    let db=Connection::open(dir.path().join("live/library.db")).unwrap();
    db.execute("DELETE FROM txt_catalog_link",[]).unwrap();drop(db);
    assert!(lib.txt_catalog_link(scope,space.edition).is_err());
    assert!(lib.read_catalog_txt(scope,space.edition).is_err());
    let command=start(&lib,space.clone());
    assert!(lib.history_append(scope,u(3),&command).is_err());
    assert!(lib.publish_txt_catalog(scope,&space,u(1),u(2)).is_err());
    assert!(lib.backup(dir.path().join("invalid")).is_err());
    assert_eq!(lib.mixed_records(scope).unwrap().len(),2);
    assert_eq!(lib.read_text(&book.edition_id).unwrap(),"Hello, world!");
}
#[test]
fn ordinary_coincident_create_pair_is_not_mistaken_for_publication(){
    let dir=tempdir().unwrap();let (mut lib,scope,book,space)=fixture(dir.path());
    let db=Connection::open(dir.path().join("live/library.db")).unwrap();
    let work:String=db.query_row("SELECT work_id FROM edition WHERE id=?1",[&book.edition_id],|r|r.get(0)).unwrap();drop(db);
    let entity=EntityId{kind:EntityKind::Work,id:Uuid::parse_str(&work).unwrap()};
    let a=lib.catalog_append(scope,u(1),&LocalCatalogCommand::Create{entity,parent:None,
        fields:BTreeMap::from([(Field::Title,Value::Text(book.title))])}).unwrap();
    lib.catalog_append(scope,u(2),&LocalCatalogCommand::Create{
        entity:EntityId{kind:EntityKind::Edition,id:space.edition},
        parent:Some(ParentContext{work:entity,generation:a.fact.id}),fields:BTreeMap::new()}).unwrap();
    assert!(lib.txt_catalog_link(scope,space.edition).unwrap().is_none());
    assert!(lib.read_catalog_txt(scope,space.edition).is_err());
    let command=start(&lib,space);
    assert_eq!(lib.history_append(scope,u(3),&command).unwrap().id.seq,3);
    lib.backup(dir.path().join("snap")).unwrap();
}
#[test]
fn missing_archived_publication_link_is_detected_without_rewriting_source(){
    let dir=tempdir().unwrap();let (mut lib,scope,_,space)=fixture(dir.path());publish(&mut lib,scope,&space);
    let records=lib.mixed_records(scope).unwrap();let snap=dir.path().join("snap");lib.backup(&snap).unwrap();drop(lib);
    let target=dir.path().join("restored");Library::restore_backup(&snap,&target).unwrap();let copy=Library::open(&target).unwrap();
    let db=Connection::open(target.join("library.db")).unwrap();
    db.execute("DELETE FROM txt_catalog_link WHERE library=?1 AND epoch=?2",params![scope.library.as_bytes().as_slice(),scope.epoch.as_bytes().as_slice()]).unwrap();drop(db);
    assert!(copy.txt_catalog_link(scope,space.edition).is_err());
    assert_eq!(copy.mixed_records(scope).unwrap(),records);
    assert!(copy.backup(dir.path().join("invalid")).is_err());
}
