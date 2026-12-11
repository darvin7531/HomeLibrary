<script lang="ts">
 import {invoke} from '@tauri-apps/api/core';
 import {client,type MediaItem,type Book,type Cursor,type Position,type Metadata} from './client';
 type Entry={edition:string;title:string;author:string;format:string|null;bytes:number|null;available:boolean;local:boolean;metadata_conflict:boolean};
 type Page={items:Entry[];next:string|null};
 let {onAttached,onTxtAttached}:{onAttached:(item:MediaItem)=>void;onTxtAttached:(item:Book)=>void}=$props();
 let items=$state<Entry[]>([]);let next=$state<string|null>(null);
 let local=$state<MediaItem[]>([]);let localNext=$state<string|null>(null);let selected=$state('');
 let txt=$state<Book[]>([]);let txtNext=$state<Cursor|null>(null);
 type Bookmark={device:string;origin:string;seq:number;byte_offset:number};
 let review=$state<{id:string;position:Position;bookmarks:Bookmark[]}|null>(null);
 type MediaHead={device:string;revision:string;position:number};
 type MediaReview={revision:string;position:number;extent:number|null;bookmarks:MediaHead[]};
 let mediaReview=$state<{id:string;format:string;data:MediaReview}|null>(null);
 function showPosition(format:string,value:number,extent:number|null){
  if(format==='pdf')return 'Страница '+value+(extent===null?'':' из '+extent);
  if(format==='epub'||format==='fb2')return (extent?Math.floor(value/extent*100)+'% · ':'')+value+' байт';
  const s=Math.floor(value/1000);return Math.floor(s/3600)+':'+String(Math.floor(s/60)%60).padStart(2,'0')+':'+String(s%60).padStart(2,'0');
 }
 function reviewMedia(item:Entry,publish:boolean){void run(async()=>{
  if(!item.format)return;
  const data=await invoke<MediaReview>(publish?'shared_media_publish_bookmark':'shared_media_review',{id:item.edition,format:item.format});
  review=null;mediaReview={id:item.edition,format:item.format,data};
  if(publish)notice='Позиция опубликована; включите обмен закладками в настройках LAN.';
 });}
 function applyMedia(head:MediaHead){void run(async()=>{
  if(!mediaReview)return;
  const {id,format,data}=mediaReview;
  const selection={...head,local_revision:data.revision,local_position:data.position};
  const result=await invoke<MediaReview>('shared_media_apply_bookmark',{id,format,selection});
  mediaReview={id,format,data:result};notice='Выбранная позиция сохранена. Откройте издание для продолжения.';
 });}
 type SharedMetadata={token:string;titles:string[];authors:string[];descriptions:string[];conflicted:boolean};
 let metadata=$state<{id:string;data:SharedMetadata;title:string;author:string;description:string;local:Metadata|null;confirmed:boolean}|null>(null);
 async function loadMetadata(item:Entry){
  const data=await invoke<SharedMetadata>('shared_metadata_review',{id:item.edition});
  const local=item.local&&item.format!=='txt'?await client.mediaMetadata(item.edition):null;
  metadata={id:item.edition,data,title:data.titles.length===1?data.titles[0]:'',author:data.authors.length===1?data.authors[0]:'',description:data.descriptions.length===1?data.descriptions[0]:'',local,confirmed:false};
 }
 function editShared(item:Entry){void run(()=>loadMetadata(item));}
 function saveShared(item:Entry){void run(async()=>{
  if(!metadata||metadata.id!==item.edition||!metadata.title.trim()||metadata.data.conflicted&&!metadata.confirmed)return;
  const {data,title,author,description}=metadata;
  await invoke<SharedMetadata>('shared_metadata_save',{id:item.edition,edit:{token:data.token,title,author,description}});
  await fetchShared(true);await loadMetadata(item);notice='Общие сведения обновлены; изменения передаст сетевой обмен.';
 });}
 function applyShared(item:Entry){void run(async()=>{
  if(!metadata?.local||metadata.id!==item.edition||metadata.data.conflicted)return;
  const local=await invoke<Metadata>('shared_metadata_apply',{id:item.edition,token:metadata.data.token,localRevision:metadata.local.revision});
  metadata.local=local;
  notice='Общие сведения скопированы в локальную коллекцию.';
 });}
 let busy=$state(false);let ready=$state(false);let error=$state('');let notice=$state('');
 async function run(task:()=>Promise<void>){if(busy)return;busy=true;error='';notice='';try{await task();}catch(e){error=String(e);}finally{busy=false;}}
 async function fetchShared(reset:boolean){
  const page=await invoke<Page>('shared_catalog',{after:reset?null:next});
  items=reset?page.items:[...items,...page.items.filter(e=>!items.some(old=>old.edition===e.edition))];next=page.next;
 }
 async function fetchLocal(reset:boolean){
  const page=await client.media(reset?null:localNext);
  local=reset?page.items:[...local,...page.items.filter(m=>!local.some(old=>old.id===m.id))];localNext=page.next;
 }
 async function fetchTxt(reset:boolean){
  const page=await client.catalog(reset?null:txtNext);
  txt=reset?page.books:[...txt,...page.books.filter(b=>!txt.some(old=>old.edition_id===b.edition_id))];txtNext=page.next_after;
 }
 function refresh(){void run(async()=>{await fetchShared(true);await fetchLocal(true);await fetchTxt(true);ready=true;});}
 function publish(){void run(async()=>{
  if(!selected)return;
  const [kind,id]=selected.split(':');
  await invoke(kind==='txt'?'shared_publish_txt':'shared_publish',{id});
  await fetchShared(true);notice='Издание опубликовано. Синхронизация передаст подписанные данные и файл.';
 });}
 function attach(item:Entry){void run(async()=>{
  if(item.format==='txt')onTxtAttached(await invoke<Book>('shared_attach_txt',{id:item.edition}));
  else onAttached(await invoke<MediaItem>('shared_attach',{id:item.edition}));
  await fetchShared(true);notice='Файл добавлен в локальную коллекцию.';
 });}
 function reviewBookmarks(id:string){void run(async()=>{
  const position=(await client.openTxt(id)).position;
  const bookmarks=await invoke<Bookmark[]>('shared_txt_bookmarks',{id});
  mediaReview=null;review={id,position,bookmarks};
 });}
 function publishBookmark(id:string){void run(async()=>{
  await invoke<Bookmark>('shared_publish_bookmark',{id});
  const position=(await client.openTxt(id)).position;
  mediaReview=null;review={id,position,bookmarks:await invoke<Bookmark[]>('shared_txt_bookmarks',{id})};
  notice='Позиция опубликована; следующий сетевой обмен передаст её.';
 });}
 function applyBookmark(bookmark:Bookmark){void run(async()=>{
  if(!review)return;
  const id=review.id;
  const position=await invoke<Position>('shared_apply_bookmark',{id,bookmark,expectedRevision:review.position.revision});
  review={id,position,bookmarks:await invoke<Bookmark[]>('shared_txt_bookmarks',{id})};
  notice='Выбранная позиция сохранена локально.';
 });}
