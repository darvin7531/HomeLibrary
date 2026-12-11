//! Bounded latest-head store. Only the single Library owner writes here.
use crate::{Error,Result,media_bookmark::{MediaBookmark,BookmarkReceipt,BOOKMARK_BYTES,BOOKMARK_PAGE_LIMIT,MAX_BOOKMARK_HEADS},replication::DeviceId};
use rusqlite::{Connection,OptionalExtension,params};
use std::path::Path;
use uuid::Uuid;
pub(crate) struct BookmarkStore(Connection);
impl BookmarkStore{
 pub(crate) fn open(root:&Path,create:bool)->Result<Option<Self>>{
  let path=root.join("media-bookmarks.db");
  if !path.try_exists()?&&!create{return Ok(None);}
  let c=Connection::open(path)?;
  c.pragma_update(None,"synchronous","FULL")?;
  let version:i64=c.pragma_query_value(None,"user_version",|r|r.get(0))?;
  match version{
   0 if create=>c.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE bookmark_head(author BLOB NOT NULL CHECK(length(author)=16),
      edition BLOB NOT NULL CHECK(length(edition)=16),packet BLOB NOT NULL CHECK(length(packet)=273),
      PRIMARY KEY(author,edition)) STRICT, WITHOUT ROWID;
      PRAGMA user_version=1; COMMIT;")?,
   1=>{},_=>return Err(Error::Schema("media bookmark store version".into())),
  }
  crate::storage::sync_dir(root)?;Ok(Some(Self(c)))
 }
 fn decode(author:&[u8],edition:&[u8],packet:&[u8])->Result<MediaBookmark>{
  if packet.len()!=BOOKMARK_BYTES{return Err(Error::Integrity("stored bookmark packet size".into()));}
  let m=MediaBookmark::decode(packet)?;
  if m.author.0.as_bytes()!=author||m.edition.as_bytes()!=edition{return Err(Error::Integrity("stored bookmark key mismatch".into()));}Ok(m)
 }
 pub(crate) fn get(&self,author:DeviceId,edition:Uuid)->Result<Option<MediaBookmark>>{
  self.0.query_row("SELECT packet FROM bookmark_head WHERE author=?1 AND edition=?2",
   params![author.0.as_bytes().as_slice(),edition.as_bytes().as_slice()],|r|r.get::<_,Vec<u8>>(0)).optional()?
   .map(|p|Self::decode(author.0.as_bytes(),edition.as_bytes(),&p)).transpose()
 }
 pub(crate) fn page(&self,author:DeviceId,after:Uuid,limit:usize)->Result<Vec<MediaBookmark>>{
  if !(1..=BOOKMARK_PAGE_LIMIT).contains(&limit){return Err(Error::Invalid("bookmark page limit".into()));}
  let mut q=self.0.prepare("SELECT edition,packet FROM bookmark_head WHERE author=?1 AND edition>?2 ORDER BY edition LIMIT ?3")?;
  let rows=q.query_map(params![author.0.as_bytes().as_slice(),after.as_bytes().as_slice(),limit as i64],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,Vec<u8>>(1)?)))?;
  let mut out=Vec::new();for row in rows{let (edition,packet)=row?;out.push(Self::decode(author.0.as_bytes(),&edition,&packet)?);}Ok(out)
 }
 pub(crate) fn put(&mut self,packets:&[MediaBookmark])->Result<BookmarkReceipt>{
  if packets.is_empty()||packets.len()>BOOKMARK_PAGE_LIMIT{return Err(Error::Invalid("bookmark batch limit".into()));}
  let tx=self.0.transaction()?;
  let mut n:i64=tx.query_row("SELECT count(*) FROM bookmark_head",[],|r|r.get(0))?;
  if n<0||n as usize>MAX_BOOKMARK_HEADS{return Err(Error::Integrity("bookmark capacity exceeded".into()));}
  let mut receipt=BookmarkReceipt::default();
  for p in packets{
   let author=p.author.0.as_bytes();let edition=p.edition.as_bytes();
   let old=tx.query_row("SELECT packet FROM bookmark_head WHERE author=?1 AND edition=?2",params![author.as_slice(),edition.as_slice()],|r|r.get::<_,Vec<u8>>(0)).optional()?;
   if let Some(raw)=old{
    let old=Self::decode(author,edition,&raw)?;
    if old.scope!=p.scope||old.authority!=p.authority||old.profile!=p.profile||old.creation!=p.creation||old.hash!=p.hash||old.format!=p.format||
     !old.position.coordinate.same_space(p.position.coordinate){return Err(Error::Invalid("bookmark coordinate identity changed".into()));}
    if old.position.revision>p.position.revision{receipt.unchanged+=1;continue;}
    if old.position.revision==p.position.revision{
     if old!=*p{return Err(Error::Invalid("conflicting bookmark at same revision".into()));}
     receipt.unchanged+=1;continue;
    }
   }else{if n as usize>=MAX_BOOKMARK_HEADS{return Err(Error::Invalid("bookmark capacity reached".into()));}n+=1;}
   tx.execute("INSERT INTO bookmark_head(author,edition,packet) VALUES(?1,?2,?3)
     ON CONFLICT(author,edition) DO UPDATE SET packet=excluded.packet",params![author.as_slice(),edition.as_slice(),p.encode()?])?;
   receipt.updated+=1;
  }
  tx.commit()?;Ok(receipt)
 }
}
