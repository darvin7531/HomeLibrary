use super::{Candidate, Event, HistoryError, MAX_CHOICE_REFERENCES, OpId, Operation,
    Recommendation, Replay, RESUME_POLICY, ResumeReason, Scope, replay};
use super::projection::from_replay;
use std::collections::BTreeSet;
use thiserror::Error;

/// Exact immutable versions shown to the user. Choice heads are included
/// so a concurrently changed decision also invalidates a local dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceContext {
    pub scope: Scope,
    pub run_start: OpId,
    pub policy: u16,
    pub candidates: BTreeSet<OpId>,
    pub choices: BTreeSet<OpId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ChoiceError {
    #[error(transparent)]
    History(#[from] HistoryError),
    #[error("incomplete replay")]
    Incomplete,
    #[error("choice context changed; refresh candidates")]
    Stale,
    #[error("selected candidate is not present")]
    UnknownCandidate,
    #[error("choice context exceeds reference limit")]
    Capacity,
}

pub(super) fn choice_heads(state:&Replay,run_start:OpId,candidates:&[Candidate])->ChoiceContext{
    let versions:BTreeSet<_>=candidates.iter().map(|c|c.id).collect();
    let mut applicable=BTreeSet::new();
    let mut replaced=BTreeSet::new();
    for (id,op) in &state.accepted {
        if let Event::ResumeChosen{run_start:r,policy,candidates:c,supersedes_choices,..}=&op.event
            && *r==run_start&&*policy==RESUME_POLICY&&*c==versions {
            applicable.insert(*id);
            replaced.extend(supersedes_choices.iter().copied());
        }
    }
    ChoiceContext{scope:state.accepted[&run_start].scope,run_start,policy:RESUME_POLICY,
        candidates:versions,choices:applicable.difference(&replaced).copied().collect()}
}

pub(super) fn explicit_recommendation(state:&Replay,context:&ChoiceContext,candidates:&[Candidate])
    ->Option<Recommendation>{
    let selections:BTreeSet<_>=context.choices.iter().map(|id|{
        let Event::ResumeChosen{selected,..}=state.accepted[id].event else{unreachable!("choice head")};
        selected
    }).collect();
    match selections.len(){
        0=>None,
        1=>{
            let selected=*selections.first().expect("single selection");
            let c=candidates.iter().find(|c|c.id==selected).expect("choice context validated");
            Some(Recommendation::Auto{candidate:selected,byte_offset:c.offset,reason:ResumeReason::ExplicitChoice})
        }
        _=>Some(Recommendation::Ambiguous{candidates:context.candidates.iter().copied().collect()}),
    }
}

/// Pure local command preparation; the future writer must call this inside
/// the same transaction that freezes drafts and appends the operation.
/// Returning an Event does not allocate seq, persist or seek playback.
pub fn prepare_choice(scope:Scope,input:impl IntoIterator<Item=Operation>,
    expected:&ChoiceContext,selected:OpId)->Result<Event,ChoiceError>{
    if expected.scope!=scope{return Err(ChoiceError::Stale);}
    let state=replay(scope,input).map_err(HistoryError::from)?;
    if !state.pending.is_empty()||!state.rejected.is_empty(){return Err(ChoiceError::Incomplete);}
    let view=from_replay(&state,expected.run_start)?;
    prepare_choice_from_context(&view.choice_context,expected,selected)
}
// Used only after a complete validated replay and a fresh projection.
pub(crate) fn prepare_choice_from_context(current:&ChoiceContext,expected:&ChoiceContext,selected:OpId)
    ->Result<Event,ChoiceError>{
    if current!=expected{return Err(ChoiceError::Stale);}
    if !expected.candidates.contains(&selected){return Err(ChoiceError::UnknownCandidate);}
    if expected.candidates.len()>MAX_CHOICE_REFERENCES||expected.choices.len()>MAX_CHOICE_REFERENCES{
        return Err(ChoiceError::Capacity);
    }
    Ok(Event::ResumeChosen{run_start:expected.run_start,policy:expected.policy,
        candidates:expected.candidates.clone(),selected,supersedes_choices:expected.choices.clone()})
}
