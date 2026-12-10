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
