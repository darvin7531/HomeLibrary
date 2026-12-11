//! Native local audio, not WebView asset:// or a public HTTP server.
use super::{Desktop,CommandResult,blocking,handle,err};
use gstreamer as gst;
use gst::prelude::*;
use homelibrary_core::{RuntimeHandle,local_media::LocalMedia};
use serde::Serialize;
use tauri::{AppHandle,Manager};
use uuid::Uuid;

pub(super) struct Player {pipeline:gst::Pipeline,item:LocalMedia,playing:bool,ended:bool}
impl Drop for Player{fn drop(&mut self){let _=self.pipeline.set_state(gst::State::Null);}}
#[derive(Serialize)]
pub(super) struct AudioStatus{id:String,title:String,position_ms:u64,duration_ms:Option<u64>,playing:bool,ended:bool}
impl Player{
 pub(super) fn edition(&self)->Uuid{self.item.id}
 fn open(item:LocalMedia,path:&std::path::Path)->CommandResult<Self>{
  Self::open_pipeline(item,path,"filesrc name=source ! decodebin ! audioconvert ! audioresample ! autoaudiosink")
 }
 fn open_pipeline(item:LocalMedia,path:&std::path::Path,description:&str)->CommandResult<Self>{
  gst::init().map_err(err)?;
  // Constant pipeline; source is a verified CAS file set as a property,
  // not interpolated into a launch string or accepted as a network URI.
  let pipeline=gst::parse::launch(description)
   .map_err(err)?.downcast::<gst::Pipeline>().map_err(|_|"audio pipeline not created".to_string())?;
  let source=pipeline.by_name("source").ok_or("missing audio source")?;
  source.set_property("location",path.to_str().ok_or("non-UTF-8 media path")?);
  let p=Self{pipeline,item,playing:false,ended:false};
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
  self.pipeline.seek_simple(gst::SeekFlags::FLUSH|gst::SeekFlags::ACCURATE,gst::ClockTime::from_mseconds(ms)).map_err(err)
 }
 fn observe(&mut self)->CommandResult<()>{
  if let Some(bus)=self.pipeline.bus(){
   while let Some(msg)=bus.pop(){
    match msg.view(){
     gst::MessageView::Error(e)=>{self.playing=false;let _=self.pipeline.set_state(gst::State::Paused);return Err(e.error().to_string());}
     gst::MessageView::Eos(..)=>{self.playing=false;self.ended=true;}
     _=>{}
    }
   }
  }Ok(())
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
  position_ms:self.position().unwrap_or(self.item.position_ms),duration_ms:self.duration(),playing:self.playing,ended:self.ended}}
}
fn with_player(app:&AppHandle,f:impl FnOnce(&mut Option<Player>,&RuntimeHandle,&crate::auto_progress::AutoProgress)->CommandResult<AudioStatus>)->CommandResult<AudioStatus>{
 let s=app.state::<Desktop>();let mut p=s.player.lock().map_err(|_|"audio state unavailable")?;f(&mut p,&s.handle,&s.progress)
}
#[tauri::command]
pub(super) async fn audio_open(app:AppHandle,id:String)->CommandResult<AudioStatus>{
 let h=handle(&app);blocking(move||{
  let id=Uuid::parse_str(&id).map_err(err)?;
  with_player(&app,|slot,_,progress|{
   if let Some(old)=slot.as_mut(){old.save_and_queue(&h,progress)?;}
   let (item,path)=h.local_audio_source(id).map_err(err)?.wait().map_err(err)?;
   // Stop previous pipeline before acquiring a new output device.
   slot.take();
   let p=Player::open(item,&path)?;let status=p.status();*slot=Some(p);Ok(status)
  })
 }).await
}
#[tauri::command]
pub(super) async fn audio_control(app:AppHandle,action:String,position_ms:Option<u64>)->CommandResult<AudioStatus>{
 blocking(move||with_player(&app,|slot,h,progress|{
  let p=slot.as_mut().ok_or("no audio selected")?;
  p.observe()?;
  match action.as_str(){
   "play"=>{if p.ended{p.seek(0)?;p.ended=false;}p.pipeline.set_state(gst::State::Playing).map_err(err)?;p.playing=true;}
   "pause"=>{p.pipeline.set_state(gst::State::Paused).map_err(err)?;p.playing=false;p.save_and_queue(h,progress)?;}
   "seek"=>{p.seek(position_ms.ok_or("missing seek position")?)?;p.ended=false;}
   "status"=>{p.save_and_queue(h,progress)?;}
   _=>return Err("unknown audio action".into())
  }
  Ok(p.status())
 })).await
}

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
  let player=Player::open_pipeline(item,&path,"filesrc name=source ! decodebin ! audioconvert ! audioresample ! fakesink sync=true").unwrap();
  assert_eq!(player.duration(),Some(2000));
  player.seek(1000).unwrap();
  let (result,state,_)=player.pipeline.state(gst::ClockTime::from_seconds(5));result.unwrap();assert_eq!(state,gst::State::Paused);
  assert!(player.position().is_some_and(|p|(900..=1100).contains(&p)));
 }
}
