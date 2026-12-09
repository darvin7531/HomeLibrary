use homelibrary_core::history::*;
use std::collections::BTreeMap;
use uuid::Uuid;

fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn key(n:u128,s:u64)->OpId{OpId{origin:u(n),seq:s}}
fn scope()->Scope{Scope{library:u(1),epoch:u(2)}}
fn op(id:OpId,event:Event)->Operation{Operation{scope:scope(),id,schema:OP_SCHEMA,delivery:BTreeMap::new(),event}}
fn run(id:OpId,kind:RunKind)->Operation{
    op(id,Event::RunStarted{profile:u(3),run:u(id.origin.as_u128()+100),kind,
        space:TextSpace{edition:u(4),resource_hash:[7;32],byte_len:100}})
}
fn pos(id:OpId,r:OpId,s:u128,offset:u64,kind:PositionKind,prev:Option<OpId>)->Operation{
    op(id,Event::PositionRecorded{run_start:r,session:u(s),byte_offset:offset,kind,supersedes:prev})
}
fn span(start:u64,end:u64)->Interval{Interval{start,end}}
fn read(id:OpId,r:OpId,s:u128,interval:Interval,prev:Option<OpId>)->Operation{
    op(id,Event::TraversalRecorded{run_start:r,session:u(s),interval,supersedes:prev})
}
fn view(ops:Vec<Operation>,r:OpId)->HistoryView{project_history(scope(),ops,r).unwrap()}
fn automatic(id:OpId,byte_offset:u64,reason:ResumeReason)->Recommendation{Recommendation::Auto{candidate:id,byte_offset,reason}}
fn ambiguous(ids:Vec<OpId>)->Recommendation{Recommendation::Ambiguous{candidates:ids}}

#[test]
fn pc_to_phone_continuation_is_supported_by_overlapping_lineage(){
    let r=key(10,1);let pc=key(10,2);let p1=key(20,1);let p2=key(20,2);
    let ops=vec![run(r,RunKind::Initial),read(pc,r,30,span(0,50),None),
        read(p1,r,40,span(40,70),None),read(p2,r,40,span(70,90),Some(p1))];
    let expected=view(ops.clone(),r);
    assert_eq!(expected.recommendation,automatic(p2,90,ResumeReason::ContinuousContinuation));
    assert_eq!(expected.coverage,vec![span(0,90)]);
    assert_eq!(expected.coverage_events,vec![pc,p1,p2]);
    assert_eq!(expected.candidates.len(),2);
    assert_eq!(expected.candidates[1].continuous_from,Some(40));
    let mut reverse=ops.clone();reverse.reverse();reverse.push(ops[2].clone());
    assert_eq!(view(reverse,r),expected);
    assert_eq!(replay(scope(),ops).unwrap().accepted.len(),4);
}

#[test]
fn coverage_gap_is_not_filled_and_prevents_automatic_continuation(){
    let r=key(10,1);let pc=key(10,2);let p1=key(20,1);let p2=key(20,2);
    let ops=vec![run(r,RunKind::Initial),read(pc,r,30,span(0,50),None),
        read(p1,r,40,span(50,60),None),read(p2,r,40,span(80,90),Some(p1))];
    let h=view(ops,r);
    assert_eq!(h.coverage,vec![span(0,60),span(80,90)]);
    assert_eq!(h.candidates[1].continuous_from,Some(80));
    assert_eq!(h.recommendation,ambiguous(vec![pc,p2]));
}

#[test]
fn unrelated_old_coverage_cannot_justify_a_new_jump(){
    let r=key(10,1);let pc=key(10,2);let p1=key(20,1);let p2=key(20,2);
    let ops=vec![run(r,RunKind::Initial),read(pc,r,30,span(0,50),None),
        read(p1,r,40,span(40,90),None),pos(p2,r,40,95,PositionKind::Active,Some(p1))];
    let h=view(ops,r);
    assert_eq!(h.coverage,vec![span(0,90)]);
    assert_eq!(h.candidates[1].continuous_from,None);
    assert_eq!(h.recommendation,ambiguous(vec![pc,p2]));
}

