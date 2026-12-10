use super::{RuntimeHandle,Ticket,queue::Lane};
use crate::{Result,local_media::{LocalMedia,LocalMediaPage}};
use std::path::PathBuf;
use uuid::Uuid;
impl RuntimeHandle{
 pub fn import_local_media(&self,path:PathBuf)->Result<Ticket<LocalMedia>>{self.submit(Lane::Bulk,move|lib|lib.import_local_media(&path))}
 pub fn local_media_page(&self,after:Uuid,limit:usize)->Result<Ticket<LocalMediaPage>>{self.submit(Lane::Control,move|lib|lib.local_media_page(after,limit))}
 pub fn local_audio_source(&self,id:Uuid)->Result<Ticket<(LocalMedia,PathBuf)>>{self.submit(Lane::Bulk,move|lib|lib.local_audio_source(id))}
 pub fn save_audio_checkpoint(&self,id:Uuid,position_ms:u64,expected_revision:u64)->Result<Ticket<LocalMedia>>{self.submit(Lane::Control,move|lib|lib.save_audio_checkpoint(id,position_ms,expected_revision))}
}
