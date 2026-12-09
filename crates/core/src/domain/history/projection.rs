use super::{Interval, OpId, Operation, PositionKind, Replay, ReplayError, Scope, Event, replay};
use std::collections::{BTreeMap,BTreeSet};
use thiserror::Error;
use super::choice::{ChoiceContext, choice_heads, explicit_recommendation};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HistoryError {
    #[error(transparent)]
    Replay(#[from] ReplayError),
    #[error("requested run creation is not accepted: {0:?}")]
    UnknownRun(OpId),
    #[error("requested fact is not a run creation: {0:?}")]
    NotRun(OpId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: OpId,
    pub session: Uuid,
    pub offset: u64,
    pub kind: PositionKind,
    /// Continuous forward tail supported by this candidate's own lineage.
    /// Never populated from the aggregate run coverage.
    pub continuous_from: Option<u64>,
    /// Conservative conflict evidence: explicit backward movement or
    /// lineage crossing an origin. Not a claim of user intent detection.
    pub conflicting_lineage: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeReason { SingleActive, ContinuousContinuation, SingleOpened, ExplicitChoice }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recommendation {
    NoPosition,
    /// Some supplied operations remain pending/rejected; no auto decision.
    Incomplete,
    Auto { candidate: OpId, byte_offset: u64, reason: ResumeReason },
    Ambiguous { candidates: Vec<OpId> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryView {
    pub run_start: OpId,
    /// Aggregate for display/statistics only. Adjacent spans merge; gaps do not.
    pub coverage: Vec<Interval>,
    /// Exact immutable evidence IDs retained for provenance.
    pub coverage_events: Vec<OpId>,
    pub candidates: Vec<Candidate>,
    pub choice_context: ChoiceContext,
    pub recommendation: Recommendation,
}

pub(super) fn normalize(mut spans:Vec<Interval>)->Vec<Interval>{
    spans.sort_unstable();
    let mut result:Vec<Interval>=Vec::new();
    for span in spans {
        if let Some(last)=result.last_mut() && span.start<=last.end {
            last.end=last.end.max(span.end);
        } else {
            result.push(span);
        }
    }
    result
}

fn candidate(id:OpId,accepted:&BTreeMap<OpId,Operation>)->Candidate{
    let position=accepted[&id].event.position().expect("position head");
    let mut tail=position.interval.map(|span|span.start);
    let mut extend=tail.is_some();
    let mut conflicting=false;
    let mut child_id=id;
    let mut child=position;
    // Replay admitted only acyclic explicit references. The reference
    // model is finite; this scan never consults unrelated coverage.
    while let Some(previous_id)=child.supersedes{
        let previous=accepted[&previous_id].event.position().expect("validated predecessor");
        let same_origin=child_id.origin==previous_id.origin;
        if !same_origin||child.offset<previous.offset{conflicting=true;}
        if extend {
            match (tail,previous.interval) {
                (Some(start),Some(span)) if same_origin && span.end==start=>{
                    tail=Some(span.start);
                }
                _=>extend=false,
            }
        }
        child_id=previous_id;
        child=previous;
    }
    Candidate{id,session:position.session,offset:position.offset,kind:position.kind,
        continuous_from:tail,conflicting_lineage:conflicting}
}

pub(super) fn choose(candidates:&[Candidate],incomplete:bool)->Recommendation{
    if incomplete{return Recommendation::Incomplete;}
    let active:Vec<_>=candidates.iter().filter(|c|c.kind==PositionKind::Active).collect();
    let considered:Vec<_>=if active.is_empty(){
        candidates.iter().filter(|c|c.kind==PositionKind::Opened).collect()
    }else{active};
    let auto=|c:&Candidate,reason|Recommendation::Auto{candidate:c.id,byte_offset:c.offset,reason};
    match considered.as_slice(){
        []=>Recommendation::NoPosition,
        [only]=>auto(only,if only.kind==PositionKind::Active{ResumeReason::SingleActive}else{ResumeReason::SingleOpened}),
        _=>{
            // Branching within one session or an explicitly backward lineage
            // requires review; never pick a device ID or largest offset.
            let mut sessions=BTreeSet::new();
            if considered.iter().all(|c|c.kind==PositionKind::Active&&!c.conflicting_lineage&&sessions.insert(c.session)){
                let mut winners=considered.iter().copied().filter(|c|{
                    c.continuous_from.is_some_and(|start|considered.iter().all(|other|
                        other.id==c.id||(start<=other.offset&&other.offset<c.offset)))
                });
                if let Some(winner)=winners.next() && winners.next().is_none(){
                    return auto(winner,ResumeReason::ContinuousContinuation);
                }
            }
            Recommendation::Ambiguous{candidates:considered.iter().map(|c|c.id).collect()}
        }
    }
}

pub(crate) fn from_replay(state:&Replay,run_start:OpId)->Result<HistoryView,HistoryError>{
    match state.accepted.get(&run_start){
        Some(op) if matches!(op.event,Event::RunStarted{..})=>{},
        Some(_)=>return Err(HistoryError::NotRun(run_start)),
        None=>return Err(HistoryError::UnknownRun(run_start)),
    }
    let mut spans=Vec::new();
    let mut coverage_events=Vec::new();
    let mut positions=BTreeSet::new();
    let mut superseded=BTreeSet::new();
    for (id,op) in &state.accepted{
        let Some(p)=op.event.position() else{continue};
        if p.run_start!=run_start{continue;}
        positions.insert(*id);
        superseded.extend(p.supersedes);
        if let Some(span)=p.interval{spans.push(span);coverage_events.push(*id);}
    }
    let candidates:Vec<_>=positions.difference(&superseded).map(|id|candidate(*id,&state.accepted)).collect();
    let choice_context=choice_heads(state,run_start,&candidates);
    let incomplete=!state.pending.is_empty()||!state.rejected.is_empty();
    let recommendation=if incomplete {
        Recommendation::Incomplete
    } else {
        explicit_recommendation(state,&choice_context,&candidates)
            .unwrap_or_else(||choose(&candidates,false))
    };
    Ok(HistoryView{run_start,coverage:normalize(spans),coverage_events,candidates,choice_context,recommendation})
}

/// Project one exact run from validated finite typed input. Distinct runs,
/// even with identical resource hashes, never merge automatically here.
/// This is an offline reference, not a local playback command.
pub fn project_history(scope:Scope,input:impl IntoIterator<Item=Operation>,run_start:OpId)
    ->Result<HistoryView,HistoryError>{
    let state=replay(scope,input)?;
    from_replay(&state,run_start)
}
