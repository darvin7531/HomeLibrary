<script lang="ts">
 import {onMount,onDestroy} from 'svelte';
 import {client,type Book,type ActivityCursor,type ActivityEntry} from './client';
 let {busy,onBook}:{busy:boolean;onBook:(b:Book)=>void}=$props();
 let entries=$state<ActivityEntry[]>([]);
 let next=$state<ActivityCursor|null>(null);
 let pending=$state(false);
 let error=$state('');
 let generation=0;
 async function load(append=false){
  const token=++generation;pending=true;error='';
  try{
   const p=await client.activityPage(append?next:null);
   if(token!==generation)return;
   entries=append?[...entries,...p.entries.filter(e=>!entries.some(old=>old.session.id===e.session.id))]:p.entries;
   next=p.next;
  }catch(e){if(token===generation)error=String(e);}
  finally{if(token===generation)pending=false;}
 }
 onMount(()=>{void load();});
 onDestroy(()=>{generation++;});
 function duration(ms:number){
  const s=Math.floor(ms/1000);return Math.floor(s/60)+' мин '+s%60+' сек';
 }
 function percent(n:number,total:number){return total>0?Math.floor(n/total*100):0;}
</script>
<section class="details-panel">
 <div class="section-title"><h2>Локальные сеансы TXT</h2><button class="secondary" disabled={busy||pending} onclick={()=>void load()}>Обновить</button></div>
 <p>Покрытие оценивается по видимым участкам текста и времени в активном окне. Это оценка, а не доказательство прочтения. Данные не синхронизируются; входят в резервную копию.</p>
 {#if error}<p role="alert">{error}</p>{/if}
 {#if pending}<p role="status">Загрузка сеансов…</p>{/if}
 {#each entries as e (e.session.id)}
  <section class="details-panel">
   <h3>{e.book.title}</h3>
   <p>{e.pass_no?'Повторное чтение №'+e.pass_no:'До первого явного повторного чтения'}</p>
   <p>{new Date(e.session.opened_at).toLocaleString()} · открыто на {percent(e.session.opened_offset,e.book.bytes)}%</p>
   <p>Наблюдаемое время: {duration(e.session.active_ms)} · покрытие сеанса: {percent(e.session.covered_bytes,e.book.bytes)}%</p>
   <progress value={e.session.covered_bytes} max={e.book.bytes} aria-label="Покрытие текста сеанса"></progress>
   <button class="secondary" disabled={busy||pending} onclick={()=>onBook(e.book)}>Открыть с сохранённой позиции</button>
  </section>
 {:else}{#if !pending&&!error}<p>Нет локальных сеансов TXT.</p>{/if}{/each}
 {#if next}<button class="secondary" disabled={busy||pending} onclick={()=>void load(true)}>Ещё сеансы</button>{/if}
</section>
