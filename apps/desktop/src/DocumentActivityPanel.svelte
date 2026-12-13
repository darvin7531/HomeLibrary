<script lang="ts">
 import {onMount,onDestroy} from 'svelte';
 import {client,type ActivityCursor,type DocumentActivityEntry} from './client';
 let {busy}:{busy:boolean}=$props();
 let entries=$state<DocumentActivityEntry[]>([]);
 let next=$state<ActivityCursor|null>(null);
 let pending=$state(false);
 let error=$state('');
 let generation=0;
 async function load(append=false){
  const token=++generation;pending=true;error='';
  try{
   const p=await client.documentActivityPage(append?next:null);
   if(token!==generation)return;
   entries=append?[...entries,...p.entries.filter(e=>!entries.some(old=>old.session.id===e.session.id))]:p.entries;
   next=p.next;
  }catch(e){if(token===generation)error=String(e);}
  finally{if(token===generation)pending=false;}
 }
 onMount(()=>{void load();});
 onDestroy(()=>{generation++;});
 function duration(ms:number){const s=Math.floor(ms/1000);return Math.floor(s/60)+' мин '+s%60+' сек';}
 function percent(n:number,total:number){return total>0?Math.floor(n/total*100):0;}
</script>
<section class="details-panel">
 <div class="section-title"><h2>Локальные сеансы EPUB, FB2 и PDF</h2><button class="secondary" disabled={busy||pending} onclick={()=>void load()}>Обновить</button></div>
 <p>EPUB/FB2: наблюдаемое покрытие нормализованного текста. PDF: просмотренные участки изображения страницы; только страницы, все четыре полосы которых наблюдались достаточно долго. Не доказательство прочтения.</p>
 {#if error}<p role="alert">{error}</p>{/if}
 {#if pending}<p role="status">Загрузка сеансов…</p>{/if}
 {#each entries as e (e.session.id)}
  <section class="details-panel">
   <h3>{e.title} · {e.format.toUpperCase()}</h3>
   <p>{e.pass_no?'Повторное чтение №'+e.pass_no:'До первого явного повторного чтения'}</p>
   <p>{new Date(e.session.opened_at).toLocaleString()} · {e.format==='pdf'?'открыта страница '+(e.session.opened_offset+1):'открыто на '+percent(e.session.opened_offset,e.total)+'%'}</p>
   <p>Наблюдаемое время: {duration(e.session.active_ms)} · {e.format==='pdf'?'просмотрено страниц: '+e.session.covered_bytes+' из '+e.total:'покрытие текста: '+percent(e.session.covered_bytes,e.total)+'%'}</p>
   <progress value={e.session.covered_bytes} max={e.total} aria-label="Наблюдаемое покрытие"></progress>
  </section>
 {:else}{#if !pending&&!error}<p>Нет локальных сеансов документов.</p>{/if}{/each}
 {#if next}<button class="secondary" disabled={busy||pending} onclick={()=>void load(true)}>Ещё сеансы</button>{/if}
</section>
