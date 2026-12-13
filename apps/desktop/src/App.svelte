<script lang="ts">
  import {onMount} from 'svelte';
  import {AUDIO_SPEEDS,SLEEP_MINUTES,SKIP_SECONDS,DEFAULT_AUDIO_PREFERENCES,readAudioPreferences,writeAudioPreferences,normalizeAudioPreferences,skipTarget,type AudioPreferences} from './audio-preferences';
  import CatalogSearch from './CatalogSearch.svelte';
  import CollectionsPanel from './CollectionsPanel.svelte';
  import HistoryPanel from './HistoryPanel.svelte';
  import TxtObservation from './TxtObservation.svelte';
  import PdfObservation from './PdfObservation.svelte';
  import NetworkPanel from './NetworkPanel.svelte';
  import PairingPanel from './PairingPanel.svelte';
  import SharedCatalogPanel from './SharedCatalogPanel.svelte';
  import {client,type Book,type Cursor,type Position,type MediaItem,type AudioImportBatch,type ArchiveImport,type ArchivePreview,type Audiobook,type AudioStatus,type EmbeddedChapters,type AudioAction,type Chapter,type PdfPage,type Metadata,type MediaSeries,type SeriesKind,type CatalogTags,type LocalIdentity,type PlatformCapabilities,type BackupLibraries,type BackupReport,type TxtActivity} from './client';
  import {pageStarts,PAGE_CHARS,type PageStart} from './reader';
  import {readRecent,writeRecent,touchRecent,recentKey,type Recent} from './recent';
  import {DEFAULT_READER_SETTINGS,READER_FONTS,READER_WIDTHS,READER_SIZES,READER_SPACINGS,normalizeReaderSettings,readReaderSettings,writeReaderSettings,type ReaderSettings} from './reader-settings';
  type Reader={id:string;title:string;kind:'txt'|'ebook';bytes:number;chapters:Chapter[];text:string;pages:PageStart[];page:number;position:Position;activity?:TxtActivity};
  let platform=$state<PlatformCapabilities|null>(null);
  let books=$state<Book[]>([]);
  let cursor=$state<Cursor|null>(null);
  let media=$state<MediaItem[]>([]);
  let mediaCursor=$state<string|null>(null);
  let audiobooks=$state<Audiobook[]>([]);
  let audiobookCursor=$state<string|null>(null);
  let activeAudiobook=$state<Audiobook|null>(null);
  let audiobookTitle=$state('');
  let draftChapters=$state<MediaItem[]>([]);
  let audioBatch=$state<AudioImportBatch|null>(null);
  let archiveResult=$state<ArchiveImport|null>(null);
  let archivePreview=$state<ArchivePreview|null>(null);
  let archiveSelected=$state<number[]>([]);
  let archiveMode=$state<'copy'|'retain'|'archive'>('copy');
  let archiveFolders=$derived(Array.from(new Set(archivePreview?.members.map(m=>m.folder)??[])));
  let archiveSelectedBytes=$derived(archivePreview?.members.filter(m=>archiveSelected.includes(m.index)).reduce((sum,m)=>sum+m.bytes,0)??0);
  function importArchive(){void action(async()=>{
    // Native preview replaces the previous session even on picker cancel.
    archivePreview=null;archiveSelected=[];archiveResult=null;archiveMode='copy';
    const preview=await client.previewZipArchive();
    if(!preview)return;
    archivePreview=preview;
    // Explicit consent to import. Do not select README or mixed collections by default.
    if(preview.members.length===1)archiveSelected=[preview.members[0].index];
    notice='Выберите файлы, которые нужно добавить в библиотеку.';
  });}
  function selectArchiveMember(index:number,checked:boolean){
    archiveSelected=checked?[...new Set([...archiveSelected,index])]:archiveSelected.filter(i=>i!==index);
  }
  function selectArchiveFolder(folder:string,checked:boolean){
    const indices=archivePreview?.members.filter(m=>m.folder===folder).map(m=>m.index)??[];
    archiveSelected=checked?[...new Set([...archiveSelected,...indices])]:archiveSelected.filter(i=>!indices.includes(i));
  }
  function cancelArchive(){void action(async()=>{
    if(!archivePreview)return;
    await client.cancelZipArchive(archivePreview.token);
    archivePreview=null;archiveSelected=[];
    notice='Импорт отменён. Библиотека не изменена.';
  });}
  function commitArchive(){void action(async()=>{
    if(!archivePreview||!archiveSelected.length)return;
    const token=archivePreview.token;
    const indices=[...archiveSelected];
    const mode=archiveMode;
    // Once submitted, a review may have been consumed even if the command
    // returns an error (e.g. disk admission or lost response after a commit).
    archivePreview=null;archiveSelected=[];archiveResult=null;
    let result:ArchiveImport;
    try{
      result=await client.commitZipArchive(token,indices,mode!=='copy',mode==='archive');
    }catch(cause){
      // Token-scoped cancellation also releases a review if admission failed
      // before it was consumed. Refresh durable successes before retrying.
      try{await client.cancelZipArchive(token);}catch{/* do not hide the original error */}
      try{await load(true);}catch{/* refresh can be retried from the library */}
      throw new Error(String(cause)+' Возможны уже сохранённые файлы. Откройте ZIP заново для повторного импорта.');
    }
    archiveResult=result;
    await load(true);
    notice='Из ZIP доступно '+(result.books.length+result.media.length)+' книг и файлов; повторов '+result.duplicates+'; пропущено '+result.ignored+'; ошибок '+result.failures.length+'.';
  });}
  function reviewArchiveAudio(folder?:string){
    if(!archiveResult||busy||audioBusy)return;
    const group=folder===undefined?undefined:archiveResult.audio_folders.find(g=>g.folder===folder);
    if(folder!==undefined&&!group)return;
    const audioFiles=archiveResult.media.filter(m=>m.audio);
    // Folder order must be retained even if a duplicate appeared earlier in another folder.
    const files=group?group.ids.map(id=>audioFiles.find(m=>m.id===id)).filter((m):m is MediaItem=>m!==undefined):audioFiles;
    const seen=new Set(draftChapters.map(c=>c.id));
    const added=files.filter(c=>{if(seen.has(c.id))return false;seen.add(c.id);return true;});
    if(draftChapters.length+added.length>512){notice='В аудиокниге может быть не более 512 глав. Освободите место в черновике.';return;}
    if(!draftChapters.length&&!audiobookTitle.trim())audiobookTitle=folder?.split('/').at(-1)||archiveResult.title;
    draftChapters=[...draftChapters,...added];
    showAudiobookEditor=true;filter='audio';
    notice='Проверьте состав и порядок файлов, затем сохраните аудиокнигу.';
  }
  function importAudioBatch(){void action(async()=>{
    const result=await client.importAudioBatch();
    if(!result)return;
    audioBatch=result;
    await load(true);
    // Append only unique successful items in native natural filename order.
    const seen=new Set(draftChapters.map(c=>c.id));
    const added=result.items.filter(c=>{if(seen.has(c.id))return false;seen.add(c.id);return true;});
    const available=Math.max(0,512-draftChapters.length);
    draftChapters=[...draftChapters,...added.slice(0,available)];
    showAudiobookEditor=true;filter='audio';
    notice='Импортировано '+result.items.length+' из '+result.selected+'; повторов '+result.duplicates+'; ошибок '+result.failures.length+'.'+(added.length>available?' В черновик вошло не более 512 глав.':' Проверьте порядок глав и сохраните аудиокнигу.');
  });}
  let showAudiobookEditor=$state(false);
  let chapterPicker=$state('');
  function addChapter(id:string){
    const item=media.find(m=>m.id===id&&m.audio);
    if(item&&!draftChapters.some(c=>c.id===id)&&draftChapters.length<512)draftChapters=[...draftChapters,item];
    chapterPicker='';
  }
  function moveChapter(index:number,delta:number){
    const target=index+delta;
    if(target<0||target>=draftChapters.length)return;
    const items=[...draftChapters];[items[index],items[target]]=[items[target],items[index]];draftChapters=items;
  }
  function createAudiobook(){void action(async()=>{
    const book=await client.audiobookCreate(audiobookTitle.trim(),draftChapters.map(c=>c.id));
    audiobooks=[book,...audiobooks.filter(b=>b.id!==book.id)];
    audiobookTitle='';draftChapters=[];audioBatch=null;showAudiobookEditor=false;notice='Аудиокнига создана.';
  });}
  function moreAudiobooks(){void action(async()=>{
    const p=await client.audiobookPage(audiobookCursor);
    audiobooks=[...audiobooks,...p.items.filter(b=>!audiobooks.some(old=>old.id===b.id))];audiobookCursor=p.next;
  });}
  function openAudiobook(book:Audiobook,target?:number){
    if(audioBusy||busy||!platform?.audio)return;
    audioBusy=true;audioError='';
    void (async()=>{
      const result=await client.audioOpenGroup(book.id,target,target===undefined?undefined:book.revision);
      await updateAudioStatus(result);
      const item=activeAudiobook?.chapters[activeAudiobook.current];
      if(item)remember({kind:'media',item});
      if(audioTimer===undefined)audioTimer=setInterval(()=>{if(audio&&!audioBusy)void audioCommand('status');},2500);
    })().catch(e=>{audioError=String(e);if(!String(e).includes('Audio chapter transition in progress')){audio=null;activeAudiobook=null;}}).finally(()=>{audioBusy=false;});
  }
  let audio=$state<AudioStatus|null>(null);
  let audioBusy=$state(false);
  let embedded=$state<{id:string;data:EmbeddedChapters}|null>(null);
  let embeddedLoading=$state(false);
  let embeddedError=$state('');
  let embeddedRequest=0;
  let embeddedEdition='';
  function resetEmbedded(id:string){
    if(embeddedEdition===id)return;
    embeddedEdition=id;embeddedRequest++;embedded=null;embeddedLoading=false;embeddedError='';
  }
  async function loadEmbedded(){
    if(!audio||embeddedLoading||audioBusy)return;
    const id=audio.id;const request=++embeddedRequest;
    embeddedLoading=true;embeddedError='';
    try{
      const data=await client.audioChapters(id);
      if(request===embeddedRequest&&audio?.id===id)embedded={id,data};
    }catch(e){if(request===embeddedRequest&&audio?.id===id)embeddedError=String(e);}
    finally{if(request===embeddedRequest)embeddedLoading=false;}
  }
  let usableEmbedded=$derived(embedded&&audio&&embedded.id===audio.id&&audio.duration_ms!==null
    ?embedded.data.chapters.filter(c=>Number.isSafeInteger(c.start_ms)&&c.start_ms>=0&&c.start_ms<audio!.duration_ms!):[]);
  let currentEmbedded=$derived(audio?usableEmbedded.filter(c=>c.start_ms<=audio!.position_ms).at(-1)?.start_ms:undefined);
  function seekEmbedded(start:number){
    if(!audio||embedded?.id!==audio.id||!usableEmbedded.some(c=>c.start_ms===start))return;
    void audioCommand('seek',start);
  }
  let audioPreferences=$state<AudioPreferences>({...DEFAULT_AUDIO_PREFERENCES});
  let audioPreferencesWarning=$state('');
  function setSkip(direction:'back'|'forward',seconds:number){
    const next=normalizeAudioPreferences({...$state.snapshot(audioPreferences),[direction]:seconds});
    audioPreferences=next;
    audioPreferencesWarning=writeAudioPreferences(next)?'':'Интервал изменён только для текущего запуска: сохранение недоступно.';
  }
  function skipAudio(direction:'back'|'forward'){
    if(!audio)return;
    const target=skipTarget(audio.position_ms,audio.duration_ms,audioPreferences[direction],direction);
    if(target!==null)void audioCommand('seek',target);
  }
  let audioError=$state('');
  let audioTimer:ReturnType<typeof setInterval>|undefined;
  let filter=$state<'all'|'text'|'audio'>('all');
  let visibleMedia=$derived(media.filter(m=>(filter==='all'||(filter==='audio'?m.audio:!m.audio))));
  let reader=$state<Reader|null>(null);
  let repeatConfirm=$state(false);
  let textObserver=$state<{flushPending:()=>Promise<void>}|null>(null);
  let pdfObserver=$state<{flushPending:()=>Promise<void>}|null>(null);
  async function flushReadingHistory(){await textObserver?.flushPending();await pdfObserver?.flushPending();}
  let readerSettings=$state<ReaderSettings>({...DEFAULT_READER_SETTINGS});
  let readerSettingsWarning=$state('');
  function changeReaderSettings(patch:Partial<ReaderSettings>){
    const next=normalizeReaderSettings({...$state.snapshot(readerSettings),...patch});
    readerSettings=next;
    readerSettingsWarning=writeReaderSettings(next)?'':'Настройки применены только для текущего запуска: не удалось сохранить их на устройстве.';
  }
  function resetReaderSettings(){changeReaderSettings({...DEFAULT_READER_SETTINGS});}
  let pdf=$state<{id:string;title:string;data:PdfPage;activity:TxtActivity|null}|null>(null);
  let pdfJump=$state(1);
  let edit=$state<{id:string;kind:SeriesKind;title:string;data:Metadata|null;series:MediaSeries;tags:CatalogTags;tagDraft:string}|null>(null);
  let identity=$state<LocalIdentity|null>(null);
  function editMedia(item:MediaItem){void action(async()=>{
    const [data,series,tags]=await Promise.all([client.mediaMetadata(item.id),client.mediaSeries(item.id),client.catalogTags('media',item.id)]);
    edit={id:item.id,kind:'media',title:item.title,data,series,tags,tagDraft:tags.tags.join(', ')};
  });}
  function editSeries(kind:'txt'|'audiobook',id:string,title:string){void action(async()=>{
    const [series,tags]=await Promise.all([client.catalogSeries(kind,id),client.catalogTags(kind,id)]);
    edit={id,kind,title,data:null,series,tags,tagDraft:tags.tags.join(', ')};
  });}
  function saveMetadata(){void action(async()=>{
    if(!edit||!edit.data)return;
    const id=edit.id;const data=await client.saveMediaMetadata(id,$state.snapshot(edit.data));
    media=media.map(m=>m.id===id?{...m,title:data.title}:m);
    recents=recents.map(r=>r.kind==='media'&&r.item.id===id?{kind:'media',item:{...r.item,title:data.title}}:r);
    writeRecent(recents,recentScope);edit.data=data;notice='Метаданные сохранены.';
  });}
  function saveSeries(){void action(async()=>{
    if(!edit)return;
    const series=$state.snapshot(edit.series);
    if(series.volume!==null&&(!Number.isInteger(series.volume)||series.volume<1||series.volume>100000))throw new Error('Номер тома: целое число от 1 до 100000.');
    if(!series.series.trim()&&series.volume!==null)throw new Error('Для номера тома укажите серию.');
    edit.series=await client.saveCatalogSeries(edit.kind,edit.id,series);
    notice='Серия сохранена на этом устройстве. Повторите поиск для обновления выдачи.';
  });}
  function saveTags(){void action(async()=>{
    if(!edit)return;
    const tags=edit.tagDraft.split(',').map(t=>t.trim()).filter(Boolean);
    const saved=await client.saveCatalogTags(edit.kind,edit.id,{tags,revision:edit.tags.revision});
    edit.tags=saved;edit.tagDraft=saved.tags.join(', ');
    notice='Теги сохранены на этом устройстве. Для точного поиска введите tag:тег.';
  });}
  let collectionRefresh=$state(0);
  let collectionQuery=$state<{id:string;name:string;serial:number}|null>(null);
  function browseCollection(id:string,name:string){
    collectionQuery={id,name,serial:(collectionQuery?.serial??0)+1};
  }
  let backupLibraries=$state<BackupLibraries|null>(null);
  let backupReport=$state<BackupReport|null>(null);
  let backupSelection=$state('');
  let restoreConfirmed=$state(false);
  async function refreshBackupLibraries(){
    backupLibraries=await client.backupLibraries();
    backupSelection=backupLibraries.next;
  }
  function exportBackup(){void action(async()=>{
    const report=await client.backupExport();
    if(report){backupReport=report;notice='Резервная копия сохранена.';}
  });}
  function restoreBackup(){void action(async()=>{
    if(!restoreConfirmed)return;
    restoreConfirmed=false;
    const result=await client.backupRestore();
    if(!result)return;
    backupReport=result.report;
    await refreshBackupLibraries();
    notice='Копия восстановлена в отдельную библиотеку. Полностью закройте и снова запустите приложение, чтобы открыть её. Предыдущая библиотека сохранена.';
  });}
  function selectBackupLibrary(){void action(async()=>{
    if(!backupLibraries?.available.includes(backupSelection))return;
    await client.backupSelectLibrary(backupSelection);
    await refreshBackupLibraries();
    notice='Выбранная библиотека откроется после полного перезапуска приложения.';
  });}
  function openDevices(){void action(async()=>{
    repeatConfirm=false;
    await flushReadingHistory();
    if(reader?.kind==='ebook')await client.closeEbook(reader.id);
    if(pdf)await client.closePdf(pdf.id);
    reader=null;pdf=null;edit=null;route='devices';
    identity=await client.localIdentity();
    await refreshBackupLibraries();
  });}

  let recents=$state<Recent[]>([]);
  let recentScope='library';
  function remember(entry:Recent){recents=touchRecent(recents,entry);writeRecent(recents,recentScope);}
  function resumeRecent(entry:Recent){if(entry.kind==='txt')openBook(entry.book);else openMedia(entry.item);}
  function forgetRecent(entry:Recent){recents=recents.filter(r=>recentKey(r)!==recentKey(entry));writeRecent(recents,recentScope);}
  function goPdf(page:number){void action(async()=>{
    if(!pdf||!Number.isInteger(page)||page<1||page>pdf.data.pages)throw new Error('Неверный номер страницы');
    const data=await client.pdfPage(pdf.id,page,pdf.data.revision);
    pdf.data=data;pdfJump=data.page;
    document.getElementById('pdf-image')?.scrollIntoView({block:'start'});
  });}

  let route=$state<'home'|'library'|'devices'|'history'>('home');
  let busy=$state(false);
  let ready=$state(false);
  let error=$state('');
  let notice=$state('');
  let visible=$derived(books.filter(b=>filter!=='audio'));
  let currentText=$derived(reader ? reader.text.slice(reader.pages[reader.page].index,reader.pages[reader.page+1]?.index ?? reader.text.length) : '');
  function showError(e:unknown){error=typeof e==='string'?e:e instanceof Error?e.message:String(e);}
  async function load(reset=false){
    const p=await client.catalog(reset?null:cursor);
    books=reset?p.books:[...books,...p.books.filter(b=>!books.some(old=>old.edition_id===b.edition_id))];
    cursor=p.next_after;
    ready=true;
    if(reset){const m=await client.media(null);media=m.items;mediaCursor=m.next;const a=await client.audiobookPage(null);audiobooks=a.items;audiobookCursor=a.next;}
  }
  async function action(run:()=>Promise<void>){
    if(busy)return;
    busy=true;error='';notice='';
    try{await run();}catch(e){showError(e);}finally{busy=false;}
  }
  onMount(()=>{
    readerSettings=readReaderSettings();
    audioPreferences=readAudioPreferences();
    void action(async()=>{platform=await client.platformCapabilities();const libraries=await client.backupLibraries();recentScope=libraries.current;recents=readRecent(recentScope);await load(true);if(platform.audio){const current=await client.audioCurrent();if(current)await updateAudioStatus(current);}});
    audioTimer=setInterval(()=>{if(audio&&!audioBusy)void audioCommand('status');},2500);
    return ()=>{if(audioTimer!==undefined)clearInterval(audioTimer);};
  });
  async function audioCommand(command:AudioAction,position?:number,value?:number){
    if(audioBusy||!audio)return;
    audioBusy=true;audioError='';
    try{await updateAudioStatus(await client.audioControl(command,position,value,command==='status'?undefined:audio.id));}
    catch(e){if(!String(e).includes('Audio chapter transition in progress'))audioError=String(e);}
    finally{audioBusy=false;}
  }
  async function updateAudioStatus(result:AudioStatus){
    resetEmbedded(result.id);
    audio=result;
    const group=result.group;
    if(!group){activeAudiobook=null;return;}
    if(activeAudiobook?.id===group.id&&activeAudiobook.revision===group.revision)return;
    const book=await client.audiobookGet(group.id);
    // The native player may have advanced again while the UI was loading.
    if(audio?.group?.id!==group.id||audio.group.revision!==group.revision)return;
    if(book.revision!==group.revision)return;
    activeAudiobook=book;
    audiobooks=audiobooks.map(b=>b.id===book.id?book:b);
  }
  function closeAudio(){if(audioBusy)return;audioBusy=true;audioError='';
    void client.audioClose().then(()=>{audio=null;activeAudiobook=null;resetEmbedded('');}).catch(e=>{audioError=String(e);}).finally(()=>{audioBusy=false;});}
  function openMedia(item:MediaItem){
    repeatConfirm=false;
    if(!platform||(item.audio&&!platform.audio)||(item.format==='pdf'&&!platform.pdf)){notice='Этот формат пока не поддерживается на данной платформе.';return;}
    if(!item.audio){
      if(item.format==='epub'||item.format==='fb2'){
        void action(async()=>{
          const data=await client.openEbook(item.id);
          const pages=pageStarts(data.text,data.position.byte_offset,PAGE_CHARS,data.chapters.map(c=>c.byte_offset));
          const page=pages.findIndex(p=>p.offset===data.position.byte_offset);
          if(page<0)throw new Error('Не удалось восстановить позицию');
          reader={id:item.id,title:item.title,kind:'ebook',bytes:new TextEncoder().encode(data.text).length,chapters:data.chapters,text:data.text,pages,page,position:data.position,activity:data.activity??undefined};
          if(data.activity_error)notice='Книга открыта, история недоступна: '+data.activity_error;
          remember({kind:'media',item});
        });
      }else if(item.format==='pdf'){
        void action(async()=>{
          const data=await client.openPdf(item.id);
          pdf={id:item.id,title:item.title,data,activity:data.activity};if(data.activity_error)notice='PDF открыт, история недоступна: '+data.activity_error;pdfJump=data.page;remember({kind:'media',item});
        });
      }else{notice='Файл сохранён. Просмотр '+item.format.toUpperCase()+' будет добавлен отдельно.';}
      return;
    }
    if(audioBusy)return;
    audioBusy=true;audioError='';
    activeAudiobook=null;
    void client.audioOpen(item.id).then(result=>{
      resetEmbedded(result.id);audio=result;activeAudiobook=null;remember({kind:'media',item});
      if(audioTimer===undefined)audioTimer=setInterval(()=>{if(audio&&!audioBusy)void audioCommand('status');},2500);
    }).catch(e=>{audio=null;audioError=String(e);}).finally(()=>{audioBusy=false;});
  }
  function importMedia(){void action(async()=>{
    const m=await client.importMedia();
    if(m){await load(true);notice='Файл добавлен: '+m.title;}
  });}
  function moreMedia(){void action(async()=>{
    const m=await client.media(mediaCursor);
    media=[...media,...m.items.filter(x=>!media.some(old=>old.id===x.id))];mediaCursor=m.next;
  });}
  function time(ms:number){const s=Math.floor(ms/1000);return Math.floor(s/3600)+':'+String(Math.floor(s/60)%60).padStart(2,'0')+':'+String(s%60).padStart(2,'0');}

  function importBook(){void action(async()=>{
    const b=await client.importTxt();
    if(b){await load(true);notice='Книга добавлена: '+b.title;}
  });}
  function openBook(book:Book){void action(async()=>{
    repeatConfirm=false;
    const data=await client.openTxt(book.edition_id);
    const pages=pageStarts(data.text,data.position.byte_offset);
    const page=pages.findIndex(p=>p.offset===data.position.byte_offset);
    if(page<0)throw new Error('Не удалось восстановить позицию');
    let activity:TxtActivity|undefined;
    try{activity=await client.activityStart(book.edition_id,data.position.byte_offset,data.position.revision);}
    catch(e){notice='Книга доступна, но запись истории не началась: '+String(e);}
    reader={id:book.edition_id,title:book.title,kind:'txt',bytes:new TextEncoder().encode(data.text).length,chapters:[],text:data.text,pages,page,position:data.position,activity};
    remember({kind:'txt',book});
  });}
  function restartReading(){void action(async()=>{
    if(!repeatConfirm||(!reader&&!pdf))return;
    repeatConfirm=false;
    await flushReadingHistory();
    if(reader){
      const r=reader;
      const saved=await (r.kind==='ebook'?client.saveEbookPosition(r.id,0,r.position.revision):client.savePosition(r.id,0,r.position.revision));
      r.position=saved;r.pages=pageStarts(r.text,0,PAGE_CHARS,r.chapters.map(c=>c.byte_offset));r.page=0;r.activity=undefined;
      try{r.activity=await (r.kind==='ebook'?client.restartEbookActivity(r.id,saved.revision):client.activityStart(r.id,0,saved.revision,true));notice='Начат новый проход. Прежняя история сохранена.';}
      catch(e){notice='Позиция возвращена к началу, но новый проход не записан: '+String(e)+'. Можно повторить запуск прохода.';}
      document.getElementById('reading-text')?.scrollIntoView({block:'start'});
    }else if(pdf){
      const r=pdf;const data=await client.pdfPage(r.id,1,r.data.revision);
      r.data=data;r.activity=null;pdfJump=1;
      try{r.activity=await client.restartPdfActivity(r.id,data.revision);notice='Начат новый проход. Прежняя история сохранена.';}
      catch(e){notice='Позиция возвращена к началу, но новый проход не записан: '+String(e)+'. Можно повторить запуск прохода.';}
      document.getElementById('pdf-image')?.scrollIntoView({block:'start'});
    }
  });}
  function move(delta:number){if(reader)goTo(reader.page+delta);}
  function goTo(target:number){void action(async()=>{
    if(!reader)return;
    if(target<0||target>=reader.pages.length)return;
    const saved=await (reader.kind==='ebook'?client.saveEbookPosition(reader.id,reader.pages[target].offset,reader.position.revision):client.savePosition(reader.id,reader.pages[target].offset,reader.position.revision));
    reader.position=saved;reader.page=target;
    document.getElementById('reading-text')?.scrollIntoView({block:'start'});
  });}
  function finish(){void action(async()=>{
    if(!reader)return;
    const saved=await (reader.kind==='ebook'?client.saveEbookPosition(reader.id,reader.bytes,reader.position.revision):client.savePosition(reader.id,reader.bytes,reader.position.revision));
    reader.position=saved;
    reader.pages=pageStarts(reader.text,saved.byte_offset,PAGE_CHARS,reader.chapters.map(c=>c.byte_offset));reader.page=reader.pages.length-1;
    notice='Позиция сохранена. Книга дочитана.';
  });}
  function closeReader(next?:'home'|'library'|'history'){void action(async()=>{
    repeatConfirm=false;
    await flushReadingHistory();
    if(reader?.kind==='ebook')await client.closeEbook(reader.id);
    if(pdf)await client.closePdf(pdf.id);
    reader=null;pdf=null;edit=null;if(next){route=next;if(next!=='history')await load(true);}
  });}
  function navigate(next:'home'|'library'|'history'){closeReader(next);}
  function chapterJump(event:Event){
    const select=event.currentTarget as HTMLSelectElement;
    if(!reader||select.value==='')return;
    const target=reader.pages.findIndex(p=>p.offset===Number(select.value));if(target>=0)goTo(target);
  }
  function size(bytes:number){return bytes>=1048576?(bytes/1048576).toFixed(1)+' МиБ':Math.ceil(bytes/1024)+' КиБ';}
