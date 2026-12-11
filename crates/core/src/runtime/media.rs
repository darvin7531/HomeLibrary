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

impl RuntimeHandle{
 pub fn publish_local_media(&self,anchor:EnrollmentAnchor,device:DeviceId,seed:[u8;32],id:Uuid)->Result<Ticket<AssetManifest>>{
  let key=SigningKey::from_bytes(&seed);
  self.submit(Lane::Bulk,move|lib|lib.publish_local_media(anchor,device,&key,id))
 }
 pub fn shared_media_page(&self,anchor:EnrollmentAnchor,after:Uuid,limit:usize)->Result<Ticket<crate::media::SharedMediaPage>>{
  self.submit(Lane::Bulk,move|lib|lib.shared_media_page(anchor,after,limit))
 }
 pub fn attach_shared_media(&self,anchor:EnrollmentAnchor,id:Uuid)->Result<Ticket<crate::local_media::LocalMedia>>{
  self.submit(Lane::Bulk,move|lib|lib.attach_shared_media(anchor,id))
 }
}

impl RuntimeHandle{
 pub fn publish_local_txt(&self,anchor:EnrollmentAnchor,device:DeviceId,seed:[u8;32],id:Uuid)->Result<Ticket<AssetManifest>>{
  let key=SigningKey::from_bytes(&seed);
  self.submit(Lane::Bulk,move|lib|lib.publish_local_txt(anchor,device,&key,id))
 }
 pub fn attach_manifest_txt(&self,anchor:EnrollmentAnchor,id:Uuid)->Result<Ticket<crate::Book>>{
  self.submit(Lane::Bulk,move|lib|lib.attach_manifest_txt(anchor,id))
 }
}

impl RuntimeHandle{
 pub fn publish_txt_bookmark(&self,anchor:EnrollmentAnchor,device:DeviceId,seed:[u8;32],id:Uuid)->Result<Ticket<crate::TxtBookmark>>{
  let key=SigningKey::from_bytes(&seed);
  self.submit(Lane::Bulk,move|lib|lib.publish_txt_bookmark(anchor,device,&key,id))
 }
 pub fn txt_bookmarks(&self,anchor:EnrollmentAnchor,id:Uuid)->Result<Ticket<Vec<crate::TxtBookmark>>>{
  self.submit(Lane::Bulk,move|lib|lib.txt_bookmarks(anchor,id))
 }
 pub fn apply_txt_bookmark(&self,anchor:EnrollmentAnchor,id:Uuid,selected:crate::TxtBookmark,expected_revision:i64)->Result<Ticket<crate::Checkpoint>>{
  self.submit(Lane::Bulk,move|lib|lib.apply_txt_bookmark(anchor,id,selected,expected_revision))
 }
}

use crate::media_bookmark::{MediaCoordinate,MediaPosition,MediaBookmark,BookmarkReceipt,BOOKMARK_PAGE_LIMIT};
impl RuntimeHandle{
 pub fn media_position(&self,anchor:EnrollmentAnchor,id:Uuid,space:MediaCoordinate)->Result<Ticket<MediaPosition>>{
  self.submit(Lane::Bulk,move|lib|lib.media_position(anchor,id,space))
 }
 pub fn publish_media_bookmark(&self,anchor:EnrollmentAnchor,device:DeviceId,seed:[u8;32],id:Uuid,observed:MediaPosition)->Result<Ticket<MediaBookmark>>{
  let key=SigningKey::from_bytes(&seed);
  self.submit(Lane::Bulk,move|lib|lib.publish_media_bookmark(anchor,device,&key,id,observed))
 }
 pub fn receive_media_bookmarks(&self,anchor:EnrollmentAnchor,author:DeviceId,packets:Vec<MediaBookmark>)->Result<Ticket<BookmarkReceipt>>{
  if packets.is_empty()||packets.len()>BOOKMARK_PAGE_LIMIT{return Err(Error::Invalid("bookmark batch limit".into()));}
  self.submit(Lane::Bulk,move|lib|lib.receive_media_bookmarks(anchor,author,&packets))
 }
 pub fn media_bookmark_page(&self,anchor:EnrollmentAnchor,author:DeviceId,after:Uuid,limit:usize)->Result<Ticket<Vec<MediaBookmark>>>{
  self.submit(Lane::Bulk,move|lib|lib.media_bookmark_page(anchor,author,after,limit))
 }
 pub fn media_bookmarks(&self,anchor:EnrollmentAnchor,id:Uuid,space:MediaCoordinate)->Result<Ticket<Vec<MediaBookmark>>>{
  self.submit(Lane::Bulk,move|lib|lib.media_bookmarks(anchor,id,space))
 }
 pub fn apply_media_bookmark(&self,anchor:EnrollmentAnchor,id:Uuid,selected:MediaBookmark,observed:MediaPosition)->Result<Ticket<MediaPosition>>{
  self.submit(Lane::Bulk,move|lib|lib.apply_media_bookmark(anchor,id,selected,observed))
 }
}

impl RuntimeHandle{
 pub fn shared_metadata(&self,anchor:EnrollmentAnchor,id:Uuid)->Result<Ticket<crate::SharedMetadata>>{
  self.submit(Lane::Bulk,move|lib|lib.shared_metadata(anchor,id))
 }
 pub fn patch_shared_metadata(&self,anchor:EnrollmentAnchor,device:DeviceId,seed:[u8;32],id:Uuid,expected:[u8;32],desired:crate::local_media::MediaMetadata)->Result<Ticket<crate::SharedMetadata>>{
  let desired=desired.checked()?;let key=SigningKey::from_bytes(&seed);
  self.submit(Lane::Bulk,move|lib|lib.patch_shared_metadata(anchor,device,&key,id,expected,desired))
 }
 pub fn apply_shared_metadata(&self,anchor:EnrollmentAnchor,id:Uuid,expected:[u8;32],local_revision:u64)->Result<Ticket<crate::local_media::MediaMetadata>>{
  self.submit(Lane::Bulk,move|lib|lib.apply_shared_metadata(anchor,id,expected,local_revision))
 }
 pub fn auto_attach_asset(&self,anchor:EnrollmentAnchor,id:Uuid)->Result<Ticket<bool>>{
  self.submit(Lane::Bulk,move|lib|lib.auto_attach_asset(anchor,id))
 }
}

impl RuntimeHandle{
 pub fn auto_publish_progress(&self,anchor:EnrollmentAnchor,device:DeviceId,seed:[u8;32],id:Uuid,intent:crate::ProgressIntent)->Result<Ticket<crate::AutoProgressResult>>{
  let key=SigningKey::from_bytes(&seed);
  self.submit(Lane::Bulk,move|lib|lib.auto_publish_progress(anchor,device,&key,id,intent))
 }
}
