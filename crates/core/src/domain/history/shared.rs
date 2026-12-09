//! Verified, non-destructive initial-run view for exact TXT coordinates.
//! No alias facts are written and no original identifiers are replaced.
use super::{Candidate, Event, HistoryError, Interval, OpId, Operation, Recommendation,
    RunKind, Scope, replay};
use super::projection::{choose, from_replay, normalize};
use sha2::{Digest,Sha256};
use std::collections::{BTreeMap,BTreeSet};
use thiserror::Error;

pub const MAX_SHARED_RUNS: usize = 64;
pub const MAX_VERIFIED_TEXT_BYTES: usize = 16*1024*1024;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SharedHistoryError {
    #[error(transparent)]
    History(#[from] HistoryError),
    #[error("anchor is not an initial reading run")]
    NotInitial,
    #[error("text must contain 1..=16 MiB of valid UTF-8")]
    InvalidText,
    #[error("verified text differs from declared coordinate space")]
    CoordinateMismatch,
    #[error("position or interval splits a UTF-8 character: {0:?}")]
    InvalidBoundary(OpId),
    #[error("too many compatible initial runs for the reference projection")]
    Capacity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedHistory {
    pub scope: Scope,
    /// Original run-start operation IDs, not a new durable run identity.
    pub runs: BTreeSet<OpId>,
    pub coverage: Vec<Interval>,
    pub coverage_events: Vec<OpId>,
    pub candidates: Vec<Candidate>,
    /// Provenance for each candidate; original run stays authoritative.
    pub candidate_runs: BTreeMap<OpId,OpId>,
    /// Applicable exact-run choices. They are never silently overridden by
    /// the shared automatic recommendation.
    pub local_choices: BTreeSet<OpId>,
    pub recommendation: Recommendation,
}

/// Verify actual TXT bytes, then derive the full exact initial-run class
/// from the supplied accepted history, not a caller-selected subset.
/// This is a local reference projection: no authentication or durable alias.
/// Supply the same bytes and operations to obtain the same result.
pub fn project_verified_initial(scope:Scope,input:impl IntoIterator<Item=Operation>,
    anchor:OpId,bytes:&[u8])->Result<SharedHistory,SharedHistoryError>{
    if bytes.is_empty()||bytes.len()>MAX_VERIFIED_TEXT_BYTES {
        return Err(SharedHistoryError::InvalidText);
    }
    let text=std::str::from_utf8(bytes).map_err(|_|SharedHistoryError::InvalidText)?;
    let hash:[u8;32]=Sha256::digest(bytes).into();
    let state=replay(scope,input).map_err(HistoryError::from)?;
    let anchor_fact=state.accepted.get(&anchor).ok_or(HistoryError::UnknownRun(anchor))?;
    let Event::RunStarted{profile,kind,space,..}=&anchor_fact.event else {
        return Err(HistoryError::NotRun(anchor).into());
    };
    if *kind!=RunKind::Initial {return Err(SharedHistoryError::NotInitial);}
    if space.byte_len!=bytes.len() as u64||space.resource_hash!=hash {
        return Err(SharedHistoryError::CoordinateMismatch);
    }
    let mut runs=BTreeSet::new();
    for (id,op) in &state.accepted{
        if let Event::RunStarted{profile:p,kind:RunKind::Initial,space:s,..}=&op.event
            && p==profile&&space.same_coordinates(s){
            if runs.len()>=MAX_SHARED_RUNS{return Err(SharedHistoryError::Capacity);}
            runs.insert(*id);
        }
    }
    // Validate all accepted historical coordinates in the class, including
    // superseded observations. Invalid evidence is not silently discarded.
    for (id,op) in &state.accepted {
        let Some(p)=op.event.position() else{continue};
        if !runs.contains(&p.run_start){continue;}
        if !text.is_char_boundary(p.offset as usize)
            ||p.interval.is_some_and(|span|!text.is_char_boundary(span.start as usize)
                ||!text.is_char_boundary(span.end as usize)){
            return Err(SharedHistoryError::InvalidBoundary(*id));
        }
    }
    let mut coverage=Vec::new();
    let mut coverage_events=Vec::new();
    let mut candidates=Vec::new();
    let mut candidate_runs=BTreeMap::new();
    let mut local_choices=BTreeSet::new();
    let mut single_recommendation=Recommendation::NoPosition;
    // At most 64 per-run projections, each uses the original validated replay.
    // Avoid reinterpreting a cross-run link as explicit supersession.
    for id in &runs {
        let view=from_replay(&state,*id)?;
        coverage.extend(view.coverage);
        coverage_events.extend(view.coverage_events);
        for c in &view.candidates {candidate_runs.insert(c.id,*id);}
        candidates.extend(view.candidates);
        local_choices.extend(view.choice_context.choices);
        single_recommendation=view.recommendation;
    }
    candidates.sort_by_key(|c|c.id);
    coverage_events.sort_unstable();
    let recommendation=if !state.pending.is_empty()||!state.rejected.is_empty(){
        Recommendation::Incomplete
    }else if runs.len()==1{
        single_recommendation
    }else if !local_choices.is_empty() {
        // Exact-run explicit choices are not shared-class choices. Until
        // group-context choices exist, require review even if auto would win.
        Recommendation::Ambiguous{candidates:candidates.iter().map(|c|c.id).collect()}
    }else{
        choose(&candidates,false)
    };
    Ok(SharedHistory{scope,runs,coverage:normalize(coverage),coverage_events,candidates,
        candidate_runs,local_choices,recommendation})
}
