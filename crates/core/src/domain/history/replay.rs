use super::model::*;
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

/// Envelope faults stop this offline replay rather than dropping evidence.
/// Semantic rejection is separate; unrelated eligible streams can proceed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ReplayError {
    #[error("invalid replay scope")]
    InvalidScope,
    #[error("foreign operation scope: {0:?}")]
    ForeignScope(OpId),
    #[error("unsupported operation schema {version} at {id:?}")]
    Unsupported { id: OpId, version: u16 },
    #[error("invalid envelope {id:?}: {reason}")]
    Invalid { id: OpId, reason: &'static str },
    #[error("conflicting immutable operation: {0:?}")]
    Equivocation(OpId),
    #[error("offline replay capacity exceeded")]
    Capacity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rejection {
    NotRunStart,
    OffsetOutsideSpace,
    InvalidSupersession,
    InvalidCoverage,
    InvalidChoice,
}

/// In-memory reference result, not a durable ACK or a production journal.
/// Pending includes missing, rejected and cyclic dependencies; no gap skips.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replay {
    pub accepted: BTreeMap<OpId, Operation>,
    pub frontier: BTreeMap<uuid::Uuid, u64>,
    pub rejected: BTreeMap<OpId, Rejection>,
    pub pending: BTreeMap<OpId, BTreeSet<OpId>>,
}

fn valid_key(id:OpId)->bool {
    !id.origin.is_nil() && (1..=MAX_INTEGER).contains(&id.seq)
}

pub(crate) fn validate(scope:Scope,op:&Operation)->Result<(),ReplayError>{
    if scope.library.is_nil()||scope.epoch.is_nil(){return Err(ReplayError::InvalidScope);}
    let id=op.id;
    let invalid=|reason|ReplayError::Invalid{id,reason};
    if op.scope!=scope{return Err(ReplayError::ForeignScope(id));}
    if op.schema!=OP_SCHEMA{return Err(ReplayError::Unsupported{id,version:op.schema});}
    if !valid_key(id){return Err(invalid("invalid operation key"));}
    if op.delivery.len()>MAX_DELIVERY_ORIGINS{return Err(invalid("too many delivery origins"));}
    if let Event::ResumeChosen{policy,candidates,selected,supersedes_choices,..}=&op.event
        && (*policy!=RESUME_POLICY||candidates.is_empty()||candidates.len()>MAX_CHOICE_REFERENCES
            ||supersedes_choices.len()>MAX_CHOICE_REFERENCES||!candidates.contains(selected)){
        return Err(invalid("invalid choice context"));
    }
    if !super::shared_choice::valid_envelope(&op.event){return Err(invalid("invalid shared choice context"));}
    if op.required().any(|dep|!valid_key(dep)||(dep.origin==id.origin&&dep.seq>=id.seq)){
        return Err(invalid("invalid dependency or own future reference"));
    }
    match &op.event {
        Event::RunStarted{profile,run,space,..}=>{
            if profile.is_nil()||run.is_nil()||space.edition.is_nil()||
                !(1..=MAX_INTEGER).contains(&space.byte_len){
                return Err(invalid("invalid run coordinate declaration"));
            }
        }
        Event::PositionRecorded{session,byte_offset,..}=>{
            if session.is_nil()||*byte_offset>MAX_INTEGER{return Err(invalid("invalid position declaration"));}
        }
        Event::TraversalRecorded{session,interval,..}=>{
            if session.is_nil()||interval.start>MAX_INTEGER||interval.end>MAX_INTEGER{
                return Err(invalid("invalid traversal declaration"));
            }
        }
        Event::ResumeChosen{..}|Event::SharedResumeChosen{..}=>{}
    }
    Ok(())
}

