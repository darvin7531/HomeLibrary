//! Local media index is deliberately distinct from signed shared manifests.
use crate::{Error,Result,local_media::{LocalMedia,LocalMediaPage,EbookCheckpoint,check_ebook,PdfCheckpoint,check_pdf,MediaMetadata,MediaSeries,SeriesKind,CatalogTags,validate_item,Audiobook,AudiobookPage,check_audiobook,MAX_AUDIOBOOK_PAGE},media::MediaFormat};
use rusqlite::{Connection,OptionalExtension,params};
use std::path::Path;
use uuid::Uuid;
pub(crate) struct LocalIndex(Connection);
mod collections;
pub(super) mod activity;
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
   1|2|3|4|5|6|7|8|9|10|11|12|13|14=>{},_=>return Err(Error::Schema("local media index version".into()))
  }
  if version<2{
   c.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE ebook_checkpoint(id BLOB PRIMARY KEY REFERENCES local_media(id),fingerprint BLOB NOT NULL CHECK(length(fingerprint)=32),
      text_len INTEGER NOT NULL CHECK(text_len>0),byte_offset INTEGER NOT NULL CHECK(byte_offset>=0 AND byte_offset<=text_len),
      revision INTEGER NOT NULL CHECK(revision>0)) STRICT, WITHOUT ROWID;
      PRAGMA user_version=2; COMMIT;")?;
  }
  if version<3{
   c.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE pdf_checkpoint(id BLOB PRIMARY KEY REFERENCES local_media(id),pages INTEGER NOT NULL CHECK(pages>0),
      page INTEGER NOT NULL CHECK(page>0 AND page<=pages),revision INTEGER NOT NULL CHECK(revision>0)) STRICT, WITHOUT ROWID;
      PRAGMA user_version=3; COMMIT;")?;
  }
  if version<4{
   c.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE media_metadata(id BLOB PRIMARY KEY REFERENCES local_media(id),author TEXT NOT NULL,description TEXT NOT NULL,
      revision INTEGER NOT NULL CHECK(revision>0)) STRICT, WITHOUT ROWID;
      PRAGMA user_version=4; COMMIT;")?;
  }
  if version<5{
   c.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE audiobook(id BLOB PRIMARY KEY CHECK(length(id)=16),title TEXT NOT NULL,
      current INTEGER NOT NULL DEFAULT 0 CHECK(current>=0 AND current<512),
      revision INTEGER NOT NULL DEFAULT 0 CHECK(revision>=0)) STRICT, WITHOUT ROWID;
      CREATE TABLE audiobook_chapter(book_id BLOB NOT NULL REFERENCES audiobook(id) ON DELETE CASCADE,
      ordinal INTEGER NOT NULL CHECK(ordinal>=0 AND ordinal<512),
      media_id BLOB NOT NULL REFERENCES local_media(id),
      PRIMARY KEY(book_id,ordinal),UNIQUE(book_id,media_id)) STRICT, WITHOUT ROWID;
      PRAGMA user_version=5; COMMIT;")?;
  }
  if version<6{
   c.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE archive_object(hash BLOB PRIMARY KEY CHECK(length(hash)=32),bytes INTEGER NOT NULL CHECK(bytes>=22 AND bytes<=4294967295)) STRICT, WITHOUT ROWID;
      CREATE TABLE archive_member(archive_hash BLOB NOT NULL REFERENCES archive_object(hash),ordinal INTEGER NOT NULL CHECK(ordinal>=0 AND ordinal<=4095),
      name TEXT NOT NULL,edition BLOB NOT NULL CHECK(length(edition)=16),format TEXT NOT NULL,hash BLOB NOT NULL CHECK(length(hash)=32),bytes INTEGER NOT NULL CHECK(bytes>0),
      PRIMARY KEY(archive_hash,ordinal),UNIQUE(archive_hash,name)) STRICT, WITHOUT ROWID;
      CREATE INDEX archive_member_edition ON archive_member(edition,format,archive_hash,ordinal);
      PRAGMA user_version=6; COMMIT;")?;
  }
  if version<7{
   c.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE media_series(id BLOB PRIMARY KEY REFERENCES local_media(id),series TEXT NOT NULL,
      volume INTEGER CHECK(volume BETWEEN 1 AND 100000),revision INTEGER NOT NULL CHECK(revision>0),
      CHECK(series<>'' OR volume IS NULL)) STRICT, WITHOUT ROWID;
      PRAGMA user_version=7; COMMIT;")?;
  }
  if version<8{
   c.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE txt_series(id BLOB PRIMARY KEY CHECK(length(id)=16),series TEXT NOT NULL,
      volume INTEGER CHECK(volume BETWEEN 1 AND 100000),revision INTEGER NOT NULL CHECK(revision>0),
      CHECK(series<>'' OR volume IS NULL)) STRICT, WITHOUT ROWID;
      CREATE TABLE audiobook_series(id BLOB PRIMARY KEY REFERENCES audiobook(id),series TEXT NOT NULL,
      volume INTEGER CHECK(volume BETWEEN 1 AND 100000),revision INTEGER NOT NULL CHECK(revision>0),
      CHECK(series<>'' OR volume IS NULL)) STRICT, WITHOUT ROWID;
      PRAGMA user_version=8; COMMIT;")?;
  }
  if version<9{
   c.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE catalog_tags(kind TEXT NOT NULL CHECK(kind IN ('txt','media','audiobook')),
      id BLOB NOT NULL CHECK(length(id)=16),tags TEXT NOT NULL,revision INTEGER NOT NULL CHECK(revision>0),
      PRIMARY KEY(kind,id)) STRICT, WITHOUT ROWID;
      PRAGMA user_version=9; COMMIT;")?;
  }
  if version<10{
   c.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE user_collection(id BLOB PRIMARY KEY CHECK(length(id)=16),name TEXT NOT NULL,revision INTEGER NOT NULL CHECK(revision>0)) STRICT, WITHOUT ROWID;
      CREATE TABLE collection_member(collection_id BLOB NOT NULL REFERENCES user_collection(id) ON DELETE CASCADE,
      kind TEXT NOT NULL CHECK(kind IN ('txt','media','audiobook')),id BLOB NOT NULL CHECK(length(id)=16),
      PRIMARY KEY(collection_id,kind,id)) STRICT, WITHOUT ROWID;
      PRAGMA user_version=10; COMMIT;")?;
  }
  if version<11{
   c.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE txt_activity(id BLOB PRIMARY KEY CHECK(length(id)=16),edition BLOB NOT NULL CHECK(length(edition)=16),
      opened_at INTEGER NOT NULL CHECK(opened_at>=0),opened_offset INTEGER NOT NULL CHECK(opened_offset>=0),
      active_ms INTEGER NOT NULL CHECK(active_ms>=0),revision INTEGER NOT NULL CHECK(revision>=0),spans TEXT NOT NULL) STRICT, WITHOUT ROWID;
      CREATE INDEX txt_activity_order ON txt_activity(opened_at DESC,id DESC);
      PRAGMA user_version=11; COMMIT;")?;
  }
  if version<12{
   c.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE audio_activity(id BLOB PRIMARY KEY CHECK(length(id)=16),edition BLOB NOT NULL REFERENCES local_media(id),
      opened_at INTEGER NOT NULL CHECK(opened_at>=0),opened_offset INTEGER NOT NULL CHECK(opened_offset>=0),
      active_ms INTEGER NOT NULL CHECK(active_ms>=0),revision INTEGER NOT NULL CHECK(revision>=0),spans TEXT NOT NULL,
      duration_ms INTEGER NOT NULL CHECK(duration_ms>0),group_id BLOB REFERENCES audiobook(id)) STRICT, WITHOUT ROWID;
      CREATE INDEX audio_activity_order ON audio_activity(opened_at DESC,id DESC);
      PRAGMA user_version=12; COMMIT;")?;
  }
  if version<13{
   c.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE document_activity(id BLOB PRIMARY KEY CHECK(length(id)=16),edition BLOB NOT NULL REFERENCES local_media(id),
      opened_at INTEGER NOT NULL CHECK(opened_at>=0),opened_offset INTEGER NOT NULL CHECK(opened_offset>=0),
      active_ms INTEGER NOT NULL CHECK(active_ms>=0),revision INTEGER NOT NULL CHECK(revision>=0),spans TEXT NOT NULL,
      source_hash BLOB NOT NULL CHECK(length(source_hash)=32),kind TEXT NOT NULL CHECK(kind IN ('ebook','pdf')),
      fingerprint BLOB,total INTEGER NOT NULL CHECK(total>0),
      CHECK((kind='ebook' AND fingerprint IS NOT NULL AND length(fingerprint)=32) OR (kind='pdf' AND fingerprint IS NULL))) STRICT, WITHOUT ROWID;
      CREATE INDEX document_activity_order ON document_activity(opened_at DESC,id DESC);
      PRAGMA user_version=13; COMMIT;")?;
  }
  if version<14{
   c.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE reading_pass_session(kind TEXT NOT NULL CHECK(kind IN ('txt','document')),session_id BLOB NOT NULL CHECK(length(session_id)=16),
      edition BLOB NOT NULL CHECK(length(edition)=16),pass_no INTEGER NOT NULL CHECK(pass_no BETWEEN 1 AND 4096),
      first INTEGER NOT NULL CHECK(first IN (0,1)),PRIMARY KEY(kind,session_id)) STRICT, WITHOUT ROWID;
      CREATE INDEX reading_pass_lookup ON reading_pass_session(kind,edition,pass_no);
      CREATE UNIQUE INDEX reading_pass_start ON reading_pass_session(kind,edition,pass_no) WHERE first=1;
      PRAGMA user_version=14; COMMIT;")?;
  }
  c.pragma_update(None,"foreign_keys","ON")?;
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
 pub(crate) fn insert_shared(&mut self,m:&LocalMedia,metadata:MediaMetadata)->Result<()>{
  validate_item(m)?;let metadata=metadata.checked()?;
  if metadata.title!=m.title||metadata.revision!=0{return Err(Error::Invalid("shared metadata snapshot mismatch".into()));}
  let tx=self.0.transaction()?;
  tx.execute("INSERT INTO local_media(id,title,format,hash,bytes) VALUES(?1,?2,?3,?4,?5)",
   params![m.id.as_bytes().as_slice(),m.title,m.format.extension(),&m.hash[..],m.bytes as i64])?;
  if !metadata.author.is_empty()||!metadata.description.is_empty(){
   tx.execute("INSERT INTO media_metadata(id,author,description,revision) VALUES(?1,?2,?3,1)",
    params![m.id.as_bytes().as_slice(),metadata.author,metadata.description])?;
  }
  tx.commit()?;Ok(())
 }
 pub(crate) fn page(&self,after:Uuid,limit:usize)->Result<LocalMediaPage>{
  if !(1..=128).contains(&limit){return Err(Error::Invalid("local media page limit".into()));}
  let mut stmt=self.0.prepare(&format!("SELECT {COLS} FROM local_media WHERE id>?1 ORDER BY id LIMIT ?2"))?;
  let mut items=stmt.query_map(params![after.as_bytes().as_slice(),(limit+1) as i64],row)?.collect::<rusqlite::Result<Vec<_>>>()?;
  let more=items.len()>limit;if more{items.pop();}
  let next=if more{items.last().map(|m|m.id)}else{None};Ok(LocalMediaPage{items,next})
 }
 pub(crate) fn series(&self,id:Uuid)->Result<MediaSeries>{
  self.get(id)?;
  self.catalog_series(SeriesKind::Media,id)
 }
 // TXT owner is checked in Library against the main catalogue before use.
 fn series_table(kind:SeriesKind)->&'static str{match kind{SeriesKind::Media=>"media_series",SeriesKind::Txt=>"txt_series",SeriesKind::Audiobook=>"audiobook_series"}}
 pub(crate) fn catalog_series(&self,kind:SeriesKind,id:Uuid)->Result<MediaSeries>{
  let table=Self::series_table(kind);
  let old=self.0.query_row(&format!("SELECT series,volume,revision FROM {table} WHERE id=?1"),[id.as_bytes().as_slice()],|r|
   Ok(MediaSeries{series:r.get(0)?,volume:r.get(1)?,revision:u64::try_from(r.get::<_,i64>(2)?).map_err(|_|rusqlite::Error::InvalidQuery)?})).optional()?;
  match old{
   None=>Ok(MediaSeries::default()),
   Some(value)=>{
    if value.revision==0||value.clone().checked()?!=value{return Err(Error::Integrity("stored series is not canonical".into()));}
    Ok(value)
   }
  }
 }
 pub(crate) fn save_series(&self,id:Uuid,desired:MediaSeries)->Result<MediaSeries>{
  self.get(id)?;
  self.save_catalog_series(SeriesKind::Media,id,desired)
 }
 pub(crate) fn save_catalog_series(&self,kind:SeriesKind,id:Uuid,desired:MediaSeries)->Result<MediaSeries>{
  let desired=desired.checked()?;let old=self.catalog_series(kind,id)?;
  let table=Self::series_table(kind);
  if old.revision!=desired.revision{return Err(Error::Conflict{expected:desired.revision as i64,actual:old.revision as i64});}
  if old==desired{return Ok(old);}
  if old.revision>=i64::MAX as u64-1{return Err(Error::Invalid("media series revision exhausted".into()));}
  let n=self.0.execute(&format!("INSERT INTO {table}(id,series,volume,revision) VALUES(?1,?2,?3,1)
   ON CONFLICT(id) DO UPDATE SET series=excluded.series,volume=excluded.volume,revision={table}.revision+1
   WHERE {table}.revision=?4"),params![id.as_bytes().as_slice(),desired.series,desired.volume,desired.revision as i64])?;
  if n!=1{return Err(Error::Integrity("media series changed".into()));}
  self.catalog_series(kind,id)
 }
 pub(super) fn tags_kind(kind:SeriesKind)->&'static str{match kind{SeriesKind::Txt=>"txt",SeriesKind::Media=>"media",SeriesKind::Audiobook=>"audiobook"}}
 pub(crate) fn catalog_tags(&self,kind:SeriesKind,id:Uuid)->Result<CatalogTags>{
  let raw:Option<(String,i64)>=self.0.query_row("SELECT tags,revision FROM catalog_tags WHERE kind=?1 AND id=?2",params![Self::tags_kind(kind),id.as_bytes().as_slice()],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
  match raw{None=>Ok(CatalogTags::default()),Some((tags,rev))=>CatalogTags::decode(tags,u64::try_from(rev).map_err(|_|Error::Integrity("invalid tags revision".into()))?)}
 }
 pub(crate) fn save_catalog_tags(&self,kind:SeriesKind,id:Uuid,desired:CatalogTags)->Result<CatalogTags>{
  let desired=desired.checked()?;let old=self.catalog_tags(kind,id)?;
  if desired.revision!=old.revision{return Err(Error::Conflict{expected:desired.revision as i64,actual:old.revision as i64});}
  if desired==old{return Ok(old);}
  if old.revision>=i64::MAX as u64-1{return Err(Error::Invalid("tags revision exhausted".into()));}
  let n=self.0.execute("INSERT INTO catalog_tags(kind,id,tags,revision) VALUES(?1,?2,?3,1)
   ON CONFLICT(kind,id) DO UPDATE SET tags=excluded.tags,revision=catalog_tags.revision+1
   WHERE catalog_tags.revision=?4",params![Self::tags_kind(kind),id.as_bytes().as_slice(),desired.tags.join(","),desired.revision as i64])?;
  if n!=1{return Err(Error::Integrity("catalog tags changed".into()));}
  self.catalog_tags(kind,id)
 }
 pub(crate) fn metadata(&self,id:Uuid)->Result<MediaMetadata>{
  let m=self.get(id)?;
  let old=self.0.query_row("SELECT author,description,revision FROM media_metadata WHERE id=?1",[id.as_bytes().as_slice()],|r|
   Ok(MediaMetadata{title:m.title.clone(),author:r.get(0)?,description:r.get(1)?,revision:u64::try_from(r.get::<_,i64>(2)?).map_err(|_|rusqlite::Error::InvalidQuery)?})).optional()?;
  if let Some(value)=old{let checked=value.clone().checked()?;if checked!=value{return Err(Error::Integrity("stored metadata is not canonical".into()));}Ok(value)}
  else{Ok(MediaMetadata{title:m.title,author:String::new(),description:String::new(),revision:0})}
 }
 pub(crate) fn save_metadata(&mut self,id:Uuid,desired:MediaMetadata)->Result<MediaMetadata>{
  let desired=desired.checked()?;let old=self.metadata(id)?;
  if old.revision!=desired.revision{return Err(Error::Conflict{expected:desired.revision as i64,actual:old.revision as i64});}
  if old==desired{return Ok(old);}
  let tx=self.0.transaction()?;
  let n=tx.execute("INSERT INTO media_metadata(id,author,description,revision) VALUES(?1,?2,?3,1)
   ON CONFLICT(id) DO UPDATE SET author=excluded.author,description=excluded.description,revision=media_metadata.revision+1
   WHERE media_metadata.revision=?4",params![id.as_bytes().as_slice(),desired.author,desired.description,desired.revision as i64])?;
  if n!=1{return Err(Error::Integrity("media metadata changed".into()));}
  let n=tx.execute("UPDATE local_media SET title=?1 WHERE id=?2",params![desired.title,id.as_bytes().as_slice()])?;
  if n!=1{return Err(Error::Integrity("media identity changed".into()));}tx.commit()?;
  self.metadata(id)
 }
 pub(crate) fn pdf_checkpoint(&self,id:Uuid,pages:u32)->Result<PdfCheckpoint>{
  if self.get(id)?.format!=MediaFormat::Pdf{return Err(Error::Invalid("not PDF".into()));}
  let requested=PdfCheckpoint{page:1,pages,revision:0};check_pdf(&requested)?;
  let old=self.0.query_row("SELECT page,pages,revision FROM pdf_checkpoint WHERE id=?1",[id.as_bytes().as_slice()],|r|
   Ok(PdfCheckpoint{page:r.get(0)?,pages:r.get(1)?,revision:u64::try_from(r.get::<_,i64>(2)?).map_err(|_|rusqlite::Error::InvalidQuery)?})).optional()?;
  if let Some(p)=old{check_pdf(&p)?;if p.pages!=pages{return Err(Error::Integrity("PDF page count changed".into()));}Ok(p)}else{Ok(requested)}
 }
 pub(crate) fn save_pdf(&self,id:Uuid,desired:PdfCheckpoint)->Result<PdfCheckpoint>{
  check_pdf(&desired)?;let old=self.pdf_checkpoint(id,desired.pages)?;
  if old.revision!=desired.revision{return Err(Error::Conflict{expected:desired.revision as i64,actual:old.revision as i64});}
  if old.page==desired.page{return Ok(old);}
  let n=self.0.execute("INSERT INTO pdf_checkpoint(id,pages,page,revision) VALUES(?1,?2,?3,1)
   ON CONFLICT(id) DO UPDATE SET page=excluded.page,revision=pdf_checkpoint.revision+1 WHERE pdf_checkpoint.revision=?4",
   params![id.as_bytes().as_slice(),desired.pages,desired.page,desired.revision as i64])?;
  if n!=1{return Err(Error::Integrity("PDF checkpoint changed".into()));}
  self.pdf_checkpoint(id,desired.pages)
 }
 pub(crate) fn ebook_checkpoint(&self,id:Uuid,fingerprint:[u8;32],text_len:u64)->Result<EbookCheckpoint>{
  if !self.get(id)?.format.is_ebook(){return Err(Error::Invalid("not an ebook".into()));}
  let requested=EbookCheckpoint{fingerprint,text_len,byte_offset:0,revision:0};check_ebook(&requested)?;
  let old=self.0.query_row("SELECT fingerprint,text_len,byte_offset,revision FROM ebook_checkpoint WHERE id=?1",
    [id.as_bytes().as_slice()],|r|{
    let hash:Vec<u8>=r.get(0)?;
    Ok(EbookCheckpoint{fingerprint:hash.try_into().map_err(|_|rusqlite::Error::InvalidQuery)?,
      text_len:u64::try_from(r.get::<_,i64>(1)?).map_err(|_|rusqlite::Error::InvalidQuery)?,
      byte_offset:u64::try_from(r.get::<_,i64>(2)?).map_err(|_|rusqlite::Error::InvalidQuery)?,
      revision:u64::try_from(r.get::<_,i64>(3)?).map_err(|_|rusqlite::Error::InvalidQuery)?})
    }).optional()?;
  if let Some(p)=old{check_ebook(&p)?;if p.fingerprint!=fingerprint||p.text_len!=text_len{
   return Err(Error::Integrity("ebook extraction changed; explicit migration required".into()));}Ok(p)}else{Ok(requested)}
 }
 pub(crate) fn save_ebook(&self,id:Uuid,desired:EbookCheckpoint)->Result<EbookCheckpoint>{
  check_ebook(&desired)?;
  let old=self.ebook_checkpoint(id,desired.fingerprint,desired.text_len)?;
  if old.revision!=desired.revision{return Err(Error::Conflict{expected:desired.revision as i64,actual:old.revision as i64});}
  if old.byte_offset==desired.byte_offset{return Ok(old);}
  let n=self.0.execute("INSERT INTO ebook_checkpoint(id,fingerprint,text_len,byte_offset,revision)
   VALUES(?1,?2,?3,?4,1) ON CONFLICT(id) DO UPDATE SET byte_offset=excluded.byte_offset,revision=ebook_checkpoint.revision+1
   WHERE ebook_checkpoint.revision=?5",
   params![id.as_bytes().as_slice(),&desired.fingerprint[..],desired.text_len as i64,desired.byte_offset as i64,desired.revision as i64])?;
  if n!=1{return Err(Error::Integrity("ebook checkpoint changed".into()));}
  self.ebook_checkpoint(id,desired.fingerprint,desired.text_len)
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

 pub(crate) fn audiobook(&self,id:Uuid)->Result<Audiobook>{
  let (title,current,revision):(String,u32,u64)=self.0.query_row(
   "SELECT title,current,revision FROM audiobook WHERE id=?1",[id.as_bytes().as_slice()],
   |r|Ok((r.get(0)?,r.get(1)?,u64::try_from(r.get::<_,i64>(2)?).map_err(|_|rusqlite::Error::InvalidQuery)?)))
   .optional()?.ok_or_else(||Error::NotFound(id.to_string()))?;
  let mut stmt=self.0.prepare("SELECT ordinal,media_id FROM audiobook_chapter WHERE book_id=?1 ORDER BY ordinal")?;
  let rows=stmt.query_map([id.as_bytes().as_slice()],|r|Ok((r.get::<_,u32>(0)?,r.get::<_,Vec<u8>>(1)?)))?
   .collect::<rusqlite::Result<Vec<_>>>()?;
  let mut chapters=Vec::with_capacity(rows.len());let mut ids=Vec::with_capacity(rows.len());
  for (ordinal,raw) in rows{
   if ordinal as usize!=chapters.len(){return Err(Error::Integrity("noncontiguous audiobook chapters".into()));}
   let media_id=Uuid::from_slice(&raw).map_err(|_|Error::Integrity("invalid audiobook chapter ID".into()))?;
   let media=self.get(media_id)?;
   if !media.format.is_audio(){return Err(Error::Integrity("non-audio audiobook chapter".into()));}
   ids.push(media_id);chapters.push(media);
  }
  check_audiobook(&title,&ids).map_err(|_|Error::Integrity("invalid stored audiobook manifest".into()))?;
  if current as usize>=chapters.len()||revision>=i64::MAX as u64{return Err(Error::Integrity("invalid audiobook cursor".into()));}
  Ok(Audiobook{id,title,chapters,current,revision})
 }
 pub(crate) fn create_audiobook(&mut self,title:String,ids:Vec<Uuid>)->Result<Audiobook>{
  check_audiobook(&title,&ids)?;
  for id in &ids{if !self.get(*id)?.format.is_audio(){return Err(Error::Invalid("chapter must be local audio".into()));}}
  let id=Uuid::new_v4();
  let tx=self.0.transaction()?;
  tx.execute("INSERT INTO audiobook(id,title) VALUES(?1,?2)",params![id.as_bytes().as_slice(),title])?;
  for (ordinal,media_id) in ids.iter().enumerate(){
   tx.execute("INSERT INTO audiobook_chapter(book_id,ordinal,media_id) VALUES(?1,?2,?3)",
    params![id.as_bytes().as_slice(),ordinal as i64,media_id.as_bytes().as_slice()])?;
  }
  tx.commit()?;self.audiobook(id)
 }
 pub(crate) fn audiobook_page(&self,after:Uuid,limit:usize)->Result<AudiobookPage>{
  if !(1..=MAX_AUDIOBOOK_PAGE).contains(&limit){return Err(Error::Invalid("audiobook page limit".into()));}
  let mut stmt=self.0.prepare("SELECT id FROM audiobook WHERE id>?1 ORDER BY id LIMIT ?2")?;
  let mut ids=stmt.query_map(params![after.as_bytes().as_slice(),(limit+1) as i64],|r|r.get::<_,Vec<u8>>(0))?
   .collect::<rusqlite::Result<Vec<_>>>()?;
  let more=ids.len()>limit;if more{ids.pop();}
  let mut items=Vec::with_capacity(ids.len());
  for raw in ids{items.push(self.audiobook(Uuid::from_slice(&raw).map_err(|_|Error::Integrity("invalid audiobook ID".into()))?)?);}
  let next=if more{items.last().map(|b|b.id)}else{None};Ok(AudiobookPage{items,next})
 }
 pub(crate) fn select_audiobook_chapter(&self,id:Uuid,current:u32,expected:u64)->Result<Audiobook>{
  if expected>=i64::MAX as u64{return Err(Error::Invalid("audiobook revision bounds".into()));}
  let old=self.audiobook(id)?;
  if old.revision!=expected{return Err(Error::Conflict{expected:expected as i64,actual:old.revision as i64});}
  if current as usize>=old.chapters.len(){return Err(Error::Invalid("chapter outside audiobook".into()));}
  if current==old.current{return Ok(old);}
  let n=self.0.execute("UPDATE audiobook SET current=?1,revision=revision+1 WHERE id=?2 AND revision=?3",
    params![current,id.as_bytes().as_slice(),expected as i64])?;
  if n!=1{return Err(Error::Integrity("audiobook cursor changed".into()));}
  self.audiobook(id)
 }
 pub(crate) fn retain_archive(&mut self,object:crate::archive::ArchiveObject,members:&[crate::archive::ArchiveMember])->Result<()>{
  let tx=self.0.transaction()?;
  Self::record_archive(&tx,object,members)?;
  tx.commit()?;Ok(())
 }
 // Atomic edition creation and archive reference, even if the process exits
 // before any extracted canonical object has been published.
 pub(crate) fn insert_archive_media(&mut self,item:&LocalMedia,object:crate::archive::ArchiveObject,member:&crate::archive::ArchiveMember,new:bool)->Result<()>{
  validate_item(item)?;
  if item.id!=member.edition||item.format!=member.format||item.hash!=member.hash||item.bytes!=member.bytes{
   return Err(Error::Integrity("archive media identity mismatch".into()));
  }
  let tx=self.0.transaction()?;
  if new{
   tx.execute("INSERT INTO local_media(id,title,format,hash,bytes) VALUES(?1,?2,?3,?4,?5)",
    params![item.id.as_bytes().as_slice(),item.title,item.format.extension(),&item.hash[..],item.bytes as i64])?;
  }
  Self::record_archive(&tx,object,std::slice::from_ref(member))?;
  tx.commit()?;Ok(())
 }
 fn record_archive(tx:&rusqlite::Transaction<'_>,object:crate::archive::ArchiveObject,members:&[crate::archive::ArchiveMember])->Result<()>{
  object.check()?;crate::archive::check_members(members)?;
  tx.execute("INSERT INTO archive_object(hash,bytes) VALUES(?1,?2) ON CONFLICT(hash) DO NOTHING",params![&object.hash[..],object.bytes as i64])?;
  let size:i64=tx.query_row("SELECT bytes FROM archive_object WHERE hash=?1",[&object.hash[..]],|r|r.get(0))?;
  if size!=object.bytes as i64{return Err(Error::Integrity("archive size changed".into()));}
  for m in members{
   let old=tx.query_row("SELECT name,edition,format,hash,bytes FROM archive_member WHERE archive_hash=?1 AND ordinal=?2",
    params![&object.hash[..],m.index],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?,r.get::<_,String>(2)?,r.get::<_,Vec<u8>>(3)?,r.get::<_,i64>(4)?))).optional()?;
   if let Some((name,edition,format,hash,bytes))=old{
    if name!=m.name||edition.as_slice()!=m.edition.as_bytes()||format!=m.format.extension()||hash.as_slice()!=m.hash||bytes!=m.bytes as i64{return Err(Error::Integrity("conflicting archive member".into()));}
   }else{
    tx.execute("INSERT INTO archive_member(archive_hash,ordinal,name,edition,format,hash,bytes) VALUES(?1,?2,?3,?4,?5,?6,?7)",
     params![&object.hash[..],m.index,m.name,m.edition.as_bytes().as_slice(),m.format.extension(),&m.hash[..],m.bytes as i64])?;
   }
  }
  Ok(())
 }
 /// Bounded deterministic candidate list. Keep the existing archive hash /
 /// ordinal ordering; a bad retained archive must not hide a healthy one.
 pub(crate) fn archive_sources(&self,edition:Uuid,format:MediaFormat)->Result<Vec<crate::archive::ArchiveSource>>{
  use crate::archive::{ArchiveSource,ArchiveObject,ArchiveMember,MAX_RECOVERY_SOURCES};
  let mut q=self.0.prepare("SELECT a.hash,a.bytes,m.ordinal,m.name,m.hash,m.bytes FROM archive_member m JOIN archive_object a ON a.hash=m.archive_hash WHERE m.edition=?1 AND m.format=?2 ORDER BY a.hash,m.ordinal LIMIT ?3")?;
  let rows=q.query_map(params![edition.as_bytes().as_slice(),format.extension(),MAX_RECOVERY_SOURCES as i64],|r|Ok((r.get::<_,Vec<u8>>(0)?,u64::try_from(r.get::<_,i64>(1)?).map_err(|_|rusqlite::Error::InvalidQuery)?,r.get::<_,u32>(2)?,r.get::<_,String>(3)?,r.get::<_,Vec<u8>>(4)?,u64::try_from(r.get::<_,i64>(5)?).map_err(|_|rusqlite::Error::InvalidQuery)?)))?;
  let mut sources=Vec::new();
  for row in rows{
   let (archive,archive_bytes,index,name,hash,bytes)=row?;
   let bad=||Error::Integrity("invalid archive source hash".into());
   let object=ArchiveObject{hash:archive.try_into().map_err(|_|bad())?,bytes:archive_bytes};
   let member=ArchiveMember{index,name,edition,format,hash:hash.try_into().map_err(|_|bad())?,bytes};
   object.check()?;member.check()?;
   sources.push(ArchiveSource{object,member});
  }
  Ok(sources)
 }
 /// Check the exact immutable link, not whichever candidate sorts first.
 pub(crate) fn has_archive_source(&self,source:&crate::archive::ArchiveSource)->Result<bool>{
  let m=&source.member;source.object.check()?;m.check()?;
  let n:i64=self.0.query_row("SELECT count(*) FROM archive_member m JOIN archive_object a ON a.hash=m.archive_hash WHERE a.hash=?1 AND a.bytes=?2 AND m.ordinal=?3 AND m.name=?4 AND m.edition=?5 AND m.format=?6 AND m.hash=?7 AND m.bytes=?8",
   params![&source.object.hash[..],source.object.bytes as i64,m.index,m.name,m.edition.as_bytes().as_slice(),m.format.extension(),&m.hash[..],m.bytes as i64],|r|r.get(0))?;
  Ok(n==1)
 }

}


#[cfg(test)]
mod audiobook_tests{
 use super::*;
 #[test]fn ordered_manifest_migrates_v4_and_retains_chapter_checkpoints(){
  let root=tempfile::tempdir().unwrap();
  // Create a genuine old-format schema from the migration-created base,
  // then remove later tables to reproduce a v4 library with audio data.
  let index=LocalIndex::open(root.path()).unwrap();
  let item=|title:&str,hash:u8,format|LocalMedia{id:Uuid::new_v4(),title:title.into(),format,hash:[hash;32],bytes:10,position_ms:0,revision:0};
  let a=item("01",1,MediaFormat::Mp3);let b=item("02",2,MediaFormat::M4b);let pdf=item("PDF",3,MediaFormat::Pdf);
  index.insert(&a).unwrap();index.insert(&b).unwrap();index.insert(&pdf).unwrap();
  let saved=index.checkpoint(b.id,3456,0).unwrap();
  index.0.execute_batch("DROP TABLE reading_pass_session; DROP TABLE document_activity; DROP TABLE audio_activity; DROP TABLE txt_activity; DROP TABLE collection_member; DROP TABLE user_collection; DROP TABLE catalog_tags; DROP TABLE txt_series; DROP TABLE audiobook_series; DROP TABLE media_series; DROP TABLE archive_member; DROP TABLE archive_object; DROP TABLE audiobook_chapter; DROP TABLE audiobook; PRAGMA user_version=4;").unwrap();drop(index);
  let mut index=LocalIndex::open(root.path()).unwrap();
  assert_eq!(index.get(b.id).unwrap(),saved);
  assert!(index.create_audiobook("Book".into(),vec![a.id,a.id]).is_err());
  assert!(index.create_audiobook("Book".into(),vec![a.id,pdf.id]).is_err());
  assert!(index.create_audiobook("Book".into(),vec![a.id,Uuid::new_v4()]).is_err());
  assert!(index.audiobook_page(Uuid::nil(),1).unwrap().items.is_empty());
  let book=index.create_audiobook("Book".into(),vec![b.id,a.id]).unwrap();
  assert_eq!(book.chapters.iter().map(|m|m.id).collect::<Vec<_>>(),vec![b.id,a.id]);
  assert_eq!(book.chapters[0].position_ms,3456);
  assert_eq!(book.current,0);assert_eq!(book.revision,0);
  assert!(index.select_audiobook_chapter(book.id,2,0).is_err());
  let selected=index.select_audiobook_chapter(book.id,1,0).unwrap();
  assert_eq!(selected.current,1);assert_eq!(selected.revision,1);
  assert!(index.select_audiobook_chapter(book.id,0,0).is_err());
  assert_eq!(index.select_audiobook_chapter(book.id,1,1).unwrap(),selected);
  drop(index);
  let index=LocalIndex::open(root.path()).unwrap();
  assert_eq!(index.audiobook(book.id).unwrap(),selected);
  assert_eq!(index.audiobook_page(Uuid::nil(),1).unwrap().items,vec![selected]);
 }
}
