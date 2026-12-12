//! Observation is independent from checkpoint/publication. Failed writes
//! stop this recorder; never stop playback or infer missing intervals.
use homelibrary_core::{RuntimeHandle,activity::{AudioActivity,PlayedInterval}};
use uuid::Uuid;
pub(super) struct Recorder{session:Option<AudioActivity>,failed:bool}
impl Recorder{
 pub fn new()->Self{Self{session:None,failed:false}}
 pub fn record(&mut self,h:&RuntimeHandle,edition:Uuid,group:Option<Uuid>,duration:u64,interval:PlayedInterval){
  if self.failed||interval.check().is_err()||interval.end>duration{return;}
  let result=(||->crate::CommandResult<()>{
   if self.session.is_none(){
    self.session=Some(h.start_audio_activity(edition,group,interval.start,duration).map_err(crate::err)?.wait().map_err(crate::err)?);
   }
   let s=self.session.as_ref().ok_or("audio observation unavailable")?;
   if s.duration_ms!=duration||s.group!=group||s.session.edition!=edition{return Err("audio observation coordinate changed".into());}
   self.session=Some(h.record_audio_activity(s.session.id,s.session.revision,interval).map_err(crate::err)?.wait().map_err(crate::err)?);
   Ok(())
  })();
  if let Err(e)=result{self.failed=true;eprintln!("Audio activity recording stopped: {e}");}
 }
}
/// Used by Linux's native polling clock. Android sends independent intervals
/// from its service instead; both use the same interval validation.
#[cfg(not(target_os="android"))]
pub(super) struct Sampler{previous:Option<(u64,u64,u64,u64)>}
#[cfg(not(target_os="android"))]
impl Sampler{
 pub fn new()->Self{Self{previous:None}}
 pub fn reset(&mut self){self.previous=None;}
 pub fn sample(&mut self,now:u64,position:u64,duration:u64,speed:u64,playing:bool)->Option<PlayedInterval>{
  if !playing||duration==0||position>duration{self.reset();return None;}
  let old=self.previous.replace((now,position,duration,speed));
  let (at,start,old_duration,old_speed)=old?;
  if old_duration!=duration||old_speed!=speed{return None;}
  let interval=PlayedInterval{start,end:position,elapsed_ms:now.checked_sub(at)?,speed_percent:speed};
  interval.check().ok()?;Some(interval)
 }
}
#[cfg(all(test,not(target_os="android")))]
mod tests{
 use super::*;
 #[test]fn native_sampling_never_bridges_pause_seek_speed_or_gap(){
  let mut s=Sampler::new();
  assert!(s.sample(0,100,10000,100,true).is_none());
  assert_eq!(s.sample(500,600,10000,100,true).unwrap().start,100);
  s.reset();assert!(s.sample(1000,8000,10000,100,true).is_none());
  assert!(s.sample(1500,8500,10000,100,false).is_none());
  assert!(s.sample(2000,8500,10000,100,true).is_none());
  assert!(s.sample(2500,9500,10000,200,true).is_none());
  assert!(s.sample(8000,10000,10000,200,true).is_none());
  s.reset();s.sample(9000,1000,10000,100,true);
  assert!(s.sample(9500,9000,10000,100,true).is_none());
 }
}
