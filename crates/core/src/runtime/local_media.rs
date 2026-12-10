use super::{RuntimeHandle,Ticket,queue::Lane};
use crate::{Result,local_media::{LocalMedia,LocalMediaPage}};
use std::path::PathBuf;
use uuid::Uuid;
impl RuntimeHandle{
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
}
