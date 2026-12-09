use homelibrary_core::{Library, history::*};
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet},fs};
use tempfile::tempdir;
use uuid::Uuid;

fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn key(n:u128,s:u64)->OpId{OpId{origin:u(n),seq:s}}
fn scope()->Scope{Scope{library:u(1),epoch:u(2)}}
fn op(id:OpId,event:Event)->Operation{Operation{scope:scope(),id,schema:OP_SCHEMA,delivery:BTreeMap::new(),event}}
fn run(id:OpId,profile:u128,kind:RunKind,edition:Uuid,bytes:&[u8])->Operation{
    op(id,Event::RunStarted{profile:u(profile),run:u(id.origin.as_u128()+100),kind,
        space:TextSpace{edition,resource_hash:Sha256::digest(bytes).into(),byte_len:bytes.len() as u64}})
}
fn span(start:u64,end:u64)->Interval{Interval{start,end}}
fn read(id:OpId,r:OpId,s:u128,start:u64,end:u64,prev:Option<OpId>)->Operation{
    op(id,Event::TraversalRecorded{run_start:r,session:u(s),interval:span(start,end),supersedes:prev})
}
fn pos(id:OpId,r:OpId,s:u128,offset:u64,prev:Option<OpId>)->Operation{
    op(id,Event::PositionRecorded{run_start:r,session:u(s),byte_offset:offset,kind:PositionKind::Active,supersedes:prev})
}
fn auto(id:OpId,offset:u64,reason:ResumeReason)->Recommendation{Recommendation::Auto{candidate:id,byte_offset:offset,reason}}
fn fixture(bytes:&[u8])->(OpId,OpId,Vec<Operation>){
    let a=key(10,1);let b=key(20,1);
    (a,b,vec![run(a,3,RunKind::Initial,u(4),bytes),run(b,3,RunKind::Initial,u(5),bytes)])
}

#[test]
fn actual_independent_imports_share_initial_history_without_rewriting_ids(){
    let dir=tempdir().unwrap();
    let source=dir.path().join("book.txt");
    let bytes=b"0123456789".repeat(10);
    fs::write(&source,&bytes).unwrap();
    let mut pc=Library::open(dir.path().join("pc")).unwrap();
    let mut phone=Library::open(dir.path().join("phone")).unwrap();
    let first=pc.import_txt(&source).unwrap();
    let second=phone.import_txt(&source).unwrap();
    assert_ne!(first.edition_id,second.edition_id);
    assert_eq!(first.hash,second.hash);
    let pc_text=pc.read_text(&first.edition_id).unwrap();
    let phone_text=phone.read_text(&second.edition_id).unwrap();
    let a=key(10,1);let b=key(20,1);let p=key(10,2);let q=key(20,2);
    // Simulated common E1 scope/profile: E0 roots remain independent.
    let ops=vec![run(a,3,RunKind::Initial,Uuid::parse_str(&first.edition_id).unwrap(),pc_text.as_bytes()),
        run(b,3,RunKind::Initial,Uuid::parse_str(&second.edition_id).unwrap(),phone_text.as_bytes()),
        read(p,a,30,0,50,None),read(q,b,40,40,90,None)];
    let h=project_verified_initial(scope(),ops.clone(),a,pc_text.as_bytes()).unwrap();
    assert_eq!(h.runs,BTreeSet::from([a,b]));
    assert_eq!(h.coverage,vec![span(0,90)]);
    assert_eq!(h.coverage_events,vec![p,q]);
    assert_eq!(h.candidate_runs,BTreeMap::from([(p,a),(q,b)]));
    assert_eq!(h.recommendation,auto(q,90,ResumeReason::ContinuousContinuation));
    let mut reversed=ops.clone();reversed.reverse();reversed.push(ops[2].clone());
    assert_eq!(project_verified_initial(scope(),reversed,b,phone_text.as_bytes()).unwrap(),h);
    assert_eq!(pc.list().unwrap(),vec![first]);
    assert_eq!(phone.list().unwrap(),vec![second]);
}

