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

fn validate(scope:Scope,op:&Operation)->Result<(),ReplayError>{
    let id=op.id;
    let invalid=|reason|ReplayError::Invalid{id,reason};
    if op.scope!=scope{return Err(ReplayError::ForeignScope(id));}
    if op.schema!=OP_SCHEMA{return Err(ReplayError::Unsupported{id,version:op.schema});}
    if !valid_key(id){return Err(invalid("invalid operation key"));}
    if op.delivery.len()>MAX_DELIVERY_ORIGINS{return Err(invalid("too many delivery origins"));}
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
    }
    Ok(())
}

fn semantics(op:&Operation,accepted:&BTreeMap<OpId,Operation>)->Result<(),Rejection>{
    if let Event::PositionRecorded{run_start,session,byte_offset,kind,supersedes}=&op.event{
        // References are ready by construction. Validate historical facts,
        // never receiver's currently preferred position or wall-clock order.
        let Event::RunStarted{space,..}=&accepted[run_start].event else{
            return Err(Rejection::NotRunStart);
        };
        if *byte_offset>space.byte_len{return Err(Rejection::OffsetOutsideSpace);}
        if let Some(previous)=supersedes{
            match &accepted[previous].event{
                Event::PositionRecorded{run_start:r,session:s,kind:k,..}
                    if r==run_start&&s==session&&k==kind=>{},
                _=>return Err(Rejection::InvalidSupersession),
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
    let mut pending=BTreeMap::<OpId,BTreeSet<OpId>>::new();
    let mut waiters=BTreeMap::<OpId,BTreeSet<OpId>>::new();
    let mut ready=BTreeSet::new();
    for (id,op) in &remaining{
        let deps:BTreeSet<_>=op.required().collect();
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