pub(crate) fn semantics(op:&Operation,accepted:&BTreeMap<OpId,Operation>)->Result<(),Rejection>{
    if let Event::ResumeChosen{run_start,policy,candidates,supersedes_choices,..}=&op.event {
        if !matches!(accepted[run_start].event,Event::RunStarted{..}) {
            return Err(Rejection::NotRunStart);
        }
        // Historical facts only. Stale choices are accepted as history but
        // may not apply to the current head set. No arrival-order rejection.
        for id in candidates {
            if !accepted[id].event.position().is_some_and(|p|p.run_start==*run_start){
                return Err(Rejection::InvalidChoice);
            }
        }
        for id in supersedes_choices {
            match &accepted[id].event {
                Event::ResumeChosen{run_start:r,policy:v,candidates:c,..}
                    if r==run_start&&v==policy&&c==candidates=>{},
                _=>return Err(Rejection::InvalidChoice),
            }
        }
    }
    super::shared_choice::semantics(&op.event,accepted)?;
    if let Some(position)=op.event.position(){
        // Validate against the historical run and explicit predecessor,
        // never the currently recommended position.
        let Event::RunStarted{space,..}=&accepted[&position.run_start].event else{
            return Err(Rejection::NotRunStart);
        };
        if let Some(span)=position.interval
            && (span.start>=span.end||span.end>space.byte_len){
            return Err(Rejection::InvalidCoverage);
        }
        if position.offset>space.byte_len{return Err(Rejection::OffsetOutsideSpace);}
        if let Some(previous)=position.supersedes{
            let Some(prior)=accepted[&previous].event.position() else{
                return Err(Rejection::InvalidSupersession);
            };
            if prior.run_start!=position.run_start||prior.session!=position.session||prior.kind!=position.kind{
                return Err(Rejection::InvalidSupersession);
            }
        }
    }
    Ok(())
}

/// Deterministic dependency-driven replay of a finite, typed operation set.
/// The bounded reference implementation deliberately has no IO, clock,
/// signatures, storage, cross-epoch transition or canonical wire codec.
pub fn replay(scope:Scope,input:impl IntoIterator<Item=Operation>)->Result<Replay,ReplayError>{
    if scope.library.is_nil()||scope.epoch.is_nil(){return Err(ReplayError::InvalidScope);}
    let mut remaining:BTreeMap<OpId,Operation>=BTreeMap::new();
    for (index,op) in input.into_iter().enumerate(){
        if index>=MAX_REPLAY_INPUT{return Err(ReplayError::Capacity);}
        validate(scope,&op)?;
        if let Some(old)=remaining.get(&op.id){
            if old!=&op{return Err(ReplayError::Equivocation(op.id));}
            continue;
        }
        if remaining.len()>=MAX_REPLAY_OPERATIONS{return Err(ReplayError::Capacity);}
        remaining.insert(op.id,op);
    }
    let mut edge_count=0usize;
    let mut pending=BTreeMap::<OpId,BTreeSet<OpId>>::new();
    let mut waiters=BTreeMap::<OpId,BTreeSet<OpId>>::new();
    let mut ready=BTreeSet::new();
    for (id,op) in &remaining{
        let deps:BTreeSet<_>=op.required().collect();
        edge_count+=deps.len();
        if edge_count>MAX_HISTORY_REQUIRED_EDGES{return Err(ReplayError::Capacity);}
        if deps.is_empty(){ready.insert(*id);}
        for dep in &deps{waiters.entry(*dep).or_default().insert(*id);}
        pending.insert(*id,deps);
    }
    let mut accepted=BTreeMap::new();
    let mut rejected=BTreeMap::new();
    let mut frontier=BTreeMap::new();
    while let Some(id)=ready.pop_first(){
        let op=remaining.remove(&id).expect("ready operation exists");
        pending.remove(&id);
        if let Err(reason)=semantics(&op,&accepted){
            rejected.insert(id,reason);
            // Do not release waiters of a rejected operation.
            continue;
        }
        frontier.insert(id.origin,id.seq);
        accepted.insert(id,op);
        if let Some(dependents)=waiters.remove(&id){
            for dependent in dependents{
                let deps=pending.get_mut(&dependent).expect("dependent still pending");
                deps.remove(&id);
                if deps.is_empty(){ready.insert(dependent);}
            }
        }
    }
    Ok(Replay{accepted,frontier,rejected,pending})
}