#[test]
fn reread_other_profile_and_different_bytes_are_excluded(){
    let text=b"abcdefghij";
    let (a,b,mut ops)=fixture(text);
    let r=key(30,1);let p=key(40,1);let d=key(50,1);
    ops.extend([run(r,3,RunKind::Reread,u(6),text),
        run(p,4,RunKind::Initial,u(7),text),
        run(d,3,RunKind::Initial,u(8),b"abcdefghik"),
        read(key(30,2),r,60,0,10,None),
        read(key(40,2),p,61,0,10,None),
        read(key(50,2),d,62,0,10,None),
        read(key(10,2),a,63,0,4,None)]);
    let h=project_verified_initial(scope(),ops.clone(),a,text).unwrap();
    assert_eq!(h.runs,BTreeSet::from([a,b]));
    assert_eq!(h.coverage,vec![span(0,4)]);
    assert_eq!(h.candidates.len(),1);
    assert_eq!(project_verified_initial(scope(),ops,r,text),Err(SharedHistoryError::NotInitial));
}

#[test]
fn missing_coverage_does_not_make_farther_run_win(){
    let text=b"abcdefghij";
    let (a,b,mut ops)=fixture(text);
    let p=key(10,2);let q=key(20,2);
    ops.extend([read(p,a,30,0,4,None),read(q,b,40,6,9,None)]);
    let h=project_verified_initial(scope(),ops,a,text).unwrap();
    assert_eq!(h.coverage,vec![span(0,4),span(6,9)]);
    assert_eq!(h.recommendation,Recommendation::Ambiguous{candidates:vec![p,q]});
}

#[test]
fn mismatch_invalid_utf8_and_invalid_historical_boundary_fail_closed(){
    let text="aмир".as_bytes();
    let (a,_,mut ops)=fixture(text);
    assert_eq!(project_verified_initial(scope(),ops.clone(),a,b"1234567"),Err(SharedHistoryError::CoordinateMismatch));
    assert_eq!(project_verified_initial(scope(),ops.clone(),a,&[0xff]),Err(SharedHistoryError::InvalidText));
    assert_eq!(project_verified_initial(scope(),ops.clone(),a,b""),Err(SharedHistoryError::InvalidText));
    let p=key(10,2);let q=key(10,3);
    ops.extend([pos(p,a,30,2,None),pos(q,a,30,3,Some(p))]);
    assert_eq!(project_verified_initial(scope(),ops,a,text),Err(SharedHistoryError::InvalidBoundary(p)));
}

#[test]
fn traversal_start_must_be_utf8_boundary(){
    let text="aмир".as_bytes();
    let (a,_,mut ops)=fixture(text);
    let p=key(10,2);
    ops.push(read(p,a,30,2,7,None));
    assert_eq!(project_verified_initial(scope(),ops,a,text),Err(SharedHistoryError::InvalidBoundary(p)));
}

#[test]
fn exact_run_choices_are_not_silently_overridden_by_shared_auto(){
    let text=b"abcdefghij";
    let (a,b,mut ops)=fixture(text);
    let p=key(10,2);let q=key(20,2);let c=key(30,1);
    ops.extend([read(p,a,30,0,4,None),read(q,b,40,3,9,None)]);
    let h=project_history(scope(),ops.clone(),a).unwrap();
    ops.push(op(c,prepare_choice(scope(),ops.clone(),&h.choice_context,p).unwrap()));
    let shared=project_verified_initial(scope(),ops.clone(),a,text).unwrap();
    assert_eq!(shared.local_choices,BTreeSet::from([c]));
    assert_eq!(shared.recommendation,Recommendation::Ambiguous{candidates:vec![p,q]});
    ops.retain(|op|op.id.origin!=b.origin);
    let h=project_verified_initial(scope(),ops,a,text).unwrap();
    assert_eq!(h.recommendation,auto(p,4,ResumeReason::ExplicitChoice));
}

#[test]
fn unresolved_input_blocks_shared_recommendation(){
    let text=b"abcdefghij";
    let (a,b,mut ops)=fixture(text);
    ops.extend([read(key(10,2),a,30,0,4,None),read(key(20,3),b,40,3,9,None)]);
    assert_eq!(project_verified_initial(scope(),ops,a,text).unwrap().recommendation,Recommendation::Incomplete);
}

#[test]
fn class_size_cap_is_explicit_not_a_truncated_merge(){
    let text=b"book";
    let ops=(0..=MAX_SHARED_RUNS).map(|i|run(key(100+i as u128,1),3,RunKind::Initial,u(500+i as u128),text));
    assert_eq!(project_verified_initial(scope(),ops,key(100,1),text),Err(SharedHistoryError::Capacity));
}
