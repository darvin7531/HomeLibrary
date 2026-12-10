use homelibrary_core::{history::*,replication::*};
use std::collections::BTreeMap;
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn key(origin:u128,seq:u64)->OpId{OpId{origin:u(origin),seq}}
fn plan()->EpochCloseDraft{
    let old=EpochRosterDraft{scope:Scope{library:u(1),epoch:u(2)},authority:AuthorityId(u(3)),
        origins:BTreeMap::from([(DeviceId(u(10)),u(100)),(DeviceId(u(11)),u(101)),(DeviceId(u(12)),u(102))])};
    let mut next=old.clone();next.scope.epoch=u(4);next.origins.remove(&DeviceId(u(11)));
    EpochCloseDraft{old,next,through:BTreeMap::from([(u(100),1)])}
}
fn record(scope:Scope,id:OpId,event:Event)->Vec<u8>{
    encode_operation(&Operation{scope,id,schema:OP_SCHEMA,delivery:BTreeMap::new(),event}).unwrap()
}
fn run(scope:Scope,id:OpId)->Vec<u8>{
    record(scope,id,Event::RunStarted{profile:u(5),run:u(1000+id.origin.as_u128()+id.seq as u128),
        kind:RunKind::Initial,space:TextSpace{edition:u(6),resource_hash:[7;32],byte_len:100}})
}
#[test]
fn roster_and_revocation_draft_reject_identity_collisions_and_cross_library(){
    let p=plan();assert_eq!(p.validate(),Ok(1));
    let mut x=p.clone();x.old.origins.insert(DeviceId(u(13)),u(100));
    assert_eq!(x.validate(),Err(EpochReviewError::Roster));
    let mut x=p.clone();x.next.scope.library=u(9);
    assert_eq!(x.validate(),Err(EpochReviewError::Transition));
    let mut x=p.clone();x.next.scope.epoch=x.old.scope.epoch;
    assert_eq!(x.validate(),Err(EpochReviewError::Transition));
    let mut x=p.clone();x.next.authority=AuthorityId(u(99));
    assert_eq!(x.validate(),Err(EpochReviewError::Transition));
    let mut x=p.clone();x.next.origins.insert(DeviceId(u(10)),u(999));
    assert_eq!(x.validate(),Err(EpochReviewError::Transition));
    let mut x=p.clone();x.through.insert(u(999),1);
    assert_eq!(x.validate(),Err(EpochReviewError::Boundary));
    let mut x=p.clone();x.through.insert(u(100),0);
    assert_eq!(x.validate(),Err(EpochReviewError::Boundary));
    let mut x=p.clone();x.through.insert(u(100),MAX_INTEGER);
    assert_eq!(x.validate(),Err(EpochReviewError::Capacity));
}
#[test]
fn r59_closed_prefix_requires_missing_dependency_but_excludes_tail_without_rewriting(){
    let mut p=plan();let scope=p.old.scope;
    let a1=run(scope,key(100,1));let b1=run(scope,key(101,1));
    let a2=record(scope,key(100,2),Event::PositionRecorded{run_start:key(101,1),
        session:u(8),byte_offset:20,kind:PositionKind::Active,supersedes:None});
    let a3=run(scope,key(100,3));
    let retained=vec![a1.clone(),a2.clone(),a3.clone()];
    let baseline=review_closed_history(&p,std::slice::from_ref(&a1)).unwrap();
    assert_eq!(baseline.records,1);assert_eq!(baseline.frontier,p.through);
    p.through.insert(u(100),3);
    assert_eq!(review_closed_history(&p,&retained),Err(EpochReviewError::IncompleteHistory));
    p.through.insert(u(101),1);
    assert_eq!(review_closed_history(&p,&retained),Err(EpochReviewError::Inventory));
    let all=vec![a1.clone(),a2.clone(),a3.clone(),b1.clone()];
    let full=review_closed_history(&p,&all).unwrap();
    assert_eq!(full.records,4);assert_ne!(baseline.source_digest,full.source_digest);
    let shuffled=vec![b1,a3.clone(),a1.clone(),a2.clone()];
    assert_eq!(review_closed_history(&p,&shuffled).unwrap(),full);
    assert_eq!(retained,vec![a1,a2,a3]);
    // Identity separation only, not proof that cross-epoch activation works.
    assert_ne!(ScopedOperationId{scope,operation:key(100,1)},
        ScopedOperationId{scope:p.next.scope,operation:key(100,1)});
}
#[test]
fn exact_inventory_rejects_duplicate_wrong_scope_hole_and_extra_record(){
    let mut p=plan();let scope=p.old.scope;
    let a=run(scope,key(100,1));let b=run(scope,key(100,2));
    p.through.insert(u(100),2);
    assert_eq!(review_closed_history(&p,&[a.clone(),a.clone()]),Err(EpochReviewError::Inventory));
    assert_eq!(review_closed_history(&p,&[a.clone(),run(scope,key(100,3))]),Err(EpochReviewError::Inventory));
    assert_eq!(review_closed_history(&p,&[a.clone(),run(p.next.scope,key(100,2))]),Err(EpochReviewError::Record));
    assert_eq!(review_closed_history(&p,&[a.clone(),b.clone(),run(scope,key(102,1))]),Err(EpochReviewError::Inventory));
    let mut changed=b.clone();changed[0]^=1;
    assert_eq!(review_closed_history(&p,&[a.clone(),changed]),Err(EpochReviewError::Record));
    assert!(review_closed_history(&p,&[a,b]).is_ok());
}
