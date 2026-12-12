use super::LocalIndex;
use crate::{Error,Result,local_media::{Collection,CollectionMember,SeriesKind,MAX_COLLECTIONS,MAX_COLLECTION_MEMBERS,collection_name}};
use rusqlite::{OptionalExtension,params};
use uuid::Uuid;

fn uuid(raw:Vec<u8>)->Result<Uuid>{
 let id=Uuid::from_slice(&raw).map_err(|_|Error::Integrity("invalid collection UUID".into()))?;
 if id.is_nil(){return Err(Error::Integrity("nil collection UUID".into()));}Ok(id)
}
impl LocalIndex{
 pub(crate) fn collection(&self,id:Uuid)->Result<Collection>{
  let (name,rev):(String,i64)=self.0.query_row("SELECT name,revision FROM user_collection WHERE id=?1",[id.as_bytes().as_slice()],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or_else(||Error::NotFound(id.to_string()))?;
  if rev<=0||rev==i64::MAX||collection_name(&name)?!=name{return Err(Error::Integrity("invalid collection record".into()));}
  let mut q=self.0.prepare("SELECT kind,id FROM collection_member WHERE collection_id=?1 ORDER BY kind,id LIMIT ?2")?;
  let mut rows=q.query(params![id.as_bytes().as_slice(),(MAX_COLLECTION_MEMBERS+1) as i64])?;
  let mut members=Vec::new();
  while let Some(r)=rows.next()?{
   if members.len()>=MAX_COLLECTION_MEMBERS{return Err(Error::Integrity("collection member limit".into()));}
   members.push(CollectionMember{kind:SeriesKind::from_label(&r.get::<_,String>(0)?)?,id:uuid(r.get(1)?)?});
  }
  Ok(Collection{id,name,revision:rev as u64,members})
 }
 pub(crate) fn collections(&self)->Result<Vec<Collection>>{
  let mut q=self.0.prepare("SELECT id FROM user_collection ORDER BY name,id LIMIT ?1")?;
  let mut rows=q.query([(MAX_COLLECTIONS+1) as i64])?;
  let mut result=Vec::new();
  while let Some(r)=rows.next()?{
   if result.len()>=MAX_COLLECTIONS{return Err(Error::Integrity("collection count limit".into()));}
   result.push(self.collection(uuid(r.get(0)?)?)?);
  }Ok(result)
 }
 pub(crate) fn create_collection(&self,name:&str)->Result<Collection>{
  let name=collection_name(name)?;
  let count:i64=self.0.query_row("SELECT count(*) FROM user_collection",[],|r|r.get(0))?;
  if count>=MAX_COLLECTIONS as i64{return Err(Error::Invalid("collection count limit".into()));}
  let id=Uuid::new_v4();
  self.0.execute("INSERT INTO user_collection(id,name,revision) VALUES(?1,?2,1)",params![id.as_bytes().as_slice(),name])?;
  self.collection(id)
 }
 fn collection_guard(&self,id:Uuid,expected:u64)->Result<Collection>{
  if expected>=i64::MAX as u64{return Err(Error::Invalid("collection revision bounds".into()));}
  let old=self.collection(id)?;
  if old.revision!=expected{return Err(Error::Conflict{expected:expected as i64,actual:old.revision as i64});}
  Ok(old)
 }
 fn collection_next(old:&Collection)->Result<()>{
  if old.revision>=i64::MAX as u64-1{return Err(Error::Invalid("collection revision exhausted".into()));}Ok(())
 }
 pub(crate) fn rename_collection(&self,id:Uuid,name:&str,expected:u64)->Result<Collection>{
  let name=collection_name(name)?;let old=self.collection_guard(id,expected)?;
  if name==old.name{return Ok(old);}
  Self::collection_next(&old)?;
  self.0.execute("UPDATE user_collection SET name=?1,revision=revision+1 WHERE id=?2",params![name,id.as_bytes().as_slice()])?;
  self.collection(id)
 }
 pub(crate) fn set_collection_member(&mut self,id:Uuid,member:CollectionMember,present:bool,expected:u64)->Result<Collection>{
  let old=self.collection_guard(id,expected)?;
  if old.members.contains(&member)==present{return Ok(old);}
  if present&&old.members.len()>=MAX_COLLECTION_MEMBERS{return Err(Error::Invalid("collection member limit".into()));}
  Self::collection_next(&old)?;
  let tx=self.0.transaction()?;
  let kind=Self::tags_kind(member.kind);
  if present{tx.execute("INSERT INTO collection_member(collection_id,kind,id) VALUES(?1,?2,?3)",params![id.as_bytes().as_slice(),kind,member.id.as_bytes().as_slice()])?;}
  else{tx.execute("DELETE FROM collection_member WHERE collection_id=?1 AND kind=?2 AND id=?3",params![id.as_bytes().as_slice(),kind,member.id.as_bytes().as_slice()])?;}
  tx.execute("UPDATE user_collection SET revision=revision+1 WHERE id=?1",[id.as_bytes().as_slice()])?;
  tx.commit()?;self.collection(id)
 }
 pub(crate) fn delete_collection(&self,id:Uuid,expected:u64)->Result<()>{
  self.collection_guard(id,expected)?;
  self.0.execute("DELETE FROM user_collection WHERE id=?1",[id.as_bytes().as_slice()])?;
  Ok(())
 }
}
