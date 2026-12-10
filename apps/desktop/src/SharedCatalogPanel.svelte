<script lang="ts">
 import {invoke} from '@tauri-apps/api/core';
 import {client,type MediaItem} from './client';
 type Entry={edition:string;title:string;author:string;format:string|null;bytes:number|null;available:boolean;local:boolean};
 type Page={items:Entry[];next:string|null};
 let {onAttached}:{onAttached:(item:MediaItem)=>void}=$props();
 let items=$state<Entry[]>([]);let next=$state<string|null>(null);
 let local=$state<MediaItem[]>([]);let localNext=$state<string|null>(null);let selected=$state('');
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
 function refresh(){void run(async()=>{await fetchShared(true);await fetchLocal(true);ready=true;});}
 function publish(){void run(async()=>{
  if(!selected)return;
  await invoke('shared_publish',{id:selected});
  await fetchShared(true);notice='Издание опубликовано. Синхронизация передаст подписанные данные и файл.';
 });}
 function attach(id:string){void run(async()=>{
  const item=await invoke<MediaItem>('shared_attach',{id});
  await fetchShared(true);onAttached(item);notice='Файл добавлен в локальную коллекцию.';
 });}
</script>
<section class="details-panel">
 <div class="section-title"><h2>Общая библиотека</h2><button class="secondary" disabled={busy} onclick={refresh}>Обновить</button></div>
 <p>После привязки устройства опубликуйте уже импортированное издание. На другом устройстве включите загрузку файлов в LAN-синхронизации, затем добавьте скачанное издание в коллекцию.</p>
 {#if error}<div class="message error" role="alert">{error}</div>{/if}
 {#if notice}<div class="message success" role="status">{notice}</div>{/if}
 {#if ready}
  <label>Локальный файл для публикации
   <select bind:value={selected} disabled={busy}><option value="">Выберите книгу или аудио</option>{#each local as item (item.id)}<option value={item.id}>{item.title} · {item.format.toUpperCase()}</option>{/each}</select>
  </label>
  <div class="import-actions"><button class="primary" disabled={busy||!selected} onclick={publish}>Опубликовать выбранное</button>{#if localNext}<button class="secondary" disabled={busy} onclick={()=>void run(()=>fetchLocal(false))}>Ещё локальные файлы</button>{/if}</div>
  <p>Название, автор и описание публикуются как первоначальные сведения. Последующие локальные правки не изменяют общую запись.</p>
  {#if !items.length}<p>Общий каталог пока пуст.</p>{/if}
  {#each items as item (item.edition)}
   <div class="shared-item"><div><strong>{item.title}</strong><small>{item.author||'Автор не указан'} · {item.format?.toUpperCase()??'Формат пока неизвестен'} · {item.bytes===null?'':(item.bytes/1048576).toFixed(1)+' МиБ'}</small><small>{item.local?'В локальной коллекции':item.available?'Файл скачан':'Ожидает загрузки'}</small></div>
   {#if item.available&&!item.local&&item.format!=='txt'}<button class="secondary" disabled={busy} onclick={()=>attach(item.edition)}>Добавить в коллекцию</button>{/if}</div>
  {/each}
  {#if next}<button class="secondary" disabled={busy} onclick={()=>void run(()=>fetchShared(false))}>Ещё издания</button>{/if}
 {/if}
 <p>Пока поддерживается публикация EPUB, FB2, PDF и аудио; TXT использует отдельный маршрут. Позиции чтения остаются локальными.</p>
</section>
<style>
 label{display:grid;gap:6px;color:var(--muted);font-size:13px;margin:12px 0}
 select{width:100%;min-width:0;background:#141b19;color:#e8ebe4;border:1px solid var(--border);border-radius:8px;padding:9px}
 .shared-item{display:flex;justify-content:space-between;align-items:center;gap:10px;border-top:1px solid var(--border);padding:12px 0;overflow-wrap:anywhere}
 .shared-item small{display:block;color:var(--muted);font-size:12px}
</style>
