//! Native Android document-picker bridge. The frontend receives only catalog DTOs.
use std::{io::{self,Read},path::{Path,PathBuf}};
use crate::{CommandResult,err};
#[cfg(any(target_os="android",test))]
use std::path::Component;
#[cfg(any(target_os="android",test))]
const TXT_MAX:u64=16*1024*1024;
#[cfg(any(target_os="android",test))]
const EBOOK_MAX:u64=64*1024*1024;
#[cfg(any(target_os="android",test))]
const PDF_MAX:u64=256*1024*1024;
#[cfg(any(target_os="android",test))]
use crate::audio_import::AUDIO_MAX;
pub(super) struct Staged{_directory:tempfile::TempDir,pub path:PathBuf}
#[cfg(any(target_os="android",test))]
fn checked_name(name:&str,txt:bool)->CommandResult<(&Path,u64)>{
 let path=Path::new(name);
 if name.is_empty()||name.len()>240||name.chars().any(|c|c.is_control()||c=='\\'){
  return Err("Invalid document filename".into());
 }
 let mut components=path.components();
 if !matches!(components.next(),Some(Component::Normal(_)))||components.next().is_some()||path.file_name().and_then(|n|n.to_str())!=Some(name){
  return Err("Invalid document filename".into());
 }
 let ext=path.extension().and_then(|e|e.to_str()).unwrap_or_default().to_ascii_lowercase();
 let limit=match (txt,ext.as_str()){
  (true,"txt")=>TXT_MAX,(false,"epub"|"fb2")=>EBOOK_MAX,(false,"pdf")=>PDF_MAX,(false,"mp3"|"m4b"|"m4a"|"ogg"|"flac"|"wav")=>AUDIO_MAX,
  _=>return Err("Unsupported Android book or audio format".into()),
 };
 Ok((path,limit))
}
#[cfg(any(target_os="android",test))]
fn stage_reader(parent:&Path,name:&str,txt:bool,reader:impl Read)->CommandResult<Staged>{
 let (name,limit)=checked_name(name,txt)?;
 stage_bounded(parent,name,limit,reader)
}
pub(super) fn stage_bounded(parent:&Path,name:&Path,limit:u64,reader:impl Read)->CommandResult<Staged>{
 std::fs::create_dir_all(parent).map_err(err)?;
 let dir=tempfile::Builder::new().prefix("hl-picker-").tempdir_in(parent).map_err(err)?;
 let path=dir.path().join(name);
 let mut out=std::fs::OpenOptions::new().create_new(true).write(true).open(&path).map_err(err)?;
 let bytes=io::copy(&mut reader.take(limit+1),&mut out).map_err(err)?;
 if bytes==0||bytes>limit{return Err("Document empty or exceeds import limit".into());}
 out.sync_all().map_err(err)?;drop(out);
 Ok(Staged{_directory:dir,path})
}
#[cfg(target_os="android")]
pub(super) fn display_name(app:&tauri::AppHandle,picked:&tauri_plugin_fs::FilePath)->CommandResult<String>{
 use tauri::Manager;
 use tauri_plugin_fs::FilePath;
 // Resolve provider display name, never infer a filename from a URI segment.
 let uri=match picked{FilePath::Url(url) if url.scheme()=="content"=>url.as_str(),_=>return Err("Expected Android document content URI".into())};
 app.path().file_name(uri).ok_or("Document provider did not return a filename".into())
}
#[cfg(target_os="android")]
pub(super) fn stage_picked(app:&tauri::AppHandle,picked:tauri_plugin_fs::FilePath,name:&str,txt:bool)->CommandResult<Staged>{
 use tauri::Manager;
 use tauri_plugin_fs::{FsExt,OpenOptions};
 checked_name(name,txt)?;
 let file=app.fs().open(picked,OpenOptions::new()).map_err(err)?;
 let parent=app.path().app_cache_dir().map_err(err)?.join("imports");
 stage_reader(&parent,name,txt,file)
}
#[cfg(target_os="android")]
pub(super) fn stage_archive(app:&tauri::AppHandle,picked:tauri_plugin_fs::FilePath)->CommandResult<(Staged,String)>{
 use tauri::Manager;
 use tauri_plugin_fs::{FsExt,OpenOptions};
 let name=display_name(app,&picked)?;
 let path=Path::new(&name);
 if name.is_empty()||name.len()>240||name.chars().any(|c|c.is_control()||c=='\\'||c==':')
  ||path.file_name().and_then(|n|n.to_str())!=Some(name.as_str())
  ||!path.extension().and_then(|e|e.to_str()).is_some_and(|e|e.eq_ignore_ascii_case("zip")){
  return Err("Invalid ZIP document filename".into());
 }
 let title=path.file_stem().and_then(|n|n.to_str()).ok_or("Missing archive title")?.to_owned();
 let file=app.fs().open(picked,OpenOptions::new()).map_err(err)?;
 let parent=app.path().app_cache_dir().map_err(err)?.join("imports");
 Ok((stage_bounded(&parent,path,crate::archive_import::MAX_ARCHIVE,file)?,title))
}
#[cfg(target_os="android")]
pub(super) fn pick(app:&tauri::AppHandle,txt:bool)->CommandResult<Option<Staged>>{
 use tauri_plugin_dialog::DialogExt;
 let extensions: &[&str]=if txt{&["txt"]}else{&["epub","fb2","pdf","mp3","m4b","m4a","ogg","flac","wav"]};
 let picked=app.dialog().file().add_filter("Books",extensions).blocking_pick_file();
 let Some(picked)=picked else{return Ok(None);};
 let name=display_name(app,&picked)?;
 stage_picked(app,picked,&name,txt).map(Some)
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn stages_exact_bytes_and_rejects_bad_names_and_limits(){
  let root=tempfile::tempdir().unwrap();
  let staged=stage_reader(root.path(),"Книга.TXT",true,&b"abc"[..]).unwrap();
  assert_eq!(std::fs::read(&staged.path).unwrap(),b"abc");let path=staged.path.clone();
  drop(staged);assert!(!path.exists());
  for name in ["../bad.txt","/bad.txt","a/b.txt","a\\b.txt","bad.pdf","bad\n.txt"]{assert!(stage_reader(root.path(),name,true,&b"a"[..]).is_err());}
  assert!(stage_reader(root.path(),"empty.txt",true,io::empty()).is_err());
  assert!(stage_reader(root.path(),"large.txt",true,io::repeat(0).take(TXT_MAX+1)).is_err());
  assert_eq!(std::fs::read_dir(root.path()).unwrap().count(),0);
  assert!(stage_reader(root.path(),"book.epub",false,&b"fixture"[..]).is_ok());
  assert_eq!(checked_name("Book.PDF",false).unwrap().1,PDF_MAX);
  assert!(stage_reader(root.path(),"book.pdf",false,&b"%PDF-1.4"[..]).is_ok());
  assert!(checked_name("book.pdf",true).is_err());
  assert_eq!(checked_name("book.mp3",false).unwrap().1,AUDIO_MAX);
  assert!(checked_name("book.mp3",true).is_err());
  assert!(checked_name("book.exe",false).is_err());
  assert!(stage_reader(root.path(),"book.m4b",false,&b"audio fixture"[..]).is_ok());
 }

 #[test]fn staged_document_import_survives_temporary_file_removal_and_runtime_reopen(){
  use homelibrary_core::{Runtime,RuntimeConfig};
  let staging=tempfile::tempdir().unwrap();let root=tempfile::tempdir().unwrap();
  let staged=stage_reader(staging.path(),"Книга.txt",true,"abc🙂def".as_bytes()).unwrap();
  let runtime=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=runtime.handle();
  let book=h.import_txt(staged.path.clone()).unwrap().wait().unwrap();drop(staged);
  assert_eq!(h.read_text(book.edition_id.clone()).unwrap().wait().unwrap(),"abc🙂def");
  let saved=h.save_checkpoint(book.edition_id.clone(),7,0).unwrap().wait().unwrap();
  runtime.shutdown().unwrap();
  let runtime=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=runtime.handle();
  assert_eq!(h.resume(book.edition_id.clone()).unwrap().wait().unwrap(),saved);
  assert_eq!(h.read_text(book.edition_id).unwrap().wait().unwrap(),"abc🙂def");
  runtime.shutdown().unwrap();
 }
}
