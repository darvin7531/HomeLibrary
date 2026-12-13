use super::Library;
use crate::{Error,Result,activity::{TxtActivity,ActivitySample,ActivityCursor,ActivityEntry,ActivityPage},storage::{media::MediaStore,local_media::LocalIndex}};
use uuid::Uuid;
use std::time::{SystemTime,UNIX_EPOCH};
use crate::activity::{AudioActivity,AudioActivityEntry,AudioActivityPage,PlayedInterval};
impl Library{
 /// Record an opening separately from observed reading. No signed journal,
 /// checkpoint mutation or inferred coverage. New start retires old producer.
 pub fn start_txt_activity(&mut self,edition:Uuid,opened_offset:i64,expected_revision:i64)->Result<TxtActivity>{
  self.start_txt_pass(edition,opened_offset,expected_revision,false)
 }
 pub fn start_txt_pass(&mut self,edition:Uuid,opened_offset:i64,expected_revision:i64,repeat:bool)->Result<TxtActivity>{
  if repeat&&opened_offset!=0{return Err(Error::Invalid("repeat starts at beginning".into()));}
  let book=self.lookup_book(&edition.to_string())?;
  let current=self.resume(&book.edition_id)?;
  if current.revision!=expected_revision{return Err(Error::Conflict{expected:expected_revision,actual:current.revision});}
  if current.byte_offset!=opened_offset{return Err(Error::Invalid("opening coordinate changed".into()));}
  self.checkpoint_cache.validate(&self.cas,&book,opened_offset)?;
  let now=SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_|Error::Invalid("clock before epoch".into()))?;
  let opened_at=u64::try_from(now.as_millis()).map_err(|_|Error::Invalid("clock out of range".into()))?;
  let session=TxtActivity{id:Uuid::new_v4(),edition,opened_at,opened_offset:opened_offset as u64,active_ms:0,revision:0,spans:Vec::new()};
  MediaStore::open(&self.root,self.disk_policy)?;
  LocalIndex::open(&self.root)?.start_activity(&session,repeat)?;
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
  let index=LocalIndex::open(&self.root)?;
  let mut sessions=index.activity_page(after,limit)?;
  let more=sessions.len()>limit;sessions.truncate(limit);
  let next=if more{sessions.last().map(|s|ActivityCursor{opened_at:s.opened_at,id:s.id})}else{None};
  let mut entries=Vec::new();
  for session in sessions{
   let book=self.lookup_book(&session.edition.to_string())?;
   if session.opened_offset>book.bytes as u64||session.spans.iter().any(|s|s.end>book.bytes as u64){return Err(Error::Integrity("activity coordinate out of bounds".into()));}
   let pass_no=index.reading_pass("txt",&session)?;
   entries.push(ActivityEntry{session,book,pass_no});
  }Ok(ActivityPage{entries,next})
 }
}

impl Library{
 /// Only native playback adapters call this after obtaining a duration.
 /// One audio producer, independent of TXT and of the durable checkpoint.
 pub fn start_audio_activity(&mut self,edition:Uuid,group:Option<Uuid>,position_ms:u64,duration_ms:u64)->Result<AudioActivity>{
  self.active_audio_activity=None;
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(edition.to_string()));}
  let index=LocalIndex::open(&self.root)?;
  let item=index.get(edition)?;
  if !item.format.is_audio(){return Err(Error::Invalid("not an audio edition".into()));}
  if let Some(id)=group{
   let book=self.audiobook(id)?;
   if book.chapters.get(book.current as usize).map(|m|m.id)!=Some(edition){return Err(Error::Invalid("audio group selection changed".into()));}
  }
  let now=SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_|Error::Invalid("clock before epoch".into()))?;
  let activity=AudioActivity{session:TxtActivity{id:Uuid::new_v4(),edition,opened_at:u64::try_from(now.as_millis()).map_err(|_|Error::Invalid("clock out of range".into()))?,opened_offset:position_ms,active_ms:0,revision:0,spans:Vec::new()},duration_ms,group};
  activity.check()?;index.start_audio_activity(&activity)?;
  self.active_audio_activity=Some(activity.session.id);Ok(activity)
 }
 pub fn record_audio_activity(&mut self,id:Uuid,expected_revision:u64,interval:PlayedInterval)->Result<AudioActivity>{
  interval.check()?;
  if self.active_audio_activity!=Some(id){return Err(Error::Invalid("retired audio observation producer".into()));}
  LocalIndex::open(&self.root)?.update_audio_activity(id,expected_revision,interval)
 }
 pub fn audio_activity_page(&self,after:Option<ActivityCursor>,limit:usize)->Result<AudioActivityPage>{
  if !(1..=32).contains(&limit)||after.is_some_and(|a|a.id.is_nil()||a.opened_at>i64::MAX as u64){return Err(Error::Invalid("invalid audio activity page".into()));}
  if !self.root.join("local-media.db").try_exists()?{return Ok(AudioActivityPage{entries:Vec::new(),next:None});}
  let index=LocalIndex::open(&self.root)?;
  let mut sessions=index.audio_activity_page(after,limit)?;
  let more=sessions.len()>limit;sessions.truncate(limit);
  let next=if more{sessions.last().map(|s|ActivityCursor{opened_at:s.session.opened_at,id:s.session.id})}else{None};
  let mut entries=Vec::new();
  for activity in sessions{
   let item=index.get(activity.session.edition)?;
   if !item.format.is_audio(){return Err(Error::Integrity("audio activity owner format".into()));}
   let group_title=if let Some(id)=activity.group{let group=self.audiobook(id)?;if !group.chapters.iter().any(|m|m.id==item.id){return Err(Error::Integrity("audio activity group owner".into()));}Some(group.title)}else{None};
   entries.push(AudioActivityEntry{activity,item,group_title});
  }Ok(AudioActivityPage{entries,next})
 }
}

