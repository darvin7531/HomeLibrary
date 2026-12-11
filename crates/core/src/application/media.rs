use super::{Library,enrollment::ledger_error};
use crate::{Error,Result,history::OpId,catalog::{EntityId,EntityKind,CatalogEvent},mixed_journal::{MixedOperation,decode_mixed},
 replication::{EnrollmentAnchor,DeviceId},media::{AssetManifest,AssetProgress,MediaFormat},storage::media::MediaStore};
use ed25519_dalek::{SigningKey,Signer,Signature,VerifyingKey};
use std::path::Path;
use uuid::Uuid;
impl Library{
 fn media_store(&self)->Result<MediaStore>{MediaStore::open(&self.root,self.disk_policy)}
 pub(super) fn asset_creation(&self,anchor:&EnrollmentAnchor,edition:Uuid)->Result<(OpId,DeviceId,[u8;32])>{
  let scope=anchor.scope();let ledger=self.enrollment_ledger(anchor.clone())?;let state=self.mixed_replay(scope)?;
  let view=state.catalog().ok_or_else(||Error::Invalid("catalog incomplete".into()))?;
  let entity=EntityId{kind:EntityKind::Edition,id:edition};
  let creation=view.entities.get(&entity).filter(|e|e.visible_generation().is_some()).ok_or_else(||Error::NotFound("visible edition".into()))?.creation;
  let page=ledger.signed_page(creation.origin,creation.seq-1,1).map_err(ledger_error)?;
  let proof=page.first().ok_or_else(||Error::NotFound("signed edition creation".into()))?;
  let op=decode_mixed(scope,&proof.record).map_err(|e|Error::Integrity(e.to_string()))?;
  if state.accepted().get(&creation)!=Some(&op)||!matches!(&op,MixedOperation::Catalog(e) if matches!(&e.fact.event,CatalogEvent::Create{entity:key,..} if *key==entity)){
   return Err(Error::Invalid("asset requires accepted signed edition creation".into()));}
  let a=ledger.members().map_err(ledger_error)?.into_iter().find(|e|e.context.device==proof.author&&e.context.origin==creation.origin)
   .ok_or_else(||Error::Invalid("unknown edition author".into()))?;Ok((creation,proof.author,a.context.device_key))
 }
 fn verify_asset(&self,anchor:&EnrollmentAnchor,m:&AssetManifest)->Result<()>{
  let (creation,author,key)=self.asset_creation(anchor,m.edition)?;
  if m.scope!=anchor.scope()||m.authority!=anchor.authority()||m.creation!=creation||m.author!=author{return Err(Error::Invalid("asset context mismatch".into()));}
  VerifyingKey::from_bytes(&key).map_err(|_|Error::Invalid("asset key".into()))?.verify_strict(&m.message()?,&Signature::from_bytes(&m.signature))
   .map_err(|_|Error::Invalid("asset signature".into()))
 }
 /// Advertise only locally available assets for currently visible signed editions.
 pub fn asset_page(&self,anchor:EnrollmentAnchor,after:Uuid,limit:usize)->Result<crate::media::AssetPage>{
  if !(1..=crate::media::ASSET_PAGE_LIMIT).contains(&limit){return Err(Error::Invalid("asset page limit".into()));}
  self.enrollment_ledger(anchor.clone())?;
  let state=self.mixed_replay(anchor.scope())?;
  let catalog=state.catalog().ok_or_else(||Error::Invalid("catalog incomplete".into()))?;
  let store=self.media_store()?;let mut manifests=Vec::new();
  for (key,view) in &catalog.entities{
   if key.kind!=EntityKind::Edition||key.id<=after||view.visible_generation().is_none(){continue;}
   if let Some(m)=store.get(key.id)?{
    self.verify_asset(&anchor,&m)?;
    if store.available(&m)?{manifests.push(m);}
    if manifests.len()==limit{break;}
   }
  }
  Ok(crate::media::AssetPage{manifests})
 }
 pub fn import_asset(&mut self,anchor:EnrollmentAnchor,device:DeviceId,key:&SigningKey,edition:Uuid,format:MediaFormat,path:&Path)->Result<AssetManifest>{
  let (creation,author,pubkey)=self.asset_creation(&anchor,edition)?;
  let local=Uuid::parse_str(&self.identity()?.origin_id).map_err(|_|Error::Integrity("local origin".into()))?;
  if author!=device||creation.origin!=local||pubkey!=key.verifying_key().to_bytes(){return Err(Error::Invalid("only local edition creator may declare asset".into()));}
  let store=self.media_store()?;let (t,size,hash)=store.stage(path)?;
  let mut m=AssetManifest{scope:anchor.scope(),authority:anchor.authority(),author,creation,edition,size,hash,format,signature:[0;64]};
  m.signature=key.sign(&m.message()?).to_bytes();self.verify_asset(&anchor,&m)?;store.remember(&m)?;store.publish(&m,t)?;Ok(m)
 }
 pub fn asset_manifest(&self,anchor:EnrollmentAnchor,edition:Uuid)->Result<AssetManifest>{
  let m=self.media_store()?.get(edition)?.ok_or_else(||Error::NotFound("asset manifest".into()))?;self.verify_asset(&anchor,&m)?;Ok(m)
 }
 pub fn remember_asset(&self,anchor:EnrollmentAnchor,m:AssetManifest)->Result<AssetProgress>{
  self.verify_asset(&anchor,&m)?;let s=self.media_store()?;s.remember(&m)?;s.progress(&m)
 }
 pub fn asset_progress(&self,anchor:EnrollmentAnchor,edition:Uuid)->Result<AssetProgress>{
  let m=self.asset_manifest(anchor,edition)?;self.media_store()?.progress(&m)
 }
 pub fn append_asset_range(&self,anchor:EnrollmentAnchor,edition:Uuid,offset:u64,data:&[u8])->Result<u64>{
  let m=self.asset_manifest(anchor,edition)?;self.media_store()?.append(&m,offset,data)
 }
 pub fn finish_asset(&self,anchor:EnrollmentAnchor,edition:Uuid)->Result<AssetProgress>{
  let m=self.asset_manifest(anchor,edition)?;self.media_store()?.finish(&m)
 }
 pub fn asset_range(&self,anchor:EnrollmentAnchor,edition:Uuid,offset:u64,len:usize)->Result<Vec<u8>>{
  let m=self.asset_manifest(anchor,edition)?;self.media_store()?.read(&m,offset,len)
 }
}


