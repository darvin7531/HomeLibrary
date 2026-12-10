//! Cross-build compatibility fixture: seed with the explicit v13 compatibility build,
//! upgrade with the default v14 build. CI also runs the actual historical
//! v13 CLI against the original and upgraded roots/snapshots.
use homelibrary_core::{Library,DiskPolicy,history::*,mixed_journal::CatalogSharedChoice};
use rusqlite::{Connection,OpenFlags};
use sha2::{Digest,Sha256};
use std::{fs,path::Path};
use uuid::Uuid;
type Result<T=()>=std::result::Result<T,Box<dyn std::error::Error>>;
const TEXT:&str="Hello, мир!";
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn db(root:&Path)->Result<Connection>{Ok(Connection::open_with_flags(root.join("library.db"),OpenFlags::SQLITE_OPEN_READ_ONLY)?)}
fn version(root:&Path)->Result<i64>{Ok(db(root)?.pragma_query_value(None,"user_version",|r|r.get(0))?)}
fn records(root:&Path)->Result<Vec<Vec<u8>>>{
    let conn=db(root)?;
    let mut stmt=conn.prepare("SELECT record FROM history_operation ORDER BY origin,seq")?;
    Ok(stmt.query_map([],|r|r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?)
}
fn seed(root:&Path,source:&Path)->Result{
    if cfg!(feature="long-lived-journal"){return Err("seed requires the v13 build".into());}
    fs::write(source,TEXT)?;
    let mut lib=Library::open(root)?;
    let book=lib.import_txt(source)?;
    let scope=lib.init_history()?;
    let space=TextSpace{edition:Uuid::parse_str(&book.edition_id)?,
        resource_hash:Sha256::digest(TEXT.as_bytes()).into(),byte_len:book.bytes as u64};
    lib.publish_txt_catalog(scope,&space,u(1),u(2))?;
    let anchor=lib.start_catalog_run(scope,u(3),&space,u(4),RunKind::Initial)?;
    let p=lib.history_append(scope,u(5),&LocalHistoryCommand::Record(Event::PositionRecorded{
        run_start:anchor.id,session:u(6),byte_offset:7,kind:PositionKind::Active,supersedes:None}))?;
    let view=lib.catalog_shared_reading_state(scope,space.edition,anchor.id)?;
    lib.choose_catalog_shared_resume(&CatalogSharedChoice{request:u(7),edition:space.edition,anchor:anchor.id,
        intent:view.prepare_shared_choice(&view.history.choice_context(),p.id)?})?;
    let lease=lib.claim_history_producer(&ProducerClaim{scope,edition:space.edition,run_start:anchor.id,
        session:u(6),expected_generation:0})?;
    lib.save_fenced_checkpoint(&lease,&DraftWrite{scope,edition:space.edition,run_start:anchor.id,
        session:u(6),byte_offset:9,expected_revision:0})?;
    drop(lib);
    assert_eq!(version(root)?,13);assert_eq!(records(root)?.len(),5);
    println!("CAPACITY_COMPAT seed_v13 ok");
    Ok(())
}
fn upgrade(root:&Path,backup:&Path)->Result{
    if !cfg!(feature="long-lived-journal"){return Err("upgrade requires the v14 build".into());}
    assert_eq!(version(root)?,13);
    let source=records(root)?;
    let conn=db(root)?;
    let identity:(String,String,String)=conn.query_row("SELECT library_id,profile_id,origin_id FROM identity WHERE singleton=1",[],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    drop(conn);
    // Disk-policy refusal happens before schema changes. The incomplete
    // backup marker remains isolated and cannot be mistaken for success.
    let denied=DiskPolicy{min_free_bytes:0,max_payload_bytes:Some(1)};
    assert!(Library::open_with_disk_policy(root,denied).is_err());
    assert_eq!(version(root)?,13);assert_eq!(records(root)?,source);
    let mut lib=Library::open(root)?;
    assert_eq!(version(root)?,14);
    let current=lib.identity()?;
    assert_eq!((current.library_id,current.profile_id,current.origin_id),identity);
    let scope=lib.init_history()?;
    let book=lib.list()?.pop().expect("seed book");
    let edition=Uuid::parse_str(&book.edition_id)?;
    let state=lib.mixed_replay(scope)?;
    let (anchor,p,choice)={
        let mut run=None;let mut pos=None;let mut choice=None;
        for (id,op) in state.accepted(){
            if let homelibrary_core::mixed_journal::MixedOperation::History(op)=op{
                match &op.event{
                    Event::RunStarted{..}=>run=Some(*id),
                    Event::PositionRecorded{..}=>pos=Some(*id),
                    Event::SharedResumeChosen{..}=>choice=Some(op.clone()),
                    _=>{}
                }
            }
        }
        (run.unwrap(),pos.unwrap(),choice.unwrap())
    };
    assert_eq!(lib.mixed_records(scope)?,source);
    let view=lib.catalog_shared_reading_state(scope,edition,anchor)?;
    assert_eq!(view.drafts.len(),1);assert_eq!(view.drafts[0].checkpoint.byte_offset,9);
    assert_eq!(view.history.recommendation,Recommendation::Incomplete);
    let Event::SharedResumeChosen{policy,runs,candidates,local_choices,selected,supersedes_choices}=choice.event.clone() else{unreachable!()};
    assert_eq!(selected,p);
    let intent=SharedChoiceIntent{context:SharedChoiceContext{scope,policy,runs,candidates,local_choices,
        shared_choices:supersedes_choices},selected};
    assert_eq!(lib.choose_catalog_shared_resume(&CatalogSharedChoice{request:u(7),edition,anchor,intent})?,choice);
    assert_eq!(lib.mixed_records(scope)?,source);
    let snapshots:Vec<_>=fs::read_dir(root.join(".migration-backups"))?
        .collect::<std::io::Result<Vec<_>>>()?.into_iter().map(|e|e.path())
        .filter(|p|p.join("manifest.tsv").is_file()).collect();
    assert_eq!(snapshots.len(),1);
    Library::verify_backup(&snapshots[0])?;
    assert_eq!(version(&snapshots[0])?,13);assert_eq!(records(&snapshots[0])?,source);
    lib.backup(backup)?;Library::verify_backup(backup)?;
    assert_eq!(version(backup)?,14);assert_eq!(records(backup)?,source);
    let restored=backup.with_extension("restored");
    Library::restore_backup(backup,&restored)?;
    let mut copy=Library::open(&restored)?;
    assert_eq!(version(&restored)?,14);
    assert_ne!(copy.identity()?,lib.identity()?);
    assert_eq!(copy.mixed_records(scope)?,source);
    assert!(!copy.history_scopes()?.iter().find(|s|s.scope==scope).unwrap().active);
    assert_eq!(copy.retention_inventory()?.entries[0].local.drafts,1);
    let new=copy.init_history()?;assert_ne!(new,scope);
    assert!(copy.mixed_records(new)?.is_empty());
    assert_eq!(lib.mixed_records(scope)?,source);
    println!("CAPACITY_COMPAT upgrade_v14 snapshot_restore_receipt_draft ok");
    Ok(())
}
fn main()->Result{
    let mut args=std::env::args_os().skip(1);
    let mode=args.next().expect("mode");
    let root=std::path::PathBuf::from(args.next().expect("root"));
    let other=std::path::PathBuf::from(args.next().expect("source or backup"));
    match mode.to_str(){
        Some("seed")=>seed(&root,&other),
        Some("upgrade")=>upgrade(&root,&other),
        _=>panic!("expected seed or upgrade"),
    }
}
