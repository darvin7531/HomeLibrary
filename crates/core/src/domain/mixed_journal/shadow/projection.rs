//! Shadow-only exact-reference semantics and incremental materialization.
//! The existing reference reducer and current reader are not replaced.
use super::{Facts,Result,ShadowReplayError};
use crate::{catalog::{CatalogFact,CatalogEvent,CatalogError,EntityId,EntityKind,OwnVisibility,
    CatalogView,project_catalog},history::{self,Event,OpId,Operation,Scope,HistoryView,HistoryError,Recommendation},
    mixed_journal::{MixedOperation,MixedReplay,MixedError}};
use std::collections::{BTreeMap,BTreeSet};

fn fact(accepted:&Facts,id:OpId)->Option<&CatalogFact>{
    match accepted.get(&id){Some(MixedOperation::Catalog(c))=>Some(&c.fact),_=>None}
}

/// All semantic predicates depend on the exact immutable referenced facts,
/// not on the current field heads, visibility or arrival order. The caller
/// has already checked envelope shape, cross-domain references and collision
/// roots. Keep rejection reason order identical to the reference reducer.
pub(super) fn catalog_semantics(c:&CatalogFact,accepted:&Facts)->std::result::Result<(),CatalogError>{
    let entity=c.event.entity();
    let invalid=|why|CatalogError::Invalid(c.id,why);
    let generation=|id|fact(accepted,id).is_some_and(|f|f.event.entity()==entity&&
        matches!(f.event,CatalogEvent::Create{..}|CatalogEvent::NewGeneration{..}));
    match &c.event{
        CatalogEvent::Create{parent,..}=>{
            // All duplicate initial creations, including pending, are
            // handled by the global collision inventory before evaluation.
            if let Some(parent)=parent
                && !fact(accepted,*parent).is_some_and(|f|matches!(&f.event,
                    CatalogEvent::Create{entity,..} if entity.kind==EntityKind::Work)){
                return Err(invalid("parent is not a Work creation"));
            }
        }
        CatalogEvent::Patch{generation:g,fields,..}=>{
            if !generation(*g){return Err(invalid("patch target is not a generation of this entity"));}
            for (field,patch) in fields{
                for version in &patch.observed{
                    let valid=fact(accepted,*version).is_some_and(|f|{
                        if f.event.entity()!=entity{return false;}
                        match &f.event{
                            CatalogEvent::Create{fields,..}|CatalogEvent::NewGeneration{fields,..}=>
                                *version==*g&&fields.contains_key(field),
                            CatalogEvent::Patch{generation,fields,..}=>
                                *generation==*g&&fields.contains_key(field),
                            CatalogEvent::Delete{..}=>false,
                        }
                    });
                    if !valid{return Err(invalid("observed version is not in this field and generation"));}
                }
            }
        }
        CatalogEvent::Delete{generation:g,..}=>{
            if !generation(*g){return Err(invalid("delete target is not a generation of this entity"));}
        }
        CatalogEvent::NewGeneration{parents,acknowledged_deletes,source,..}=>{
            if !generation(*source)||!parents.iter().copied().all(generation){
                return Err(invalid("generation source or predecessor belongs to another entity or kind"));
            }
            if acknowledged_deletes.iter().any(|id|!fact(accepted,*id).is_some_and(|f|
                f.event.entity()==entity&&matches!(f.event,CatalogEvent::Delete{..}))){
                return Err(invalid("acknowledged fact is not a delete of this entity"));
            }
        }
    }
    Ok(())
}

pub(super) fn materialize(scope:Scope,old:&CatalogView,accepted:&Facts,dirty:&BTreeSet<EntityId>)
    ->Result<(CatalogView,usize,BTreeSet<EntityId>)>{
    // Scan IDs once, retain payload clones only for changed entities.
    // Never reconstruct from FieldView: it omits superseded versions.
    let mut groups=BTreeMap::<EntityId,Vec<CatalogFact>>::new();
    for op in accepted.values(){
        if let MixedOperation::Catalog(c)=op{
            let entity=c.fact.event.entity();
            if dirty.contains(&entity){groups.entry(entity).or_default().push(c.fact.clone());}
        }
    }
    let mut catalog=old.clone();let mut projected=0;
    for entity in dirty{
        let Some(mut group)=groups.remove(entity)else{
            catalog.entities.remove(entity);continue;
        };
        // An Edition has exactly one accepted Work creation prerequisite.
        // Include only that actual immutable parent, not a synthetic parent
        // or the parent's entire history. Global visibility is handled below.
        if entity.kind==EntityKind::Edition{
            let parent=group.iter().find_map(|f|match &f.event{
                CatalogEvent::Create{parent,..}=>*parent,_=>None,
            }).ok_or(ShadowReplayError::Parity("edition creation missing"))?;
            let parent=fact(accepted,parent).ok_or(ShadowReplayError::Parity("edition parent missing"))?;
            group.push(parent.clone());
        }
        projected+=group.len();
        let mut view=project_catalog(scope,group).map_err(MixedError::from)?;
        let entity_view=view.entities.remove(entity).ok_or(ShadowReplayError::Parity("changed entity missing"))?;
        catalog.entities.insert(*entity,entity_view);
    }
    // A Work deletion/restore can affect a child whose acceptance never
    // changed. Recompute just visibility flags, not its generations/fields.
    let visible=catalog.entities.iter().filter(|(id,v)|id.kind==EntityKind::Work&&
        matches!(v.own_visibility,OwnVisibility::Visible(_))).map(|(id,_)|*id).collect::<BTreeSet<_>>();
    let mut changed=BTreeSet::new();
    for (id,v) in &mut catalog.entities{
        v.hidden_by_parent=v.parent.is_some_and(|p|!visible.contains(&p));
        if old.entities.get(id).is_some_and(|prior|prior.hidden_by_parent!=v.hidden_by_parent){
            changed.insert(*id);
        }
    }
    Ok((catalog,projected,changed))
}

