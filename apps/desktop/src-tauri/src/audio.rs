//! Native local audio, not WebView asset:// or a public HTTP server.
use super::{Desktop,CommandResult,blocking,handle,err};
use gstreamer as gst;
use gst::prelude::*;
use homelibrary_core::{RuntimeHandle,local_media::LocalMedia};
use serde::Serialize;
use tauri::{AppHandle,Manager};
use uuid::Uuid;
use std::{sync::{Arc,atomic::{AtomicBool,Ordering}},thread,time::{Duration,Instant}};
use crate::{audio_controls,audio_group::{self,GroupCursor},audio_observation::{Recorder,Sampler}};

pub(super) struct Player {pipeline:gst::Pipeline,item:LocalMedia,playing:bool,ended:bool,speed_percent:u64,sleep_deadline:Option<Instant>,group:Option<GroupCursor>,advance_pending:bool,advance_error:Option<String>,activity:Recorder,sampler:Sampler,observation_clock:Instant}
impl Drop for Player{fn drop(&mut self){let _=self.pipeline.set_state(gst::State::Null);}}
#[derive(Serialize)]
pub(super) struct AudioStatus{id:String,title:String,position_ms:u64,duration_ms:Option<u64>,playing:bool,ended:bool,speed_percent:u64,sleep_remaining_ms:Option<u64>,group:Option<GroupCursor>}
impl Player{
 pub(super) fn edition(&self)->Uuid{self.item.id}
 fn open(item:LocalMedia,path:&std::path::Path)->CommandResult<Self>{
  Self::open_pipeline(item,path,"filesrc name=source ! decodebin ! audioconvert ! audioresample ! scaletempo ! audioconvert ! autoaudiosink")
 }
 fn open_pipeline(item:LocalMedia,path:&std::path::Path,description:&str)->CommandResult<Self>{
  gst::init().map_err(err)?;
  // Constant pipeline; source is a verified CAS file set as a property,
  // not interpolated into a launch string or accepted as a network URI.
  let pipeline=gst::parse::launch(description)
   .map_err(err)?.downcast::<gst::Pipeline>().map_err(|_|"audio pipeline not created".to_string())?;
  let source=pipeline.by_name("source").ok_or("missing audio source")?;
  source.set_property("location",path.to_str().ok_or("non-UTF-8 media path")?);
  let p=Self{pipeline,item,playing:false,ended:false,speed_percent:100,sleep_deadline:None,group:None,advance_pending:false,advance_error:None,activity:Recorder::new(),sampler:Sampler::new(),observation_clock:Instant::now()};
  p.pipeline.set_state(gst::State::Paused).map_err(err)?;
  let (result,state,_)=p.pipeline.state(gst::ClockTime::from_seconds(8));
  result.map_err(err)?;
  if state!=gst::State::Paused{return Err("audio preroll did not finish; check installed codecs and output".into());}
  if p.item.position_ms>0{
   let duration=p.duration().unwrap_or(p.item.position_ms);
   p.seek(p.item.position_ms.min(duration))?;
  }
  Ok(p)
 }
 fn duration(&self)->Option<u64>{self.pipeline.query_duration::<gst::ClockTime>().map(|t|t.mseconds())}
 fn position(&self)->Option<u64>{self.pipeline.query_position::<gst::ClockTime>().map(|t|t.mseconds())}
 fn seek(&self,ms:u64)->CommandResult<()>{
  if ms>u64::MAX/1_000_000||self.duration().is_some_and(|d|ms>d){return Err("audio seek outside duration".into());}
  self.seek_rate(ms,self.speed_percent)
 }
 fn seek_rate(&self,ms:u64,percent:u64)->CommandResult<()>{
  if ms>u64::MAX/1_000_000||self.duration().is_some_and(|d|ms>d){return Err("audio seek outside duration".into());}
  self.pipeline.seek(percent as f64/100.0,gst::SeekFlags::FLUSH|gst::SeekFlags::ACCURATE,
   gst::SeekType::Set,gst::ClockTime::from_mseconds(ms),gst::SeekType::None,gst::ClockTime::NONE).map_err(err)
 }
 fn set_speed(&mut self,percent:u64)->CommandResult<()>{
  self.sampler.reset();
  if percent==self.speed_percent{return Ok(());}
  let ms=self.position().ok_or("audio position unavailable")?;
  self.seek_rate(ms,percent)?;
  self.speed_percent=percent;
  Ok(())
 }
 fn set_sleep(&mut self,minutes:u64){
  self.sleep_deadline=if minutes==0{None}else{Some(Instant::now()+Duration::from_secs(minutes*60))};
 }
 fn sleep_remaining(&self)->Option<u64>{
  self.sleep_deadline.map(|d|d.saturating_duration_since(Instant::now()).as_millis() as u64)
 }
 fn expire_sleep(&mut self,h:&RuntimeHandle,progress:&crate::auto_progress::AutoProgress)->CommandResult<()>{
  if self.sleep_deadline.is_some_and(|d|Instant::now()>=d){
   self.pipeline.set_state(gst::State::Paused).map_err(err)?;
   self.sampler.reset();self.playing=false;self.sleep_deadline=None;self.advance_pending=false;
   self.save_and_queue(h,progress)?;
  }
  Ok(())
 }
 fn observe(&mut self)->CommandResult<()>{
  if let Some(bus)=self.pipeline.bus(){
   while let Some(msg)=bus.pop(){
    match msg.view(){
     gst::MessageView::Error(e)=>{self.sampler.reset();self.playing=false;self.advance_pending=false;let _=self.pipeline.set_state(gst::State::Paused);return Err(e.error().to_string());}
     gst::MessageView::Eos(..)=>{self.sampler.reset();self.advance_pending=self.playing&&self.group.as_ref().is_some_and(GroupCursor::has_next);self.playing=false;self.ended=true;}
     gst::MessageView::Buffering(..)|gst::MessageView::AsyncDone(..)|gst::MessageView::StateChanged(..)=>{self.sampler.reset();}
     _=>{}
    }
   }
  }Ok(())
 }
 fn observe_activity(&mut self,h:&RuntimeHandle){
  let (_,state,pending)=self.pipeline.state(gst::ClockTime::ZERO);
  let playing=self.playing&&!self.ended&&state==gst::State::Playing&&pending==gst::State::VoidPending;
  if let (Some(position),Some(duration))=(self.position(),self.duration()){
   if let Some(interval)=self.sampler.sample(self.observation_clock.elapsed().as_millis() as u64,position,duration,self.speed_percent,playing){
    let group=self.group.as_ref().and_then(|g|g.book_id().ok());
    self.activity.record(h,self.item.id,group,duration,interval);
   }
  }else{self.sampler.reset();}
 }
 pub(super) fn save(&mut self,h:&RuntimeHandle)->CommandResult<()>{
  // Never substitute zero for an unavailable decoder position.
  let position=if self.ended{self.duration().or_else(||self.position())}else{self.position()};
  if let Some(ms)=position{
   if ms!=self.item.position_ms{
    self.item=h.save_audio_checkpoint(self.item.id,ms,self.item.revision).map_err(err)?.wait().map_err(err)?;
   }
  }Ok(())
 }
 fn save_and_queue(&mut self,h:&RuntimeHandle,progress:&crate::auto_progress::AutoProgress)->CommandResult<()>{
  let before=self.item.revision;self.save(h)?;
  if self.item.revision!=before&&self.duration().is_some_and(|d|self.item.position_ms<=d){
   use homelibrary_core::{ProgressIntent,media_bookmark::{MediaPosition,MediaCoordinate}};
   progress.enqueue(self.item.id,ProgressIntent::Media(MediaPosition{coordinate:MediaCoordinate::Audio{position_ms:self.item.position_ms},revision:self.item.revision}));
  }
  Ok(())
 }
 fn status(&self)->AudioStatus{AudioStatus{id:self.item.id.to_string(),title:self.item.title.clone(),
  position_ms:self.position().unwrap_or(self.item.position_ms),duration_ms:self.duration(),playing:self.playing,ended:self.ended,speed_percent:self.speed_percent,sleep_remaining_ms:self.sleep_remaining(),group:self.group.clone()}}
}
fn with_player(app:&AppHandle,f:impl FnOnce(&mut Option<Player>,&RuntimeHandle,&crate::auto_progress::AutoProgress)->CommandResult<AudioStatus>)->CommandResult<AudioStatus>{
 let s=app.state::<Desktop>();let mut p=s.player.lock().map_err(|_|"audio state unavailable")?;f(&mut p,&s.handle,&s.progress)
}
#[tauri::command]
pub(super) async fn audio_open(app:AppHandle,id:String)->CommandResult<AudioStatus>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  with_player(&app,|slot,_,progress|{
   if let Some(old)=slot.as_mut(){old.pipeline.set_state(gst::State::Paused).map_err(err)?;old.playing=false;old.advance_pending=false;old.save_and_queue(&h,progress)?;}
   let (item,path)=crate::archive_import::audio_source(&h,id)?;
   // Stop previous pipeline before acquiring a new output device.
   slot.take();
   let p=Player::open(item,&path)?;let status=p.status();*slot=Some(p);Ok(status)
  })
 }).await
}
// Runs with the player slot locked; no UI timer is involved. Stop on any
// verification/decoder error rather than skip an inaccessible chapter.
fn advance(slot:&mut Option<Player>,h:&RuntimeHandle,progress:&crate::auto_progress::AutoProgress)->CommandResult<()>{
 let Some(p)=slot.as_mut()else{return Ok(());};
 if !p.advance_pending{return Ok(());}
 p.advance_pending=false;
 let result=(||->CommandResult<()>{
  p.save_and_queue(h,progress)?;
  let Some(group)=p.group.clone()else{return Ok(());};
  if p.sleep_deadline.is_some_and(|d|Instant::now()>=d){p.expire_sleep(h,progress)?;return Ok(());}
  let Some((next,item,path))=group.next(h,p.item.id)?else{return Ok(());};
  let speed=p.speed_percent;let deadline=p.sleep_deadline;
  p.pipeline.set_state(gst::State::Null).map_err(err)?;
  let mut replacement=Player::open(item,&path)?;
  replacement.group=Some(next);
  replacement.sleep_deadline=deadline;
  replacement.set_speed(speed)?;
  if !deadline.is_some_and(|d|Instant::now()>=d){
   replacement.pipeline.set_state(gst::State::Playing).map_err(err)?;
   replacement.playing=true;
  }else{replacement.sleep_deadline=None;}
  *p=replacement;Ok(())
 })();
 if let Err(e)=result{p.advance_error=Some(e.clone());return Err(e);}
 Ok(())
}
#[tauri::command]
pub(super) async fn audio_open_group(app:AppHandle,id:String,target:Option<u32>,expected_revision:Option<u64>)->CommandResult<AudioStatus>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  with_player(&app,|slot,_,progress|{
   if let Some(old)=slot.as_mut(){
    old.pipeline.set_state(gst::State::Paused).map_err(err)?;
    old.playing=false;old.advance_pending=false;old.save_and_queue(&h,progress)?;
   }
   let (group,item,path)=audio_group::open_group(&h,id,target,expected_revision)?;
   let inherited=slot.as_ref().filter(|p|p.group.as_ref().is_some_and(|g|g.id==group.id))
    .map(|p|(p.speed_percent,p.sleep_deadline));
   slot.take();let mut p=Player::open(item,&path)?;
   if let Some((speed,deadline))=inherited{p.set_speed(speed)?;p.sleep_deadline=deadline;}
   p.group=Some(group);let status=p.status();*slot=Some(p);Ok(status)
  })
 }).await
}
#[tauri::command]
pub(super) async fn audio_current(app:AppHandle)->CommandResult<Option<AudioStatus>>{
 blocking(move||{
  let state=app.state::<Desktop>();let slot=state.player.lock().map_err(|_|"audio state unavailable")?;
  Ok(slot.as_ref().map(Player::status))
 }).await
}
#[tauri::command]
pub(super) async fn audio_control(app:AppHandle,action:String,position_ms:Option<u64>,value:Option<u64>,expected_id:Option<String>)->CommandResult<AudioStatus>{
 blocking(move||with_player(&app,|slot,h,progress|{
  let p=slot.as_mut().ok_or("no audio selected")?;
  if let Some(id)=expected_id.as_deref(){if Uuid::parse_str(id).map_err(err)?!=p.item.id{return Err("audio edition changed; retry with current selection".into());}}
  p.observe()?;
  p.expire_sleep(h,progress)?;
  if action=="status"{if let Some(e)=p.advance_error.take(){return Err(e);}}
  match action.as_str(){
   "play"=>{p.sampler.reset();p.advance_pending=false;if p.ended{p.seek(0)?;p.ended=false;}p.pipeline.set_state(gst::State::Playing).map_err(err)?;p.playing=true;}
   "pause"=>{p.sampler.reset();p.pipeline.set_state(gst::State::Paused).map_err(err)?;p.playing=false;p.advance_pending=false;p.save_and_queue(h,progress)?;}
   "seek"=>{p.sampler.reset();p.seek(position_ms.ok_or("missing seek position")?)?;p.ended=false;p.advance_pending=false;}
   "speed"=>{p.set_speed(audio_controls::speed(value)?)?;}
   "sleep"=>{p.set_sleep(audio_controls::sleep(value)?);}
   "status"=>{p.save_and_queue(h,progress)?;}
   _=>return Err("unknown audio action".into())
  }
  Ok(p.status())
 })).await
}

