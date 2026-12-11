//! Portable local-media snapshot validation. No live database migration,
//! trust-state restoration or archive-backed recovery is implicit here.
use crate::{Error,Result,local_media::{LocalMedia,MediaMetadata,EbookCheckpoint,PdfCheckpoint,validate_item,check_ebook,check_pdf,check_audiobook},media::MediaFormat};
use rusqlite::{Connection,OpenFlags};
use std::{path::Path,collections::BTreeMap};
use uuid::Uuid;

pub(super) const DB:&str="local-media.db";
pub(super) type Inventory=BTreeMap<String,(u64,String)>;
const MAX_ROWS:usize=1_000_000;
fn bad(reason:&str)->Error{Error::Integrity(format!("media snapshot: {reason}"))}
fn number(n:i64)->Result<u64>{u64::try_from(n).map_err(|_|bad("negative integer"))}
fn id(bytes:Vec<u8>)->Result<Uuid>{let id=Uuid::from_slice(&bytes).map_err(|_|bad("invalid UUID"))?;if id.is_nil(){return Err(bad("nil UUID"));}Ok(id)}
fn hash(bytes:Vec<u8>)->Result<[u8;32]>{bytes.try_into().map_err(|_|bad("invalid digest"))}
fn connect(path:&Path)->Result<Connection>{
 if !std::fs::symlink_metadata(path)?.is_file(){return Err(bad("not a regular sidecar"));}
 let c=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY)?;
 c.pragma_update(None,"trusted_schema","OFF")?;
 let v:i64=c.pragma_query_value(None,"user_version",|r|r.get(0))?;
 // v5 is the pre-archive local index. v6 is compatible only when no
 // retained archive provenance is present; never silently drop links.
 if !matches!(v,5|6){return Err(Error::Schema("portable media backup requires local index v5 or v6".into()));}
 if v==6{
  let count:i64=c.query_row("SELECT (SELECT count(*) FROM archive_object)+(SELECT count(*) FROM archive_member)",[],|r|r.get(0))?;
  if count!=0{return Err(Error::Invalid("retained archive backup not implemented; preserve complete root".into()));}
 }
 Ok(c)
}
pub(super) fn estimate(path:&Path)->Result<u64>{
 let c=connect(path)?;
 let count=number(c.pragma_query_value(None,"page_count",|r|r.get(0))?)?;
 let size=number(c.pragma_query_value(None,"page_size",|r|r.get(0))?)?;
 count.checked_mul(size).ok_or_else(||bad("database size overflow"))
}
pub(super) fn capture(source:&Path,target:&Path)->Result<()>{
 let c=connect(source)?;
 if target.try_exists()?{return Err(bad("snapshot destination exists"));}
 let target_str=target.to_str().ok_or_else(||Error::Invalid("backup path must be UTF-8".into()))?;
 c.execute("VACUUM INTO ?1",[target_str])?;
 std::fs::File::open(target)?.sync_all()?;
 Ok(())
}
fn bounded(count:&mut usize)->Result<()>{
 *count+=1;if *count>MAX_ROWS{return Err(bad("validation row limit"));}Ok(())
}
pub(super) fn validate(path:&Path,entries:&Inventory)->Result<()>{
 let c=connect(path)?;
 let mode:String=c.pragma_query_value(None,"journal_mode",|r|r.get(0))?;
 if !mode.eq_ignore_ascii_case("delete"){return Err(bad("snapshot must be standalone"));}
 let integrity:String=c.query_row("PRAGMA integrity_check",[],|r|r.get(0))?;
 if integrity!="ok"{return Err(bad("SQLite integrity check failed"));}
 let mut fk=c.prepare("PRAGMA foreign_key_check")?;
 if fk.query([])?.next()?.is_some(){return Err(bad("foreign key violation"));}
 // Every hash-named media object in the portable inventory is content-addressed.
 for (name,(bytes,digest)) in entries{
  if let Some(h)=name.strip_prefix("media/objects/"){
   if h.len()!=64||h!=digest||*bytes==0||*bytes>crate::media::MAX_MEDIA_BYTES{return Err(bad("invalid CAS object"));}
  }
 }
 let mut count=0;
 {
  let mut q=c.prepare("SELECT id,title,format,hash,bytes,position_ms,revision FROM local_media")?;
  let mut rows=q.query([])?;
  while let Some(r)=rows.next()?{
   bounded(&mut count)?;
   let format:String=r.get(2)?;
   let format=MediaFormat::from_extension(&format)?;
   if format==MediaFormat::Txt{return Err(bad("TXT must use the main catalog"));}
   let m=LocalMedia{id:id(r.get(0)?)?,title:r.get(1)?,format,hash:hash(r.get(3)?)?,bytes:number(r.get(4)?)?,position_ms:number(r.get(5)?)?,revision:number(r.get(6)?)?};
   validate_item(&m)?;
   if !m.format.is_audio()&&(m.position_ms!=0||m.revision!=0){return Err(bad("non-audio checkpoint in media record"));}
   let h=m.hash.iter().map(|b|format!("{b:02x}")).collect::<String>();
   if entries.get(&format!("media/objects/{h}"))!=Some(&(m.bytes,h.clone())){return Err(bad("missing or damaged media object"));}
  }
 }
 {
  let mut q=c.prepare("SELECT m.title,x.author,x.description,x.revision FROM media_metadata x JOIN local_media m ON m.id=x.id")?;
  let mut rows=q.query([])?;
  while let Some(r)=rows.next()?{
   bounded(&mut count)?;
   let m=MediaMetadata{title:r.get(0)?,author:r.get(1)?,description:r.get(2)?,revision:number(r.get(3)?)?};
   if m.revision==0||m.clone().checked()?!=m{return Err(bad("noncanonical metadata"));}
  }
 }
 {
  let mut q=c.prepare("SELECT m.format,x.fingerprint,x.text_len,x.byte_offset,x.revision FROM ebook_checkpoint x JOIN local_media m ON m.id=x.id")?;
  let mut rows=q.query([])?;
  while let Some(r)=rows.next()?{
   bounded(&mut count)?;
   if !MediaFormat::from_extension(&r.get::<_,String>(0)?)?.is_ebook(){return Err(bad("ebook checkpoint format"));}
   let p=EbookCheckpoint{fingerprint:hash(r.get(1)?)?,text_len:number(r.get(2)?)?,byte_offset:number(r.get(3)?)?,revision:number(r.get(4)?)?};
   check_ebook(&p)?;if p.revision==0{return Err(bad("zero ebook revision"));}
  }
 }
 {
  let mut q=c.prepare("SELECT m.format,x.page,x.pages,x.revision FROM pdf_checkpoint x JOIN local_media m ON m.id=x.id")?;
  let mut rows=q.query([])?;
  while let Some(r)=rows.next()?{
   bounded(&mut count)?;
   if MediaFormat::from_extension(&r.get::<_,String>(0)?)?!=MediaFormat::Pdf{return Err(bad("PDF checkpoint format"));}
   let p=PdfCheckpoint{page:r.get(1)?,pages:r.get(2)?,revision:number(r.get(3)?)?};
   check_pdf(&p)?;if p.revision==0{return Err(bad("zero PDF revision"));}
  }
 }
 {
  let mut q=c.prepare("SELECT id,title,current,revision FROM audiobook")?;
  let mut chapters=c.prepare("SELECT x.ordinal,m.id,m.format FROM audiobook_chapter x JOIN local_media m ON m.id=x.media_id WHERE x.book_id=?1 ORDER BY x.ordinal")?;
  let mut rows=q.query([])?;
  while let Some(r)=rows.next()?{
   bounded(&mut count)?;
   let book=id(r.get(0)?)?;let title:String=r.get(1)?;let current=number(r.get(2)?)?;if number(r.get(3)?)?>=i64::MAX as u64{return Err(bad("audiobook revision exhausted"));}
   let mut ids=Vec::new();let mut cr=chapters.query([book.as_bytes().as_slice()])?;
   while let Some(x)=cr.next()?{
    bounded(&mut count)?;
    if ids.len()>=crate::local_media::MAX_AUDIO_CHAPTERS||number(x.get(0)?)?!=ids.len() as u64||!MediaFormat::from_extension(&x.get::<_,String>(2)?)?.is_audio(){return Err(bad("invalid chapter ordering or format"));}
    ids.push(id(x.get(1)?)?);
   }
   check_audiobook(&title,&ids)?;
   if current>=ids.len() as u64{return Err(bad("audiobook cursor out of bounds"));}
  }
 }
 Ok(())
}

