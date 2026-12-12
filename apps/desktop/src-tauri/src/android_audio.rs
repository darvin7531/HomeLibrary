//! Android Media3 service bridge. Native positions reach the same Rust Runtime
//! without depending on WebView timers or Activity visibility.
use super::{CommandResult,blocking,handle,err};
use crate::{android_audio_checkpoint::Active,audio_controls,audio_group::{self,GroupCursor}};
use std::time::Instant;
use serde::{Deserialize,Serialize};
use std::sync::Mutex;
use tauri::{AppHandle,Manager};
use uuid::Uuid;

static ACTIVE:Mutex<Option<Active>>=Mutex::new(None);
// Serialize command lifecycles, but never hold ACTIVE while calling Kotlin:
// a native checkpoint callback can arrive concurrently.
static COMMAND:Mutex<()>=Mutex::new(());
struct AndroidAudio(tauri::plugin::PluginHandle<tauri::Wry>);
pub(super) fn init()->tauri::plugin::TauriPlugin<tauri::Wry>{
 tauri::plugin::Builder::new("native-audio").setup(|app,api|{
  let handle=api.register_android_plugin("ru.vernoda.homelibrary.nativeaudio","AudioPlugin")?;
  app.manage(AndroidAudio(handle));Ok(())
 }).build()
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
struct Open<'a>{path:&'a str,title:&'a str,token:&'a str,position:u64,has_next:bool,speed_percent:u64,sleep_remaining_ms:Option<u64>}
#[derive(Serialize)]
struct Control<'a>{action:&'a str,position:u64}
#[derive(Deserialize)]
struct Native{token:String,sequence:u64,position_ms:Option<u64>,duration_ms:Option<u64>,playing:bool,ended:bool,error:Option<String>,speed_percent:u64,sleep_remaining_ms:Option<u64>}
#[derive(Serialize)]
pub(super) struct AudioStatus{id:String,title:String,position_ms:u64,duration_ms:Option<u64>,playing:bool,ended:bool,speed_percent:u64,sleep_remaining_ms:Option<u64>,group:Option<GroupCursor>}

fn checkpoint(token:&str,sequence:u64,position:u64,duration:u64)->CommandResult<()>{
 let mut slot=ACTIVE.lock().map_err(|_|"audio checkpoint state unavailable")?;
 slot.as_mut().ok_or("obsolete audio selection")?.apply(token,sequence,position,duration)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_ru_vernoda_homelibrary_nativeaudio_AudioCheckpoint_save(
 mut env:jni::JNIEnv<'_>,_:jni::objects::JObject<'_>,token:jni::objects::JString<'_>,
 sequence:jni::sys::jlong,position:jni::sys::jlong,duration:jni::sys::jlong
)->jni::sys::jboolean{
 if sequence<=0||position<0||duration<=0{return jni::sys::JNI_FALSE;}
 let Ok(s)=env.get_string(&token)else{return jni::sys::JNI_FALSE;};
 let token:String=s.into();
 if checkpoint(&token,sequence as u64,position as u64,duration as u64).is_ok(){jni::sys::JNI_TRUE}else{jni::sys::JNI_FALSE}
}

// Separate observation sequence, never used to advance a checkpoint.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ru_vernoda_homelibrary_nativeaudio_AudioCheckpoint_observe(
 mut env:jni::JNIEnv<'_>,_:jni::objects::JObject<'_>,token:jni::objects::JString<'_>,
 sequence:jni::sys::jlong,start:jni::sys::jlong,end:jni::sys::jlong,duration:jni::sys::jlong,elapsed:jni::sys::jlong,speed:jni::sys::jlong
)->jni::sys::jboolean{
 if sequence<=0||start<0||end<=start||duration<=0||elapsed<=0||speed<=0{return jni::sys::JNI_FALSE;}
 let Ok(s)=env.get_string(&token)else{return jni::sys::JNI_FALSE;};let token:String=s.into();
 let Ok(mut slot)=ACTIVE.lock()else{return jni::sys::JNI_FALSE;};
 let Some(a)=slot.as_mut()else{return jni::sys::JNI_FALSE;};
 let interval=homelibrary_core::activity::PlayedInterval{start:start as u64,end:end as u64,elapsed_ms:elapsed as u64,speed_percent:speed as u64};
 if a.observe(&token,sequence as u64,duration as u64,interval).is_ok(){jni::sys::JNI_TRUE}else{jni::sys::JNI_FALSE}
}