// Process-owned native clock: timer and durable checkpoints do not depend
// on WebView polling. Stop and join before shutting down the Runtime.
pub(super) struct AudioWorker{stop:Arc<AtomicBool>,join:Option<thread::JoinHandle<()>>}
impl AudioWorker{
 pub fn start(app:AppHandle)->CommandResult<Self>{
  let stop=Arc::new(AtomicBool::new(false));let flag=stop.clone();
  let join=thread::Builder::new().name("homelibrary-audio-clock".into()).spawn(move||{
   let mut last=Instant::now();
   while !flag.load(Ordering::Acquire){
    if let Some(state)=app.try_state::<Desktop>(){
     if let Ok(mut slot)=state.player.try_lock(){
      if let Some(p)=slot.as_mut(){
       let result=(||->CommandResult<()>{
        p.observe()?;p.expire_sleep(&state.handle,&state.progress)?;
        if last.elapsed()>=Duration::from_millis(2500){
         p.observe_activity(&state.handle);
         p.save_and_queue(&state.handle,&state.progress)?;last=Instant::now();
        }
        Ok(())
       })();
       if let Err(e)=result{eprintln!("Audio native checkpoint: {e}");}
      }
      if let Err(e)=advance(&mut slot,&state.handle,&state.progress){eprintln!("Audiobook advance: {e}");}
     }
    }
    thread::park_timeout(Duration::from_millis(500));
   }
  }).map_err(err)?;
  Ok(Self{stop,join:Some(join)})
 }
 pub fn shutdown(&mut self){
  self.stop.store(true,Ordering::Release);
  if let Some(join)=self.join.take(){join.thread().unpark();let _=join.join();}
 }
}
impl Drop for AudioWorker{fn drop(&mut self){self.shutdown();}}

