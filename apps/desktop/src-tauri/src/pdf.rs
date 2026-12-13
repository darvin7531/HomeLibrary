//! Local PDF rasterization via Poppler (Linux) or PdfRenderer (Android); no document scripts in WebView.
use super::{Desktop,CommandResult,blocking,handle,err};
use base64::{Engine,engine::general_purpose::STANDARD};
use homelibrary_core::local_media::{PdfCheckpoint,MAX_PDF_PAGES};
use serde::Serialize;
#[cfg(target_os="android")]
use serde::Deserialize;
use std::path::{Path,PathBuf};
#[cfg(not(target_os="android"))]
use std::{fs::{self,File},process::{Command,Stdio},time::{Duration,Instant},thread};
use tauri::{AppHandle,Manager};
use uuid::Uuid;
use crate::reading_activity::{ActivityDto,SpanDto,document_sample};
use homelibrary_core::activity::DocumentSpace;
use std::collections::HashSet;
const MAX_IMAGE:u64=12*1024*1024;
#[cfg(not(target_os="android"))]
const MAX_INFO:u64=1024*1024;
pub(super) struct Session{id:Uuid,path:PathBuf,pages:u32,activity:Option<Uuid>,rendered:HashSet<u32>,source_hash:[u8;32]}
#[derive(Serialize)]
pub(super) struct PdfPage{page:u32,pages:u32,revision:u64,png:String,activity:Option<ActivityDto>,activity_error:Option<String>}
#[cfg(not(target_os="android"))]
fn run(mut command:Command,dir:&Path,watched:Option<&Path>)->CommandResult<Vec<u8>>{
 let stdout=dir.join("stdout");let stderr=dir.join("stderr");
 let mut child=command.env("LC_ALL","C").stdin(Stdio::null()).stdout(File::create(&stdout).map_err(err)?)
  .stderr(File::create(&stderr).map_err(err)?).current_dir(dir).spawn()
  .map_err(|e|format!("Poppler unavailable (install poppler-utils): {e}"))?;
 let started=Instant::now();
 let outcome=loop{
  let excessive=fs::metadata(&stdout).is_ok_and(|m|m.len()>MAX_INFO)||fs::metadata(&stderr).is_ok_and(|m|m.len()>MAX_INFO)
    ||watched.is_some_and(|p|fs::metadata(p).is_ok_and(|m|m.len()>MAX_IMAGE));
  if excessive||started.elapsed()>Duration::from_secs(30){break Err("PDF renderer output or time limit exceeded".to_string());}
  match child.try_wait(){Ok(Some(status))=>break if status.success(){Ok(())}else{Err("PDF rendering failed (invalid, encrypted, or unsupported PDF)".into())},Ok(None)=>thread::sleep(Duration::from_millis(25)),Err(e)=>break Err(e.to_string())}
 };
 if outcome.is_err(){let _=child.kill();let _=child.wait();}
 outcome?;
 if fs::metadata(&stdout).map_err(err)?.len()>MAX_INFO{return Err("PDF information limit".into());}
 fs::read(stdout).map_err(err)
}
#[cfg(not(target_os="android"))]
pub(super) fn page_count(path:&Path)->CommandResult<u32>{
 let dir=tempfile::tempdir().map_err(err)?;
 let mut cmd=Command::new("/usr/bin/pdfinfo");cmd.arg(path);
 let out=run(cmd,dir.path(),None)?;
 let info=String::from_utf8_lossy(&out);
 let pages=info.lines().find_map(|line|line.strip_prefix("Pages:")).and_then(|n|n.trim().parse::<u32>().ok())
  .filter(|n|(1..=MAX_PDF_PAGES).contains(n)).ok_or("invalid or excessive PDF page count")?;
 Ok(pages)
}
#[cfg(not(target_os="android"))]
fn render(path:&Path,page:u32)->CommandResult<String>{
 let dir=tempfile::tempdir().map_err(err)?;let prefix=dir.path().join("page");let png=prefix.with_extension("png");
 let mut cmd=Command::new("/usr/bin/pdftoppm");
 cmd.args(["-png","-singlefile","-scale-to","1600","-f"]).arg(page.to_string()).arg("-l").arg(page.to_string()).arg(path).arg(&prefix);
 run(cmd,dir.path(),Some(&png))?;
 let meta=fs::metadata(&png).map_err(err)?;
 if !meta.is_file()||meta.len()>MAX_IMAGE{return Err("PDF page image limit".into());}
 let data=fs::read(png).map_err(err)?;
 if !data.starts_with(b"\x89PNG\r\n\x1a\n"){return Err("invalid rendered PNG".into());}
 Ok(STANDARD.encode(data))
}
#[cfg(target_os="android")]
struct AndroidPdf(tauri::plugin::PluginHandle<tauri::Wry>);
#[cfg(target_os="android")]
pub(super) fn init()->tauri::plugin::TauriPlugin<tauri::Wry>{
 tauri::plugin::Builder::new("native-pdf").setup(|app,api|{
  let handle=api.register_android_plugin("ru.vernoda.homelibrary.nativepdf","PdfPlugin")?;
  app.manage(AndroidPdf(handle));Ok(())
 }).build()
}
#[cfg(target_os="android")]
#[derive(Serialize)]
struct Request<'a>{path:&'a str,page:u32}
#[cfg(target_os="android")]
#[derive(Deserialize)]
struct Pages{pages:u32}
#[cfg(target_os="android")]
#[derive(Deserialize)]
struct Image{png:String}
#[cfg(target_os="android")]
fn native_request(path:&Path,page:u32)->CommandResult<Request<'_>>{
 Ok(Request{path:path.to_str().ok_or("PDF path is not UTF-8")?,page})
}
pub(super) fn platform_page_count(app:&AppHandle,path:&Path)->CommandResult<u32>{
 #[cfg(not(target_os="android"))]
 {let _=app;page_count(path)}
 #[cfg(target_os="android")]
 {
  let r:Pages=app.state::<AndroidPdf>().0.run_mobile_plugin("pageCount",native_request(path,0)?).map_err(err)?;
  if !(1..=MAX_PDF_PAGES).contains(&r.pages){return Err("invalid or excessive PDF page count".into());}
  Ok(r.pages)
 }
}
#[cfg(any(target_os="android",test))]
fn validate_native_png(png:&str)->CommandResult<()>{
 if png.len()>((MAX_IMAGE as usize+2)/3)*4{return Err("PDF page image limit".into());}
 let data=STANDARD.decode(png).map_err(err)?;
 if data.len()>MAX_IMAGE as usize||!data.starts_with(b"\x89PNG\r\n\x1a\n"){return Err("invalid rendered PNG".into());}
 Ok(())
}
fn platform_render(app:&AppHandle,path:&Path,page:u32)->CommandResult<String>{
 #[cfg(not(target_os="android"))]
 {let _=app;render(path,page)}
 #[cfg(target_os="android")]
 {
  let r:Image=app.state::<AndroidPdf>().0.run_mobile_plugin("renderPage",native_request(path,page)?).map_err(err)?;
  validate_native_png(&r.png)?;Ok(r.png)
 }
}
fn response(p:PdfCheckpoint,png:String)->PdfPage{PdfPage{page:p.page,pages:p.pages,revision:p.revision,png,activity:None,activity_error:None}}
#[tauri::command]
pub(super) async fn open_pdf(app:AppHandle,id:String)->CommandResult<PdfPage>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let state=app.state::<Desktop>();let mut slot=state.pdf.lock().map_err(|_|"PDF session unavailable")?;
  let (m,path)=crate::archive_import::pdf_source(&h,id)?;
  let pages=platform_page_count(&app,&path)?;
  let p=h.pdf_checkpoint(id,pages).map_err(err)?.wait().map_err(err)?;
  let image=platform_render(&app,&path,p.page)?;
  let started=h.start_document_activity(id,m.hash,DocumentSpace::Pdf{pages},(p.page-1) as u64,p.revision).map_err(err).and_then(|t|t.wait().map_err(err));
  let (activity,activity_error)=match started{Ok(a)=>(Some(a.session),None),Err(e)=>(None,Some(e))};
  let token=activity.as_ref().map(|s|s.id);
  let mut answer=response(p,image);
  answer.activity=activity.map(Into::into);answer.activity_error=activity_error;
  *slot=Some(Session{id,path,pages,activity:token,rendered:HashSet::from([answer.page]),source_hash:m.hash});Ok(answer)
 }).await
}
#[tauri::command]
pub(super) async fn pdf_page(app:AppHandle,id:String,page:u32,expected_revision:u64)->CommandResult<PdfPage>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let state=app.state::<Desktop>();let mut slot=state.pdf.lock().map_err(|_|"PDF session unavailable")?;
  let s=slot.as_mut().filter(|s|s.id==id).ok_or("PDF session changed")?;
  if !(1..=s.pages).contains(&page){return Err("page outside document".into());}
  let image=platform_render(&app,&s.path,page)?;
  let p=h.save_pdf_checkpoint(id,PdfCheckpoint{page,pages:s.pages,revision:expected_revision}).map_err(err)?.wait().map_err(err)?;
  #[cfg(not(target_os="android"))]
 if p.revision!=expected_revision{
   use homelibrary_core::{ProgressIntent,media_bookmark::{MediaPosition,MediaCoordinate}};
   state.progress.enqueue(id,ProgressIntent::Media(MediaPosition{coordinate:MediaCoordinate::Pdf{page:p.page,pages:p.pages},revision:p.revision}));
  }
  s.rendered.insert(page);
  Ok(response(p,image))
 }).await
}
#[tauri::command]
pub(super) async fn close_pdf(app:AppHandle,id:String)->CommandResult<()>{
 blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let state=app.state::<Desktop>();let mut slot=state.pdf.lock().map_err(|_|"PDF session unavailable")?;
  if slot.as_ref().is_some_and(|s|s.id==id){slot.take();}Ok(())
 }).await
}

