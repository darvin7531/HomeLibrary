//! Android Media3 service bridge. Native positions reach the same Rust Runtime
//! without depending on WebView timers or Activity visibility.
use super::{CommandResult,blocking,handle,err};
use crate::{android_audio_checkpoint::Active,audio_controls};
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
struct Open<'a>{path:&'a str,title:&'a str,token:&'a str,position:u64}
#[derive(Serialize)]
struct Control<'a>{action:&'a str,position:u64}
#[derive(Deserialize)]
struct Native{token:String,sequence:u64,position_ms:Option<u64>,duration_ms:Option<u64>,playing:bool,ended:bool,error:Option<String>,speed_percent:u64,sleep_remaining_ms:Option<u64>}
#[derive(Serialize)]
pub(super) struct AudioStatus{id:String,title:String,position_ms:u64,duration_ms:Option<u64>,playing:bool,ended:bool,speed_percent:u64,sleep_remaining_ms:Option<u64>}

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

fn ingest(n:Native,report_error:bool)->CommandResult<AudioStatus>{
 if let (Some(p),Some(d))=(n.position_ms,n.duration_ms){checkpoint(&n.token,n.sequence,p,d)?;}
 let slot=ACTIVE.lock().map_err(|_|"audio state unavailable")?;
 let a=slot.as_ref().filter(|a|a.token==n.token).ok_or("obsolete audio session")?;
 if report_error{if let Some(e)=n.error{return Err(format!("Android audio decoder: {e}"));}}
 Ok(AudioStatus{id:a.item.id.to_string(),title:a.item.title.clone(),position_ms:a.item.position_ms,
  duration_ms:n.duration_ms,playing:n.playing,ended:n.ended,speed_percent:n.speed_percent,sleep_remaining_ms:n.sleep_remaining_ms})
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
 // Commit the paused exact decoder sample before discarding the selection.
 ingest(native_control(app,"pause",0)?,false)?;
 ingest(native_control(app,"close",0)?,false)?;
 ACTIVE.lock().map_err(|_|"audio state unavailable")?.take();
 Ok(())
}
#[tauri::command]
pub(super) async fn audio_open(app:AppHandle,id:String)->CommandResult<AudioStatus>{
 let h=handle(&app);blocking(move||{
  let _serial=COMMAND.lock().map_err(|_|"audio command state unavailable")?;
  let id=Uuid::parse_str(&id).map_err(err)?;
  // Close first so reopening the same edition uses the just-committed revision.
  close(&app)?;
  let (item,path)=h.local_audio_source(id).map_err(err)?.wait().map_err(err)?;
  let token=Uuid::new_v4().to_string();
  let title=item.title.clone();let position=item.position_ms;
  let path=path.to_str().ok_or("non-UTF-8 audio path")?;
  *ACTIVE.lock().map_err(|_|"audio state unavailable")?=Some(Active{token:token.clone(),item,handle:h,sequence:0});
  let result=app.state::<AndroidAudio>().0.run_mobile_plugin::<Native>("open",Open{path,title:&title,token:&token,position}).map_err(err)
   .and_then(|n|ingest(n,true));
  if result.is_err(){
   let _=native_control(&app,"close",0);
   ACTIVE.lock().map_err(|_|"audio state unavailable")?.take();
  }
  result
 }).await
}
#[tauri::command]
pub(super) async fn audio_control(app:AppHandle,action:String,position_ms:Option<u64>,value:Option<u64>)->CommandResult<AudioStatus>{
 blocking(move||{
  let _serial=COMMAND.lock().map_err(|_|"audio command state unavailable")?;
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
