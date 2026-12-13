#![cfg_attr(not(target_os="android"),forbid(unsafe_code))]
use homelibrary_core::{Runtime,RuntimeConfig,RuntimeHandle};
use serde::{Deserialize,Serialize};
use std::sync::Mutex;
use tauri::{AppHandle,Manager};
use tauri_plugin_dialog::DialogExt;

#[cfg(not(target_os="android"))]
mod audio;
#[cfg(target_os="android")]
#[path="android_audio.rs"]
mod audio;
#[cfg(any(target_os="android",test))]
mod android_audio_checkpoint;
mod audio_controls;
mod audio_observation;
mod audio_group;
mod audio_import;
mod embedded_chapters;
mod archive_import;
mod backup_file;
mod ebook;
mod ebook_format;
mod mobile_import;
mod pdf;
mod network;
mod tls_provision;
mod pairing;
mod auto_progress;
mod history_view;
mod reading_activity;

struct Desktop {
    root:std::path::PathBuf,
    backup:Mutex<()>,
    archive:Mutex<Option<archive_import::Session>>,
    owner: Mutex<Option<Runtime>>,
    handle: RuntimeHandle,
    #[cfg(not(target_os="android"))]
    player:Mutex<Option<audio::Player>>,
    #[cfg(not(target_os="android"))]
    audio_worker:Mutex<Option<audio::AudioWorker>>,
    ebook:Mutex<Option<ebook::Session>>,
    pdf:Mutex<Option<pdf::Session>>,
    network:Mutex<network::Network>,
    pairing:Mutex<()>,
    progress:auto_progress::AutoProgress,
}
#[derive(Serialize)]
struct BookDto { edition_id:String,title:String,hash:String,bytes:i64 }
impl From<homelibrary_core::Book> for BookDto {
    fn from(b:homelibrary_core::Book)->Self{Self{edition_id:b.edition_id,title:b.title,hash:b.hash,bytes:b.bytes}}
}
#[derive(Serialize,Deserialize)]
struct Cursor {title:String,edition_id:String}
#[derive(Serialize)]
struct Page {books:Vec<BookDto>,next_after:Option<Cursor>}
#[derive(Serialize)]
struct Position {byte_offset:i64,revision:i64}
impl From<homelibrary_core::Checkpoint> for Position{
    fn from(p:homelibrary_core::Checkpoint)->Self{Self{byte_offset:p.byte_offset,revision:p.revision}}
}
#[derive(Serialize)]
struct OpenBook {text:String,position:Position}
type CommandResult<T>=Result<T,String>;
fn handle(app:&AppHandle)->RuntimeHandle{app.state::<Desktop>().handle.clone()}
async fn blocking<T:Send+'static>(f:impl FnOnce()->CommandResult<T>+Send+'static)->CommandResult<T>{
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e|e.to_string())?
}
fn err(e:impl std::fmt::Display)->String{e.to_string()}

#[tauri::command]
async fn catalog_page(app:AppHandle,after:Option<Cursor>,query:Option<String>)->CommandResult<Page>{
    let h=handle(&app);
    blocking(move||{
        let after=after.map(|c|homelibrary_core::BookCursor{title:c.title,edition_id:c.edition_id});
        let p=match query{Some(q)=>h.search_txt_page(q,after,64),None=>h.list_page(after,64)}.map_err(err)?.wait().map_err(err)?;
        Ok(Page{books:p.books.into_iter().map(Into::into).collect(),next_after:p.next_after.map(|c|Cursor{title:c.title,edition_id:c.edition_id})})
    }).await
}

