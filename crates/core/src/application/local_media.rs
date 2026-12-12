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
 pub(super) fn check_series_owner(&self,kind:crate::local_media::SeriesKind,id:Uuid)->Result<()>{
  use crate::local_media::SeriesKind;
  match kind{
   SeriesKind::Txt=>{self.db.get(&id.to_string())?;},
   SeriesKind::Media=>{if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}LocalIndex::open(&self.root)?.get(id)?;},
   SeriesKind::Audiobook=>{self.audiobook(id)?;},
  }Ok(())
 }
 pub fn collections(&self)->Result<Vec<crate::local_media::Collection>>{
  if !self.root.join("local-media.db").try_exists()?{return Ok(Vec::new());}
  LocalIndex::open(&self.root)?.collections()
 }
 pub fn create_collection(&self,name:&str)->Result<crate::local_media::Collection>{
  let name=crate::local_media::collection_name(name)?;
  MediaStore::open(&self.root,self.disk_policy)?;
  LocalIndex::open(&self.root)?.create_collection(&name)
 }
 pub fn rename_collection(&self,id:Uuid,name:&str,expected:u64)->Result<crate::local_media::Collection>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  LocalIndex::open(&self.root)?.rename_collection(id,name,expected)
 }
 pub fn set_collection_member(&self,id:Uuid,member:crate::local_media::CollectionMember,present:bool,expected:u64)->Result<crate::local_media::Collection>{
  if present{self.check_series_owner(member.kind,member.id)?;}
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  LocalIndex::open(&self.root)?.set_collection_member(id,member,present,expected)
 }
 pub fn delete_collection(&self,id:Uuid,expected:u64)->Result<()>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  LocalIndex::open(&self.root)?.delete_collection(id,expected)
 }
 pub fn catalog_tags(&self,kind:crate::local_media::SeriesKind,id:Uuid)->Result<crate::local_media::CatalogTags>{
  self.check_series_owner(kind,id)?;
  if !self.root.join("local-media.db").try_exists()?{return Ok(crate::local_media::CatalogTags::default());}
  LocalIndex::open(&self.root)?.catalog_tags(kind,id)
 }
 pub fn save_catalog_tags(&self,kind:crate::local_media::SeriesKind,id:Uuid,tags:crate::local_media::CatalogTags)->Result<crate::local_media::CatalogTags>{
  let tags=tags.checked()?;
  self.check_series_owner(kind,id)?;
  if !self.root.join("local-media.db").try_exists()?{
   if tags.revision!=0{return Err(Error::Conflict{expected:tags.revision as i64,actual:0});}
   if tags==crate::local_media::CatalogTags::default(){return Ok(tags);}
  }
  MediaStore::open(&self.root,self.disk_policy)?;
  LocalIndex::open(&self.root)?.save_catalog_tags(kind,id,tags)
 }
 pub fn catalog_series(&self,kind:crate::local_media::SeriesKind,id:Uuid)->Result<crate::local_media::MediaSeries>{
  self.check_series_owner(kind,id)?;
  if !self.root.join("local-media.db").try_exists()?{return Ok(crate::local_media::MediaSeries::default());}
  LocalIndex::open(&self.root)?.catalog_series(kind,id)
 }
 pub fn save_catalog_series(&self,kind:crate::local_media::SeriesKind,id:Uuid,series:crate::local_media::MediaSeries)->Result<crate::local_media::MediaSeries>{
  let series=series.checked()?;
  self.check_series_owner(kind,id)?;
  if !self.root.join("local-media.db").try_exists()?{
   if series.revision!=0{return Err(Error::Conflict{expected:series.revision as i64,actual:0});}
   if series==crate::local_media::MediaSeries::default(){return Ok(series);}
  }
  // TXT-only roots may not have a media store yet; create the same
  // durable directory layout required by portable media snapshots.
  MediaStore::open(&self.root,self.disk_policy)?;
  LocalIndex::open(&self.root)?.save_catalog_series(kind,id,series)
 }
 pub fn local_media_series(&self,id:Uuid)->Result<crate::local_media::MediaSeries>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  LocalIndex::open(&self.root)?.series(id)
 }
 pub fn save_local_media_series(&self,id:Uuid,series:crate::local_media::MediaSeries)->Result<crate::local_media::MediaSeries>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  LocalIndex::open(&self.root)?.save_series(id,series)
 }
 pub fn local_media_metadata(&self,id:Uuid)->Result<crate::local_media::MediaMetadata>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  LocalIndex::open(&self.root)?.metadata(id)
 }
 pub fn save_local_media_metadata(&self,id:Uuid,metadata:crate::local_media::MediaMetadata)->Result<crate::local_media::MediaMetadata>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  LocalIndex::open(&self.root)?.save_metadata(id,metadata)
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
 /// Trusted native parser only, never raw filesystem path over UI IPC.
 pub fn local_pdf_source(&self,id:Uuid)->Result<(LocalMedia,PathBuf)>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  let m=LocalIndex::open(&self.root)?.get(id)?;
  if m.format!=MediaFormat::Pdf||m.bytes>256*1024*1024{return Err(Error::Invalid("not PDF or exceeds 256 MiB viewer limit".into()));}
  let p=MediaStore::open(&self.root,self.disk_policy)?.verified_local(&m.hash,m.bytes)?;Ok((m,p))
 }
 pub fn pdf_checkpoint(&self,id:Uuid,pages:u32)->Result<crate::local_media::PdfCheckpoint>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  LocalIndex::open(&self.root)?.pdf_checkpoint(id,pages)
 }
 pub fn save_pdf_checkpoint(&self,id:Uuid,p:crate::local_media::PdfCheckpoint)->Result<crate::local_media::PdfCheckpoint>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  LocalIndex::open(&self.root)?.save_pdf(id,p)
 }
 pub fn local_ebook_source(&self,id:Uuid)->Result<(LocalMedia,PathBuf)>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  let m=LocalIndex::open(&self.root)?.get(id)?;
  if !m.format.is_ebook(){return Err(Error::Invalid("not a supported ebook".into()));}
  if m.bytes>64*1024*1024{return Err(Error::Invalid("ebook source exceeds 64 MiB parser limit".into()));}
  let p=MediaStore::open(&self.root,self.disk_policy)?.verified_local(&m.hash,m.bytes)?;Ok((m,p))
 }
 pub fn ebook_checkpoint(&self,id:Uuid,fingerprint:[u8;32],text_len:u64)->Result<crate::local_media::EbookCheckpoint>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  LocalIndex::open(&self.root)?.ebook_checkpoint(id,fingerprint,text_len)
 }
 /// Caller must verify UTF-8 boundary against the exact extracted text.
 pub fn save_ebook_checkpoint(&self,id:Uuid,position:crate::local_media::EbookCheckpoint)->Result<crate::local_media::EbookCheckpoint>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  LocalIndex::open(&self.root)?.save_ebook(id,position)
 }
 pub fn save_audio_checkpoint(&self,id:Uuid,position_ms:u64,expected_revision:u64)->Result<LocalMedia>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  LocalIndex::open(&self.root)?.checkpoint(id,position_ms,expected_revision)
 }

 pub fn create_audiobook(&self,title:String,chapters:Vec<Uuid>)->Result<crate::local_media::Audiobook>{
  crate::local_media::check_audiobook(&title,&chapters)?;
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::Invalid("import audio before creating an audiobook".into()));}
  LocalIndex::open(&self.root)?.create_audiobook(title,chapters)
 }
 pub fn audiobook(&self,id:Uuid)->Result<crate::local_media::Audiobook>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  LocalIndex::open(&self.root)?.audiobook(id)
 }
 pub fn audiobook_page(&self,after:Uuid,limit:usize)->Result<crate::local_media::AudiobookPage>{
  if !(1..=crate::local_media::MAX_AUDIOBOOK_PAGE).contains(&limit){return Err(Error::Invalid("audiobook page limit".into()));}
  if !self.root.join("local-media.db").try_exists()?{return Ok(crate::local_media::AudiobookPage{items:Vec::new(),next:None});}
  LocalIndex::open(&self.root)?.audiobook_page(after,limit)
 }
 pub fn select_audiobook_chapter(&self,id:Uuid,current:u32,expected:u64)->Result<crate::local_media::Audiobook>{
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(id.to_string()));}
  LocalIndex::open(&self.root)?.select_audiobook_chapter(id,current,expected)
 }

 /// Native adapter attests these members were extracted from the reviewed
 /// archive. This registry is provenance only, never permission to evict.
 fn check_archive_identity(&self,index:&LocalIndex,m:&crate::archive::ArchiveMember)->Result<()>{
  m.check()?;
  if m.format==MediaFormat::Txt{
   let b=self.db.get(&m.edition.to_string())?;
   let hash=m.hash.iter().map(|b|format!("{b:02x}")).collect::<String>();
   if b.hash!=hash||u64::try_from(b.bytes).ok()!=Some(m.bytes){return Err(Error::Integrity("archive TXT identity mismatch".into()));}
  }else{
   let item=index.get(m.edition)?;
   if item.hash!=m.hash||item.bytes!=m.bytes||item.format!=m.format{return Err(Error::Integrity("archive media identity mismatch".into()));}
  }
  Ok(())
 }
 pub fn retain_archive(&self,path:&Path,members:Vec<crate::archive::ArchiveMember>)->Result<crate::archive::ArchiveObject>{
  use crate::archive;
  archive::check_members(&members)?;
  let metadata=std::fs::symlink_metadata(path)?;
  if !metadata.is_file()||!(22..=archive::MAX_ARCHIVE_BYTES).contains(&metadata.len()){return Err(Error::Invalid("archive source bounds".into()));}
  let mut index=LocalIndex::open(&self.root)?;
  for m in &members{self.check_archive_identity(&index,m)?;}
  let store=MediaStore::open(&self.root,self.disk_policy)?;
  let (staged,bytes,hash)=store.stage(path)?;
  let object=archive::ArchiveObject{hash,bytes};object.check()?;
  // Durable bytes first. A failed index transaction may leave an orphan,
  // but can never publish a reference to an uncommitted object.
  store.publish_local(&hash,bytes,staged)?;
  index.retain_archive(object,&members)?;
  Ok(object)
 }
 pub fn verified_archive_source(&self,edition:Uuid,format:MediaFormat)->Result<Option<(crate::archive::ArchiveSource,PathBuf)>>{
  if !self.root.join("local-media.db").try_exists()?{return Ok(None);}
  let index=LocalIndex::open(&self.root)?;
  let candidates=index.archive_sources(edition,format)?;
  if candidates.is_empty(){return Ok(None);}
  let store=MediaStore::open(&self.root,self.disk_policy)?;
  let mut last=None;
  for source in candidates{
   match self.check_archive_identity(&index,&source.member).and_then(|_|store.verified_local(&source.object.hash,source.object.bytes)){
    Ok(path)=>return Ok(Some((source,path))),
    Err(e)=>last=Some(e),
   }
  }
  Err(last.unwrap_or_else(||Error::Integrity("no verified archive source".into())))
 }
 /// Store and verify the source once before creating any deferred edition.
 pub fn prepare_archive(&self,path:&Path)->Result<crate::archive::PreparedArchive>{
  use crate::archive::{ArchiveObject,PreparedArchive,MAX_ARCHIVE_BYTES};
  let meta=std::fs::symlink_metadata(path)?;
  if !meta.is_file()||!(22..=MAX_ARCHIVE_BYTES).contains(&meta.len()){return Err(Error::Invalid("archive source bounds".into()));}
  let store=MediaStore::open(&self.root,self.disk_policy)?;
  let (staged,bytes,hash)=store.stage(path)?;
  let object=ArchiveObject{hash,bytes};object.check()?;
  store.publish_local(&hash,bytes,staged)?;
  let stamp=store.local_stamp(&hash,bytes)?;
  Ok(PreparedArchive{object,root:self.root.clone(),stamp})
 }
 fn check_prepared_archive(&self,prepared:&crate::archive::PreparedArchive,store:&MediaStore)->Result<()>{
  if prepared.root!=self.root||store.local_stamp(&prepared.object.hash,prepared.object.bytes)?!=prepared.stamp{
   return Err(Error::Integrity("prepared archive changed or belongs to another root".into()));
  }Ok(())
 }
 /// New generic edition and source link commit together. Existing identical
 /// editions keep their bytes, title and progress. Never unlink an object.
 pub fn import_archive_media(&self,prepared:&crate::archive::PreparedArchive,ordinal:u32,name:String,path:&Path)->Result<(LocalMedia,bool)>{
  use crate::archive::ArchiveMember;
  let basename=Path::new(&name).file_name().and_then(|n|n.to_str()).ok_or_else(||Error::Invalid("archive member filename".into()))?;
  if path.file_name().and_then(|n|n.to_str())!=Some(basename){return Err(Error::Invalid("archive extraction filename mismatch".into()));}
  let format=MediaFormat::from_extension(path.extension().and_then(|e|e.to_str()).unwrap_or_default())?;
  if format==MediaFormat::Txt{return Err(Error::Invalid("TXT requires canonical import".into()));}
  let title=path.file_stem().and_then(|s|s.to_str()).filter(|s|!s.trim().is_empty()&&s.len()<=1024).ok_or_else(||Error::Invalid("invalid media title".into()))?.to_owned();
  let store=MediaStore::open(&self.root,self.disk_policy)?;
  self.check_prepared_archive(prepared,&store)?;
  let (_stage,bytes,hash)=store.stage(path)?;
  let mut index=LocalIndex::open(&self.root)?;
  let old=index.by_hash(&hash,format)?;
  let new=old.is_none();
  let item=old.unwrap_or_else(||LocalMedia{id:Uuid::new_v4(),title,format,hash,bytes,position_ms:0,revision:0});
  if item.bytes!=bytes{return Err(Error::Integrity("archive media size mismatch".into()));}
  let member=ArchiveMember{index:ordinal,name,edition:item.id,format,hash,bytes};
  member.check()?;
  let missing=store.local_missing(&hash)?;
  if !missing{store.verified_local(&hash,bytes)?;}
  self.check_prepared_archive(prepared,&store)?;
  index.insert_archive_media(&item,prepared.object,&member,new)?;
  Ok((item,new&&missing))
 }
 pub fn link_prepared_archive(&self,prepared:&crate::archive::PreparedArchive,members:Vec<crate::archive::ArchiveMember>)->Result<()>{
  crate::archive::check_members(&members)?;
  let store=MediaStore::open(&self.root,self.disk_policy)?;
  self.check_prepared_archive(prepared,&store)?;
  let mut index=LocalIndex::open(&self.root)?;
  for m in &members{self.check_archive_identity(&index,m)?;}
  index.retain_archive(prepared.object,&members)
 }
 /// Returns a recovery ticket only for an absent object. A present but corrupt
 /// object is never replaced or removed by this path.
 pub fn archive_recovery(&self,edition:Uuid,kind:crate::archive::ArchiveReadKind)->Result<Option<crate::archive::ArchiveRecovery>>{
  self.archive_recovery_after(edition,kind,None)
 }
 /// Continue after a failed candidate without rehashing earlier archives.
 /// Only the first MAX_RECOVERY_SOURCES links in stable order are attempted.
 pub fn archive_recovery_after(&self,edition:Uuid,kind:crate::archive::ArchiveReadKind,after:Option<([u8;32],u32)>)->Result<Option<crate::archive::ArchiveRecovery>>{
  use crate::archive::{ArchiveReadKind,ArchiveRecovery};
  if !self.root.join("local-media.db").try_exists()?{return Ok(None);}
  let index=LocalIndex::open(&self.root)?;
  let format=if kind==ArchiveReadKind::Txt{MediaFormat::Txt}else{index.get(edition)?.format};
  if !kind.accepts(format){return Ok(None);}
  let candidates=index.archive_sources(edition,format)?;
  if candidates.is_empty(){return Ok(None);}
  let store=MediaStore::open(&self.root,self.disk_policy)?;
  let missing=if format==MediaFormat::Txt{
   let b=self.db.get(&edition.to_string())?;
   match self.cas.stamp(&b.hash,b.bytes){Ok(_)=>false,Err(Error::Io(e)) if e.kind()==std::io::ErrorKind::NotFound=>true,Err(e)=>return Err(e)}
  }else{store.local_missing(&index.get(edition)?.hash)?};
  if !missing{return Ok(None);}
  let staging_dir=self.root.join("media").join("partial");
  let mut last=None;
  for source in candidates{
   let key=(source.object.hash,source.member.index);
   if after.is_some_and(|cursor|key<=cursor){continue;}
   let verified=self.check_archive_identity(&index,&source.member).and_then(|_|store.verified_local(&source.object.hash,source.object.bytes));
   match verified{
    Ok(archive_path)=>{
     self.disk_policy.check_limit(source.member.bytes)?;
     self.disk_policy.check_space(&staging_dir,source.member.bytes)?;
     return Ok(Some(ArchiveRecovery{source,archive_path,staging_dir}));
    }
    Err(e)=>last=Some(e),
   }
  }
  if let Some(e)=last{return Err(e);}
  Ok(None)
 }
 /// Publish exact recovered content only; no import, edition creation or
 /// progress update. Reject stale or fabricated links, and never overwrite
 /// an existing corrupt object.
 pub fn restore_archive_member(&self,source:crate::archive::ArchiveSource,path:&Path)->Result<()>{
  let index=LocalIndex::open(&self.root)?;
  let m=&source.member;
  self.check_archive_identity(&index,m)?;
  if !index.has_archive_source(&source)?{
   return Err(Error::Integrity("archive recovery source changed".into()));
  }
  let store=MediaStore::open(&self.root,self.disk_policy)?;
  let meta=std::fs::symlink_metadata(path)?;
  if !meta.is_file()||meta.len()!=m.bytes{return Err(Error::Integrity("recovered member size or type mismatch".into()));}
  if m.format==MediaFormat::Txt{
   use std::io::Read;
   let b=self.db.get(&m.edition.to_string())?;
   let mut data=Vec::new();
   std::fs::File::open(path)?.take(m.bytes+1).read_to_end(&mut data)?;
   self.cas.publish_download(&b.hash,b.bytes,&data)?;
  }else{
   let (staged,bytes,hash)=store.stage(path)?;
   if bytes!=m.bytes||hash!=m.hash{return Err(Error::Integrity("recovered member digest mismatch".into()));}
   store.publish_local(&m.hash,m.bytes,staged)?;
  }
  Ok(())
 }

}


