//! Portable single-file transport of an existing verified snapshot.
//! No compression, executable content, arbitrary paths or live DB copying.
//! Format: magic, little-endian u32 record count, repeated u16 name length,
//! ASCII allowlisted name, u64 byte length, exact file bytes.
use crate::{BackupReport,DiskPolicy,Error,Library,Result,storage::sync_dir};
use std::{collections::BTreeSet,fs::{self,File,OpenOptions},io::{self,Read,Write},path::Path};

const MAGIC:&[u8;9]=b"HLBACKUP\x01";
const MAX_FILES:usize=100_000;
const MAX_NAME:usize=256;
const MAX_FILE:u64=8*1024*1024*1024;
const MAX_TOTAL:u64=256*1024*1024*1024;
fn bad(s:&str)->Error{Error::Integrity(format!("backup file: {s}"))}
fn leaf(s:&str)->bool{!s.is_empty()&&s!="."&&s!=".."&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b"._-".contains(&b))}
fn allowed(s:&str)->bool{
 if matches!(s,".backup"|"manifest.tsv"|"library.db"|"local-media.db"){return true;}
 ["objects/","staging/","media/objects/"].iter().any(|p|s.strip_prefix(*p).is_some_and(leaf))
}
fn add(total:u64,n:u64,policy:DiskPolicy)->Result<u64>{
 let t=total.checked_add(n).filter(|v|*v<=MAX_TOTAL).ok_or_else(||bad("total size limit"))?;
 policy.check_limit(t)?;Ok(t)
}
fn size(path:&Path)->Result<u64>{
 let m=fs::symlink_metadata(path)?;
 if !m.is_file()||m.len()>MAX_FILE{return Err(bad("file type or size limit"));}
 Ok(m.len())
}
fn files(root:&Path)->Result<Vec<String>>{
 let mut names=vec![".backup".into(),"library.db".into(),"manifest.tsv".into()];
 if root.join("local-media.db").try_exists()?{names.push("local-media.db".into());}
 for dir in ["objects","staging","media/objects"]{
  let path=root.join(dir);
  if dir=="media/objects"&&!path.try_exists()?{continue;}
  if !fs::symlink_metadata(&path)?.is_dir(){return Err(bad("not a real directory"));}
  for entry in fs::read_dir(path)?{
   let name=format!("{dir}/{}",entry?.file_name().into_string().map_err(|_|bad("non-UTF8 filename"))?);
   if !allowed(&name)||name.len()>MAX_NAME||names.len()>=MAX_FILES{return Err(bad("record limit or invalid name"));}
   names.push(name);
  }
 }
 names.sort_unstable();Ok(names)
}
/// The caller owns a completed private snapshot and the output stream.
/// Output is not a valid backup until all bytes and flush succeed.
pub fn write_snapshot(root:&Path,out:&mut impl Write,policy:DiskPolicy)->Result<BackupReport>{
 let report=Library::verify_backup(root)?;
 let names=files(root)?;
 let mut total=0;
 let mut records=Vec::with_capacity(names.len());
 for name in names{
  let n=size(&root.join(&name))?;
  total=add(total,n,policy)?;
  records.push((name,n));
 }
 out.write_all(MAGIC)?;
 out.write_all(&(records.len() as u32).to_le_bytes())?;
 for (name,n) in records{
  out.write_all(&(name.len() as u16).to_le_bytes())?;out.write_all(name.as_bytes())?;out.write_all(&n.to_le_bytes())?;
  let mut file=File::open(root.join(name))?;
  if io::copy(&mut (&mut file).take(n),out)?!=n{return Err(bad("snapshot file shortened"));}
  let mut extra=[0;1];if file.read(&mut extra)?!=0{return Err(bad("snapshot file grew"));}
 }
 out.flush()?;Ok(report)
}
fn read_number<const N:usize>(r:&mut impl Read)->Result<[u8;N]>{let mut b=[0;N];r.read_exact(&mut b)?;Ok(b)}
/// Decode into a private, RAII-owned temporary directory; only return a
/// verified complete snapshot. Caller must retain the guard during restore.
pub fn read_snapshot(reader:&mut impl Read,parent:&Path,policy:DiskPolicy)->Result<(tempfile::TempDir,BackupReport)>{
 if &read_number::<9>(reader)?!=MAGIC{return Err(bad("unsupported file header"));}
 let count=u32::from_le_bytes(read_number(reader)?) as usize;
 if !(3..=MAX_FILES).contains(&count){return Err(bad("record count limit"));}
 let temp=tempfile::Builder::new().prefix("hl-backup-").tempdir_in(parent)?;
 let root=temp.path();
 fs::create_dir(root.join("objects"))?;fs::create_dir(root.join("staging"))?;
 let mut total=0;let mut seen=BTreeSet::new();
 for _ in 0..count{
  let len=u16::from_le_bytes(read_number(reader)?) as usize;
  if !(1..=MAX_NAME).contains(&len){return Err(bad("name length limit"));}
  let mut raw=vec![0;len];reader.read_exact(&mut raw)?;
  let name=String::from_utf8(raw).map_err(|_|bad("invalid record name"))?;
  if !allowed(&name)||!seen.insert(name.clone()){return Err(bad("unexpected or duplicate path"));}
  let n=u64::from_le_bytes(read_number(reader)?);
  if n>MAX_FILE{return Err(bad("file size limit"));}
  total=add(total,n,policy)?;policy.check_space(root,n)?;
  if name.starts_with("media/objects/"){fs::create_dir_all(root.join("media/objects"))?;}
  let mut out=OpenOptions::new().write(true).create_new(true).open(root.join(&name))?;
  let mut left=n;let mut buf=[0u8;65536];
  while left!=0{
   let take=left.min(buf.len() as u64) as usize;
   reader.read_exact(&mut buf[..take])?;policy.check_space(root,take as u64)?;
   out.write_all(&buf[..take])?;left-=take as u64;
  }
  out.sync_all()?;
 }
 if reader.read(&mut [0u8;1])?!=0{return Err(bad("trailing bytes"));}
 if root.join("local-media.db").exists(){fs::create_dir_all(root.join("media/objects"))?;}
 for dir in ["objects","staging","media/objects","media"]{let p=root.join(dir);if p.exists(){sync_dir(&p)?;}}
 sync_dir(root)?;
 let report=Library::verify_backup(root)?;
 Ok((temp,report))
}

