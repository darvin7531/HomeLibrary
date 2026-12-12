import test from 'node:test';
import assert from 'node:assert/strict';
import {nextMatchPage} from '../src/catalog-search.ts';
test('search traverses empty pages and stops at matching page',async()=>{
  const visited:(number|null)[]=[];
  const page=await nextMatchPage(async(after:number|null)=>{
    visited.push(after);
    return after===2?{items:['book'],next:3}:{items:[],next:(after??0)+1};
  },null,()=>true);
  assert.deepEqual(visited,[null,1,2]);
  assert.deepEqual(page,{items:['book'],next:3});
});
test('search cancellation discards in-flight page',async()=>{
  let active=true;
  const page=await nextMatchPage<string,number>(async()=>{active=false;return {items:['stale'],next:null};},null,()=>active);
  assert.equal(page,null);
});
test('empty final page is a real no-match result',async()=>{
  assert.deepEqual(await nextMatchPage<string,number>(async()=>({items:[],next:null}),null,()=>true),{items:[],next:null});
});
test('a repeating continuation cursor fails closed',async()=>{
  await assert.rejects(nextMatchPage<string,number>(async()=>({items:[],next:1}),1,()=>true),/cursor did not advance/);
});
