//! Platform-independent guard for native decoder checkpoint samples.
use crate::{CommandResult,err,audio_group::GroupCursor};
use homelibrary_core::{RuntimeHandle,local_media::LocalMedia};

pub(super) struct Active{
 pub token:String,pub item:LocalMedia,pub handle:RuntimeHandle,pub sequence:u64,pub group:Option<GroupCursor>,
 pub progress:Option<crate::auto_progress::ProgressQueue>,
 pub activity:crate::audio_observation::Recorder,
 pub activity_sequence:u64
}
impl Active{
 pub fn observe(&mut self,token:&str,sequence:u64,duration:u64,interval:homelibrary_core::activity::PlayedInterval)->CommandResult<()>{
  if self.token!=token||sequence==0{return Err("obsolete audio observation".into());}
  if sequence<=self.activity_sequence{return Ok(());}
  self.activity_sequence=sequence;
  let group=self.group.as_ref().and_then(|g|g.book_id().ok());
  self.activity.record(&self.handle,self.item.id,group,duration,interval);Ok(())
 }
 pub fn apply(&mut self,token:&str,sequence:u64,position:u64,duration:u64)->CommandResult<()>{
  if self.token!=token{return Err("obsolete audio selection".into());}
  if sequence==0||duration==0||duration>i64::MAX as u64||position>duration{return Err("invalid audio checkpoint".into());}
  // A delayed sample must not undo a later seek or command response.
  if sequence<=self.sequence{return Ok(());}
  if position!=self.item.position_ms{
   let before=self.item.revision;
   self.item=self.handle.save_audio_checkpoint(self.item.id,position,before).map_err(err)?.wait().map_err(err)?;
   if self.item.revision!=before{
    if let Some(queue)=&self.progress{
     use homelibrary_core::{ProgressIntent,media_bookmark::{MediaPosition,MediaCoordinate}};
     queue.enqueue(self.item.id,ProgressIntent::Media(MediaPosition{coordinate:MediaCoordinate::Audio{position_ms:self.item.position_ms},revision:self.item.revision}));
    }
   }
  }
  self.sequence=sequence;
  Ok(())
 }
}
#[cfg(test)]
mod tests{
 use super::*;
 use homelibrary_core::{Runtime,RuntimeConfig};
 #[test]
 fn native_samples_are_fenced_and_survive_runtime_reopen(){
  let source=tempfile::tempdir().unwrap();
  let path=source.path().join("audio.mp3");std::fs::write(&path,b"opaque test audio").unwrap();
  let root=tempfile::tempdir().unwrap();
  let runtime=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=runtime.handle();
  let item=h.import_local_media(path).unwrap().wait().unwrap();let id=item.id;
  let mut a=Active{token:"current".into(),item,handle:h,sequence:0,group:None,progress:None,activity:crate::audio_observation::Recorder::new(),activity_sequence:0};
  a.apply("current",1,5000,10000).unwrap();
  a.apply("current",3,1000,10000).unwrap(); // intentional rewind
  a.apply("current",2,6000,10000).unwrap(); // late old sample
  assert_eq!(a.item.position_ms,1000);
  assert!(a.apply("obsolete",4,9000,10000).is_err());
  assert!(a.apply("current",4,11000,10000).is_err());
  assert_eq!(a.sequence,3);
  a.apply("current",4,1500,10000).unwrap();
  use homelibrary_core::activity::PlayedInterval;
  let span=PlayedInterval{start:1000,end:1500,elapsed_ms:500,speed_percent:100};
  assert!(a.observe("obsolete",1,10000,span).is_err());
  a.observe("current",1,10000,span).unwrap();
  a.observe("current",1,10000,span).unwrap();
  let history=a.handle.audio_activity_page(None,32).unwrap().wait().unwrap();
  assert_eq!(history.entries.len(),1);
  assert_eq!(history.entries[0].activity.covered_ms(),500);
  assert_eq!(history.entries[0].activity.session.active_ms,500);
  assert_eq!(a.item.position_ms,1500);
  let rev=a.item.revision;drop(a);runtime.shutdown().unwrap();
  let runtime=Runtime::start(root.path(),RuntimeConfig::default()).unwrap();let h=runtime.handle();
  let (restored,_)=h.local_audio_source(id).unwrap().wait().unwrap();
  assert_eq!(restored.position_ms,1500);assert_eq!(restored.revision,rev);
  runtime.shutdown().unwrap();
 }
}