#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn file_roundtrip_and_bad_stream_cleanup(){
  let dir=tempfile::tempdir().unwrap();
  let src=dir.path().join("live");let snap=dir.path().join("snapshot");let restored=dir.path().join("restored");
  let mut lib=Library::open(&src).unwrap();
  let path=dir.path().join("Book.mp3");fs::write(&path,b"audio bytes").unwrap();
  let item=lib.import_local_media(&path).unwrap();let checkpoint=lib.save_audio_checkpoint(item.id,123,0).unwrap();
  let report=lib.backup(&snap).unwrap();let mut bytes=Vec::new();
  assert_eq!(write_snapshot(&snap,&mut bytes,DiskPolicy::default()).unwrap(),report);
  let parent=dir.path().join("unpack");fs::create_dir(&parent).unwrap();
  let (guard,actual)=read_snapshot(&mut bytes.as_slice(),&parent,DiskPolicy::default()).unwrap();
  assert_eq!(actual,report);
  Library::restore_backup(guard.path(),&restored).unwrap();drop(guard);
  let copy=Library::open(restored).unwrap();
  assert_eq!(copy.local_audio_source(item.id).unwrap().0,checkpoint);
  let mut extra=bytes.clone();extra.push(0);
  assert!(read_snapshot(&mut extra.as_slice(),&parent,DiskPolicy::default()).is_err());
  assert!(read_snapshot(&mut &bytes[..bytes.len()-1],&parent,DiskPolicy::default()).is_err());
  assert_eq!(fs::read_dir(&parent).unwrap().count(),0);
 }
 #[test]fn traversal_duplicate_and_oversize_are_refused(){
  let parent=tempfile::tempdir().unwrap();
  for names in [["../escape","a","b"],[".backup",".backup","library.db"],["objects/file/evil","a","b"]]{
   let mut b=MAGIC.to_vec();b.extend_from_slice(&3u32.to_le_bytes());
   for n in names{b.extend_from_slice(&(n.len() as u16).to_le_bytes());b.extend_from_slice(n.as_bytes());b.extend_from_slice(&0u64.to_le_bytes());}
   assert!(read_snapshot(&mut b.as_slice(),parent.path(),DiskPolicy::default()).is_err());
  }
  let mut b=MAGIC.to_vec();b.extend_from_slice(&3u32.to_le_bytes());b.extend_from_slice(&7u16.to_le_bytes());b.extend_from_slice(b".backup");b.extend_from_slice(&(MAX_FILE+1).to_le_bytes());
  assert!(read_snapshot(&mut b.as_slice(),parent.path(),DiskPolicy::default()).is_err());
  assert_eq!(fs::read_dir(parent.path()).unwrap().count(),0);
 }
}
