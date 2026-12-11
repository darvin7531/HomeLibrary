//! Bounded multi-selection import. Successful files remain durable if another
//! selection fails; a manifest is created only after explicit user review.
use crate::{CommandResult,MediaDto,err};
use homelibrary_core::{RuntimeHandle,media::MediaFormat};
use serde::Serialize;
use std::{cmp::Ordering,path::Path};
use uuid::Uuid;

pub(super) const AUDIO_EXTENSIONS:&[&str]=&["mp3","m4b","m4a","ogg","flac","wav"];
pub(super) const MAX_BATCH:usize=128;
pub(super) const AUDIO_MAX:u64=2*1024*1024*1024;

#[derive(Serialize)]
pub(super) struct ImportFailure{filename:String,message:String}
#[derive(Serialize)]
pub(super) struct Batch{items:Vec<MediaDto>,failures:Vec<ImportFailure>,duplicates:usize,selected:usize}
pub(super) fn check_audio_name(name:&str)->CommandResult<()>{
 let path=Path::new(name);
 if name.is_empty()||name.len()>240||name.chars().any(|c|c.is_control()||c=='\\')
  ||path.file_name().and_then(|s|s.to_str())!=Some(name){
  return Err("invalid audio filename".into());
 }
 let format=MediaFormat::from_extension(path.extension().and_then(|e|e.to_str()).ok_or("missing audio extension")?).map_err(err)?;
 if !format.is_audio(){return Err("selection is not a supported audio file".into());}
 Ok(())
}

// Natural comparison of ASCII digit runs without integer parsing or overflow.
// Leading-zero ties and case ties are deterministic, with input order as final tie.
pub(super) fn natural(a:&str,b:&str)->Ordering{
 let aa=a.as_bytes();let bb=b.as_bytes();let(mut i,mut j)=(0,0);
 while i<aa.len()&&j<bb.len(){
  if aa[i].is_ascii_digit()&&bb[j].is_ascii_digit(){
   let (si,sj)=(i,j);
   while i<aa.len()&&aa[i].is_ascii_digit(){i+=1;}
   while j<bb.len()&&bb[j].is_ascii_digit(){j+=1;}
   let x=&aa[si..i];let y=&bb[sj..j];
   let x0=x.iter().position(|c|*c!=b'0').unwrap_or(x.len());
   let y0=y.iter().position(|c|*c!=b'0').unwrap_or(y.len());
   let x=&x[x0..];let y=&y[y0..];
   let cmp=x.len().cmp(&y.len()).then_with(||x.cmp(y));
   if cmp!=Ordering::Equal{return cmp;}
  }else{
   let cmp=aa[i].to_ascii_lowercase().cmp(&bb[j].to_ascii_lowercase());
   if cmp!=Ordering::Equal{return cmp;}
   i+=1;j+=1;
  }
 }
 (aa.len()-i).cmp(&(bb.len()-j)).then_with(||a.cmp(b))
}
pub(super) fn import_batch<T>(h:&RuntimeHandle,mut selected:Vec<(String,T)>,mut import:impl FnMut(&RuntimeHandle,&str,T)->CommandResult<homelibrary_core::local_media::LocalMedia>)->CommandResult<Batch>{
 let count=selected.len();
 if !(1..=MAX_BATCH).contains(&count){return Err("select 1–128 audio files per import".into());}
 selected.sort_by(|a,b|natural(&a.0,&b.0));
 let mut batch=Batch{items:Vec::new(),failures:Vec::new(),duplicates:0,selected:count};
 let mut seen=std::collections::HashSet::<Uuid>::new();
 for (name,source) in selected{
  let result=check_audio_name(&name).and_then(|_|import(h,&name,source));
  match result{
   Ok(item) if seen.insert(item.id)=>batch.items.push(item.into()),
   Ok(_)=>batch.duplicates+=1,
   Err(message)=>batch.failures.push(ImportFailure{filename:name.chars().take(240).collect(),message:message.chars().take(512).collect()})
  }
 }
 Ok(batch)
}
#[cfg(not(target_os="android"))]
pub(super) fn import_path(h:&RuntimeHandle,_:&str,path:std::path::PathBuf)->CommandResult<homelibrary_core::local_media::LocalMedia>{
 let meta=std::fs::metadata(&path).map_err(err)?;
 if !meta.is_file()||meta.len()==0||meta.len()>AUDIO_MAX{return Err("audio must be a nonempty regular file up to 2 GiB".into());}
 h.import_local_media(path).map_err(err)?.wait().map_err(err)
}
#[cfg(all(test,not(target_os="android")))]
mod tests{
 use super::*;
 use homelibrary_core::{Runtime,RuntimeConfig};
 #[test]fn natural_order_handles_large_numbers_and_unicode(){
  let mut names=["Глава 10.mp3","Глава 2.mp3","Глава 1.mp3","Глава 99999999999999999999999.mp3","Глава 20.mp3"];
  names.sort_by(|a,b|natural(a,b));
  assert_eq!(names,["Глава 1.mp3","Глава 2.mp3","Глава 10.mp3","Глава 20.mp3","Глава 99999999999999999999999.mp3"]);
 }
 #[test]fn batch_reports_failures_duplicates_and_preserves_success(){
  let src=tempfile::tempdir().unwrap();let root=tempfile::tempdir().unwrap();
  let make=|name:&str,bytes:&[u8]|{let p=src.path().join(name);std::fs::write(&p,bytes).unwrap();(name.to_string(),p)};
  let picks=vec![make("10.mp3",b"ten"),make("2.mp3",b"two"),make("3.mp3",b"two"),make("4.pdf",b"bad"),make("5.mp3",b"")];
  let runtime=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=runtime.handle();
  let result=import_batch(&h,picks,import_path).unwrap();
  assert_eq!(result.selected,5);assert_eq!(result.duplicates,1);assert_eq!(result.failures.len(),2);
  assert_eq!(result.items.iter().map(|m|m.title.as_str()).collect::<Vec<_>>(),vec!["2","10"]);
  assert!(import_batch(&h,Vec::<(String,std::path::PathBuf)>::new(),import_path).is_err());
  let over=(0..=MAX_BATCH).map(|i|(format!("{i}.mp3"),())).collect();
  assert!(import_batch(&h,over,|_,_,_|panic!("oversized batch must not start import")).is_err());
  runtime.shutdown().unwrap();
  let runtime=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();
  assert_eq!(runtime.handle().local_media_page(Uuid::nil(),128).unwrap().wait().unwrap().items.len(),2);
  runtime.shutdown().unwrap();
 }
}
