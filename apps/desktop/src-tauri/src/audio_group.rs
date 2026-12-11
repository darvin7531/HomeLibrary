//! Native audiobook cursor shared by both playback backends.
//! No path is accepted from UI; resolve each chapter through verified core CAS.
use crate::{CommandResult,err};
use homelibrary_core::{RuntimeHandle,local_media::{Audiobook,LocalMedia}};
use serde::Serialize;
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Clone,Debug,Serialize,PartialEq,Eq)]
pub(super) struct GroupCursor{
 pub id:String,pub current:u32,pub revision:u64,pub count:u32
}
impl GroupCursor{
 pub fn from_book(b:&Audiobook)->Self{Self{id:b.id.to_string(),current:b.current,revision:b.revision,count:b.chapters.len() as u32}}
 pub fn book_id(&self)->CommandResult<Uuid>{Uuid::parse_str(&self.id).map_err(err)}
 pub fn has_next(&self)->bool{self.current+1<self.count}
 fn checked_book(&self,h:&RuntimeHandle,item:Uuid)->CommandResult<Audiobook>{
  let b=h.audiobook(self.book_id()?).map_err(err)?.wait().map_err(err)?;
  if Self::from_book(&b)!=*self||b.chapters.get(self.current as usize).map(|m|m.id)!=Some(item){
   return Err("audiobook selection changed; reopen the audiobook".into());
  }
  Ok(b)
 }
 // Verify the exact next CAS object before committing the intended chapter.
 pub fn next(&self,h:&RuntimeHandle,item:Uuid)->CommandResult<Option<(GroupCursor,LocalMedia,PathBuf)>>{
  let b=self.checked_book(h,item)?;
  if !self.has_next(){return Ok(None);}
  let next=self.current+1;
  let (media,path)=h.local_audio_source(b.chapters[next as usize].id).map_err(err)?.wait().map_err(err)?;
  let selected=h.select_audiobook_chapter(b.id,next,self.revision).map_err(err)?.wait().map_err(err)?;
  Ok(Some((Self::from_book(&selected),media,path)))
 }
}
pub(super) fn open_group(h:&RuntimeHandle,id:Uuid,target:Option<u32>,expected:Option<u64>)->CommandResult<(GroupCursor,LocalMedia,PathBuf)>{
 let b=h.audiobook(id).map_err(err)?.wait().map_err(err)?;
 let selected=match target{
  Some(n)=>{
   let revision=expected.ok_or("missing audiobook revision")?;
   if b.revision!=revision{return Err("audiobook selection changed; reopen the audiobook".into());}
   if n as usize>=b.chapters.len(){return Err("chapter outside audiobook".into());}
   n
  }
  None=>b.current
 };
 let (item,path)=h.local_audio_source(b.chapters[selected as usize].id).map_err(err)?.wait().map_err(err)?;
 let b=if selected!=b.current{h.select_audiobook_chapter(id,selected,b.revision).map_err(err)?.wait().map_err(err)?}else{b};
 Ok((GroupCursor::from_book(&b),item,path))
}
#[cfg(test)]
mod tests{
 use super::*;
 use homelibrary_core::{Runtime,RuntimeConfig};
 #[test]
 fn next_verifies_source_and_fences_old_cursor(){
  let source=tempfile::tempdir().unwrap();
  let root=tempfile::tempdir().unwrap();
  let runtime=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=runtime.handle();
  let mut ids=Vec::new();
  for i in 0..3{
   let path=source.path().join(format!("{i}.mp3"));std::fs::write(&path,format!("fixture {i}")).unwrap();
   ids.push(h.import_local_media(path).unwrap().wait().unwrap().id);
  }
  let book=h.create_audiobook("Book".into(),ids.clone()).unwrap().wait().unwrap();
  let (g,a,_)=open_group(&h,book.id,None,None).unwrap();assert_eq!(a.id,ids[0]);
  // A missing next CAS object must not silently skip or advance.
  let (_,missing)=h.local_audio_source(ids[1]).unwrap().wait().unwrap();
  std::fs::remove_file(missing).unwrap();
  assert!(g.next(&h,a.id).is_err());
  assert_eq!(h.audiobook(book.id).unwrap().wait().unwrap().current,0);
  let repaired=h.import_local_media(source.path().join("1.mp3")).unwrap().wait().unwrap();
  assert_eq!(repaired.id,ids[1]);
  let (g2,b,_)=g.next(&h,a.id).unwrap().unwrap();assert_eq!(b.id,ids[1]);assert_eq!(g2.current,1);
  assert!(g.next(&h,a.id).is_err());assert!(g2.next(&h,a.id).is_err());
  let (g3,c,_)=g2.next(&h,b.id).unwrap().unwrap();assert_eq!(c.id,ids[2]);assert!(!g3.has_next());
  assert!(g3.next(&h,c.id).unwrap().is_none());
  assert!(open_group(&h,book.id,Some(0),Some(0)).is_err());
  runtime.shutdown().unwrap();
  let runtime=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();
  let (saved,c,_)=open_group(&runtime.handle(),book.id,None,None).unwrap();
  assert_eq!(saved,g3);assert_eq!(c.id,ids[2]);runtime.shutdown().unwrap();
 }
}