#[cfg(test)]
mod archive_tests{
 use super::*;
 use crate::{Library,archive::ArchiveMember};
 #[test]
 fn deferred_registration_is_atomic_and_rejects_changed_preparation(){
  let src=tempfile::tempdir().unwrap();let root=tempfile::tempdir().unwrap();
  let archive=src.path().join("Book.zip");std::fs::write(&archive,[42u8;32]).unwrap();
  let member=src.path().join("01.mp3");std::fs::write(&member,b"chapter one").unwrap();
  let other=src.path().join("02.mp3");std::fs::write(&other,b"chapter two").unwrap();
  let lib=Library::open(root.path()).unwrap();
  let prepared=lib.prepare_archive(&archive).unwrap();
  let (item,deferred)=lib.import_archive_media(&prepared,0,"disc/01.mp3".into(),&member).unwrap();
  assert!(deferred);
  assert!(lib.local_audio_source(item.id).is_err());
  assert!(lib.import_archive_media(&prepared,0,"disc/02.mp3".into(),&other).is_err());
  assert_eq!(lib.local_media_page(Uuid::nil(),128).unwrap().items,vec![item.clone()]);
  let (source,path)=lib.verified_archive_source(item.id,item.format).unwrap().unwrap();
  assert_eq!(source.member.name,"disc/01.mp3");
  assert_eq!(source.object,prepared.object());
  let (same,deferred)=lib.import_archive_media(&prepared,0,"disc/01.mp3".into(),&member).unwrap();
  assert_eq!(same,item);assert!(!deferred);
  std::fs::write(&path,[43u8;32]).unwrap();
  assert!(lib.import_archive_media(&prepared,1,"disc/02.mp3".into(),&other).is_err());
  assert_eq!(lib.local_media_page(Uuid::nil(),128).unwrap().items,vec![item]);
 }
 #[test]
 fn retained_archive_preserves_canonical_identity_and_survives_reopen(){
  let source=tempfile::tempdir().unwrap();let root=tempfile::tempdir().unwrap();
  let archive=source.path().join("Book.zip");std::fs::write(&archive,[42u8;32]).unwrap();
  let audio=source.path().join("01.mp3");std::fs::write(&audio,b"audio fixture").unwrap();
  let text=source.path().join("Book.txt");std::fs::write(&text,b"hello").unwrap();
  let mut lib=Library::open(root.path()).unwrap();
  let item=lib.import_local_media(&audio).unwrap();
  let book=lib.import_txt(&text).unwrap();
  let mut hash=[0;32];for (i,b) in hash.iter_mut().enumerate(){*b=u8::from_str_radix(&book.hash[2*i..2*i+2],16).unwrap();}
  let a=ArchiveMember{index:0,name:"disc/01.mp3".into(),edition:item.id,format:item.format,hash:item.hash,bytes:item.bytes};
  let t=ArchiveMember{index:1,name:"Book.txt".into(),edition:Uuid::parse_str(&book.edition_id).unwrap(),format:MediaFormat::Txt,hash,bytes:book.bytes as u64};
  let mut bad=a.clone();bad.hash[0]^=1;
  assert!(lib.retain_archive(&archive,vec![bad]).is_err());
  assert!(lib.verified_archive_source(item.id,item.format).unwrap().is_none());
  let obj=lib.retain_archive(&archive,vec![a.clone(),t.clone()]).unwrap();
  assert_eq!(lib.retain_archive(&archive,vec![a.clone()]).unwrap(),obj);
  let mut conflict=a.clone();conflict.name="other/01.mp3".into();
  assert!(lib.retain_archive(&archive,vec![conflict]).is_err());
  let saved=lib.save_audio_checkpoint(item.id,1000,0).unwrap();
  drop(lib);std::fs::remove_file(&archive).unwrap();
  let lib=Library::open(root.path()).unwrap();
  let (s,p)=lib.verified_archive_source(item.id,item.format).unwrap().unwrap();
  assert_eq!(s.object,obj);assert_eq!(s.member,a);
  assert_eq!(std::fs::read(&p).unwrap(),vec![42u8;32]);
  assert_eq!(lib.verified_archive_source(t.edition,MediaFormat::Txt).unwrap().unwrap().0.member,t);
  assert_eq!(lib.local_audio_source(item.id).unwrap().0,saved);
  use crate::archive::ArchiveReadKind;
  assert!(lib.archive_recovery(item.id,ArchiveReadKind::Audio).unwrap().is_none());
  let (_,original)=lib.local_audio_source(item.id).unwrap();
  std::fs::remove_file(&original).unwrap();
  let job=lib.archive_recovery(item.id,ArchiveReadKind::Audio).unwrap().unwrap();
  let wrong=source.path().join("wrong.mp3");std::fs::write(&wrong,b"wrong fixture").unwrap();
  assert!(lib.restore_archive_member(job.source.clone(),&wrong).is_err());
  assert!(!original.exists());
  let mut forged=job.source.clone();forged.member.index=99;
  assert!(lib.restore_archive_member(forged,&audio).is_err());
  assert!(!original.exists());
  lib.restore_archive_member(job.source,&audio).unwrap();
  assert_eq!(lib.local_audio_source(item.id).unwrap().0,saved);
  assert!(lib.archive_recovery(item.id,ArchiveReadKind::Pdf).unwrap().is_none());
  std::fs::write(&original,b"damaged").unwrap();
  assert!(lib.archive_recovery(item.id,ArchiveReadKind::Audio).unwrap().is_none());
  assert_eq!(std::fs::read(&original).unwrap(),b"damaged");
  std::fs::remove_file(&original).unwrap();
  let job=lib.archive_recovery(item.id,ArchiveReadKind::Audio).unwrap().unwrap();
  lib.restore_archive_member(job.source,&audio).unwrap();
  std::fs::write(&p,[43u8;32]).unwrap();
  assert!(lib.verified_archive_source(item.id,item.format).is_err());
  assert_eq!(lib.local_audio_source(item.id).unwrap().0,saved);
 }
}
