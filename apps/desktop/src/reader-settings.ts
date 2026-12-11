// Local reading preferences, never part of a replicated reading coordinate.
export type ReaderTheme='dark'|'light'|'sepia';
export type ReaderFont='serif'|'sans'|'mono';
export type ReaderWidth='narrow'|'normal'|'wide';
export interface ReaderSettings {theme:ReaderTheme;font:ReaderFont;size:number;spacing:number;width:ReaderWidth}
export const READER_SETTINGS_KEY='homelibrary.reader-settings.v1';
export const DEFAULT_READER_SETTINGS:Readonly<ReaderSettings>=Object.freeze({theme:'dark',font:'serif',size:20,spacing:1.8,width:'normal'});
const sizes=[14,16,18,20,22,24,26,28,30,32];
const spacings=[1.4,1.6,1.8,2,2.2];
export const READER_SIZES:readonly number[]=Object.freeze(sizes);
export const READER_SPACINGS:readonly number[]=Object.freeze(spacings);
function oneOf<T extends string>(value:unknown,choices:readonly T[],fallback:T):T{
 return typeof value==='string'&&choices.includes(value as T)?value as T:fallback;
}
export function normalizeReaderSettings(value:unknown):ReaderSettings{
 const x=value&&typeof value==='object'&&!Array.isArray(value)?value as Record<string,unknown>:{};
 const d=DEFAULT_READER_SETTINGS;
 return {
  theme:oneOf<ReaderTheme>(x.theme,['dark','light','sepia'],d.theme),
  font:oneOf<ReaderFont>(x.font,['serif','sans','mono'],d.font),
  size:typeof x.size==='number'&&sizes.includes(x.size)?x.size:d.size,
  spacing:typeof x.spacing==='number'&&spacings.includes(x.spacing)?x.spacing:d.spacing,
  width:oneOf<ReaderWidth>(x.width,['narrow','normal','wide'],d.width)
 };
}
export function parseReaderSettings(raw:string|null):ReaderSettings{
 if(!raw||raw.length>2048)return normalizeReaderSettings(null);
 try{return normalizeReaderSettings(JSON.parse(raw));}catch{return normalizeReaderSettings(null);}
}
export function readReaderSettings(storage?:Pick<Storage,'getItem'>):ReaderSettings{
 try{return parseReaderSettings((storage??localStorage).getItem(READER_SETTINGS_KEY));}catch{return normalizeReaderSettings(null);}
}
export function writeReaderSettings(value:ReaderSettings,storage?:Pick<Storage,'setItem'>):boolean{
 try{(storage??localStorage).setItem(READER_SETTINGS_KEY,JSON.stringify(normalizeReaderSettings(value)));return true;}catch{return false;}
}
export const READER_FONTS:Readonly<Record<ReaderFont,string>>=Object.freeze({serif:'Georgia, serif',sans:'system-ui, sans-serif',mono:'monospace'});
export const READER_WIDTHS:Readonly<Record<ReaderWidth,string>>=Object.freeze({narrow:'45ch',normal:'65ch',wide:'100%'});
