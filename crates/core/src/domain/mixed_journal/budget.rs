//! One resource contract for replay and durable scope admission.
//! Callers must deduplicate immutable operation identities first.
use super::{model::*,replay::validate};
use crate::{catalog::{MAX_CATALOG_EDGES,MAX_CATALOG_VALUE_BYTES,MAX_CATALOG_FACTS},history::{Scope,MAX_HISTORY_REQUIRED_EDGES}};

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
        // History-only inputs retain the v13 worst-case graph ceiling.
        // Transitioning to mixed mode must fit both graph budgets, including
        // earlier history dependencies and all pending/rejected catalog facts.
        if self.records>MAX_MIXED_OPERATIONS||self.catalog_records>MAX_CATALOG_FACTS||self.value_bytes>MAX_CATALOG_VALUE_BYTES||
            self.catalog_edges>MAX_CATALOG_EDGES||
            self.mixed_edges>if self.has_catalog{MAX_MIXED_EDGES}else{MAX_HISTORY_REQUIRED_EDGES}{
            return Err(MixedError::Capacity);
        }
        Ok(())
    }
}

#[cfg(all(test,feature="long-lived-journal"))]
mod tests{
    use super::*;
    use crate::{catalog::{CatalogEvent,CatalogFact,EntityId,EntityKind,Field,Value},
        history::{Event,OpId,Operation,RunKind,TextSpace,OP_SCHEMA}};
    use std::collections::BTreeMap;
    use uuid::Uuid;
    fn u(n:u128)->Uuid{Uuid::from_u128(n)}
    #[test]
    fn expanded_history_capacity_does_not_expand_catalog_fact_budget(){
        let scope=Scope{library:u(1),epoch:u(2)};
        let mut budget=ReplayBudget::default();
        let create=|seq:u64|MixedOperation::Catalog(CatalogEnvelope{
            schema:CATALOG_ENVELOPE_SCHEMA,delivery:BTreeMap::new(),
            fact:CatalogFact{scope,id:OpId{origin:u(99),seq},
                event:CatalogEvent::Create{entity:EntityId{kind:EntityKind::Work,id:u(1000+seq as u128)},
                    parent:None,fields:BTreeMap::from([(Field::Title,Value::Text("book".into()))])}}});
        for seq in 1..=MAX_CATALOG_FACTS as u64{
            budget.include(scope,&create(seq)).unwrap();
        }
        let history:MixedOperation=Operation{scope,id:OpId{origin:u(98),seq:1},schema:OP_SCHEMA,
            delivery:BTreeMap::new(),event:Event::RunStarted{profile:u(10),run:u(11),kind:RunKind::Initial,
                space:TextSpace{edition:u(12),resource_hash:[1;32],byte_len:100}}}.into();
        budget.include(scope,&history).unwrap();
        assert_eq!(budget.totals().0,MAX_CATALOG_FACTS+1);
        assert!(matches!(budget.include(scope,&create(MAX_CATALOG_FACTS as u64+1)),Err(MixedError::Capacity)));
    }
}
