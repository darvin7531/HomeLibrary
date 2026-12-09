//! Stable local request fingerprint, not a replicated event or signature.
//! Keep v1 tags/widths unchanged across upgrades; no Debug/serde encoding.
use super::{LocalCatalogCommand, EntityId, EntityKind, Field, Value, Fields,
    GenerationContext, MAX_METADATA_TEXT_BYTES, MAX_CATALOG_FACTS};
use crate::history::{OpId,Scope};
use sha2::{Digest,Sha256};
use std::collections::BTreeSet;
use thiserror::Error;

/// Local intent includes reviewed metadata versions which are not on wire.
pub const MAX_CATALOG_COMMAND_BYTES:usize=512*1024;
#[derive(Debug,Clone,Copy,PartialEq,Eq,Error)]
pub enum CatalogCommandDigestError {
    #[error("catalog command fingerprint exceeds bounded size")]
    Capacity,
    #[error("invalid catalog command scope")]
    Scope,
}
type Result<T>=std::result::Result<T,CatalogCommandDigestError>;
struct Writer{hash:Sha256,bytes:usize}
impl Writer{
    fn put(&mut self,bytes:&[u8])->Result<()>{
        if bytes.len()>MAX_CATALOG_COMMAND_BYTES.saturating_sub(self.bytes){
            return Err(CatalogCommandDigestError::Capacity);
        }
        self.bytes+=bytes.len();self.hash.update(bytes);Ok(())
    }
    fn tag(&mut self,tag:u8)->Result<()>{self.put(&[tag])}
    fn count(&mut self,n:usize)->Result<()>{
        if n>MAX_CATALOG_FACTS{return Err(CatalogCommandDigestError::Capacity);}
        self.put(&(n as u32).to_be_bytes())
    }
    fn id(&mut self,id:OpId)->Result<()>{
        self.put(id.origin.as_bytes())?;self.put(&id.seq.to_be_bytes())
    }
    fn optional_id(&mut self,id:Option<OpId>)->Result<()>{
        match id{None=>self.tag(0),Some(id)=>{self.tag(1)?;self.id(id)}}
    }
    fn ids(&mut self,ids:&BTreeSet<OpId>)->Result<()>{
        self.count(ids.len())?;for id in ids{self.id(*id)?;}Ok(())
    }
    fn entity(&mut self,id:EntityId)->Result<()>{
        self.tag(match id.kind{EntityKind::Work=>1,EntityKind::Edition=>2})?;
        self.put(id.id.as_bytes())
    }
    fn field(&mut self,field:Field)->Result<()>{
        self.tag(match field{Field::Title=>1,Field::Author=>2,Field::Series=>3,
            Field::Volume=>4,Field::Description=>5,Field::CoverHash=>6})
    }
    fn value(&mut self,value:&Value)->Result<()>{
        match value{
            Value::Text(text)=>{
                if text.len()>MAX_METADATA_TEXT_BYTES{return Err(CatalogCommandDigestError::Capacity);}
                self.tag(1)?;self.put(&(text.len() as u32).to_be_bytes())?;self.put(text.as_bytes())
            }
            Value::CoverHash(hash)=>{self.tag(2)?;self.put(hash)}
        }
    }
    fn fields(&mut self,fields:&Fields)->Result<()>{
        self.count(fields.len())?;for (field,value) in fields{self.field(*field)?;self.value(value)?;}Ok(())
    }
    fn context(&mut self,expected:&GenerationContext)->Result<()>{
        self.ids(&expected.heads)?;self.ids(&expected.deletes)
    }
}

/// Digest exact typed command, including all local preconditions. Structural
/// and semantic admission still requires current-state command preparation.
/// Sorted maps/sets, explicit option tags and lengths avoid concatenation
/// ambiguity; scope included to prevent accidental reuse across libraries.
pub fn catalog_command_digest(scope:Scope,command:&LocalCatalogCommand)->Result<[u8;32]>{
    if scope.library.is_nil()||scope.epoch.is_nil(){return Err(CatalogCommandDigestError::Scope);}
    let mut w=Writer{hash:Sha256::new(),bytes:0};
    w.put(b"HomeLibrary/catalog-command/v1")?;
    w.put(scope.library.as_bytes())?;w.put(scope.epoch.as_bytes())?;
    match command{
        LocalCatalogCommand::Create{entity,parent,fields}=>{
            w.tag(1)?;w.entity(*entity)?;
            match parent{None=>w.tag(0)?,Some(p)=>{w.tag(1)?;w.entity(p.work)?;w.id(p.generation)?;}}
            w.fields(fields)?;
        }
        LocalCatalogCommand::Patch{target,fields}=>{
            w.tag(2)?;w.entity(target.entity)?;w.id(target.generation)?;w.optional_id(target.parent_generation)?;
            w.count(fields.len())?;
            for (field,patch) in fields{
                w.field(*field)?;
                match &patch.value{None=>w.tag(0)?,Some(value)=>{w.tag(1)?;w.value(value)?;}}
                w.ids(&patch.observed)?;
            }
        }
        LocalCatalogCommand::Delete{target,expected}=>{
            w.tag(3)?;w.entity(target.entity)?;w.id(target.generation)?;w.optional_id(target.parent_generation)?;
            w.context(expected)?;
        }
        LocalCatalogCommand::RestoreOrResolve{entity,parent_generation,expected,source,reviewed_versions,fields}=>{
            w.tag(4)?;w.entity(*entity)?;w.optional_id(*parent_generation)?;w.context(expected)?;w.id(*source)?;
            w.count(reviewed_versions.len())?;
            for (generation,versions) in reviewed_versions{
                w.id(*generation)?;w.count(versions.len())?;
                for (field,ids) in versions{w.field(*field)?;w.ids(ids)?;}
            }
            w.fields(fields)?;
        }
    }
    Ok(w.hash.finalize().into())
}