use crate::activity::{DocumentActivity,DocumentSpace,DocumentActivityEntry,DocumentActivityPage};
impl Library{
 /// Native adapters obtain and validate the coordinate using the already
 /// verified parser/renderer session; the core checks exact source identity,
 /// checkpoint, bounds and producer lifetime without re-parsing documents.
 pub fn start_document_activity(&mut self,edition:Uuid,source_hash:[u8;32],space:DocumentSpace,opened_offset:u64,expected_revision:u64)->Result<DocumentActivity>{
  self.start_document_pass(edition,source_hash,space,opened_offset,expected_revision,false)
 }
 pub fn start_document_pass(&mut self,edition:Uuid,source_hash:[u8;32],space:DocumentSpace,opened_offset:u64,expected_revision:u64,repeat:bool)->Result<DocumentActivity>{
  if repeat&&opened_offset!=0{return Err(Error::Invalid("repeat starts at beginning".into()));}
  space.check()?;
  if !self.root.join("local-media.db").try_exists()?{return Err(Error::NotFound(edition.to_string()));}
  let index=LocalIndex::open(&self.root)?;let item=index.get(edition)?;
  if item.hash!=source_hash||!space.matches_format(item.format){return Err(Error::Invalid("document activity identity changed".into()));}
  let (offset,revision)=match space{
   DocumentSpace::Ebook{fingerprint,text_len}=>{let p=index.ebook_checkpoint(edition,fingerprint,text_len)?;(p.byte_offset,p.revision)}
   DocumentSpace::Pdf{pages}=>{let p=index.pdf_checkpoint(edition,pages)?;((p.page-1) as u64,p.revision)}
  };
  if revision!=expected_revision||offset!=opened_offset{return Err(Error::Invalid("document opening checkpoint changed".into()));}
  let now=SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_|Error::Invalid("clock before epoch".into()))?;
  let a=DocumentActivity{session:TxtActivity{id:Uuid::new_v4(),edition,opened_at:u64::try_from(now.as_millis()).map_err(|_|Error::Invalid("clock out of range".into()))?,opened_offset,active_ms:0,revision:0,spans:Vec::new()},source_hash,space};
  a.check()?;index.start_document_activity(&a,repeat)?;
  self.active_document_activity=Some(a.session.id);Ok(a)
 }
 pub fn record_document_activity(&mut self,id:Uuid,sample:ActivitySample)->Result<DocumentActivity>{
  sample.check()?;
  if self.active_document_activity!=Some(id){return Err(Error::Invalid("retired document observation producer".into()));}
  let index=LocalIndex::open(&self.root)?;let a=index.document_activity(id)?;
  let item=index.get(a.session.edition)?;
  if item.hash!=a.source_hash||!a.space.matches_format(item.format){return Err(Error::Integrity("document activity identity changed".into()));}
  index.update_document_activity(a,sample)
 }
 pub fn document_activity_page(&self,after:Option<ActivityCursor>,limit:usize)->Result<DocumentActivityPage>{
  if !(1..=32).contains(&limit)||after.is_some_and(|a|a.id.is_nil()||a.opened_at>i64::MAX as u64){return Err(Error::Invalid("invalid activity page".into()));}
  if !self.root.join("local-media.db").try_exists()?{return Ok(DocumentActivityPage{entries:Vec::new(),next:None});}
  let index=LocalIndex::open(&self.root)?;
  let mut sessions=index.document_activity_page(after,limit)?;
  let more=sessions.len()>limit;sessions.truncate(limit);
  let next=if more{sessions.last().map(|s|ActivityCursor{opened_at:s.session.opened_at,id:s.session.id})}else{None};
  let mut entries=Vec::new();
  for activity in sessions{
   let item=index.get(activity.session.edition)?;
   if item.hash!=activity.source_hash||!activity.space.matches_format(item.format){return Err(Error::Integrity("document activity owner mismatch".into()));}
   let pass_no=index.reading_pass("document",&activity.session)?;
   entries.push(DocumentActivityEntry{activity,item,pass_no});
  }Ok(DocumentActivityPage{entries,next})
 }
}