#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn rejects_invalid_native_png(){
  assert!(validate_native_png("not base64!").is_err());
  assert!(validate_native_png(&STANDARD.encode(b"not png")).is_err());
  assert!(validate_native_png(&STANDARD.encode(b"\x89PNG\r\n\x1a\nfixture")).is_ok());
 }
 #[cfg(not(target_os="android"))]
 #[test]fn renders_generated_two_page_pdf(){
  let dir=tempfile::tempdir().unwrap();let path=dir.path().join("book.pdf");
  let objects=["<< /Type /Catalog /Pages 2 0 R >>","<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>","<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> >>","<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> >>"];
  let mut pdf=b"%PDF-1.4\n".to_vec();let mut offsets=Vec::new();
  for (i,obj) in objects.iter().enumerate(){offsets.push(pdf.len());pdf.extend(format!("{} 0 obj\n{}\nendobj\n",i+1,obj).as_bytes());}
  let xref=pdf.len();pdf.extend(b"xref\n0 5\n0000000000 65535 f \n");
  for offset in offsets{pdf.extend(format!("{offset:010} 00000 n \n").as_bytes());}
  pdf.extend(format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());fs::write(&path,pdf).unwrap();
  assert_eq!(page_count(&path).unwrap(),2);
  assert!(STANDARD.decode(render(&path,2).unwrap()).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
  // The same verified source and checkpoint APIs are used by both platforms.
  use homelibrary_core::{Runtime,RuntimeConfig};
  let root=tempfile::tempdir().unwrap();
  let runtime=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=runtime.handle();
  let item=h.import_local_media(path.clone()).unwrap().wait().unwrap();
  let (_,stored)=h.local_pdf_source(item.id).unwrap().wait().unwrap();
  assert_eq!(fs::read(&stored).unwrap(),fs::read(&path).unwrap());
  let initial=h.pdf_checkpoint(item.id,2).unwrap().wait().unwrap();
  let saved=h.save_pdf_checkpoint(item.id,PdfCheckpoint{page:2,pages:2,revision:initial.revision}).unwrap().wait().unwrap();
  assert_eq!(saved.page,2);
  runtime.shutdown().unwrap();
  let runtime=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();
  let h=runtime.handle();
  let reopened=h.pdf_checkpoint(item.id,2).unwrap().wait().unwrap();
  assert_eq!(reopened.page,2);assert_eq!(reopened.revision,saved.revision);
  runtime.shutdown().unwrap();
 }
}

