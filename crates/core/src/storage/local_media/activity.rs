use super::LocalIndex;
use crate::{Error,Result,activity::{TxtActivity,ActivitySample,ActivityCursor,MAX_TXT_SESSIONS}};
use rusqlite::params;
use uuid::Uuid;
pub(crate) const ACTIVITY_COLS:&str="id,edition,opened_at,opened_offset,active_ms,revision,spans";
pub(crate) fn activity_row(r:&rusqlite::Row<'_>)->Result<TxtActivity>{
 let uuid=|raw:Vec<u8>|Uuid::from_slice(&raw).map_err(|_|Error::Integrity("invalid activity UUID".into()));
 let number=|n:i64|u64::try_from(n).map_err(|_|Error::Integrity("negative activity value".into()));
 let s=TxtActivity{id:uuid(r.get(0)?)?,edition:uuid(r.get(1)?)?,opened_at:number(r.get(2)?)?,opened_offset:number(r.get(3)?)?,
  active_ms:number(r.get(4)?)?,revision:number(r.get(5)?)?,spans:TxtActivity::decode_spans(&r.get::<_,String>(6)?)?};
 s.check()?;Ok(s)
}
impl LocalIndex{
 pub(crate) fn start_activity(&self,s:&TxtActivity,repeat:bool)->Result<()>{
  s.check()?;
  let n:i64=self.0.query_row("SELECT count(*) FROM txt_activity",[],|r|r.get(0))?;
  if n>=MAX_TXT_SESSIONS as i64{return Err(Error::Invalid("local TXT activity capacity reached; existing sessions preserved".into()));}
  let tx=self.0.unchecked_transaction()?;
  tx.execute("INSERT INTO txt_activity VALUES(?1,?2,?3,?4,0,0,'')",params![s.id.as_bytes().as_slice(),s.edition.as_bytes().as_slice(),s.opened_at as i64,s.opened_offset as i64])?;
  attach_pass(&tx,"txt",s,repeat)?;
  tx.commit()?;Ok(())
 }
 pub(crate) fn activity(&self,id:Uuid)->Result<TxtActivity>{
  let mut q=self.0.prepare(&format!("SELECT {ACTIVITY_COLS} FROM txt_activity WHERE id=?1"))?;
  let mut rows=q.query([id.as_bytes().as_slice()])?;
  activity_row(rows.next()?.ok_or_else(||Error::NotFound(id.to_string()))?)
 }
 pub(crate) fn update_activity(&self,id:Uuid,sample:ActivitySample)->Result<TxtActivity>{
  let previous=self.activity(id)?;
  let expected=previous.revision;let next=previous.apply(sample)?;
  let n=self.0.execute("UPDATE txt_activity SET active_ms=?1,revision=?2,spans=?3 WHERE id=?4 AND revision=?5",
    params![next.active_ms as i64,next.revision as i64,next.encode_spans(),id.as_bytes().as_slice(),expected as i64])?;
  if n!=1{return Err(Error::Integrity("activity revision changed".into()));}
  Ok(next)
 }
 pub(crate) fn activity_page(&self,after:Option<ActivityCursor>,limit:usize)->Result<Vec<TxtActivity>>{
  let mut q=self.0.prepare(&format!("SELECT {ACTIVITY_COLS} FROM txt_activity WHERE ?1 IS NULL OR opened_at<?1 OR (opened_at=?1 AND id<?2) ORDER BY opened_at DESC,id DESC LIMIT ?3"))?;
  let mut rows=q.query(params![after.map(|a|a.opened_at as i64),after.map(|a|a.id.as_bytes().to_vec()),(limit+1) as i64])?;
  let mut items=Vec::new();while let Some(r)=rows.next()?{items.push(activity_row(r)?);}Ok(items)
 }
}