pub(super) fn run_key(op:&Operation)->OpId{
    match &op.event{
        Event::RunStarted{..}=>op.id,
        Event::PositionRecorded{run_start,..}|Event::TraversalRecorded{run_start,..}|
        Event::ResumeChosen{run_start,..}=>*run_start,
        Event::SharedResumeChosen{runs,..}=>*runs.first().expect("validated shared class"),
    }
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct RunIndex{
    members:BTreeMap<OpId,BTreeSet<OpId>>,
    reverse:BTreeMap<OpId,OpId>,
}
impl RunIndex{
    pub fn from_accepted(accepted:&Facts)->Self{
        let mut index=Self{members:BTreeMap::new(),reverse:BTreeMap::new()};
        for (id,op) in accepted{
            if let MixedOperation::History(h)=op{index.insert(*id,run_key(h));}
        }
        index
    }
    pub fn run_ids(&self)->impl Iterator<Item=OpId>+'_ {self.members.keys().copied()}
    fn insert(&mut self,id:OpId,run:OpId){
        self.members.entry(run).or_default().insert(id);self.reverse.insert(id,run);
    }
    pub fn updated(&self,accepted:&Facts,retracted:&BTreeSet<OpId>,added:&BTreeSet<OpId>)->Result<Self>{
        let mut next=self.clone();
        for id in retracted{
            if let Some(run)=next.reverse.remove(id){
                let ids=next.members.get_mut(&run).ok_or(ShadowReplayError::Parity("run bucket missing"))?;
                if !ids.remove(id){return Err(ShadowReplayError::Parity("run member missing"));}
                if ids.is_empty(){next.members.remove(&run);}
            }
        }
        for id in added{
            if let MixedOperation::History(h)=&accepted[id]{next.insert(*id,run_key(h));}
        }
        Ok(next)
    }
    pub fn history(&self,state:&MixedReplay,run:OpId)->std::result::Result<HistoryView,HistoryError>{
        match state.accepted.get(&run){
            Some(MixedOperation::History(h)) if matches!(h.event,Event::RunStarted{..})=>{},
            Some(MixedOperation::History(_))=>return Err(HistoryError::NotRun(run)),
            _=>return Err(HistoryError::UnknownRun(run)),
        }
        let accepted=self.members.get(&run).into_iter().flatten().filter_map(|id|match state.accepted.get(id){
            Some(MixedOperation::History(h))=>Some((*id,h.clone())),_=>None,
        }).collect();
        let state_history=history::Replay{accepted,frontier:BTreeMap::new(),rejected:BTreeMap::new(),pending:BTreeMap::new()};
        let mut view=history::project_history_from_replay(&state_history,run)?;
        if !state.is_complete(){view.recommendation=Recommendation::Incomplete;}
        Ok(view)
    }
}

// Reference partition is built from the independently replayed accepted
// inventory, NOT from the incremental RunIndex or the affected closure.
// Partition once, rather than copying all accepted history for every run.
// Projection remains the same reference function as MixedReplay::history.
pub(super) fn compare_history_batch(runs:&RunIndex,candidate:&MixedReplay,reference:&MixedReplay,
    requested:&BTreeSet<OpId>)->Result<(usize,usize)>{
    if requested.is_empty(){return Ok((0,0));}
    let mut partitions=BTreeMap::<OpId,BTreeMap<OpId,Operation>>::new();
    let mut scanned=0;let mut partitioned=0;
    for (id,op) in &reference.accepted{
        scanned+=1;
        let MixedOperation::History(h)=op else{continue};
        let run=match &h.event{
            Event::RunStarted{..}=>*id,
            Event::PositionRecorded{run_start,..}=>*run_start,
            Event::TraversalRecorded{run_start,..}=>*run_start,
            Event::ResumeChosen{run_start,..}=>*run_start,
            Event::SharedResumeChosen{runs,..}=>*runs.first().expect("validated shared class"),
        };
        if requested.contains(&run){
            partitions.entry(run).or_default().insert(*id,h.clone());
            partitioned+=1;
        }
    }
    for run in requested{
        let expected=match reference.accepted.get(run){
            Some(MixedOperation::History(h)) if matches!(h.event,Event::RunStarted{..})=>{
                let accepted=partitions.remove(run).ok_or(ShadowReplayError::Parity("reference run partition missing"))?;
                let state=history::Replay{accepted,frontier:BTreeMap::new(),rejected:BTreeMap::new(),pending:BTreeMap::new()};
                history::project_history_from_replay(&state,*run).map(|mut view|{
                    if !reference.is_complete(){view.recommendation=Recommendation::Incomplete;}
                    view
                })
            }
            Some(MixedOperation::History(_))=>Err(HistoryError::NotRun(*run)),
            _=>Err(HistoryError::UnknownRun(*run)),
        };
        if runs.history(candidate,*run)!=expected{
            return Err(ShadowReplayError::Parity("run projection differs"));
        }
    }
    Ok((scanned,partitioned))
}
