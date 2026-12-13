//! Portable local-media snapshot validation. No live database migration,
//! trust-state restoration or materialization into a live root is implicit here.
use crate::{Error,Result,local_media::{LocalMedia,MediaMetadata,MediaSeries,CatalogTags,EbookCheckpoint,PdfCheckpoint,validate_item,check_ebook,check_pdf,check_audiobook},media::MediaFormat};
use rusqlite::{Connection,OpenFlags};
use std::{path::Path,collections::{BTreeMap,HashSet},fs::File};
use crate::{Book,archive::{ArchiveObject,ArchiveMember,MAX_ARCHIVE_MEMBERS},archive_zip::VerifiedZip};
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
 if !matches!(v,5|6|7|8|9|10|11|12|13|14){return Err(Error::Schema("portable media backup requires local index v5 through v14".into()));}
 let series_tables:i64=c.query_row("SELECT count(*) FROM sqlite_schema WHERE name='media_series'",[],|r|r.get(0))?;
 if series_tables!=i64::from(v>=7){return Err(bad("series table/schema mismatch"));}
 for name in ["txt_series","audiobook_series"]{
  let n:i64=c.query_row("SELECT count(*) FROM sqlite_schema WHERE name=?1",[name],|r|r.get(0))?;
  if n!=i64::from(v>=8){return Err(bad("catalog series table/schema mismatch"));}
 }
 let tags:i64=c.query_row("SELECT count(*) FROM sqlite_schema WHERE name='catalog_tags'",[],|r|r.get(0))?;
 if tags!=i64::from(v>=9){return Err(bad("tags table/schema mismatch"));}
 for name in ["user_collection","collection_member"]{
  let n:i64=c.query_row("SELECT count(*) FROM sqlite_schema WHERE name=?1",[name],|r|r.get(0))?;
  if n!=i64::from(v>=10){return Err(bad("collection table/schema mismatch"));}
 }
 let activity:i64=c.query_row("SELECT count(*) FROM sqlite_schema WHERE name='txt_activity'",[],|r|r.get(0))?;
 if activity!=i64::from(v>=11){return Err(bad("activity table/schema mismatch"));}
 let audio:i64=c.query_row("SELECT count(*) FROM sqlite_schema WHERE name='audio_activity'",[],|r|r.get(0))?;
 if audio!=i64::from(v>=12){return Err(bad("audio activity table/schema mismatch"));}
 let document:i64=c.query_row("SELECT count(*) FROM sqlite_schema WHERE name='document_activity'",[],|r|r.get(0))?;
 if document!=i64::from(v>=13){return Err(bad("document activity table/schema mismatch"));}
 let passes:i64=c.query_row("SELECT count(*) FROM sqlite_schema WHERE name='reading_pass_session'",[],|r|r.get(0))?;
 if passes!=i64::from(v>=14){return Err(bad("reading pass table/schema mismatch"));}
 Ok(c)
}
fn has_archives(c:&Connection)->Result<bool>{
 let v:i64=c.pragma_query_value(None,"user_version",|r|r.get(0))?;
 if v==5{
  let extra:i64=c.query_row("SELECT count(*) FROM sqlite_schema WHERE name IN ('archive_object','archive_member')",[],|r|r.get(0))?;
  if extra!=0{return Err(bad("archive tables in legacy sidecar"));}
  return Ok(false);
 }
 let count:i64=c.query_row("SELECT (SELECT count(*) FROM archive_object)+(SELECT count(*) FROM archive_member)",[],|r|r.get(0))?;
 Ok(count!=0)
}
pub(super) fn contains_archives(path:&Path)->Result<bool>{has_archives(&connect(path)?)}
/// Narrow exception to the existing enrolled-media backup guard. A v8/v9
/// sidecar containing only local TXT organization is still a TXT-only library.
/// Any generic records, unknown tables or media files must fail closed.
pub(super) fn txt_series_only(path:&Path)->Result<bool>{
 let c=connect(path)?;
 let v:i64=c.pragma_query_value(None,"user_version",|r|r.get(0))?;
 if v<8{return Ok(false);}
 let mut allowed=vec!["local_media","ebook_checkpoint","pdf_checkpoint","media_metadata","audiobook","audiobook_chapter","archive_object","archive_member","media_series","txt_series","audiobook_series"];
 if v>=9{allowed.push("catalog_tags");}
 if v>=10{allowed.extend(["user_collection","collection_member"]);}
 if v>=11{allowed.push("txt_activity");}
 if v>=12{allowed.push("audio_activity");}
 if v>=13{allowed.push("document_activity");}
 if v>=14{allowed.push("reading_pass_session");}
 let mut q=c.prepare("SELECT name FROM sqlite_schema WHERE type IN ('table','view')")?;
 let names=q.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
 if names.len()!=allowed.len()||names.iter().any(|name|!allowed.contains(&name.as_str())){return Ok(false);}
 for table in allowed{
  if table=="txt_series"||table=="user_collection"||table=="txt_activity"{continue;}
  if table=="collection_member"{
   let exists:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM collection_member WHERE kind!=\'txt\')",[],|r|r.get(0))?;
   if exists{return Ok(false);}continue;
  }
  if table=="reading_pass_session"{
   let exists:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM reading_pass_session WHERE kind!='txt')",[],|r|r.get(0))?;
   if exists{return Ok(false);}continue;
  }
  if table=="catalog_tags"{
   let exists:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM catalog_tags WHERE kind!='txt')",[],|r|r.get(0))?;
   if exists{return Ok(false);}continue;
  }
  let exists:bool=c.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table})"),[],|r|r.get(0))?;
  if exists{return Ok(false);}
 }
 Ok(true)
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
pub(super) fn validate(path:&Path,entries:&Inventory,books:&[Book],allow_archives:bool)->Result<()>{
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
 let archived=has_archives(&c)?;
 if archived&&!allow_archives{return Err(bad("archive links require snapshot v3"));}
 let mut missing=HashSet::new();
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
   match entries.get(&format!("media/objects/{h}")){
    Some(value) if value==&(m.bytes,h.clone())=>{},
    None if allow_archives=>{missing.insert(m.id);},
    _=>return Err(bad("missing or damaged media object")),
   }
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
  let version:i64=c.pragma_query_value(None,"user_version",|r|r.get(0))?;
  if version>=7{
   let mut q=c.prepare("SELECT x.series,x.volume,x.revision,m.id FROM media_series x LEFT JOIN local_media m ON m.id=x.id")?;
   let mut rows=q.query([])?;
   while let Some(r)=rows.next()?{
    bounded(&mut count)?;
    let owner:Option<Vec<u8>>=r.get(3)?;
    if owner.is_none(){return Err(bad("orphaned series"));}
    let value=MediaSeries{series:r.get(0)?,volume:r.get(1)?,revision:number(r.get(2)?)?};
    if value.revision==0||value.clone().checked()?!=value{return Err(bad("noncanonical series"));}
   }
  }
 }
 {
  let version:i64=c.pragma_query_value(None,"user_version",|r|r.get(0))?;
  if version>=8{
   let txt:HashSet<&str>=books.iter().map(|b|b.edition_id.as_str()).collect();
   for (table,group) in [("txt_series",false),("audiobook_series",true)]{
    let mut q=c.prepare(&format!("SELECT id,series,volume,revision FROM {table}"))?;
    let mut rows=q.query([])?;
    while let Some(r)=rows.next()?{
     bounded(&mut count)?;
     let owner=id(r.get(0)?)?;
     if group{
      let exists:i64=c.query_row("SELECT count(*) FROM audiobook WHERE id=?1",[owner.as_bytes().as_slice()],|r|r.get(0))?;
      if exists!=1{return Err(bad("orphaned audiobook series"));}
     }else if !txt.contains(owner.to_string().as_str()){return Err(bad("orphaned TXT series"));}
     let value=MediaSeries{series:r.get(1)?,volume:r.get(2)?,revision:number(r.get(3)?)?};
     if value.revision==0||value.clone().checked()?!=value{return Err(bad("noncanonical catalogue series"));}
    }
   }
  }
 }
 {
  let version:i64=c.pragma_query_value(None,"user_version",|r|r.get(0))?;
  if version>=9{
   let txt:HashSet<&str>=books.iter().map(|b|b.edition_id.as_str()).collect();
   let mut q=c.prepare("SELECT kind,id,tags,revision FROM catalog_tags")?;
   let mut rows=q.query([])?;
   while let Some(r)=rows.next()?{
    bounded(&mut count)?;
    let owner=id(r.get(1)?)?;
    let kind:String=r.get(0)?;
    let table=match kind.as_str(){"txt"=>None,"media"=>Some("local_media"),"audiobook"=>Some("audiobook"),_=>return Err(bad("unknown tag owner kind"))};
    if let Some(table)=table{
     let exists:i64=c.query_row(&format!("SELECT count(*) FROM {table} WHERE id=?1"),[owner.as_bytes().as_slice()],|r|r.get(0))?;
     if exists!=1{return Err(bad("orphaned catalog tags"));}
    }else if !txt.contains(owner.to_string().as_str()){return Err(bad("orphaned TXT tags"));}
    CatalogTags::decode(r.get(2)?,number(r.get(3)?)?)?;
   }
  }
 }
 {
  let version:i64=c.pragma_query_value(None,"user_version",|r|r.get(0))?;
  if version>=10{
   use crate::local_media::{collection_name,MAX_COLLECTIONS,MAX_COLLECTION_MEMBERS};
   let txt:HashSet<&str>=books.iter().map(|b|b.edition_id.as_str()).collect();
   let mut q=c.prepare("SELECT id,name,revision FROM user_collection")?;
   let mut rows=q.query([])?;let mut collections=HashSet::new();
   while let Some(r)=rows.next()?{
    bounded(&mut count)?;
    let owner=id(r.get(0)?)?;let name:String=r.get(1)?;let revision=number(r.get(2)?)?;
    if !collections.insert(owner)||collections.len()>MAX_COLLECTIONS||collection_name(&name)?!=name||revision==0||revision>=i64::MAX as u64{return Err(bad("invalid collection"));}
   }
   let mut q=c.prepare("SELECT collection_id,kind,id FROM collection_member ORDER BY collection_id,kind,id")?;
   let mut rows=q.query([])?;let mut seen=HashSet::new();let mut sizes=BTreeMap::<Uuid,usize>::new();
   while let Some(r)=rows.next()?{
    bounded(&mut count)?;
    let parent=id(r.get(0)?)?;let kind:String=r.get(1)?;let owner=id(r.get(2)?)?;
    let size=sizes.entry(parent).or_default();*size+=1;
    if !collections.contains(&parent)||*size>MAX_COLLECTION_MEMBERS||!seen.insert((parent,kind.clone(),owner)){return Err(bad("invalid collection membership"));}
    let table=match kind.as_str(){"txt"=>None,"media"=>Some("local_media"),"audiobook"=>Some("audiobook"),_=>return Err(bad("unknown collection member kind"))};
    if let Some(table)=table{
     let exists:i64=c.query_row(&format!("SELECT count(*) FROM {table} WHERE id=?1"),[owner.as_bytes().as_slice()],|r|r.get(0))?;
     if exists!=1{return Err(bad("orphaned collection member"));}
    }else if !txt.contains(owner.to_string().as_str()){return Err(bad("orphaned TXT collection member"));}
   }
  }
 }
 {
  let version:i64=c.pragma_query_value(None,"user_version",|r|r.get(0))?;
  if version>=11{
   use crate::{activity::MAX_TXT_SESSIONS,storage::local_media::activity::{activity_row,ACTIVITY_COLS}};
   let owners:BTreeMap<_,_>=books.iter().map(|b|(b.edition_id.as_str(),b)).collect();
   let mut q=c.prepare(&format!("SELECT {ACTIVITY_COLS} FROM txt_activity ORDER BY edition,id"))?;
   let mut rows=q.query([])?;let mut sessions=0;
   let mut cached:Option<(Uuid,String)>=None;
   while let Some(r)=rows.next()?{
    bounded(&mut count)?;sessions+=1;
    if sessions>MAX_TXT_SESSIONS{return Err(bad("TXT session limit"));}
    let session=activity_row(r)?;
    let owner=session.edition.to_string();
    let book=owners.get(owner.as_str()).ok_or_else(||bad("orphaned TXT activity"))?;
    if cached.as_ref().is_none_or(|(id,_)|*id!=session.edition){
     let root=path.parent().ok_or_else(||bad("snapshot root missing"))?;
     let text=std::fs::read_to_string(root.join("objects").join(&book.hash))?;
     if text.len() as i64!=book.bytes{return Err(bad("TXT activity coordinate length"));}
     cached=Some((session.edition,text));
    }
    session.check_boundaries(&cached.as_ref().ok_or_else(||bad("missing TXT coordinate"))?.1)?;
   }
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
 {
  let version:i64=c.pragma_query_value(None,"user_version",|r|r.get(0))?;
  if version>=12{
   use crate::{activity::MAX_AUDIO_SESSIONS,storage::local_media::activity::{audio_activity_row,AUDIO_ACTIVITY_COLS}};
   let mut q=c.prepare(&format!("SELECT {AUDIO_ACTIVITY_COLS} FROM audio_activity"))?;
   let mut rows=q.query([])?;let mut sessions=0;
   while let Some(r)=rows.next()?{
    bounded(&mut count)?;sessions+=1;
    if sessions>MAX_AUDIO_SESSIONS{return Err(bad("audio session limit"));}
    let a=audio_activity_row(r)?;
    let format:String=c.query_row("SELECT format FROM local_media WHERE id=?1",[a.session.edition.as_bytes().as_slice()],|r|r.get(0))?;
    if !MediaFormat::from_extension(&format)?.is_audio(){return Err(bad("audio activity owner format"));}
    if let Some(group)=a.group{
     let exists:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM audiobook_chapter WHERE book_id=?1 AND media_id=?2)",rusqlite::params![group.as_bytes().as_slice(),a.session.edition.as_bytes().as_slice()],|r|r.get(0))?;
     if !exists{return Err(bad("audio activity group membership"));}
    }
   }
  }
 }
 {
  let version:i64=c.pragma_query_value(None,"user_version",|r|r.get(0))?;
  if version>=13{
   use crate::{activity::MAX_DOCUMENT_SESSIONS,storage::local_media::activity::{document_activity_row,DOCUMENT_ACTIVITY_COLS}};
   let mut q=c.prepare(&format!("SELECT {DOCUMENT_ACTIVITY_COLS} FROM document_activity"))?;
   let mut rows=q.query([])?;let mut sessions=0;
   while let Some(r)=rows.next()?{
    bounded(&mut count)?;sessions+=1;
    if sessions>MAX_DOCUMENT_SESSIONS{return Err(bad("document session limit"));}
    let a=document_activity_row(r)?;
    let (format,digest):(String,Vec<u8>)=c.query_row("SELECT format,hash FROM local_media WHERE id=?1",[a.session.edition.as_bytes().as_slice()],|r|Ok((r.get(0)?,r.get(1)?)))?;
    if !a.space.matches_format(MediaFormat::from_extension(&format)?)||hash(digest)?!=a.source_hash{return Err(bad("document activity owner mismatch"));}
   }
  }
 }
 {
  let version:i64=c.pragma_query_value(None,"user_version",|r|r.get(0))?;
  if version>=14{
   let mut q=c.prepare("SELECT kind,session_id,edition,pass_no,first FROM reading_pass_session ORDER BY kind,edition,pass_no,first DESC,session_id")?;
   let mut rows=q.query([])?;let mut previous:Option<(String,Uuid,i64)>=None;let mut seen=HashSet::new();
   while let Some(r)=rows.next()?{
    bounded(&mut count)?;
    let kind:String=r.get(0)?;let session=id(r.get(1)?)?;let edition=id(r.get(2)?)?;let pass:i64=r.get(3)?;let first:i64=r.get(4)?;
    let table=match kind.as_str(){"txt"=>"txt_activity","document"=>"document_activity",_=>return Err(bad("unknown reading pass kind"))};
    if !(1..=4096).contains(&pass)||!(0..=1).contains(&first)||!seen.insert((kind.clone(),session)){return Err(bad("invalid reading pass association"));}
    let (owner,offset):(Vec<u8>,i64)=c.query_row(&format!("SELECT edition,opened_offset FROM {table} WHERE id=?1"),[session.as_bytes().as_slice()],|r|Ok((r.get(0)?,r.get(1)?)))?;
    if id(owner)?!=edition||(first==1&&offset!=0){return Err(bad("reading pass owner or start mismatch"));}
    let same=previous.as_ref().is_some_and(|(k,e,n)|k==&kind&&*e==edition&&*n==pass);
    if same{if first!=0{return Err(bad("duplicate reading pass start"));}}
    else{
     let expected=previous.as_ref().filter(|(k,e,_)|k==&kind&&*e==edition).map_or(1,|(_,_,n)|n+1);
     if first!=1||pass!=expected{return Err(bad("missing or noncontiguous reading pass start"));}
    }
    previous=Some((kind,edition,pass));
   }
  }
 }
 if archived{
  validate_archives(path,&c,entries,books,&mut missing,&mut count)?;
 }
 if !missing.is_empty(){return Err(bad("missing canonical media without verified archive link"));}
 Ok(())
}

