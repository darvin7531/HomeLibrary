//! Reference proof for replay across archive/active locations. The prefix
//! is reconstructed from lossless evidence; this is not semantic compaction.
use super::{ArchiveRange,ArchiveSegmentManifest,MixedReplay,ShadowReplayUpdate};
use crate::{Error,Result,history::{Scope,OpId,MAX_JOURNAL_RECORDS}};
use std::collections::BTreeMap;
use uuid::Uuid;

pub const MAX_CHECKPOINT_SEGMENTS:usize=64;

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ArchiveCheckpointPlan{
    pub scope:Scope,
    /// Strict (origin, first) order. Every included origin begins at one;
    /// ranges are disjoint and adjacent. Omitted origins remain live.
    pub ranges:Vec<ArchiveRange>,
}
impl ArchiveCheckpointPlan{
    pub fn frontier(&self)->Result<BTreeMap<Uuid,u64>>{
        if self.scope.library.is_nil()||self.scope.epoch.is_nil()||self.ranges.is_empty()||
            self.ranges.len()>MAX_CHECKPOINT_SEGMENTS{
            return Err(Error::Invalid("invalid archive checkpoint plan".into()));
        }
        let mut frontier=BTreeMap::<Uuid,u64>::new();
        let mut prior=None;
        let mut count=0usize;
        for range in &self.ranges{
            count+=range.record_count().map_err(|e|Error::Invalid(e.to_string()))?;
            if count>MAX_JOURNAL_RECORDS||range.scope!=self.scope||
                prior.is_some_and(|p|p>(range.origin,range.first)){
                return Err(Error::Invalid("invalid archive checkpoint order or scope".into()));
            }
            let last=frontier.get(&range.origin).copied().unwrap_or(0);
            if last.checked_add(1)!=Some(range.first){
                return Err(Error::Invalid("archive checkpoint gap or overlap".into()));
            }
            frontier.insert(range.origin,range.last);
            prior=Some((range.origin,range.first));
        }
        Ok(frontier)
    }
}

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ArchiveCheckpointReplay{
    pub plan:ArchiveCheckpointPlan,
    pub segments:Vec<ArchiveSegmentManifest>,
    /// Complete accepted frontier at the isolated historical boundary.
    /// Later evidence may retract previously accepted facts.
    pub prefix_frontier:BTreeMap<Uuid,u64>,
    pub prefix_records:usize,
    pub tail_records:usize,
    /// Fingerprint of the complete canonical source at verification time.
    pub source_digest:[u8;32],
    pub update:ShadowReplayUpdate,
    pub state:MixedReplay,
}
pub(crate) fn in_prefix(frontier:&BTreeMap<Uuid,u64>,id:OpId)->bool{
    frontier.get(&id.origin).is_some_and(|last|id.seq<=*last)
}
