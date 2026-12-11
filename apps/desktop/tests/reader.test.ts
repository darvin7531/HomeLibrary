import test from 'node:test';
import assert from 'node:assert/strict';
import {pageStarts} from '../src/reader.ts';
test('byte offsets follow UTF-8 and preserve exact saved position',()=>{
 const text='А🙂бabc';
 const p=pageStarts(text,6,2);
 assert.deepEqual(p,[{index:0,offset:0},{index:3,offset:6},{index:5,offset:9}]);
 assert.equal(text.slice(p[1].index,p[2].index),'бa');
});
test('refuses invalid boundary and preserves EOF',()=>{
 assert.throws(()=>pageStarts('🙂',1));
 assert.throws(()=>pageStarts('🙂',5));
 assert.deepEqual(pageStarts('🙂',4),[{index:0,offset:0},{index:2,offset:4}]);
});

test('chapter starts and resumed byte position are both exact',()=>{
 const p=pageStarts('А🙂бabc',8,20,[0,6,9]);
 assert.deepEqual(p.map(x=>x.offset),[0,6,8,9]);
 assert.throws(()=>pageStarts('А🙂б',0,20,[3]));
});

import {parseRecent,touchRecent,type Recent} from '../src/recent.ts';
test('recent navigation deduplicates and ignores malformed storage',()=>{
 const a:Recent={kind:'txt',book:{edition_id:'00000000-0000-0000-0000-000000000001',title:'A',hash:'a'.repeat(64),bytes:10}};
 const b:Recent={kind:'media',item:{id:'00000000-0000-0000-0000-000000000002',title:'B',format:'pdf',bytes:20,position_ms:0,audio:false}};
 assert.deepEqual(touchRecent([a,b],b),[b,a]);
 assert.deepEqual(parseRecent(JSON.stringify([b,a,b,{kind:'txt'}])),[b,a]);
 assert.deepEqual(parseRecent('broken'),[]);
});

import {DEFAULT_READER_SETTINGS,READER_SETTINGS_KEY,parseReaderSettings,readReaderSettings,writeReaderSettings,normalizeReaderSettings} from '../src/reader-settings.ts';
test('reader preferences validate known values and reject malformed or hostile storage',()=>{
 assert.deepEqual(parseReaderSettings(null),DEFAULT_READER_SETTINGS);
 assert.deepEqual(parseReaderSettings('broken'),DEFAULT_READER_SETTINGS);
 assert.deepEqual(parseReaderSettings(' '.repeat(2049)),DEFAULT_READER_SETTINGS);
 assert.deepEqual(parseReaderSettings(JSON.stringify({theme:'<script>',size:999,spacing:'2',font:'url(x)',width:'999999px'})),DEFAULT_READER_SETTINGS);
 assert.deepEqual(normalizeReaderSettings({theme:'sepia',size:24}),{...DEFAULT_READER_SETTINGS,theme:'sepia',size:24});
});
test('reader preferences roundtrip and explicitly report unavailable storage',()=>{
 const values=new Map<string,string>();
 const store={getItem:(key:string)=>values.get(key)??null,setItem:(key:string,value:string)=>{values.set(key,value);}};
 const p=normalizeReaderSettings({theme:'light',font:'sans',size:26,spacing:2,width:'wide'});
 assert.equal(writeReaderSettings(p,store),true);
 assert.equal(values.has(READER_SETTINGS_KEY),true);
 assert.deepEqual(readReaderSettings(store),p);
 assert.equal(writeReaderSettings({...DEFAULT_READER_SETTINGS},store),true);
 assert.deepEqual(readReaderSettings(store),DEFAULT_READER_SETTINGS);
 const denied={getItem:()=>{throw new Error('denied');},setItem:()=>{throw new Error('denied');}};
 assert.deepEqual(readReaderSettings(denied),DEFAULT_READER_SETTINGS);
 assert.equal(writeReaderSettings(p,denied),false);
});
test('reading typography does not change exact UTF-8 resume or chapter coordinates',()=>{
 const text='Глава🙂\nПродолжение'; const pos=14;
 const before=pageStarts(text,pos,2400,[0,15]);
 normalizeReaderSettings({theme:'sepia',font:'mono',size:32,spacing:2.2,width:'narrow'});
 assert.deepEqual(pageStarts(text,pos,2400,[0,15]),before);
});

import {DEFAULT_AUDIO_PREFERENCES,AUDIO_PREFERENCES_KEY,normalizeAudioPreferences,parseAudioPreferences,readAudioPreferences,writeAudioPreferences,skipTarget} from '../src/audio-preferences.ts';
test('audio skip preferences are independent and bounded',()=>{
 assert.deepEqual(normalizeAudioPreferences({back:5,forward:60}),{back:5,forward:60});
 assert.deepEqual(normalizeAudioPreferences({back:'5',forward:999}),DEFAULT_AUDIO_PREFERENCES);
 assert.deepEqual(parseAudioPreferences('x'),DEFAULT_AUDIO_PREFERENCES);
 assert.deepEqual(parseAudioPreferences(' '.repeat(1025)),DEFAULT_AUDIO_PREFERENCES);
 const data=new Map<string,string>();
 const store={getItem:(key:string)=>data.get(key)??null,setItem:(key:string,value:string)=>{data.set(key,value);}};
 assert.equal(writeAudioPreferences({back:10,forward:45},store),true);
 assert.equal(data.has(AUDIO_PREFERENCES_KEY),true);
 assert.deepEqual(readAudioPreferences(store),{back:10,forward:45});
 const denied={getItem:()=>{throw new Error('denied');},setItem:()=>{throw new Error('denied');}};
 assert.deepEqual(readAudioPreferences(denied),DEFAULT_AUDIO_PREFERENCES);
 assert.equal(writeAudioPreferences({back:5,forward:60},denied),false);
});
test('audio skip clamps to actual decoder duration without manufacturing unknown bounds',()=>{
 assert.equal(skipTarget(2000,100000,15,'back'),0);
 assert.equal(skipTarget(99000,100000,60,'forward'),100000);
 assert.equal(skipTarget(30000,100000,5,'back'),25000);
 assert.equal(skipTarget(30000,100000,30,'forward'),60000);
 assert.equal(skipTarget(30000,null,15,'forward'),null);
 assert.equal(skipTarget(NaN,100000,15,'back'),null);
});