/// Verify every retained source and every link, including materialized
/// editions. An archive hash alone is insufficient proof of recoverability.
/// Read each ZIP once and stream each selected member to a hash-only sink.
fn validate_archives(path:&Path,c:&Connection,entries:&Inventory,books:&[Book],missing:&mut HashSet<Uuid>,count:&mut usize)->Result<()>{
 let root=path.parent().ok_or_else(||bad("snapshot root missing"))?;
 let txt:BTreeMap<_,_>=books.iter().map(|b|(b.edition_id.as_str(),b)).collect();
 let mut objects=c.prepare("SELECT hash,bytes FROM archive_object ORDER BY hash")?;
 let mut links=c.prepare("SELECT ordinal,name,edition,format,hash,bytes FROM archive_member WHERE archive_hash=?1 ORDER BY ordinal")?;
 let mut media=c.prepare("SELECT format,hash,bytes FROM local_media WHERE id=?1")?;
 let mut rows=objects.query([])?;
 while let Some(r)=rows.next()?{
  bounded(count)?;
  let object=ArchiveObject{hash:hash(r.get(0)?)?,bytes:number(r.get(1)?)?};
  object.check()?;
  let hex=object.hash.iter().map(|b|format!("{b:02x}")).collect::<String>();
  let name=format!("media/objects/{hex}");
  if entries.get(&name)!=Some(&(object.bytes,hex)){return Err(bad("missing or damaged retained archive"));}
  let file=File::open(root.join(&name))?;
  let mut zip=VerifiedZip::open(file)?;
  let mut lr=links.query([&object.hash[..]])?;
  let mut members=Vec::new();
  while let Some(r)=lr.next()?{
   bounded(count)?;
   if members.len()>=MAX_ARCHIVE_MEMBERS{return Err(bad("archive member count limit"));}
   let member=ArchiveMember{index:r.get(0)?,name:r.get(1)?,edition:id(r.get(2)?)?,format:MediaFormat::from_extension(&r.get::<_,String>(3)?)?,hash:hash(r.get(4)?)?,bytes:number(r.get(5)?)?};
   member.check()?;
   if member.format==MediaFormat::Txt{
    let key=member.edition.to_string();
    let b=txt.get(key.as_str()).ok_or_else(||bad("archive TXT edition missing"))?;
    let hex=member.hash.iter().map(|b|format!("{b:02x}")).collect::<String>();
    if b.hash!=hex||number(b.bytes)?!=member.bytes{return Err(bad("archive TXT identity mismatch"));}
   }else{
    let (format,h,size):(String,Vec<u8>,i64)=media.query_row([member.edition.as_bytes().as_slice()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    if MediaFormat::from_extension(&format)?!=member.format||hash(h)?!=member.hash||number(size)?!=member.bytes{return Err(bad("archive media identity mismatch"));}
   }
   zip.verify_member(&member)?;
   if member.format!=MediaFormat::Txt{missing.remove(&member.edition);}
   members.push(member);
  }
  crate::archive::check_members(&members)?;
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
  validate(&out,&entries,&[],false).unwrap();
  assert!(validate(&out,&Inventory::new(),&[],false).is_err());
  let c=connect(&out).unwrap();
  assert_eq!(c.query_row("SELECT current FROM audiobook",[],|r|r.get::<_,i64>(0)).unwrap(),1);
 }
}
