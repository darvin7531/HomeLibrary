//! Experimental shadow incremental admission. No durable or current-state
//! authority. Full reference parity is mandatory before publishing a result.
use super::{model::*,replay::{validate,replay_mixed},budget::ReplayBudget,JournalIndexUpdate,encode_mixed};
use crate::{catalog::{CatalogReducer,CatalogEvent,CatalogError,EntityId},
    history::{self,OpId,Operation,Scope}};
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
    /// Previously accepted catalog facts replayed only to seed the reducer.
    pub reseeded_catalog:usize,
    pub retracted:BTreeSet<OpId>,
    pub newly_accepted:BTreeSet<OpId>,
}

/// In-memory, bounded, single-scope experimental session. Retains the full
/// immutable typed inventory and previous reference-checked outcome. Do not
/// persist as authority. A failed refresh leaves the previous session intact.
pub struct ShadowReplay{
    scope:Scope,
    evidence:Facts,
    state:MixedReplay,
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

// Rehydrate the existing catalog reducer from the unaffected accepted
// subset in semantic topological order. It has no inverse operation yet.
// No unaffected history semantics are rerun.
fn seed_catalog(accepted:&Facts)->Result<(CatalogReducer,usize)>{
    let mut pending=BTreeMap::new();let mut reverse=Graph::new();let mut ready=BTreeSet::new();
    for (id,op) in accepted{
        if let MixedOperation::Catalog(c)=op{
            let deps=c.fact.event.dependencies();
            for d in &deps{
                if !matches!(accepted.get(d),Some(MixedOperation::Catalog(_))){
                    return Err(ShadowReplayError::Parity("unaffected catalog prerequisite missing"));
                }
                reverse.entry(*d).or_default().insert(*id);
            }
            if deps.is_empty(){ready.insert(*id);}
            pending.insert(*id,deps.len());
        }
    }
    let count=pending.len();let mut reducer=CatalogReducer::default();
    while let Some(id)=ready.pop_first(){
        pending.remove(&id);
        let Some(MixedOperation::Catalog(c))=accepted.get(&id)else{
            return Err(ShadowReplayError::Parity("catalog seed identity"));
        };
        reducer.apply(c.fact.clone()).map_err(MixedError::from)?;
        if let Some(waiters)=reverse.remove(&id){
            for next in waiters{
                let n=pending.get_mut(&next).ok_or(ShadowReplayError::Parity("catalog seed waiter"))?;
                *n-=1;if *n==0{ready.insert(next);}
            }
        }
    }
    if !pending.is_empty(){return Err(ShadowReplayError::Parity("catalog seed cycle"));}
    Ok((reducer,count))
}

fn digest(scope:Scope,facts:&Facts)->Result<[u8;32]>{
    let mut h=Sha256::new();h.update(b"HomeLibrary/derived-index/v1");
    h.update(scope.library.as_bytes());h.update(scope.epoch.as_bytes());
    for (id,op) in facts{
        let bytes=encode_mixed(op).map_err(|_|ShadowReplayError::IndexMismatch)?;
        h.update(id.origin.as_bytes());h.update(id.seq.to_be_bytes());
        h.update((bytes.len() as u32).to_be_bytes());h.update(Sha256::digest(&bytes));
    }
    Ok(h.finalize().into())
}

impl ShadowReplay{
    pub fn bootstrap(scope:Scope,input:impl IntoIterator<Item=MixedOperation>)->Result<Self>{
        let evidence=collect(scope,input)?;
        let state=replay_mixed(scope,evidence.values().cloned())?;
        Ok(Self{scope,evidence,state})
    }
    pub fn scope(&self)->Scope{self.scope}
    /// Reference-checked diagnostic state at the last successful snapshot.
    /// It is not necessarily current after further source changes.
    pub fn state(&self)->&MixedReplay{&self.state}
    pub fn refresh(&mut self,input:impl IntoIterator<Item=MixedOperation>)->Result<ShadowReplayUpdate>{
        self.refresh_inner(input,None)
    }
    /// Require independent sidecar delta parity as well as reference replay.
    /// A stale/forged report cannot grant acceptance or skip validation.
    pub fn refresh_indexed(&mut self,input:impl IntoIterator<Item=MixedOperation>,index:&JournalIndexUpdate)
        ->Result<ShadowReplayUpdate>{self.refresh_inner(input,Some(index))}
    fn refresh_inner(&mut self,input:impl IntoIterator<Item=MixedOperation>,index:Option<&JournalIndexUpdate>)
        ->Result<ShadowReplayUpdate>{
        let facts=collect(self.scope,input)?;
        for (id,old) in &self.evidence{
            if facts.get(id)!=Some(old){return Err(ShadowReplayError::SourceChanged(*id));}
        }
        let new=facts.keys().filter(|id|!self.evidence.contains_key(id)).copied().collect::<BTreeSet<_>>();
        let inserted=new.len();
        let (reverse,mut creations)=graphs(&facts);
        let mut roots=new.clone();
        // An arrival may introduce a collision even when its own predecessor
        // is missing. Invalidate all creations of that entity, not just new.
        for ids in creations.values(){
            if ids.iter().any(|id|new.contains(id)){roots.extend(ids);}
        }
        let affected=closure(roots,&reverse);
        if let Some(index)=index{
            if index.report.scope!=self.scope||!index.report.fits_replay_budget||
                index.report.records!=facts.len()||index.inserted!=inserted||index.affected!=affected||
                index.report.source_digest!=digest(self.scope,&facts)?{
                return Err(ShadowReplayError::IndexMismatch);
            }
        }
        if inserted==0{
            return Ok(ShadowReplayUpdate{inserted,affected,evaluated:0,reseeded_catalog:0,
                retracted:BTreeSet::new(),newly_accepted:BTreeSet::new()});
        }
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
        let (mut reducer,reseeded_catalog)=seed_catalog(&accepted)?;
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
                        }else{match reducer.apply(c.fact.clone()){
                            Ok(())=>Ok(()),Err(e @ CatalogError::Invalid(..))=>Err(MixedRejection::Catalog(e)),
                            Err(e)=>return Err(MixedError::from(e).into()),
                        }}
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
        let candidate=MixedReplay{accepted,frontier,rejected,pending,catalog:reducer.finish(),collisions};
        // Drop graph/history copies before running independent reference.
        drop(reverse);drop(history_facts);
        let reference=replay_mixed(self.scope,facts.values().cloned())?;
        if candidate!=reference{return Err(ShadowReplayError::Parity("complete mixed result differs"));}
        let retracted=self.state.accepted.keys().filter(|id|!candidate.accepted.contains_key(id)).copied().collect();
        let newly_accepted=candidate.accepted.keys().filter(|id|!self.state.accepted.contains_key(id)).copied().collect();
        self.evidence=facts;self.state=candidate;
        Ok(ShadowReplayUpdate{inserted,affected,evaluated,reseeded_catalog,retracted,newly_accepted})
    }
}
