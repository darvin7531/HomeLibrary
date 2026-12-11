//! Native-only backup file picker and restart-based restore activation.
//! Existing roots are never replaced, removed or merged by restore.
use crate::{blocking,err,CommandResult,Desktop,handle};
use homelibrary_core::{Library,BackupReport,DiskPolicy,backup_bundle};
use serde::Serialize;
use std::{fs::{self,File,OpenOptions},io::{Read,Write},path::{Path,PathBuf}};
use tauri::{AppHandle,Manager};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;
const POINTER:&str="active-library";
const MAX_POINTER:usize=80;

#[derive(Serialize)]
pub(super) struct Report{txt_books:usize,files:usize,bytes:u64,unfinished_imports:usize,quarantined_drafts:usize,quarantined_producers:usize}
impl From<BackupReport> for Report{
 fn from(r:BackupReport)->Self{Self{txt_books:r.books,files:r.files,bytes:r.bytes,unfinished_imports:r.unfinished_imports,quarantined_drafts:r.quarantined_drafts,quarantined_producers:r.quarantined_producers}}
}
#[derive(Serialize)]
pub(super) struct RestoreReport{report:Report,library:String}
fn valid_root_name(name:&str)->bool{
 name=="library"||name.strip_prefix("library-restored-").and_then(|s|Uuid::parse_str(s).ok()).is_some_and(|id|format!("library-restored-{id}")==name)
}
pub(super) fn active_root(base:&Path)->CommandResult<PathBuf>{
 fs::create_dir_all(base).map_err(err)?;
 let pointer=base.join(POINTER);
 match fs::symlink_metadata(&pointer){
  Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(base.join("library")),
  Err(e)=>Err(err(e)),
  Ok(meta)=>{
   if !meta.is_file()||meta.len()>MAX_POINTER as u64{return Err("Invalid active library marker".into());}
   let mut name=String::new();File::open(&pointer).map_err(err)?.take(MAX_POINTER as u64+1).read_to_string(&mut name).map_err(err)?;
   if !valid_root_name(&name){return Err("Invalid active library name".into());}
   completed_root(base,&name)
  }
 }
}
fn completed_root(base:&Path,name:&str)->CommandResult<PathBuf>{
 if !valid_root_name(name){return Err("Invalid library name".into());}
 let root=base.join(name);
 if !fs::symlink_metadata(&root).map_err(err)?.is_dir()||
    !fs::symlink_metadata(root.join(".initialized")).map_err(err)?.is_file()||
    root.join(".restore-incomplete").try_exists().map_err(err)?{
  return Err("Library is incomplete".into());
 }
 Ok(root)
}
#[cfg(not(target_os="android"))]
pub(super) fn credential_root(app:&AppHandle)->CommandResult<PathBuf>{
 let root=app.state::<Desktop>().root.clone();
 if root.file_name().and_then(|n|n.to_str())==Some("library"){return app.path().app_data_dir().map_err(err);}
 Ok(root)
}
#[derive(Serialize)]
pub(super) struct Libraries{current:String,next:String,available:Vec<String>}
#[tauri::command]
pub(super) async fn backup_libraries(app:AppHandle)->CommandResult<Libraries>{
 blocking(move||{
  let state=app.state::<Desktop>();let _guard=state.backup.lock().map_err(|_|"Backup operation unavailable")?;
  let base=app.path().app_data_dir().map_err(err)?;
  let current=state.root.file_name().and_then(|n|n.to_str()).ok_or("Invalid running library name")?.to_owned();
  let next=active_root(&base)?.file_name().and_then(|n|n.to_str()).ok_or("Invalid selected library name")?.to_owned();
  let mut available=Vec::new();
  for entry in fs::read_dir(&base).map_err(err)?{
   let entry=entry.map_err(err)?;
   let Ok(name)=entry.file_name().into_string()else{continue;};
   if valid_root_name(&name)&&completed_root(&base,&name).is_ok(){available.push(name);}
   if available.len()>128{return Err("Too many restored libraries; preserve existing roots and contact support".into());}
  }
  available.sort_unstable();Ok(Libraries{current,next,available})
 }).await
}
#[tauri::command]
pub(super) async fn backup_select_library(app:AppHandle,name:String)->CommandResult<()>{
 blocking(move||{
  let state=app.state::<Desktop>();let _guard=state.backup.lock().map_err(|_|"Backup operation unavailable")?;
  let base=app.path().app_data_dir().map_err(err)?;
  completed_root(&base,&name)?;
  activate(&base,&name)
 }).await
}
fn activate(base:&Path,name:&str)->CommandResult<()>{
 if !valid_root_name(name){return Err("Invalid library name".into());}
 let mut tmp=tempfile::NamedTempFile::new_in(base).map_err(err)?;
 tmp.write_all(name.as_bytes()).map_err(err)?;tmp.as_file().sync_all().map_err(err)?;
 tmp.persist(base.join(POINTER)).map_err(err)?;
 File::open(base).map_err(err)?.sync_all().map_err(err)?;
 Ok(())
}
fn restore_stream(base:&Path,cache:&Path,reader:&mut impl Read)->CommandResult<RestoreReport>{
 let (snapshot,report)=backup_bundle::read_snapshot(reader,cache,DiskPolicy::default()).map_err(err)?;
 let name=format!("library-restored-{}",Uuid::new_v4());let target=base.join(&name);
 let actual=Library::restore_backup(snapshot.path(),&target).map_err(err)?;
 if actual!=report{return Err("Restored snapshot report changed".into());}
 // Confirm new root opens, and release its owner before publishing pointer.
 drop(Library::open(&target).map_err(err)?);
 activate(base,&name)?;
 Ok(RestoreReport{report:actual.into(),library:name})
}
#[tauri::command]
pub(super) async fn backup_export(app:AppHandle)->CommandResult<Option<Report>>{
 let h=handle(&app);blocking(move||{
  let state=app.state::<Desktop>();let _guard=state.backup.lock().map_err(|_|"Backup operation unavailable")?;
  let cache=app.path().app_cache_dir().map_err(err)?.join("backup");fs::create_dir_all(&cache).map_err(err)?;
  let tmp=tempfile::Builder::new().prefix("export-").tempdir_in(&cache).map_err(err)?;
  let snapshot=tmp.path().join("snapshot");
  let report=h.backup(&snapshot).map_err(err)?.wait().map_err(err)?;
  let Some(picked)=app.dialog().file().set_file_name("HomeLibrary.hlbackup").add_filter("HomeLibrary", &["hlbackup"]).blocking_save_file()else{return Ok(None);};
  #[cfg(not(target_os="android"))]
  {
   let path=picked.into_path().map_err(err)?;
   // Never overwrite an existing backup or arbitrary file.
   let mut out=OpenOptions::new().write(true).create_new(true).open(&path).map_err(err)?;
   let result=backup_bundle::write_snapshot(&snapshot,&mut out,DiskPolicy::default()).map_err(err).and_then(|r|{out.sync_all().map_err(err)?;Ok(r)});
   drop(out);
   if result.is_err(){let _=fs::remove_file(&path);}
   if result?!=report{return Err("Export report changed".into());}
  }
  #[cfg(target_os="android")]
  {
   use tauri_plugin_fs::{FsExt,OpenOptions as SafOptions,FilePath};
   if !matches!(&picked,FilePath::Url(u) if u.scheme()=="content"){return Err("Expected Android document URI".into());}
   let mut options=SafOptions::new();options.write(true).truncate(true);
   let mut out=app.fs().open(picked,options).map_err(err)?;
   if backup_bundle::write_snapshot(&snapshot,&mut out,DiskPolicy::default()).map_err(err)?!=report{return Err("Export report changed".into());}
   out.flush().map_err(err)?;out.sync_all().map_err(err)?;
  }
  Ok(Some(report.into()))
 }).await
}
#[tauri::command]
pub(super) async fn backup_restore(app:AppHandle)->CommandResult<Option<RestoreReport>>{
 blocking(move||{
  let state=app.state::<Desktop>();let _guard=state.backup.lock().map_err(|_|"Backup operation unavailable")?;
  let Some(picked)=app.dialog().file().add_filter("HomeLibrary",&["hlbackup"]).blocking_pick_file()else{return Ok(None);};
  let base=app.path().app_data_dir().map_err(err)?;
  let cache=app.path().app_cache_dir().map_err(err)?.join("backup");fs::create_dir_all(&cache).map_err(err)?;
  #[cfg(not(target_os="android"))]
  let mut reader={let p=picked.into_path().map_err(err)?;if !fs::symlink_metadata(&p).map_err(err)?.is_file(){return Err("Expected regular backup file".into());}File::open(p).map_err(err)?};
  #[cfg(target_os="android")]
  let mut reader={use tauri_plugin_fs::{FsExt,OpenOptions as SafOptions,FilePath};if !matches!(&picked,FilePath::Url(u) if u.scheme()=="content"){return Err("Expected Android document URI".into());}app.fs().open(picked,SafOptions::new()).map_err(err)?};
  restore_stream(&base,&cache,&mut reader).map(Some)
 }).await
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn restore_selects_new_root_only_after_success_and_preserves_old(){
  let base=tempfile::tempdir().unwrap();let cache=tempfile::tempdir().unwrap();
  let old=active_root(base.path()).unwrap();let mut lib=Library::open(&old).unwrap();
  let source=cache.path().join("Book.txt");fs::write(&source,b"old").unwrap();
  let book=lib.import_txt(&source).unwrap();let snap=cache.path().join("snapshot");lib.backup(&snap).unwrap();
  let mut bytes=Vec::new();backup_bundle::write_snapshot(&snap,&mut bytes,DiskPolicy::default()).unwrap();
  assert!(restore_stream(base.path(),cache.path(),&mut &bytes[..bytes.len()-1]).is_err());
  assert_eq!(active_root(base.path()).unwrap(),old);
  let r=restore_stream(base.path(),cache.path(),&mut bytes.as_slice()).unwrap();
  let next=active_root(base.path()).unwrap();assert_eq!(next,base.path().join(r.library));assert_ne!(next,old);
  assert_eq!(lib.read_text(&book.edition_id).unwrap(),"old");
  let copy=Library::open(next).unwrap();assert_eq!(copy.read_text(&book.edition_id).unwrap(),"old");
  fs::write(base.path().join(POINTER),"../escape").unwrap();assert!(active_root(base.path()).is_err());
  assert!(old.join("library.db").exists());
 }
}
