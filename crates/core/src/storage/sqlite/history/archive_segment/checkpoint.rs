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

#[cfg(test)]
mod tests{
    use super::*;
    use crate::{Library,Runtime,RuntimeConfig,history::*,
        catalog::{CatalogEvent,CatalogFact,EntityId,EntityKind,Field,Value},
        mixed_journal::{ArchiveRange,CatalogEnvelope,CATALOG_ENVELOPE_SCHEMA,MixedOperation,encode_mixed,
            encode_archive_segment}};
    use uuid::Uuid;
    fn u(n:u128)->Uuid{Uuid::from_u128(n)}
    fn key(origin:u128,seq:u64)->OpId{OpId{origin:u(origin),seq}}
    const TEXT:&str="Hello, мир!";
    fn run(scope:Scope,id:OpId)->Vec<u8>{
        encode_operation(&Operation{scope,id,schema:OP_SCHEMA,delivery:BTreeMap::new(),
            event:Event::RunStarted{profile:u(1),run:u(2),kind:RunKind::Initial,
                space:TextSpace{edition:u(3),resource_hash:Sha256::digest(TEXT.as_bytes()).into(),
                    byte_len:TEXT.len() as u64}}}).unwrap()
    }
    fn pos(scope:Scope,id:OpId,anchor:OpId,offset:u64,supersedes:Option<OpId>)->Vec<u8>{
        encode_operation(&Operation{scope,id,schema:OP_SCHEMA,delivery:BTreeMap::new(),
            event:Event::PositionRecorded{run_start:anchor,session:u(4),byte_offset:offset,
                kind:PositionKind::Active,supersedes}}).unwrap()
    }
    fn range(scope:Scope,origin:u128,first:u64,last:u64)->ArchiveRange{
        ArchiveRange{scope,origin:u(origin),first,last}
    }
    fn plan(scope:Scope,ranges:Vec<ArchiveRange>)->ArchiveCheckpointPlan{
        ArchiveCheckpointPlan{scope,ranges}
    }
    fn create(scope:Scope,id:OpId)->Vec<u8>{
        encode_mixed(&MixedOperation::Catalog(CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
            delivery:BTreeMap::new(),fact:CatalogFact{scope,id,event:CatalogEvent::Create{
                entity:EntityId{kind:EntityKind::Work,id:u(50)},parent:None,
                fields:BTreeMap::from([(Field::Title,Value::Text("book".into()))])}}})).unwrap()
    }
    #[test]
    fn checkpoint_plan_refuses_gaps_overlap_unsorted_ranges_and_foreign_scope(){
        let scope=Scope{library:u(1),epoch:u(2)};
        let a=range(scope,99,1,2);let b=range(scope,99,3,4);let c=range(scope,100,1,1);
        assert_eq!(plan(scope,vec![a,b,c]).frontier().unwrap(),BTreeMap::from([(u(99),4),(u(100),1)]));
        for ranges in [vec![],vec![b],vec![a,c,b],vec![a,a],vec![a,range(scope,99,4,5)],
            vec![a,range(scope,99,2,4)],vec![ArchiveRange{scope:Scope{library:u(1),epoch:u(3)},..a}],
            vec![c,a],vec![range(scope,99,1,65)]]{
            assert!(plan(scope,ranges).frontier().is_err());
        }
    }

    #[test]
    fn sealed_prefix_and_tail_preserve_shared_choice_then_late_progress_changes_context(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path();
        let mut lib=Library::open(root).unwrap();let scope=lib.init_history().unwrap();
        let anchor=key(99,1);let p=key(99,2);let decision=key(99,3);
        lib.mixed_store(scope,&[run(scope,anchor),pos(scope,p,anchor,7,None)]).unwrap();
        let view=lib.mixed_replay(scope).unwrap().verified_initial(anchor,TEXT.as_bytes()).unwrap();
        let intent=view.prepare_shared_choice(&view.choice_context(),p).unwrap();
        let record=encode_operation(&Operation{scope,id:decision,schema:OP_SCHEMA,
            delivery:BTreeMap::new(),event:intent.event()}).unwrap();
        lib.mixed_store(scope,&[record]).unwrap();
        let first=range(scope,99,1,2);let second=range(scope,99,3,3);
        let manifests=vec![lib.publish_archive_segment(first).unwrap(),lib.publish_archive_segment(second).unwrap()];
        let plan=plan(scope,vec![first,second]);
        let base=lib.replay_archive_checkpoint(plan.clone()).unwrap();
        assert_eq!(base.segments,manifests);
        assert_eq!(base.prefix_records,3);assert_eq!(base.tail_records,0);
        assert_eq!(base.state.verified_initial(anchor,TEXT.as_bytes()).unwrap().shared_choices,
            std::collections::BTreeSet::from([decision]));
        // A missing sequence in the live tail is not silently repaired.
        let late=key(99,5);
        lib.mixed_store(scope,&[pos(scope,late,anchor,10,Some(key(99,4)))]).unwrap();
        let pending=lib.replay_archive_checkpoint(plan.clone()).unwrap();
        assert_eq!(pending.tail_records,1);assert!(!pending.state.is_complete());
        assert_eq!(pending.state.verified_initial(anchor,TEXT.as_bytes()).unwrap().recommendation,Recommendation::Incomplete);
        let next=key(99,4);
        lib.mixed_store(scope,&[pos(scope,next,anchor,9,Some(p))]).unwrap();
        let result=lib.replay_archive_checkpoint(plan.clone()).unwrap();
        assert_eq!(result.state,lib.mixed_replay(scope).unwrap());
        assert!(result.state.is_complete());assert_eq!(result.tail_records,2);
        let view=result.state.verified_initial(anchor,TEXT.as_bytes()).unwrap();
        assert!(view.shared_choices.is_empty());
        assert_eq!(view.candidates[0].id,late);
        assert!(result.state.accepted().contains_key(&decision));
        assert_eq!(result.source_digest,lib.retention_inventory().unwrap().entries[0].source_digest);
        let before=lib.mixed_records(scope).unwrap();drop(lib);
        let rt=Runtime::start(root,RuntimeConfig::default()).unwrap();let h=rt.handle();
        assert_eq!(h.replay_archive_checkpoint(plan).unwrap().wait().unwrap(),result);
        assert_eq!(h.mixed_records(scope).unwrap().wait().unwrap(),before);
        rt.shutdown().unwrap();
    }

    #[test]
    fn late_creation_collision_retracts_checkpoint_and_cross_origin_cut_is_rejected(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path();
        let mut lib=Library::open(root).unwrap();let scope=lib.init_history().unwrap();
        let creation=key(99,1);let anchor=key(99,2);let p=key(100,1);
        lib.mixed_store(scope,&[create(scope,creation),run(scope,anchor),pos(scope,p,anchor,7,None)]).unwrap();
        let first=range(scope,99,1,2);let second=range(scope,100,1,1);
        lib.publish_archive_segment(first).unwrap();lib.publish_archive_segment(second).unwrap();
        assert!(lib.replay_archive_checkpoint(plan(scope,vec![second])).is_err());
        let plan=plan(scope,vec![first,second]);
        let old=lib.replay_archive_checkpoint(plan.clone()).unwrap();assert!(old.state.is_complete());
        lib.mixed_store(scope,&[create(scope,key(101,1))]).unwrap();
        let after=lib.replay_archive_checkpoint(plan.clone()).unwrap();
        assert_eq!(after.prefix_frontier,old.prefix_frontier);assert!(!after.state.is_complete());
        assert_eq!(after.update.retracted,std::collections::BTreeSet::from([creation,anchor,p]));
        assert_eq!(after.state,lib.mixed_replay(scope).unwrap());
        assert!(after.state.catalog().is_none());
        let source=lib.mixed_records(scope).unwrap();
        // Self-consistent replacement with same immutable key is refused.
        let target=root.join(format!(".archive-segment-{}-{}-{}-{}-{}.hlas",
            scope.library,scope.epoch,second.origin,second.first,second.last));
        let original=std::fs::read(&target).unwrap();
        let forged=encode_archive_segment(second,&[pos(scope,p,anchor,9,None)]).unwrap();
        std::fs::write(&target,forged).unwrap();
        assert!(lib.replay_archive_checkpoint(plan.clone()).is_err());
        std::fs::remove_file(&target).unwrap();
        assert!(lib.replay_archive_checkpoint(plan.clone()).is_err());
        std::fs::write(&target,original).unwrap();
        assert_eq!(lib.replay_archive_checkpoint(plan).unwrap(),after);
        assert_eq!(lib.mixed_records(scope).unwrap(),source);
    }
}