use crate::{catalog::{Field,Value,LocalCatalogCommand,ParentContext,MAX_METADATA_TEXT_BYTES},local_media::LocalMedia,storage::local_media::LocalIndex,media::{SharedMediaEntry,SharedMediaPage}};
use sha2::{Digest,Sha256};
use std::collections::BTreeMap;

// Stable, domain-separated local publication IDs, so exact retry cannot
// allocate a second work or a second edition for the same local item.
fn publication_id(id:Uuid,tag:&[u8])->Uuid{
 let mut h=Sha256::new();h.update(b"HomeLibrary/local-media-publication/v1\0");h.update(tag);h.update(id.as_bytes());
 let mut bytes=[0;16];bytes.copy_from_slice(&h.finalize()[..16]);bytes[6]=(bytes[6]&15)|0x80;bytes[8]=(bytes[8]&63)|0x80;Uuid::from_bytes(bytes)
}
impl Library{
 /// Only accepted, signed creation facts are used for this initial
 /// bibliographic snapshot, never unsigned changes in the projection.
 fn signed_create(&self,anchor:&EnrollmentAnchor,entity:EntityId)->Result<Option<(OpId,DeviceId,crate::catalog::Fields)>>{
  let state=self.mixed_replay(anchor.scope())?;
  let Some(catalog)=state.catalog()else{return Err(Error::Invalid("catalog incomplete".into()));};
  let Some(view)=catalog.entities.get(&entity)else{return Ok(None);};
  if view.visible_generation().is_none(){return Err(Error::Invalid("shared identity is hidden or conflicted".into()));}
  let creation=view.creation;
  let ledger=self.enrollment_ledger(anchor.clone())?;
  let page=ledger.signed_page(creation.origin,creation.seq-1,1).map_err(ledger_error)?;
  let proof=page.first().ok_or_else(||Error::Integrity("missing signed catalog creation".into()))?;
  let op=decode_mixed(anchor.scope(),&proof.record).map_err(|e|Error::Integrity(e.to_string()))?;
  if state.accepted().get(&creation)!=Some(&op){return Err(Error::Integrity("catalog creation not accepted".into()));}
  if let MixedOperation::Catalog(e)=op{
   if let CatalogEvent::Create{entity:key,fields,..}=e.fact.event{
    if key==entity{return Ok(Some((creation,proof.author,fields)));}
   }
  }
  Err(Error::Integrity("catalog creation mismatch".into()))
 }
 pub fn publish_local_media(&mut self,anchor:EnrollmentAnchor,device:DeviceId,key:&SigningKey,id:Uuid)->Result<AssetManifest>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  let index=LocalIndex::open(&self.root)?;let item=index.get(id)?;let metadata=index.metadata(id)?;
  if item.format==MediaFormat::Txt{return Err(Error::Invalid("use TXT publication flow".into()));}
  let store=self.media_store()?;store.verified_local(&item.hash,item.bytes)?;
  self.publish_verified_media(anchor,device,key,&item,metadata)
 }
 /// Publish a legacy physical TXT edition through the same file manifest
 /// path as binary media, without creating an artificial reading run.
 pub fn publish_local_txt(&mut self,anchor:EnrollmentAnchor,device:DeviceId,key:&SigningKey,id:Uuid)->Result<AssetManifest>{
  let book=self.db.get(&id.to_string())?;
  if !(1..=crate::transfer::MAX_SHARED_TXT_BYTES).contains(&(book.bytes as u64)){return Err(Error::Invalid("TXT transfer size limit".into()));}
  let local=Uuid::parse_str(&self.identity()?.origin_id).map_err(|_|Error::Integrity("local origin".into()))?;
  if !self.enrollment_ledger(anchor.clone())?.members().map_err(ledger_error)?.iter().any(|e|e.context.device==device&&e.context.origin==local&&e.context.device_key==key.verifying_key().to_bytes()){
   return Err(Error::Invalid("not the enrolled local signer".into()));
  }
  let text=self.cas.read_text(&book.hash,book.bytes)?;
  let hash:[u8;32]=Sha256::digest(text.as_bytes()).into();
  let item=LocalMedia{id,title:book.title.clone(),format:MediaFormat::Txt,hash,bytes:text.len() as u64,position_ms:0,revision:0};
  let metadata=crate::local_media::MediaMetadata{title:book.title,author:String::new(),description:String::new(),revision:0};
  // Legacy TXT CAS is separately managed. Bounded verified staging into
  // generic CAS, never move/remove original bytes or alter its checkpoint.
  let store=self.media_store()?;
  let (staged,size,staged_hash)=store.stage(&self.root.join("objects").join(&book.hash))?;
  if size!=item.bytes||staged_hash!=hash{return Err(Error::Integrity("TXT changed during staging".into()));}
  store.publish_local(&hash,size,staged)?;
  self.publish_verified_media(anchor,device,key,&item,metadata)
 }
 fn publish_verified_media(&mut self,anchor:EnrollmentAnchor,device:DeviceId,key:&SigningKey,item:&LocalMedia,metadata:crate::local_media::MediaMetadata)->Result<AssetManifest>{
  let id=item.id;let store=self.media_store()?;
  let local=Uuid::parse_str(&self.identity()?.origin_id).map_err(|_|Error::Integrity("local origin".into()))?;
  let ledger=self.enrollment_ledger(anchor.clone())?;
  if !ledger.members().map_err(ledger_error)?.iter().any(|e|e.context.device==device&&e.context.origin==local&&e.context.device_key==key.verifying_key().to_bytes()){
   return Err(Error::Invalid("not the enrolled local signer".into()));
  }
  if let Some(m)=store.get(id)?{
   self.verify_asset(&anchor,&m)?;
   if m.author!=device||m.hash!=item.hash||m.size!=item.bytes||m.format!=item.format{return Err(Error::Integrity("published asset differs from local media".into()));}
   return Ok(m);
  }
  let work=EntityId{kind:EntityKind::Work,id:publication_id(id,b"work")};
  let edition=EntityId{kind:EntityKind::Edition,id};
  let generation=if let Some((creation,author,_))=self.signed_create(&anchor,work)?{
   if author!=device||creation.origin!=local{return Err(Error::Integrity("publication work collision".into()));}creation
  }else{
   let mut fields=BTreeMap::new();
   for (field,value) in [(Field::Title,metadata.title),(Field::Author,metadata.author),(Field::Description,metadata.description)]{
    if value.len()>MAX_METADATA_TEXT_BYTES{return Err(Error::Invalid("shared metadata exceeds 4096 bytes per field".into()));}
    if !value.is_empty(){fields.insert(field,Value::Text(value));}
   }
   let p=self.append_signed_catalog(anchor.clone(),device,key,publication_id(id,b"work-request"),&LocalCatalogCommand::Create{entity:work,parent:None,fields})?;
   decode_mixed(anchor.scope(),&p.record).map_err(|e|Error::Integrity(e.to_string()))?.id()
  };
  if self.signed_create(&anchor,edition)?.is_none(){
   self.append_signed_catalog(anchor.clone(),device,key,publication_id(id,b"edition-request"),&LocalCatalogCommand::Create{
    entity:edition,parent:Some(ParentContext{work,generation}),fields:BTreeMap::new()})?;
  }
  let state=self.mixed_replay(anchor.scope())?;
  let v=state.catalog().and_then(|c|c.entities.get(&edition)).ok_or_else(||Error::Integrity("edition not accepted".into()))?;
  if v.parent!=Some(work){return Err(Error::Integrity("publication edition parent collision".into()));}
  let (creation,author,pubkey)=self.asset_creation(&anchor,id)?;
  if author!=device||creation.origin!=local||pubkey!=key.verifying_key().to_bytes(){return Err(Error::Invalid("publication edition ownership mismatch".into()));}
  let mut m=AssetManifest{scope:anchor.scope(),authority:anchor.authority(),author,creation,edition:id,size:item.bytes,hash:item.hash,format:item.format,signature:[0;64]};
  m.signature=key.sign(&m.message()?).to_bytes();self.verify_asset(&anchor,&m)?;store.remember(&m)?;Ok(m)
 }
 pub fn shared_media_page(&self,anchor:EnrollmentAnchor,after:Uuid,limit:usize)->Result<SharedMediaPage>{
  if !(1..=32).contains(&limit){return Err(Error::Invalid("shared media page limit".into()));}
  self.enrollment_ledger(anchor.clone())?;
  let state=self.mixed_replay(anchor.scope())?;
  let catalog=state.catalog().ok_or_else(||Error::Invalid("catalog incomplete".into()))?;
  let store=self.media_store()?;
  let index=if self.root.join("local-media.db").try_exists()?{Some(LocalIndex::open(&self.root)?)}else{None};
  let mut items=Vec::new();
  for (entity,view) in &catalog.entities{
   if entity.kind!=EntityKind::Edition||entity.id<=after||view.visible_generation().is_none(){continue;}
   self.asset_creation(&anchor,entity.id)?;
   let parent=view.parent.ok_or_else(||Error::Integrity("edition parent missing".into()))?;
   let (_,_,fields)=self.signed_create(&anchor,parent)?.ok_or_else(||Error::Integrity("work missing".into()))?;
   let field=|f:Field|match fields.get(&f){Some(Value::Text(t))=>t.clone(),_=>String::new()};
   let initial_title=field(Field::Title);if initial_title.trim().is_empty(){return Err(Error::Invalid("shared title missing".into()));}
   let shared=self.shared_metadata(anchor.clone(),entity.id)?;
   let resolved=shared.values(0).ok();
   let (title,author)=resolved.as_ref().map(|m|(m.title.clone(),m.author.clone())).unwrap_or_else(||(initial_title,field(Field::Author)));
   let mut item=SharedMediaEntry{edition:entity.id,title,author,format:None,bytes:None,available:false,local:false,metadata_conflict:resolved.is_none()};
   if let Some(m)=store.get(entity.id)?{
    self.verify_asset(&anchor,&m)?;
    item.format=Some(m.format);item.bytes=Some(m.size);item.available=store.available(&m)?;
    if m.format==MediaFormat::Txt{
     let hash=hash_string(&m.hash);
     item.local=self.db.manifest_txt_present(m.edition,m.size as i64,&hash)?;
    }else if let Some(index)=&index{
     item.local=index.by_hash(&m.hash,m.format)?.is_some_and(|x|x.id==m.edition&&x.bytes==m.size);
    }
   }
   items.push(item);if items.len()>limit{break;}
  }
  let next=if items.len()>limit{items.pop();items.last().map(|x|x.edition)}else{None};Ok(SharedMediaPage{items,next})
 }
 /// Explicit attach to the native reader index after verified download.
 /// Same ID and bytes are idempotent; hash/ID collisions never overwrite.
 pub fn attach_shared_media(&self,anchor:EnrollmentAnchor,id:Uuid)->Result<LocalMedia>{
  let m=self.asset_manifest(anchor.clone(),id)?;
  if m.format==MediaFormat::Txt{return Err(Error::Invalid("TXT uses a separate reader path".into()));}
  let store=self.media_store()?;store.verified_local(&m.hash,m.size)?;
  let state=self.mixed_replay(anchor.scope())?;
  let work=state.catalog().and_then(|c|c.entities.get(&EntityId{kind:EntityKind::Edition,id})).and_then(|e|e.parent).ok_or_else(||Error::Integrity("edition work missing".into()))?;
  let (_,_,fields)=self.signed_create(&anchor,work)?.ok_or_else(||Error::Integrity("work missing".into()))?;
  let Some(Value::Text(title))=fields.get(&Field::Title)else{return Err(Error::Invalid("shared title missing".into()));};
  let mut index=LocalIndex::open(&self.root)?;
  if let Some(old)=index.by_hash(&m.hash,m.format)?{
   if old.id!=id||old.bytes!=m.size{return Err(Error::Invalid("same content already imported with another local ID".into()));}return Ok(old);
  }
  let field=|f:Field|match fields.get(&f){Some(Value::Text(t))=>t.clone(),_=>String::new()};
  let shared=self.shared_metadata(anchor.clone(),id)?;
  let metadata=if let Ok(current)=shared.values(0){current}else{
   // A concurrent edit does not prevent reading a verified file.
   // Preserve the initial signed snapshot until explicit resolution.
   crate::local_media::MediaMetadata{title:title.clone(),author:field(Field::Author),description:field(Field::Description),revision:0}.checked()?
  };
  let item=LocalMedia{id,title:metadata.title.clone(),format:m.format,hash:m.hash,bytes:m.size,position_ms:0,revision:0};
  index.insert_shared(&item,metadata)?;Ok(item)
 }
}

