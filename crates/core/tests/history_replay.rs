use homelibrary_core::history::*;
use std::collections::BTreeMap;
use uuid::Uuid;

fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn scope()->Scope{Scope{library:u(1),epoch:u(2)}}
fn key(origin:u128,seq:u64)->OpId{OpId{origin:u(origin),seq}}
fn run(id:OpId,run_id:u128)->Operation{
    Operation{scope:scope(),id,schema:OP_SCHEMA,delivery:BTreeMap::new(),
        event:Event::RunStarted{profile:u(3),run:u(run_id),kind:RunKind::Initial,
            space:TextSpace{edition:u(4),resource_hash:[7;32],byte_len:100}}}
}
fn pos(id:OpId,start:OpId,session:u128,offset:u64,previous:Option<OpId>)->Operation{
    Operation{scope:scope(),id,schema:OP_SCHEMA,delivery:BTreeMap::new(),
        event:Event::PositionRecorded{run_start:start,session:u(session),byte_offset:offset,kind:PositionKind::Active,supersedes:previous}}
}
fn permutations(xs:&mut [Operation],i:usize,check:&mut impl FnMut(&[Operation])){
    if i==xs.len(){check(xs);return;}
    for j in i..xs.len(){xs.swap(i,j);permutations(xs,i+1,check);xs.swap(i,j);}
}

#[test]
fn three_origins_reorder_and_duplicate_converge(){
    let a=key(10,1);let a2=key(10,2);let b=key(20,1);let b2=key(20,2);let c=key(30,1);
    let mut last=pos(c,a,50,90,None);
    last.delivery.insert(b.origin,b2.seq);
    let mut ops=vec![run(a,100),pos(a2,a,40,50,None),pos(b,a,41,60,None),pos(b2,a,41,80,Some(b)),last];
    let expected=replay(scope(),ops.clone()).unwrap();
    assert_eq!(expected.accepted.len(),5);
    assert_eq!(expected.frontier,BTreeMap::from([(a.origin,2),(b.origin,2),(c.origin,1)]));
    assert!(expected.pending.is_empty()&&expected.rejected.is_empty());
    let mut count=0;
    permutations(&mut ops,0,&mut |order|{
        let mut delivery=order.to_vec();delivery.push(order[0].clone());
        assert_eq!(replay(scope(),delivery).unwrap(),expected);
        count+=1;
    });
    assert_eq!(count,120);
    // Incremental delivery reference: rebuild on every observed prefix.
    let mut seen=Vec::new();
    for op in ops.into_iter().rev(){seen.push(op);replay(scope(),seen.clone()).unwrap();}
    assert_eq!(replay(scope(),seen).unwrap(),expected);
}

#[test]
fn gaps_and_missing_cross_origin_dependencies_do_not_advance_frontier(){
    let a=key(10,1);let a2=key(10,2);let a3=key(10,3);let b=key(20,1);
    let mut other=run(b,101);other.delivery.insert(a.origin,3);
    let ops=vec![run(a,100),pos(a3,a,40,80,None),other.clone()];
    let state=replay(scope(),ops.clone()).unwrap();
    assert_eq!(state.frontier,BTreeMap::from([(a.origin,1)]));
    assert_eq!(state.pending[&a3].iter().copied().collect::<Vec<_>>(),vec![a2]);
    assert!(state.pending[&b].contains(&a3));
    let mut all=ops;all.push(pos(a2,a,40,40,None));
    let state=replay(scope(),all).unwrap();
    assert!(state.pending.is_empty());
    assert_eq!(state.frontier[&a.origin],3);
    assert_eq!(state.frontier[&b.origin],1);
}

#[test]
fn invalid_semantic_fact_blocks_own_successors_not_independent_stream(){
    let a=key(10,1);let bad=key(10,2);let next=key(10,3);let b=key(20,1);
    let state=replay(scope(),vec![run(a,100),pos(bad,a,40,101,None),pos(next,a,40,90,None),run(b,101)]).unwrap();
    assert_eq!(state.rejected[&bad],Rejection::OffsetOutsideSpace);
    assert!(state.pending[&next].contains(&bad));
    assert_eq!(state.frontier,BTreeMap::from([(a.origin,1),(b.origin,1)]));
}

