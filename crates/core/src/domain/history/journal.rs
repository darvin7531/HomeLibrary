//! Local journal contracts. No trust admission or durable network ACK.
use super::{Scope, MAX_OPERATION_BYTES, MAX_REPLAY_OPERATIONS};

pub const MAX_JOURNAL_SCOPES:usize=64;
/// Total across active and archived scopes, not a production history quota.
pub const MAX_JOURNAL_RECORDS:usize=MAX_REPLAY_OPERATIONS;
pub const MAX_JOURNAL_BATCH:usize=64;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct JournalScope {
    pub scope:Scope,
    pub active:bool,
}

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct JournalReceipt {
    /// Newly committed canonical records, not semantically accepted facts.
    pub inserted:usize,
    pub duplicates:usize,
}

pub(crate) fn check_batch(records:&[Vec<u8>])->crate::Result<()>{
    if records.is_empty()||records.len()>MAX_JOURNAL_BATCH ||
        records.iter().any(|r|r.is_empty()||r.len()>MAX_OPERATION_BYTES){
        return Err(crate::Error::Invalid("history batch must have 1..=64 bounded nonempty records".into()));
    }
    Ok(())
}

/// Explicit local commands. Raw received records must use history_store;
/// a resume choice cannot bypass context revalidation on the local path.
#[derive(Debug,Clone,PartialEq,Eq)]
pub enum LocalHistoryCommand {
    Record(super::Event),
    Choose { expected:super::ChoiceContext, selected:super::OpId },
}

impl LocalHistoryCommand {
    /// Reconstruct the intended immutable event, including for a retry
    /// after a successful choice's context has changed.
    pub(crate) fn intended(&self,scope:Scope)->crate::Result<super::Event>{
        use super::{Event, MAX_CHOICE_REFERENCES, RESUME_POLICY};
        match self {
            Self::Record(Event::SharedResumeChosen{..})=>Err(crate::Error::Invalid("shared choice requires future guarded authoring command".into())),
            Self::Record(Event::ResumeChosen{..})=>Err(crate::Error::Invalid("use Choose for local resume choice".into())),
            Self::Record(event)=>Ok(event.clone()),
            Self::Choose{expected,selected}=>{
                if expected.scope!=scope||expected.policy!=RESUME_POLICY||
                    expected.candidates.is_empty()||expected.candidates.len()>MAX_CHOICE_REFERENCES||
                    expected.choices.len()>MAX_CHOICE_REFERENCES||!expected.candidates.contains(selected){
                    return Err(crate::Error::Invalid("invalid local choice context".into()));
                }
                Ok(Event::ResumeChosen{run_start:expected.run_start,policy:expected.policy,
                    candidates:expected.candidates.clone(),selected:*selected,supersedes_choices:expected.choices.clone()})
            }
        }
    }
}