#[cfg(test)]
mod tests{
 use super::*;
 #[test]
 fn capture_is_standalone_and_preserves_audiobook_cursor(){
  let root=tempfile::tempdir().unwrap();let src=tempfile::tempdir().unwrap();
  let a=src.path().join("01.mp3");let b=src.path().join("02.mp3");
  std::fs::write(&a,b"first").unwrap();std::fs::write(&b,b"second").unwrap();
  let mut lib=crate::Library::open(root.path()).unwrap();
  let a=lib.import_local_media(&a).unwrap();let b=lib.import_local_media(&b).unwrap();
  let group=lib.create_audiobook("Book".into(),vec![a.id,b.id]).unwrap();
  let saved=lib.select_audiobook_chapter(group.id,1,0).unwrap();
  let out=src.path().join("snapshot.db");capture(&root.path().join(DB),&out).unwrap();
  lib.select_audiobook_chapter(group.id,0,saved.revision).unwrap();
  let entries=[a,b].into_iter().map(|m|{
   let h=m.hash.iter().map(|b|format!("{b:02x}")).collect::<String>();
   (format!("media/objects/{h}"),(m.bytes,h))
  }).collect();
  validate(&out,&entries).unwrap();
  assert!(validate(&out,&Inventory::new()).is_err());
  let c=connect(&out).unwrap();
  assert_eq!(c.query_row("SELECT current FROM audiobook",[],|r|r.get::<_,i64>(0)).unwrap(),1);
 }
}
