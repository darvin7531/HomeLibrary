export interface SearchPage<T,C>{items:T[];next:C|null}

// Empty pages can still have a continuation cursor: they describe scanned
// rows, not just matches. Keep memory bounded and allow callers to cancel.
export async function nextMatchPage<T,C>(
  fetch:(after:C|null)=>Promise<SearchPage<T,C>>,
  after:C|null,
  current:()=>boolean,
):Promise<SearchPage<T,C>|null>{
  let cursor=after;
  while(current()){
    const page=await fetch(cursor);
    if(!current())return null;
    if(page.next!==null&&JSON.stringify(cursor)===JSON.stringify(page.next))throw new Error('Search cursor did not advance');
    if(page.items.length||page.next===null)return page;
    cursor=page.next;
  }
  return null;
}
