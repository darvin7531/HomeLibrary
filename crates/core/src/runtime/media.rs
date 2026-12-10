use super::{RuntimeHandle,Ticket,queue::Lane};
use crate::{Error,Result,replication::{EnrollmentAnchor,DeviceId},media::{AssetManifest,AssetProgress,MediaFormat,MEDIA_CHUNK}};
use ed25519_dalek::SigningKey;
use std::path::PathBuf;
use uuid::Uuid;
impl RuntimeHandle{
 pub fn asset_page(&self,anchor:EnrollmentAnchor,after:Uuid,limit:usize)->Result<Ticket<crate::media::AssetPage>>{
  if !(1..=crate::media::ASSET_PAGE_LIMIT).contains(&limit){return Err(Error::Invalid("asset page limit".into()));}
  self.submit(Lane::Bulk,move|lib|lib.asset_page(anchor,after,limit))
 }
 pub fn import_asset(&self,anchor:EnrollmentAnchor,device:DeviceId,key:SigningKey,edition:Uuid,format:MediaFormat,path:PathBuf)->Result<Ticket<AssetManifest>>{
  self.submit(Lane::Bulk,move|lib|lib.import_asset(anchor,device,&key,edition,format,&path))
 }
 pub fn asset_manifest(&self,anchor:EnrollmentAnchor,edition:Uuid)->Result<Ticket<AssetManifest>>{
  self.submit(Lane::Control,move|lib|lib.asset_manifest(anchor,edition))
 }
 pub fn remember_asset(&self,anchor:EnrollmentAnchor,m:AssetManifest)->Result<Ticket<AssetProgress>>{
  self.submit(Lane::Bulk,move|lib|lib.remember_asset(anchor,m))
 }
 pub fn asset_progress(&self,anchor:EnrollmentAnchor,edition:Uuid)->Result<Ticket<AssetProgress>>{
  self.submit(Lane::Bulk,move|lib|lib.asset_progress(anchor,edition))
 }
 pub fn append_asset_range(&self,anchor:EnrollmentAnchor,edition:Uuid,offset:u64,data:Vec<u8>)->Result<Ticket<u64>>{
  if data.is_empty()||data.len()>MEDIA_CHUNK{return Err(Error::Invalid("asset chunk size".into()));}
  self.submit(Lane::Bulk,move|lib|lib.append_asset_range(anchor,edition,offset,&data))
 }
 pub fn finish_asset(&self,anchor:EnrollmentAnchor,edition:Uuid)->Result<Ticket<AssetProgress>>{
  self.submit(Lane::Bulk,move|lib|lib.finish_asset(anchor,edition))
 }
 pub fn asset_range(&self,anchor:EnrollmentAnchor,edition:Uuid,offset:u64,len:usize)->Result<Ticket<Vec<u8>>>{
  if len==0||len>MEDIA_CHUNK{return Err(Error::Invalid("asset chunk size".into()));}
  self.submit(Lane::Bulk,move|lib|lib.asset_range(anchor,edition,offset,len))
 }
}