use crate::activity::{AudioActivity,PlayedInterval,MAX_AUDIO_SESSIONS};
pub(crate) const AUDIO_ACTIVITY_COLS:&str="id,edition,opened_at,opened_offset,active_ms,revision,spans,duration_ms,group_id";
pub(crate) fn audio_activity_row(r:&rusqlite::Row<'_>)->Result<AudioActivity>{
 let group=r.get::<_,Option<Vec<u8>>>(8)?.map(|b|Uuid::from_slice(&b).map_err(|_|Error::Integrity("invalid audio group ID".into()))).transpose()?;
 let a=AudioActivity{session:activity_row(r)?,duration_ms:u64::try_from(r.get::<_,i64>(7)?).map_err(|_|Error::Integrity("invalid audio duration".into()))?,group};
 a.check()?;Ok(a)
}
impl LocalIndex{
 pub(crate) fn start_audio_activity(&self,a:&AudioActivity)->Result<()>{
  a.check()?;let s=&a.session;
  let n:i64=self.0.query_row("SELECT count(*) FROM audio_activity",[],|r|r.get(0))?;
  if n>=MAX_AUDIO_SESSIONS as i64{return Err(Error::Invalid("local audio activity capacity reached; existing sessions preserved".into()));}
  self.0.execute("INSERT INTO audio_activity VALUES(?1,?2,?3,?4,0,0,'',?5,?6)",params![s.id.as_bytes().as_slice(),s.edition.as_bytes().as_slice(),s.opened_at as i64,s.opened_offset as i64,a.duration_ms as i64,a.group.map(|g|g.as_bytes().to_vec())])?;
  Ok(())
 }
 fn audio_activity(&self,id:Uuid)->Result<AudioActivity>{
  let mut q=self.0.prepare(&format!("SELECT {AUDIO_ACTIVITY_COLS} FROM audio_activity WHERE id=?1"))?;
  let mut rows=q.query([id.as_bytes().as_slice()])?;
  audio_activity_row(rows.next()?.ok_or_else(||Error::NotFound(id.to_string()))?)
 }
 pub(crate) fn update_audio_activity(&self,id:Uuid,expected_revision:u64,interval:PlayedInterval)->Result<AudioActivity>{
  interval.check()?;
  let mut a=self.audio_activity(id)?;
  let sample=ActivitySample{expected_revision,active_ms:interval.elapsed_ms,spans:vec![crate::history::Interval{start:interval.start,end:interval.end}]};
  a.session=a.session.apply(sample)?;a.check()?;
  let s=&a.session;
  let n=self.0.execute("UPDATE audio_activity SET active_ms=?1,revision=?2,spans=?3 WHERE id=?4 AND revision=?5",params![s.active_ms as i64,s.revision as i64,s.encode_spans(),id.as_bytes().as_slice(),expected_revision as i64])?;
  if n!=1{return Err(Error::Integrity("audio activity revision changed".into()));}
  Ok(a)
 }
 pub(crate) fn audio_activity_page(&self,after:Option<ActivityCursor>,limit:usize)->Result<Vec<AudioActivity>>{
  let mut q=self.0.prepare(&format!("SELECT {AUDIO_ACTIVITY_COLS} FROM audio_activity WHERE ?1 IS NULL OR opened_at<?1 OR (opened_at=?1 AND id<?2) ORDER BY opened_at DESC,id DESC LIMIT ?3"))?;
  let mut rows=q.query(params![after.map(|a|a.opened_at as i64),after.map(|a|a.id.as_bytes().to_vec()),(limit+1) as i64])?;
  let mut items=Vec::new();while let Some(r)=rows.next()?{items.push(audio_activity_row(r)?);}Ok(items)
 }
}

