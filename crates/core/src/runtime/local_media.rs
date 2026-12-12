use super::{RuntimeHandle,Ticket,queue::Lane};
use crate::{Result,local_media::{LocalMedia,LocalMediaPage}};
use std::path::PathBuf;
use uuid::Uuid;
impl RuntimeHandle{
 pub fn collections(&self)->Result<Ticket<Vec<crate::local_media::Collection>>>{self.submit(Lane::Control,move|lib|lib.collections())}
 pub fn create_collection(&self,name:String)->Result<Ticket<crate::local_media::Collection>>{self.submit(Lane::Control,move|lib|lib.create_collection(&name))}
 pub fn rename_collection(&self,id:Uuid,name:String,expected:u64)->Result<Ticket<crate::local_media::Collection>>{self.submit(Lane::Control,move|lib|lib.rename_collection(id,&name,expected))}
 pub fn set_collection_member(&self,id:Uuid,member:crate::local_media::CollectionMember,present:bool,expected:u64)->Result<Ticket<crate::local_media::Collection>>{self.submit(Lane::Control,move|lib|lib.set_collection_member(id,member,present,expected))}
 pub fn delete_collection(&self,id:Uuid,expected:u64)->Result<Ticket<()>>{self.submit(Lane::Control,move|lib|lib.delete_collection(id,expected))}

 pub fn catalog_tags(&self,kind:crate::local_media::SeriesKind,id:Uuid)->Result<Ticket<crate::local_media::CatalogTags>>{self.submit(Lane::Control,move|lib|lib.catalog_tags(kind,id))}
 pub fn save_catalog_tags(&self,kind:crate::local_media::SeriesKind,id:Uuid,tags:crate::local_media::CatalogTags)->Result<Ticket<crate::local_media::CatalogTags>>{
  let tags=tags.checked()?;self.submit(Lane::Control,move|lib|lib.save_catalog_tags(kind,id,tags))
 }
 pub fn catalog_series(&self,kind:crate::local_media::SeriesKind,id:Uuid)->Result<Ticket<crate::local_media::MediaSeries>>{self.submit(Lane::Control,move|lib|lib.catalog_series(kind,id))}
 pub fn save_catalog_series(&self,kind:crate::local_media::SeriesKind,id:Uuid,series:crate::local_media::MediaSeries)->Result<Ticket<crate::local_media::MediaSeries>>{
  let series=series.checked()?;self.submit(Lane::Control,move|lib|lib.save_catalog_series(kind,id,series))
 }
 pub fn local_media_series(&self,id:Uuid)->Result<Ticket<crate::local_media::MediaSeries>>{self.submit(Lane::Control,move|lib|lib.local_media_series(id))}
 pub fn save_local_media_series(&self,id:Uuid,series:crate::local_media::MediaSeries)->Result<Ticket<crate::local_media::MediaSeries>>{
  let series=series.checked()?;self.submit(Lane::Control,move|lib|lib.save_local_media_series(id,series))
 }
 pub fn search_txt_page(&self,query:String,after:Option<crate::BookCursor>,limit:usize)->Result<Ticket<crate::BookPage>>{self.submit(Lane::Control,move|lib|lib.search_txt_page(&query,after.as_ref(),limit))}
 pub fn search_media_page(&self,query:String,after:Uuid,limit:usize)->Result<Ticket<LocalMediaPage>>{self.submit(Lane::Control,move|lib|lib.search_media_page(&query,after,limit))}
 pub fn search_audiobook_page(&self,query:String,after:Uuid,limit:usize)->Result<Ticket<crate::local_media::AudiobookPage>>{self.submit(Lane::Control,move|lib|lib.search_audiobook_page(&query,after,limit))}
 pub fn import_local_media(&self,path:PathBuf)->Result<Ticket<LocalMedia>>{self.submit(Lane::Bulk,move|lib|lib.import_local_media(&path))}
 pub fn local_media_metadata(&self,id:Uuid)->Result<Ticket<crate::local_media::MediaMetadata>>{self.submit(Lane::Control,move|lib|lib.local_media_metadata(id))}
 pub fn save_local_media_metadata(&self,id:Uuid,metadata:crate::local_media::MediaMetadata)->Result<Ticket<crate::local_media::MediaMetadata>>{
  let metadata=metadata.checked()?;self.submit(Lane::Control,move|lib|lib.save_local_media_metadata(id,metadata))
 }
 pub fn local_media_page(&self,after:Uuid,limit:usize)->Result<Ticket<LocalMediaPage>>{self.submit(Lane::Control,move|lib|lib.local_media_page(after,limit))}
 pub fn local_audio_source(&self,id:Uuid)->Result<Ticket<(LocalMedia,PathBuf)>>{self.submit(Lane::Bulk,move|lib|lib.local_audio_source(id))}
 pub fn local_pdf_source(&self,id:Uuid)->Result<Ticket<(LocalMedia,PathBuf)>>{self.submit(Lane::Bulk,move|lib|lib.local_pdf_source(id))}
 pub fn pdf_checkpoint(&self,id:Uuid,pages:u32)->Result<Ticket<crate::local_media::PdfCheckpoint>>{self.submit(Lane::Control,move|lib|lib.pdf_checkpoint(id,pages))}
 pub fn save_pdf_checkpoint(&self,id:Uuid,p:crate::local_media::PdfCheckpoint)->Result<Ticket<crate::local_media::PdfCheckpoint>>{self.submit(Lane::Control,move|lib|lib.save_pdf_checkpoint(id,p))}
 pub fn local_ebook_source(&self,id:Uuid)->Result<Ticket<(LocalMedia,PathBuf)>>{self.submit(Lane::Bulk,move|lib|lib.local_ebook_source(id))}
 pub fn ebook_checkpoint(&self,id:Uuid,fingerprint:[u8;32],text_len:u64)->Result<Ticket<crate::local_media::EbookCheckpoint>>{self.submit(Lane::Control,move|lib|lib.ebook_checkpoint(id,fingerprint,text_len))}
 pub fn save_ebook_checkpoint(&self,id:Uuid,position:crate::local_media::EbookCheckpoint)->Result<Ticket<crate::local_media::EbookCheckpoint>>{self.submit(Lane::Control,move|lib|lib.save_ebook_checkpoint(id,position))}
 pub fn save_audio_checkpoint(&self,id:Uuid,position_ms:u64,expected_revision:u64)->Result<Ticket<LocalMedia>>{self.submit(Lane::Control,move|lib|lib.save_audio_checkpoint(id,position_ms,expected_revision))}

