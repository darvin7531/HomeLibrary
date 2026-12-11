//! Local PDF rasterization via fixed Poppler executables; no document scripts in WebView.
use super::{Desktop,CommandResult,blocking,handle,err};
use base64::{Engine,engine::general_purpose::STANDARD};
use homelibrary_core::local_media::{PdfCheckpoint,MAX_PDF_PAGES};
use serde::Serialize;
use std::{fs::{self,File},path::{Path,PathBuf},process::{Command,Stdio},time::{Duration,Instant},thread};
use tauri::{AppHandle,Manager};
use uuid::Uuid;
const MAX_IMAGE:u64=12*1024*1024;
const MAX_INFO:u64=1024*1024;
pub(super) struct Session{id:Uuid,path:PathBuf,pages:u32}
#[derive(Serialize)]
pub(super) struct PdfPage{page:u32,pages:u32,revision:u64,png:String}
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
pub(super) fn page_count(path:&Path)->CommandResult<u32>{
 let dir=tempfile::tempdir().map_err(err)?;
 let mut cmd=Command::new("/usr/bin/pdfinfo");cmd.arg(path);
 let out=run(cmd,dir.path(),None)?;
 let info=String::from_utf8_lossy(&out);
 let pages=info.lines().find_map(|line|line.strip_prefix("Pages:")).and_then(|n|n.trim().parse::<u32>().ok())
  .filter(|n|(1..=MAX_PDF_PAGES).contains(n)).ok_or("invalid or excessive PDF page count")?;
 Ok(pages)
}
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
fn response(p:PdfCheckpoint,png:String)->PdfPage{PdfPage{page:p.page,pages:p.pages,revision:p.revision,png}}
#[tauri::command]
pub(super) async fn open_pdf(app:AppHandle,id:String)->CommandResult<PdfPage>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let state=app.state::<Desktop>();let mut slot=state.pdf.lock().map_err(|_|"PDF session unavailable")?;
  let (_,path)=h.local_pdf_source(id).map_err(err)?.wait().map_err(err)?;
  let pages=page_count(&path)?;
  let p=h.pdf_checkpoint(id,pages).map_err(err)?.wait().map_err(err)?;
  let image=render(&path,p.page)?;*slot=Some(Session{id,path,pages});Ok(response(p,image))
 }).await
}
#[tauri::command]
pub(super) async fn pdf_page(app:AppHandle,id:String,page:u32,expected_revision:u64)->CommandResult<PdfPage>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  let state=app.state::<Desktop>();let slot=state.pdf.lock().map_err(|_|"PDF session unavailable")?;
  let s=slot.as_ref().filter(|s|s.id==id).ok_or("PDF session changed")?;
  if !(1..=s.pages).contains(&page){return Err("page outside document".into());}
  let image=render(&s.path,page)?;
  let p=h.save_pdf_checkpoint(id,PdfCheckpoint{page,pages:s.pages,revision:expected_revision}).map_err(err)?.wait().map_err(err)?;
  if p.revision!=expected_revision{
   use homelibrary_core::{ProgressIntent,media_bookmark::{MediaPosition,MediaCoordinate}};
   state.progress.enqueue(id,ProgressIntent::Media(MediaPosition{coordinate:MediaCoordinate::Pdf{page:p.page,pages:p.pages},revision:p.revision}));
  }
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
 }
}