fn hash_string(hash:&[u8;32])->String{hash.iter().map(|b|format!("{b:02x}")).collect()}
impl Library{
 /// Attach only a verified bounded UTF-8 manifest to the original TXT
 /// reader/physical catalog. No forged local signed author or run.
 pub fn attach_manifest_txt(&mut self,anchor:EnrollmentAnchor,id:Uuid)->Result<crate::Book>{
  let m=self.asset_manifest(anchor.clone(),id)?;
  if m.format!=MediaFormat::Txt||m.size>crate::transfer::MAX_SHARED_TXT_BYTES{return Err(Error::Invalid("not a supported TXT manifest".into()));}
  let hash=hash_string(&m.hash);
  let store=self.media_store()?;let path=store.verified_local(&m.hash,m.size)?;
  // Use the CAS's own checked publisher to revalidate length/hash/UTF-8.
  use std::io::Read;
  let mut data=Vec::new();std::fs::File::open(path)?.take(m.size+1).read_to_end(&mut data)?;
  let state=self.mixed_replay(anchor.scope())?;
  let work=state.catalog().and_then(|c|c.entities.get(&EntityId{kind:EntityKind::Edition,id})).and_then(|e|e.parent).ok_or_else(||Error::Integrity("edition work missing".into()))?;
  let (_,_,fields)=self.signed_create(&anchor,work)?.ok_or_else(||Error::Integrity("work missing".into()))?;
  let Some(Value::Text(title))=fields.get(&Field::Title)else{return Err(Error::Invalid("shared title missing".into()));};
  self.db.check_manifest_txt(id,m.size as i64,&hash)?;
  self.cas.publish_download(&hash,m.size as i64,&data)?;
  self.db.attach_manifest_txt(id,work.id,title,m.size as i64,&hash)
 }
}

