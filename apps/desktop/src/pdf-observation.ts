// Page-level evidence only, not text recognition or proof of reading.
export const PDF_BANDS=4;
export const PDF_DWELL_MS=2500;
export interface PdfObservationState {seen:Set<number>;dwell:Map<number,number>;credited:boolean}
export function observePdf(s:PdfObservationState,visible:ReadonlySet<number>,elapsed:number,foreground:boolean):{activeMs:number;complete:boolean}{
 if(!foreground||!Number.isFinite(elapsed)||elapsed<=0||elapsed>1800){s.dwell.clear();return {activeMs:0,complete:false};}
 const next=new Map<number,number>();let stable=false;
 for(let i=0;i<PDF_BANDS;i++){
  if(!visible.has(i))continue;
  const previous=s.dwell.get(i);
  if(previous!==undefined)stable=true;
  const ms=(previous??0)+(previous===undefined?0:elapsed);
  next.set(i,ms);
  if(ms>=PDF_DWELL_MS)s.seen.add(i);
 }
 s.dwell=next;
 const complete=!s.credited&&s.seen.size===PDF_BANDS;
 if(complete)s.credited=true;
 return {activeMs:stable?Math.floor(elapsed):0,complete};
}
