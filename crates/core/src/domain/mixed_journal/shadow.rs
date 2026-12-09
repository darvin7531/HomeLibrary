//! Experimental shadow incremental admission. No durable or current-state
//! authority. Full reference parity is mandatory before publishing a result.
use super::{model::*,replay::{validate,replay_mixed},budget::ReplayBudget,JournalIndexUpdate,encode_mixed};
use crate::{catalog::{CatalogEvent,EntityId},
    history::{self,OpId,Operation,Scope,HistoryView,HistoryError}};
mod projection;
mod revision;
use projection::{RunIndex,materialize,catalog_semantics,run_key,compare_history_batch};
use std::time::{Duration,Instant};
use sha2::{Digest,Sha256};
use std::collections::{BTreeMap,BTreeSet,VecDeque};
use thiserror::Error;

#[derive(Debug,Clone,PartialEq,Eq,Error)]
pub enum ShadowReplayError{
    #[error(transparent)]
    Replay(#[from] MixedError),
    #[error("old immutable source record changed or disappeared: {0:?}")]
    SourceChanged(OpId),
    #[error("shadow reference parity failure: {0}")]
    Parity(&'static str),
    #[error("shadow sidecar update does not match source and invalidation set")]
    IndexMismatch,
}
type Result<T>=std::result::Result<T,ShadowReplayError>;
type Facts=BTreeMap<OpId,MixedOperation>;
type Graph=BTreeMap<OpId,BTreeSet<OpId>>;
type Creations=BTreeMap<EntityId,BTreeSet<OpId>>;

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ShadowReplayUpdate{
    pub inserted:usize,
    /// Includes pending and rejected operations, not just accepted ones.
    pub affected:BTreeSet<OpId>,
    /// Affected ready operations whose semantics were evaluated or collided.
    pub evaluated:usize,
    /// Compatibility metric: no whole-catalog reseed in this implementation.
    pub reseeded_catalog:usize,
    /// Entities with a changed accepted fact inventory, including removal.
    pub rebuilt_entities:BTreeSet<EntityId>,
    /// Accepted catalog facts applied in rebuilt entity reducers (including
    /// any explicit parent creation used to seed an Edition).
    pub projected_catalog_facts:usize,
    /// Surviving editions whose parent visibility flag changed.
    pub parent_visibility_changed:BTreeSet<EntityId>,
    /// Runs whose accepted fact inventory changed. Global completeness is
    /// separate: even unrelated runs may lose automatic recommendation.
    pub changed_runs:BTreeSet<OpId>,
    pub retracted:BTreeSet<OpId>,
    pub newly_accepted:BTreeSet<OpId>,
}

/// Measurements of the last successful diagnostic refresh, not an SLA.
/// Timings exclude storage reads and the separate on-disk index update.
#[derive(Debug,Clone,Default)]
pub struct ShadowReplayProfile{
    pub source_validation:Duration,
    pub dependency_analysis:Duration,
    pub status_evaluation:Duration,
    pub entity_projection:Duration,
    pub reference_replay:Duration,
    pub history_parity:Duration,
    pub total:Duration,
    /// Number of exact run results compared (including removed runs).
    pub compared_runs:usize,
    /// Number of accepted mixed records visited during reference partitioning.
    pub reference_history_scanned:usize,
    /// Number of history facts copied into selected reference run partitions.
    pub reference_history_partitioned:usize,
}

/// In-memory, bounded, single-scope experimental session. Retains the full
/// immutable typed inventory and previous reference-checked outcome. Do not
/// persist as authority. A failed refresh leaves the previous session intact.
pub struct ShadowReplay{
    scope:Scope,
    evidence:Facts,
    state:MixedReplay,
    runs:RunIndex,
    last_profile:Option<ShadowReplayProfile>,
}
fn collect(scope:Scope,input:impl IntoIterator<Item=MixedOperation>)->Result<Facts>{
    if scope.library.is_nil()||scope.epoch.is_nil(){return Err(MixedError::InvalidScope.into());}
    let mut facts=Facts::new();let mut budget=ReplayBudget::default();
    for (n,op) in input.into_iter().enumerate(){
        if n>=MAX_MIXED_INPUT{return Err(MixedError::Capacity.into());}
        let size=validate(scope,&op)?;let id=op.id();
        if let Some(old)=facts.get(&id){
            if old!=&op{return Err(MixedError::Equivocation(id).into());}
            continue;
        }
        budget.add_validated(&op,size)?;
        facts.insert(id,op);
    }
    Ok(facts)
}
fn graphs(facts:&Facts)->(Graph,Creations){
    let mut reverse=Graph::new();let mut creations=Creations::new();
    for (id,op) in facts{
        for dep in op.required(){reverse.entry(dep).or_default().insert(*id);}
        if let MixedOperation::Catalog(c)=op
            && let CatalogEvent::Create{entity,..}=&c.fact.event{
            creations.entry(*entity).or_default().insert(*id);
        }
    }
    (reverse,creations)
}
fn closure(mut roots:BTreeSet<OpId>,reverse:&Graph)->BTreeSet<OpId>{
    let mut queue=roots.iter().copied().collect::<VecDeque<_>>();
    while let Some(id)=queue.pop_front(){
        if let Some(waiters)=reverse.get(&id){
            for waiter in waiters{
                if roots.insert(*waiter){queue.push_back(*waiter);}
            }
        }
    }
    roots
}

fn digest_and_size(scope:Scope,facts:&Facts)->Result<([u8;32],usize)>{
    let mut h=Sha256::new();h.update(b"HomeLibrary/derived-index/v1");
    h.update(scope.library.as_bytes());h.update(scope.epoch.as_bytes());
    let mut encoded_bytes=0usize;
    for (id,op) in facts{
        let bytes=encode_mixed(op).map_err(|_|ShadowReplayError::IndexMismatch)?;
        encoded_bytes=encoded_bytes.checked_add(bytes.len())
            .ok_or(ShadowReplayError::Parity("projection revision source size overflow"))?;
        h.update(id.origin.as_bytes());h.update(id.seq.to_be_bytes());
        h.update((bytes.len() as u32).to_be_bytes());h.update(Sha256::digest(&bytes));
    }
    Ok((h.finalize().into(),encoded_bytes))
}
fn digest(scope:Scope,facts:&Facts)->Result<[u8;32]>{
    digest_and_size(scope,facts).map(|(digest,_)|digest)
}

impl ShadowReplay{
    pub fn bootstrap(scope:Scope,input:impl IntoIterator<Item=MixedOperation>)->Result<Self>{
        let evidence=collect(scope,input)?;
        let state=replay_mixed(scope,evidence.values().cloned())?;
        let runs=RunIndex::from_accepted(&state.accepted);
        Ok(Self{scope,evidence,state,runs,last_profile:None})
    }
    pub fn scope(&self)->Scope{self.scope}
    /// A failed refresh does not overwrite the last successful measurement.
    pub fn last_profile(&self)->Option<&ShadowReplayProfile>{self.last_profile.as_ref()}
    /// Reference-checked diagnostic state at the last successful snapshot.
    /// It is not necessarily current after further source changes.
    pub fn state(&self)->&MixedReplay{&self.state}
    /// Project only this exact run's accepted facts; global incompleteness
    /// still suppresses automatic recommendations, even for an untouched run.
    pub fn history(&self,run_start:OpId)->std::result::Result<HistoryView,HistoryError>{
        self.runs.history(&self.state,run_start)
    }
    pub fn refresh(&mut self,input:impl IntoIterator<Item=MixedOperation>)->Result<ShadowReplayUpdate>{
        self.refresh_inner(input,None)
    }
    /// Require independent sidecar delta parity as well as reference replay.
    /// A stale/forged report cannot grant acceptance or skip validation.
    pub fn refresh_indexed(&mut self,input:impl IntoIterator<Item=MixedOperation>,index:&JournalIndexUpdate)
        ->Result<ShadowReplayUpdate>{self.refresh_inner(input,Some(index))}
    fn refresh_inner(&mut self,input:impl IntoIterator<Item=MixedOperation>,index:Option<&JournalIndexUpdate>)
        ->Result<ShadowReplayUpdate>{
        let total=Instant::now();let mut profile=ShadowReplayProfile::default();
        let phase=Instant::now();
        let facts=collect(self.scope,input)?;
        for (id,old) in &self.evidence{
            if facts.get(id)!=Some(old){return Err(ShadowReplayError::SourceChanged(*id));}
        }
        let new=facts.keys().filter(|id|!self.evidence.contains_key(id)).copied().collect::<BTreeSet<_>>();
        let inserted=new.len();
        profile.source_validation=phase.elapsed();let phase=Instant::now();
        let (reverse,mut creations)=graphs(&facts);
        let mut roots=new.clone();
        // An arrival may introduce a collision even when its own predecessor
        // is missing. Invalidate all creations of that entity, not just new.
        for ids in creations.values(){
            if ids.iter().any(|id|new.contains(id)){roots.extend(ids);}
        }
        let affected=closure(roots,&reverse);
        if let Some(index)=index
            && (index.report.scope!=self.scope||!index.report.fits_replay_budget||
                index.report.records!=facts.len()||index.inserted!=inserted||index.affected!=affected||
                index.report.source_digest!=digest(self.scope,&facts)?){
            return Err(ShadowReplayError::IndexMismatch);
        }
        profile.dependency_analysis=phase.elapsed();
        if inserted==0{
            profile.total=total.elapsed();self.last_profile=Some(profile);
            return Ok(ShadowReplayUpdate{inserted,affected,evaluated:0,reseeded_catalog:0,
                rebuilt_entities:BTreeSet::new(),projected_catalog_facts:0,parent_visibility_changed:BTreeSet::new(),
                changed_runs:BTreeSet::new(),retracted:BTreeSet::new(),newly_accepted:BTreeSet::new()});
        }
        let phase=Instant::now();
        creations.retain(|_,ids|ids.len()>1);
        let collision_roots=creations.iter().flat_map(|(entity,ids)|ids.iter().map(move |id|(*id,*entity)))
            .collect::<BTreeMap<_,_>>();
        let collisions=if creations.is_empty(){None}else{
            let blocked=closure(collision_roots.keys().copied().collect(),&reverse);
            Some(CollisionReport{creations,blocked})
        };
        let mut accepted=self.state.accepted.iter().filter(|(id,_)|!affected.contains(id))
            .map(|(id,op)|(*id,op.clone())).collect::<Facts>();
        let mut rejected=self.state.rejected.iter().filter(|(id,_)|!affected.contains(id))
            .map(|(id,r)|(*id,r.clone())).collect::<BTreeMap<_,_>>();
        let mut pending=self.state.pending.iter().filter(|(id,_)|!affected.contains(id))
            .map(|(id,deps)|(*id,deps.clone())).collect::<Graph>();
        // Reverse closure ensures preserved facts have no dependency on
        // an invalidated/new fact. An existing accepted/rejected status
        // is preserved only outside that closure.
        let mut history_facts=accepted.iter().filter_map(|(id,op)|match op{
            MixedOperation::History(h)=>Some((*id,h.clone())),_=>None,
        }).collect::<BTreeMap<OpId,Operation>>();
        let mut ready=BTreeSet::new();
        for id in &affected{
            let deps=facts[id].required().into_iter().filter(|d|!accepted.contains_key(d)).collect::<BTreeSet<_>>();
            if deps.is_empty(){ready.insert(*id);}
            pending.insert(*id,deps);
        }
        let mut evaluated=0;
        while let Some(id)=ready.pop_first(){
            pending.remove(&id);
            evaluated+=1;
            let op=&facts[&id];
            let verdict=if let Some(entity)=collision_roots.get(&id){
                Err(MixedRejection::CompetingCreation(*entity))
            }else{
                match op{
                    MixedOperation::History(h)=>{
                        if h.event.semantic_dependencies().any(|d|!history_facts.contains_key(&d)){
                            Err(MixedRejection::CrossDomainReference)
                        }else{history::history_semantics(h,&history_facts).map_err(MixedRejection::History)}
                    }
                    MixedOperation::Catalog(c)=>{
                        if c.fact.event.dependencies().iter().any(|d|!matches!(accepted.get(d),Some(MixedOperation::Catalog(_)))){
                            Err(MixedRejection::CrossDomainReference)
                        }else{catalog_semantics(&c.fact,&accepted).map_err(MixedRejection::Catalog)}
                    }
                }
            };
            if let Err(reason)=verdict{rejected.insert(id,reason);continue;}
            if let MixedOperation::History(h)=op{history_facts.insert(id,h.clone());}
            accepted.insert(id,op.clone());
            if let Some(waiters)=reverse.get(&id){
                for next in waiters{
                    if !affected.contains(next){return Err(ShadowReplayError::Parity("reverse closure incomplete"));}
                    let deps=pending.get_mut(next).ok_or(ShadowReplayError::Parity("missing affected waiter"))?;
                    deps.remove(&id);
                    if deps.is_empty(){ready.insert(*next);}
                }
            }
        }
        let mut frontier=BTreeMap::new();
        for id in accepted.keys(){frontier.insert(id.origin,id.seq);}
        let retracted=self.state.accepted.keys().filter(|id|!accepted.contains_key(id)).copied().collect::<BTreeSet<_>>();
        let newly_accepted=accepted.keys().filter(|id|!self.state.accepted.contains_key(id)).copied().collect::<BTreeSet<_>>();
        let mut rebuilt_entities=BTreeSet::new();let mut changed_runs=BTreeSet::new();
        for id in retracted.iter().chain(&newly_accepted){
            match &facts[id]{
                MixedOperation::Catalog(c)=>{rebuilt_entities.insert(c.fact.event.entity());}
                MixedOperation::History(h)=>{changed_runs.insert(run_key(h));}
            }
        }
        profile.status_evaluation=phase.elapsed();let phase=Instant::now();
        let (catalog,projected_catalog_facts,parent_visibility_changed)=
            materialize(self.scope,&self.state.catalog,&accepted,&rebuilt_entities)?;
        let runs=self.runs.updated(&accepted,&retracted,&newly_accepted)?;
        let candidate=MixedReplay{accepted,frontier,rejected,pending,catalog,collisions};
        // Drop graph/history copies before running independent reference.
        drop(reverse);drop(history_facts);
        profile.entity_projection=phase.elapsed();let phase=Instant::now();
        let reference=replay_mixed(self.scope,facts.values().cloned())?;
        if candidate!=reference{return Err(ShadowReplayError::Parity("complete mixed result differs"));}
        profile.reference_replay=phase.elapsed();let phase=Instant::now();
        if runs!=RunIndex::from_accepted(&reference.accepted){
            return Err(ShadowReplayError::Parity("run membership differs"));
        }
        // Completeness changes affect recommendations of even untouched runs.
        let mut compared=changed_runs.clone();
        if self.state.is_complete()!=candidate.is_complete(){
            compared.extend(runs.run_ids());
        }
        let (scanned,partitioned)=compare_history_batch(&runs,&candidate,&reference,&compared)?;
        profile.compared_runs=compared.len();
        profile.reference_history_scanned=scanned;
        profile.reference_history_partitioned=partitioned;
        profile.history_parity=phase.elapsed();
        self.evidence=facts;self.state=candidate;self.runs=runs;
        profile.total=total.elapsed();self.last_profile=Some(profile);
        Ok(ShadowReplayUpdate{inserted,affected,evaluated,reseeded_catalog:0,
            rebuilt_entities,projected_catalog_facts,parent_visibility_changed,changed_runs,retracted,newly_accepted})
    }
}
