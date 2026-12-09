use super::{Event, HistoryError, OpId, Operation, Replay, RunKind, Scope, replay};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunRelation {
    SameRun,
    /// Same profile and declared exact TXT coordinates, both initial runs.
    /// Eligible for a future verified alias projection; NOT a merge.
    CompatibleInitial,
    SeparatePass,
    Incompatible,
}

fn fact(state:&Replay,id:OpId)->Result<&Event,HistoryError>{
    match state.accepted.get(&id){
        Some(op) if matches!(op.event,Event::RunStarted{..})=>Ok(&op.event),
        Some(_)=>Err(HistoryError::NotRun(id)),
        None=>Err(HistoryError::UnknownRun(id)),
    }
}

/// Compare immutable run declarations inside one validated scope. Different
/// edition IDs alone do not rule out exact coordinate compatibility.
/// No destructive alias, transitive fuzzy match or verified-byte claim.
pub fn compare_runs(scope:Scope,input:impl IntoIterator<Item=Operation>,left:OpId,right:OpId)
    ->Result<RunRelation,HistoryError>{
    let state=replay(scope,input)?;
    let Event::RunStarted{profile:a,kind:k,space:s,..}=fact(&state,left)? else{unreachable!()};
    let Event::RunStarted{profile:b,kind:l,space:t,..}=fact(&state,right)? else{unreachable!()};
    if left==right{return Ok(RunRelation::SameRun);}
    if a!=b||!s.same_coordinates(t){return Ok(RunRelation::Incompatible);}
    if *k==RunKind::Initial&&*l==RunKind::Initial{Ok(RunRelation::CompatibleInitial)}
    else{Ok(RunRelation::SeparatePass)}
}
