<script lang="ts">
 import {onMount} from 'svelte';
 import {client,type TxtActivity,type ActivitySpan} from './client';
 import {IDLE_MS,normalizeSpans} from './reader-observation';
 import {PDF_BANDS,observePdf,type PdfObservationState} from './pdf-observation';
 let {session,page,paused,onError}:{session:TxtActivity;page:number;paused:boolean;onError:(message:string)=>void}=$props();
 const observation:PdfObservationState={seen:new Set(),dwell:new Map(),credited:false};
 let revision=0,elapsed=0,spans:ActivitySpan[]=[],failed=false,stopped=false,last=0,lastInput=0,lastPage=0;
 let pendingWrite:Promise<void>|null=null;
 function reset(){observation.dwell.clear();last=performance.now();}
 function input(){lastInput=performance.now();}
 function scrolled(){input();reset();}
 function visibleBands(img:HTMLImageElement):Set<number>{
  const r=img.getBoundingClientRect();const visible=new Set<number>();
  if(!img.complete||img.naturalWidth===0||r.width<=0||r.height<=0)return visible;
  let left=0,top=0,right=window.innerWidth,bottom=window.innerHeight;
  for(let parent=img.parentElement;parent;parent=parent.parentElement){
   const style=getComputedStyle(parent),b=parent.getBoundingClientRect();
   if(/auto|scroll|hidden|clip/.test(style.overflowX)){left=Math.max(left,b.left+parent.clientLeft);right=Math.min(right,b.left+parent.clientLeft+parent.clientWidth);}
   if(/auto|scroll|hidden|clip/.test(style.overflowY)){top=Math.max(top,b.top+parent.clientTop);bottom=Math.min(bottom,b.top+parent.clientTop+parent.clientHeight);}
  }
  for(let i=0;i<PDF_BANDS;i++){
   const y0=r.top+i*r.height/PDF_BANDS,y1=r.top+(i+1)*r.height/PDF_BANDS;
   if(r.left<left||r.right>right||y0<top||y1>bottom)continue;
   const hit=[0.1,0.5,0.9].every(x=>[0.1,0.5,0.9].every(y=>document.elementFromPoint(r.left+x*r.width,y0+y*(y1-y0))===img));
   if(hit)visible.add(i);
  }return visible;
 }
 function flush():Promise<void>{
  if(pendingWrite)return pendingWrite;
  if(failed||elapsed<=0)return Promise.resolve();
  const ms=elapsed,batch=spans;elapsed=0;spans=[];
  const job=Promise.resolve().then(async()=>{
   try{const result=await client.recordPdfActivity(session.id,revision,ms,batch);revision=result.revision;}
   catch(e){failed=true;elapsed=0;spans=[];if(!stopped)onError('Запись истории PDF остановлена: '+String(e));}
   finally{pendingWrite=null;}
  });
  pendingWrite=job;return job;
 }
 export async function flushPending(){await flush();await flush();}
 function tick(){
  const now=performance.now(),delta=now-last;last=now;
  if(lastPage!==page){lastPage=page;observation.seen.clear();observation.dwell.clear();observation.credited=false;return;}
  if(stopped||failed||paused||document.visibilityState!=='visible'||!document.hasFocus()||now-lastInput>IDLE_MS||elapsed>=10000){observation.dwell.clear();return;}
  const img=document.getElementById('pdf-image');
  if(!(img instanceof HTMLImageElement)||Number(img.dataset.observedPage)!==page){observation.dwell.clear();return;}
  const result=observePdf(observation,visibleBands(img),delta,true);
  elapsed+=result.activeMs;
  if(result.complete)spans=normalizeSpans([...spans,{start:page-1,end:page}]);
  if(elapsed>=5000||result.complete)void flush();
 }
 onMount(()=>{
  revision=session.revision;lastInput=performance.now();reset();
  const events=['pointerdown','keydown','touchstart'] as const;
  for(const event of events)window.addEventListener(event,input,{capture:true,passive:true});
  window.addEventListener('scroll',scrolled,{capture:true,passive:true});
  window.addEventListener('resize',reset);window.addEventListener('blur',reset);window.addEventListener('focus',reset);document.addEventListener('visibilitychange',reset);
  const timer=window.setInterval(tick,1000);
  return ()=>{
   stopped=true;clearInterval(timer);
   for(const event of events)window.removeEventListener(event,input,true);
   window.removeEventListener('scroll',scrolled,true);window.removeEventListener('resize',reset);window.removeEventListener('blur',reset);window.removeEventListener('focus',reset);document.removeEventListener('visibilitychange',reset);
   void flushPending();
  };
 });
</script>
