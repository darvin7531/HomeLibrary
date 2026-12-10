// UTF-8 byte coordinates, not JS UTF-16 offsets. Never split a code point.
export const PAGE_CHARS=2400;
export interface PageStart {index:number;offset:number}
function width(cp:number):number{return cp<=0x7f?1:cp<=0x7ff?2:cp<=0xffff?3:4;}
export function pageStarts(text:string, resume:number, chars=PAGE_CHARS):PageStart[]{
  if(!Number.isSafeInteger(resume)||resume<0||!Number.isInteger(chars)||chars<1)throw new Error('Invalid reader coordinate');
  const pages:PageStart[]=[{index:0,offset:0}];
  let index=0,offset=0,count=0,found=resume===0;
  for(const ch of text){
    if(offset===resume){
      found=true;
      if(pages.at(-1)?.offset!==offset){pages.push({index,offset});count=0;}
    }
    if(count===chars){
      if(pages.at(-1)?.offset!==offset)pages.push({index,offset});
      count=0;
    }
    index+=ch.length;offset+=width(ch.codePointAt(0)!);count++;
  }
  if(offset===resume){found=true;if(pages.at(-1)?.offset!==offset)pages.push({index,offset});}
  if(!found)throw new Error('Saved position is not a UTF-8 boundary');
  return pages;
}
