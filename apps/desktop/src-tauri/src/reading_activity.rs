use super::{AppHandle,CommandResult,BookDto,blocking,handle,err};
use homelibrary_core::{activity::{TxtActivity,ActivitySample,ActivityCursor},history::Interval};
use serde::{Serialize,Deserialize};
use uuid::Uuid;
#[derive(Serialize,Deserialize)]
pub(super) struct SpanDto{pub(super) start:u64,pub(super) end:u64}
#[derive(Serialize)]
pub(super) struct ActivityDto{
 id:String,edition:String,opened_at:u64,opened_offset:u64,active_ms:u64,revision:u64,covered_bytes:u64
}
impl From<TxtActivity> for ActivityDto{
 fn from(s:TxtActivity)->Self{Self{id:s.id.to_string(),edition:s.edition.to_string(),opened_at:s.opened_at,opened_offset:s.opened_offset,active_ms:s.active_ms,revision:s.revision,covered_bytes:s.covered_bytes()}}
}
#[derive(Serialize,Deserialize)]
pub(super) struct CursorDto{opened_at:u64,id:String}
#[derive(Serialize)]
struct EntryDto{session:ActivityDto,book:BookDto,pass_no:u32}
#[derive(Serialize)]
pub(super) struct PageDto{entries:Vec<EntryDto>,next:Option<CursorDto>}
#[tauri::command]
pub(super) async fn activity_start(app:AppHandle,edition:String,opened_offset:i64,expected_revision:i64,repeat:Option<bool>)->CommandResult<ActivityDto>{
 let h=handle(&app);blocking(move||Ok(h.start_txt_pass(Uuid::parse_str(&edition).map_err(err)?,opened_offset,expected_revision,repeat.unwrap_or(false)).map_err(err)?.wait().map_err(err)?.into())).await
}
#[tauri::command]
pub(super) async fn activity_record(app:AppHandle,id:String,expected_revision:u64,active_ms:u64,spans:Vec<SpanDto>)->CommandResult<ActivityDto>{
 let h=handle(&app);blocking(move||{
  if spans.len()>64{return Err("Too many observed spans".into());}
  let sample=ActivitySample{expected_revision,active_ms,spans:spans.into_iter().map(|s|Interval{start:s.start,end:s.end}).collect()};
  Ok(h.record_txt_activity(Uuid::parse_str(&id).map_err(err)?,sample).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[tauri::command]
pub(super) async fn activity_page(app:AppHandle,after:Option<CursorDto>)->CommandResult<PageDto>{
 let h=handle(&app);blocking(move||{
  let after=after.map(|a|Uuid::parse_str(&a.id).map(|id|ActivityCursor{opened_at:a.opened_at,id})).transpose().map_err(err)?;
  let p=h.txt_activity_page(after,32).map_err(err)?.wait().map_err(err)?;
  Ok(PageDto{entries:p.entries.into_iter().map(|e|EntryDto{session:e.session.into(),book:e.book.into(),pass_no:e.pass_no}).collect(),next:p.next.map(|a|CursorDto{opened_at:a.opened_at,id:a.id.to_string()})})
 }).await
}

#[derive(Serialize)]
struct AudioEntryDto{
 id:String,edition:String,title:String,group_id:Option<String>,group_title:Option<String>,
 opened_at:u64,opened_offset:u64,duration_ms:u64,active_ms:u64,covered_ms:u64
}
#[derive(Serialize)]
pub(super) struct AudioPageDto{entries:Vec<AudioEntryDto>,next:Option<CursorDto>}
#[tauri::command]
pub(super) async fn audio_activity_page(app:AppHandle,after:Option<CursorDto>)->CommandResult<AudioPageDto>{
 let h=handle(&app);blocking(move||{
  let after=after.map(|a|Uuid::parse_str(&a.id).map(|id|ActivityCursor{opened_at:a.opened_at,id})).transpose().map_err(err)?;
  let p=h.audio_activity_page(after,32).map_err(err)?.wait().map_err(err)?;
  Ok(AudioPageDto{entries:p.entries.into_iter().map(|e|AudioEntryDto{
   id:e.activity.session.id.to_string(),edition:e.item.id.to_string(),title:e.item.title,
   group_id:e.activity.group.map(|g|g.to_string()),group_title:e.group_title,
   opened_at:e.activity.session.opened_at,opened_offset:e.activity.session.opened_offset,
   duration_ms:e.activity.duration_ms,active_ms:e.activity.session.active_ms,covered_ms:e.activity.covered_ms()
  }).collect(),next:p.next.map(|a|CursorDto{opened_at:a.opened_at,id:a.id.to_string()})})
 }).await
}

pub(super) fn document_sample(expected_revision:u64,active_ms:u64,spans:Vec<SpanDto>)->CommandResult<ActivitySample>{
 if spans.len()>64{return Err("Too many observed spans".into());}
 Ok(ActivitySample{expected_revision,active_ms,spans:spans.into_iter().map(|s|Interval{start:s.start,end:s.end}).collect()})
}
#[derive(Serialize)]
struct DocumentEntryDto{session:ActivityDto,title:String,format:String,total:u64,pass_no:u32}
#[derive(Serialize)]
pub(super) struct DocumentPageDto{entries:Vec<DocumentEntryDto>,next:Option<CursorDto>}
#[tauri::command]
pub(super) async fn document_activity_page(app:AppHandle,after:Option<CursorDto>)->CommandResult<DocumentPageDto>{
 let h=handle(&app);blocking(move||{
  let after=after.map(|a|Uuid::parse_str(&a.id).map(|id|ActivityCursor{opened_at:a.opened_at,id})).transpose().map_err(err)?;
  let p=h.document_activity_page(after,32).map_err(err)?.wait().map_err(err)?;
  Ok(DocumentPageDto{entries:p.entries.into_iter().map(|e|DocumentEntryDto{session:e.activity.session.into(),title:e.item.title,format:e.item.format.extension().into(),total:e.activity.space.total(),pass_no:e.pass_no}).collect(),next:p.next.map(|a|CursorDto{opened_at:a.opened_at,id:a.id.to_string()})})
 }).await
}