#[test]
fn opening_far_ahead_is_not_active_progress(){
    let r=key(10,1);let pc=key(10,2);let phone=key(20,1);
    let mut ops=vec![run(r,RunKind::Initial),pos(phone,r,40,100,PositionKind::Opened,None)];
    assert_eq!(view(ops.clone(),r).recommendation,automatic(phone,100,ResumeReason::SingleOpened));
    ops.push(read(pc,r,30,span(0,50),None));
    let h=view(ops,r);
    assert_eq!(h.coverage,vec![span(0,50)]);
    assert_eq!(h.recommendation,automatic(pc,50,ResumeReason::SingleActive));
    assert_eq!(h.candidates.len(),2);
}

#[test]
fn rewind_supersedes_own_position_but_preserves_history_and_remote_conflict(){
    let r=key(10,1);let pc=key(10,2);let rewind=key(10,3);let phone=key(20,1);
    let mut ops=vec![run(r,RunKind::Initial),read(pc,r,30,span(0,50),None),
        pos(rewind,r,30,30,PositionKind::Active,Some(pc))];
    let h=view(ops.clone(),r);
    assert_eq!(h.coverage,vec![span(0,50)]);
    assert!(h.candidates[0].conflicting_lineage);
    assert_eq!(h.recommendation,automatic(rewind,30,ResumeReason::SingleActive));
    ops.push(read(phone,r,40,span(20,90),None));
    assert_eq!(view(ops,r).recommendation,ambiguous(vec![rewind,phone]));
}

#[test]
fn parallel_branches_in_one_session_require_review(){
    let r=key(10,1);let first=key(10,2);let a=key(10,3);let b=key(10,4);
    let ops=vec![run(r,RunKind::Initial),read(first,r,30,span(0,20),None),
        read(a,r,30,span(20,50),Some(first)),read(b,r,30,span(20,90),Some(first))];
    assert_eq!(view(ops,r).recommendation,ambiguous(vec![a,b]));
}

#[test]
fn distinct_runs_and_rereads_keep_separate_coverage(){
    let r=key(10,1);let p=key(10,2);let reread=key(20,1);let q=key(20,2);
    let ops=vec![run(r,RunKind::Initial),read(p,r,30,span(0,80),None),
        run(reread,RunKind::Reread),read(q,reread,40,span(0,20),None)];
    assert_eq!(view(ops.clone(),r).coverage,vec![span(0,80)]);
    assert_eq!(view(ops,reread).recommendation,automatic(q,20,ResumeReason::SingleActive));
}

#[test]
fn malformed_or_unresolved_evidence_never_supports_automatic_resume(){
    let r=key(10,1);let p=key(10,2);let bad=key(20,1);
    let base=vec![run(r,RunKind::Initial),read(p,r,30,span(0,50),None)];
    for interval in [span(90,90),span(90,80),span(90,101)]{
        let mut ops=base.clone();ops.push(read(bad,r,40,interval,None));
        let state=replay(scope(),ops.clone()).unwrap();
        assert_eq!(state.rejected[&bad],Rejection::InvalidCoverage);
        assert_eq!(view(ops,r).recommendation,Recommendation::Incomplete);
    }
    let mut ops=base;ops.push(read(key(20,2),r,40,span(50,90),None));
    assert_eq!(view(ops,r).recommendation,Recommendation::Incomplete);
    assert_eq!(view(vec![run(r,RunKind::Initial)],r).recommendation,Recommendation::NoPosition);
    assert!(matches!(project_history(scope(),[],r),Err(HistoryError::UnknownRun(_))));
}

#[test]
fn aggregate_union_is_order_independent_and_preserves_gaps(){
    let r=key(10,1);
    let mut ops=vec![run(r,RunKind::Initial)];
    for (i,s) in [span(10,20),span(0,10),span(15,30),span(40,60),span(55,70)].into_iter().enumerate(){
        ops.push(read(key(20+i as u128,1),r,40+i as u128,s,None));
    }
    let expected=view(ops.clone(),r);
    assert_eq!(expected.coverage,vec![span(0,30),span(40,70)]);
    for n in 0..ops.len(){
        let mut rotated=ops.clone();rotated.rotate_left(n);rotated.push(ops[n].clone());
        assert_eq!(view(rotated,r),expected);
    }
}

#[test]
fn transport_observation_does_not_replace_other_active_heads(){
    let r=key(10,1);let pc=key(10,2);let p=key(20,1);
    let mut remote=pos(p,r,40,90,PositionKind::Active,None);
    remote.delivery.insert(pc.origin,pc.seq);
    let h=view(vec![run(r,RunKind::Initial),read(pc,r,30,span(0,50),None),remote],r);
    assert_eq!(h.recommendation,ambiguous(vec![pc,p]));
}
