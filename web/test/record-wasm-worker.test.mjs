import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createWorkerScheduler} from '../worker-runtime.mjs';
import {recordFixtures} from './support.mjs';
async function inputs(kind='plain') {
 recordFixtures();
 const root=new URL('../../target/wasm-record-tests/',import.meta.url);
 return {manifest:JSON.parse(await readFile(new URL(`${kind}.web.json`,root),'utf8')),bytes:new Uint8Array(await readFile(new URL(`${kind}.wasm`,root)))};
}
test('actual Node Workers run internal records through scalar copied messages',async t=>{
 const scheduler=createWorkerScheduler({platform:'node',maxWorkers:2});t.after(()=>scheduler.dispose());const data=await inputs();let output='';
 const answer=scheduler.submit({...data,name:'answer',output(){}});const main=scheduler.submit({...data,name:'main',output:text=>output+=text});
 assert.equal((await answer.result).value,24n);assert.equal((await main.result).status,'success');assert.equal(output,'24\n2.5\n');
 assert.equal((await scheduler.submit({...data,name:'scalar_fields',output(){}}).result).value,2.5);
 assert.equal((await scheduler.submit({...data,name:'counted',output(){}}).result).value,5n);assert.equal(scheduler.snapshot().active,0);
});
test('record Worker snapshots caller bytes/metadata before scheduling and keeps aggregate helpers inaccessible',async t=>{
 const scheduler=createWorkerScheduler({platform:'node'});t.after(()=>scheduler.dispose());const data=await inputs();const task=scheduler.submit({...data,name:'answer',output(){}});
 data.bytes.fill(0);data.manifest.types[0].name='tampered';data.manifest.functions.answer.outputs=['f64'];assert.equal((await task.result).value,24n);
 const hidden=await scheduler.submit({...await inputs(),name:'make',output(){}}).result;assert.equal(hidden.status,'failed');assert.match(hidden.error.message,/unsupported/);
 assert.throws(()=>scheduler.submit({...data,name:'answer',args:[{n:1n}]}),/scalar Worker argument/);
});
test('record Worker resource budgets and failure isolation preserve private buffer ownership',async t=>{
 const scheduler=createWorkerScheduler({platform:'node'});t.after(()=>scheduler.dispose());const data=await inputs('resource');data.manifest.max_resource_bytes=1;
 const failed=await scheduler.submit({...data,name:'answer',output(){}}).result;assert.equal(failed.status,'failed');assert.equal(failed.error.code,'R105');
 assert.equal((await scheduler.submit({...await inputs('resource'),name:'answer',output(){}}).result).value,42n);
});
test('record Worker rejects metadata before output and schema2 manifest accessors before admission',async t=>{
 const scheduler=createWorkerScheduler({platform:'node'});t.after(()=>scheduler.dispose());const data=await inputs();data.manifest.types.find(t=>t.kind==='record').identity.declaration='Forged';let output='';
 const invalid=await scheduler.submit({...data,name:'main',output:text=>output+=text}).result;assert.equal(invalid.status,'failed');assert.equal(output,'');
 let reads=0;Object.defineProperty(data.manifest,'types',{get(){reads++;throw Error('read');}});assert.throws(()=>scheduler.submit({...data,name:'main'}),/accessor/);assert.equal(reads,0);
});

test('actual record Wasm loops run off the parent thread and terminate on cancellation/deadline',async t=>{
 const scheduler=createWorkerScheduler({platform:'node',timeoutMs:10000});t.after(()=>scheduler.dispose());const data=await inputs();let started;const start=new Promise(resolve=>started=resolve);
 const controller=new AbortController();const task=scheduler.submit({...data,name:'spin',signal:controller.signal,output:text=>{assert.equal(text,'1\n');started();}});await Promise.race([start,task.result.then(outcome=>{throw Error(`Worker finished before loop started: ${outcome.status}`);})]);
 let ticks=0;const timer=setInterval(()=>ticks++,5);await new Promise(resolve=>setTimeout(resolve,30));clearInterval(timer);assert.ok(ticks>=2);controller.abort();assert.equal((await task.result).status,'cancelled');assert.equal(scheduler.snapshot().active,0);
 let deadlineStarted=false;const timed=scheduler.submit({...data,name:'spin',timeoutMs:1000,output:()=>{deadlineStarted=true;}});assert.equal((await timed.result).status,'timed_out');assert.equal(deadlineStarted,true);assert.equal(scheduler.snapshot().active,0);
 assert.equal((await scheduler.submit({...data,name:'truth',output(){}}).result).value,true);
 assert.equal((await scheduler.submit({...data,name:'scalar_bool',args:[false],output(){}}).result).value,false);
});
