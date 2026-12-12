//! Session-only, opt-in publication of durable native checkpoints.
//! Local saves never depend on signing/network success. Coalesce by edition,
//! bound work per minute, and never apply remote positions.
use crate::{Desktop,CommandResult,blocking,handle,err};
use homelibrary_core::{RuntimeHandle,ProgressIntent,AutoProgressResult,replication::{EnrollmentAnchor,DeviceId}};
use serde::Serialize;
use std::{collections::VecDeque,sync::{Arc,Mutex,MutexGuard},thread::{self,JoinHandle},time::{Duration,Instant}};
use tauri::{AppHandle,Manager};
use uuid::Uuid;
const CAPACITY:usize=256;
const PER_PASS:usize=8;
const INTERVAL:Duration=Duration::from_secs(60);
#[derive(Clone)]
pub(super) struct Credentials{pub anchor:EnrollmentAnchor,pub device:DeviceId,pub seed:[u8;32]}
impl Drop for Credentials{fn drop(&mut self){self.seed.fill(0);}}
#[derive(Debug,Clone,Copy)]
struct Pending{id:Uuid,intent:ProgressIntent,attempts:u8}
#[derive(Default)]
struct State{
 credentials:Option<Credentials>,queue:VecDeque<Pending>,stopped:bool,in_flight:bool,
 generation:u64,published:u64,skipped:u64,failed:u64,dropped:u64,last_error:Option<String>,
}
#[derive(Serialize)]
pub(super) struct Status{enabled:bool,pending:usize,in_flight:bool,published:u64,skipped:u64,failed:u64,dropped:u64,last_error:Option<String>}
fn lock<T>(m:&Mutex<T>)->MutexGuard<'_,T>{m.lock().unwrap_or_else(|e|e.into_inner())}
impl State{
 fn enqueue(&mut self,id:Uuid,intent:ProgressIntent){
  if self.stopped||self.credentials.is_none(){return;}
  if let Some(p)=self.queue.iter_mut().find(|p|p.id==id){
   if intent.revision()>p.intent.revision(){*p=Pending{id,intent,attempts:0};}
   return;
  }
  if self.queue.len()>=CAPACITY{self.dropped=self.dropped.saturating_add(1);return;}
  self.queue.push_back(Pending{id,intent,attempts:0});
 }
 fn disable(&mut self){
  self.credentials=None;self.queue.clear();self.generation=self.generation.wrapping_add(1);
 }
 fn status(&self)->Status{
  Status{enabled:self.credentials.is_some(),pending:self.queue.len(),in_flight:self.in_flight,
   published:self.published,skipped:self.skipped,failed:self.failed,dropped:self.dropped,last_error:self.last_error.clone()}
 }
}
/// Non-owning publication capability for native service callbacks. Cloning
/// it cannot start a second worker, change credentials or keep publication
/// enabled after shutdown.
#[derive(Clone)]
pub(super) struct ProgressQueue(Arc<Mutex<State>>);
impl ProgressQueue{
 pub(super) fn enqueue(&self,id:Uuid,intent:ProgressIntent){lock(&self.0).enqueue(id,intent);}
}
pub(super) struct AutoProgress{state:Arc<Mutex<State>>,worker:Mutex<Option<JoinHandle<()>>>}
impl AutoProgress{
 pub(super) fn start(h:RuntimeHandle)->std::io::Result<Self>{Self::with_interval(h,INTERVAL)}
 fn with_interval(h:RuntimeHandle,interval:Duration)->std::io::Result<Self>{
  let state=Arc::new(Mutex::new(State::default()));let shared=state.clone();
  let worker=thread::Builder::new().name("homelibrary-auto-progress".into()).spawn(move||{
   loop{
    let start=Instant::now();
    loop{
     if lock(&shared).stopped{return;}
     let remaining=interval.saturating_sub(start.elapsed());if remaining.is_zero(){break;}
     thread::park_timeout(remaining);
    }
    // Snapshot the initial work count so a frequently updated edition
    // cannot be signed repeatedly during a single pass.
    let count=lock(&shared).queue.len().min(PER_PASS);
    let mut processed=Vec::with_capacity(count);
    for _ in 0..count{
     let (credentials,pending,generation)={
      let mut s=lock(&shared);
      if s.stopped{return;}
      let Some(credentials)=s.credentials.clone()else{break;};
      let Some(index)=s.queue.iter().position(|p|!processed.contains(&p.id))else{break;};
      let Some(pending)=s.queue.remove(index)else{break;};
      s.in_flight=true;(credentials,pending,s.generation)
     };
     processed.push(pending.id);
     let result=h.auto_publish_progress(credentials.anchor.clone(),credentials.device,credentials.seed,pending.id,pending.intent).and_then(|t|t.wait());
     let mut s=lock(&shared);s.in_flight=false;
     // A disabled policy drops its old queue; a completed in-flight
     // signature may already be durable and cannot be revoked here.
     if s.generation!=generation{continue;}
     match result{
      Ok(AutoProgressResult::Published)=>{s.published=s.published.saturating_add(1);s.last_error=None;}
      Ok(AutoProgressResult::NotShared|AutoProgressResult::Superseded)=>s.skipped=s.skipped.saturating_add(1),
      Err(e)=>{
       s.failed=s.failed.saturating_add(1);s.last_error=Some(e.to_string());
       if pending.attempts<2&&!s.queue.iter().any(|p|p.id==pending.id)&&s.queue.len()<CAPACITY{
        s.queue.push_back(Pending{attempts:pending.attempts+1,..pending});
       }
      }
     }
    }
   }
  })?;
  Ok(Self{state,worker:Mutex::new(Some(worker))})
 }
 #[cfg(any(target_os="android",test))]
 pub(super) fn queue(&self)->ProgressQueue{ProgressQueue(self.state.clone())}
 pub(super) fn enqueue(&self,id:Uuid,intent:ProgressIntent){lock(&self.state).enqueue(id,intent);}
 pub(super) fn disable(&self){lock(&self.state).disable();}
 pub(super) fn active(&self)->bool{let s=lock(&self.state);s.credentials.is_some()||s.in_flight}
 fn enable(&self,credentials:Credentials)->CommandResult<()>{
  let mut s=lock(&self.state);
  if s.stopped||s.in_flight{return Err("Automatic progress worker is stopping or finishing an operation".into());}
  if s.credentials.is_some(){return Ok(());}
  s.generation=s.generation.wrapping_add(1);s.credentials=Some(credentials);s.last_error=None;Ok(())
 }
 pub(super) fn shutdown(&self){
  {let mut s=lock(&self.state);s.stopped=true;s.disable();}
  if let Some(worker)=lock(&self.worker).take(){worker.thread().unpark();if worker.join().is_err(){eprintln!("Automatic progress worker panicked");}}
 }
}
impl Drop for AutoProgress{fn drop(&mut self){self.shutdown();}}
#[tauri::command]
pub(super) async fn auto_progress_status(app:AppHandle)->CommandResult<Status>{
 let state=app.state::<Desktop>();let status=lock(&state.progress.state).status();Ok(status)
}
#[tauri::command]
pub(super) async fn auto_progress_set(app:AppHandle,enabled:bool)->CommandResult<Status>{
 let h=handle(&app);blocking(move||{
  let state=app.state::<Desktop>();
  // Serialize with pairing changes; no new credential snapshot while
  // a library join/registration is in progress.
  let _pairing=state.pairing.lock().map_err(|_|"pairing unavailable")?;
  if enabled{state.progress.enable(crate::pairing::progress_credentials(&app,&h)?)?;}
  else{state.progress.disable();}
  let status=lock(&state.progress.state).status();Ok(status)
 }).await
}