</script>

<div class="shell" class:mobile={platform?.android===true}>
  <aside class="sidebar">
    <div class="brand"><div class="brand-icon">H</div><div>HomeLibrary<small>Личная библиотека</small></div></div>
    <div class="nav-label">БИБЛИОТЕКА</div>
    <nav aria-label="Разделы">
      <button class:chosen={!reader&&!pdf&&route==='home'} disabled={busy} onclick={()=>navigate('home')}>Главная</button>
      <button class:chosen={!!reader||!!pdf||route==='library'} disabled={busy} onclick={()=>navigate('library')}>Книги</button>
      <button class:chosen={!reader&&!pdf&&route==='history'} disabled={busy} onclick={()=>navigate('history')}>История</button>
      <button class="planned" disabled title="В разработке">Загрузки <span>Скоро</span></button>
      <button class:chosen={route==='devices'&&!reader&&!pdf} disabled={busy} onclick={openDevices}>Устройства</button>
    </nav>
    <div class="sidebar-footer"><span class="dot"></span> Локальная библиотека<br/><small>Предварительная версия · {platform?.android?'E5':'E4'}</small></div>
  </aside>
  <main>
    <header class="topbar"><div class="eyebrow">{reader||pdf?'ЧИТАЛКА':route==='home'?'ГЛАВНАЯ':route==='devices'?'УСТРОЙСТВА':route==='history'?'ИСТОРИЯ':'МОЯ КОЛЛЕКЦИЯ'}</div>
      <div class="local-tag">Локальная библиотека</div></header>
    {#if error}<div class="message error" role="alert">{error}<button onclick={()=>error=''} aria-label="Закрыть сообщение">×</button></div>{/if}
    {#if notice}<div class="message success" role="status">{notice}</div>{/if}
    {#if pdf}
      <section class="reader pdf-reader">
        <button class="secondary" disabled={busy} onclick={()=>closeReader()}>← К библиотеке</button>
        <h1>{pdf.title}</h1>
        <div class="reader-meta">PDF · Страница {pdf.data.page} из {pdf.data.pages} · Сохранено локально</div>
        <div class="pdf-controls">
          <button class="secondary" disabled={busy||pdf.data.page<=1} onclick={()=>goPdf(pdf!.data.page-1)}>← Назад</button>
          <label>Страница <input type="number" min="1" max={pdf.data.pages} bind:value={pdfJump} disabled={busy}/></label>
          <button class="secondary" disabled={busy} onclick={()=>goPdf(pdfJump)}>Перейти</button>
          <button class="primary" disabled={busy||pdf.data.page>=pdf.data.pages} onclick={()=>goPdf(pdf!.data.page+1)}>Далее →</button>
        </div>
        <progress value={pdf.data.page} max={pdf.data.pages} aria-label="Страница PDF"></progress>
        <div class="import-actions">
          <button class="secondary" disabled={busy} onclick={()=>repeatConfirm=true}>Перечитать с начала</button>
          {#if repeatConfirm}
            <p>Текущая позиция будет возвращена к началу. При включённой публикации прогресса это изменение может передаться другим устройствам. Прежние сеансы истории сохраняются.</p>
            <button class="primary" disabled={busy} onclick={restartReading}>Начать новый проход</button>
            <button class="secondary" disabled={busy} onclick={()=>repeatConfirm=false}>Отмена</button>
          {/if}
        </div>
        {#key pdf.data.page}<img class="pdf-image" id="pdf-image" data-observed-page={pdf.data.page} src={'data:image/png;base64,'+pdf.data.png} alt={'Страница '+pdf.data.page}/>{/key}
        {#if pdf.activity}{#key pdf.activity.id}<PdfObservation bind:this={pdfObserver} session={pdf.activity} page={pdf.data.page} paused={busy} onError={message=>notice=message}/>{/key}{/if}
      </section>
    {:else if reader}
      <section class="reader">
        <button class="secondary" disabled={busy} onclick={()=>closeReader()}>← К библиотеке</button>
        <h1>{reader.title}</h1>
        <div class="reader-meta">Страница {reader.page+1} из {reader.pages.length} · {Math.floor(reader.position.byte_offset / reader.bytes*100)}% · Сохранено локально</div>
        {#if reader.chapters.length}
          <label class="chapter-select">Оглавление
            <select aria-label="Перейти к главе" disabled={busy} value={reader.chapters.filter(c=>c.byte_offset<=reader!.position.byte_offset).at(-1)?.byte_offset??''} onchange={chapterJump}>
              {#each reader.chapters as chapter (chapter.byte_offset)}
                <option value={chapter.byte_offset}>{chapter.title}</option>
              {/each}
            </select>
          </label>
        {/if}
        <progress value={reader.position.byte_offset} max={reader.bytes} aria-label="Прогресс чтения"></progress>
        <div class="import-actions">
          <button class="secondary" disabled={busy} onclick={()=>repeatConfirm=true}>Перечитать с начала</button>
          {#if repeatConfirm}
            <p>Текущая позиция будет возвращена к началу. При включённой публикации прогресса это изменение может передаться другим устройствам. Прежние сеансы истории сохраняются.</p>
            <button class="primary" disabled={busy} onclick={restartReading}>Начать новый проход</button>
            <button class="secondary" disabled={busy} onclick={()=>repeatConfirm=false}>Отмена</button>
          {/if}
        </div>
        <details class="reader-settings">
          <summary>Настройки чтения</summary>
          <div class="reader-options">
            <label>Тема
              <select value={readerSettings.theme} onchange={(e)=>changeReaderSettings({theme:e.currentTarget.value as ReaderSettings['theme']})}>
                <option value="dark">Тёмная</option><option value="light">Светлая</option><option value="sepia">Сепия</option>
              </select>
            </label>
            <label>Шрифт
              <select value={readerSettings.font} onchange={(e)=>changeReaderSettings({font:e.currentTarget.value as ReaderSettings['font']})}>
                <option value="serif">С засечками</option><option value="sans">Без засечек</option><option value="mono">Моноширинный</option>
              </select>
            </label>
            <label>Размер текста
              <select value={readerSettings.size} onchange={(e)=>changeReaderSettings({size:Number(e.currentTarget.value)})}>
                {#each READER_SIZES as size}<option value={size}>{size}</option>{/each}
              </select>
            </label>
            <label>Межстрочный интервал
              <select value={readerSettings.spacing} onchange={(e)=>changeReaderSettings({spacing:Number(e.currentTarget.value)})}>
                {#each READER_SPACINGS as spacing}<option value={spacing}>{spacing}</option>{/each}
              </select>
            </label>
            <label>Ширина текста
              <select value={readerSettings.width} onchange={(e)=>changeReaderSettings({width:e.currentTarget.value as ReaderSettings['width']})}>
                <option value="narrow">Узкая</option><option value="normal">Обычная</option><option value="wide">На всю ширину</option>
              </select>
            </label>
            <button type="button" class="secondary" onclick={resetReaderSettings}>Сбросить</button>
          </div>
          {#if readerSettingsWarning}<p role="status">{readerSettingsWarning}</p>{/if}
        </details>
        <article class="reading-text" id="reading-text" data-theme={readerSettings.theme}
          style:font-family={READER_FONTS[readerSettings.font]}
          style:font-size={readerSettings.size+'px'}
          style:line-height={String(readerSettings.spacing)}
          style:max-width={READER_WIDTHS[readerSettings.width]}>{#if reader.activity}{#key reader.activity.id}<TxtObservation bind:this={textObserver} session={reader.activity} kind={reader.kind} text={currentText} offset={reader.pages[reader.page].offset} paused={busy} onError={message=>notice=message}/>{/key}{:else}{currentText || 'Конец книги'}{/if}</article>
        <div class="reader-controls">
          <button class="secondary" disabled={busy||reader.page===0} onclick={()=>move(-1)}>← Назад</button>
          {#if reader.page+1<reader.pages.length}
            <button class="primary" disabled={busy} onclick={()=>move(1)}>Далее →</button>
          {:else}
            <button class="primary" disabled={busy||reader.position.byte_offset===reader.bytes} onclick={finish}>Завершить чтение</button>
          {/if}
        </div>
      </section>
    {:else if route==='history'}
      <HistoryPanel {busy} onBook={openBook}/>
    {:else if route==='devices'}
      <section class="hero"><div><p class="eyebrow">ЛОКАЛЬНЫЙ УЗЕЛ</p><h1>Устройства</h1><p>Идентификаторы текущей библиотеки и профиля.</p></div><button class="secondary" disabled={busy} onclick={openDevices}>Обновить</button></section>
      {#if identity}
        <section class="details-panel">
          <h2>Идентичность библиотеки</h2>
          <dl><dt>Библиотека</dt><dd>{identity.library_id}</dd><dt>Профиль</dt><dd>{identity.profile_id}</dd><dt>Локальный автор операций</dt><dd>{identity.origin_id}</dd></dl>
        </section>
      {/if}
      <section class="details-panel">
        <h2>Резервное копирование</h2>
        <p>Один файл .hlbackup содержит книги, сохранённые архивы и прогресс. Для переноса используйте файл на другом устройстве. Сетевые учётные данные не переносятся; неподдерживаемые сетевые библиотеки отклоняются.</p>
        <button class="primary" disabled={busy||!platform} onclick={exportBackup}>Создать резервную копию</button>
        <p>Восстановление создаёт отдельную библиотеку, не заменяет старую и требует полного перезапуска приложения.</p>
        <label><input type="checkbox" bind:checked={restoreConfirmed} disabled={busy}/> Открыть восстановленную библиотеку после перезапуска</label>
        <button class="secondary" disabled={busy||!platform||!restoreConfirmed} onclick={restoreBackup}>Восстановить из файла</button>
        {#if backupReport}<p role="status">Проверено файлов: {backupReport.files}, размер: {size(backupReport.bytes)}. Незавершённых импортов: {backupReport.unfinished_imports}.</p>{/if}
        {#if backupLibraries}
          <p>Текущая библиотека: {backupLibraries.current==='library'?'Исходная':backupLibraries.current}</p>
          {#if backupLibraries.current!==backupLibraries.next}<p role="status">После полного перезапуска откроется другая библиотека. Текущие изменения остаются в текущей библиотеке.</p>{/if}
          <label>Библиотека при следующем запуске
            <select bind:value={backupSelection} disabled={busy}>
              {#each backupLibraries.available as name}<option value={name}>{name==='library'?'Исходная библиотека':name}</option>{/each}
            </select>
          </label>
          <button class="secondary" disabled={busy||backupSelection===backupLibraries.next} onclick={selectBackupLibrary}>Выбрать для следующего запуска</button>
        {/if}
      </section>
      {#if platform?.sharing}
      <PairingPanel onJoined={openDevices}/>
      <NetworkPanel {identity} android={platform.android}/>
      <SharedCatalogPanel onAttached={(item)=>{if(!media.some(m=>m.id===item.id))media=[...media,item];}} onTxtAttached={(book)=>{if(!books.some(b=>b.edition_id===book.edition_id))books=[...books,book];}}/>
      {:else}<section class="details-panel"><h2>Синхронизация</h2><p>Сетевые функции недоступны на текущей платформе.</p></section>{/if}
    {:else}
      <section class="hero">
        <div><p class="eyebrow">{route==='home'?'В СВОЁМ ТЕМПЕ':'ВАШИ КНИГИ'}</p><h1>{route==='home'?'Время для чтения':'Библиотека'}</h1><p>Все ваши истории в одном месте, даже без интернета.</p></div>
        <div class="import-actions"><button class="primary" disabled={busy} onclick={importBook}>＋ Импорт TXT</button><button class="secondary" disabled={busy||!platform} onclick={importMedia}>{'＋ Книга / аудио'}</button><button class="secondary" disabled={busy||audioBusy||!platform?.audio} onclick={importAudioBatch}>＋ Аудиофайлы (несколько)</button><button class="secondary" disabled={busy||!platform} onclick={importArchive}>＋ Открыть ZIP</button></div>
      </section>
      {#if platform?.android}<p class="platform-note">Android: локальное чтение, прослушивание и LAN-обмен с Linux-устройством.</p>{/if}
      {#if route==='home'}
        <section class="recent-section">
          <div class="section-title"><h2>Продолжить</h2><span>Недавно открытое</span></div>
          {#if recents.length===0}<p class="recent-empty">Откройте книгу или аудио, чтобы вернуться к ним здесь.</p>
          {:else}
            <div class="recent-list">
              {#each recents as entry (recentKey(entry))}
                <div class="recent-card">
                  <button disabled={busy||audioBusy} onclick={()=>resumeRecent(entry)}>
                    <strong>{entry.kind==='txt'?entry.book.title:entry.item.title}</strong>
                    <small>{entry.kind==='txt'?'TXT':entry.item.format.toUpperCase()} · Продолжить</small>
                  </button>
                  <button class="recent-remove" aria-label="Убрать из недавних" onclick={()=>forgetRecent(entry)}>×</button>
                </div>
              {/each}
            </div>
          {/if}
        </section>
      {/if}
      {#if edit}
        <section class="details-panel metadata-panel" aria-label="Редактирование метаданных">
          <h2>Сведения: {edit.title}</h2>
          {#if edit.data}
          <form onsubmit={(e)=>{e.preventDefault();saveMetadata();}}>
            <label>Название <input required maxlength="1024" bind:value={edit.data.title} disabled={busy}/></label>
            <label>Автор <input maxlength="1024" bind:value={edit.data.author} disabled={busy}/></label>
            <label>Описание <textarea rows="5" maxlength="16384" bind:value={edit.data.description} disabled={busy}></textarea></label>
            <div class="import-actions"><button class="primary" type="submit" disabled={busy}>Сохранить сведения</button></div>
          </form>
          {/if}
          <form onsubmit={(e)=>{e.preventDefault();saveSeries();}}>
            <h3>Серия и том</h3>
            <p>Локальные сведения, пока не передаются на другие устройства.</p>
            <label>Серия <input maxlength="1024" bind:value={edit.series.series} disabled={busy}/></label>
            <label>Номер тома <input type="number" min="1" max="100000" step="1" value={edit.series.volume??''} disabled={busy} oninput={e=>{if(edit)edit.series.volume=e.currentTarget.value===''?null:e.currentTarget.valueAsNumber;}}/></label>
            <div class="import-actions"><button class="primary" type="submit" disabled={busy}>Сохранить серию</button></div>
          </form>
          <form onsubmit={(e)=>{e.preventDefault();saveTags();}}>
            <h3>Теги</h3>
            <label>Теги через запятую <input maxlength="4160" bind:value={edit.tagDraft} disabled={busy} placeholder="фэнтези, любимое, прочитать"/></label>
            <p>До 32 тегов, каждый до 128 байт UTF-8. Очистите поле для удаления всех тегов. Локальные сведения.</p>
            {#if edit.tags.tags.length}<p>Сохранено: {edit.tags.tags.map(t=>'#'+t).join(' · ')}</p>{/if}
            <div class="import-actions"><button class="primary" type="submit" disabled={busy}>Сохранить теги</button><button class="secondary" type="button" disabled={busy} onclick={()=>edit=null}>Закрыть</button></div>
          </form>
          {#key edit.kind+':'+edit.id}<CollectionsPanel {busy} member={{kind:edit.kind,id:edit.id}} refresh={collectionRefresh} onChange={()=>collectionRefresh++}/>{/key}
        </section>
      {/if}
      <CollectionsPanel {busy} refresh={collectionRefresh} onChange={()=>collectionRefresh++} onBrowse={browseCollection}/>
      <CatalogSearch {busy} {audioBusy} {platform} onBook={openBook} onMedia={openMedia} onAudiobook={openAudiobook} onEdit={editMedia} onEditSeries={editSeries} {collectionQuery}/>
      <div class="toolbar">
        <button class="secondary" disabled={busy} onclick={()=>void action(()=>load(true))}>Обновить</button>
      </div>
      <div class="filters"><button class:chosen={filter==='all'} onclick={()=>filter='all'}>Все</button><button class:chosen={filter==='text'} onclick={()=>filter='text'}>Книги</button><button class:chosen={filter==='audio'} onclick={()=>filter='audio'} disabled={!platform?.audio}>Аудиокниги</button></div>
      {#if archivePreview}
        <section class="details-panel archive-review">
          <div class="section-title"><h2>Содержимое ZIP: {archivePreview.title}</h2><button class="secondary" disabled={busy} onclick={cancelArchive}>Отмена</button></div>
          <p>Выбрано {archiveSelected.length} из {archivePreview.members.length} файлов · {size(archiveSelectedBytes)} после распаковки. До подтверждения книги не добавляются.</p>
          <div class="import-actions">
            <button class="secondary" disabled={busy||!archivePreview.members.length} onclick={()=>archiveSelected=archivePreview?.members.map(m=>m.index)??[]}>Выбрать всё</button>
            <button class="secondary" disabled={busy||!archiveSelected.length} onclick={()=>archiveSelected=[]}>Снять выбор</button>
            <button class="secondary" disabled={busy} onclick={()=>archiveSelected=archivePreview?.members.filter(m=>m.audio).map(m=>m.index)??[]}>Только аудио</button>
            <button class="secondary" disabled={busy} onclick={()=>archiveSelected=archivePreview?.members.filter(m=>!m.audio).map(m=>m.index)??[]}>Только книги</button>
          </div>
          {#each archiveFolders as folder (folder)}
            {@const members=archivePreview.members.filter(m=>m.folder===folder)}
            {@const all=members.every(m=>archiveSelected.includes(m.index))}
            <details open={archiveFolders.length<=3}>
              <summary>{folder||'Корень архива'} · {members.length} файлов</summary>
              <button class="secondary" disabled={busy} onclick={()=>selectArchiveFolder(folder,!all)}>{all?'Снять выбор папки':'Выбрать папку'}</button>
              <div class="archive-members">
                {#each members as member (member.index)}
                  <label><input type="checkbox" checked={archiveSelected.includes(member.index)} disabled={busy} onchange={e=>selectArchiveMember(member.index,e.currentTarget.checked)}/>
                    <span>{member.name.split('/').at(-1)}<small>{member.format.toUpperCase()} · {size(member.bytes)} (в архиве {size(member.compressed_bytes)})</small></span>
                  </label>
                {/each}
              </div>
            </details>
          {/each}
          {#if !archivePreview.members.length}<p>Поддерживаемых книг и аудиофайлов не найдено.</p>{/if}
          {#if archivePreview.attachments.length}
            <details><summary>Возможные обложки и описания ({archivePreview.attachments.length})</summary>
              <p>Показаны только имена и размеры. Изображения и описания пока не присваиваются автоматически.</p>
              <ul>{#each archivePreview.attachments as attachment}<li>{attachment.name} · {size(attachment.bytes)}</li>{/each}</ul>
            </details>
          {/if}
          <p>Неподдерживаемых файлов: {archivePreview.ignored}. Исходный архив не изменится.</p>
          <fieldset disabled={busy}>
            <legend>Хранение книг</legend>
            <label><input type="radio" bind:group={archiveMode} value="copy"/> Распаковать в библиотеку</label>
            <label><input type="radio" bind:group={archiveMode} value="retain"/> Распаковать и сохранить архив</label>
            <label><input type="radio" bind:group={archiveMode} value="archive"/> Хранить новые книги и аудио в ZIP, извлекать при первом открытии</label>
            {#if archiveMode==='archive'}<p>Новые EPUB, FB2, PDF и аудиофайлы будут извлечены при обращении. TXT и существующие копии сохраняются. После первого открытия распакованный файл пока остаётся в библиотеке. Не удаляйте архив вручную из данных приложения.</p>{/if}
          </fieldset>
          <button class="primary" disabled={busy||!archiveSelected.length} onclick={commitArchive}>Импортировать выбранное ({archiveSelected.length})</button>
        </section>
      {/if}
      {#if archiveResult}
        <section class="details-panel">
          <div class="section-title"><h2>Импорт ZIP: {archiveResult.title}</h2><button class="secondary" disabled={busy} onclick={()=>archiveResult=null}>Закрыть</button></div>
          <p>Книг и файлов: {archiveResult.books.length+archiveResult.media.length}; повторов: {archiveResult.duplicates}; пропущено: {archiveResult.ignored}; ошибок: {archiveResult.failures.length}.</p>
          {#if archiveResult.media.filter(m=>m.audio).length>=2}
            <button class="secondary" disabled={busy||audioBusy} onclick={()=>reviewArchiveAudio()}>Собрать аудиокнигу из всех аудиофайлов</button>
            {#each archiveResult.audio_folders.filter(g=>g.ids.length>=2) as group (group.folder)}
              <button class="secondary" disabled={busy||audioBusy} onclick={()=>reviewArchiveAudio(group.folder)}>Собрать из папки: {group.folder||'Корень архива'} ({group.ids.length})</button>
            {/each}
          {/if}
          {#if archiveResult.failures.length}<details><summary>Ошибки импорта</summary><ul>{#each archiveResult.failures as failure}<li>{failure.filename}: {failure.message}</li>{/each}</ul></details>{/if}
          {#if archiveResult.archive_retained}<p>Архив сохранён как проверяемый источник. Новых файлов без распакованной копии: {archiveResult.deferred_count}.</p>{/if}
          {#if archiveResult.retention_error}<p role="alert">Сохранение источника: {archiveResult.retention_error}. Успешно импортированные книги остаются в библиотеке.</p>{/if}
          <p>Файлы уже добавлены в библиотеку. Исходный архив не изменён.</p>
        </section>
      {/if}
      {#if platform?.audio&&filter!=='text'}
        <section class="details-panel audiobook-panel">
          <div class="section-title"><h2>Многофайловые аудиокниги</h2><button class="secondary" disabled={busy||audioBusy} onclick={()=>showAudiobookEditor=!showAudiobookEditor}>{showAudiobookEditor?'Отмена':'Создать'}</button></div>
          {#if showAudiobookEditor}
            <form onsubmit={(e)=>{e.preventDefault();createAudiobook();}}>
              <label>Название <input bind:value={audiobookTitle} required maxlength="1024" disabled={busy||audioBusy}/></label>
              <p>Добавьте ранее импортированные аудиофайлы и укажите порядок глав.</p>
              <button type="button" class="secondary" disabled={busy||audioBusy||draftChapters.length>=512} onclick={importAudioBatch}>Импортировать несколько файлов</button>
              {#if audioBatch}
                <div role="status">Выбрано {audioBatch.selected}; доступно {audioBatch.items.length}; повторов {audioBatch.duplicates}; ошибок {audioBatch.failures.length}.
                  {#if audioBatch.failures.length}<details><summary>Не удалось импортировать</summary><ul>{#each audioBatch.failures as failure}<li>{failure.filename}: {failure.message}</li>{/each}</ul></details>{/if}
                </div>
              {/if}
              <label>Добавить главу
                <select bind:value={chapterPicker} disabled={busy||audioBusy||draftChapters.length>=512} onchange={(e)=>addChapter(e.currentTarget.value)}>
                  <option value="">Выбрать аудиофайл…</option>
                  {#each media.filter(m=>m.audio&&!draftChapters.some(c=>c.id===m.id)) as m (m.id)}
                    <option value={m.id}>{m.title}</option>
                  {/each}
                </select>
              </label>
              {#if mediaCursor}<button type="button" class="secondary" disabled={busy} onclick={moreMedia}>Загрузить ещё файлы</button>{/if}
              <ol class="chapter-draft">
                {#each draftChapters as chapter,i (chapter.id)}
                  <li><span>{chapter.title}</span><div>
                    <button type="button" class="secondary" aria-label={'Выше: '+chapter.title} disabled={i===0||busy} onclick={()=>moveChapter(i,-1)}>↑</button>
                    <button type="button" class="secondary" aria-label={'Ниже: '+chapter.title} disabled={i===draftChapters.length-1||busy} onclick={()=>moveChapter(i,1)}>↓</button>
                    <button type="button" class="secondary" aria-label={'Убрать: '+chapter.title} disabled={busy} onclick={()=>draftChapters=draftChapters.filter(c=>c.id!==chapter.id)}>×</button>
                  </div></li>
                {/each}
              </ol>
              <button type="submit" class="primary" disabled={busy||audioBusy||draftChapters.length<2||!audiobookTitle.trim()}>Сохранить ({draftChapters.length} глав)</button>
            </form>
          {/if}
          {#each audiobooks as book (book.id)}
            <div class="audiobook-entry"><div><strong>{book.title}</strong><small>Глава {book.current+1} из {book.chapters.length} · {book.chapters[book.current].title}</small></div>
              <div><button class="primary" disabled={busy||audioBusy} onclick={()=>openAudiobook(book)}>Продолжить</button><button class="secondary" disabled={busy} onclick={()=>editSeries('audiobook',book.id,book.title)}>Сведения</button></div>
            </div>
          {:else}<p>Сгруппируйте несколько аудиофайлов в одну книгу.</p>{/each}
          {#if audiobookCursor}<button class="secondary" disabled={busy} onclick={moreAudiobooks}>Ещё аудиокниги</button>{/if}
        </section>
      {/if}
      <div class="section-title"><h2>Коллекция</h2><span>{visible.length+visibleMedia.length} показано</span></div>
      {#if !ready&&busy}<p role="status">Загрузка библиотеки…</p>
      {:else if !visible.length&&!visibleMedia.length}
        <div class="empty"><div class="empty-icon">▤</div><h2>Здесь пока тихо</h2><p>Добавьте первый текстовый файл и начните читать.</p><button class="primary" disabled={busy} onclick={importBook}>Добавить книгу</button></div>
      {:else}
        <div class="grid">
          {#each visible as book (book.edition_id)}
            <div class="media-card"><button class="book" disabled={busy} onclick={()=>openBook(book)}>
              <div class="cover"><div class="cover-lines">▤</div><span>TXT</span></div>
              <div class="book-title">{book.title}</div><div class="book-meta">Текст · {size(book.bytes)}</div>
            </button><button class="secondary media-edit" disabled={busy} onclick={()=>editSeries('txt',book.edition_id,book.title)}>Сведения</button></div>
          {/each}
          {#each visibleMedia as item (item.id)}
            <div class="media-card">
            <button class="book" disabled={busy||audioBusy||!platform||item.audio&&!platform.audio||item.format==='pdf'&&!platform.pdf} onclick={()=>openMedia(item)}>
              <div class="cover" class:audio-cover={item.audio}><div class="cover-lines">{item.audio?'♫':'▤'}</div><span>{item.format.toUpperCase()}</span></div>
              <div class="book-title">{item.title}</div><div class="book-meta">{item.audio?'Аудио':'Файл'} · {size(item.bytes)}</div>
              {#if item.audio&&item.position_ms>0}<div class="book-meta">Позиция {time(item.position_ms)}</div>{/if}
            </button>
            <button class="secondary media-edit" disabled={busy} onclick={()=>editMedia(item)} aria-label={'Сведения: '+item.title}>Сведения</button>
            </div>
          {/each}
        </div>
      {/if}
      {#if mediaCursor}<div class="more"><button class="secondary" disabled={busy} onclick={moreMedia}>Ещё медиафайлы</button></div>{/if}
      {#if cursor}<div class="more"><button class="secondary" disabled={busy} onclick={()=>void action(()=>load())}>Загрузить ещё</button></div>{/if}
    {/if}
    {#if audioError}<div class="message error" role="alert">{audioError}<button onclick={()=>audioError=''} aria-label="Закрыть сообщение">×</button></div>{/if}
    {#if audio}
      <section class="mini-player" aria-label="Аудиоплеер">
        <div class="player-title"><strong>{audio.title}</strong><small>{time(audio.position_ms)} / {audio.duration_ms===null?'—':time(audio.duration_ms)}</small></div>
        <div class="player-controls">
          <button class="secondary" disabled={audioBusy||audio.duration_ms===null} onclick={()=>skipAudio('back')}>−{audioPreferences.back} с</button>
          <button class="primary" disabled={audioBusy} onclick={()=>void audioCommand(audio?.playing?'pause':'play')}>{audio.playing?'Пауза':'Играть'}</button>
          <button class="secondary" disabled={audioBusy||audio.duration_ms===null} onclick={()=>skipAudio('forward')}>+{audioPreferences.forward} с</button>
          <button class="secondary" disabled={audioBusy} onclick={closeAudio}>Закрыть</button>
        </div>
        <input aria-label="Позиция аудио" type="range" min="0" max={audio.duration_ms??1} value={audio.position_ms} disabled={audioBusy||audio.duration_ms===null} onchange={(e)=>void audioCommand('seek',Number(e.currentTarget.value))}/>
        {#if activeAudiobook&&activeAudiobook.chapters[activeAudiobook.current]?.id===audio.id}
          <div class="audiobook-player">
            <strong>{activeAudiobook.title} · глава {activeAudiobook.current+1}/{activeAudiobook.chapters.length}</strong>
            <div class="player-controls">
              <button class="secondary" disabled={audioBusy||activeAudiobook.current===0} onclick={()=>openAudiobook(activeAudiobook!,activeAudiobook!.current-1)}>Предыдущая</button>
              <select aria-label="Глава аудиокниги" value={activeAudiobook.current} disabled={audioBusy} onchange={(e)=>openAudiobook(activeAudiobook!,Number(e.currentTarget.value))}>
                {#each activeAudiobook.chapters as chapter,i (chapter.id)}
                  <option value={i}>{i+1}. {chapter.title}</option>
                {/each}
              </select>
              <button class="secondary" disabled={audioBusy||activeAudiobook.current+1>=activeAudiobook.chapters.length} onclick={()=>openAudiobook(activeAudiobook!,activeAudiobook!.current+1)}>Следующая</button>
            </div>
          </div>
        {/if}
        <details class="audio-options" ontoggle={(e)=>{if(e.currentTarget.open&&!embedded&&!embeddedLoading&&!embeddedError)void loadEmbedded();}}>
          <summary>Оглавление файла{#if currentEmbedded!==undefined} · {usableEmbedded.find(c=>c.start_ms===currentEmbedded)?.title??''}{/if}</summary>
          {#if embeddedLoading}<p role="status">Чтение метаданных…</p>
          {:else if embeddedError}<p role="alert">{embeddedError}</p><button class="secondary" disabled={audioBusy} onclick={()=>void loadEmbedded()}>Повторить</button>
          {:else if embedded?.id===audio.id}
            {#if embedded.data.kind==='nero'&&embedded.data.chapters.length}
              {#if audio.duration_ms===null}<p>Длительность пока неизвестна. Дождитесь подготовки аудио.</p>
              {:else if usableEmbedded.length}
                <label>Перейти к встроенной главе
                  <select aria-label="Встроенная глава" value={currentEmbedded===undefined?'':String(currentEmbedded)} disabled={audioBusy}
                    onchange={(e)=>{if(e.currentTarget.value!=='')seekEmbedded(Number(e.currentTarget.value));}}>
                    <option value="" disabled>Выберите главу…</option>
                    {#each usableEmbedded as chapter (chapter.start_ms)}
                      <option value={String(chapter.start_ms)}>{time(chapter.start_ms)} · {chapter.title}</option>
                    {/each}
                  </select>
                </label>
                {#if usableEmbedded.length!==embedded.data.chapters.length}<p>Некоторые отметки находятся за пределами длительности файла и скрыты.</p>{/if}
              {:else}<p>Нет глав в пределах длительности файла.</p>{/if}
            {:else}<p>{embedded.data.kind==='unsupported_format'?'Встроенные главы этого формата пока не поддерживаются.':'Поддерживаемое оглавление Nero не найдено. Главы QuickTime пока не извлекаются.'}</p>{/if}
          {:else}<button class="secondary" disabled={audioBusy||embeddedLoading} onclick={()=>void loadEmbedded()}>Загрузить оглавление</button>{/if}
        </details>
        <details class="audio-options">
          <summary>Скорость {audio.speed_percent/100}× · {audio.sleep_remaining_ms===null?'Таймер выключен':'Сон через '+time(audio.sleep_remaining_ms)}</summary>
          <div class="audio-settings-grid">
            <label>Скорость
              <select value={audio.speed_percent} disabled={audioBusy||audio.duration_ms===null} onchange={(e)=>void audioCommand('speed',undefined,Number(e.currentTarget.value))}>
                {#each AUDIO_SPEEDS as percent}<option value={percent}>{percent/100}×</option>{/each}
              </select>
            </label>
            <label>Таймер сна
              <select value="" disabled={audioBusy} onchange={(e)=>{const v=e.currentTarget.value;if(v!=='')void audioCommand('sleep',undefined,Number(v));e.currentTarget.value='';}}>
                <option value="" disabled>Установить…</option>
                {#each SLEEP_MINUTES as minutes}<option value={minutes}>{minutes===0?'Выключить':minutes+' мин'}</option>{/each}
              </select>
            </label>
            <label>Назад
              <select value={audioPreferences.back} onchange={(e)=>setSkip('back',Number(e.currentTarget.value))}>
                {#each SKIP_SECONDS as seconds}<option value={seconds}>{seconds} с</option>{/each}
              </select>
            </label>
            <label>Вперёд
              <select value={audioPreferences.forward} onchange={(e)=>setSkip('forward',Number(e.currentTarget.value))}>
                {#each SKIP_SECONDS as seconds}<option value={seconds}>{seconds} с</option>{/each}
              </select>
            </label>
          </div>
          {#if audioPreferencesWarning}<p role="status">{audioPreferencesWarning}</p>{/if}
        </details>
      </section>
    {/if}
    {#if busy}<div class="activity" role="status">Выполняется операция…</div>{/if}
  </main>
</div>

<style>
  .archive-review{display:grid;gap:8px}
  .archive-review details{border:1px solid var(--border);border-radius:8px;padding:8px;overflow-wrap:anywhere}
  .archive-review summary{cursor:pointer;padding:6px 0}
  .archive-members{display:grid;gap:3px;max-height:300px;overflow:auto;margin-top:8px}
  .archive-members label{display:flex;align-items:center;gap:10px;padding:8px 4px;min-height:44px;overflow-wrap:anywhere}
  .archive-members input{flex-shrink:0;width:20px;height:20px}
  .archive-members small{display:block;color:var(--muted)}
  .audiobook-panel form{display:grid;gap:8px}
  .audiobook-panel label{display:grid;gap:4px}
  .audiobook-panel input,.audiobook-panel select,.audiobook-player select{font:inherit;background:var(--surface);color:inherit;border:1px solid var(--border);border-radius:6px;min-height:44px;min-width:0;max-width:100%;padding:6px}
  .chapter-draft li,.audiobook-entry{display:flex;justify-content:space-between;align-items:center;gap:8px;padding:8px 0;overflow-wrap:anywhere}
  .chapter-draft li div{display:flex;gap:4px;flex-shrink:0}
  .audiobook-entry small{display:block;color:var(--muted)}
  .audiobook-player{grid-column:1/-1;min-width:0;font-size:13px}
  .audiobook-player select{flex:1}
  .audio-options{grid-column:1/-1;font-size:13px;min-width:0}
  .audio-options summary{cursor:pointer}
  .audio-settings-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(120px,100%),1fr));gap:8px;margin-top:8px}
  .audio-settings-grid label{display:grid;gap:4px;color:var(--muted)}
  .audio-settings-grid select{font:inherit;color:inherit;background:var(--surface);border:1px solid var(--border);border-radius:6px;min-height:44px;width:100%;min-width:0}
  .reader-settings{margin:12px 0;padding:12px;border:1px solid var(--border);border-radius:8px}
  .reader-settings summary{cursor:pointer;font-size:14px}
  .reader-options{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(150px,100%),1fr));gap:10px;margin-top:12px;align-items:end}
  .reader-options label{display:grid;gap:4px;font-size:13px;color:var(--muted)}
  .reader-options select{font:inherit;color:inherit;background:var(--surface);border:1px solid var(--border);border-radius:6px;min-height:44px;padding:6px;min-width:0;width:100%}
  .reader-settings p{font-size:13px;color:var(--muted)}
  .reading-text{margin-inline:auto;width:100%}
  .reading-text[data-theme="light"]{background:#f8f8f5;color:#21241f;border-color:#ccd0c8}
  .reading-text[data-theme="sepia"]{background:#f2e7d0;color:#3e3022;border-color:#cdbb98}
</style>
