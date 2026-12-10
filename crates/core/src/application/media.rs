use super::{Library,enrollment::ledger_error};
use crate::{Error,Result,history::OpId,catalog::{EntityId,EntityKind,CatalogEvent},mixed_journal::{MixedOperation,decode_mixed},
 replication::{EnrollmentAnchor,DeviceId},media::{AssetManifest,AssetProgress,MediaFormat},storage::media::MediaStore};
use ed25519_dalek::{SigningKey,Signer,Signature,VerifyingKey};
use std::path::Path;
use uuid::Uuid;
impl Library{
 fn media_store(&self)->Result<MediaStore>{MediaStore::open(&self.root,self.disk_policy)}
 fn asset_creation(&self,anchor:&EnrollmentAnchor,edition:Uuid)->Result<(OpId,DeviceId,[u8;32])>{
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
