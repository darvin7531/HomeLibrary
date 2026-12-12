//! Read-only projection of accepted canonical history, never an authoring
//! or automatic resume authority. Includes archived scopes and unlinked runs.
use super::Library;
use crate::{Book,Error,Result,history::{Scope,OpId,RunKind,Event,PositionKind,Candidate,Recommendation},mixed_journal::MixedOperation};
use uuid::Uuid;

#[derive(Debug,Clone)]
pub struct LocalHistoryRun {
 pub start:OpId,
 pub run:Uuid,
 pub profile:Uuid,
 pub kind:RunKind,
 pub edition:Uuid,
 pub book:Option<Book>,
 pub byte_len:u64,
 pub covered_bytes:u64,
 pub coverage_events:usize,
 pub opened_events:usize,
 pub active_events:usize,
 pub candidates:Vec<Candidate>,
 pub candidate_count:usize,
 pub recommendation:Recommendation,
 pub unpublished_draft:bool,
}
#[derive(Debug,Clone)]
pub struct LocalHistoryPage {
 pub active_scope:bool,
 pub complete:bool,
 pub runs:Vec<LocalHistoryRun>,
 pub next:Option<OpId>,
}
impl Library {
 /// Live bounded run traversal ordered by immutable operation ID (not time).
 /// Evidence statistics do not prove local resource availability or reading.
 pub fn local_history_page(&self,scope:Scope,after:Option<OpId>,limit:usize)->Result<LocalHistoryPage>{
  if !(1..=16).contains(&limit){return Err(Error::Invalid("history page limit must be 1..=16".into()));}
  let active_scope=self.history_scopes()?.into_iter().find(|s|s.scope==scope).ok_or_else(||Error::Invalid("unknown history scope".into()))?.active;
  let state=self.mixed_replay(scope)?;
  let mut runs=Vec::new();let mut more=false;
  for (start,fact) in state.accepted(){
   if after.is_some_and(|a|*start<=a){continue;}
   let MixedOperation::History(op)=fact else{continue;};
   let Event::RunStarted{profile,run,kind,space}=&op.event else{continue;};
   if runs.len()==limit{more=true;break;}
   let hash=space.resource_hash.iter().map(|b|format!("{b:02x}")).collect::<String>();
   let book=match self.lookup_book(&space.edition.to_string()){
    Ok(b) if b.hash==hash&&u64::try_from(b.bytes).ok()==Some(space.byte_len)=>Some(b),
    Ok(_)|Err(Error::NotFound(_))=>None,
    Err(e)=>return Err(e),
   };
   let view=state.history(*start).map_err(|e|Error::Integrity(format!("history view: {e}")))?;
   let covered_bytes=view.coverage.iter().try_fold(0u64,|sum,s|sum.checked_add(s.end-s.start)).ok_or_else(||Error::Integrity("history coverage overflow".into()))?;
   let mut opened_events=0;let mut active_events=0;
   for fact in state.accepted().values(){
    if let MixedOperation::History(op)=fact{
     match &op.event{
      Event::PositionRecorded{run_start,kind,..} if run_start==start=>match kind{PositionKind::Opened=>opened_events+=1,PositionKind::Active=>active_events+=1},
      Event::TraversalRecorded{run_start,..} if run_start==start=>active_events+=1,
      _=>{}
     }
    }
   }
   let unpublished_draft=self.history_draft(scope,space.edition)?.is_some_and(|d|d.run_start==*start);
   let candidate_count=view.candidates.len();
   let recommendation=if unpublished_draft{Recommendation::Incomplete}else{view.recommendation};
   runs.push(LocalHistoryRun{start:*start,run:*run,profile:*profile,kind:*kind,edition:space.edition,book,byte_len:space.byte_len,
    covered_bytes,coverage_events:view.coverage_events.len(),opened_events,active_events,
    candidates:view.candidates.into_iter().take(32).collect(),candidate_count,recommendation,unpublished_draft});
  }
  let next=if more{runs.last().map(|r|r.start)}else{None};
  Ok(LocalHistoryPage{active_scope,complete:state.is_complete(),runs,next})
 }
}