</script>
<section class="details-panel">
 <div class="section-title"><h2>Общая библиотека</h2><button class="secondary" disabled={busy} onclick={refresh}>Обновить</button></div>
 <p>После привязки устройства опубликуйте уже импортированное издание. На другом устройстве включите загрузку файлов в LAN-синхронизации, затем добавьте скачанное издание в коллекцию.</p>
 {#if error}<div class="message error" role="alert">{error}</div>{/if}
 {#if notice}<div class="message success" role="status">{notice}</div>{/if}
 {#if ready}
  <label>Локальный файл для публикации
   <select bind:value={selected} disabled={busy}><option value="">Выберите книгу или аудио</option>{#each local as item (item.id)}<option value={'media:'+item.id}>{item.title} · {item.format.toUpperCase()}</option>{/each}{#each txt as book (book.edition_id)}<option value={'txt:'+book.edition_id}>{book.title} · TXT</option>{/each}</select>
  </label>
  <div class="import-actions"><button class="primary" disabled={busy||!selected} onclick={publish}>Опубликовать выбранное</button>{#if localNext}<button class="secondary" disabled={busy} onclick={()=>void run(()=>fetchLocal(false))}>Ещё локальные файлы</button>{/if}{#if txtNext}<button class="secondary" disabled={busy} onclick={()=>void run(()=>fetchTxt(false))}>Ещё TXT</button>{/if}</div>
  <p>Общие сведения редактируются отдельно. Конфликтующие версии можно просмотреть и разрешить явно, локальные изменения не перезаписываются автоматически.</p>
  {#if !items.length}<p>Общий каталог пока пуст.</p>{/if}
  {#each items as item (item.edition)}
   <div class="shared-item"><div><strong>{item.title}</strong><small>{item.author||'Автор не указан'} · {item.format?.toUpperCase()??'Формат пока неизвестен'} · {item.bytes===null?'':(item.bytes/1048576).toFixed(1)+' МиБ'}</small><small>{item.local?'В локальной коллекции':item.available?'Файл скачан':'Ожидает загрузки'}</small></div>
   <button class="secondary" disabled={busy} onclick={()=>editShared(item)}>Общие сведения</button>
   {#if item.metadata_conflict}<small>Есть конфликт метаданных или несовместимые значения</small>{/if}
   {#if item.available&&!item.local}<button class="secondary" disabled={busy} onclick={()=>attach(item)}>Добавить в коллекцию</button>{/if}
   {#if item.local&&item.format==='txt'}<div class="import-actions"><button class="secondary" disabled={busy} onclick={()=>reviewBookmarks(item.edition)}>Закладки устройств</button><button class="secondary" disabled={busy} onclick={()=>publishBookmark(item.edition)}>Поделиться позицией</button></div>{:else if item.local&&item.format}<div class="import-actions"><button class="secondary" disabled={busy} onclick={()=>reviewMedia(item,false)}>Закладки устройств</button><button class="secondary" disabled={busy} onclick={()=>reviewMedia(item,true)}>Поделиться позицией</button></div>{/if}</div>
   {#if metadata?.id===item.edition}
    <form class="details-panel" onsubmit={e=>{e.preventDefault();saveShared(item);}}>
     <h3>Общие сведения</h3>
     {#if metadata.data.conflicted}<p role="alert">Есть разные версии. Проверьте варианты и заполните итоговые значения.</p>{/if}
     {#if metadata.data.titles.length>1}<p>Варианты названия: {metadata.data.titles.map(v=>v||'(пусто)').join(' / ')}</p>{/if}
     <label>Название<input required maxlength="1024" bind:value={metadata.title} disabled={busy}/></label>
     {#if metadata.data.authors.length>1}<p>Варианты автора: {metadata.data.authors.map(v=>v||'(пусто)').join(' / ')}</p>{/if}
     <label>Автор<input maxlength="1024" bind:value={metadata.author} disabled={busy}/></label>
     {#if metadata.data.descriptions.length>1}<p>Варианты описания: {metadata.data.descriptions.map(v=>v||'(пусто)').join(' / ')}</p>{/if}
     <label>Описание<textarea rows="5" maxlength="4096" bind:value={metadata.description} disabled={busy}></textarea></label>
     {#if metadata.data.conflicted}<label><input type="checkbox" bind:checked={metadata.confirmed}/> Я проверил варианты и выбрал итоговые значения.</label>{/if}
     <div class="import-actions"><button class="primary" type="submit" disabled={busy||!metadata.title.trim()||metadata.data.conflicted&&!metadata.confirmed}>Сохранить общие сведения</button><button type="button" class="secondary" disabled={busy} onclick={()=>editShared(item)}>Обновить</button><button type="button" class="secondary" disabled={busy} onclick={()=>metadata=null}>Закрыть</button></div>
     {#if metadata.local}
      <p>Локальные сведения: {metadata.local.title} · {metadata.local.author||'Автор не указан'}. Применение заменит локальные название, автора и описание на сохранённые общие значения.</p>
      <button type="button" class="secondary" disabled={busy||metadata.data.conflicted} onclick={()=>applyShared(item)}>Скопировать общие сведения в локальную коллекцию</button>
     {:else if item.format==='txt'}<p>Для TXT общие сведения отображаются здесь; физический локальный каталог пока сохраняет исходное название.</p>{/if}
    </form>
   {/if}
   {#if mediaReview?.id===item.edition}
     <div class="details-panel"><p>Текущая позиция: {showPosition(mediaReview.format,mediaReview.data.position,mediaReview.data.extent)}. Перед применением закладки закройте текущую аудиокнигу в плеере.</p>
     {#if !mediaReview.data.bookmarks.length}<p>Совместимых опубликованных позиций пока нет.</p>{/if}
     {#each mediaReview.data.bookmarks as head (head.device)}
      <div class="shared-item"><div><strong>{head.device}</strong><small>{showPosition(mediaReview.format,head.position,mediaReview.data.extent)}</small></div><button class="secondary" disabled={busy} onclick={()=>applyMedia(head)}>Использовать позицию</button></div>
     {/each}
     </div>
   {/if}
   {#if review?.id===item.edition}
     <div class="details-panel"><p>Текущая локальная позиция: {review.position.byte_offset} байт. Выберите полученную закладку явно; она может быть раньше текущей.</p>
     {#if !review.bookmarks.length}<p>Опубликованных позиций пока нет.</p>{/if}
     {#each review.bookmarks as bookmark (bookmark.device)}
       <div class="shared-item"><div><strong>{bookmark.device}</strong><small>Позиция {bookmark.byte_offset} байт</small></div><button class="secondary" disabled={busy} onclick={()=>applyBookmark(bookmark)}>Использовать позицию</button></div>
     {/each}
     </div>
   {/if}
  {/each}
  {#if next}<button class="secondary" disabled={busy} onclick={()=>void run(()=>fetchShared(false))}>Ещё издания</button>{/if}
 {/if}
 <p>Публикация TXT, EPUB, FB2, PDF и аудио. Позиции всех форматов можно публиковать и применять вручную. Для EPUB, FB2, PDF и аудио включите обмен закладками в настройках LAN на обновлённых устройствах.</p>
</section>
<style>
 label{display:grid;gap:6px;color:var(--muted);font-size:13px;margin:12px 0}
 select,input:not([type=checkbox]),textarea{width:100%;min-width:0;background:#141b19;color:#e8ebe4;border:1px solid var(--border);border-radius:8px;padding:9px}
 .shared-item{display:flex;justify-content:space-between;align-items:center;gap:10px;border-top:1px solid var(--border);padding:12px 0;overflow-wrap:anywhere}
 .shared-item small{display:block;color:var(--muted);font-size:12px}
</style>
