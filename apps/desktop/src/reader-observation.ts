// Conservative visibility evidence, independent of checkpoint navigation.
export interface Span {start:number;end:number}
export interface TextBlock extends Span {text:string;chars:number}
export const MAX_TICK_MS=1800;
export const IDLE_MS=120_000;
export function splitBlocks(text:string,offset:number,blockChars=64):TextBlock[]{
 if(!Number.isSafeInteger(offset)||offset<0||!Number.isInteger(blockChars)||blockChars<1)throw new Error('Invalid text observation coordinate');
 const out:TextBlock[]=[];let chunk='',chars=0,start=offset,end=offset;
 const encoder=new TextEncoder();
 for(const ch of text){
  chunk+=ch;chars++;end+=encoder.encode(ch).length;
  if(chars===blockChars){out.push({start,end,text:chunk,chars});start=end;chunk='';chars=0;}
 }
 if(chars)out.push({start,end,text:chunk,chars});
 return out;
}
export function normalizeSpans(spans:readonly Span[]):Span[]{
 const out:Span[]=[];
 for(const s of [...spans].sort((a,b)=>a.start-b.start||a.end-b.end)){
  const prev=out.at(-1);
  if(prev&&s.start<=prev.end)prev.end=Math.max(prev.end,s.end);else out.push({...s});
 }
 return out;
}
export interface ObservationState {visible:Map<number,{ms:number;credited:boolean}>}
export function observe(state:ObservationState,blocks:readonly TextBlock[],visible:ReadonlySet<number>,elapsed:number,foreground:boolean):{activeMs:number;spans:Span[]}{
 if(!foreground||!Number.isFinite(elapsed)||elapsed<=0||elapsed>MAX_TICK_MS){state.visible.clear();return {activeMs:0,spans:[]};}
 const next=new Map<number,{ms:number;credited:boolean}>();
 const spans:Span[]=[];let stable=false;
 const visibleBlocks=blocks.filter(b=>visible.has(b.start)&&b.text.trim());
 const required=Math.max(3000,Math.ceil(visibleBlocks.reduce((sum,b)=>sum+b.chars,0)/25*1000));
 for(const b of visibleBlocks){
  const previous=state.visible.get(b.start);
  const ms=(previous?.ms??0)+(previous?elapsed:0);
  let credited=previous?.credited??false;
  if(previous)stable=true;
  // Initial conservative heuristic: at least three seconds of stable
  // visibility, with a floor based on all simultaneously visible text.
  // Avoid crediting an entire large viewport after just three seconds.
  if(!credited&&ms>=required){
   spans.push({start:b.start,end:b.end});credited=true;
  }
  next.set(b.start,{ms,credited});
 }
 state.visible=next;
 return {activeMs:stable?Math.floor(elapsed):0,spans:normalizeSpans(spans)};
}
