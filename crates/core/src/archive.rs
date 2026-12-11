//! Local archive source identity; not a new media format or wire object.
use crate::{Error,Result,media::MediaFormat};
use uuid::Uuid;
pub const MAX_ARCHIVE_BYTES:u64=4*1024*1024*1024-1;
pub const MAX_ARCHIVE_MEMBERS:usize=512;
pub const MAX_ARCHIVE_INDEX:u32=4095;
/// Bound recovery work even when many copies of one edition were imported.
pub const MAX_RECOVERY_SOURCES:usize=16;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct ArchiveObject{pub hash:[u8;32],pub bytes:u64}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ArchiveMember{
 pub index:u32,pub name:String,pub edition:Uuid,pub format:MediaFormat,pub hash:[u8;32],pub bytes:u64
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ArchiveSource{pub object:ArchiveObject,pub member:ArchiveMember}
impl ArchiveObject{
 pub(crate) fn check(&self)->Result<()>{
  if !(22..=MAX_ARCHIVE_BYTES).contains(&self.bytes){return Err(Error::Invalid("archive size bounds".into()));}Ok(())
 }
}
impl ArchiveMember{
 pub(crate) fn check(&self)->Result<()>{
  if self.index>MAX_ARCHIVE_INDEX||self.edition.is_nil()||self.name.is_empty()||self.name.len()>1024||
   self.name.chars().any(|c|c.is_control()||c=='\\'||c==':')||
   self.name.split('/').any(|p|p.is_empty()||p=="."||p==".."||p.len()>240){
   return Err(Error::Invalid("invalid archive member identity".into()));
  }
  let ext=std::path::Path::new(&self.name).extension().and_then(|e|e.to_str()).unwrap_or_default();
  let cap=match self.format{
   MediaFormat::Txt=>16*1024*1024,MediaFormat::Epub|MediaFormat::Fb2=>64*1024*1024,
   MediaFormat::Pdf=>256*1024*1024,_=>2*1024*1024*1024
  };
  if MediaFormat::from_extension(ext)?!=self.format||!(1..=cap).contains(&self.bytes){
   return Err(Error::Invalid("archive member format or size mismatch".into()));
  }
  Ok(())
 }
}
pub(crate) fn check_members(members:&[ArchiveMember])->Result<()>{
 if !(1..=MAX_ARCHIVE_MEMBERS).contains(&members.len()){return Err(Error::Invalid("archive member count".into()));}
 let mut indices=std::collections::HashSet::new();let mut names=std::collections::HashSet::new();
 for m in members{m.check()?;if !indices.insert(m.index)||!names.insert(&m.name){return Err(Error::Invalid("duplicate archive member identity".into()));}}
 Ok(())
}


/// Native read intent. A request to play audio cannot restore a PDF or TXT.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum ArchiveReadKind{Txt,Audio,Ebook,Pdf}
impl ArchiveReadKind{
 pub(crate) fn accepts(self,format:MediaFormat)->bool{match self{
  Self::Txt=>format==MediaFormat::Txt,Self::Audio=>format.is_audio(),
  Self::Ebook=>format.is_ebook(),Self::Pdf=>format==MediaFormat::Pdf
 }}
}
/// Trusted native worker only. Paths never cross frontend IPC.
#[derive(Debug,Clone)]
pub struct ArchiveRecovery{
 pub source:ArchiveSource,pub archive_path:std::path::PathBuf,pub staging_dir:std::path::PathBuf
}

/// In-process capability issued only after durable publication. Native caller
/// must use extracted members of the reviewed snapshot; never expose via IPC.
#[derive(Debug,Clone)]
pub struct PreparedArchive{
 pub(crate) object:ArchiveObject,pub(crate) root:std::path::PathBuf,
 pub(crate) stamp:(u64,u64,u64,i64,i64,i64,i64)
}
impl PreparedArchive{pub fn object(&self)->ArchiveObject{self.object}}