 pub fn create_audiobook(&self,title:String,chapters:Vec<Uuid>)->Result<Ticket<crate::local_media::Audiobook>>{
  crate::local_media::check_audiobook(&title,&chapters)?;
  self.submit(Lane::Control,move|lib|lib.create_audiobook(title,chapters))
 }
 pub fn audiobook(&self,id:Uuid)->Result<Ticket<crate::local_media::Audiobook>>{
  self.submit(Lane::Control,move|lib|lib.audiobook(id))
 }
 pub fn audiobook_page(&self,after:Uuid,limit:usize)->Result<Ticket<crate::local_media::AudiobookPage>>{
  self.submit(Lane::Control,move|lib|lib.audiobook_page(after,limit))
 }
 pub fn select_audiobook_chapter(&self,id:Uuid,current:u32,expected:u64)->Result<Ticket<crate::local_media::Audiobook>>{
  self.submit(Lane::Control,move|lib|lib.select_audiobook_chapter(id,current,expected))
 }

 pub fn retain_archive(&self,path:PathBuf,members:Vec<crate::archive::ArchiveMember>)->Result<Ticket<crate::archive::ArchiveObject>>{
  crate::archive::check_members(&members)?;
  self.submit(Lane::Bulk,move|lib|lib.retain_archive(&path,members))
 }
 pub fn verified_archive_source(&self,edition:Uuid,format:crate::media::MediaFormat)->Result<Ticket<Option<(crate::archive::ArchiveSource,PathBuf)>>>{
  self.submit(Lane::Bulk,move|lib|lib.verified_archive_source(edition,format))
 }

 pub fn archive_recovery(&self,edition:Uuid,kind:crate::archive::ArchiveReadKind)->Result<Ticket<Option<crate::archive::ArchiveRecovery>>>{
  self.submit(Lane::Bulk,move|lib|lib.archive_recovery(edition,kind))
 }
 pub fn archive_recovery_after(&self,edition:Uuid,kind:crate::archive::ArchiveReadKind,after:Option<([u8;32],u32)>)->Result<Ticket<Option<crate::archive::ArchiveRecovery>>>{
  self.submit(Lane::Bulk,move|lib|lib.archive_recovery_after(edition,kind,after))
 }
 pub fn restore_archive_member(&self,source:crate::archive::ArchiveSource,path:PathBuf)->Result<Ticket<()>>{
  source.member.check()?;
  self.submit(Lane::Bulk,move|lib|lib.restore_archive_member(source,&path))
 }

 pub fn prepare_archive(&self,path:PathBuf)->Result<Ticket<crate::archive::PreparedArchive>>{
  self.submit(Lane::Bulk,move|lib|lib.prepare_archive(&path))
 }
 pub fn import_archive_media(&self,prepared:crate::archive::PreparedArchive,ordinal:u32,name:String,path:PathBuf)->Result<Ticket<(LocalMedia,bool)>>{
  if name.len()>1024||ordinal>crate::archive::MAX_ARCHIVE_INDEX{return Err(crate::Error::Invalid("archive member bounds".into()));}
  self.submit(Lane::Bulk,move|lib|lib.import_archive_media(&prepared,ordinal,name,&path))
 }
 pub fn link_prepared_archive(&self,prepared:crate::archive::PreparedArchive,members:Vec<crate::archive::ArchiveMember>)->Result<Ticket<()>>{
  crate::archive::check_members(&members)?;
  self.submit(Lane::Bulk,move|lib|lib.link_prepared_archive(&prepared,members))
 }
}
