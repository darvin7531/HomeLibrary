// Device-local skip preferences. Playback speed and sleep timer are native session state.
export const SKIP_SECONDS=[5,10,15,30,45,60] as const;
export type SkipSeconds=typeof SKIP_SECONDS[number];
export type AudioPreferences={back:SkipSeconds;forward:SkipSeconds};
export const AUDIO_PREFERENCES_KEY='homelibrary.audio-preferences.v1';
export const DEFAULT_AUDIO_PREFERENCES:Readonly<AudioPreferences>=Object.freeze({back:15,forward:15});
export const AUDIO_SPEEDS=[50,75,100,125,150,175,200,250,300] as const;
export const SLEEP_MINUTES=[0,5,10,15,30,45,60] as const;
function skip(value:unknown):SkipSeconds{
 return typeof value==='number'&&SKIP_SECONDS.includes(value as SkipSeconds)?value as SkipSeconds:15;
}
export function normalizeAudioPreferences(value:unknown):AudioPreferences{
 const p=value&&typeof value==='object'&&!Array.isArray(value)?value as Record<string,unknown>:{};
 return {back:skip(p.back),forward:skip(p.forward)};
}
export function parseAudioPreferences(raw:string|null):AudioPreferences{
 if(!raw||raw.length>1024)return {...DEFAULT_AUDIO_PREFERENCES};
 try{return normalizeAudioPreferences(JSON.parse(raw));}catch{return {...DEFAULT_AUDIO_PREFERENCES};}
}
export function readAudioPreferences(storage?:Pick<Storage,'getItem'>):AudioPreferences{
 try{return parseAudioPreferences((storage??localStorage).getItem(AUDIO_PREFERENCES_KEY));}catch{return {...DEFAULT_AUDIO_PREFERENCES};}
}
export function writeAudioPreferences(value:AudioPreferences,storage?:Pick<Storage,'setItem'>):boolean{
 try{(storage??localStorage).setItem(AUDIO_PREFERENCES_KEY,JSON.stringify(normalizeAudioPreferences(value)));return true;}catch{return false;}
}
export function skipTarget(position:number,duration:number|null,seconds:SkipSeconds,direction:'back'|'forward'):number|null{
 if(!Number.isSafeInteger(position)||position<0||duration===null||!Number.isSafeInteger(duration)||duration<0||!SKIP_SECONDS.includes(seconds))return null;
 return Math.min(duration,Math.max(0,position+(direction==='back'?-1:1)*seconds*1000));
}