#[tauri::command]
pub(super) async fn record_pdf_activity(app:AppHandle,id:String,expected_revision:u64,active_ms:u64,spans:Vec<SpanDto>)->CommandResult<ActivityDto>{
 let h=handle(&app);blocking(move||{
  let token=Uuid::parse_str(&id).map_err(err)?;
  let state=app.state::<Desktop>();let slot=state.pdf.lock().map_err(|_|"PDF session unavailable")?;
  let s=slot.as_ref().filter(|s|s.activity==Some(token)).ok_or("PDF observation retired")?;
  validate_observed_pages(s.pages,&s.rendered,&spans)?;
  let sample=document_sample(expected_revision,active_ms,spans)?;
  Ok(h.record_document_activity(token,sample).map_err(err)?.wait().map_err(err)?.session.into())
 }).await
}

fn validate_observed_pages(pages:u32,rendered:&HashSet<u32>,spans:&[SpanDto])->CommandResult<()>{
 if spans.len()>64{return Err("too many PDF observation spans".into());}
 for span in spans{
  if span.start>=span.end||span.end>pages as u64||!(span.start..span.end).all(|p|rendered.contains(&((p+1) as u32))){return Err("PDF page not rendered in this session".into());}
 }Ok(())
}
#[cfg(test)]
mod activity_tests{
 use super::*;
 #[test]fn rejects_unrendered_or_outside_pages(){
  let rendered=HashSet::from([1,3]);
  assert!(validate_observed_pages(4,&rendered,&[SpanDto{start:0,end:1},SpanDto{start:2,end:3}]).is_ok());
  assert!(validate_observed_pages(4,&rendered,&[SpanDto{start:0,end:3}]).is_err());
  assert!(validate_observed_pages(4,&rendered,&[SpanDto{start:4,end:5}]).is_err());
 }
}

#[tauri::command]
pub(super) async fn restart_pdf_activity(app:AppHandle,id:String,expected_revision:u64)->CommandResult<ActivityDto>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let state=app.state::<Desktop>();let mut slot=state.pdf.lock().map_err(|_|"PDF session unavailable")?;
  let s=slot.as_mut().filter(|s|s.id==id).ok_or("PDF session changed")?;
  if !s.rendered.contains(&1){return Err("first PDF page not rendered".into());}
  let a=h.start_document_pass(id,s.source_hash,DocumentSpace::Pdf{pages:s.pages},0,expected_revision,true).map_err(err)?.wait().map_err(err)?;
  s.activity=Some(a.session.id);s.rendered=HashSet::from([1]);Ok(a.session.into())
 }).await
}
