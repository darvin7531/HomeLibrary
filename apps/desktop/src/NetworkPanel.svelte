<script lang="ts">
 import {onMount} from 'svelte';
 import {invoke} from '@tauri-apps/api/core';
 import type {LocalIdentity} from './client';
 let {identity}:{identity:LocalIdentity|null}=$props();
 type Asset={edition:string;received:number;total:number};
 type Status={configured:boolean;device:string|null;members:string[];listening:boolean;listen_address:string|null;handled:number;listener_failed:number;listener_error:string|null;running:boolean;syncing:boolean;successful_passes:number;failed_passes:number;sync_error:string|null;received:number;sent:number;downloaded:number;already_present:number;downloaded_bytes:number;asset_failures:{edition:string;error:string}[];active_asset:Asset|null};
 let status=$state<Status|null>(null);
 let trust=$state({library:'',epoch:'',authority:'',authority_key:'',device:''});
 let bind=$state('127.0.0.1:41230');
 let endpoint=$state({address:'127.0.0.1:41230',name:'localhost',device:'',interval_seconds:60,download_assets:false});
 let busy=$state(false);
 let polling=false;
 let error=$state('');
 let confirmed=$state(false);
 $effect(()=>{if(identity&&!trust.library)trust.library=identity.library_id;});
 async function refresh(){
  if(busy||polling)return;
  polling=true;
  try{status=await invoke<Status>('network_status');}
  catch(e){error=String(e);}
  finally{polling=false;}
 }
 onMount(()=>{void refresh();const timer=setInterval(()=>void refresh(),1500);return()=>clearInterval(timer);});
 async function run(command:string,args:Record<string,unknown>={}){
  if(busy||polling)return;
  busy=true;error='';
  try{status=await invoke<Status>(command,args);}
  catch(e){error=String(e);}
  finally{busy=false;}
 }
 function load(){if(confirmed)void run('network_load',{trust:$state.snapshot(trust)});}
 function start(){void run('network_sync',{endpoint:$state.snapshot(endpoint)});}
 function size(n:number){return (n/1048576).toFixed(2)+' МиБ';}
