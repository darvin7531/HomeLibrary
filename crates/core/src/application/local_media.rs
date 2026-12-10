use super::Library;
use crate::{Error,Result,local_media::{LocalMedia,LocalMediaPage},media::MediaFormat,storage::{media::MediaStore,local_media::LocalIndex}};
use std::path::{Path,PathBuf};
use uuid::Uuid;
impl Library{
 /// Import generic files without enrollment. No implicit signed publication.
 pub fn import_local_media(&mut self,path:&Path)->Result<LocalMedia>{
  let format=MediaFormat::from_extension(path.extension().and_then(|s|s.to_str()).ok_or_else(||Error::Invalid("missing extension".into()))?)?;
  if format==MediaFormat::Txt{return Err(Error::Invalid("use TXT import".into()));}
  let title=path.file_stem().and_then(|s|s.to_str()).filter(|s|!s.trim().is_empty()&&s.len()<=1024).ok_or_else(||Error::Invalid("invalid media title".into()))?.to_owned();
  let s=MediaStore::open(&self.root,self.disk_policy)?;
  let (t,bytes,hash)=s.stage(path)?;
  let index=LocalIndex::open(&self.root)?;
  if let Some(old)=index.by_hash(&hash,format)?{
   if old.bytes!=bytes{return Err(Error::Integrity("local media size mismatch".into()));}
   s.publish_local(&hash,bytes,t)?;return Ok(old);
  }
  let m=LocalMedia{id:Uuid::new_v4(),title,format,hash,bytes,position_ms:0,revision:0};
  s.publish_local(&hash,bytes,t)?;index.insert(&m)?;Ok(m)
 }
 pub fn local_media_page(&self,after:Uuid,limit:usize)->Result<LocalMediaPage>{
  if !self.root.join("local-media.db").try_exists()?{
   if !(1..=128).contains(&limit){return Err(Error::Invalid("local media page limit".into()));}
   return Ok(LocalMediaPage{items:Vec::new(),next:None});
  }
  LocalIndex::open(&self.root)?.page(after,limit)
 }
 /// Trusted native caller only: returns verified object path, never exposed by IPC.
 pub fn local_audio_source(&self,id:Uuid)->Result<(LocalMedia,PathBuf)>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  let m=LocalIndex::open(&self.root)?.get(id)?;
  if !m.format.is_audio(){return Err(Error::Invalid("not an audio edition".into()));}
  let path=MediaStore::open(&self.root,self.disk_policy)?.verified_local(&m.hash,m.bytes)?;Ok((m,path))
 }
 pub fn save_audio_checkpoint(&self,id:Uuid,position_ms:u64,expected_revision:u64)->Result<LocalMedia>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  LocalIndex::open(&self.root)?.checkpoint(id,position_ms,expected_revision)
 }
}
