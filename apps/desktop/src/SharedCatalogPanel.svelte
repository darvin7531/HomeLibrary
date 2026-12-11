<script lang="ts">
 import {invoke} from '@tauri-apps/api/core';
 import {client,type MediaItem,type Book,type Cursor,type Position} from './client';
 type Entry={edition:string;title:string;author:string;format:string|null;bytes:number|null;available:boolean;local:boolean};
 type Page={items:Entry[];next:string|null};
 let {onAttached,onTxtAttached}:{onAttached:(item:MediaItem)=>void;onTxtAttached:(item:Book)=>void}=$props();
 let items=$state<Entry[]>([]);let next=$state<string|null>(null);
 let local=$state<MediaItem[]>([]);let localNext=$state<string|null>(null);let selected=$state('');
 let txt=$state<Book[]>([]);let txtNext=$state<Cursor|null>(null);
 type Bookmark={device:string;origin:string;seq:number;byte_offset:number};
 let review=$state<{id:string;position:Position;bookmarks:Bookmark[]}|null>(null);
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
  review={id,position,bookmarks};
 });}
 function publishBookmark(id:string){void run(async()=>{
  await invoke<Bookmark>('shared_publish_bookmark',{id});
  const position=(await client.openTxt(id)).position;
  review={id,position,bookmarks:await invoke<Bookmark[]>('shared_txt_bookmarks',{id})};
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
  <p>Название, автор и описание публикуются как первоначальные сведения. Последующие локальные правки не изменяют общую запись.</p>
  {#if !items.length}<p>Общий каталог пока пуст.</p>{/if}
  {#each items as item (item.edition)}
   <div class="shared-item"><div><strong>{item.title}</strong><small>{item.author||'Автор не указан'} · {item.format?.toUpperCase()??'Формат пока неизвестен'} · {item.bytes===null?'':(item.bytes/1048576).toFixed(1)+' МиБ'}</small><small>{item.local?'В локальной коллекции':item.available?'Файл скачан':'Ожидает загрузки'}</small></div>
   {#if item.available&&!item.local}<button class="secondary" disabled={busy} onclick={()=>attach(item)}>Добавить в коллекцию</button>{/if}
   {#if item.local&&item.format==='txt'}<div class="import-actions"><button class="secondary" disabled={busy} onclick={()=>reviewBookmarks(item.edition)}>Закладки устройств</button><button class="secondary" disabled={busy} onclick={()=>publishBookmark(item.edition)}>Поделиться позицией</button></div>{/if}</div>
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
 <p>Публикация TXT, EPUB, FB2, PDF и аудио. Закладки TXT передаются через подписанный журнал и применяются только по вашему выбору. Позиции других форматов пока локальные.</p>
</section>
<style>
 label{display:grid;gap:6px;color:var(--muted);font-size:13px;margin:12px 0}
 select{width:100%;min-width:0;background:#141b19;color:#e8ebe4;border:1px solid var(--border);border-radius:8px;padding:9px}
 .shared-item{display:flex;justify-content:space-between;align-items:center;gap:10px;border-top:1px solid var(--border);padding:12px 0;overflow-wrap:anywhere}
 .shared-item small{display:block;color:var(--muted);font-size:12px}
</style>
