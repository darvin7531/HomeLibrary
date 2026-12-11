//! Shared bibliographic edits reuse the signed catalog, not a second journal.
//! A review token covers exact visible field versions and values, including
//! concurrent alternatives. No wall-clock winner or automatic local overwrite.
use super::{Library,enrollment::ledger_error};
use crate::{Error,Result,catalog::{EntityId,EntityKind,Field,Value,FieldPatch,EditTarget,LocalCatalogCommand,CatalogEvent,FieldVersions,MAX_METADATA_TEXT_BYTES},
 mixed_journal::{MixedOperation,decode_mixed},replication::{EnrollmentAnchor,DeviceId},local_media::MediaMetadata,storage::local_media::LocalIndex,media::MediaFormat};
use ed25519_dalek::SigningKey;
use sha2::{Sha256,Digest};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct SharedMetadata{
 pub token:[u8;32],
 pub titles:Vec<String>,pub authors:Vec<String>,pub descriptions:Vec<String>,
}
impl SharedMetadata{
 pub fn conflicted(&self)->bool{[&self.titles,&self.authors,&self.descriptions].iter().any(|a|a.len()!=1)}
 pub fn values(&self,revision:u64)->Result<MediaMetadata>{
  if self.conflicted(){return Err(bad("resolve shared metadata alternatives first"));}
  MediaMetadata{title:self.titles[0].clone(),author:self.authors[0].clone(),description:self.descriptions[0].clone(),revision}.checked()
 }
}
fn bad(s:&str)->Error{Error::Invalid(format!("shared metadata: {s}"))}
struct Review{target:EditTarget,versions:FieldVersions,metadata:SharedMetadata}
impl Library{
 fn metadata_review(&self,anchor:&EnrollmentAnchor,id:Uuid)->Result<Review>{
  // Require signed visible edition and verify its parent work's exact
  // accepted facts. Unsigned local reference edits cannot become shared.
  self.asset_creation(anchor,id)?;
  let state=self.mixed_replay(anchor.scope())?;
  let catalog=state.catalog().ok_or_else(||bad("catalog incomplete"))?;
  let entity=catalog.entities.get(&EntityId{kind:EntityKind::Edition,id}).and_then(|v|v.parent).ok_or_else(||bad("work missing"))?;
  let work=catalog.entities.get(&entity).ok_or_else(||bad("work missing"))?;
  let generation=work.visible_generation().ok_or_else(||bad("work not visible"))?;
  let ledger=self.enrollment_ledger(anchor.clone())?;
  let mut digest=Sha256::new();
  digest.update(b"HomeLibrary/shared-metadata-review/v1\0");
  digest.update(id.as_bytes());digest.update(entity.id.as_bytes());
  digest.update(generation.origin.as_bytes());digest.update(generation.seq.to_be_bytes());
  for (opid,op) in state.accepted(){
   let MixedOperation::Catalog(c)=op else{continue};
   let key=match &c.fact.event{
    CatalogEvent::Create{entity,..}|CatalogEvent::Patch{entity,..}|CatalogEvent::Delete{entity,..}|CatalogEvent::NewGeneration{entity,..}=>*entity,
   };
   if key!=entity{continue;}
   let page=ledger.signed_page(opid.origin,opid.seq-1,1).map_err(ledger_error)?;
   let proof=page.first().ok_or_else(||bad("missing signed work fact"))?;
   if decode_mixed(anchor.scope(),&proof.record).map_err(|e|Error::Integrity(e.to_string()))?!=*op{return Err(bad("work signature binding mismatch"));}
   digest.update(opid.origin.as_bytes());digest.update(opid.seq.to_be_bytes());digest.update(proof.signature);
  }
  let view=work.generations.get(&generation).ok_or_else(||bad("generation missing"))?;
  let alternatives=|field:Field|->Result<Vec<String>>{
   let Some(f)=view.fields.get(&field)else{return Ok(vec![String::new()]);};
   let mut out=Vec::new();
   for value in f.alternatives.keys(){match value{
    Some(Value::Text(s))=>out.push(s.clone()),
    None=>out.push(String::new()),
    _=>return Err(bad("unexpected value type")),
   }}
   if out.is_empty(){out.push(String::new());}Ok(out)
  };
  Ok(Review{target:EditTarget{entity,generation,parent_generation:None},versions:view.field_versions(),
   metadata:SharedMetadata{token:digest.finalize().into(),titles:alternatives(Field::Title)?,authors:alternatives(Field::Author)?,descriptions:alternatives(Field::Description)?}})
 }
 pub fn shared_metadata(&self,anchor:EnrollmentAnchor,id:Uuid)->Result<SharedMetadata>{
  Ok(self.metadata_review(&anchor,id)?.metadata)
 }
 /// All enrolled devices can edit; concurrent valid changes remain explicit
 /// alternatives until a user reviews and resolves them.
 pub fn patch_shared_metadata(&mut self,anchor:EnrollmentAnchor,device:DeviceId,key:&SigningKey,id:Uuid,expected:[u8;32],desired:MediaMetadata)->Result<SharedMetadata>{
  let local=Uuid::parse_str(&self.identity()?.origin_id).map_err(|_|bad("local origin"))?;
  if !self.enrollment_members(anchor.clone())?.iter().any(|e|e.context.device==device&&e.context.origin==local&&e.context.device_key==key.verifying_key().to_bytes()){return Err(bad("not local enrolled signer"));}
  let desired=desired.checked()?;
  let current=self.metadata_review(&anchor,id)?;
  if current.metadata.token!=expected{return Err(bad("review changed; refresh before saving"));}
  let mut fields=BTreeMap::new();
  for (field,value,old) in [(Field::Title,desired.title,&current.metadata.titles),(Field::Author,desired.author,&current.metadata.authors),(Field::Description,desired.description,&current.metadata.descriptions)]{
   if value.len()>MAX_METADATA_TEXT_BYTES{return Err(bad("field exceeds shared byte limit"));}
   if old.len()==1&&old[0]==value{continue;}
   fields.insert(field,FieldPatch{value:if value.is_empty(){None}else{Some(Value::Text(value))},observed:current.versions.get(&field).cloned().unwrap_or_default()});
  }
  if !fields.is_empty(){
   self.append_signed_catalog(anchor.clone(),device,key,Uuid::new_v4(),&LocalCatalogCommand::Patch{target:current.target,fields})?;
  }
  self.shared_metadata(anchor,id)
 }
 /// Explicit copy into a generic local reader index. No automatic overwrite
 /// of locally edited metadata and no change to file identity/checkpoints.
 pub fn apply_shared_metadata(&self,anchor:EnrollmentAnchor,id:Uuid,expected:[u8;32],local_revision:u64)->Result<MediaMetadata>{
  let m=self.asset_manifest(anchor.clone(),id)?;
  if m.format==MediaFormat::Txt{return Err(bad("TXT physical metadata remains separate"));}
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  let mut index=LocalIndex::open(&self.root)?;let local=index.get(id)?;
  if local.hash!=m.hash||local.bytes!=m.size||local.format!=m.format{return Err(bad("local file identity mismatch"));}
  let review=self.shared_metadata(anchor,id)?;
  if review.token!=expected{return Err(bad("shared metadata changed; refresh"));}
  index.save_metadata(id,review.values(local_revision)?)
 }
}
