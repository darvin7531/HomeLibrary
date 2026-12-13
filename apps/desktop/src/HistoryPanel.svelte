<script lang="ts">
 import {onMount,onDestroy} from 'svelte';
 import LocalActivityPanel from './LocalActivityPanel.svelte';
 import AudioActivityPanel from './AudioActivityPanel.svelte';
 import DocumentActivityPanel from './DocumentActivityPanel.svelte';
 import {client,type Book,type HistoryScope,type HistoryRun,type HistoryOp} from './client';
 let {busy,onBook}:{busy:boolean;onBook:(book:Book)=>void}=$props();
 let scopes=$state<HistoryScope[]>([]);
 let selected=$state('');
 let rows=$state<HistoryRun[]>([]);
 let next=$state<HistoryOp|null>(null);
 let complete=$state(true);
 let active=$state(false);
 let pending=$state(false);
 let error=$state('');
 let generation=0;
 function key(s:HistoryScope){return s.library+':'+s.epoch;}
 function runKey(r:HistoryRun){return r.start.origin+':'+r.start.seq;}
 function label(r:HistoryRun){
  if(r.unpublished_draft)return 'Есть неопубликованная позиция';
  return {none:'Нет позиции',incomplete:'Недостаточно данных',auto:'Есть обоснованный кандидат',ambiguous:'Несколько вариантов продолжения'}[r.recommendation];
 }
 async function page(scope:HistoryScope,append:boolean,token:number){
  const result=await client.historyPage(scope,append?next:null);
  if(token!==generation)return;
  rows=append?[...rows,...result.runs.filter(r=>!rows.some(old=>runKey(old)===runKey(r)))]:result.runs;
  next=result.next;complete=result.complete;active=result.active_scope;
 }
 async function load(append=false){
  const token=++generation;pending=true;error='';
  if(!append){rows=[];next=null;complete=true;}
  try{
   const scope=scopes.find(s=>key(s)===selected);
   if(scope)await page(scope,append,token);
  }catch(e){if(token===generation)error=String(e);}
  finally{if(token===generation)pending=false;}
 }
 async function refresh(){
  const token=++generation;pending=true;error='';rows=[];next=null;complete=true;
  try{
   const list=await client.historyScopes();
   if(token!==generation)return;
   scopes=list;
   const scope=list.find(s=>key(s)===selected)??list.find(s=>s.active)??list[0];
   selected=scope?key(scope):'';
   if(scope)await page(scope,false,token);
  }catch(e){if(token===generation)error=String(e);}
  finally{if(token===generation)pending=false;}
 }
 onMount(()=>{void refresh();});
 onDestroy(()=>{generation++;});
 function percent(offset:number,total:number){return total>0?Math.floor(offset/total*100):0;}
</script>
<section class="hero"><div><p class="eyebrow">СОХРАНЁННЫЙ ЖУРНАЛ</p><h1>История чтения</h1><p>Локальные наблюдения чтения TXT, EPUB, FB2, PDF и прослушивания аудио. Принятые события канонического журнала показаны отдельно.</p></div><button class="secondary" disabled={busy||pending} onclick={()=>void refresh()}>Обновить</button></section>
<LocalActivityPanel {busy} {onBook}/>
<DocumentActivityPanel {busy}/>
<AudioActivityPanel {busy}/>
<section class="details-panel">
 <h2>Канонический журнал</h2>
 {#if error}<p role="alert">{error}</p>{/if}
 {#if pending}<p role="status">Загрузка истории…</p>{/if}
 {#if scopes.length}
  <label>Журнал библиотеки
   <select bind:value={selected} disabled={busy||pending} onchange={()=>void load()}>
    {#each scopes as s (key(s))}<option value={key(s)}>{s.active?'Текущий':'Архивный'} · {s.epoch.slice(0,8)}</option>{/each}
   </select>
  </label>
  {#if !active}<p>Архивная история доступна для просмотра. Позиции не переносятся автоматически.</p>{/if}
  {#if !complete}<p role="status">В журнале есть неполные или отклонённые сведения; автоматический выбор позиции не предлагается.</p>{/if}
 {:else if !pending&&!error}<p>Пока нет сохранённых журналов истории. Список недавних книг не считается историей чтения.</p>{/if}
 {#each rows as r (runKey(r))}
  <section class="details-panel">
   <div class="section-title"><h2>{r.book?.title??'TXT · '+r.edition.slice(0,8)}</h2><span>{r.kind==='reread'?'Перечитывание':'Первое чтение'}</span></div>
   <p>{r.opened_events} открытий · {r.active_events} активных событий · {r.coverage_events} интервалов покрытия</p>
   <progress value={r.covered_bytes} max={r.byte_len} aria-label="Покрытие текста"></progress>
   <p>Покрытие по журналу: {percent(r.covered_bytes,r.byte_len)}% ({r.covered_bytes} из {r.byte_len} байт). Не доказательство прочтения или длительности.</p>
   <p>{label(r)}</p>
   {#each r.candidates as c (c.id.origin+':'+c.id.seq)}
    <div class="audiobook-entry"><strong>{c.kind==='opened'?'Открытие':'Активная позиция'} · {percent(c.offset,r.byte_len)}%</strong><small>Сеанс {c.session.slice(0,8)} · узел {c.id.origin.slice(0,8)}{c.conflicting_lineage?' · конфликт линии':''}</small></div>
   {/each}
   {#if r.candidate_count>r.candidates.length}<p>Показано {r.candidates.length} из {r.candidate_count} кандидатов.</p>{/if}
   {#if r.book}<button class="secondary" disabled={busy||pending} onclick={()=>{if(r.book)onBook(r.book);}}>Открыть с локальной сохранённой позиции</button>{:else}<p>Нет соответствующего локального издания.</p>{/if}
  </section>
 {:else}{#if selected&&!pending&&!error}<p>Нет принятых сеансов TXT в этом журнале.</p>{/if}{/each}
 {#if next}<button class="secondary" disabled={busy||pending} onclick={()=>void load(true)}>Ещё записи</button>{/if}
</section>
