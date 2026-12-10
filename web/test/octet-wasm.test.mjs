import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {instantiatePackage} from '../wasm-runtime.mjs';
import {createWorkerScheduler} from '../worker-runtime.mjs';

const fixtureRoot=new URL('./fixtures/text-wasm/',import.meta.url);
const provenance=JSON.parse(await readFile(new URL('provenance.json',fixtureRoot),'utf8'));
async function inputs(c){
 const base=new URL(`${c.id}/`,fixtureRoot);
 for(const file of c.files){
  const name=file.path.split('/').at(-1),bytes=await readFile(new URL(name,base));
  assert.equal(createHash('sha256').update(bytes).digest('hex'),file.sha256);
 }
 return {manifest:JSON.parse(await readFile(new URL('main.web.json',base),'utf8')),bytes:new Uint8Array(await readFile(new URL('main.wasm',base)))};
}
for(const c of provenance.cases){
 test(`actual compiler schema5 ${c.id}: loader output, diagnostic and cleanup`,async()=>{
  let output='';const data=await inputs(c),pkg=await instantiatePackage(data.manifest,data.bytes,{output:s=>output+=s});
  if(c.expected.exit==='zero')pkg.call('main');
  else assert.throws(()=>pkg.call('main'),e=>c.expected.diagnostic_codes.includes(e.code));
  assert.equal(output,c.expected.stdout);
  const snapshot=pkg.snapshot();
  for(const field of ['resource_bytes','resource_handles','resource_roots'])assert.equal(snapshot[field],0,field);
  pkg.dispose();assert.equal(pkg.snapshot().state,'disposed');
 });
 test(`actual compiler schema5 ${c.id}: Node Worker isolation`,async t=>{
  const scheduler=createWorkerScheduler({platform:'node'});t.after(()=>scheduler.dispose());
  let output='';const result=await scheduler.submit({...await inputs(c),name:'main',output:s=>output+=s}).result;
  assert.equal(result.status,c.expected.exit==='zero'?'success':'failed');
  if(c.expected.exit!=='zero')assert(c.expected.diagnostic_codes.includes(result.error.code));
  assert.equal(output,c.expected.stdout);assert.equal(scheduler.snapshot().active,0);assert.equal(scheduler.snapshot().queued,0);
 });
}
async function control(){
 const recorded=JSON.parse(await readFile(new URL('worker-control-provenance.json',fixtureRoot),'utf8'));
 for(const file of recorded.files)assert.equal(createHash('sha256').update(await readFile(new URL(file.name,fixtureRoot))).digest('hex'),file.sha256);
 return {manifest:JSON.parse(await readFile(new URL('worker-control.web.json',fixtureRoot),'utf8')),bytes:new Uint8Array(await readFile(new URL('worker-control.wasm',fixtureRoot)))};
}
test('schema5 repeated calls retain instance work/output budgets and trap cleanup',async()=>{
 const data=await control();let output='';data.manifest.max_octet_work=16;
 const pkg=await instantiatePackage(data.manifest,data.bytes,{output:s=>output+=s});
 pkg.call('repeated');assert.equal(output,'İ');
 assert.throws(()=>pkg.call('repeated'),e=>e.code==='R100');
 assert.equal(pkg.snapshot().state,'poisoned');assert.equal(pkg.snapshot().resource_bytes,0);assert.equal(pkg.snapshot().resource_handles,0);
 pkg.dispose();
 const quiet=await instantiatePackage((await control()).manifest,(await control()).bytes,{output(){throw Error('unreachable');},maxOutputBytes:0});
 assert.throws(()=>quiet.call('repeated'),e=>e.code==='R104');assert.equal(quiet.snapshot().resource_handles,0);quiet.dispose();
});
test('schema5 output reentry cannot call or dispose a running instance',async()=>{
 const data=await control();let pkg,attempts=0;
 pkg=await instantiatePackage(data.manifest,data.bytes,{output(){
  assert.throws(()=>pkg.call('main'),/executing/);assert.throws(()=>pkg.dispose(),/executing/);attempts++;
 }});
 pkg.call('repeated');assert.equal(attempts,1);assert.equal(pkg.snapshot().state,'ready');pkg.dispose();
});
test('actual compiler Text Worker loop stays off parent and cancels/deadlines with recovery',async t=>{
 const scheduler=createWorkerScheduler({platform:'node',timeoutMs:5000});t.after(()=>scheduler.dispose());
 const data=await control();let started;const start=new Promise(resolve=>started=resolve),controller=new AbortController();
 const task=scheduler.submit({...data,name:'spin',signal:controller.signal,output:s=>{assert.equal(s,'İ\0😀');started();}});
 await Promise.race([start,task.result.then(x=>{throw Error(`early Worker completion: ${x.status}`);})]);
 let ticks=0;const timer=setInterval(()=>ticks++,2);await new Promise(resolve=>setTimeout(resolve,20));clearInterval(timer);assert(ticks>=2);
 controller.abort();assert.equal((await task.result).status,'cancelled');assert.equal(scheduler.snapshot().active,0);
 let output='';const timed=await scheduler.submit({...data,name:'spin',timeoutMs:150,output:s=>output+=s}).result;
 assert.equal(timed.status,'timed_out');assert.equal(output,'İ\0😀');assert.equal(scheduler.snapshot().active,0);
 output='';const later=await scheduler.submit({...data,name:'repeated',output:s=>output+=s}).result;assert.equal(later.status,'success');assert.equal(output,'İ');
});
test('actual compiler borrowed Text loop exhausts cumulative work and cleans its retained owner',async t=>{
 const scheduler=createWorkerScheduler({platform:'node'});t.after(()=>scheduler.dispose());const data=await control();data.manifest.max_octet_work=64;let output='';
 const result=await scheduler.submit({...data,name:'borrowed_loop',output:s=>output+=s}).result;
 assert.equal(result.status,'failed');assert.equal(result.error.code,'R100');assert.equal(output,'1\n');assert.equal(scheduler.snapshot().active,0);
 assert.equal((await scheduler.submit({...await control(),name:'main',output(){}}).result).status,'success');
});
