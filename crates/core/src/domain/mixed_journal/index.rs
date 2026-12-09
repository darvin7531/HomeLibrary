//! Shadow facts, not accepted facts. Include pending and rejected evidence.
use super::{MixedOperation,MixedError,replay::validate};
use crate::{catalog::{CatalogEvent,EntityKind},history::{Event,OpId,Scope}};
use std::collections::{BTreeMap,BTreeSet};
use uuid::Uuid;

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct JournalIndexReport{
    pub scope:Scope,
    pub source_digest:[u8;32],
    pub records:usize,
    pub encoded_bytes:usize,
    pub value_bytes:usize,
    pub catalog_edges:usize,
    pub required_edges:usize,
    pub catalog_records:usize,
    /// Reference budget, not semantic acceptance.
    pub fits_replay_budget:bool,
    pub index_bytes:u64,
}

/// Conservative invalidation candidates, NOT accepted facts or a new frontier.
/// Includes all newly indexed facts, their existing competing creations,
/// and the transitive reverse dependency closure of both.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct JournalIndexUpdate{
    pub report:JournalIndexReport,
    pub inserted:usize,
    pub affected:BTreeSet<OpId>,
}

pub(crate) struct IndexedFact{
    pub id:OpId,
    // Stable derived format v1 tags, not wire schema tags.
    pub tag:i64,
    pub entity:Option<(i64,Uuid)>,
    pub run:Option<OpId>,
    pub run_uuid:Option<Uuid>,
    pub value_bytes:usize,
    pub catalog_edges:usize,
    /// Bit 1 semantic, bit 2 transport; distinct union, no double count.
    pub edges:BTreeMap<OpId,i64>,
}
impl IndexedFact{
    pub fn derive(scope:Scope,op:&MixedOperation)->Result<Self,MixedError>{
        let value_bytes=validate(scope,op)?;
        let id=op.id();
        let (tag,entity,run,run_uuid,semantic,delivery)=match op{
            MixedOperation::History(h)=>{
                let (tag,run,run_uuid)=match &h.event{
                    Event::RunStarted{run,..}=>(1,id,Some(*run)),
                    Event::PositionRecorded{run_start,..}=>(2,*run_start,None),
                    Event::TraversalRecorded{run_start,..}=>(3,*run_start,None),
                    Event::ResumeChosen{run_start,..}=>(4,*run_start,None),
                    Event::SharedResumeChosen{runs,..}=>(5,*runs.first().expect("validated shared class"),None),
                };
                (tag,None,Some(run),run_uuid,h.event.semantic_dependencies().collect::<BTreeSet<_>>(),&h.delivery)
            }
            MixedOperation::Catalog(c)=>{
                let (tag,entity)=match &c.fact.event{
                    CatalogEvent::Create{entity,..}=>(11,entity),
                    CatalogEvent::Patch{entity,..}=>(12,entity),
                    CatalogEvent::Delete{entity,..}=>(13,entity),
                    CatalogEvent::NewGeneration{entity,..}=>(14,entity),
                };
                let kind=match entity.kind{EntityKind::Work=>1,EntityKind::Edition=>2};
                (tag,Some((kind,entity.id)),None,None,c.fact.event.dependencies(),&c.delivery)
            }
        };
        let catalog_edges=if entity.is_some(){semantic.len()}else{0};
        let mut edges=BTreeMap::new();
        for dep in semantic{edges.insert(dep,1);}
        let predecessor=(id.seq>1).then(||OpId{origin:id.origin,seq:id.seq-1});
        for dep in predecessor.into_iter().chain(delivery.iter().map(|(origin,seq)|OpId{origin:*origin,seq:*seq})){
            *edges.entry(dep).or_insert(0)|=2;
        }
        if edges.keys().copied().ne(op.required()){
            return Err(MixedError::Capacity); // derivation/reference contract mismatch
        }
        Ok(Self{id,tag,entity,run,run_uuid,value_bytes,catalog_edges,edges})
    }
}