#[test]
fn conflicting_key_is_never_silently_overwritten(){
    let a=run(key(10,1),100);let b=run(a.id,101);
    assert_eq!(replay(scope(),vec![a.clone(),b.clone()]),Err(ReplayError::Equivocation(a.id)));
    assert_eq!(replay(scope(),vec![b,a.clone()]),Err(ReplayError::Equivocation(a.id)));
    assert_eq!(replay(scope(),vec![a.clone(),a]).unwrap().accepted.len(),1);
}

#[test]
fn delivery_knowledge_is_not_position_supersession_and_rewind_is_legal(){
    let a=key(10,1);let p=key(10,2);let b=key(20,1);let rewind=key(10,3);
    let mut remote=pos(b,a,41,90,None);remote.delivery.insert(p.origin,p.seq);
    let state=replay(scope(),vec![remote.clone(),pos(rewind,a,40,10,Some(p)),pos(p,a,40,50,None),run(a,100)]).unwrap();
    assert_eq!(state.accepted[&b],remote);
    assert_eq!(state.accepted.len(),4);
    assert!(state.rejected.is_empty());
    // Knowing a remote position does not permit a session to replace it.
    let bad=key(10,4);
    let mut ops:Vec<_>=state.accepted.into_values().collect();ops.push(pos(bad,a,40,20,Some(b)));
    let state=replay(scope(),ops).unwrap();
    assert_eq!(state.rejected[&bad],Rejection::InvalidSupersession);
    assert_eq!(state.frontier[&a.origin],3);
}

#[test]
fn opened_position_cannot_supersede_active_position(){
    let a=key(10,1);let p=key(10,2);let b=key(10,3);
    let mut opened=pos(b,a,40,100,Some(p));
    if let Event::PositionRecorded{kind,..}=&mut opened.event{*kind=PositionKind::Opened;}
    let state=replay(scope(),vec![run(a,100),pos(p,a,40,50,None),opened]).unwrap();
    assert_eq!(state.rejected[&b],Rejection::InvalidSupersession);
    assert_eq!(state.frontier[&a.origin],2);
}

#[test]
fn reference_to_wrong_fact_is_rejected_and_cycle_stays_pending(){
    let a=key(10,1);let p=key(10,2);let b=key(20,1);let c=key(30,1);let d=key(40,1);
    let mut c_op=run(c,102);c_op.delivery.insert(d.origin,1);
    let mut d_op=run(d,103);d_op.delivery.insert(c.origin,1);
    let state=replay(scope(),vec![run(a,100),pos(p,a,40,50,None),pos(b,p,41,10,None),c_op,d_op]).unwrap();
    assert_eq!(state.rejected[&b],Rejection::NotRunStart);
    assert!(state.pending[&c].contains(&d)&&state.pending[&d].contains(&c));
    assert_eq!(state.frontier,BTreeMap::from([(a.origin,2)]));
}

#[test]
fn scope_schema_integer_and_replay_limits_fail_closed(){
    let a=run(key(10,1),100);
    let mut foreign=a.clone();foreign.scope.epoch=u(99);
    assert!(matches!(replay(scope(),[foreign]),Err(ReplayError::ForeignScope(_))));
    let mut unsupported=a.clone();unsupported.schema=2;
    assert!(matches!(replay(scope(),[unsupported]),Err(ReplayError::Unsupported{..})));
    for seq in [0,MAX_INTEGER+1]{
        assert!(matches!(replay(scope(),[run(key(10,seq),100)]),Err(ReplayError::Invalid{..})));
    }
    let mut future=a.clone();future.delivery.insert(a.id.origin,2);
    assert!(matches!(replay(scope(),[future]),Err(ReplayError::Invalid{..})));
    let mut many=a.clone();for n in 100..100+MAX_DELIVERY_ORIGINS{many.delivery.insert(u(n as u128),1);}
    many.delivery.insert(u(999),1);
    assert!(matches!(replay(scope(),[many]),Err(ReplayError::Invalid{..})));
    assert_eq!(replay(scope(),std::iter::repeat_n(a.clone(),MAX_REPLAY_INPUT+1)),Err(ReplayError::Capacity));
    let too_many=(1..=MAX_REPLAY_OPERATIONS+1).map(|i|run(key(i as u128+100,1),i as u128+1000));
    assert_eq!(replay(scope(),too_many),Err(ReplayError::Capacity));
}