// No arbitrary source-path IPC. Only the native local file picker selects input.
#[cfg(not(target_os="android"))]
#[tauri::command]
async fn import_txt(app:AppHandle)->CommandResult<Option<BookDto>>{
    let h=handle(&app);
    blocking(move||{
        let chosen=app.dialog().file().add_filter("TXT",&["txt"]).blocking_pick_file();
        let Some(chosen)=chosen else{return Ok(None);};
        let path=chosen.into_path().map_err(err)?;
        Ok(Some(h.import_txt(path).map_err(err)?.wait().map_err(err)?.into()))
    }).await
}
#[tauri::command]
async fn open_txt(app:AppHandle,edition_id:String)->CommandResult<OpenBook>{
    let h=handle(&app);
    blocking(move||{
        let text=archive_import::read_text(&h,&edition_id)?;
        let position=h.resume(edition_id).map_err(err)?.wait().map_err(err)?.into();
        Ok(OpenBook{text,position})
    }).await
}
#[tauri::command]
async fn save_position(app:AppHandle,edition_id:String,byte_offset:i64,expected_revision:i64)->CommandResult<Position>{
    let h=handle(&app);
    blocking(move||{
        let saved=h.save_checkpoint(edition_id.clone(),byte_offset,expected_revision).map_err(err)?.wait().map_err(err)?;
        if saved.revision!=expected_revision{
            if let Ok(id)=uuid::Uuid::parse_str(&edition_id){app.state::<Desktop>().progress.enqueue(id,homelibrary_core::ProgressIntent::Txt{revision:saved.revision});}
        }
        Ok(saved.into())
    }).await
}
#[derive(Serialize)]
struct MediaDto{id:String,title:String,format:String,bytes:u64,position_ms:u64,audio:bool}
impl From<homelibrary_core::local_media::LocalMedia> for MediaDto{
 fn from(m:homelibrary_core::local_media::LocalMedia)->Self{Self{id:m.id.to_string(),title:m.title,format:m.format.extension().into(),bytes:m.bytes,position_ms:m.position_ms,audio:m.format.is_audio()}}
}
#[derive(Serialize)]
struct MediaPage{items:Vec<MediaDto>,next:Option<String>}
#[tauri::command]
async fn media_page(app:AppHandle,after:Option<String>,query:Option<String>)->CommandResult<MediaPage>{
 let h=handle(&app);blocking(move||{
  let cursor=after.map(|s|uuid::Uuid::parse_str(&s).map_err(err)).transpose()?.unwrap_or(uuid::Uuid::nil());
  let p=match query{Some(q)=>h.search_media_page(q,cursor,64),None=>h.local_media_page(cursor,64)}.map_err(err)?.wait().map_err(err)?;
  Ok(MediaPage{items:p.items.into_iter().map(Into::into).collect(),next:p.next.map(|id|id.to_string())})
 }).await
}
#[cfg(not(target_os="android"))]
#[tauri::command]
async fn import_media(app:AppHandle)->CommandResult<Option<MediaDto>>{
 let h=handle(&app);blocking(move||{
  let picked=app.dialog().file().add_filter("Книги и аудио",&["epub","fb2","pdf","mp3","m4b","ogg","flac","wav","m4a"]).blocking_pick_file();
  let Some(picked)=picked else{return Ok(None);};
  let path=picked.into_path().map_err(err)?;
  Ok(Some(h.import_local_media(path).map_err(err)?.wait().map_err(err)?.into()))
 }).await
}
#[tauri::command]
async fn import_audio_batch(app:AppHandle)->CommandResult<Option<audio_import::Batch>>{
 let h=handle(&app);blocking(move||{
  let Some(picked)=app.dialog().file().add_filter("Аудиофайлы",audio_import::AUDIO_EXTENSIONS).blocking_pick_files()else{return Ok(None);};
  if picked.is_empty(){return Ok(None);}
  if picked.len()>audio_import::MAX_BATCH{return Err("select at most 128 audio files per import".into());}
  #[cfg(not(target_os="android"))]
  {
   let selected=picked.into_iter().map(|p|{
    let path=p.into_path().map_err(err);
    let name=path.as_ref().ok().and_then(|p|p.file_name()).and_then(|n|n.to_str()).unwrap_or("invalid").to_owned();
    (name,path)
   }).collect();
   audio_import::import_batch(&h,selected,|h,name,path|audio_import::import_path(h,name,path?)).map(Some)
  }
  #[cfg(target_os="android")]
  {
   let selected=picked.into_iter().map(|p|{
    let name=mobile_import::display_name(&app,&p).unwrap_or_else(|_|"invalid".into());
    (name,p)
   }).collect();
   audio_import::import_batch(&h,selected,|h,name,picked|{
    let staged=mobile_import::stage_picked(&app,picked,name,false)?;
    h.import_local_media(staged.path.clone()).map_err(err)?.wait().map_err(err)
   }).map(Some)
  }
 }).await
}
// One private staged archive per process. Serialize picker/commit/cancel on
// blocking workers; no arbitrary paths or extracted bytes cross frontend IPC.
#[tauri::command]
async fn preview_zip_archive(app:AppHandle)->CommandResult<Option<archive_import::ArchivePreview>>{
 blocking(move||{
  let state=app.state::<Desktop>();let mut slot=state.archive.lock().map_err(|_|"archive review unavailable")?;
  // Release previous staging first, even if the new picker is cancelled.
  slot.take();
  let Some(picked)=app.dialog().file().add_filter("ZIP / FB2.ZIP",&["zip"]).blocking_pick_file()else{return Ok(None);};
  #[cfg(not(target_os="android"))]
  let (staged,title)={
   let path=picked.into_path().map_err(err)?;
   let title=path.file_stem().and_then(|n|n.to_str()).filter(|n|!n.is_empty()&&n.len()<=1024&&!n.chars().any(char::is_control)).ok_or("Invalid archive title")?.to_owned();
   if !path.extension().and_then(|e|e.to_str()).is_some_and(|e|e.eq_ignore_ascii_case("zip")){return Err("Expected ZIP archive".into());}
   let file=std::fs::File::open(path).map_err(err)?;
   let meta=file.metadata().map_err(err)?;
   if !meta.is_file()||!(22..=archive_import::MAX_ARCHIVE).contains(&meta.len()){return Err("ZIP file size or type not supported".into());}
   let parent=app.path().app_cache_dir().map_err(err)?.join("imports");
   // Snapshot reviewed bytes so changes to the picked path cannot substitute
   // members between preview and commit. Fixed name, not user path.
   (mobile_import::stage_bounded(&parent,std::path::Path::new("archive.zip"),archive_import::MAX_ARCHIVE,file)?,title)
  };
  #[cfg(target_os="android")]
  let (staged,title)=mobile_import::stage_archive(&app,picked)?;
  let session=archive_import::Session::open(staged,title)?;
  let preview=session.preview();*slot=Some(session);Ok(Some(preview))
 }).await
}
#[tauri::command]
async fn commit_zip_archive(app:AppHandle,token:String,indices:Vec<usize>,retain:bool,archive_only:bool)->CommandResult<archive_import::ArchiveImport>{
 if archive_only&&!retain{return Err("archive-only mode requires source retention".into());}
 let h=handle(&app);blocking(move||{
  let parent=app.path().app_cache_dir().map_err(err)?.join("archive-imports");
  std::fs::create_dir_all(&parent).map_err(err)?;
  let state=app.state::<Desktop>();let mut slot=state.archive.lock().map_err(|_|"archive review unavailable")?;
  let selected=slot.as_ref().ok_or("No archive selected")?.selection(&token,&indices)?;
  // Invalid requests leave review intact; a valid commit consumes it.
  let session=slot.take().ok_or("No archive selected")?;
  session.commit(&h,&parent,selected,retain,archive_only)
 }).await
}
#[tauri::command]
async fn cancel_zip_archive(app:AppHandle,token:String)->CommandResult<()>{
 blocking(move||{
  let state=app.state::<Desktop>();let mut slot=state.archive.lock().map_err(|_|"archive review unavailable")?;
  if slot.as_ref().is_some_and(|s|s.matches(&token)){slot.take();}
  Ok(())
 }).await
}
#[tauri::command]
async fn audio_chapters(app:AppHandle,id:String)->CommandResult<embedded_chapters::EmbeddedChapters>{
 let h=handle(&app);blocking(move||{
  let id=uuid::Uuid::parse_str(&id).map_err(err)?;
  embedded_chapters::for_edition(&h,id)
 }).await
}
#[derive(Serialize)]
struct AudiobookDto{id:String,title:String,chapters:Vec<MediaDto>,current:u32,revision:u64}
impl From<homelibrary_core::local_media::Audiobook> for AudiobookDto{
 fn from(b:homelibrary_core::local_media::Audiobook)->Self{Self{id:b.id.to_string(),title:b.title,chapters:b.chapters.into_iter().map(Into::into).collect(),current:b.current,revision:b.revision}}
}
#[derive(Serialize)]
struct AudiobookPageDto{items:Vec<AudiobookDto>,next:Option<String>}
#[tauri::command]
async fn audiobook_create(app:AppHandle,title:String,chapters:Vec<String>)->CommandResult<AudiobookDto>{
 if !(2..=homelibrary_core::local_media::MAX_AUDIO_CHAPTERS).contains(&chapters.len()){return Err("invalid chapter count".into());}
 let h=handle(&app);blocking(move||{
  let ids=chapters.iter().map(|s|uuid::Uuid::parse_str(s).map_err(err)).collect::<CommandResult<Vec<_>>>()?;
  Ok(h.create_audiobook(title,ids).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[tauri::command]
async fn audiobook_page(app:AppHandle,after:Option<String>,query:Option<String>)->CommandResult<AudiobookPageDto>{
 let h=handle(&app);blocking(move||{
  let cursor=after.map(|s|uuid::Uuid::parse_str(&s).map_err(err)).transpose()?.unwrap_or(uuid::Uuid::nil());
  let p=match query{Some(q)=>h.search_audiobook_page(q,cursor,8),None=>h.audiobook_page(cursor,8)}.map_err(err)?.wait().map_err(err)?;
  Ok(AudiobookPageDto{items:p.items.into_iter().map(Into::into).collect(),next:p.next.map(|id|id.to_string())})
 }).await
}
#[tauri::command]
async fn audiobook_get(app:AppHandle,id:String)->CommandResult<AudiobookDto>{
 let h=handle(&app);blocking(move||{
  let id=uuid::Uuid::parse_str(&id).map_err(err)?;
  Ok(h.audiobook(id).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[tauri::command]
async fn audiobook_select(app:AppHandle,id:String,current:u32,expected_revision:u64)->CommandResult<AudiobookDto>{
 let h=handle(&app);blocking(move||{
  let id=uuid::Uuid::parse_str(&id).map_err(err)?;
  Ok(h.select_audiobook_chapter(id,current,expected_revision).map_err(err)?.wait().map_err(err)?.into())
 }).await
}

#[derive(Serialize,Deserialize)]
struct SeriesDto{series:String,volume:Option<u32>,revision:u64}
impl From<homelibrary_core::local_media::MediaSeries> for SeriesDto{
 fn from(s:homelibrary_core::local_media::MediaSeries)->Self{Self{series:s.series,volume:s.volume,revision:s.revision}}
}
fn series_kind(kind:&str)->CommandResult<homelibrary_core::local_media::SeriesKind>{
 use homelibrary_core::local_media::SeriesKind;
 match kind{"media"=>Ok(SeriesKind::Media),"txt"=>Ok(SeriesKind::Txt),"audiobook"=>Ok(SeriesKind::Audiobook),_=>Err("Unknown catalogue identity kind".into())}
}
#[derive(Serialize,Deserialize)]
struct CollectionMemberDto{kind:String,id:String}
#[derive(Serialize)]
struct CollectionDto{id:String,name:String,revision:u64,members:Vec<CollectionMemberDto>}
impl From<homelibrary_core::local_media::Collection> for CollectionDto{
 fn from(c:homelibrary_core::local_media::Collection)->Self{
  use homelibrary_core::local_media::SeriesKind;
  Self{id:c.id.to_string(),name:c.name,revision:c.revision,members:c.members.into_iter().map(|m|CollectionMemberDto{
   kind:match m.kind{SeriesKind::Txt=>"txt",SeriesKind::Media=>"media",SeriesKind::Audiobook=>"audiobook"}.into(),id:m.id.to_string()
  }).collect()}
 }
}
#[tauri::command]
async fn collections(app:AppHandle)->CommandResult<Vec<CollectionDto>>{
 let h=handle(&app);blocking(move||Ok(h.collections().map_err(err)?.wait().map_err(err)?.into_iter().map(Into::into).collect())).await
}
#[tauri::command]
async fn create_collection(app:AppHandle,name:String)->CommandResult<CollectionDto>{
 let h=handle(&app);blocking(move||Ok(h.create_collection(name).map_err(err)?.wait().map_err(err)?.into())).await
}
#[tauri::command]
async fn rename_collection(app:AppHandle,id:String,name:String,expected_revision:u64)->CommandResult<CollectionDto>{
 let h=handle(&app);blocking(move||Ok(h.rename_collection(uuid::Uuid::parse_str(&id).map_err(err)?,name,expected_revision).map_err(err)?.wait().map_err(err)?.into())).await
}
#[tauri::command]
async fn set_collection_member(app:AppHandle,id:String,member:CollectionMemberDto,present:bool,expected_revision:u64)->CommandResult<CollectionDto>{
 let h=handle(&app);blocking(move||{
  let m=homelibrary_core::local_media::CollectionMember{kind:series_kind(&member.kind)?,id:uuid::Uuid::parse_str(&member.id).map_err(err)?};
  Ok(h.set_collection_member(uuid::Uuid::parse_str(&id).map_err(err)?,m,present,expected_revision).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[tauri::command]
async fn delete_collection(app:AppHandle,id:String,expected_revision:u64)->CommandResult<()>{
 let h=handle(&app);blocking(move||h.delete_collection(uuid::Uuid::parse_str(&id).map_err(err)?,expected_revision).map_err(err)?.wait().map_err(err)).await
}
#[derive(Serialize,Deserialize)]
struct TagsDto{tags:Vec<String>,revision:u64}
impl From<homelibrary_core::local_media::CatalogTags> for TagsDto{
 fn from(t:homelibrary_core::local_media::CatalogTags)->Self{Self{tags:t.tags,revision:t.revision}}
}
#[tauri::command]
async fn catalog_tags(app:AppHandle,kind:String,id:String)->CommandResult<TagsDto>{
 let h=handle(&app);blocking(move||{
  let id=uuid::Uuid::parse_str(&id).map_err(err)?;
  Ok(h.catalog_tags(series_kind(&kind)?,id).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[tauri::command]
async fn save_catalog_tags(app:AppHandle,kind:String,id:String,tags:TagsDto)->CommandResult<TagsDto>{
 let h=handle(&app);blocking(move||{
  let id=uuid::Uuid::parse_str(&id).map_err(err)?;
  let t=homelibrary_core::local_media::CatalogTags{tags:tags.tags,revision:tags.revision};
  Ok(h.save_catalog_tags(series_kind(&kind)?,id,t).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[tauri::command]
async fn catalog_series(app:AppHandle,kind:String,id:String)->CommandResult<SeriesDto>{
 let h=handle(&app);blocking(move||{
  let id=uuid::Uuid::parse_str(&id).map_err(err)?;
  Ok(h.catalog_series(series_kind(&kind)?,id).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[tauri::command]
async fn save_catalog_series(app:AppHandle,kind:String,id:String,series:SeriesDto)->CommandResult<SeriesDto>{
 let h=handle(&app);blocking(move||{
  let id=uuid::Uuid::parse_str(&id).map_err(err)?;
  let s=homelibrary_core::local_media::MediaSeries{series:series.series,volume:series.volume,revision:series.revision};
  Ok(h.save_catalog_series(series_kind(&kind)?,id,s).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[tauri::command]
async fn media_series(app:AppHandle,id:String)->CommandResult<SeriesDto>{
 let h=handle(&app);blocking(move||{
  let id=uuid::Uuid::parse_str(&id).map_err(err)?;
  Ok(h.local_media_series(id).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[tauri::command]
async fn save_media_series(app:AppHandle,id:String,series:SeriesDto)->CommandResult<SeriesDto>{
 let h=handle(&app);blocking(move||{
  let id=uuid::Uuid::parse_str(&id).map_err(err)?;
  let s=homelibrary_core::local_media::MediaSeries{series:series.series,volume:series.volume,revision:series.revision};
  Ok(h.save_local_media_series(id,s).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[derive(Serialize,Deserialize)]
struct MetadataDto{title:String,author:String,description:String,revision:u64}
impl From<homelibrary_core::local_media::MediaMetadata> for MetadataDto{
 fn from(m:homelibrary_core::local_media::MediaMetadata)->Self{Self{title:m.title,author:m.author,description:m.description,revision:m.revision}}
}
#[tauri::command]
async fn media_metadata(app:AppHandle,id:String)->CommandResult<MetadataDto>{
 let h=handle(&app);blocking(move||{
  let id=uuid::Uuid::parse_str(&id).map_err(err)?;
  Ok(h.local_media_metadata(id).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[tauri::command]
async fn save_media_metadata(app:AppHandle,id:String,metadata:MetadataDto)->CommandResult<MetadataDto>{
 let h=handle(&app);blocking(move||{
  let id=uuid::Uuid::parse_str(&id).map_err(err)?;
  let m=homelibrary_core::local_media::MediaMetadata{title:metadata.title,author:metadata.author,description:metadata.description,revision:metadata.revision};
  Ok(h.save_local_media_metadata(id,m).map_err(err)?.wait().map_err(err)?.into())
 }).await
}
#[derive(Serialize)]
struct LocalIdentity{library_id:String,profile_id:String,origin_id:String}
#[tauri::command]
async fn local_identity(app:AppHandle)->CommandResult<LocalIdentity>{
 let h=handle(&app);blocking(move||{
  let i=h.identity().map_err(err)?.wait().map_err(err)?;
  Ok(LocalIdentity{library_id:i.library_id,profile_id:i.profile_id,origin_id:i.origin_id})
 }).await
}
#[derive(Serialize)]
struct PlatformCapabilities{android:bool,audio:bool,pdf:bool,sharing:bool}
#[tauri::command]
fn platform_capabilities()->PlatformCapabilities{
    let android=cfg!(target_os="android");
    PlatformCapabilities{android,audio:true,pdf:true,sharing:true}
}
#[cfg(target_os="android")]
#[tauri::command]
async fn import_txt(app:AppHandle)->CommandResult<Option<BookDto>>{
    let h=handle(&app);blocking(move||{
        let Some(staged)=mobile_import::pick(&app,true)?else{return Ok(None);};
        Ok(Some(h.import_txt(staged.path.clone()).map_err(err)?.wait().map_err(err)?.into()))
    }).await
}
#[cfg(target_os="android")]
#[tauri::command]
async fn import_media(app:AppHandle)->CommandResult<Option<MediaDto>>{
    let h=handle(&app);blocking(move||{
        let Some(staged)=mobile_import::pick(&app,false)?else{return Ok(None);};
        Ok(Some(h.import_local_media(staged.path.clone()).map_err(err)?.wait().map_err(err)?.into()))
    }).await
}

#[cfg(not(target_os="android"))]
pub fn run(){
    let app=tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app|{
            let root=backup_file::active_root(&app.path().app_data_dir()?).map_err(std::io::Error::other)?;
            let owner=Runtime::start(root.clone(),RuntimeConfig::default())?;
            let handle=owner.handle();
            let progress=auto_progress::AutoProgress::start(handle.clone())?;
            app.manage(Desktop{root,backup:Mutex::new(()),archive:Mutex::new(None),owner:Mutex::new(Some(owner)),handle,player:Mutex::new(None),audio_worker:Mutex::new(None),ebook:Mutex::new(None),pdf:Mutex::new(None),network:Mutex::new(network::Network::default()),pairing:Mutex::new(()),progress});
            let worker=audio::AudioWorker::start(app.handle().clone()).map_err(std::io::Error::other)?;
            *app.state::<Desktop>().audio_worker.lock().unwrap_or_else(|e|e.into_inner())=Some(worker);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![backup_file::backup_export,backup_file::backup_restore,backup_file::backup_libraries,backup_file::backup_select_library,platform_capabilities,history_view::history_scopes,history_view::history_page,reading_activity::activity_start,reading_activity::activity_record,reading_activity::activity_page,reading_activity::audio_activity_page,reading_activity::document_activity_page,ebook::record_ebook_activity,pdf::record_pdf_activity,ebook::restart_ebook_activity,pdf::restart_pdf_activity,catalog_page,import_txt,open_txt,save_position,media_page,import_media,import_audio_batch,preview_zip_archive,commit_zip_archive,cancel_zip_archive,audio_chapters,audiobook_create,audiobook_page,audiobook_get,audiobook_select,audio::audio_open,audio::audio_open_group,audio::audio_control,audio::audio_close,audio::audio_current,ebook::open_ebook,ebook::save_ebook_position,ebook::close_ebook,pdf::open_pdf,pdf::pdf_page,pdf::close_pdf,media_metadata,save_media_metadata,media_series,save_media_series,catalog_series,save_catalog_series,catalog_tags,save_catalog_tags,collections,create_collection,rename_collection,set_collection_member,delete_collection,local_identity,network::network_status,network::network_load,network::network_listen,network::network_sync,network::network_stop,network::network_tls_offer,network::network_listen_auto,network::network_sync_auto,pairing::pairing_status,pairing::pairing_owner,pairing::pairing_guest,pairing::pairing_approve,pairing::pairing_join,pairing::pairing_connect,pairing::shared_publish,pairing::shared_catalog,pairing::shared_attach,pairing::shared_publish_txt,pairing::shared_attach_txt,pairing::shared_txt_bookmarks,pairing::shared_publish_bookmark,pairing::shared_apply_bookmark,pairing::shared_media_review,pairing::shared_media_publish_bookmark,pairing::shared_media_apply_bookmark,pairing::shared_metadata_review,pairing::shared_metadata_save,pairing::shared_metadata_apply,auto_progress::auto_progress_status,auto_progress::auto_progress_set])
        .build(tauri::generate_context!()).expect("HomeLibrary startup failed");
    app.run(|app,event|{
        if let tauri::RunEvent::Exit=event{
            let state=app.state::<Desktop>();
            if let Some(mut worker)=state.audio_worker.lock().unwrap_or_else(|e|e.into_inner()).take(){worker.shutdown();}
            if let Some(mut player)=state.player.lock().unwrap_or_else(|e|e.into_inner()).take(){
                if let Err(e)=player.save(&state.handle){eprintln!("Audio checkpoint: {e}");}
            }
            state.progress.shutdown();
            if let Err(e)=state.network.lock().unwrap_or_else(|e|e.into_inner()).shutdown(){eprintln!("LAN shutdown: {e}");}
            let owner=state.owner.lock().unwrap_or_else(|e|e.into_inner()).take();
            if let Some(owner)=owner{
                if let Err(e)=owner.shutdown(){eprintln!("HomeLibrary shutdown: {e}");}
            }
        }
    });
}

#[cfg(target_os="android")]
#[tauri::mobile_entry_point]
pub fn run(){
    let app=tauri::Builder::default()
        .plugin(tauri_plugin_fs::init())
        .plugin(pdf::init())
        .plugin(audio::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app|{
            // App-private durable data, not Android cache or shared storage.
            let root=backup_file::active_root(&app.path().app_data_dir()?).map_err(std::io::Error::other)?;
            let owner=Runtime::start(root.clone(),RuntimeConfig::default())?;
            let handle=owner.handle();
            let progress=auto_progress::AutoProgress::start(handle.clone())?;
            app.manage(Desktop{root,backup:Mutex::new(()),archive:Mutex::new(None),owner:Mutex::new(Some(owner)),handle,ebook:Mutex::new(None),pdf:Mutex::new(None),network:Mutex::new(network::Network::default()),pairing:Mutex::new(()),progress});
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![backup_file::backup_export,backup_file::backup_restore,backup_file::backup_libraries,backup_file::backup_select_library,platform_capabilities,history_view::history_scopes,history_view::history_page,reading_activity::activity_start,reading_activity::activity_record,reading_activity::activity_page,reading_activity::audio_activity_page,reading_activity::document_activity_page,ebook::record_ebook_activity,pdf::record_pdf_activity,ebook::restart_ebook_activity,pdf::restart_pdf_activity,catalog_page,import_txt,open_txt,save_position,media_page,import_media,import_audio_batch,preview_zip_archive,commit_zip_archive,cancel_zip_archive,audio_chapters,audiobook_create,audiobook_page,audiobook_get,audiobook_select,audio::audio_open,audio::audio_open_group,audio::audio_control,audio::audio_close,audio::audio_current,ebook::open_ebook,ebook::save_ebook_position,ebook::close_ebook,pdf::open_pdf,pdf::pdf_page,pdf::close_pdf,media_metadata,save_media_metadata,media_series,save_media_series,catalog_series,save_catalog_series,catalog_tags,save_catalog_tags,collections,create_collection,rename_collection,set_collection_member,delete_collection,local_identity,network::network_status,network::network_tls_offer,network::network_listen_auto,network::network_sync_auto,network::network_stop,pairing::pairing_status,pairing::pairing_owner,pairing::pairing_guest,pairing::pairing_approve,pairing::pairing_join,pairing::pairing_connect,pairing::shared_publish,pairing::shared_catalog,pairing::shared_attach,pairing::shared_publish_txt,pairing::shared_attach_txt,pairing::shared_txt_bookmarks,pairing::shared_publish_bookmark,pairing::shared_apply_bookmark,pairing::shared_media_review,pairing::shared_media_publish_bookmark,pairing::shared_media_apply_bookmark,pairing::shared_metadata_review,pairing::shared_metadata_save,pairing::shared_metadata_apply,auto_progress::auto_progress_status,auto_progress::auto_progress_set])
        .build(tauri::generate_context!()).expect("HomeLibrary Android startup failed");
    app.run(|app,event|{
        // Activity recreation is not an explicit application Exit. The
        // process-owned state must not create another Runtime per command.
        if let tauri::RunEvent::Exit=event{
            let state=app.state::<Desktop>();
            state.progress.shutdown();
            if let Err(e)=state.network.lock().unwrap_or_else(|e|e.into_inner()).shutdown(){eprintln!("LAN shutdown: {e}");}
            let owner=state.owner.lock().unwrap_or_else(|e|e.into_inner()).take();
            if let Some(owner)=owner{if let Err(e)=owner.shutdown(){eprintln!("HomeLibrary shutdown: {e}");}}
        }
    });
}
