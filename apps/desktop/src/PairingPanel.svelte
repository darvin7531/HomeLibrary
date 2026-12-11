<script lang="ts">
 import {onMount} from 'svelte';
 import {invoke} from '@tauri-apps/api/core';
 type Pairing={role:'owner'|'guest';ready:boolean;offer:string;offer_fingerprint:string;request:string;request_fingerprint:string};
 let pairingState=$state<Pairing|null>(null);
 let loaded=$state(false);
 let busy=$state(false);
 let error=$state('');
 let notice=$state('');
 let offer=$state('');
 let offerFingerprint=$state('');
 let request=$state('');
 let requestFingerprint=$state('');
 let grant=$state('');
 let confirmed=$state(false);
 let {onJoined}:{onJoined:()=>void}=$props();
 async function run<T>(command:string,args:Record<string,unknown>,apply:(result:T)=>void){
  if(busy)return;
  busy=true;error='';notice='';
  try{apply(await invoke<T>(command,args));}
  catch(e){error=String(e);}
  finally{busy=false;}
 }
 function refresh(){void run<Pairing|null>('pairing_status',{},v=>{pairingState=v;loaded=true;});}
 onMount(refresh);
 function owner(){if(confirmed)void run<Pairing>('pairing_owner',{},v=>{pairingState=v;notice='Локальный владелец зарегистрирован.';});}
 function guest(){if(confirmed)void run<Pairing>('pairing_guest',{offer,fingerprint:offerFingerprint},v=>{pairingState=v;notice='Запрос создан. Передайте его владельцу.';});}
 function approve(){if(confirmed)void run<string>('pairing_approve',{request,fingerprint:requestFingerprint},v=>{grant=v;notice='Устройство одобрено. Передайте подтверждение клиенту.';});}
 function join(){void run<Pairing>('pairing_join',{grant},v=>{pairingState=v;notice='Общая библиотека подключена.';onJoined();});}
 function connect(){void run<void>('pairing_connect',{},()=>{notice='Сохранённые ключи загружены. Настройте TLS и сетевые службы ниже.';});}
</script>
<section class="details-panel">
 <div class="section-title"><h2>Привязка устройств</h2><span>{pairingState?.ready?'Зарегистрировано':pairingState?'Ожидает подтверждения':'Не настроено'}</span></div>
 <p>Первый вариант для двух устройств. Передавайте только публичные коды. Сравнивайте полный отпечаток по независимому доверенному каналу, например лично на обоих экранах. Приватные ключи приложение создаёт и хранит локально.</p>
 {#if error}<div class="message error" role="alert">{error}</div>{/if}
 {#if notice}<div class="message success" role="status">{notice}</div>{/if}
 {#if loaded}
  {#if !pairingState}
   <label class="confirm"><input type="checkbox" bind:checked={confirmed}/> Я понимаю, что привязка требует доверенной проверки отпечатков.</label>
   <div class="pair-section">
    <h3>1. Создать общую библиотеку на основном устройстве</h3>
    <p>Не удаляет существующие локальные книги. Уже записанный журнал операций требует отдельной миграции.</p>
    <button class="primary" disabled={busy||!confirmed} onclick={owner}>Создать владельца и ключи</button>
   </div>
   <div class="pair-section">
    <h3>2. Подготовить второе устройство</h3>
    <p>Присоединение доступно только к пустому локальному хранилищу. Получите приглашение и проверьте отпечаток у владельца.</p>
    <label>Код приглашения<textarea bind:value={offer} rows="3" maxlength="192"></textarea></label>
    <label>Проверенный отпечаток приглашения<input bind:value={offerFingerprint} maxlength="64"/></label>
    <button class="primary" disabled={busy||!confirmed||!offer||offerFingerprint.length!==64} onclick={guest}>Создать запрос</button>
   </div>
  {:else if pairingState.role==='owner'}
   {#if !pairingState.ready}
    <p>Регистрация владельца не завершена. Повторите настройку с сохранёнными ключами, не удаляя файлы.</p>
    <label class="confirm"><input type="checkbox" bind:checked={confirmed}/> Подтверждаю повтор регистрации.</label>
    <button class="primary" disabled={busy||!confirmed} onclick={owner}>Завершить регистрацию</button>
   {:else}
    <h3>Приглашение для второго устройства</h3>
    <label>Публичный код<textarea readonly value={pairingState.offer} rows="3"></textarea></label>
    <label>Отпечаток приглашения<input readonly value={pairingState.offer_fingerprint}/></label>
    <h3>Одобрить запрос второго устройства</h3>
    <label>Публичный запрос<textarea bind:value={request} rows="4" maxlength="512"></textarea></label>
    <label>Проверенный отпечаток запроса<input bind:value={requestFingerprint} maxlength="64"/></label>
    <label class="confirm"><input type="checkbox" bind:checked={confirmed}/> Я сравнил отпечаток с экраном второго устройства и одобряю его.</label>
    <button class="primary" disabled={busy||!confirmed||!request||requestFingerprint.length!==64} onclick={approve}>Подписать подтверждение</button>
    {#if grant}<label>Код подтверждения для клиента<textarea readonly value={grant} rows="6"></textarea></label>{/if}
   {/if}
  {:else if !pairingState.ready}
   <h3>Запрос на подключение</h3>
   <label>Публичный запрос<textarea readonly value={pairingState.request} rows="4"></textarea></label>
   <label>Отпечаток запроса<input readonly value={pairingState.request_fingerprint}/></label>
   <label>Подтверждение от владельца<textarea bind:value={grant} rows="6" maxlength="1216"></textarea></label>
   <button class="primary" disabled={busy||!grant} onclick={join}>Присоединиться к общей библиотеке</button>
  {:else}
   <p>Устройство присоединено к общей библиотеке.</p>
  {/if}
  {#if pairingState?.ready}
   <div class="pair-section"><button class="secondary" disabled={busy} onclick={connect}>Загрузить сохранённые ключи в LAN-сервис</button><p>TLS-сертификаты можно создать автоматически в настройках ниже. Автозапуска нет.</p></div>
  {/if}
 {/if}
 <button class="secondary" disabled={busy} onclick={refresh}>Обновить состояние привязки</button>
 {#if busy}<p role="status">Выполняется операция…</p>{/if}
</section>
<style>
 label{display:grid;gap:5px;font-size:13px;color:var(--muted);margin:10px 0}
 input:not([type=checkbox]),textarea{width:100%;min-width:0;background:#141b19;color:#e8ebe4;border:1px solid var(--border);border-radius:8px;padding:8px;font:inherit;overflow-wrap:anywhere}
 textarea{resize:vertical}.confirm{display:flex;align-items:center;gap:8px}.pair-section{padding:10px 0 16px;border-top:1px solid var(--border);margin-top:16px}h3{font-size:15px;margin-top:18px}
</style>
