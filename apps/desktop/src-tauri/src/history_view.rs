use super::{AppHandle,CommandResult,BookDto,blocking,handle,err};
use serde::{Serialize,Deserialize};
use homelibrary_core::history::{Scope,OpId,RunKind,PositionKind,Recommendation};
use uuid::Uuid;
#[derive(Serialize,Deserialize)]
pub(super) struct ScopeDto{library:String,epoch:String,active:bool}
#[derive(Serialize,Deserialize)]
pub(super) struct OpDto{origin:String,seq:String}
impl From<OpId> for OpDto{
 fn from(id:OpId)->Self{Self{origin:id.origin.to_string(),seq:id.seq.to_string()}}
}
impl OpDto{
 fn parse(self)->CommandResult<OpId>{
  let origin=Uuid::parse_str(&self.origin).map_err(err)?;
  let seq=self.seq.parse::<u64>().map_err(err)?;
  if origin.is_nil()||seq==0||seq>i64::MAX as u64{return Err("Invalid history cursor".into());}
  Ok(OpId{origin,seq})
 }
}
#[derive(Serialize)]
struct CandidateDto{id:OpDto,session:String,offset:u64,kind:&'static str,conflicting_lineage:bool}
#[derive(Serialize)]
struct RunDto{
 start:OpDto,run:String,profile:String,kind:&'static str,edition:String,book:Option<BookDto>,
 byte_len:u64,covered_bytes:u64,coverage_events:usize,opened_events:usize,active_events:usize,
 candidates:Vec<CandidateDto>,candidate_count:usize,recommendation:&'static str,unpublished_draft:bool
}
#[derive(Serialize)]
pub(super) struct HistoryPageDto{active_scope:bool,complete:bool,runs:Vec<RunDto>,next:Option<OpDto>}
#[tauri::command]
pub(super) async fn history_scopes(app:AppHandle)->CommandResult<Vec<ScopeDto>>{
 let h=handle(&app);blocking(move||Ok(h.history_scopes().map_err(err)?.wait().map_err(err)?.into_iter().map(|s|ScopeDto{library:s.scope.library.to_string(),epoch:s.scope.epoch.to_string(),active:s.active}).collect())).await
}
#[tauri::command]
pub(super) async fn history_page(app:AppHandle,scope:ScopeDto,after:Option<OpDto>)->CommandResult<HistoryPageDto>{
 let h=handle(&app);blocking(move||{
  let scope=Scope{library:Uuid::parse_str(&scope.library).map_err(err)?,epoch:Uuid::parse_str(&scope.epoch).map_err(err)?};
  let page=h.local_history_page(scope,after.map(OpDto::parse).transpose()?,16).map_err(err)?.wait().map_err(err)?;
  Ok(HistoryPageDto{active_scope:page.active_scope,complete:page.complete,next:page.next.map(Into::into),runs:page.runs.into_iter().map(|r|RunDto{
   start:r.start.into(),run:r.run.to_string(),profile:r.profile.to_string(),edition:r.edition.to_string(),book:r.book.map(Into::into),
   kind:match r.kind{RunKind::Initial=>"initial",RunKind::Reread=>"reread"},byte_len:r.byte_len,covered_bytes:r.covered_bytes,
   coverage_events:r.coverage_events,opened_events:r.opened_events,active_events:r.active_events,
   candidates:r.candidates.into_iter().map(|c|CandidateDto{id:c.id.into(),session:c.session.to_string(),offset:c.offset,kind:match c.kind{PositionKind::Opened=>"opened",PositionKind::Active=>"active"},conflicting_lineage:c.conflicting_lineage}).collect(),
   candidate_count:r.candidate_count,recommendation:match r.recommendation{Recommendation::NoPosition=>"none",Recommendation::Incomplete=>"incomplete",Recommendation::Auto{..}=>"auto",Recommendation::Ambiguous{..}=>"ambiguous"},unpublished_draft:r.unpublished_draft
  }).collect()})
 }).await
}
