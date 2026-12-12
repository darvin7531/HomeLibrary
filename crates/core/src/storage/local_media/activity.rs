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
 pub(crate) fn start_activity(&self,s:&TxtActivity)->Result<()>{
  s.check()?;
  let n:i64=self.0.query_row("SELECT count(*) FROM txt_activity",[],|r|r.get(0))?;
  if n>=MAX_TXT_SESSIONS as i64{return Err(Error::Invalid("local TXT activity capacity reached; existing sessions preserved".into()));}
  self.0.execute("INSERT INTO txt_activity VALUES(?1,?2,?3,?4,0,0,'')",params![s.id.as_bytes().as_slice(),s.edition.as_bytes().as_slice(),s.opened_at as i64,s.opened_offset as i64])?;
  Ok(())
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