use crate::activity::{DocumentActivity,DocumentSpace,MAX_DOCUMENT_SESSIONS};
pub(crate) const DOCUMENT_ACTIVITY_COLS:&str="id,edition,opened_at,opened_offset,active_ms,revision,spans,source_hash,kind,fingerprint,total";
pub(crate) fn document_activity_row(r:&rusqlite::Row<'_>)->Result<DocumentActivity>{
 let digest=|raw:Vec<u8>|<[u8;32]>::try_from(raw).map_err(|_|Error::Integrity("invalid document activity digest".into()));
 let kind:String=r.get(8)?;let fingerprint:Option<Vec<u8>>=r.get(9)?;
 let total=u64::try_from(r.get::<_,i64>(10)?).map_err(|_|Error::Integrity("invalid document activity length".into()))?;
 let space=match (kind.as_str(),fingerprint){
  ("ebook",Some(fp))=>DocumentSpace::Ebook{fingerprint:digest(fp)?,text_len:total},
  ("pdf",None)=>DocumentSpace::Pdf{pages:u32::try_from(total).map_err(|_|Error::Integrity("invalid PDF activity pages".into()))?},
  _=>return Err(Error::Integrity("invalid document activity kind".into()))
 };
 let a=DocumentActivity{session:activity_row(r)?,source_hash:digest(r.get(7)?)?,space};a.check()?;Ok(a)
}
impl LocalIndex{
 pub(crate) fn start_document_activity(&self,a:&DocumentActivity,repeat:bool)->Result<()>{
  a.check()?;let s=&a.session;
  let n:i64=self.0.query_row("SELECT count(*) FROM document_activity",[],|r|r.get(0))?;
  if n>=MAX_DOCUMENT_SESSIONS as i64{return Err(Error::Invalid("document activity capacity reached; existing sessions preserved".into()));}
  let (kind,fp)=match a.space{DocumentSpace::Ebook{fingerprint,..}=>("ebook",Some(fingerprint.to_vec())),DocumentSpace::Pdf{..}=>("pdf",None)};
  let tx=self.0.unchecked_transaction()?;
  tx.execute("INSERT INTO document_activity VALUES(?1,?2,?3,?4,0,0,'',?5,?6,?7,?8)",params![s.id.as_bytes().as_slice(),s.edition.as_bytes().as_slice(),s.opened_at as i64,s.opened_offset as i64,&a.source_hash[..],kind,fp,a.space.total() as i64])?;
  attach_pass(&tx,"document",s,repeat)?;
  tx.commit()?;Ok(())
 }
 pub(crate) fn document_activity(&self,id:Uuid)->Result<DocumentActivity>{
  let mut q=self.0.prepare(&format!("SELECT {DOCUMENT_ACTIVITY_COLS} FROM document_activity WHERE id=?1"))?;
  let mut rows=q.query([id.as_bytes().as_slice()])?;
  document_activity_row(rows.next()?.ok_or_else(||Error::NotFound(id.to_string()))?)
 }
 pub(crate) fn update_document_activity(&self,mut a:DocumentActivity,sample:ActivitySample)->Result<DocumentActivity>{
  let expected=sample.expected_revision;
  a.session=a.session.apply(sample)?;a.check()?;
  let s=&a.session;
  let n=self.0.execute("UPDATE document_activity SET active_ms=?1,revision=?2,spans=?3 WHERE id=?4 AND revision=?5",params![s.active_ms as i64,s.revision as i64,s.encode_spans(),s.id.as_bytes().as_slice(),expected as i64])?;
  if n!=1{return Err(Error::Integrity("document activity revision changed".into()));}Ok(a)
 }
 pub(crate) fn document_activity_page(&self,after:Option<ActivityCursor>,limit:usize)->Result<Vec<DocumentActivity>>{
  let mut q=self.0.prepare(&format!("SELECT {DOCUMENT_ACTIVITY_COLS} FROM document_activity WHERE ?1 IS NULL OR opened_at<?1 OR (opened_at=?1 AND id<?2) ORDER BY opened_at DESC,id DESC LIMIT ?3"))?;
  let mut rows=q.query(params![after.map(|a|a.opened_at as i64),after.map(|a|a.id.as_bytes().to_vec()),(limit+1) as i64])?;
  let mut items=Vec::new();while let Some(r)=rows.next()?{items.push(document_activity_row(r)?);}Ok(items)
 }
}

fn attach_pass(tx:&rusqlite::Transaction<'_>,kind:&str,s:&TxtActivity,repeat:bool)->Result<()>{
 if repeat&&s.opened_offset!=0{return Err(Error::Invalid("repeat starts at beginning".into()));}
 let latest:i64=tx.query_row("SELECT COALESCE(MAX(pass_no),0) FROM reading_pass_session WHERE kind=?1 AND edition=?2 AND first=1",params![kind,s.edition.as_bytes().as_slice()],|r|r.get(0))?;
 let pass=latest.checked_add(i64::from(repeat)).ok_or_else(||Error::Invalid("reading pass limit".into()))?;
 if pass==0{return Ok(());}
 if !(1..=4096).contains(&pass){return Err(Error::Invalid("reading pass limit".into()));}
 tx.execute("INSERT INTO reading_pass_session VALUES(?1,?2,?3,?4,?5)",params![kind,s.id.as_bytes().as_slice(),s.edition.as_bytes().as_slice(),pass,i64::from(repeat)])?;
 Ok(())
}
impl LocalIndex{
 pub(crate) fn reading_pass(&self,kind:&str,s:&TxtActivity)->Result<u32>{
  use rusqlite::OptionalExtension;
  let row:Option<(Vec<u8>,i64,i64)>=self.0.query_row("SELECT edition,pass_no,first FROM reading_pass_session WHERE kind=?1 AND session_id=?2",params![kind,s.id.as_bytes().as_slice()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
  match row{
   None=>Ok(0),
   Some((edition,n,first))=>{
    if edition.as_slice()!=s.edition.as_bytes()||!(1..=4096).contains(&n)||!(0..=1).contains(&first)||(first==1&&s.opened_offset!=0){return Err(Error::Integrity("invalid reading pass association".into()));}
    let start:i64=self.0.query_row("SELECT count(*) FROM reading_pass_session WHERE kind=?1 AND edition=?2 AND pass_no=?3 AND first=1",params![kind,edition,n],|r|r.get(0))?;
    if start!=1{return Err(Error::Integrity("missing reading pass start".into()));}
    Ok(n as u32)
   }
  }
 }
}
