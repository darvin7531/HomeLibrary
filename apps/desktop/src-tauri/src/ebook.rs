use super::{Desktop,CommandResult,blocking,handle,err,Position};
use crate::ebook_format::{self,Ebook,Chapter};
use homelibrary_core::local_media::EbookCheckpoint;
use serde::Serialize;
use tauri::{AppHandle,Manager};
use uuid::Uuid;
use crate::reading_activity::{ActivityDto,SpanDto,document_sample};
use homelibrary_core::activity::DocumentSpace;

pub(super) struct Session{pub id:Uuid,pub document:Ebook,activity:Option<Uuid>,source_hash:[u8;32]}
#[derive(Serialize)]
pub(super) struct OpenEbook{text:String,chapters:Vec<Chapter>,position:Position,activity:Option<ActivityDto>,activity_error:Option<String>}
fn position(p:EbookCheckpoint)->Position{Position{byte_offset:p.byte_offset as i64,revision:p.revision as i64}}

#[tauri::command]
pub(super) async fn open_ebook(app:AppHandle,id:String)->CommandResult<OpenEbook>{
 let h=handle(&app);
 blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let state=app.state::<Desktop>();let mut slot=state.ebook.lock().map_err(|_|"ebook session unavailable")?;
  let (m,path)=crate::archive_import::ebook_source(&h,id)?;
  let doc=ebook_format::read(&path,m.format,m.hash)?;
  let p=h.ebook_checkpoint(id,doc.fingerprint,doc.text.len() as u64).map_err(err)?.wait().map_err(err)?;
  if !doc.text.is_char_boundary(p.byte_offset as usize){return Err("saved ebook coordinate is not a UTF-8 boundary".into());}
  let activity=h.start_document_activity(id,m.hash,DocumentSpace::Ebook{fingerprint:doc.fingerprint,text_len:doc.text.len() as u64},p.byte_offset,p.revision).map_err(err).and_then(|t|t.wait().map_err(err));
  let (activity,activity_error)=match activity{Ok(a)=>(Some(a.session),None),Err(e)=>(None,Some(e))};
  let token=activity.as_ref().map(|s|s.id);
  let answer=OpenEbook{text:doc.text.clone(),chapters:doc.chapters.clone(),position:position(p),activity:activity.map(Into::into),activity_error};
  *slot=Some(Session{id,document:doc,activity:token,source_hash:m.hash});Ok(answer)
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

#[tauri::command]
pub(super) async fn record_ebook_activity(app:AppHandle,id:String,expected_revision:u64,active_ms:u64,spans:Vec<SpanDto>)->CommandResult<ActivityDto>{
 let h=handle(&app);blocking(move||{
  let token=Uuid::parse_str(&id).map_err(err)?;
  let state=app.state::<Desktop>();let slot=state.ebook.lock().map_err(|_|"ebook session unavailable")?;
  let s=slot.as_ref().filter(|s|s.activity==Some(token)).ok_or("ebook observation retired")?;
  validate_observed_text(&s.document.text,&spans)?;
  let sample=document_sample(expected_revision,active_ms,spans)?;
  Ok(h.record_document_activity(token,sample).map_err(err)?.wait().map_err(err)?.session.into())
 }).await
}

fn validate_observed_text(text:&str,spans:&[SpanDto])->CommandResult<()>{
 if spans.len()>64{return Err("too many ebook observation spans".into());}
 for span in spans{
  let start=usize::try_from(span.start).map_err(err)?;let end=usize::try_from(span.end).map_err(err)?;
  if start>=end||!text.is_char_boundary(start)||!text.is_char_boundary(end){return Err("invalid ebook observation UTF-8 boundary".into());}
 }Ok(())
}
#[cfg(test)]
mod activity_tests{
 use super::*;
 #[test]fn rejects_mid_codepoint_and_outside_normalized_text(){
  let text="aм🙂z";
  assert!(validate_observed_text(text,&[SpanDto{start:1,end:3},SpanDto{start:3,end:7}]).is_ok());
  assert!(validate_observed_text(text,&[SpanDto{start:2,end:3}]).is_err());
  assert!(validate_observed_text(text,&[SpanDto{start:3,end:9}]).is_err());
 }
}

#[tauri::command]
pub(super) async fn restart_ebook_activity(app:AppHandle,id:String,expected_revision:u64)->CommandResult<ActivityDto>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let state=app.state::<Desktop>();let mut slot=state.ebook.lock().map_err(|_|"ebook session unavailable")?;
  let s=slot.as_mut().filter(|s|s.id==id).ok_or("ebook session changed")?;
  let a=h.start_document_pass(id,s.source_hash,DocumentSpace::Ebook{fingerprint:s.document.fingerprint,text_len:s.document.text.len() as u64},0,expected_revision,true).map_err(err)?.wait().map_err(err)?;
  s.activity=Some(a.session.id);Ok(a.session.into())
 }).await
}
