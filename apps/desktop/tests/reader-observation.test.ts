import test from 'node:test';
import assert from 'node:assert/strict';
import {splitBlocks,observe,normalizeSpans,type ObservationState} from '../src/reader-observation.ts';

test('blocks preserve UTF-8 coordinates and text',()=>{
 const blocks=splitBlocks('aм🙂z',10,2);
 assert.deepEqual(blocks,[{text:'aм',start:10,end:13,chars:2},{text:'🙂z',start:13,end:18,chars:2}]);
});
test('opening and quick jump do not create coverage',()=>{
 const blocks=splitBlocks('abcdefgh',0,4);
 const state:ObservationState={visible:new Map()};
 assert.deepEqual(observe(state,blocks,new Set([0]),1000,true),{activeMs:0,spans:[]});
 assert.deepEqual(observe(state,blocks,new Set([4]),1000,true),{activeMs:0,spans:[]});
 assert.deepEqual(observe(state,blocks,new Set([4]),1000,false),{activeMs:0,spans:[]});
 assert.deepEqual(observe(state,blocks,new Set([4]),9000,true),{activeMs:0,spans:[]});
});
test('only stable fully visible ranges become observations; time and union differ',()=>{
 const blocks=splitBlocks('abcdefghijkl',0,4);
 const state:ObservationState={visible:new Map()};
 for(let i=0;i<3;i++)assert.equal(observe(state,blocks,new Set([0,8]),1000,true).spans.length,0);
 assert.deepEqual(observe(state,blocks,new Set([0,8]),1000,true),{activeMs:1000,spans:[{start:0,end:4},{start:8,end:12}]});
 assert.deepEqual(observe(state,blocks,new Set([0,8]),1000,true),{activeMs:1000,spans:[]});
 assert.deepEqual(normalizeSpans([{start:0,end:4},{start:3,end:6},{start:8,end:12}]),[{start:0,end:6},{start:8,end:12}]);
});
