//! Shared native ZIP import adapter. No archive member becomes a filesystem
//! path. The current slice imports canonical content into the existing core.
use crate::{CommandResult,BookDto,MediaDto,err,mobile_import::Staged};
use uuid::Uuid;
use homelibrary_core::{RuntimeHandle,archive::ArchiveMember,media::MediaFormat};
use serde::Serialize;
use std::{io::{self,Read,Seek,SeekFrom},path::{Path,PathBuf},collections::HashSet};
use zip::{ZipArchive,CompressionMethod};

pub(super) const MAX_ARCHIVE:u64=homelibrary_core::archive::MAX_ARCHIVE_BYTES;
const MAX_ENTRIES:usize=4096;
const MAX_SELECTED:usize=512;
const MAX_DIRECTORY:u64=16*1024*1024;
const MAX_TOTAL:u64=8*1024*1024*1024;
const MAX_RATIO:u64=1000;
const MIB:u64=1024*1024;

#[derive(Serialize)]
pub(super) struct Failure{filename:String,message:String}
#[derive(Serialize)]
struct ImportedAudioFolder{folder:String,ids:Vec<String>}
#[derive(Serialize)]
pub(super) struct ArchiveImport{
 title:String,books:Vec<BookDto>,media:Vec<MediaDto>,audio_folders:Vec<ImportedAudioFolder>,failures:Vec<Failure>,duplicates:usize,ignored:usize,archive_retained:bool,retention_error:Option<String>,deferred_count:usize
}
#[derive(Clone,Serialize)]
struct PreviewMember{index:usize,name:String,folder:String,format:String,bytes:u64,compressed_bytes:u64,audio:bool}
#[derive(Clone,Serialize)]
struct Attachment{name:String,kind:&'static str,bytes:u64}
#[derive(Serialize)]
pub(super) struct ArchivePreview{token:String,title:String,members:Vec<PreviewMember>,attachments:Vec<Attachment>,ignored:usize}
struct Member{index:usize,name:String,basename:String,size:u64,compressed:u64,txt:bool}
impl Member{
 fn preview(&self)->PreviewMember{
  let format=Path::new(&self.basename).extension().and_then(|e|e.to_str()).unwrap_or_default().to_ascii_lowercase();
  let audio=crate::audio_import::AUDIO_EXTENSIONS.contains(&format.as_str());
  PreviewMember{index:self.index,name:self.name.clone(),folder:self.name.rsplit_once('/').map(|(dir,_)|dir.to_owned()).unwrap_or_default(),format,bytes:self.size,compressed_bytes:self.compressed,audio}
 }
}
struct Inventory{members:Vec<Member>,ignored:usize,attachments:Vec<Attachment>}
pub(super) struct Session{
 token:String,title:String,zip:ZipArchive<std::fs::File>,inventory:Inventory,
 // Declared after zip: file handle closes before temp directory is removed.
 _staged:Staged
}
impl Session{
 pub fn open(staged:Staged,title:String)->CommandResult<Self>{
  let mut file=std::fs::File::open(&staged.path).map_err(err)?;
  let expected=preflight(&mut file)?;
  let mut zip=ZipArchive::new(file).map_err(err)?;
  let inventory=inspect(&mut zip,expected)?;
  Ok(Self{token:Uuid::new_v4().to_string(),title,zip,inventory,_staged:staged})
 }
 pub fn preview(&self)->ArchivePreview{
  ArchivePreview{token:self.token.clone(),title:self.title.clone(),members:self.inventory.members.iter().map(Member::preview).collect(),attachments:self.inventory.attachments.clone(),ignored:self.inventory.ignored}
 }
 pub fn matches(&self,token:&str)->bool{self.token==token}
 pub fn selection(&self,token:&str,indices:&[usize])->CommandResult<HashSet<usize>>{
  if !self.matches(token){return Err(invalid("obsolete archive review"));}
  if !(1..=MAX_SELECTED).contains(&indices.len()){return Err(invalid("select at least one supported member"));}
  let selected:HashSet<_>=indices.iter().copied().collect();
  if selected.len()!=indices.len()||selected.iter().any(|i|!self.inventory.members.iter().any(|m|m.index==*i)){
   return Err(invalid("invalid or duplicate member selection"));
  }
  Ok(selected)
 }
 pub fn commit(mut self,h:&RuntimeHandle,parent:&Path,selected:HashSet<usize>,retain:bool,archive_only:bool)->CommandResult<ArchiveImport>{
  let ignored=self.inventory.ignored+self.inventory.members.len()-selected.len();
  let members=self.inventory.members.into_iter().filter(|m|selected.contains(&m.index)).collect();
  if archive_only&&!retain{return Err(invalid("archive-only mode requires source retention"));}
  // Publish and verify the sole durable source before registering new editions.
  let prepared=if archive_only{Some(h.prepare_archive(self._staged.path.clone()).map_err(err)?.wait().map_err(err)?)}else{None};
  let (mut result,links)=import_members(h,&mut self.zip,parent,self.title,members,ignored,prepared.as_ref())?;
  if let Some(prepared)=prepared{
   result.archive_retained=true;
   // Non-TXT links were committed atomically with the media record.
   let text_links:Vec<_>=links.into_iter().filter(|m|m.format==MediaFormat::Txt).collect();
   if !text_links.is_empty(){
    if let Err(e)=h.link_prepared_archive(prepared,text_links).and_then(|t|t.wait()){result.retention_error=Some(e.to_string());}
   }
   if result.books.is_empty()&&result.media.is_empty(){result.retention_error=Some("Archive stored, but no member imported successfully".into());}
  }else if retain{
   if links.is_empty(){result.retention_error=Some("No successful member to retain as source".into());}
   else{
    match h.retain_archive(self._staged.path.clone(),links).and_then(|t|t.wait()){
     Ok(_)=>result.archive_retained=true,
     Err(e)=>result.retention_error=Some(e.to_string()),
    }
   }
  }
  Ok(result)
 }
}
fn invalid(reason:&str)->String{format!("ZIP: {reason}")}

// Preflight the classic EOCD before ZipArchive constructs the metadata index.
// ZIP64 and split archives are intentionally rejected in this first slice.
// No self-extracting/prefixed archives or trailing data.
fn preflight(r:&mut (impl Read+Seek))->CommandResult<usize>{
 let end=r.seek(SeekFrom::End(0)).map_err(err)?;
 if !(22..=MAX_ARCHIVE).contains(&end){return Err(invalid("archive size limit"));}
 let tail_len=end.min(65_557) as usize;let mut tail=vec![0;tail_len];
 r.seek(SeekFrom::Start(end-tail_len as u64)).map_err(err)?;r.read_exact(&mut tail).map_err(err)?;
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
  r.seek(SeekFrom::Start(at)).map_err(err)?;let mut header=[0;46];r.read_exact(&mut header).map_err(err)?;
  if header[..4]!=[0x50,0x4b,1,2]{return Err(invalid("invalid central directory record"));}
  let n=|i:usize|u16::from_le_bytes(header[i..i+2].try_into().unwrap()) as u64;
  at=at.checked_add(46+n(28)+n(30)+n(32)).ok_or_else(||invalid("directory overflow"))?;
  if at>directory_end{return Err(invalid("central directory record outside bounds"));}
 }
 if at!=directory_end{return Err(invalid("central directory count mismatch"));}
 r.seek(SeekFrom::Start(0)).map_err(err)?;
 let mut magic=[0;4];r.read_exact(&mut magic).map_err(err)?;
 if magic!=[0x50,0x4b,3,4]&&!(count==0&&magic==[0x50,0x4b,5,6]){return Err(invalid("unsupported prefixed archive"));}
 r.seek(SeekFrom::Start(0)).map_err(err)?;Ok(count)
}
fn safe_name(name:&str,directory:bool)->CommandResult<&str>{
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
fn inspect<R:Read+Seek>(zip:&mut ZipArchive<R>,expected:usize)->CommandResult<Inventory>{
 if zip.len()!=expected{return Err(invalid("entry count mismatch"));}
 let mut names=HashSet::new();let mut members=Vec::new();let mut total=0u64;let mut ignored=0;let mut attachments=Vec::new();
 for index in 0..zip.len(){
  let f=zip.by_index_raw(index).map_err(err)?;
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
  if let Some(kind)=candidate{if attachments.len()<128{attachments.push(Attachment{name:name.to_owned(),kind,bytes:f.size()});}}
  let Some((cap,txt))=limit(basename)else{ignored+=1;continue;};
  if f.encrypted(){return Err(invalid("password-protected entries are not supported"));}
  if !matches!(f.compression(),CompressionMethod::Stored|CompressionMethod::Deflated){return Err(invalid("unsupported compression method"));}
  let size=f.size();
  if size==0||size>cap||size>f.compressed_size().saturating_mul(MAX_RATIO){return Err(invalid("member size or expansion ratio limit"));}
  total=total.checked_add(size).filter(|n|*n<=MAX_TOTAL).ok_or_else(||invalid("total expanded size limit"))?;
  if members.len()>=MAX_SELECTED{return Err(invalid("too many supported members"));}
  members.push(Member{index,name:name.to_owned(),basename:basename.to_owned(),size,compressed:f.compressed_size(),txt});
 }
 members.sort_by(|a,b|crate::audio_import::natural(&a.name,&b.name));
 Ok(Inventory{members,ignored,attachments})
}
fn extract<R:Read+Seek>(zip:&mut ZipArchive<R>,member:&Member,parent:&Path)->CommandResult<(tempfile::TempDir,PathBuf)>{
 let mut entry=zip.by_index(member.index).map_err(err)?;
 // Flat, private temp directory; paths from archive are never joined.
 let dir=tempfile::Builder::new().prefix("hl-zip-").tempdir_in(parent).map_err(err)?;
 let path=dir.path().join(&member.basename);
 let mut out=std::fs::OpenOptions::new().create_new(true).write(true).open(&path).map_err(err)?;
 let count=io::copy(&mut (&mut entry).take(member.size+1),&mut out).map_err(err)?;
 if count!=member.size{return Err(invalid("expanded length mismatch"));}
 // Read to EOF to ensure CRC verification, even for an exactly sized member.
 let mut extra=[0];if entry.read(&mut extra).map_err(err)?!=0{return Err(invalid("expanded length mismatch"));}
 out.sync_all().map_err(err)?;drop(out);Ok((dir,path))
}
/// Re-materialize just one verified member after a missing canonical object.
/// The temporary member is owned by a lease until the core publishes it.
/// A failed recovery never changes the catalog or overwrites corrupt bytes.
pub(super) fn recover(h:&RuntimeHandle,id:Uuid,kind:homelibrary_core::archive::ArchiveReadKind)->CommandResult<bool>{
 let mut after=None;
 let mut last=None;
 for _ in 0..homelibrary_core::archive::MAX_RECOVERY_SOURCES{
  let next=h.archive_recovery_after(id,kind,after).map_err(err)?.wait().map_err(err);
  let job=match next{
   Ok(Some(job))=>job,
   Ok(None)=>return match last{Some(e)=>Err(e),None=>Ok(false)},
   Err(e)=>return Err(match last{Some(previous)=>format!("{previous}; next archive source: {e}"),None=>e}),
  };
  after=Some((job.source.object.hash,job.source.member.index));
  match recover_one(h,job){
   Ok(())=>return Ok(true),
   Err(e)=>last=Some(e),
  }
 }
 Err(last.unwrap_or_else(||"Archive recovery source limit reached".into()))
}
fn recover_one(h:&RuntimeHandle,job:homelibrary_core::archive::ArchiveRecovery)->CommandResult<()>{
 let mut file=std::fs::File::open(&job.archive_path).map_err(err)?;
 let expected=preflight(&mut file)?;
 let mut zip=ZipArchive::new(file).map_err(err)?;
 let inventory=inspect(&mut zip,expected)?;
 let m=&job.source.member;
 let member=inventory.members.iter().find(|e|e.index==m.index as usize&&e.name==m.name&&e.size==m.bytes)
  .ok_or("retained archive member does not match recorded identity")?;
 let format=Path::new(&member.basename).extension().and_then(|e|e.to_str()).ok_or("missing archive member format")?;
 if MediaFormat::from_extension(format).map_err(err)?!=m.format{return Err("retained archive member format mismatch".into());}
 let (_lease,path)=extract(&mut zip,member,&job.staging_dir)?;
 h.restore_archive_member(job.source,path).map_err(err)?.wait().map_err(err)?;
 Ok(())
}
fn retry_missing<T>(h:&RuntimeHandle,id:Uuid,kind:homelibrary_core::archive::ArchiveReadKind,mut open:impl FnMut()->CommandResult<T>)->CommandResult<T>{
 match open(){
  Ok(value)=>Ok(value),
  Err(original)=>match recover(h,id,kind){
   Ok(true)=>open(),
   Ok(false)=>Err(original),
   Err(recovery)=>Err(format!("{original}; archive recovery: {recovery}"))
  }
 }
}
pub(super) fn audio_source(h:&RuntimeHandle,id:Uuid)->CommandResult<(homelibrary_core::local_media::LocalMedia,PathBuf)>{
 retry_missing(h,id,homelibrary_core::archive::ArchiveReadKind::Audio,||h.local_audio_source(id).map_err(err)?.wait().map_err(err))
}
pub(super) fn ebook_source(h:&RuntimeHandle,id:Uuid)->CommandResult<(homelibrary_core::local_media::LocalMedia,PathBuf)>{
 retry_missing(h,id,homelibrary_core::archive::ArchiveReadKind::Ebook,||h.local_ebook_source(id).map_err(err)?.wait().map_err(err))
}
pub(super) fn pdf_source(h:&RuntimeHandle,id:Uuid)->CommandResult<(homelibrary_core::local_media::LocalMedia,PathBuf)>{
 retry_missing(h,id,homelibrary_core::archive::ArchiveReadKind::Pdf,||h.local_pdf_source(id).map_err(err)?.wait().map_err(err))
}
pub(super) fn read_text(h:&RuntimeHandle,edition:&str)->CommandResult<String>{
 let id=Uuid::parse_str(edition).map_err(err)?;
 retry_missing(h,id,homelibrary_core::archive::ArchiveReadKind::Txt,||h.read_text(edition.to_owned()).map_err(err)?.wait().map_err(err))
}

#[cfg(test)]
fn import(h:&RuntimeHandle,path:&Path,parent:&Path,title:String)->CommandResult<ArchiveImport>{
 let mut file=std::fs::File::open(path).map_err(err)?;
 if !file.metadata().map_err(err)?.is_file(){return Err(invalid("expected regular file"));}
 let expected=preflight(&mut file)?;
 let mut zip=ZipArchive::new(file).map_err(err)?;
 let inventory=inspect(&mut zip,expected)?;
 import_members(h,&mut zip,parent,title,inventory.members,inventory.ignored,None).map(|(r,_)|r)
}
fn decode_hash(value:&str)->CommandResult<[u8;32]>{
 if value.len()!=64||!value.bytes().all(|b|b.is_ascii_hexdigit()){return Err("invalid canonical TXT hash".into());}
 let mut hash=[0;32];for (i,b) in hash.iter_mut().enumerate(){*b=u8::from_str_radix(&value[2*i..2*i+2],16).map_err(err)?;}Ok(hash)
}
fn import_members<R:Read+Seek>(h:&RuntimeHandle,zip:&mut ZipArchive<R>,parent:&Path,title:String,members:Vec<Member>,ignored:usize,prepared:Option<&homelibrary_core::archive::PreparedArchive>)->CommandResult<(ArchiveImport,Vec<ArchiveMember>)>{
 std::fs::create_dir_all(parent).map_err(err)?;
 let mut result=ArchiveImport{title,books:Vec::new(),media:Vec::new(),audio_folders:Vec::new(),failures:Vec::new(),duplicates:0,ignored,archive_retained:false,retention_error:None,deferred_count:0};
 let mut links=Vec::new();
 let mut seen_books=HashSet::new();let mut seen_media=HashSet::new();
 for member in members{
  let status=(||->CommandResult<()>{
   let (_guard,extracted)=extract(zip,&member,parent)?;
   if member.txt{
    let b=h.import_txt(extracted).map_err(err)?.wait().map_err(err)?;
    links.push(ArchiveMember{index:member.index as u32,name:member.name.clone(),edition:Uuid::parse_str(&b.edition_id).map_err(err)?,format:MediaFormat::Txt,hash:decode_hash(&b.hash)?,bytes:member.size});
    if seen_books.insert(b.edition_id.clone()){result.books.push(b.into());}else{result.duplicates+=1;}
   }else{
    let (m,deferred)=if let Some(source)=prepared{
     h.import_archive_media(source.clone(),member.index as u32,member.name.clone(),extracted).map_err(err)?.wait().map_err(err)?
    }else{(h.import_local_media(extracted).map_err(err)?.wait().map_err(err)?,false)};
    if deferred{result.deferred_count+=1;}
    links.push(ArchiveMember{index:member.index as u32,name:member.name.clone(),edition:m.id,format:m.format,hash:m.hash,bytes:member.size});
    if m.format.is_audio(){
     let folder=member.name.rsplit_once('/').map(|(dir,_)|dir).unwrap_or_default();
     if !result.audio_folders.iter().any(|g|g.folder==folder){result.audio_folders.push(ImportedAudioFolder{folder:folder.to_owned(),ids:Vec::new()});}
     let group=result.audio_folders.iter_mut().find(|g|g.folder==folder).ok_or("audio folder missing")?;
     let id=m.id.to_string();
     if !group.ids.contains(&id){group.ids.push(id);}
    }
    if seen_media.insert(m.id){result.media.push(m.into());}else{result.duplicates+=1;}
   }
   Ok(())
  })();
  if let Err(message)=status{result.failures.push(Failure{filename:member.name,message:message.chars().take(512).collect()});}
 }
 Ok((result,links))
}
#[cfg(test)]
mod tests{
 use super::*;
 use std::io::Write;
 use homelibrary_core::{Runtime,RuntimeConfig};
 fn zip(path:&Path,entries:&[(&str,&[u8])]){
  let mut w=zip::ZipWriter::new(std::fs::File::create(path).unwrap());
  for (name,data) in entries{
   w.start_file(*name,zip::write::SimpleFileOptions::default().compression_method(CompressionMethod::Stored)).unwrap();
   w.write_all(data).unwrap();
  }
  w.finish().unwrap();
 }
 #[test]fn imports_text_and_ordered_audio_and_dedups(){
  let src=tempfile::tempdir().unwrap();let root=tempfile::tempdir().unwrap();let cache=tempfile::tempdir().unwrap();
  let path=src.path().join("Book.zip");
  zip(&path,&[("disc/10.mp3",b"ten"),("disc/2.mp3",b"two"),("disc/3.mp3",b"two"),("Book.fb2",b"<FictionBook/>"),("Read.txt",b"hello"),("cover.jpg",b"image")]);
  let rt=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=rt.handle();
  let result=import(&h,&path,cache.path(),"Book".into()).unwrap();
  assert_eq!(result.books.len(),1);assert_eq!(result.media.len(),3);assert_eq!(result.duplicates,1);assert_eq!(result.ignored,1);assert!(result.failures.is_empty());
  assert_eq!(result.media.iter().filter(|m|m.audio).map(|m|m.title.as_str()).collect::<Vec<_>>(),vec!["2","10"]);
  assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(),0);
  rt.shutdown().unwrap();let rt=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=rt.handle();
  assert_eq!(h.read_text(result.books[0].edition_id.clone()).unwrap().wait().unwrap(),"hello");
  rt.shutdown().unwrap();
 }
 #[test]fn rejects_traversal_and_duplicate_paths_before_import(){
  let src=tempfile::tempdir().unwrap();let root=tempfile::tempdir().unwrap();let cache=tempfile::tempdir().unwrap();
  let path=src.path().join("Unsafe.zip");let rt=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=rt.handle();
  for name in ["../bad.txt","/bad.txt","dir/../bad.txt","C:/bad.txt","dir\\bad.txt"]{assert!(safe_name(name,false).is_err());}
  zip(&path,&[("valid.txt",b"ok"),("../bad.txt",b"bad")]);
  assert!(import(&h,&path,cache.path(),"Unsafe".into()).is_err());
  assert!(h.list_page(None,64).unwrap().wait().unwrap().books.is_empty());
  rt.shutdown().unwrap();
 }
 #[test]fn corrupted_member_is_reported_without_discarding_success(){
  let src=tempfile::tempdir().unwrap();let root=tempfile::tempdir().unwrap();let cache=tempfile::tempdir().unwrap();
  let path=src.path().join("Book.zip");
  zip(&path,&[("a.txt",b"unique-corrupt-payload"),("b.txt",b"good")]);
  let mut raw=std::fs::read(&path).unwrap();
  let marker=b"unique-corrupt-payload";
  let offset=raw.windows(marker.len()).position(|v|v==marker).unwrap();
  raw[offset]^=1;std::fs::write(&path,raw).unwrap();
  let rt=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=rt.handle();
  let result=import(&h,&path,cache.path(),"Book".into()).unwrap();
  assert_eq!(result.books.len(),1);assert_eq!(result.failures.len(),1);
  assert_eq!(result.failures[0].filename,"a.txt");
  assert_eq!(h.read_text(result.books[0].edition_id.clone()).unwrap().wait().unwrap(),"good");
  assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(),0);
  rt.shutdown().unwrap();
 }
 #[test]fn preview_is_read_only_and_commit_uses_private_snapshot(){
  let src=tempfile::tempdir().unwrap();let root=tempfile::tempdir().unwrap();let cache=tempfile::tempdir().unwrap();
  let path=src.path().join("Book.zip");
  zip(&path,&[("one/2.mp3",b"chapter"),("one/10.mp3",b"chapter ten"),("two/1.mp3",b"another"),("Readme.txt",b"description"),("Book.fb2",b"<FictionBook/>"),("cover.jpg",b"image")]);
  let rt=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=rt.handle();
  let stage=||crate::mobile_import::stage_bounded(cache.path(),Path::new("archive.zip"),MAX_ARCHIVE,std::fs::File::open(&path).unwrap()).unwrap();
  let first=Session::open(stage(),"Book".into()).unwrap();
  let first_token=first.preview().token;
  drop(first);
  assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(),0);
  let session=Session::open(stage(),"Book".into()).unwrap();let preview=session.preview();
  assert_eq!(preview.members.len(),5);assert_eq!(preview.attachments.len(),2);
  assert!(h.list_page(None,64).unwrap().wait().unwrap().books.is_empty());
  assert!(h.local_media_page(Uuid::nil(),64).unwrap().wait().unwrap().items.is_empty());
  let audio:Vec<_>=preview.members.iter().filter(|m|m.folder=="one").map(|m|m.index).collect();
  assert_eq!(audio.len(),2);
  assert!(session.selection(&first_token,&audio).is_err());
  assert!(session.selection(&preview.token,&[]).is_err());
  assert!(session.selection(&preview.token,&[audio[0],audio[0]]).is_err());
  assert!(session.selection(&preview.token,&[9999]).is_err());
  let selected=session.selection(&preview.token,&audio).unwrap();
  // Replace source after preview. Native import still reads reviewed bytes.
  zip(&path,&[("different.txt",b"replacement")]);
  let result=session.commit(&h,cache.path(),selected,true,false).unwrap();
  assert_eq!(result.media.iter().map(|m|m.title.as_str()).collect::<Vec<_>>(),vec!["2","10"]);
  assert_eq!(result.audio_folders.len(),1);assert_eq!(result.audio_folders[0].folder,"one");assert_eq!(result.audio_folders[0].ids.len(),2);
  assert!(result.archive_retained);assert!(result.retention_error.is_none());
  let edition=Uuid::parse_str(&result.media[0].id).unwrap();
  let (source,archive_path)=h.verified_archive_source(edition,MediaFormat::Mp3).unwrap().wait().unwrap().unwrap();
  assert_eq!(source.member.name,"one/2.mp3");
  let mut file=std::fs::File::open(&archive_path).unwrap();let count=preflight(&mut file).unwrap();
  let mut zip=ZipArchive::new(file).unwrap();let inv=inspect(&mut zip,count).unwrap();
  let member=inv.members.iter().find(|m|m.index==source.member.index as usize).unwrap();
  let (_guard,extracted)=extract(&mut zip,member,cache.path()).unwrap();
  let bytes=std::fs::read(extracted).unwrap();assert_eq!(bytes,b"chapter");
  use sha2::{Digest,Sha256};
  let hash:[u8;32]=Sha256::digest(&bytes).into();assert_eq!(hash,source.member.hash);assert_eq!(bytes.len() as u64,source.member.bytes);
  drop(_guard);
  assert!(h.verified_archive_source(edition,MediaFormat::M4b).unwrap().wait().unwrap().is_none());
  assert!(result.books.is_empty());assert_eq!(result.ignored,4);assert!(result.failures.is_empty());
  assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(),0);
  rt.shutdown().unwrap();
 }
 #[test]fn restores_missing_member_without_new_edition_or_progress_loss(){
  let src=tempfile::tempdir().unwrap();let root=tempfile::tempdir().unwrap();let cache=tempfile::tempdir().unwrap();
  let path=src.path().join("Book.zip");
  zip(&path,&[("disc/01.mp3",b"chapter one"),("disc/02.mp3",b"chapter two"),("Book.txt",b"hello world"),("Book.fb2",b"<FictionBook/>"),("Book.pdf",b"%PDF-fixture")]);
  let rt=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=rt.handle();
  let staged=crate::mobile_import::stage_bounded(cache.path(),Path::new("archive.zip"),MAX_ARCHIVE,std::fs::File::open(&path).unwrap()).unwrap();
  let session=Session::open(staged,"Book".into()).unwrap();
  let preview=session.preview();
  let selected=session.selection(&preview.token,&preview.members.iter().map(|m|m.index).collect::<Vec<_>>()).unwrap();
  let result=session.commit(&h,cache.path(),selected,true,false).unwrap();
  assert!(result.archive_retained);assert!(result.failures.is_empty());
  let audio:Vec<_>=result.media.iter().filter(|m|m.audio).map(|m|Uuid::parse_str(&m.id).unwrap()).collect();
  let book=result.books.first().unwrap();
  let group=h.create_audiobook("Book".into(),audio.clone()).unwrap().wait().unwrap();
  let saved=h.save_audio_checkpoint(audio[0],1234,0).unwrap().wait().unwrap();
  let (_,p)=h.local_audio_source(audio[0]).unwrap().wait().unwrap();std::fs::remove_file(&p).unwrap();
  assert!(h.local_audio_source(audio[0]).unwrap().wait().is_err());
  let (actual,recovered)=audio_source(&h,audio[0]).unwrap();
  assert_eq!(actual,saved);assert_eq!(recovered,p);assert_eq!(std::fs::read(&p).unwrap(),b"chapter one");
  let (_,second)=h.local_audio_source(audio[1]).unwrap().wait().unwrap();std::fs::remove_file(&second).unwrap();
  let (g,a,_)=crate::audio_group::open_group(&h,group.id,None,None).unwrap();
  assert_eq!(a.id,audio[0]);let (g2,b,_)=g.next(&h,a.id).unwrap().unwrap();assert_eq!(g2.current,1);assert_eq!(b.id,audio[1]);
  let txt_saved=h.save_checkpoint(book.edition_id.clone(),5,0).unwrap().wait().unwrap();
  std::fs::remove_file(root.path().join("objects").join(&book.hash)).unwrap();
  assert_eq!(read_text(&h,&book.edition_id).unwrap(),"hello world");
  assert_eq!(h.resume(book.edition_id.clone()).unwrap().wait().unwrap(),txt_saved);
  for item in result.media.iter().filter(|m|!m.audio){
   let id=Uuid::parse_str(&item.id).unwrap();
   let source=if item.format=="pdf"{h.local_pdf_source(id).unwrap().wait().unwrap()}else{h.local_ebook_source(id).unwrap().wait().unwrap()};
   let bytes=std::fs::read(&source.1).unwrap();std::fs::remove_file(&source.1).unwrap();
   let restored=if item.format=="pdf"{pdf_source(&h,id).unwrap()}else{ebook_source(&h,id).unwrap()};
   assert_eq!(restored,source);assert_eq!(std::fs::read(&restored.1).unwrap(),bytes);
  }
  std::fs::write(&p,b"corrupt").unwrap();
  assert!(audio_source(&h,audio[0]).is_err());assert_eq!(std::fs::read(&p).unwrap(),b"corrupt");
  std::fs::remove_file(&p).unwrap();
  let (_,retained)=h.verified_archive_source(audio[0],MediaFormat::Mp3).unwrap().wait().unwrap().unwrap();
  let raw=std::fs::read(&retained).unwrap();let mut broken=raw.clone();broken[0]^=1;std::fs::write(&retained,broken).unwrap();
  assert!(audio_source(&h,audio[0]).is_err());assert!(!p.exists());
  std::fs::write(&retained,raw).unwrap();
  assert_eq!(audio_source(&h,audio[0]).unwrap().0,saved);
  assert_eq!(std::fs::read_dir(root.path().join("media/partial")).unwrap().count(),0);
  rt.shutdown().unwrap();
 }
 #[test]fn archive_only_import_defers_new_media_and_preserves_existing_copies(){
  let src=tempfile::tempdir().unwrap();let root=tempfile::tempdir().unwrap();let cache=tempfile::tempdir().unwrap();
  let path=src.path().join("Book.zip");
  zip(&path,&[("disc/01.mp3",b"chapter one"),("disc/02.mp3",b"chapter two"),("Book.fb2",b"<FictionBook/>"),("Book.txt",b"hello")]);
  let rt=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=rt.handle();
  let standalone=src.path().join("existing.mp3");std::fs::write(&standalone,b"chapter one").unwrap();
  let old=h.import_local_media(standalone).unwrap().wait().unwrap();
  let saved=h.save_audio_checkpoint(old.id,987,0).unwrap().wait().unwrap();
  let (_,original)=h.local_audio_source(old.id).unwrap().wait().unwrap();
  let staged=crate::mobile_import::stage_bounded(cache.path(),Path::new("archive.zip"),MAX_ARCHIVE,std::fs::File::open(&path).unwrap()).unwrap();
  let session=Session::open(staged,"Book".into()).unwrap();
  let preview=session.preview();
  let selected=session.selection(&preview.token,&preview.members.iter().map(|m|m.index).collect::<Vec<_>>()).unwrap();
  let result=session.commit(&h,cache.path(),selected,true,true).unwrap();
  assert!(result.archive_retained);assert!(result.retention_error.is_none());assert!(result.failures.is_empty());
  assert_eq!(result.deferred_count,2);assert_eq!(result.media.len(),3);assert_eq!(result.books.len(),1);
  assert_eq!(h.local_audio_source(old.id).unwrap().wait().unwrap().0,saved);
  assert_eq!(std::fs::read(&original).unwrap(),b"chapter one");
  let next=Uuid::parse_str(&result.media.iter().find(|m|m.title=="02").unwrap().id).unwrap();
  let fb2=Uuid::parse_str(&result.media.iter().find(|m|m.format=="fb2").unwrap().id).unwrap();
  assert!(h.local_audio_source(next).unwrap().wait().is_err());
  assert!(h.local_ebook_source(fb2).unwrap().wait().is_err());
  let book=result.books.first().unwrap();
  assert_eq!(h.read_text(book.edition_id.clone()).unwrap().wait().unwrap(),"hello");
  let group=h.create_audiobook("Book".into(),vec![old.id,next]).unwrap().wait().unwrap();
  rt.shutdown().unwrap();std::fs::remove_file(&path).unwrap();
  let rt=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=rt.handle();
  let (g,a,_)=crate::audio_group::open_group(&h,group.id,None,None).unwrap();
  assert_eq!(a,saved);let (_,b,recovered)=g.next(&h,a.id).unwrap().unwrap();
  assert_eq!(b.id,next);assert_eq!(std::fs::read(recovered).unwrap(),b"chapter two");
  assert_eq!(std::fs::read(ebook_source(&h,fb2).unwrap().1).unwrap(),b"<FictionBook/>");
  rt.shutdown().unwrap();
 }
 #[test]fn restores_from_alternate_zip_and_preserves_checkpoint(){
  use homelibrary_core::archive::ArchiveReadKind;
  let src=tempfile::tempdir().unwrap();let root=tempfile::tempdir().unwrap();let cache=tempfile::tempdir().unwrap();
  let rt=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=rt.handle();
  let mut id=None;
  for (name,member) in [("First.zip","disc/01.mp3"),("Second.zip","other/01.mp3")]{
   let path=src.path().join(name);zip(&path,&[(member,b"same audio")]);
   let staged=crate::mobile_import::stage_bounded(cache.path(),Path::new("archive.zip"),MAX_ARCHIVE,std::fs::File::open(&path).unwrap()).unwrap();
   let session=Session::open(staged,name.into()).unwrap();let preview=session.preview();
   let selection=session.selection(&preview.token,&[preview.members[0].index]).unwrap();
   let result=session.commit(&h,cache.path(),selection,true,false).unwrap();
   assert!(result.archive_retained);assert!(result.failures.is_empty());
   let found=Uuid::parse_str(&result.media[0].id).unwrap();
   if let Some(old)=id{assert_eq!(found,old);}else{id=Some(found);}
  }
  let id=id.unwrap();let saved=h.save_audio_checkpoint(id,123,0).unwrap().wait().unwrap();
  let (_,original)=h.local_audio_source(id).unwrap().wait().unwrap();
  std::fs::remove_file(&original).unwrap();
  let first=h.archive_recovery(id,ArchiveReadKind::Audio).unwrap().wait().unwrap().unwrap();
  let cursor=(first.source.object.hash,first.source.member.index);
  let second=h.archive_recovery_after(id,ArchiveReadKind::Audio,Some(cursor)).unwrap().wait().unwrap().unwrap();
  assert_ne!(first.source.object.hash,second.source.object.hash);
  assert!(h.archive_recovery_after(id,ArchiveReadKind::Audio,Some((second.source.object.hash,second.source.member.index))).unwrap().wait().unwrap().is_none());
  // Exercise native retry after a verified candidate fails parsing, by
  // damaging its bytes after the recovery ticket was issued.
  let raw=std::fs::read(&first.archive_path).unwrap();let mut broken=raw.clone();broken[0]^=1;
  std::fs::write(&first.archive_path,&broken).unwrap();
  assert!(recover_one(&h,first.clone()).is_err());
  assert!(!original.exists());
  assert_eq!(h.verified_archive_source(id,MediaFormat::Mp3).unwrap().wait().unwrap().unwrap().0,second.source);
  let (actual,p)=audio_source(&h,id).unwrap();
  assert_eq!(actual,saved);assert_eq!(p,original);assert_eq!(std::fs::read(&p).unwrap(),b"same audio");
  assert_eq!(std::fs::read(&first.archive_path).unwrap(),broken);
  // If neither source is usable, do not manufacture a canonical object.
  std::fs::remove_file(&p).unwrap();
  std::fs::remove_file(&second.archive_path).unwrap();
  assert!(audio_source(&h,id).is_err());assert!(!p.exists());
  // Recover once a healthy retained source becomes available again.
  std::fs::write(&first.archive_path,raw).unwrap();
  assert_eq!(audio_source(&h,id).unwrap().0,saved);
  rt.shutdown().unwrap();
 }
 #[test]fn retries_when_verified_zip_link_cannot_be_extracted(){
  use sha2::{Digest,Sha256};
  let src=tempfile::tempdir().unwrap();let root=tempfile::tempdir().unwrap();
  let standalone=src.path().join("01.mp3");std::fs::write(&standalone,b"audio").unwrap();
  let rt=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=rt.handle();
  let item=h.import_local_media(standalone).unwrap().wait().unwrap();
  let mut archives=Vec::new();
  for (name,member) in [("A.zip","a/01.mp3"),("B.zip","b/01.mp3")]{
   let path=src.path().join(name);zip(&path,&[(member,b"audio")]);
   let hash:[u8;32]=Sha256::digest(std::fs::read(&path).unwrap()).into();
   archives.push((hash,path,member));
  }
  archives.sort_by_key(|a|a.0);
  // Simulate a bad legacy provenance record, while the archive itself has a
  // valid digest. Extraction must fail on the first link and try the second.
  for (i,(_,path,member)) in archives.into_iter().enumerate(){
   let name=if i==0{"wrong/01.mp3"}else{member};
   let link=ArchiveMember{index:0,name:name.into(),edition:item.id,format:item.format,hash:item.hash,bytes:item.bytes};
   h.retain_archive(path,vec![link]).unwrap().wait().unwrap();
  }
  let (_,original)=h.local_audio_source(item.id).unwrap().wait().unwrap();
  std::fs::remove_file(&original).unwrap();
  let first=h.verified_archive_source(item.id,item.format).unwrap().wait().unwrap().unwrap();
  assert_eq!(first.0.member.name,"wrong/01.mp3");
  assert_eq!(audio_source(&h,item.id).unwrap().0,item);
  assert_eq!(std::fs::read(original).unwrap(),b"audio");
  rt.shutdown().unwrap();
 }
 #[test]fn rejects_forged_directory_count_and_truncation(){
  let src=tempfile::tempdir().unwrap();let path=src.path().join("Book.zip");
  zip(&path,&[("a.txt",b"a"),("b.txt",b"b")]);let mut data=std::fs::read(path).unwrap();let end=data.len()-22;
  data[end+8..end+12].copy_from_slice(&[1,0,1,0]);
  assert!(preflight(&mut std::io::Cursor::new(data)).is_err());
  assert!(preflight(&mut std::io::Cursor::new(vec![0;21])).is_err());
 }
}