// Called from the service's checkpoint worker, never the main looper.
// The service fences all foreground commands while the transition is active.
fn next_chapter(token:&str,sequence:u64,duration:u64)->CommandResult<[String;5]>{
 let _serial=COMMAND.lock().map_err(|_|"audio command state unavailable")?;
 let mut slot=ACTIVE.lock().map_err(|_|"audio checkpoint state unavailable")?;
 let a=slot.as_mut().filter(|a|a.token==token).ok_or("obsolete audio selection")?;
 if sequence<=a.sequence{return Err("obsolete chapter completion".into());}
 let group=a.group.clone().ok_or("no audiobook selected")?;
 a.apply(token,sequence,duration,duration)?;
 let (next,item,path)=group.next(&a.handle,a.item.id)?.ok_or("last audiobook chapter")?;
 let path=path.to_str().ok_or("non-UTF-8 audio path")?.to_owned();
 let key=Uuid::new_v4().to_string();
 let result=[path,item.title.clone(),key.clone(),item.position_ms.to_string(),next.has_next().to_string()];
 *a=Active{token:key,item,handle:a.handle.clone(),sequence:0,group:Some(next),progress:a.progress.clone(),activity:crate::audio_observation::Recorder::new(),activity_sequence:0};
 Ok(result)
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_ru_vernoda_homelibrary_nativeaudio_AudioCheckpoint_next(
 mut env:jni::JNIEnv<'_>,_:jni::objects::JObject<'_>,token:jni::objects::JString<'_>,
 sequence:jni::sys::jlong,duration:jni::sys::jlong
)->jni::sys::jobjectArray{
 use jni::objects::JObject;
 if sequence<=0||duration<=0{return std::ptr::null_mut();}
 let Ok(s)=env.get_string(&token)else{return std::ptr::null_mut();};
 let token:String=s.into();
 let result=next_chapter(&token,sequence as u64,duration as u64);
 let values=match result{Ok(values)=>values,Err(e)=>["error".into(),e,String::new(),String::new(),String::new()]};
 let Ok(array)=env.new_object_array(5,"java/lang/String",JObject::null())else{return std::ptr::null_mut();};
 for (i,value) in values.iter().enumerate(){
  let Ok(s)=env.new_string(value)else{return std::ptr::null_mut();};
  if env.set_object_array_element(&array,i as i32,s).is_err(){return std::ptr::null_mut();}
 }
 array.into_raw()
}

fn ingest(n:Native,report_error:bool)->CommandResult<AudioStatus>{
 if let (Some(p),Some(d))=(n.position_ms,n.duration_ms){checkpoint(&n.token,n.sequence,p,d)?;}
 let slot=ACTIVE.lock().map_err(|_|"audio state unavailable")?;
 let a=slot.as_ref().filter(|a|a.token==n.token).ok_or("obsolete audio session")?;
 if report_error{if let Some(e)=n.error{return Err(format!("Android audio decoder: {e}"));}}
 Ok(AudioStatus{id:a.item.id.to_string(),title:a.item.title.clone(),position_ms:a.item.position_ms,
  duration_ms:n.duration_ms,playing:n.playing,ended:n.ended,speed_percent:n.speed_percent,sleep_remaining_ms:n.sleep_remaining_ms,group:a.group.clone()})
}
/// Keep native open/close/advance serialized while a remote bookmark is
/// reviewed or applied. Require the current edition to be closed first.
pub(super) fn bookmark_guard(app:&AppHandle,id:Uuid)->CommandResult<std::sync::MutexGuard<'static,()>>{
 let guard=COMMAND.lock().map_err(|_|"audio command state unavailable")?;
 clear_if_service_gone(app)?;
 if ACTIVE.lock().map_err(|_|"audio state unavailable")?.as_ref().is_some_and(|a|a.item.id==id){
  return Err("Close the current audio player before working with remote bookmarks".into());
 }
 Ok(guard)
}
#[derive(Serialize)]
struct DurationRequest<'a>{path:&'a str}
#[derive(Deserialize)]
struct DurationReply{duration_ms:u64}
pub(super) fn bookmark_duration(app:&AppHandle,path:&std::path::Path)->CommandResult<u64>{
 let r:DurationReply=app.state::<AndroidAudio>().0.run_mobile_plugin("duration",DurationRequest{path:path.to_str().ok_or("non-UTF-8 audio path")?}).map_err(err)?;
 if r.duration_ms==0||r.duration_ms>i64::MAX as u64{return Err("Invalid audio duration".into());}
 Ok(r.duration_ms)
}
fn native_control(app:&AppHandle,action:&str,position:u64)->CommandResult<Native>{
 app.state::<AndroidAudio>().0.run_mobile_plugin("control",Control{action,position}).map_err(err)
}
#[derive(Deserialize)]
struct Availability{available:bool}
fn available(app:&AppHandle)->CommandResult<bool>{
 let value:Availability=app.state::<AndroidAudio>().0.run_mobile_plugin("availability",Control{action:"status",position:0}).map_err(err)?;
 Ok(value.available)
}
fn clear_if_service_gone(app:&AppHandle)->CommandResult<bool>{
 if available(app)?{return Ok(false);}
 // Android can terminate the service; retain the last durable checkpoint,
 // never manufacture a new decoder position or keep a stale Rust selection.
 ACTIVE.lock().map_err(|_|"audio state unavailable")?.take();
 Ok(true)
}
fn close(app:&AppHandle)->CommandResult<()>{
 if ACTIVE.lock().map_err(|_|"audio state unavailable")?.is_none(){return Ok(());}
 if clear_if_service_gone(app)?{return Ok(());}
 // An interrupted install can leave the Kotlin token behind the durable
 // cursor. Close it without accepting any obsolete position.
 let paused=native_control(app,"pause",0)?;
 let same=ACTIVE.lock().map_err(|_|"audio state unavailable")?.as_ref().is_some_and(|a|a.token==paused.token);
 if same{ingest(paused,false)?;}
 let closed=native_control(app,"close",0)?;
 if same{ingest(closed,false)?;}
 ACTIVE.lock().map_err(|_|"audio state unavailable")?.take();
 Ok(())
}
fn open_source(app:&AppHandle,h:homelibrary_core::RuntimeHandle,item:homelibrary_core::local_media::LocalMedia,path:std::path::PathBuf,group:Option<GroupCursor>,speed:u64,sleep:Option<u64>)->CommandResult<AudioStatus>{
 let token=Uuid::new_v4().to_string();
 let title=item.title.clone();let position=item.position_ms;
 let path=path.to_str().ok_or("non-UTF-8 audio path")?;
 let has_next=group.as_ref().is_some_and(GroupCursor::has_next);
 *ACTIVE.lock().map_err(|_|"audio state unavailable")?=Some(Active{token:token.clone(),item,handle:h,sequence:0,group,progress:Some(app.state::<crate::Desktop>().progress.queue()),activity:crate::audio_observation::Recorder::new(),activity_sequence:0});
 let result=app.state::<AndroidAudio>().0.run_mobile_plugin::<Native>("open",Open{path,title:&title,token:&token,position,has_next,speed_percent:speed,sleep_remaining_ms:sleep}).map_err(err)
  .and_then(|n|ingest(n,true));
 if result.is_err(){
  let _=native_control(app,"close",0);
  ACTIVE.lock().map_err(|_|"audio state unavailable")?.take();
 }
 result
}
#[tauri::command]
pub(super) async fn audio_open(app:AppHandle,id:String)->CommandResult<AudioStatus>{
 let h=handle(&app);blocking(move||{
  let _serial=COMMAND.lock().map_err(|_|"audio command state unavailable")?;
  let id=Uuid::parse_str(&id).map_err(err)?;
  close(&app)?;
  let (item,path)=crate::archive_import::audio_source(&h,id)?;
  open_source(&app,h,item,path,None,100,None)
 }).await
}
#[tauri::command]
pub(super) async fn audio_open_group(app:AppHandle,id:String,target:Option<u32>,expected_revision:Option<u64>)->CommandResult<AudioStatus>{
 let h=handle(&app);blocking(move||{
  let _serial=COMMAND.lock().map_err(|_|"audio command state unavailable")?;
  let id=Uuid::parse_str(&id).map_err(err)?;
  let same=ACTIVE.lock().map_err(|_|"audio state unavailable")?.as_ref()
   .and_then(|a|a.group.as_ref()).is_some_and(|g|g.book_id().ok()==Some(id));
  let inherited=if same&&available(&app)?{
   let n=native_control(&app,"status",0)?;
   Some((n.speed_percent,n.sleep_remaining_ms,Instant::now()))
  }else{None};
  close(&app)?;
  let (group,item,path)=audio_group::open_group(&h,id,target,expected_revision)?;
  let (speed,sleep)=inherited.map(|(speed,sleep,at)|(speed,sleep.map(|ms|ms.saturating_sub(at.elapsed().as_millis() as u64)))).unwrap_or((100,None));
  open_source(&app,h,item,path,Some(group),speed,sleep)
 }).await
}
#[tauri::command]
pub(super) async fn audio_control(app:AppHandle,action:String,position_ms:Option<u64>,value:Option<u64>,expected_id:Option<String>)->CommandResult<AudioStatus>{
 blocking(move||{
  let _serial=COMMAND.lock().map_err(|_|"audio command state unavailable")?;
  if let Some(id)=expected_id.as_deref(){
   let id=Uuid::parse_str(id).map_err(err)?;
   let slot=ACTIVE.lock().map_err(|_|"audio state unavailable")?;
   if slot.as_ref().map(|a|a.item.id)!=Some(id){return Err("audio edition changed; retry with current selection".into());}
  }
  let position=match action.as_str(){
   "seek"=>position_ms.filter(|p|*p<=i64::MAX as u64).ok_or("invalid seek position")?,
   "speed"=>audio_controls::speed(value)?,
   "sleep"=>audio_controls::sleep(value)?,
   "play"|"pause"|"status"=>0,
   _=>return Err("unknown audio action".into())
  };
  ingest(native_control(&app,&action,position)?,action!="pause")
 }).await
}
#[tauri::command]
pub(super) async fn audio_current(app:AppHandle)->CommandResult<Option<AudioStatus>>{
 blocking(move||{
  let _serial=COMMAND.lock().map_err(|_|"audio command state unavailable")?;
  if ACTIVE.lock().map_err(|_|"audio state unavailable")?.is_none(){return Ok(None);}
  if clear_if_service_gone(&app)?{return Ok(None);}
  ingest(native_control(&app,"status",0)?,true).map(Some)
 }).await
}
#[tauri::command]
pub(super) async fn audio_close(app:AppHandle)->CommandResult<()>{
 blocking(move||{
  let _serial=COMMAND.lock().map_err(|_|"audio command state unavailable")?;
  close(&app)
 }).await
}