impl Library{
 /// Attach only after the manifest and complete file are verified. Returns
 /// whether a new local reader entry was created, never replaces one.
 pub fn auto_attach_asset(&mut self,anchor:EnrollmentAnchor,id:Uuid)->Result<bool>{
  let m=self.asset_manifest(anchor.clone(),id)?;
  if m.format==MediaFormat::Txt{
   if self.db.manifest_txt_present(id,m.size as i64,&hash_string(&m.hash))?{
    self.cas.read_text(&hash_string(&m.hash),m.size as i64)?;return Ok(false);
   }
   self.attach_manifest_txt(anchor,id)?;return Ok(true);
  }
  if self.root.join("local-media.db").try_exists()?{
   let index=LocalIndex::open(&self.root)?;
   if let Some(old)=index.by_hash(&m.hash,m.format)?{
    if old.id!=id||old.bytes!=m.size{return Err(Error::Invalid("same content already imported with another local ID".into()));}
    self.media_store()?.verified_local(&m.hash,m.size)?;return Ok(false);
   }
  }
  self.attach_shared_media(anchor,id)?;Ok(true)
 }
}


/// Native autosave intent, produced only after a successful local checkpoint.
/// Not a remote resume or a coverage statement.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum ProgressIntent{
 Txt{revision:i64},
 Media(crate::media_bookmark::MediaPosition),
}
impl ProgressIntent{
 pub fn revision(self)->u64{match self{Self::Txt{revision}=>revision.max(0) as u64,Self::Media(p)=>p.revision}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum AutoProgressResult{Published,NotShared,Superseded}
impl Library{
 /// Skip ordinary private files rather than implicitly publishing them.
 /// Compare the actual durable revision before signing, under the owner.
 pub fn auto_publish_progress(&mut self,anchor:EnrollmentAnchor,device:DeviceId,key:&SigningKey,id:Uuid,intent:ProgressIntent)->Result<AutoProgressResult>{
  if !self.root.join("media/manifests").try_exists()?||self.media_store()?.get(id)?.is_none(){return Ok(AutoProgressResult::NotShared);}
  let m=self.asset_manifest(anchor.clone(),id)?;
  match intent{
   ProgressIntent::Txt{revision}=>{
    if m.format!=MediaFormat::Txt{return Err(Error::Invalid("automatic TXT position format mismatch".into()));}
    if self.resume(&id.to_string())?.revision!=revision{return Ok(AutoProgressResult::Superseded);}
    self.publish_txt_bookmark(anchor,device,key,id)?;
   }
   ProgressIntent::Media(observed)=>{
    if self.media_position(anchor.clone(),id,observed.coordinate)?!=observed{return Ok(AutoProgressResult::Superseded);}
    self.publish_media_bookmark(anchor,device,key,id,observed)?;
   }
  }
  Ok(AutoProgressResult::Published)
 }
}
