<script lang="ts">
 import {onMount} from 'svelte';
 import {client,type TxtActivity} from './client';
 import {splitBlocks,observe,normalizeSpans,IDLE_MS,type Span,type ObservationState} from './reader-observation';
 let {session,kind,text,offset,paused,onError}:{session:TxtActivity;kind:'txt'|'ebook';text:string;offset:number;paused:boolean;onError:(message:string)=>void}=$props();
 let blocks=$derived(splitBlocks(text,offset));
 let container=$state<HTMLSpanElement|null>(null);
 const observation:ObservationState={visible:new Map()};
 let revision=0,elapsed=0,spans:Span[]=[],failed=false,stopped=false;
 let last=0,lastInput=0,lastOffset=-1,lastText='';
 let pendingWrite:Promise<void>|null=null;
 function reset(){observation.visible.clear();last=performance.now();}
 function input(){lastInput=performance.now();}
 function scrolled(){input();reset();}
 function fullyVisible(el:HTMLElement):boolean{
  const rects=Array.from(el.getClientRects()).filter(r=>r.width>0&&r.height>0);
  if(!rects.length)return false;
  let left=0,top=0,right=window.innerWidth,bottom=window.innerHeight;
  for(let parent=el.parentElement;parent;parent=parent.parentElement){
   const style=getComputedStyle(parent);
   if(/auto|scroll|hidden|clip/.test(style.overflowX+' '+style.overflowY)){
    const r=parent.getBoundingClientRect();
    if(/auto|scroll|hidden|clip/.test(style.overflowX)){left=Math.max(left,r.left+parent.clientLeft);right=Math.min(right,r.left+parent.clientLeft+parent.clientWidth);}
    if(/auto|scroll|hidden|clip/.test(style.overflowY)){top=Math.max(top,r.top+parent.clientTop);bottom=Math.min(bottom,r.top+parent.clientTop+parent.clientHeight);}
   }
  }
  return rects.every(r=>r.left>=left&&r.right<=right&&r.top>=top&&r.bottom<=bottom&&el.contains(document.elementFromPoint((r.left+r.right)/2,(r.top+r.bottom)/2)));
 }
 function flush():Promise<void>{
  if(pendingWrite)return pendingWrite;
  if(failed||elapsed<=0)return Promise.resolve();
  const batchMs=elapsed,batchSpans=spans;
  elapsed=0;spans=[];
  const job=Promise.resolve().then(async()=>{
   try{
    const result=await (kind==='ebook'?client.recordEbookActivity:client.activityRecord)(session.id,revision,batchMs,batchSpans);
    revision=result.revision;
   }catch(e){
    failed=true;elapsed=0;spans=[];
    if(!stopped)onError('Запись локальной истории остановлена: '+String(e));
   }finally{pendingWrite=null;}
  });
  pendingWrite=job;return job;
 }
 export async function flushPending(){await flush();await flush();}
 function tick(){
  const now=performance.now(),delta=now-last;last=now;
  if(lastOffset!==offset||lastText!==text){lastOffset=offset;lastText=text;observation.visible.clear();return;}
  if(!container||failed||stopped||paused||document.visibilityState!=='visible'||!document.hasFocus()||now-lastInput>IDLE_MS||elapsed>=10_000){
   observation.visible.clear();return;
  }
  const visible=new Set<number>();
  for(const el of container.querySelectorAll<HTMLElement>('[data-observed-start]')){
   if(fullyVisible(el))visible.add(Number(el.dataset.observedStart));
  }
  const observed=observe(observation,blocks,visible,delta,true);
  elapsed+=observed.activeMs;
  spans=normalizeSpans([...spans,...observed.spans]);
  if(spans.length>64){failed=true;elapsed=0;spans=[];onError('Запись истории остановлена: слишком много раздельных участков.');return;}
  if(elapsed>=5000||observed.spans.length>0)void flush();
 }
 onMount(()=>{
  revision=session.revision;lastInput=performance.now();reset();
  const events=['pointerdown','keydown','touchstart'] as const;
  for(const event of events)window.addEventListener(event,input,{capture:true,passive:true});
  window.addEventListener('scroll',scrolled,{capture:true,passive:true});window.addEventListener('resize',reset);
  window.addEventListener('blur',reset);window.addEventListener('focus',reset);document.addEventListener('visibilitychange',reset);
  const timer=window.setInterval(tick,1000);
  return ()=>{
   stopped=true;clearInterval(timer);reset();
   for(const event of events)window.removeEventListener(event,input,true);
   window.removeEventListener('scroll',scrolled,true);window.removeEventListener('resize',reset);
   window.removeEventListener('blur',reset);window.removeEventListener('focus',reset);document.removeEventListener('visibilitychange',reset);
   void flushPending();
  };
 });
</script>
<span bind:this={container}>{#each blocks as b (b.start)}<span data-observed-start={b.start}>{b.text}</span>{/each}{#if !text}Конец книги{/if}</span>
