use homelibrary_core::history::*;
use std::collections::{BTreeMap,BTreeSet};
use uuid::Uuid;
fn u(n:u128)->Uuid{Uuid::from_u128(n)}
fn key(n:u128,s:u64)->OpId{OpId{origin:u(n),seq:s}}
fn scope()->Scope{Scope{library:u(1),epoch:u(2)}}
fn op(id:OpId,event:Event)->Operation{Operation{scope:scope(),id,schema:OP_SCHEMA,delivery:BTreeMap::new(),event}}
fn run(id:OpId,profile:u128,kind:RunKind,hash:u8,len:u64)->Operation{
    op(id,Event::RunStarted{profile:u(profile),run:u(id.origin.as_u128()+100),kind,
        space:TextSpace{edition:u(id.origin.as_u128()+200),resource_hash:[hash;32],byte_len:len}})
}
fn pos(id:OpId,r:OpId,s:u128,offset:u64,prev:Option<OpId>)->Operation{
    op(id,Event::PositionRecorded{run_start:r,session:u(s),byte_offset:offset,kind:PositionKind::Active,supersedes:prev})
}
fn view(ops:&[Operation],r:OpId)->HistoryView{project_history(scope(),ops.to_vec(),r).unwrap()}
fn fixture()->(OpId,OpId,OpId,Vec<Operation>){
    let r=key(10,1);let a=key(10,2);let b=key(20,1);
    (r,a,b,vec![run(r,3,RunKind::Initial,7,100),pos(a,r,30,50,None),pos(b,r,40,90,None)])
}
fn choice(id:OpId,ops:&[Operation],r:OpId,selected:OpId)->Operation{
    op(id,prepare_choice(scope(),ops.to_vec(),&view(ops,r).choice_context,selected).unwrap())
}
fn explicit(id:OpId,offset:u64)->Recommendation{
    Recommendation::Auto{candidate:id,byte_offset:offset,reason:ResumeReason::ExplicitChoice}
}

#[test]
fn explicit_lower_position_preserves_all_candidates_and_history(){
    let (r,a,b,mut ops)=fixture();
    let c=choice(key(30,1),&ops,r,a);
    ops.push(c.clone());
    let h=view(&ops,r);
    assert_eq!(h.recommendation,explicit(a,50));
    assert_eq!(h.candidates.len(),2);
    assert_eq!(h.choice_context.candidates,BTreeSet::from([a,b]));
    assert_eq!(h.choice_context.choices,BTreeSet::from([c.id]));
    assert_eq!(replay(scope(),ops.clone()).unwrap().accepted.len(),4);
    ops.reverse();ops.push(c);
    assert_eq!(view(&ops,r),h);
}

#[test]
fn stale_local_dialog_rejected_when_candidate_changes(){
    let (r,a,b,mut ops)=fixture();
    let old=view(&ops,r).choice_context;
    let c=op(key(30,1),prepare_choice(scope(),ops.clone(),&old,a).unwrap());
    ops.push(pos(key(20,2),r,40,95,Some(b)));
    assert_eq!(prepare_choice(scope(),ops.clone(),&old,a),Err(ChoiceError::Stale));
    // Already published historical choice is valid, but no longer applies.
    ops.push(c.clone());
    let state=replay(scope(),ops.clone()).unwrap();
    assert!(state.accepted.contains_key(&c.id));
    assert!(view(&ops,r).choice_context.choices.is_empty());
    assert!(matches!(view(&ops,r).recommendation,Recommendation::Ambiguous{..}));
}

#[test]
fn concurrent_choices_conflict_then_explicitly_resolve(){
    let (r,a,b,mut ops)=fixture();
    let x=choice(key(30,1),&ops,r,a);
    let y=choice(key(40,1),&ops,r,b);
    let context=view(&ops,r).choice_context;
    ops.push(x.clone());
    assert_eq!(prepare_choice(scope(),ops.clone(),&context,b),Err(ChoiceError::Stale));
    ops.push(y.clone());
    let h=view(&ops,r);
    assert_eq!(h.choice_context.choices,BTreeSet::from([x.id,y.id]));
    assert_eq!(h.recommendation,Recommendation::Ambiguous{candidates:vec![a,b]});
    let z=choice(key(50,1),&ops,r,b);
    ops.push(z.clone());
    let h=view(&ops,r);
    assert_eq!(h.recommendation,explicit(b,90));
    assert_eq!(h.choice_context.choices,BTreeSet::from([z.id]));
    ops.reverse();ops.push(y);
    assert_eq!(view(&ops,r),h);
}

#[test]
fn late_concurrent_choice_reopens_conflict_without_last_write_wins(){
    let (r,a,b,mut ops)=fixture();
    let late=choice(key(40,1),&ops,r,a);
    ops.push(choice(key(30,1),&ops,r,b));
    ops.push(choice(key(30,2),&ops,r,b));
    assert_eq!(view(&ops,r).recommendation,explicit(b,90));
    ops.push(late);
    assert!(matches!(view(&ops,r).recommendation,Recommendation::Ambiguous{..}));
}

