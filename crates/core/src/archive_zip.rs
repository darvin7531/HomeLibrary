//! Bounded classic ZIP reader shared by backup verification and native adapters.
//! No archive member name is used as an output path by this module.
//! Whole-archive CAS verification is the caller's responsibility.
use crate::{archive::{ArchiveMember,MAX_ARCHIVE_BYTES},Error,Result,media::MediaFormat};
use sha2::{Digest,Sha256};
use std::{io::{Read,Seek,SeekFrom,Write},path::Path,collections::HashSet};
use zip::{ZipArchive,CompressionMethod};

const MAX_ARCHIVE:u64=MAX_ARCHIVE_BYTES;
const MAX_ENTRIES:usize=4096;
const MAX_SELECTED:usize=512;
const MAX_DIRECTORY:u64=16*1024*1024;
const MAX_TOTAL:u64=8*1024*1024*1024;
const MAX_RATIO:u64=1000;
const MIB:u64=1024*1024;

#[derive(Debug,Clone)]
pub struct ZipMember{pub index:usize,pub name:String,pub basename:String,pub size:u64,pub compressed:u64,pub txt:bool}
#[derive(Debug,Clone)]
pub struct ZipAttachment{pub name:String,pub kind:&'static str,pub bytes:u64}
#[derive(Debug,Clone)]
pub struct ZipInventory{pub members:Vec<ZipMember>,pub ignored:usize,pub attachments:Vec<ZipAttachment>}
pub struct VerifiedZip<R>{zip:ZipArchive<R>,inventory:ZipInventory}

fn invalid(reason:&str)->Error{Error::Integrity(format!("ZIP: {reason}"))}
fn zip_error(e:zip::result::ZipError)->Error{Error::Integrity(format!("ZIP: {e}"))}

impl<R:Read+Seek> VerifiedZip<R>{
 pub fn open(mut reader:R)->Result<Self>{
  let expected=preflight(&mut reader)?;
  let mut zip=ZipArchive::new(reader).map_err(zip_error)?;
  let inventory=inspect(&mut zip,expected)?;
  Ok(Self{zip,inventory})
 }
 pub fn inventory(&self)->&ZipInventory{&self.inventory}
 /// Read only a reviewed member, bound by its declared expanded length,
 /// consuming EOF for CRC verification. Caller owns the destination.
 pub fn copy_member(&mut self,index:usize,out:&mut impl Write)->Result<[u8;32]>{
  let member=self.inventory.members.iter().find(|m|m.index==index).ok_or_else(||invalid("unknown supported member"))?;
  let size=member.size;
  let mut entry=self.zip.by_index(index).map_err(zip_error)?;
  let mut digest=Sha256::new();let mut buf=[0u8;65536];let mut left=size;
  while left!=0{
   let n=left.min(buf.len() as u64) as usize;
   let got=entry.read(&mut buf[..n])?;
   if got==0{return Err(invalid("expanded length mismatch"));}
   out.write_all(&buf[..got])?;digest.update(&buf[..got]);left-=got as u64;
  }
  let mut extra=[0u8;1];if entry.read(&mut extra)?!=0{return Err(invalid("expanded length mismatch"));}
  Ok(digest.finalize().into())
 }
 /// Verify the actual member stream without creating a materialized file.
 /// The catalog identity and archive object's whole hash are checked outside.
 pub fn verify_member(&mut self,expected:&ArchiveMember)->Result<()>{
  expected.check()?;
  let member=self.inventory.members.iter().find(|m|m.index==expected.index as usize)
   .ok_or_else(||invalid("missing linked member"))?;
  let format=Path::new(&member.basename).extension().and_then(|e|e.to_str()).ok_or_else(||invalid("missing member format"))?;
  if member.name!=expected.name||member.size!=expected.bytes||MediaFormat::from_extension(format)?!=expected.format{
   return Err(invalid("linked member identity mismatch"));
  }
  if self.copy_member(expected.index as usize,&mut std::io::sink())?!=expected.hash{return Err(invalid("linked member digest mismatch"));}
  Ok(())
 }
}

fn preflight(r:&mut (impl Read+Seek))->Result<usize>{
 let end=r.seek(SeekFrom::End(0))?;
 if !(22..=MAX_ARCHIVE).contains(&end){return Err(invalid("archive size limit"));}
 let tail_len=end.min(65_557) as usize;let mut tail=vec![0;tail_len];
 r.seek(SeekFrom::Start(end-tail_len as u64))?;r.read_exact(&mut tail)?;
 let u16at=|i:usize|u16::from_le_bytes(tail[i..i+2].try_into().unwrap());
 let u32at=|i:usize|u32::from_le_bytes(tail[i..i+4].try_into().unwrap());
 let pos=(0..=tail_len-22).rev().find(|&i|tail[i..i+4]==[0x50,0x4b,5,6]&&i+22+u16at(i+20) as usize==tail_len).ok_or_else(||invalid("missing end directory"))?;
 let count=u16at(pos+10) as usize;let size=u32at(pos+12) as u64;let offset=u32at(pos+16) as u64;
 let directory_end=end-tail_len as u64+pos as u64;
 if u16at(pos+4)!=0||u16at(pos+6)!=0||u16at(pos+8) as usize!=count||count>MAX_ENTRIES
  ||size>MAX_DIRECTORY||offset.checked_add(size)!=Some(directory_end){
  return Err(invalid("unsupported ZIP64/split archive or directory limit"));
 }
 // Independently bound the number of central records, even with a false EOCD count.
 let mut at=offset;
 for _ in 0..count{
  if directory_end.saturating_sub(at)<46{return Err(invalid("truncated central directory"));}
  r.seek(SeekFrom::Start(at))?;let mut header=[0;46];r.read_exact(&mut header)?;
  if header[..4]!=[0x50,0x4b,1,2]{return Err(invalid("invalid central directory record"));}
  let n=|i:usize|u16::from_le_bytes(header[i..i+2].try_into().unwrap()) as u64;
  at=at.checked_add(46+n(28)+n(30)+n(32)).ok_or_else(||invalid("directory overflow"))?;
  if at>directory_end{return Err(invalid("central directory record outside bounds"));}
 }
 if at!=directory_end{return Err(invalid("central directory count mismatch"));}
 r.seek(SeekFrom::Start(0))?;
 let mut magic=[0;4];r.read_exact(&mut magic)?;
 if magic!=[0x50,0x4b,3,4]&&!(count==0&&magic==[0x50,0x4b,5,6]){return Err(invalid("unsupported prefixed archive"));}
 r.seek(SeekFrom::Start(0))?;Ok(count)
}
fn safe_name(name:&str,directory:bool)->Result<&str>{
 let name=if directory{name.trim_end_matches('/')}else{name};
 if name.is_empty()||name.len()>1024||name.chars().any(|c|c.is_control()||c=='\\'||c==':')
  ||name.split('/').any(|p|p.is_empty()||p=="."||p==".."||p.len()>240){
  return Err(invalid("unsafe member name"));
 }
 Ok(name.rsplit('/').next().unwrap())
}
fn limit(name:&str)->Option<(u64,bool)>{
 let ext=Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
 Some(match ext.as_str(){
  "txt"=>(16*MIB,true),"epub"|"fb2"=>(64*MIB,false),"pdf"=>(256*MIB,false),
  "mp3"|"m4b"|"m4a"|"ogg"|"flac"|"wav"=>(2*1024*MIB,false),_=>return None
 })
}
fn inspect<R:Read+Seek>(zip:&mut ZipArchive<R>,expected:usize)->Result<ZipInventory>{
 if zip.len()!=expected{return Err(invalid("entry count mismatch"));}
 let mut names=HashSet::new();let mut members=Vec::new();let mut total=0u64;let mut ignored=0;let mut attachments=Vec::new();
 for index in 0..zip.len(){
  let f=zip.by_index_raw(index).map_err(zip_error)?;
  let name=f.name();let basename=safe_name(name,f.is_dir())?;
  if f.enclosed_name().is_none()||f.is_symlink()||f.unix_mode().is_some_and(|m|!matches!(m&0o170000,0|0o100000|0o040000)){
   return Err(invalid("unsafe member type"));
  }
  if !names.insert(name.to_owned()){return Err(invalid("duplicate member path"));}
  if f.is_dir(){continue;}
  let ext=Path::new(basename).extension().and_then(|e|e.to_str()).unwrap_or_default().to_ascii_lowercase();
  let stem=Path::new(basename).file_stem().and_then(|s|s.to_str()).unwrap_or_default().to_ascii_lowercase();
  let candidate=if matches!(ext.as_str(),"jpg"|"jpeg"|"png"|"webp"){Some("image")}
   else if ext=="txt"&&matches!(stem.as_str(),"readme"|"description"|"info"|"about"|"описание"|"аннотация"){Some("description")}else{None};
  if let Some(kind)=candidate{if attachments.len()<128{attachments.push(ZipAttachment{name:name.to_owned(),kind,bytes:f.size()});}}
  let Some((cap,txt))=limit(basename)else{ignored+=1;continue;};
  if f.encrypted(){return Err(invalid("password-protected entries are not supported"));}
  if !matches!(f.compression(),CompressionMethod::Stored|CompressionMethod::Deflated){return Err(invalid("unsupported compression method"));}
  let size=f.size();
  if size==0||size>cap||size>f.compressed_size().saturating_mul(MAX_RATIO){return Err(invalid("member size or expansion ratio limit"));}
  total=total.checked_add(size).filter(|n|*n<=MAX_TOTAL).ok_or_else(||invalid("total expanded size limit"))?;
  if members.len()>=MAX_SELECTED{return Err(invalid("too many supported members"));}
  members.push(ZipMember{index,name:name.to_owned(),basename:basename.to_owned(),size,compressed:f.compressed_size(),txt});
 }
 Ok(ZipInventory{members,ignored,attachments})
}

#[cfg(test)]
mod tests{
 use super::*;
 use std::io::Cursor;
 use uuid::Uuid;
 fn fixture(method:CompressionMethod)->Vec<u8>{
  let mut w=zip::ZipWriter::new(Cursor::new(Vec::new()));
  w.start_file("disc/01.mp3",zip::write::SimpleFileOptions::default().compression_method(method)).unwrap();
  w.write_all(b"audio bytes").unwrap();
  w.start_file("cover.jpg",zip::write::SimpleFileOptions::default()).unwrap();
  w.write_all(b"cover").unwrap();
  w.finish().unwrap().into_inner()
 }
 fn link()->ArchiveMember{ArchiveMember{index:0,name:"disc/01.mp3".into(),edition:Uuid::new_v4(),format:MediaFormat::Mp3,hash:Sha256::digest(b"audio bytes").into(),bytes:11}}
 #[test]
 fn stored_and_deflated_members_verify_without_materialization(){
  for method in [CompressionMethod::Stored,CompressionMethod::Deflated]{
   let mut z=VerifiedZip::open(Cursor::new(fixture(method))).unwrap();
   assert_eq!(z.inventory().members.len(),1);assert_eq!(z.inventory().attachments.len(),1);
   z.verify_member(&link()).unwrap();
   let mut out=Vec::new();assert_eq!(z.copy_member(0,&mut out).unwrap(),link().hash);assert_eq!(out,b"audio bytes");
   let mut bad=link();bad.name="wrong/01.mp3".into();assert!(z.verify_member(&bad).is_err());
   let mut bad=link();bad.hash[0]^=1;assert!(z.verify_member(&bad).is_err());
   let mut bad=link();bad.bytes+=1;assert!(z.verify_member(&bad).is_err());
   let mut bad=link();bad.index=1;assert!(z.verify_member(&bad).is_err());
  }
 }
 #[test]
 fn rejects_corruption_and_truncated_directory(){
  let mut raw=fixture(CompressionMethod::Stored);
  let p=raw.windows(11).position(|w|w==b"audio bytes").unwrap();raw[p]^=1;
  let mut z=VerifiedZip::open(Cursor::new(raw)).unwrap();assert!(z.verify_member(&link()).is_err());
  let mut raw=fixture(CompressionMethod::Stored);raw.pop();
  assert!(VerifiedZip::open(Cursor::new(raw)).is_err());
 }
}