#[cfg(test)]
mod tests{
 use super::*;
 use homelibrary_core::{history::Scope,pairing};
 #[test]
 fn coalesces_latest_revision_bounds_queue_and_disables_without_replay(){
  let mut s=State::default();let id=Uuid::new_v4();
  s.enqueue(id,ProgressIntent::Txt{revision:1});assert!(s.queue.is_empty());
  let scope=Scope{library:Uuid::new_v4(),epoch:Uuid::new_v4()};
  let offer=pairing::Offer::new(scope,Uuid::new_v4(),&[1;32]).unwrap();
  s.credentials=Some(Credentials{anchor:offer.anchor().unwrap(),device:DeviceId(Uuid::new_v4()),seed:[2;32]});
  s.enqueue(id,ProgressIntent::Txt{revision:1});s.enqueue(id,ProgressIntent::Txt{revision:5});s.enqueue(id,ProgressIntent::Txt{revision:3});
  assert_eq!(s.queue.len(),1);assert_eq!(s.queue[0].intent.revision(),5);
  for _ in 1..CAPACITY{s.enqueue(Uuid::new_v4(),ProgressIntent::Txt{revision:1});}
  s.enqueue(Uuid::new_v4(),ProgressIntent::Txt{revision:1});assert_eq!(s.queue.len(),CAPACITY);assert_eq!(s.dropped,1);
  s.enqueue(id,ProgressIntent::Txt{revision:6});assert_eq!(s.queue[0].intent.revision(),6);
  s.disable();assert!(s.queue.is_empty());assert!(s.credentials.is_none());
  s.enqueue(id,ProgressIntent::Txt{revision:7});assert!(s.queue.is_empty());
 }

