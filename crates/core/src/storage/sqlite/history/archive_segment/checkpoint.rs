//! Reference location proof: sealed prefix plus original SQL tail.
use super::{Db,read_records,publication::read_sealed};
use crate::{Error,Result,history::OpId,mixed_journal::{ArchiveCheckpointPlan,ArchiveCheckpointReplay,
    ShadowReplay,in_prefix,decode_mixed,replay_mixed}};
use sha2::{Digest,Sha256};
use std::{collections::BTreeMap,path::Path};

fn invalid(s:&str)->Error{Error::Integrity(format!("archive checkpoint: {s}"))}

impl Db{
    pub(crate) fn replay_archive_checkpoint(&self,plan:ArchiveCheckpointPlan,root:&Path)
        ->Result<ArchiveCheckpointReplay>{
        let frontier=plan.frontier()?;
        let source=self.read_stamp()?;
        super::super::usage(&self.conn)?;
        self.check_read_scope(plan.scope)?;
        let mut segments=Vec::with_capacity(plan.ranges.len());
        let mut sealed=BTreeMap::<OpId,Vec<u8>>::new();
        // One checked file at a time; original bytes remain evidence.
        for &range in &plan.ranges{
            let segment=read_sealed(root,range)?;
            segments.push(segment.manifest().clone());
            for (index,record) in segment.into_records().into_iter().enumerate(){
                let id=OpId{origin:range.origin,seq:range.first+index as u64};
                if sealed.insert(id,record).is_some(){return Err(invalid("overlapping segment locations"));}
            }
        }
        let prefix_records=sealed.len();
        let mut prefix=Vec::with_capacity(prefix_records);
        let mut tail=Vec::new();
        let mut digest=Sha256::new();
        digest.update(b"HomeLibrary/retention-inventory/v1");
        digest.update(plan.scope.library.as_bytes());digest.update(plan.scope.epoch.as_bytes());
        // Every original row appears in exactly one location. Independently
        // retain the original typed inventory for the full reference replay.
        let original=read_records(&self.conn,plan.scope,|record,op|{
            let id=op.id();
            digest.update(id.origin.as_bytes());digest.update(id.seq.to_be_bytes());
            digest.update((record.len() as u32).to_be_bytes());digest.update(Sha256::digest(&record));
            if in_prefix(&frontier,id){
                let archived=sealed.remove(&id).ok_or_else(||invalid("missing segment record"))?;
                if archived!=record{return Err(invalid("segment differs from original source"));}
                prefix.push(decode_mixed(plan.scope,&archived).map_err(|e|invalid(&e.to_string()))?);
            }else{
                tail.push(op.clone());
            }
            Ok(op)
        })?;
        if !sealed.is_empty()||prefix.len()!=prefix_records||prefix.len()+tail.len()!=original.len(){
            return Err(invalid("source and segment inventory mismatch"));
        }
        // A checkpoint requires a complete isolated prefix, not merely
        // contiguous stored sequences. Do not treat it as forever accepted.
        let mut snapshot=ShadowReplay::bootstrap(plan.scope,prefix.iter().cloned())
            .map_err(|e|invalid(&e.to_string()))?;
        if !snapshot.state().is_complete()||snapshot.state().frontier()!=&frontier{
            return Err(invalid("prefix is not a complete causal checkpoint"));
        }
        let tail_records=tail.len();
        let update=snapshot.refresh(prefix.into_iter().chain(tail))
            .map_err(|e|invalid(&e.to_string()))?;
        let reference=replay_mixed(plan.scope,original).map_err(|e|invalid(&e.to_string()))?;
        if snapshot.state()!=&reference||update.inserted!=tail_records{
            return Err(invalid("archive checkpoint reference parity failure"));
        }
        if self.read_stamp()?!=source{return Err(invalid("source changed during checkpoint verification"));}
        Ok(ArchiveCheckpointReplay{plan,segments,prefix_frontier:frontier,prefix_records,tail_records,
            source_digest:digest.finalize().into(),update,state:reference})
    }
}
