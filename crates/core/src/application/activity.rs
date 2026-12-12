use super::Library;
use crate::{Error,Result,activity::{TxtActivity,ActivitySample,ActivityCursor,ActivityEntry,ActivityPage},storage::{media::MediaStore,local_media::LocalIndex}};
use uuid::Uuid;
use std::time::{SystemTime,UNIX_EPOCH};
impl Library{
 /// Record an opening separately from observed reading. No signed journal,
 /// checkpoint mutation or inferred coverage. New start retires old producer.
 pub fn start_txt_activity(&mut self,edition:Uuid,opened_offset:i64,expected_revision:i64)->Result<TxtActivity>{
  self.active_txt_activity=None;
  let book=self.lookup_book(&edition.to_string())?;
  let current=self.resume(&book.edition_id)?;
  if current.revision!=expected_revision{return Err(Error::Conflict{expected:expected_revision,actual:current.revision});}
  if current.byte_offset!=opened_offset{return Err(Error::Invalid("opening coordinate changed".into()));}
  self.checkpoint_cache.validate(&self.cas,&book,opened_offset)?;
  let now=SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_|Error::Invalid("clock before epoch".into()))?;
  let opened_at=u64::try_from(now.as_millis()).map_err(|_|Error::Invalid("clock out of range".into()))?;
  let session=TxtActivity{id:Uuid::new_v4(),edition,opened_at,opened_offset:opened_offset as u64,active_ms:0,revision:0,spans:Vec::new()};
  MediaStore::open(&self.root,self.disk_policy)?;
  LocalIndex::open(&self.root)?.start_activity(&session)?;
  self.active_txt_activity=Some(session.id);
  Ok(session)
 }
 pub fn record_txt_activity(&mut self,id:Uuid,sample:ActivitySample)->Result<TxtActivity>{
  sample.check()?;
  if self.active_txt_activity!=Some(id){return Err(Error::Invalid("retired TXT observation producer".into()));}
  let index=LocalIndex::open(&self.root)?;
  let session=index.activity(id)?;
  if sample.expected_revision!=session.revision{return Err(Error::Conflict{expected:sample.expected_revision as i64,actual:session.revision as i64});}
  let book=self.lookup_book(&session.edition.to_string())?;
  for span in &sample.spans{
   self.checkpoint_cache.validate(&self.cas,&book,span.start as i64)?;
   self.checkpoint_cache.validate(&self.cas,&book,span.end as i64)?;
  }
  index.update_activity(id,sample)
 }
 pub fn txt_activity_page(&self,after:Option<ActivityCursor>,limit:usize)->Result<ActivityPage>{
  if !(1..=32).contains(&limit)||after.is_some_and(|a|a.id.is_nil()||a.opened_at>i64::MAX as u64){return Err(Error::Invalid("invalid activity page".into()));}
  if !self.root.join("local-media.db").try_exists()?{return Ok(ActivityPage{entries:Vec::new(),next:None});}
  let mut sessions=LocalIndex::open(&self.root)?.activity_page(after,limit)?;
  let more=sessions.len()>limit;sessions.truncate(limit);
  let next=if more{sessions.last().map(|s|ActivityCursor{opened_at:s.opened_at,id:s.id})}else{None};
  let mut entries=Vec::new();
  for session in sessions{
   let book=self.lookup_book(&session.edition.to_string())?;
   if session.opened_offset>book.bytes as u64||session.spans.iter().any(|s|s.end>book.bytes as u64){return Err(Error::Integrity("activity coordinate out of bounds".into()));}
   entries.push(ActivityEntry{session,book});
  }Ok(ActivityPage{entries,next})
 }
}