 #[test]
 fn native_audio_samples_publish_only_accepted_durable_positions(){
  use homelibrary_core::{Runtime,RuntimeConfig,pairing::{Offer,Request},media_bookmark::MediaCoordinate};
  use crate::android_audio_checkpoint::Active;
  let dir=tempfile::tempdir().unwrap();let src=tempfile::tempdir().unwrap();
  let owner=Runtime::start(dir.path(),RuntimeConfig::default()).unwrap();let h=owner.handle();
  let i=h.identity().unwrap().wait().unwrap();let scope=h.init_history().unwrap().wait().unwrap();
  let authority=[1;32];let seed=[2;32];
  let offer=Offer::new(scope,Uuid::parse_str(&i.profile_id).unwrap(),&authority).unwrap();
  let anchor=offer.anchor().unwrap();h.initialize_enrollment(anchor.clone()).unwrap().wait().unwrap();
  let req=Request::new(offer,Uuid::parse_str(&i.origin_id).unwrap(),&seed).unwrap();
  pairing::commit_request(&h,&req,&authority).unwrap();
  let file=src.path().join("native.mp3");std::fs::write(&file,b"test audio").unwrap();
  let item=h.import_local_media(file).unwrap().wait().unwrap();let id=item.id;
  h.publish_local_media(anchor.clone(),req.context.device,seed,id).unwrap().wait().unwrap();
  let worker=AutoProgress::with_interval(h.clone(),Duration::from_millis(25)).unwrap();
  let mut active=Active{token:"current".into(),item,handle:h.clone(),sequence:0,group:None,progress:Some(worker.queue()),activity:crate::audio_observation::Recorder::new(),activity_sequence:0};
  active.apply("current",1,100,1000).unwrap();
  assert!(lock(&worker.state).queue.is_empty());
  worker.enable(Credentials{anchor:anchor.clone(),device:req.context.device,seed}).unwrap();
  active.apply("current",2,500,1000).unwrap();
  active.apply("current",4,250,1000).unwrap(); // intentional rewind
  active.apply("current",3,900,1000).unwrap(); // stale sample
  assert!(active.apply("obsolete",5,700,1000).is_err());
  assert!(active.apply("current",5,1001,1000).is_err());
  let revision=active.item.revision;
  active.apply("current",5,250,1000).unwrap();
  assert_eq!(active.item.revision,revision);
  let deadline=Instant::now()+Duration::from_secs(10);
  let bookmarks=loop{
   let b=h.media_bookmarks(anchor.clone(),id,MediaCoordinate::Audio{position_ms:0}).unwrap().wait().unwrap();
   if b.iter().any(|b|b.position.coordinate==(MediaCoordinate::Audio{position_ms:250})){break b;}
   let status=lock(&worker.state).status();
   assert_eq!(status.failed,0,"{:?}",status.last_error);assert!(Instant::now()<deadline);
   thread::sleep(Duration::from_millis(10));
  };
  assert_eq!(bookmarks.len(),1);
  assert_eq!(h.local_audio_source(id).unwrap().wait().unwrap().0.position_ms,250);
  worker.disable();worker.shutdown();
  active.apply("current",6,800,1000).unwrap();
  assert!(lock(&worker.state).queue.is_empty());
  assert_eq!(h.local_audio_source(id).unwrap().wait().unwrap().0.position_ms,800);
  assert_eq!(h.media_bookmarks(anchor,id,MediaCoordinate::Audio{position_ms:0}).unwrap().wait().unwrap(),bookmarks);
  drop(active);owner.shutdown().unwrap();
 }

