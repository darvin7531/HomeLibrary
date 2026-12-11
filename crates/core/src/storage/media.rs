//! Binary CAS with persistent partials, under the single Library owner.
use crate::{DiskPolicy,Error,Result,media::{AssetManifest,AssetProgress,MANIFEST_BYTES,MAX_MEDIA_BYTES,MEDIA_CHUNK,range}};
use sha2::{Digest,Sha256};
use std::{fs::{self,File,OpenOptions},io::{Read,Write,Seek,SeekFrom},path::{Path,PathBuf}};
use tempfile::NamedTempFile;
use uuid::Uuid;
pub(crate) struct MediaStore{root:PathBuf,policy:DiskPolicy}
fn bad(s:&str)->Error{Error::Integrity(s.into())}
fn regular(p:&Path)->Result<Option<u64>>{match fs::symlink_metadata(p){
 Ok(m) if m.is_file()=>Ok(Some(m.len())),Ok(_)=>Err(bad("nonregular media path")),
 Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(None),Err(e)=>Err(e.into())}}
fn digest(p:&Path,size:u64)->Result<[u8;32]>{
 if regular(p)?!=Some(size){return Err(bad("media length"));}
 let mut f=File::open(p)?;let mut h=Sha256::new();let mut buf=[0;65536];let mut left=size;
 while left>0{let n=left.min(buf.len() as u64) as usize;f.read_exact(&mut buf[..n])?;h.update(&buf[..n]);left-=n as u64;}
 if f.read(&mut buf[..1])?!=0{return Err(bad("media grew"));}Ok(h.finalize().into())
}
impl MediaStore{
 pub(crate) fn open(root:&Path,policy:DiskPolicy)->Result<Self>{
  let dir=root.join("media");
  for d in ["manifests","objects","partial"]{fs::create_dir_all(dir.join(d))?;}
  crate::storage::sync_dir(&dir)?;crate::storage::sync_dir(root)?;Ok(Self{root:dir,policy})
 }
 fn manifest(&self,id:Uuid)->PathBuf{self.root.join("manifests").join(id.to_string())}
 fn part(&self,m:&AssetManifest)->PathBuf{self.root.join("partial").join(m.edition.to_string())}
 fn obj(&self,m:&AssetManifest)->PathBuf{self.root.join("objects").join(m.hash.iter().map(|b|format!("{b:02x}")).collect::<String>())}
 pub(crate) fn get(&self,id:Uuid)->Result<Option<AssetManifest>>{
  let p=self.manifest(id);
  match regular(&p)?{None=>Ok(None),Some(n) if n==MANIFEST_BYTES as u64=>{
   let mut b=[0;MANIFEST_BYTES];File::open(p)?.read_exact(&mut b)?;let m=AssetManifest::decode(&b)?;
   if m.edition!=id{return Err(bad("manifest path mismatch"));}Ok(Some(m))},_=>Err(bad("manifest length"))}
 }
 pub(crate) fn remember(&self,m:&AssetManifest)->Result<()>{
  if let Some(old)=self.get(m.edition)?{if old!=*m{return Err(bad("conflicting asset manifest"));}return Ok(());}
  let dir=self.root.join("manifests");
  if fs::read_dir(&dir)?.take(crate::catalog::MAX_CATALOG_FACTS).count()>=crate::catalog::MAX_CATALOG_FACTS{return Err(bad("manifest capacity"));}
  let mut t=NamedTempFile::new_in(&dir)?;t.write_all(&m.encode()?)?;t.as_file().sync_all()?;
  t.persist_noclobber(self.manifest(m.edition)).map_err(|e|e.error)?;crate::storage::sync_dir(&dir)
 }
 /// Cheap availability hint; final completion is verified by progress/finish.
 pub(crate) fn available(&self,m:&AssetManifest)->Result<bool>{
  match regular(&self.obj(m))?{None=>Ok(false),Some(n) if n==m.size=>Ok(true),Some(_)=>Err(bad("published asset length"))}
 }
 pub(crate) fn progress(&self,m:&AssetManifest)->Result<AssetProgress>{
  if regular(&self.obj(m))?.is_some(){if digest(&self.obj(m),m.size)?!=m.hash{return Err(bad("corrupt published asset"));}
   return Ok(AssetProgress{received:m.size,total:m.size,complete:true});}
  let received=regular(&self.part(m))?.unwrap_or(0);
  if received>m.size{return Err(bad("partial exceeds manifest"));}Ok(AssetProgress{received,total:m.size,complete:false})
 }
 pub(crate) fn append(&self,m:&AssetManifest,offset:u64,data:&[u8])->Result<u64>{
  range(offset,data.len(),m.size)?;
  if regular(&self.obj(m))?.is_some(){return Err(bad("asset already published"));}
  let p=self.part(m);if regular(&p)?.unwrap_or(0)!=offset{return Err(bad("unexpected persisted offset"));}
  self.policy.check_limit(m.size)?;self.policy.check_space(&self.root.join("partial"),data.len() as u64)?;
  let mut f=OpenOptions::new().create(true).append(true).open(p)?;
  if f.metadata()?.len()!=offset{return Err(bad("partial offset changed"));}
  f.write_all(data)?;f.sync_all()?;crate::storage::sync_dir(&self.root.join("partial"))?;Ok(offset+data.len() as u64)
 }
 pub(crate) fn finish(&self,m:&AssetManifest)->Result<AssetProgress>{
  let obj=self.obj(m);let part=self.part(m);if regular(&obj)?.is_some(){return self.progress(m);}
  if regular(&part)?!=Some(m.size){return Err(bad("incomplete download"));}
  if digest(&part,m.size)?!=m.hash{fs::remove_file(&part)?;crate::storage::sync_dir(&self.root.join("partial"))?;return Err(bad("asset digest mismatch; partial discarded"));}
  File::open(&part)?.sync_all()?;fs::hard_link(&part,&obj)?;crate::storage::sync_dir(&self.root.join("objects"))?;
  fs::remove_file(&part)?;crate::storage::sync_dir(&self.root.join("partial"))?;
  Ok(AssetProgress{received:m.size,total:m.size,complete:true})
 }
 pub(crate) fn read(&self,m:&AssetManifest,offset:u64,len:usize)->Result<Vec<u8>>{
  range(offset,len,m.size)?;let p=self.obj(m);if regular(&p)?!=Some(m.size){return Err(Error::NotFound("local media object".into()));}
  let mut f=File::open(p)?;f.seek(SeekFrom::Start(offset))?;let mut b=vec![0;len];f.read_exact(&mut b)?;Ok(b)
 }
 pub(crate) fn stage(&self,p:&Path)->Result<(NamedTempFile,u64,[u8;32])>{
  let n=regular(p)?.ok_or_else(||Error::NotFound("source file".into()))?;
  if !(1..=MAX_MEDIA_BYTES).contains(&n){return Err(bad("source size"));}
  self.policy.check_limit(n)?;self.policy.check_space(&self.root.join("partial"),n)?;
  let mut f=File::open(p)?;let mut t=NamedTempFile::new_in(self.root.join("partial"))?;
  let mut buf=vec![0;MEDIA_CHUNK];let mut h=Sha256::new();let mut left=n;
  while left>0{let k=left.min(MEDIA_CHUNK as u64) as usize;f.read_exact(&mut buf[..k])?;t.write_all(&buf[..k])?;h.update(&buf[..k]);left-=k as u64;}
  if f.read(&mut buf[..1])?!=0{return Err(bad("source grew"));}t.as_file().sync_all()?;Ok((t,n,h.finalize().into()))
 }
 fn local_path(&self,hash:&[u8;32])->PathBuf{self.root.join("objects").join(hash.iter().map(|b|format!("{b:02x}")).collect::<String>())}
 pub(crate) fn local_stamp(&self,hash:&[u8;32],size:u64)->Result<(u64,u64,u64,i64,i64,i64,i64)>{
  use std::os::unix::fs::MetadataExt;
  let m=fs::symlink_metadata(self.local_path(hash))?;
  if !m.is_file()||m.len()!=size{return Err(bad("local archive object changed"));}
  Ok((m.dev(),m.ino(),m.len(),m.mtime(),m.mtime_nsec(),m.ctime(),m.ctime_nsec()))
 }
 pub(crate) fn local_missing(&self,hash:&[u8;32])->Result<bool>{Ok(regular(&self.local_path(hash))?.is_none())}
 pub(crate) fn verified_local(&self,hash:&[u8;32],size:u64)->Result<PathBuf>{
  let p=self.local_path(hash);if digest(&p,size)?!=*hash{return Err(bad("local media digest mismatch"));}Ok(p)
 }
 pub(crate) fn publish_local(&self,hash:&[u8;32],size:u64,t:NamedTempFile)->Result<()>{
  if digest(t.path(),size)?!=*hash{return Err(bad("local staged digest mismatch"));}
  let p=self.local_path(hash);
  if regular(&p)?.is_some(){self.verified_local(hash,size)?;return Ok(());}
  fs::hard_link(t.path(),p)?;crate::storage::sync_dir(&self.root.join("objects"))
 }
 pub(crate) fn publish(&self,m:&AssetManifest,t:NamedTempFile)->Result<()>{
  if digest(t.path(),m.size)?!=m.hash{return Err(bad("staged source mismatch"));}
  let obj=self.obj(m);if regular(&obj)?.is_some(){self.progress(m)?;return Ok(());}
  fs::hard_link(t.path(),obj)?;crate::storage::sync_dir(&self.root.join("objects"))
 }
}
