//! Diagnostic prefix cut. No result authorizes deleting or accepting facts.
use super::{IndexedFact, MixedOperation, MixedError, replay_mixed};
use crate::history::{Scope,OpId,MAX_INTEGER,MAX_JOURNAL_RECORDS};
use std::collections::{BTreeMap,BTreeSet};
use uuid::Uuid;

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct RetentionCut {
    pub scope:Scope,
    /// Explicit inclusive per-origin boundary; omitted origins retain all.
    pub through:BTreeMap<Uuid,u64>,
}
impl RetentionCut {
    pub(crate) fn validate(&self)->crate::Result<()>{
        if self.scope.library.is_nil()||self.scope.epoch.is_nil()
            ||self.through.len()>MAX_JOURNAL_RECORDS
            ||self.through.iter().any(|(origin,seq)|origin.is_nil()||!(1..=MAX_INTEGER).contains(seq)){
            return Err(crate::Error::Invalid("invalid retention cut".into()));
        }
        Ok(())
    }
    pub fn contains(&self,id:OpId)->bool{
        self.through.get(&id.origin).is_some_and(|seq|id.seq<=*seq)
    }
}

#[derive(Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord)]
pub enum RetentionPin { Request, CatalogBinding, Freeze, Draft, Producer, TxtLink }

/// Counts of distinct (dependent,required) pairs. Semantic and transport
/// counts may overlap; union is counted exactly once.
#[derive(Debug,Clone,Default,PartialEq,Eq)]
pub struct CutEdges {
    pub union:usize,
    pub semantic:usize,
    pub transport:usize,
}
impl CutEdges{
    fn add(&mut self,flags:i64){
        self.union+=1;
        self.semantic+=usize::from(flags&1!=0);
        self.transport+=usize::from(flags&2!=0);
    }
}

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct RetentionCutReport{
    pub cut:RetentionCut,
    /// Same canonical source fingerprint as retention_inventory for scope.
    pub source_digest:[u8;32],
    pub selected:BTreeSet<OpId>,
    pub selected_bytes:usize,
    /// Requested count minus stored selected rows for each origin; no
    /// enumeration of potentially billions of absent sequence slots.
    pub holes:BTreeMap<Uuid,u64>,
    pub stored_prefix:BTreeMap<Uuid,u64>,
    pub accepted_frontier:BTreeMap<Uuid,u64>,
    pub source_complete:bool,
    pub selected_pending:BTreeSet<OpId>,
    pub selected_rejected:BTreeSet<OpId>,
    pub selected_collision_blocked:BTreeSet<OpId>,
    /// Required targets outside the selected prefix (including absent).
    pub cut_to_tail:BTreeMap<OpId,CutEdges>,
    /// Selected targets still required by retained tail records.
    pub tail_to_cut:BTreeMap<OpId,CutEdges>,
    /// Dependencies absent in the whole source, keyed by required target.
    pub missing:BTreeMap<OpId,CutEdges>,
    pub pins:BTreeMap<OpId,BTreeSet<RetentionPin>>,
}
impl RetentionCutReport{
    /// Structural closure in the observed inventory only; does not prove
    /// safe compaction, semantic sufficiency, or stable peer acknowledgement.
    pub fn prefix_closed(&self)->bool{
        self.holes.is_empty()&&self.cut_to_tail.is_empty()
    }
    pub fn selected_accepted(&self)->bool{
        self.selected_pending.is_empty()&&self.selected_rejected.is_empty()
            &&self.selected_collision_blocked.is_empty()
    }
}

pub(crate) fn analyze(cut:RetentionCut,source_digest:[u8;32],
    inventory:BTreeMap<OpId,(MixedOperation,usize)>)
    ->Result<RetentionCutReport,MixedError>{
    let scope=cut.scope;
    let mut r=RetentionCutReport{cut,source_digest,selected:BTreeSet::new(),selected_bytes:0,
        holes:BTreeMap::new(),stored_prefix:BTreeMap::new(),accepted_frontier:BTreeMap::new(),
        source_complete:false,selected_pending:BTreeSet::new(),selected_rejected:BTreeSet::new(),
        selected_collision_blocked:BTreeSet::new(),cut_to_tail:BTreeMap::new(),
        tail_to_cut:BTreeMap::new(),missing:BTreeMap::new(),pins:BTreeMap::new()};
    let mut counts=BTreeMap::<Uuid,u64>::new();
    for (&id,(_,bytes)) in &inventory{
        let prefix=r.stored_prefix.entry(id.origin).or_default();
        if prefix.checked_add(1)==Some(id.seq){*prefix=id.seq;}
        if r.cut.contains(id){
            r.selected.insert(id);r.selected_bytes+=bytes;
            *counts.entry(id.origin).or_default()+=1;
        }
    }
    for (&origin,&seq) in &r.cut.through{
        let absent=seq-counts.get(&origin).copied().unwrap_or(0);
        if absent>0{r.holes.insert(origin,absent);}
    }
    for (&id,(op,_)) in &inventory{
        let f=IndexedFact::derive(scope,op)?;
        let selected=r.selected.contains(&id);
        for (dep,flags) in f.edges{
            if !inventory.contains_key(&dep){
                r.missing.entry(dep).or_default().add(flags);
            }
            if selected&&!r.selected.contains(&dep){
                r.cut_to_tail.entry(dep).or_default().add(flags);
            }else if !selected&&r.selected.contains(&dep){
                r.tail_to_cut.entry(dep).or_default().add(flags);
            }
        }
    }
    let state=replay_mixed(scope,inventory.into_values().map(|(op,_)|op))?;
    r.source_complete=state.is_complete();
    r.accepted_frontier=state.frontier().clone();
    r.selected_pending=r.selected.iter().filter(|id|state.pending().contains_key(id)).copied().collect();
    r.selected_rejected=r.selected.iter().filter(|id|state.rejected().contains_key(id)).copied().collect();
    if let Some(collision)=state.collision_report(){
        r.selected_collision_blocked=r.selected.intersection(collision.blocked()).copied().collect();
    }
    Ok(r)
}
