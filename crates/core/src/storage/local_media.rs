//! Local media index is deliberately distinct from signed shared manifests.
use crate::{Error,Result,local_media::{LocalMedia,LocalMediaPage,validate_item},media::MediaFormat};
use rusqlite::{Connection,OptionalExtension,params};
use std::path::Path;
use uuid::Uuid;
pub(crate) struct LocalIndex(Connection);
fn row(r:&rusqlite::Row<'_>)->rusqlite::Result<LocalMedia>{
 let id:Vec<u8>=r.get(0)?;let format:String=r.get(2)?;let hash:Vec<u8>=r.get(3)?;
 let invalid=||rusqlite::Error::InvalidQuery;
 let m=LocalMedia{id:Uuid::from_slice(&id).map_err(|_|invalid())?,title:r.get(1)?,
 format:MediaFormat::from_extension(&format).map_err(|_|invalid())?,
 hash:hash.try_into().map_err(|_|invalid())?,bytes:u64::try_from(r.get::<_,i64>(4)?).map_err(|_|invalid())?,
 position_ms:u64::try_from(r.get::<_,i64>(5)?).map_err(|_|invalid())?,revision:u64::try_from(r.get::<_,i64>(6)?).map_err(|_|invalid())?};
 validate_item(&m).map_err(|_|invalid())?;Ok(m)
}
const COLS:&str="id,title,format,hash,bytes,position_ms,revision";
impl LocalIndex{
 pub(crate) fn open(root:&Path)->Result<Self>{
  let path=root.join("local-media.db");
  let c=Connection::open(path)?;
  c.pragma_update(None,"synchronous","FULL")?;
  let version:i64=c.pragma_query_value(None,"user_version",|r|r.get(0))?;
  match version{
   0=>c.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE local_media(id BLOB PRIMARY KEY CHECK(length(id)=16),title TEXT NOT NULL,
      format TEXT NOT NULL,hash BLOB NOT NULL CHECK(length(hash)=32),bytes INTEGER NOT NULL CHECK(bytes>0),
      position_ms INTEGER NOT NULL DEFAULT 0 CHECK(position_ms>=0),revision INTEGER NOT NULL DEFAULT 0 CHECK(revision>=0),
      UNIQUE(hash,format)) STRICT, WITHOUT ROWID;
      PRAGMA user_version=1; COMMIT;")?,
   1=>{},_=>return Err(Error::Schema("local media index version".into()))
  }
  crate::storage::sync_dir(root)?;Ok(Self(c))
 }
 pub(crate) fn get(&self,id:Uuid)->Result<LocalMedia>{
  self.0.query_row(&format!("SELECT {COLS} FROM local_media WHERE id=?1"),[id.as_bytes().as_slice()],row).optional()?.ok_or_else(||Error::NotFound(id.to_string()))
 }
 pub(crate) fn by_hash(&self,hash:&[u8;32],format:MediaFormat)->Result<Option<LocalMedia>>{
  Ok(self.0.query_row(&format!("SELECT {COLS} FROM local_media WHERE hash=?1 AND format=?2"),params![&hash[..],format.extension()],row).optional()?)
 }
 pub(crate) fn insert(&self,m:&LocalMedia)->Result<()>{
  validate_item(m)?;
  self.0.execute("INSERT INTO local_media(id,title,format,hash,bytes) VALUES(?1,?2,?3,?4,?5)",
   params![m.id.as_bytes().as_slice(),m.title,m.format.extension(),&m.hash[..],m.bytes as i64])?;Ok(())
 }
 pub(crate) fn page(&self,after:Uuid,limit:usize)->Result<LocalMediaPage>{
  if !(1..=128).contains(&limit){return Err(Error::Invalid("local media page limit".into()));}
  let mut stmt=self.0.prepare(&format!("SELECT {COLS} FROM local_media WHERE id>?1 ORDER BY id LIMIT ?2"))?;
  let mut items=stmt.query_map(params![after.as_bytes().as_slice(),(limit+1) as i64],row)?.collect::<rusqlite::Result<Vec<_>>>()?;
  let more=items.len()>limit;if more{items.pop();}
  let next=if more{items.last().map(|m|m.id)}else{None};Ok(LocalMediaPage{items,next})
 }
 pub(crate) fn checkpoint(&self,id:Uuid,position:u64,expected:u64)->Result<LocalMedia>{
  if position>i64::MAX as u64||expected>=i64::MAX as u64{return Err(Error::Invalid("audio checkpoint bounds".into()));}
  let m=self.get(id)?;
  if !m.format.is_audio(){return Err(Error::Invalid("not audio".into()));}
  if m.revision!=expected{return Err(Error::Conflict{expected:expected as i64,actual:m.revision as i64});}
  if m.position_ms==position{return Ok(m);}
  let n=self.0.execute("UPDATE local_media SET position_ms=?1,revision=revision+1 WHERE id=?2 AND revision=?3",
    params![position as i64,id.as_bytes().as_slice(),expected as i64])?;
  if n!=1{return Err(Error::Integrity("checkpoint changed".into()));}
  self.get(id)
 }
}
