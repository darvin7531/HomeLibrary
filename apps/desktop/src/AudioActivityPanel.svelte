<script lang="ts">
 import {onMount,onDestroy} from 'svelte';
 import {client,type ActivityCursor,type AudioActivityEntry} from './client';
 let {busy}:{busy:boolean}=$props();
 let entries=$state<AudioActivityEntry[]>([]);
 let next=$state<ActivityCursor|null>(null);
 let pending=$state(false);
 let error=$state('');
 let generation=0;
 async function load(append=false){
  const token=++generation;pending=true;error='';
  try{
   const p=await client.audioActivityPage(append?next:null);
   if(token!==generation)return;
   entries=append?[...entries,...p.entries.filter(e=>!entries.some(old=>old.id===e.id))]:p.entries;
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
 <div class="section-title"><h2>Локальные сеансы аудио</h2><button class="secondary" disabled={busy||pending} onclick={()=>void load()}>Обновить</button></div>
 <p>Интервалы нативного воспроизведения по отдельным главам или файлам. Повторное прослушивание увеличивает время, но не покрытие. Паузы, скачки позиции и неизвестные интервалы не засчитываются. История локальная.</p>
 {#if error}<p role="alert">{error}</p>{/if}
 {#if pending}<p role="status">Загрузка аудиосеансов…</p>{/if}
 {#each entries as e (e.id)}
  <section class="details-panel">
   <h3>{e.group_title?e.group_title+' · '+e.title:e.title}</h3>
   <p>{new Date(e.opened_at).toLocaleString()} · начало наблюдения: {duration(e.opened_offset)}</p>
   <p>Время прослушивания: {duration(e.active_ms)} · покрытие файла: {duration(e.covered_ms)} из {duration(e.duration_ms)} ({percent(e.covered_ms,e.duration_ms)}%)</p>
   <progress value={e.covered_ms} max={e.duration_ms} aria-label="Покрытие аудиосеанса"></progress>
  </section>
 {:else}{#if !pending&&!error}<p>Нет наблюдаемых интервалов аудио.</p>{/if}{/each}
 {#if next}<button class="secondary" disabled={busy||pending} onclick={()=>void load(true)}>Ещё аудиосеансы</button>{/if}
</section>
