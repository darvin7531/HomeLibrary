//! Preserve the legacy scheduler for history-only scopes. Mixed scopes
//! must replay their complete stream, never a filtered history subset.
use super::{load_mixed,usage};
use crate::{Error,Result,history::*,mixed_journal::{MixedOperation,MixedReplay,replay_mixed}};
use rusqlite::Connection;
use uuid::Uuid;

pub(super) enum JournalState {
    Legacy(Replay),
    Mixed(MixedReplay),
}
impl JournalState {
    pub(super) fn accepted_history(&self,id:&OpId)->Option<&Operation>{
        match self {
            Self::Legacy(state)=>state.accepted.get(id),
            Self::Mixed(state)=>match state.accepted().get(id)?{
                MixedOperation::History(op)=>Some(op),
                MixedOperation::Catalog(_)=>None,
            },
        }
    }
    pub(super) fn collision_blocked(&self,id:&OpId)->bool{
        match self{
            Self::Legacy(_)=>false,
            Self::Mixed(state)=>state.collision_report().is_some_and(|report|report.blocked().contains(id)),
        }
    }
    pub(super) fn frontier(&self,origin:Uuid)->u64{
        match self {
            Self::Legacy(state)=>state.frontier.get(&origin),
            Self::Mixed(state)=>state.frontier().get(&origin),
        }.copied().unwrap_or(0)
    }
    pub(super) fn history(&self,run:OpId)->std::result::Result<HistoryView,HistoryError>{
        match self {
            Self::Legacy(state)=>project_history_from_replay(state,run),
            Self::Mixed(state)=>state.history(run),
        }
    }
    // For a complete replay all input operations are in the accepted map.
    // Incomplete states must reload original evidence, not filter it.
    pub(super) fn into_complete_operations(self)->Option<Vec<MixedOperation>>{
        if !self.complete(){return None;}
        Some(match self{
            Self::Legacy(state)=>state.accepted.into_values().map(MixedOperation::History).collect(),
            Self::Mixed(state)=>state.into_complete_operations()?.into_values().collect(),
        })
    }
    fn complete(&self)->bool{
        match self {
            Self::Legacy(state)=>state.pending.is_empty()&&state.rejected.is_empty(),
            Self::Mixed(state)=>state.is_complete(),
        }
    }
    pub(super) fn prepare_choice(&self,scope:Scope,expected:&ChoiceContext,selected:OpId)
        ->std::result::Result<Event,ChoiceError>{
        if scope!=expected.scope{return Err(ChoiceError::Stale);}
        if !self.complete(){return Err(ChoiceError::Incomplete);}
        let view=self.history(expected.run_start)?;
        prepare_choice_from_context(&view.choice_context,expected,selected)
    }
}
pub(super) fn replay_stored(scope:Scope,ops:Vec<MixedOperation>)->Result<JournalState>{
    if ops.iter().all(|op|matches!(op,MixedOperation::History(_))){
        let history=ops.into_iter().map(|op|match op{
            MixedOperation::History(h)=>h,
            MixedOperation::Catalog(_)=>unreachable!("all records checked"),
        });
        return replay(scope,history).map(JournalState::Legacy)
            .map_err(|e|Error::Integrity(format!("history replay: {e}")));
    }
    replay_mixed(scope,ops).map(JournalState::Mixed)
        .map_err(|e|Error::Integrity(format!("mixed replay: {e}")))
}
pub(super) fn load_state(conn:&Connection,scope:Scope)->Result<JournalState>{
    usage(conn)?;
    replay_stored(scope,load_mixed(conn,scope)?)
}
