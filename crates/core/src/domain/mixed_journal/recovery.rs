//! Explicit metadata salvage from immutable archived evidence. No automatic
//! promotion of old facts, history, physical assets or trust authority.
use super::{MixedOperation,CatalogEnvelope,CATALOG_ENVELOPE_SCHEMA,decode_mixed,encode_mixed,replay_mixed};
use crate::{catalog::{CatalogEvent,CatalogFact,EntityId,EntityKind,Fields,LocalCatalogCommand,catalog_command_digest},
    history::{Scope,OpId,MAX_JOURNAL_RECORDS}};
use sha2::{Digest,Sha256};
use std::collections::{BTreeMap,BTreeSet};
use uuid::Uuid;

pub const MAX_RECOVERY_SELECTIONS:usize=64;
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct RecoveryCandidate{
    pub creation:OpId,
    pub entity:EntityId,
    pub parent_creation:Option<OpId>,
    /// Original seed, NOT the latest values. Other facts remain in archive.
    pub seed:Fields,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct RecoveryPreview{
    pub source:Scope,
    pub evidence_digest:[u8;32],
    pub record_count:usize,
    pub candidates:Vec<RecoveryCandidate>,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct RecoverySelection{
    pub source_creation:OpId,
    pub target:EntityId,
    pub request:Uuid,
    /// Explicit complete seed, omissions are intentional; no implicit copy.
    pub fields:Fields,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct RecoveryPlan{
    pub source:Scope,
    pub evidence_digest:[u8;32],
    pub target:Scope,
    /// Ordered explicitly: Work before its Edition. One selection per source
    /// creation; two competing creations can be recovered as separate works.
    pub selections:Vec<RecoverySelection>,
}

type Result<T>=std::result::Result<T,&'static str>;

// Input is canonical checked SQL order. Hash every record, not just selected
// seeds, so any added/changed evidence invalidates a reviewed plan.
pub(crate) fn preview_records(source:Scope,records:&[Vec<u8>])->Result<RecoveryPreview>{
    if records.len()>MAX_JOURNAL_RECORDS{return Err("too many recovery records");}
    let mut h=Sha256::new();h.update(b"HomeLibrary/recovery-evidence/v1");
    h.update(source.library.as_bytes());h.update(source.epoch.as_bytes());
    h.update((records.len() as u32).to_be_bytes());
    let mut candidates=Vec::new();let mut last=None;
    for record in records{
        let op=decode_mixed(source,record).map_err(|_|"invalid recovery evidence")?;
        let id=op.id();
        if last.is_some_and(|previous|previous>=id){return Err("noncanonical recovery inventory");}
        last=Some(id);
        h.update((record.len() as u32).to_be_bytes());h.update(record);
        if let MixedOperation::Catalog(c)=op
            && let CatalogEvent::Create{entity,parent,fields}=c.fact.event{
            candidates.push(RecoveryCandidate{creation:id,entity,parent_creation:parent,seed:fields});
        }
    }
    Ok(RecoveryPreview{source,evidence_digest:h.finalize().into(),record_count:records.len(),candidates})
}

// A domain-separated digest binds all local intent and ordering. The existing
// catalog receipt stores this fingerprint, never a digest of a plain Create.
pub(crate) fn recovery_plan_digest(plan:&RecoveryPlan)->Result<[u8;32]>{
    if plan.source.library.is_nil()||plan.source.epoch.is_nil()||plan.target.library.is_nil()||
        plan.target.epoch.is_nil()||plan.source.library==plan.target.library||
        plan.selections.is_empty()||plan.selections.len()>MAX_RECOVERY_SELECTIONS{
        return Err("invalid recovery scope or selection count");
    }
    let mut sources=BTreeSet::new();let mut targets=BTreeSet::new();let mut requests=BTreeSet::new();
    let mut h=Sha256::new();h.update(b"HomeLibrary/recovery-plan/v1");
    for scope in [plan.source,plan.target]{h.update(scope.library.as_bytes());h.update(scope.epoch.as_bytes());}
    h.update(plan.evidence_digest);h.update((plan.selections.len() as u32).to_be_bytes());
    for s in &plan.selections{
        if s.target.id.is_nil()||s.request.is_nil()||s.source_creation.origin.is_nil()||
            s.source_creation.seq==0||!sources.insert(s.source_creation)||!targets.insert(s.target)||
            !requests.insert(s.request){return Err("invalid or duplicate recovery selection");}
        h.update(s.source_creation.origin.as_bytes());h.update(s.source_creation.seq.to_be_bytes());
        h.update(s.request.as_bytes());
        // Reuse stable command encoding for entity and exact seed, but never
        // interpret this synthetic command as validated parent context.
        h.update(catalog_command_digest(plan.target,&LocalCatalogCommand::Create{
            entity:s.target,parent:None,fields:s.fields.clone()}).map_err(|_|"recovery seed exceeds bounds")?);
    }
    Ok(h.finalize().into())
}

type PreparedRecovery=(CatalogEnvelope,Vec<u8>,[u8;32]);
pub(crate) fn prepare_recovery(preview:&RecoveryPreview,plan:&RecoveryPlan,origin:Uuid)
    ->Result<Vec<PreparedRecovery>>{
    let digest=recovery_plan_digest(plan)?;
    if preview.source!=plan.source||preview.evidence_digest!=plan.evidence_digest{
        return Err("stale recovery evidence");
    }
    let candidates=preview.candidates.iter().map(|c|(c.creation,c)).collect::<BTreeMap<_,_>>();
    let old_ids=preview.candidates.iter().map(|c|c.entity.id).collect::<BTreeSet<_>>();
    let mut mapped=BTreeMap::<OpId,(EntityId,OpId)>::new();let mut result=Vec::new();
    for (index,s) in plan.selections.iter().enumerate(){
        let c=candidates.get(&s.source_creation).ok_or("source is not a creation fact")?;
        if c.entity.kind!=s.target.kind||old_ids.contains(&s.target.id){
            return Err("recovery requires a fresh identity of the same kind");
        }
        let parent=match (c.entity.kind,c.parent_creation){
            (EntityKind::Work,None)=>None,
            (EntityKind::Edition,Some(p))=>{
                let (entity,id)=mapped.get(&p).ok_or("select exact parent creation first")?;
                if entity.kind!=EntityKind::Work{return Err("recovery parent is not a work");}
                Some(*id)
            }
            _=>return Err("invalid source parent"),
        };
        let id=OpId{origin,seq:index as u64+1};
        let envelope=CatalogEnvelope{schema:CATALOG_ENVELOPE_SCHEMA,
            fact:CatalogFact{scope:plan.target,id,event:CatalogEvent::Create{
                entity:s.target,parent,fields:s.fields.clone()}},delivery:BTreeMap::new()};
        let record=encode_mixed(&MixedOperation::Catalog(envelope.clone())).map_err(|_|"invalid recovery seed")?;
        let mut h=Sha256::new();h.update(b"HomeLibrary/recovery-receipt/v1");h.update(digest);
        h.update((index as u32).to_be_bytes());
        result.push((envelope,record,h.finalize().into()));
        mapped.insert(s.source_creation,(s.target,id));
    }
    let state=replay_mixed(plan.target,result.iter().map(|(op,_,_)|MixedOperation::Catalog(op.clone())))
        .map_err(|_|"recovery projection failed")?;
    if !state.is_complete()||state.accepted().len()!=result.len(){return Err("recovery projection incomplete");}
    Ok(result)
}
