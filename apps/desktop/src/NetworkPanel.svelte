<script lang="ts">
 import {onMount} from 'svelte';
 import {invoke} from '@tauri-apps/api/core';
 import type {LocalIdentity} from './client';
 let {identity,android=false}:{identity:LocalIdentity|null;android?:boolean}=$props();
 type Asset={edition:string;received:number;total:number};
 type Status={configured:boolean;device:string|null;members:string[];listening:boolean;listen_address:string|null;handled:number;listener_failed:number;listener_error:string|null;running:boolean;syncing:boolean;successful_passes:number;failed_passes:number;sync_error:string|null;received:number;sent:number;bookmark_received:number;bookmark_sent:number;downloaded:number;attached:number;already_present:number;downloaded_bytes:number;asset_failures:{edition:string;error:string}[];active_asset:Asset|null};
 type ProgressStatus={enabled:boolean;pending:number;in_flight:boolean;published:number;skipped:number;failed:number;dropped:number;last_error:string|null};
 let progressStatus=$state<ProgressStatus|null>(null);
 let progressBusy=$state(false);
 let progressError=$state('');
 async function setProgress(enabled:boolean){
  if(progressBusy)return;progressBusy=true;progressError='';
  try{progressStatus=await invoke<ProgressStatus>('auto_progress_set',{enabled});}
  catch(e){progressError=String(e);}
  finally{progressBusy=false;}
 }
 let status=$state<Status|null>(null);
 let trust=$state({library:'',epoch:'',authority:'',authority_key:'',device:''});
 let bind=$state('127.0.0.1:41230');
 let endpoint=$state({address:'127.0.0.1:41230',name:'localhost',device:'',interval_seconds:60,download_assets:false,download_bookmarks:false,auto_attach:false});
 let busy=$state(false);
 let polling=false;
 let error=$state('');
 let confirmed=$state(false);
 let manualTls=$state(false);
 let localOffer=$state('');
 let remoteOffer=$state('');
 async function generateOffer(){
  if(busy||polling)return;busy=true;error='';
  try{localOffer=await invoke<string>('network_tls_offer');}catch(e){error=String(e);}finally{busy=false;}
 }
 $effect(()=>{if(identity&&!trust.library)trust.library=identity.library_id;});
 async function refresh(){
  if(busy||polling)return;
  polling=true;
  try{
   status=await invoke<Status>('network_status');
   if(!progressBusy)progressStatus=await invoke<ProgressStatus>('auto_progress_status');
  }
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
 function start(){if(manualTls)void run('network_sync',{endpoint:$state.snapshot(endpoint)});else void run('network_sync_auto',{endpoint:{...$state.snapshot(endpoint),offer:remoteOffer}});}
 function size(n:number){return (n/1048576).toFixed(2)+' МиБ';}
</script>
<section class="details-panel">
 <div class="section-title"><h2>LAN-синхронизация</h2><span>{status?.configured?'Ключ загружен':'Не настроена'}</span></div>
 <div class="details-panel">
  <h3>Автоматическая публикация прогресса</h3>
  <p>После включения изменения сохранённых позиций уже опубликованных книг будут подписываться примерно раз в минуту. {android?'Позиции аудио пока публикуются вручную.':'Позиции аудио тоже публикуются автоматически.'} Личные неопубликованные книги не публикуются. Передача происходит при обычной LAN-синхронизации, а для EPUB, FB2, PDF и аудио нужен включённый обмен закладками.</p>
  {#if progressStatus}
   <label class="network-check"><input type="checkbox" checked={progressStatus.enabled} disabled={progressBusy||progressStatus.in_flight&&!progressStatus.enabled} onchange={(e)=>void setProgress(e.currentTarget.checked)}/> Автоматически делиться сохранённым прогрессом в этом сеансе</label>
   <p>Ожидает: {progressStatus.pending} · обработано: {progressStatus.published} · пропущено: {progressStatus.skipped} · ошибок: {progressStatus.failed} · очередь переполнена: {progressStatus.dropped}</p>
   {#if progressStatus.in_flight}<p role="status">Обрабатывается сохранённая позиция.</p>{/if}
   {#if progressStatus.last_error}<p role="alert">{progressStatus.last_error}</p>{/if}
  {/if}
  {#if progressError}<p role="alert">{progressError}</p>{/if}
  <p>Настройка выключена после каждого перезапуска. При выключении или выходе необработанная очередь очищается, уже начатая операция может завершиться. Локальные позиции сохраняются в любом случае. Полученные закладки применяются только вручную.</p>
 </div>
 <p>После привязки загрузите сохранённые ключи. {android?'Подключитесь к Linux-устройству, на котором запущен приём соединений, по его IP:порту и подписанному публичному TLS-коду. Android пока инициирует обмен: журнал и закладки передаются в обе стороны, файлы скачиваются с Linux. Для обратной передачи файлов потребуется режим приёма соединений на Android.':'Приложение может самостоятельно создать TLS-сертификаты, а доверие к сертификату другого устройства проверяет по подписанному публичному коду.'} Данные не отправляются до явного запуска службы.</p>
 {#if error}<div class="message error" role="alert">{error}<button onclick={()=>error=''} aria-label="Закрыть ошибку">×</button></div>{/if}
 {#if !status?.configured}
  {#if android}<p>Используйте кнопку загрузки сохранённых ключей в разделе привязки устройств.</p>{:else}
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
  {/if}
 {:else}
  <p>Локальное устройство: <code>{status.device}</code></p>
  <button class="secondary" disabled={busy} onclick={()=>void run('network_stop',{service:'all'})}>Остановить службы и выгрузить ключ</button>
  {#if !android}
  <label class="network-check"><input type="checkbox" bind:checked={manualTls} disabled={busy||status.running||status.listening}/> Ручные TLS-сертификаты (расширенный режим)</label>
  {#if !manualTls}
   <div class="network-form">
    <button class="secondary" disabled={busy} onclick={generateOffer}>Создать / показать публичный TLS-код</button>
    {#if localOffer}<label>Код для второго устройства<textarea readonly rows="4" value={localOffer}></textarea></label>{/if}
    <p>Передайте этот публичный код второму зарегистрированному устройству. Секретный ключ остаётся локально.</p>
   </div>
  {/if}
  {/if}
  <div class="network-columns">
   {#if !android}
   <div>
    <h3>Приём соединений</h3>
    <form class="network-form" onsubmit={e=>{e.preventDefault();void run(manualTls?'network_listen':'network_listen_auto',{bind});}}>
     <label>Локальный IP:порт<input required bind:value={bind} disabled={busy||status.listening}/></label>
     <button class="primary" disabled={busy||status.listening}>{manualTls?'Выбрать сертификат и запустить':'Запустить с локальным сертификатом'}</button>
    </form>
    <p>{status.listening?'Слушает '+status.listen_address:'Не запущен'} · запросы {status.handled}, ошибки {status.listener_failed}</p>
    {#if status.listener_error}<p role="alert">{status.listener_error}</p>{/if}
    <button class="secondary" disabled={busy||!status.listen_address} onclick={()=>void run('network_stop',{service:'listener'})}>Остановить приём</button>
   </div>
   {/if}
   <div>
    <h3>Обмен с устройством</h3>
    <form class="network-form" onsubmit={e=>{e.preventDefault();start();}}>
     <label>Удалённый IP:порт<input required bind:value={endpoint.address} disabled={busy||status.running}/></label>
     {#if manualTls}<label>Имя в TLS-сертификате<input required bind:value={endpoint.name} disabled={busy||status.running}/></label>
     {:else}<label>Публичный TLS-код второго устройства<textarea required rows="4" maxlength="33000" bind:value={remoteOffer} disabled={busy||status.running}></textarea></label>{/if}
     <label>Доверенное устройство<select required bind:value={endpoint.device} disabled={busy||status.running}><option value="">Выбрать</option>{#each status.members.filter(id=>id!==status?.device) as id}<option value={id}>{id}</option>{/each}</select></label>
     <label>Интервал (сек.)<input type="number" min="5" max="86400" required bind:value={endpoint.interval_seconds} disabled={busy||status.running}/></label>
     <label class="network-check"><input type="checkbox" bind:checked={endpoint.download_assets} disabled={busy||status.running}/> Скачивать также файлы книг и аудио</label>
     <label class="network-check"><input type="checkbox" bind:checked={endpoint.auto_attach} disabled={busy||status.running||!endpoint.download_assets}/> Автоматически добавлять проверенные файлы в коллекцию</label>
     <label class="network-check"><input type="checkbox" bind:checked={endpoint.download_bookmarks} disabled={busy||status.running}/> Обмениваться закладками EPUB, FB2, PDF и аудио (оба устройства должны быть обновлены)</label>
     <button class="primary" disabled={busy||status.running||!endpoint.device||(!manualTls&&!remoteOffer.trim())}>{manualTls?'Выбрать доверенный CA и запустить':'Проверить код и запустить обмен'}</button>
    </form>
    <p>{status.syncing?'Идёт обмен':status.running?'Ожидание следующего прохода':'Не запущен'}</p>
    <button class="secondary" disabled={busy||!status.running} onclick={()=>void run('network_stop',{service:'sync'})}>Остановить обмен</button>
   </div>
  </div>
  <h3>Последний проход</h3>
  <p>Успешных: {status.successful_passes} · ошибок: {status.failed_passes} · получено операций: {status.received} · отправлено: {status.sent}</p>
  <p>Обновлено закладок: получено {status.bookmark_received}, отправлено {status.bookmark_sent}</p>
  {#if status.sync_error}<div class="message error" role="alert">{status.sync_error}</div>{/if}
  <h3>Загрузки</h3>
  {#if status.active_asset}
   <p>Издание {status.active_asset.edition}: {size(status.active_asset.received)} из {size(status.active_asset.total)}</p>
   <progress value={status.active_asset.received} max={status.active_asset.total} aria-label="Загрузка файла"></progress>
  {:else}<p>Активных загрузок нет.</p>{/if}
  <p>Скачано: {status.downloaded} ({size(status.downloaded_bytes)}) · уже было: {status.already_present} · добавлено в коллекцию: {status.attached}</p>
  {#each status.asset_failures as failure}<p role="alert">{failure.edition}: {failure.error}</p>{/each}
  <p>Передаются только уже опубликованные подписанные записи и файлы общей библиотеки. Локальный импорт пока не публикуется автоматически.</p>
 {/if}
 {#if busy}<p role="status">Выполняется операция. Остановка может дождаться текущего сетевого запроса.</p>{/if}
</section>
<style>
 .network-form{display:grid;gap:12px}.network-form label{display:grid;gap:5px;font-size:13px;color:var(--muted)}
 .network-form input:not([type=checkbox]),.network-form select,.network-form textarea{min-width:0;width:100%;padding:8px 10px;border:1px solid var(--border);background:#141b19;color:#e8ebe4;border-radius:8px;font:inherit}
 .network-form .network-check{display:flex;align-items:center;gap:8px}.network-columns{display:grid;grid-template-columns:repeat(auto-fit,minmax(240px,1fr));gap:22px;margin-top:20px}.network-columns>div{min-width:0}
 h3{font-size:15px;margin-top:20px}code{overflow-wrap:anywhere}
</style>
