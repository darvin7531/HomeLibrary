//! Bounded read-only Nero chapter-list parser for ISO BMFF/M4B/M4A.
//! The caller resolves a verified private CAS file; never follow media references.
//! Only moov/udta/chpl is supported, not QuickTime chapter tracks.
use std::io::{Read,Seek,SeekFrom};
use crate::{CommandResult,err};
use serde::Serialize;

const MAX_BOXES:usize=16_384;
const MAX_CHPL_BYTES:u64=9+255*(8+1+255);

#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub(super) struct EmbeddedChapter{pub title:String,pub start_ms:u64}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub(super) struct EmbeddedChapters{pub kind:&'static str,pub chapters:Vec<EmbeddedChapter>}

#[derive(Clone,Copy)]
struct Atom{kind:[u8;4],body:u64,end:u64}
fn atom(r:&mut (impl Read+Seek),at:u64,end:u64,budget:&mut usize)->CommandResult<Atom>{
 if *budget==0{return Err("MP4 box count limit".into());}
 *budget-=1;
 if end.checked_sub(at).is_none_or(|n|n<8){return Err("truncated MP4 box header".into());}
 r.seek(SeekFrom::Start(at)).map_err(err)?;
 let mut h=[0;8];r.read_exact(&mut h).map_err(err)?;
 let n=u32::from_be_bytes(h[..4].try_into().unwrap());
 let (size,header)=match n{
  0=>(end-at,8),
  1=>{
   if end-at<16{return Err("truncated extended MP4 box header".into());}
   let mut b=[0;8];r.read_exact(&mut b).map_err(err)?;(u64::from_be_bytes(b),16)
  }
  n=>(n as u64,8)
 };
 if size<header||size>end-at{return Err("MP4 box outside parent bounds".into());}
 Ok(Atom{kind:h[4..].try_into().unwrap(),body:at+header,end:at+size})
}
fn payload(r:&mut (impl Read+Seek),a:Atom)->CommandResult<Vec<EmbeddedChapter>>{
 let n=a.end-a.body;
 if !(5..=MAX_CHPL_BYTES).contains(&n){return Err("invalid Nero chapter box size".into());}
 let mut bytes=vec![0;n as usize];
 r.seek(SeekFrom::Start(a.body)).map_err(err)?;r.read_exact(&mut bytes).map_err(err)?;
 decode(&bytes)
}
fn decode(bytes:&[u8])->CommandResult<Vec<EmbeddedChapter>>{
 // FullBox version 0: count immediately after version/flags.
 // Version 1: four additional reserved bytes, then one-byte count.
 let offset=match bytes.first(){Some(0)=>4,Some(1)=>8,_=>return Err("unsupported Nero chapter list version".into())};
 let count=*bytes.get(offset).ok_or("truncated Nero chapter list")? as usize;
 let mut i=offset+1;let mut chapters:Vec<EmbeddedChapter>=Vec::with_capacity(count);
 for number in 0..count{
  let h=bytes.get(i..i+9).ok_or("truncated Nero chapter entry")?;
  let ticks=u64::from_be_bytes(h[..8].try_into().unwrap());
  if ticks>i64::MAX as u64{return Err("invalid Nero chapter timestamp".into());}
  // Nero time base is 100 ns; the existing audio coordinate is milliseconds.
  let start_ms=ticks/10_000;let len=h[8] as usize;i+=9;
  let raw=bytes.get(i..i+len).ok_or("truncated Nero chapter title")?;i+=len;
  let decoded=String::from_utf8_lossy(raw);
  let title=decoded.chars().filter(|c|!c.is_control()).collect::<String>().trim().to_owned();
  let title=if title.is_empty(){format!("Глава {}",number+1)}else{title};
  if chapters.last().is_some_and(|c|c.start_ms>=start_ms){return Err("non-increasing Nero chapter timestamps".into());}
  chapters.push(EmbeddedChapter{title,start_ms});
 }
 if i!=bytes.len(){return Err("unexpected trailing Nero chapter data".into());}
 Ok(chapters)
}
fn scan(r:&mut (impl Read+Seek),start:u64,end:u64,level:u8,budget:&mut usize,found:&mut Option<Vec<EmbeddedChapter>>)->CommandResult<()>{
 let mut at=start;
 while at<end{
  let a=atom(r,at,end,budget)?;
  match (level,&a.kind){
   (0,b"moov")|(1,b"udta")=>scan(r,a.body,a.end,level+1,budget,found)?,
   (2,b"chpl")=>{
    if found.is_some(){return Err("ambiguous multiple Nero chapter lists".into());}
    *found=Some(payload(r,a)?);
   }
   _=>{} // skip mdat, unknown boxes and external data references without reading
  }
  at=a.end;
 }
 Ok(())
}
pub(super) fn read_chapters(r:&mut (impl Read+Seek))->CommandResult<EmbeddedChapters>{
 let end=r.seek(SeekFrom::End(0)).map_err(err)?;
 if end<8{return Err("truncated MP4 file".into());}
 let mut found=None;let mut budget=MAX_BOXES;scan(r,0,end,0,&mut budget,&mut found)?;
 Ok(match found{
  Some(chapters)=>EmbeddedChapters{kind:"nero",chapters},
  None=>EmbeddedChapters{kind:"no_supported_chapters",chapters:Vec::new()}
 })
}
pub(super) fn for_edition(h:&homelibrary_core::RuntimeHandle,id:uuid::Uuid)->CommandResult<EmbeddedChapters>{
 use homelibrary_core::media::MediaFormat;
 let (item,path)=h.local_audio_source(id).map_err(err)?.wait().map_err(err)?;
 if !matches!(item.format,MediaFormat::M4b|MediaFormat::M4a){
  return Ok(EmbeddedChapters{kind:"unsupported_format",chapters:Vec::new()});
 }
 let mut file=std::fs::File::open(path).map_err(err)?;
 read_chapters(&mut file)
}
#[cfg(test)]
mod tests{
 use super::*;
 use std::io::Cursor;
 fn bx(kind:&[u8;4],body:&[u8])->Vec<u8>{
  let mut v=((body.len()+8) as u32).to_be_bytes().to_vec();v.extend(kind);v.extend(body);v
 }
 fn chpl(version:u8,entries:&[(u64,&str)])->Vec<u8>{
  let mut v=vec![version,0,0,0];if version==1{v.extend([0;4]);}
  v.push(entries.len() as u8);
  for (ticks,title) in entries{v.extend(ticks.to_be_bytes());v.push(title.len() as u8);v.extend(title.as_bytes());}v
 }
 fn wrap(v:&[u8])->Vec<u8>{bx(b"moov",&bx(b"udta",&bx(b"chpl",v)))}
 #[test]fn parses_both_nero_versions_and_unicode(){
  for version in [0,1]{
   let mut v=bx(b"mdat",&[0;32]);
   v.extend(wrap(&chpl(version,&[(0,"Пролог"),(123_456_789,"Вторая")])));
   let result=read_chapters(&mut Cursor::new(v)).unwrap();
   assert_eq!(result.kind,"nero");assert_eq!(result.chapters[0].title,"Пролог");
   assert_eq!(result.chapters[1].start_ms,12345);
  }
 }
 #[test]fn malformed_or_ambiguous_never_yields_partial_chapters(){
  let valid=chpl(1,&[(0,"One"),(10_000,"Two")]);
  for n in 0..valid.len(){assert!(read_chapters(&mut Cursor::new(wrap(&valid[..n]))).is_err());}
  assert!(read_chapters(&mut Cursor::new(wrap(&chpl(1,&[(20_000,"A"),(10_000,"B")])))).is_err());
  assert!(read_chapters(&mut Cursor::new(wrap(&chpl(1,&[(0,"A"),(9999,"B")])))).is_err());
  assert!(read_chapters(&mut Cursor::new(wrap(&chpl(1,&[(u64::MAX,"A")])))).is_err());
  assert!(read_chapters(&mut Cursor::new(wrap(&chpl(2,&[])))).is_err());
  let mut duplicate=wrap(&valid);duplicate.extend(wrap(&valid));assert!(read_chapters(&mut Cursor::new(duplicate)).is_err());
  let mut out=wrap(&valid);out[..4].copy_from_slice(&u32::MAX.to_be_bytes());assert!(read_chapters(&mut Cursor::new(out)).is_err());
  assert_eq!(read_chapters(&mut Cursor::new(bx(b"mdat",&valid))).unwrap().kind,"no_supported_chapters");
 }
 #[test]fn extended_and_to_end_boxes_and_budget(){
  let inner=bx(b"udta",&bx(b"chpl",&chpl(1,&[(0,"A")])));
  let mut v=1u32.to_be_bytes().to_vec();v.extend(b"moov");v.extend(((16+inner.len()) as u64).to_be_bytes());v.extend(inner);
  assert_eq!(read_chapters(&mut Cursor::new(v)).unwrap().chapters.len(),1);
  let mut v=0u32.to_be_bytes().to_vec();v.extend(b"moov");v.extend(bx(b"udta",&bx(b"chpl",&chpl(0,&[(0,"A")]))));
  assert_eq!(read_chapters(&mut Cursor::new(v)).unwrap().chapters.len(),1);
  assert!(read_chapters(&mut Cursor::new(vec![0;7])).is_err());
  let many=bx(b"free",&[]).repeat(MAX_BOXES+1);
  assert!(read_chapters(&mut Cursor::new(many)).is_err());
 }
 #[test]fn reads_verified_import_and_rejects_missing_object(){
  use homelibrary_core::{Runtime,RuntimeConfig};
  let source=tempfile::tempdir().unwrap();let root=tempfile::tempdir().unwrap();
  let p=source.path().join("Book.m4b");std::fs::write(&p,wrap(&chpl(1,&[(0,"Intro"),(10_000_000,"Second")]))).unwrap();
  let runtime=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=runtime.handle();
  let item=h.import_local_media(p).unwrap().wait().unwrap();
  assert_eq!(for_edition(&h,item.id).unwrap().chapters[1].start_ms,1000);
  let (_,cas)=h.local_audio_source(item.id).unwrap().wait().unwrap();std::fs::remove_file(cas).unwrap();
  assert!(for_edition(&h,item.id).is_err());runtime.shutdown().unwrap();
 }
}
