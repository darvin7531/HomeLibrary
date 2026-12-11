use super::{Desktop,CommandResult,blocking,handle,err,Position};
use crate::ebook_format::{self,Ebook,Chapter};
use homelibrary_core::local_media::EbookCheckpoint;
use serde::Serialize;
use tauri::{AppHandle,Manager};
use uuid::Uuid;

pub(super) struct Session{pub id:Uuid,pub document:Ebook}
#[derive(Serialize)]
pub(super) struct OpenEbook{text:String,chapters:Vec<Chapter>,position:Position}
fn position(p:EbookCheckpoint)->Position{Position{byte_offset:p.byte_offset as i64,revision:p.revision as i64}}

#[tauri::command]
pub(super) async fn open_ebook(app:AppHandle,id:String)->CommandResult<OpenEbook>{
 let h=handle(&app);
 blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let state=app.state::<Desktop>();let mut slot=state.ebook.lock().map_err(|_|"ebook session unavailable")?;
  let (m,path)=h.local_ebook_source(id).map_err(err)?.wait().map_err(err)?;
  let doc=ebook_format::read(&path,m.format,m.hash)?;
  let p=h.ebook_checkpoint(id,doc.fingerprint,doc.text.len() as u64).map_err(err)?.wait().map_err(err)?;
  if !doc.text.is_char_boundary(p.byte_offset as usize){return Err("saved ebook coordinate is not a UTF-8 boundary".into());}
  let answer=OpenEbook{text:doc.text.clone(),chapters:doc.chapters.clone(),position:position(p)};
  *slot=Some(Session{id,document:doc});Ok(answer)
 }).await
}
#[tauri::command]
pub(super) async fn save_ebook_position(app:AppHandle,id:String,byte_offset:u64,expected_revision:u64)->CommandResult<Position>{
 let h=handle(&app);
 blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let state=app.state::<Desktop>();let slot=state.ebook.lock().map_err(|_|"ebook session unavailable")?;
  let s=slot.as_ref().filter(|s|s.id==id).ok_or("ebook session changed")?;
  let offset=usize::try_from(byte_offset).map_err(err)?;
  if !s.document.text.is_char_boundary(offset){return Err("invalid ebook UTF-8 boundary".into());}
  let p=EbookCheckpoint{fingerprint:s.document.fingerprint,text_len:s.document.text.len() as u64,byte_offset,revision:expected_revision};
  let saved=h.save_ebook_checkpoint(id,p).map_err(err)?.wait().map_err(err)?;
  #[cfg(not(target_os="android"))]
  if saved.revision!=expected_revision{
   use homelibrary_core::{ProgressIntent,media_bookmark::{MediaPosition,MediaCoordinate}};
   state.progress.enqueue(id,ProgressIntent::Media(MediaPosition{coordinate:MediaCoordinate::Ebook{fingerprint:saved.fingerprint,text_len:saved.text_len,byte_offset:saved.byte_offset},revision:saved.revision}));
  }
  Ok(position(saved))
 }).await
}
#[tauri::command]
pub(super) async fn close_ebook(app:AppHandle,id:String)->CommandResult<()>{
 blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let state=app.state::<Desktop>();let mut slot=state.ebook.lock().map_err(|_|"ebook session unavailable")?;
  if slot.as_ref().is_some_and(|s|s.id==id){slot.take();}
  Ok(())
 }).await
}
