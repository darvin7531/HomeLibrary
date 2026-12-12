import test from 'node:test';
import assert from 'node:assert/strict';
import {observePdf,type PdfObservationState} from '../src/pdf-observation.ts';
function state():PdfObservationState{return {seen:new Set(),dwell:new Map(),credited:false};}
test('opening or quick page jump does not create coverage',()=>{
 const s=state();const visible=new Set([0,1,2,3]);
 assert.deepEqual(observePdf(s,visible,1000,true),{activeMs:0,complete:false});
 assert.equal(observePdf(s,visible,1000,true).complete,false);
 assert.equal(observePdf(s,visible,10000,true).complete,false);
 assert.equal(observePdf(s,visible,1000,false).activeMs,0);
 assert.equal(s.seen.size,0);
});
test('all four bands required; no double credit for repeated exposure',()=>{
 const s=state();
 for(let i=0;i<4;i++)assert.equal(observePdf(s,new Set([0,1]),1000,true).complete,false);
 assert.deepEqual([...s.seen],[0,1]);
 s.dwell.clear();
 for(let i=0;i<3;i++)assert.equal(observePdf(s,new Set([2,3]),1000,true).complete,false);
 assert.equal(observePdf(s,new Set([2,3]),1000,true).complete,true);
 assert.equal(observePdf(s,new Set([2,3]),1000,true).complete,false);
});
