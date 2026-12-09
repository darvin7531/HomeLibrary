//! Shared initial-run choice context, historical admission and applicability.
//! Preflight is not a durable receipt or seek. A future local writer must
//! revalidate verified class and drafts atomically with allocation.
use super::{Event, MAX_CHOICE_REFERENCES, MAX_SHARED_RUNS, OpId, Operation, Recommendation, Rejection, ResumeReason, RunKind, Scope, SharedHistory};
use std::collections::{BTreeMap,BTreeSet};
use thiserror::Error;

/// Independent of the exact-run ResumeChosen policy and wire codec.
pub const SHARED_CHOICE_POLICY: u16 = 1;
/// Four reference lists share this cap so HLJ1 fits even with 32 delivery origins.
pub const MAX_SHARED_CHOICE_REFERENCES: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedChoiceContext {
    pub scope: Scope,
    pub policy: u16,
    /// Full exact class, including runs with no candidate yet. Anchor
    /// independence permits a dialog to survive switching local editions.
    pub runs: BTreeSet<OpId>,
    /// All current heads, including opened heads not considered by auto.
    pub candidates: BTreeSet<OpId>,
    /// Applicable exact-run choice heads observed in this class. These
    /// are evidence, not shared choices and must never be superseded here.
    pub local_choices: BTreeSet<OpId>,
    /// Applicable shared decisions, not exact-run choices.
    pub shared_choices: BTreeSet<OpId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedChoiceIntent {
    pub context: SharedChoiceContext,
    pub selected: OpId,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SharedChoiceError {
    #[error("shared history incomplete or unpublished progress exists")]
    Incomplete,
    #[error("shared choice context changed; refresh candidates")]
    Stale,
    #[error("selected candidate is not a current head")]
    UnknownCandidate,
    #[error("shared choice context exceeds reference limit")]
    Capacity,
}

impl SharedHistory {
    /// Dialog snapshot, not an authority or token. Only use a fresh,
    /// verified projection when preparing intent; no persisted state changes.
    pub fn choice_context(&self) -> SharedChoiceContext {
        SharedChoiceContext {
            scope: self.scope,
            policy: SHARED_CHOICE_POLICY,
            runs: self.runs.clone(),
            candidates: self.candidates.iter().map(|candidate| candidate.id).collect(),
            local_choices: self.local_choices.clone(),
            shared_choices: self.shared_choices.clone(),
        }
    }

    /// Check exact observed class and heads, including local exact-run
    /// decisions. A late empty run changes the context even if all positions
    /// stay equal. No preference for highest offset or selected device.
    pub fn prepare_shared_choice(&self, expected: &SharedChoiceContext, selected: OpId)
        -> Result<SharedChoiceIntent, SharedChoiceError> {
        if self.recommendation == Recommendation::Incomplete {
            return Err(SharedChoiceError::Incomplete);
        }
        let current = self.choice_context();
        if &current != expected {
            return Err(SharedChoiceError::Stale);
        }
        if !current.candidates.contains(&selected) {
            return Err(SharedChoiceError::UnknownCandidate);
        }
        if !fits(&current.runs,&current.candidates,&current.local_choices,&current.shared_choices) {
            return Err(SharedChoiceError::Capacity);
        }
        Ok(SharedChoiceIntent { context: current, selected })
    }
}

fn fits(runs:&BTreeSet<OpId>,candidates:&BTreeSet<OpId>,local:&BTreeSet<OpId>,previous:&BTreeSet<OpId>)->bool {
    !runs.is_empty() && runs.len()<=MAX_SHARED_RUNS
        && !candidates.is_empty() && candidates.len()<=MAX_CHOICE_REFERENCES
        && local.len()<=MAX_CHOICE_REFERENCES && previous.len()<=MAX_CHOICE_REFERENCES
        && runs.len()+candidates.len()+local.len()+previous.len()<=MAX_SHARED_CHOICE_REFERENCES
}

pub(super) fn valid_envelope(event:&Event)->bool {
    match event {
        Event::SharedResumeChosen{policy,runs,candidates,local_choices,selected,supersedes_choices} =>
            *policy==SHARED_CHOICE_POLICY && candidates.contains(selected)
                && fits(runs,candidates,local_choices,supersedes_choices),
        _=>true,
    }
}

impl SharedChoiceIntent {
    /// Historical event only; not a durable local authoring command. The
    /// local generic Record path must reject it until guarded writer exists.
    pub fn event(&self)->Event {
        Event::SharedResumeChosen{policy:self.context.policy,runs:self.context.runs.clone(),
            candidates:self.context.candidates.clone(),local_choices:self.context.local_choices.clone(),
            selected:self.selected,supersedes_choices:self.context.shared_choices.clone()}
    }
}

// Dependencies already accepted before this function. Do not compare the
// observed historical class against current heads or arrival-order state.
pub(super) fn semantics(event:&Event,accepted:&BTreeMap<OpId,Operation>)->Result<(),Rejection>{
    let Event::SharedResumeChosen{policy,runs,candidates,local_choices,supersedes_choices,..}=event else{return Ok(())};
    let invalid=Rejection::InvalidChoice;
    let Some(first)=runs.first().and_then(|id|accepted.get(id)) else{return Err(invalid)};
    let Event::RunStarted{profile,kind:RunKind::Initial,space,..}=&first.event else{return Err(invalid)};
    for id in runs {
        if !matches!(&accepted[id].event,Event::RunStarted{profile:p,kind:RunKind::Initial,space:s,..}
            if p==profile&&space.same_coordinates(s)){return Err(invalid);}
    }
    let mut by_run=BTreeMap::<OpId,BTreeSet<OpId>>::new();
    for id in candidates {
        let Some(p)=accepted[id].event.position() else{return Err(invalid)};
        if !runs.contains(&p.run_start){return Err(invalid);}
        by_run.entry(p.run_start).or_default().insert(*id);
    }
    for id in local_choices {
        if !matches!(&accepted[id].event,Event::ResumeChosen{run_start,candidates:c,..}
            if runs.contains(run_start)&&by_run.get(run_start)==Some(c)){
            return Err(invalid);
        }
    }
    for id in supersedes_choices {
        if !matches!(&accepted[id].event,Event::SharedResumeChosen{policy:p,runs:r,candidates:c,local_choices:l,..}
            if p==policy&&r==runs&&c==candidates&&l==local_choices){
            return Err(invalid);
        }
    }
    Ok(())
}

pub(super) fn applicable(accepted:&BTreeMap<OpId,Operation>,runs:&BTreeSet<OpId>,
    candidates:&[super::Candidate],local_choices:&BTreeSet<OpId>)
    ->(BTreeSet<OpId>,Option<Recommendation>){
    let ids:BTreeSet<_>=candidates.iter().map(|c|c.id).collect();
    let mut heads=BTreeSet::new();
    let mut replaced=BTreeSet::new();
    for (id,op) in accepted{
        if let Event::SharedResumeChosen{policy,runs:r,candidates:c,local_choices:l,supersedes_choices,..}=&op.event
            && *policy==SHARED_CHOICE_POLICY&&r==runs&&c==&ids&&l==local_choices{
            heads.insert(*id);replaced.extend(supersedes_choices.iter().copied());
        }
    }
    heads.retain(|id|!replaced.contains(id));
    let selections:BTreeSet<_>=heads.iter().map(|id|{
        let Event::SharedResumeChosen{selected,..}=accepted[id].event else{unreachable!("shared choice head")};
        selected
    }).collect();
    let recommendation=match selections.len(){
        0=>None,
        1=>{
            let selected=*selections.first().expect("single selection");
            let c=candidates.iter().find(|c|c.id==selected).expect("matched shared context");
            Some(Recommendation::Auto{candidate:selected,byte_offset:c.offset,reason:ResumeReason::ExplicitChoice})
        }
        _=>Some(Recommendation::Ambiguous{candidates:ids.into_iter().collect()}),
    };
    (heads,recommendation)
}