/// Probe the exact verified file without using the sound output device.
pub(super) fn bookmark_duration(mut item:LocalMedia,path:&std::path::Path)->CommandResult<u64>{
 item.position_ms=0;
 let p=Player::open_pipeline(item,path,"filesrc name=source ! decodebin ! audioconvert ! audioresample ! fakesink sync=true")?;
 p.duration().ok_or_else(||"Audio duration unavailable; cannot validate bookmark".into())
}
#[tauri::command]
pub(super) async fn audio_close(app:AppHandle)->CommandResult<()>{
 let h=handle(&app);blocking(move||{
  let state=app.state::<Desktop>();let mut slot=state.player.lock().map_err(|_|"audio state unavailable")?;
  if let Some(p)=slot.as_mut(){p.pipeline.set_state(gst::State::Paused).map_err(err)?;p.playing=false;p.save_and_queue(&h,&state.progress)?;}
  slot.take();Ok(())
 }).await
}

// Decode an actual PCM WAV through the same file pipeline, but no CI sound device.
#[cfg(test)]
mod tests{
 use super::*;
 use homelibrary_core::media::MediaFormat;
 #[test]
 fn native_wav_pipeline_prerolls_and_seeks(){
  let path=std::env::temp_dir().join(format!("homelibrary-{}.wav",Uuid::new_v4()));
  struct Cleanup(std::path::PathBuf);
  impl Drop for Cleanup{fn drop(&mut self){let _=std::fs::remove_file(&self.0);}}
  let _cleanup=Cleanup(path.clone());
  let samples=16000u32;let length=samples*2;let mut wav=Vec::new();
  wav.extend(b"RIFF");wav.extend((36+length).to_le_bytes());wav.extend(b"WAVEfmt ");
  wav.extend(16u32.to_le_bytes());wav.extend(1u16.to_le_bytes());wav.extend(1u16.to_le_bytes());
  wav.extend(8000u32.to_le_bytes());wav.extend(16000u32.to_le_bytes());wav.extend(2u16.to_le_bytes());
  wav.extend(16u16.to_le_bytes());wav.extend(b"data");wav.extend(length.to_le_bytes());wav.resize(44+length as usize,0);
  std::fs::write(&path,&wav).unwrap();
  let item=LocalMedia{id:Uuid::new_v4(),title:"test".into(),format:MediaFormat::Wav,hash:[0;32],bytes:wav.len() as u64,position_ms:500,revision:0};
  let mut player=Player::open_pipeline(item,&path,"filesrc name=source ! decodebin ! audioconvert ! audioresample ! scaletempo ! audioconvert ! fakesink sync=true").unwrap();
  assert_eq!(player.duration(),Some(2000));
  player.seek(1000).unwrap();
  let (result,state,_)=player.pipeline.state(gst::ClockTime::from_seconds(5));result.unwrap();assert_eq!(state,gst::State::Paused);
  assert!(player.position().is_some_and(|p|(900..=1100).contains(&p)));
  player.set_speed(150).unwrap();assert_eq!(player.status().speed_percent,150);
  player.seek(500).unwrap();assert_eq!(player.status().speed_percent,150);
  player.set_sleep(5);assert!(player.sleep_remaining().is_some_and(|ms|ms<=300000&&ms>299000));
  player.set_sleep(0);assert_eq!(player.sleep_remaining(),None);
 }
}
