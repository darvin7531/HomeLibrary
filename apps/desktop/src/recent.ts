import type {Book,MediaItem} from './client';
export type Recent={kind:'txt';book:Book}|{kind:'media';item:MediaItem};
const KEY='homelibrary.recent.v1';
export const RECENT_LIMIT=12;
export function recentKey(r:Recent){return r.kind==='txt'?'txt:'+r.book.edition_id:'media:'+r.item.id;}
export function touchRecent(list:Recent[],entry:Recent):Recent[]{
 return [entry,...list.filter(r=>recentKey(r)!==recentKey(entry))].slice(0,RECENT_LIMIT);
}
const uuid=/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
function validTitle(x:unknown):x is string{return typeof x==='string'&&x.length>0&&x.length<=4096;}
function validSize(x:unknown):x is number{return typeof x==='number'&&Number.isSafeInteger(x)&&x>0&&x<=8*1024**3;}
function valid(x:unknown):x is Recent{
 if(!x||typeof x!=='object')return false;
 const r=x as Partial<Recent>;
 if(r.kind==='txt'&&r.book){const b=r.book;return typeof b.edition_id==='string'&&uuid.test(b.edition_id)&&validTitle(b.title)&&validSize(b.bytes)&&typeof b.hash==='string'&&/^[0-9a-f]{64}$/i.test(b.hash);}
 if(r.kind==='media'&&r.item){const m=r.item;return typeof m.id==='string'&&uuid.test(m.id)&&validTitle(m.title)&&validSize(m.bytes)&&typeof m.format==='string'&&['epub','fb2','pdf','mp3','m4b','m4a','ogg','flac','wav'].includes(m.format)&&typeof m.audio==='boolean'&&Number.isSafeInteger(m.position_ms)&&m.position_ms>=0;}
 return false;
}
export function parseRecent(raw:string|null):Recent[]{
 if(!raw||raw.length>128*1024)return [];
 try{const parsed:unknown=JSON.parse(raw);if(!Array.isArray(parsed))return [];
 const result:Recent[]=[];for(const entry of parsed){if(valid(entry)&&!result.some(r=>recentKey(r)===recentKey(entry)))result.push(entry);if(result.length===RECENT_LIMIT)break;}return result;
 }catch{return [];}
}
function storageKey(scope:string){return scope==='library'?KEY:KEY+'.'+scope;}
export function readRecent(scope='library'):Recent[]{try{return parseRecent(localStorage.getItem(storageKey(scope)));}catch{return [];}}
export function writeRecent(list:Recent[],scope='library'):void{try{localStorage.setItem(storageKey(scope),JSON.stringify(list.slice(0,RECENT_LIMIT)));}catch{/* optional local navigation history */}}