 #[test]
 fn worker_publishes_saved_txt_with_real_runtime(){
  use homelibrary_core::{Runtime,RuntimeConfig,pairing::{Offer,Request}};
  let dir=tempfile::tempdir().unwrap();let src=tempfile::tempdir().unwrap();
  let owner=Runtime::start(dir.path(),RuntimeConfig::default()).unwrap();let h=owner.handle();
  let i=h.identity().unwrap().wait().unwrap();let scope=h.init_history().unwrap().wait().unwrap();
  let authority=[1;32];let seed=[2;32];
  let offer=Offer::new(scope,Uuid::parse_str(&i.profile_id).unwrap(),&authority).unwrap();
  let anchor=offer.anchor().unwrap();h.initialize_enrollment(anchor.clone()).unwrap().wait().unwrap();
  let req=Request::new(offer,Uuid::parse_str(&i.origin_id).unwrap(),&seed).unwrap();
  pairing::commit_request(&h,&req,&authority).unwrap();
  let file=src.path().join("worker.txt");std::fs::write(&file,"abcdef").unwrap();
  let book=h.import_txt(file).unwrap().wait().unwrap();let id=Uuid::parse_str(&book.edition_id).unwrap();
  h.publish_local_txt(anchor.clone(),req.context.device,seed,id).unwrap().wait().unwrap();
  let worker=AutoProgress::with_interval(h.clone(),Duration::from_millis(25)).unwrap();
  worker.enable(Credentials{anchor:anchor.clone(),device:req.context.device,seed}).unwrap();
  let saved=h.save_checkpoint(book.edition_id.clone(),3,0).unwrap().wait().unwrap();
  worker.enqueue(id,ProgressIntent::Txt{revision:saved.revision});
  let deadline=Instant::now()+Duration::from_secs(10);
  loop{
   let s=lock(&worker.state).status();
   if s.published>0{break;}
   assert_eq!(s.failed,0,"{:?}",s.last_error);assert!(Instant::now()<deadline);
   thread::sleep(Duration::from_millis(10));
  }
  let bookmarks=h.txt_bookmarks(anchor.clone(),id).unwrap().wait().unwrap();
  assert_eq!(bookmarks.len(),1);assert_eq!(bookmarks[0].byte_offset,3);
  worker.disable();let next=h.save_checkpoint(book.edition_id,5,saved.revision).unwrap().wait().unwrap();
  worker.enqueue(id,ProgressIntent::Txt{revision:next.revision});
  assert!(lock(&worker.state).queue.is_empty());
  worker.shutdown();
  assert_eq!(h.txt_bookmarks(anchor,id).unwrap().wait().unwrap(),bookmarks);
  owner.shutdown().unwrap();
 }
}