#[test]
fn matching_concurrent_choices_agree_without_erasing_either(){
    let (r,a,_,mut ops)=fixture();
    let x=choice(key(30,1),&ops,r,a);let y=choice(key(40,1),&ops,r,a);
    ops.extend([x.clone(),y.clone()]);
    assert_eq!(view(&ops,r).recommendation,explicit(a,50));
    assert_eq!(view(&ops,r).choice_context.choices,BTreeSet::from([x.id,y.id]));
}

#[test]
fn missing_choice_references_do_not_advance_frontier(){
    let (r,a,b,mut ops)=fixture();
    let c=choice(key(30,1),&ops,r,a);
    ops.retain(|p|p.id!=b);
    ops.push(c.clone());
    let state=replay(scope(),ops.clone()).unwrap();
    assert!(state.pending[&c.id].contains(&b));
    assert!(!state.frontier.contains_key(&c.id.origin));
    let h=view(&ops,r);
    assert_eq!(h.recommendation,Recommendation::Incomplete);
    assert_eq!(prepare_choice(scope(),ops,&h.choice_context,a),Err(ChoiceError::Incomplete));
}

#[test]
fn foreign_run_candidate_and_incorrect_choice_lineage_are_rejected(){
    let (r,a,b,mut ops)=fixture();
    let other=key(60,1);let p=key(60,2);
    ops.extend([run(other,3,RunKind::Initial,7,100),pos(p,other,70,20,None)]);
    let id=key(30,1);
    let bad=op(id,Event::ResumeChosen{run_start:r,policy:RESUME_POLICY,candidates:BTreeSet::from([a,p]),
        selected:a,supersedes_choices:BTreeSet::new()});
    let mut bad_ops=ops.clone();bad_ops.push(bad);
    assert_eq!(replay(scope(),bad_ops).unwrap().rejected[&id],Rejection::InvalidChoice);
    let x=choice(id,&ops,r,a);ops.push(x);
    let id2=key(40,1);
    ops.push(op(id2,Event::ResumeChosen{run_start:r,policy:RESUME_POLICY,candidates:BTreeSet::from([b]),
        selected:b,supersedes_choices:BTreeSet::from([id])}));
    assert_eq!(replay(scope(),ops).unwrap().rejected[&id2],Rejection::InvalidChoice);
}

#[test]
fn invalid_local_candidate_and_context_scope_fail_closed(){
    let (r,_,_,ops)=fixture();
    let mut context=view(&ops,r).choice_context;
    assert_eq!(prepare_choice(scope(),ops.clone(),&context,key(90,1)),Err(ChoiceError::UnknownCandidate));
    context.scope.epoch=u(99);
    assert_eq!(prepare_choice(scope(),ops,&context,key(10,2)),Err(ChoiceError::Stale));
}

#[test]
fn oversized_or_malformed_choice_envelope_is_rejected(){
    let (r,a,b,ops)=fixture();
    for (policy,candidates,selected) in [
        (RESUME_POLICY+1,BTreeSet::from([a,b]),a),
        (RESUME_POLICY,BTreeSet::from([b]),a),
        (RESUME_POLICY,(0..=MAX_CHOICE_REFERENCES).map(|i|key(100+i as u128,1)).collect(),key(100,1)),
    ]{
        let mut input=ops.clone();input.push(op(key(30,1),Event::ResumeChosen{run_start:r,policy,candidates,selected,supersedes_choices:BTreeSet::new()}));
        assert!(matches!(replay(scope(),input),Err(ReplayError::Invalid{..})));
    }
}

#[test]
fn independently_imported_exact_txt_coordinates_are_compatible_not_merged(){
    let r=key(10,1);let other=key(20,1);let a=key(10,2);let b=key(20,2);
    let ops=vec![run(r,3,RunKind::Initial,7,100),run(other,3,RunKind::Initial,7,100),
        pos(a,r,30,50,None),pos(b,other,40,90,None)];
    assert_eq!(compare_runs(scope(),ops.clone(),r,other).unwrap(),RunRelation::CompatibleInitial);
    assert_eq!(compare_runs(scope(),ops.clone(),r,r).unwrap(),RunRelation::SameRun);
    assert_eq!(view(&ops,r).choice_context.candidates,BTreeSet::from([a]));
    assert_eq!(view(&ops,other).choice_context.candidates,BTreeSet::from([b]));
}

#[test]
fn different_hash_length_profile_or_reread_prevents_initial_alias(){
    let r=key(10,1);let other=key(20,1);
    for (profile,kind,hash,len,expected) in [
        (4,RunKind::Initial,7,100,RunRelation::Incompatible),
        (3,RunKind::Initial,8,100,RunRelation::Incompatible),
        (3,RunKind::Initial,7,101,RunRelation::Incompatible),
        (3,RunKind::Reread,7,100,RunRelation::SeparatePass),
    ]{
        let ops=vec![run(r,3,RunKind::Initial,7,100),run(other,profile,kind,hash,len)];
        assert_eq!(compare_runs(scope(),ops,r,other).unwrap(),expected);
    }
}