</script>
<section class="details-panel">
 <div class="section-title"><h2>LAN-синхронизация</h2><span>{status?.configured?'Ключ загружен':'Не настроена'}</span></div>
 <p>Ручной режим для уже зарегистрированных устройств. Первичная регистрация и обмен сертификатами пока выполняются вне интерфейса. Данные не отправляются, пока вы явно не запустите службу.</p>
 {#if error}<div class="message error" role="alert">{error}<button onclick={()=>error=''} aria-label="Закрыть ошибку">×</button></div>{/if}
 {#if !status?.configured}
  <form class="network-form" onsubmit={e=>{e.preventDefault();load();}}>
   <label>UUID общей библиотеки<input required bind:value={trust.library} disabled={busy}/></label>
   <label>UUID эпохи доверия<input required bind:value={trust.epoch} disabled={busy}/></label>
   <label>UUID владельца доверия<input required bind:value={trust.authority} disabled={busy}/></label>
   <label>Публичный ключ владельца (64 hex)<input required minlength="64" maxlength="64" bind:value={trust.authority_key} disabled={busy}/></label>
   <label>UUID зарегистрированного устройства<input required bind:value={trust.device} disabled={busy}/></label>
   <label class="network-check"><input type="checkbox" bind:checked={confirmed} disabled={busy}/> Я проверил эти сведения через доверенный канал.</label>
   <button class="primary" type="submit" disabled={busy||!confirmed}>Выбрать локальный ключ устройства</button>
  </form>
  <p>Файл ключа: 32 байта Ed25519, права 600. Ключ остаётся в памяти нативного процесса; приложение не сохраняет его в настройках. После перезапуска потребуется загрузить его заново.</p>
 {:else}
  <p>Локальное устройство: <code>{status.device}</code></p>
  <button class="secondary" disabled={busy} onclick={()=>void run('network_stop',{service:'all'})}>Остановить службы и выгрузить ключ</button>
  <div class="network-columns">
   <div>
    <h3>Приём соединений</h3>
    <form class="network-form" onsubmit={e=>{e.preventDefault();void run('network_listen',{bind});}}>
     <label>Локальный IP:порт<input required bind:value={bind} disabled={busy||status.listening}/></label>
     <button class="primary" disabled={busy||status.listening}>Выбрать сертификат и запустить</button>
    </form>
    <p>{status.listening?'Слушает '+status.listen_address:'Не запущен'} · запросы {status.handled}, ошибки {status.listener_failed}</p>
    {#if status.listener_error}<p role="alert">{status.listener_error}</p>{/if}
    <button class="secondary" disabled={busy||!status.listen_address} onclick={()=>void run('network_stop',{service:'listener'})}>Остановить приём</button>
   </div>
   <div>
    <h3>Обмен с устройством</h3>
    <form class="network-form" onsubmit={e=>{e.preventDefault();start();}}>
     <label>Удалённый IP:порт<input required bind:value={endpoint.address} disabled={busy||status.running}/></label>
     <label>Имя в TLS-сертификате<input required bind:value={endpoint.name} disabled={busy||status.running}/></label>
     <label>Доверенное устройство<select required bind:value={endpoint.device} disabled={busy||status.running}><option value="">Выбрать</option>{#each status.members.filter(id=>id!==status?.device) as id}<option value={id}>{id}</option>{/each}</select></label>
     <label>Интервал (сек.)<input type="number" min="5" max="86400" required bind:value={endpoint.interval_seconds} disabled={busy||status.running}/></label>
     <label class="network-check"><input type="checkbox" bind:checked={endpoint.download_assets} disabled={busy||status.running}/> Скачивать также файлы книг и аудио</label>
     <button class="primary" disabled={busy||status.running||!endpoint.device}>Выбрать доверенный CA и запустить</button>
    </form>
    <p>{status.syncing?'Идёт обмен':status.running?'Ожидание следующего прохода':'Не запущен'}</p>
    <button class="secondary" disabled={busy||!status.running} onclick={()=>void run('network_stop',{service:'sync'})}>Остановить обмен</button>
   </div>
  </div>
  <h3>Последний проход</h3>
  <p>Успешных: {status.successful_passes} · ошибок: {status.failed_passes} · получено операций: {status.received} · отправлено: {status.sent}</p>
  {#if status.sync_error}<div class="message error" role="alert">{status.sync_error}</div>{/if}
  <h3>Загрузки</h3>
  {#if status.active_asset}
   <p>Издание {status.active_asset.edition}: {size(status.active_asset.received)} из {size(status.active_asset.total)}</p>
   <progress value={status.active_asset.received} max={status.active_asset.total} aria-label="Загрузка файла"></progress>
  {:else}<p>Активных загрузок нет.</p>{/if}
  <p>Скачано: {status.downloaded} ({size(status.downloaded_bytes)}) · уже было: {status.already_present}</p>
  {#each status.asset_failures as failure}<p role="alert">{failure.edition}: {failure.error}</p>{/each}
  <p>Передаются только уже опубликованные подписанные записи и файлы общей библиотеки. Локальный импорт пока не публикуется автоматически.</p>
 {/if}
 {#if busy}<p role="status">Выполняется операция. Остановка может дождаться текущего сетевого запроса.</p>{/if}
</section>
<style>
 .network-form{display:grid;gap:12px}.network-form label{display:grid;gap:5px;font-size:13px;color:var(--muted)}
 .network-form input:not([type=checkbox]),.network-form select{min-width:0;width:100%;padding:8px 10px;border:1px solid var(--border);background:#141b19;color:#e8ebe4;border-radius:8px;font:inherit}
 .network-form .network-check{display:flex;align-items:center;gap:8px}.network-columns{display:grid;grid-template-columns:repeat(auto-fit,minmax(240px,1fr));gap:22px;margin-top:20px}.network-columns>div{min-width:0}
 h3{font-size:15px;margin-top:20px}code{overflow-wrap:anywhere}
</style>
