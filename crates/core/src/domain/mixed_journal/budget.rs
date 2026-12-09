//! One resource contract for replay and durable scope admission.
//! Callers must deduplicate immutable operation identities first.
use super::{model::*,replay::validate};
use crate::{catalog::{MAX_CATALOG_EDGES,MAX_CATALOG_VALUE_BYTES,MAX_CATALOG_FACTS},history::Scope};

#[derive(Default)]
pub(crate) struct ReplayBudget{
    records:usize,
    catalog_records:usize,
    value_bytes:usize,
    catalog_edges:usize,
    mixed_edges:usize,
    has_catalog:bool,
}
impl ReplayBudget{
    pub(crate) fn has_catalog(&self)->bool{self.has_catalog}
    pub(crate) fn totals(&self)->(usize,usize,usize,usize,bool){
        (self.records,self.value_bytes,self.catalog_edges,self.mixed_edges,self.has_catalog)
    }
    pub(crate) fn include(&mut self,scope:Scope,op:&MixedOperation)->Result<(),MixedError>{
        let size=validate(scope,op)?;
        self.add_validated(op,size)
    }
    pub(super) fn add_validated(&mut self,op:&MixedOperation,size:usize)->Result<(),MixedError>{
        self.records+=1;
        self.value_bytes+=size;
        self.mixed_edges+=op.required().len();
        if let MixedOperation::Catalog(c)=op{
            self.has_catalog=true;
            self.catalog_records+=1;
            self.catalog_edges+=c.fact.event.dependencies().len();
        }
        // History-only inputs retain the original legacy scheduler's limits.
        // Transitioning to mixed mode must fit both graph budgets, including
        // earlier history dependencies and all pending/rejected catalog facts.
        if self.records>MAX_MIXED_OPERATIONS||self.catalog_records>MAX_CATALOG_FACTS||self.value_bytes>MAX_CATALOG_VALUE_BYTES||
            self.catalog_edges>MAX_CATALOG_EDGES||
            (self.has_catalog&&self.mixed_edges>MAX_MIXED_EDGES){
            return Err(MixedError::Capacity);
        }
        Ok(())
    }
}
