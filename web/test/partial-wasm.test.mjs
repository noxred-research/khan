import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {createHash} from 'node:crypto';
import {fileURLToPath} from 'node:url';
import {createCliFixture} from './partial-cli-fixture.mjs';
import {instantiatePackage,snapshotPackageManifest} from '../wasm-runtime.mjs';
import {buildPartialDescriptor} from '../partial-descriptor.mjs';
import {createPartialBufferRuntime} from '../partial-buffer-runtime.mjs';
import {createWorkerScheduler} from '../worker-runtime.mjs';
const fixtureRoot=fileURLToPath(new URL('./fixtures/partial-records/',import.meta.url));
const {root,cli,run,cleanup}=createCliFixture();
const hash=b=>createHash('sha256').update(b).digest('hex');
const profile=['--language-profile','data-types-experiment-0'];
async function build(id,source,options=[],compiler=cli){
 const directory=path.join(root,'artifacts',id);fs.mkdirSync(directory,{recursive:true});fs.writeFileSync(path.join(directory,'source.kh'),source);
 const result=await run(compiler,['build',path.join(directory,'source.kh'),...profile,'--target','wasm32-web',...options,'-o',path.join(directory,'program.wasm')]);assert.equal(result.status,0,result.stderr);
 const bytes=new Uint8Array(fs.readFileSync(path.join(directory,'program.wasm'))),manifest=JSON.parse(fs.readFileSync(path.join(directory,'program.web.json')));
 return {directory,bytes,manifest};
}
async function worker(artifact,name,args,stdout,value){
 const scheduler=createWorkerScheduler({platform:'node'});let text='';try{const result=await scheduler.submit({manifest:artifact.manifest,bytes:artifact.bytes,name,args,output:s=>text+=s}).result;assert.equal(result.status,'success',result.error?.message);assert.deepEqual(result.value,value);assert.equal(text,stdout);}finally{await scheduler.dispose();assert.equal(scheduler.snapshot().active,0);assert.equal(scheduler.snapshot().queued,0);}
}
function zero(runtime){for(const key of ['resource_roots','resource_handles','resource_bytes'])assert.equal(runtime.snapshot()[key],0,key);}
const multiSource=fs.readFileSync(path.join(fixtureRoot,'multi.kh'),'utf8');

// The captured baseline byte comparison is preserved as historical review
// evidence; shipping tests use standard language goldens and actual CLI output.

test('reviewed source and genuine encoder templates retain recorded byte identity',()=>{
 const provenance=JSON.parse(fs.readFileSync(path.join(fixtureRoot,'PROVENANCE.json')));assert.equal(provenance.schema_version,1);for(const file of provenance.files)assert.equal(hash(fs.readFileSync(new URL(file.file,import.meta.url))),file.sha256,file.file);
});
test('actual CLI automatically emits every safe scalar entry and internal aggregate helper calls',async()=>{
 const artifact=await build('multi',multiSource);const {manifest,bytes}=artifact;
 assert.equal(manifest.schema_version,4);assert.equal(manifest.abi_version,'partial-records-wasm-0');assert.equal(manifest.resource_mode,'buffer-i64-partial-records-v1');
 assert.deepEqual(Object.keys(manifest.functions),['as_bool','as_f32','as_f64','as_i32','main','partial','twice']);
 assert.equal(new Set(Object.values(manifest.functions).map(f=>f.export)).size,7);
 const module=await WebAssembly.compile(bytes),imports=WebAssembly.Module.imports(module),exports=WebAssembly.Module.exports(module);
 assert(imports.some(i=>i.name==='khan_partial_owner_txn_v1'));assert(!imports.some(i=>i.name.includes('register')||i.name.includes('rekey')||i.name==='memset'));
 assert.equal(exports.filter(e=>e.kind==='function').length,7);assert(!exports.some(e=>e.name==='khan_6d616b65'));
 const embedded=JSON.parse(new TextDecoder().decode(WebAssembly.Module.customSections(module,'khan.abi')[0]));assert.equal(embedded.schema_version,4);assert.deepEqual(embedded.ownership_contract,manifest.ownership_contract);assert.deepEqual(embedded.types,manifest.types);assert.deepEqual(embedded.functions,manifest.functions);
 let text='';const r=await instantiatePackage(manifest,bytes,{output:s=>text+=s});
 const cases=[['partial',[23n],23n],['twice',[31n],62n],['as_i32',[-9],-9],['as_f32',[1.5],1.5],['as_f64',[2.25],2.25],['as_bool',[true],true],['as_bool',[false],false],['main',[],11n]];
 for(const [name,args,result] of cases){assert.equal(r.call(name,args),result);zero(r);}
 assert.equal(text,'11\n');r.dispose();zero(r);
 for(const [name,args,result] of cases)await worker(artifact,name,args,name==='main'?'11\n':'',result);
 const descriptor=await buildPartialDescriptor(manifest.types,manifest.ownership_contract.layout_sha256);let instance;
 const host=createPartialBufferRuntime({descriptor,memory:()=>instance?.exports.memory,observeReleases:true});instance=await WebAssembly.instantiate(module,{env:{...host.imports,khan_fail(c){throw new Error(`R${c}`)},khan_print_i64(){}}});
 for(const [name,args] of [['partial',[23n]],['twice',[31n]],['as_i32',[-9]],['as_f32',[1.5]],['as_f64',[2.25]],['as_bool',[1]],['as_bool',[0]],['main',[]]])instance.exports[manifest.functions[name].export](...args);
 assert.deepEqual(Array.from({length:host.releaseCount()},(_,i)=>host.releaseBytesAt(i)),Array(9).fill(8));assert.equal(host.snapshot().liveRoots,0);assert.equal(host.snapshot().liveHandles,0);assert.equal(host.snapshot().liveBytes,0);host.dispose();
});
test('explicit scalar aliases execute without exposing unselected entries',async()=>{
 const artifact=await build('aliases',multiSource,['--export','partial=answer','--export','twice=sum']);assert.deepEqual(Object.keys(artifact.manifest.functions),['answer','sum']);
 const r=await instantiatePackage(artifact.manifest,artifact.bytes,{output(){}});assert.equal(r.call('answer',[14n]),14n);assert.equal(r.call('sum',[14n]),28n);assert.throws(()=>r.call('partial',[14n]));zero(r);r.dispose();await worker(artifact,'sum',[14n],'',28n);
});
const fixtures=JSON.parse(fs.readFileSync(path.join(fixtureRoot,'manual-oracles.json')));
for(const fixture of fixtures)test(`actual production-mode compiler: ${fixture.id}, strict loader/Worker, manual releases`,async()=>{
 assert.equal(hash(fixture.source),fixture.source_sha256);const artifact=await build(fixture.id,fixture.source),{manifest,bytes}=artifact;assert.equal(manifest.schema_version,4);
 let text='';const r=await instantiatePackage(manifest,bytes,{output:s=>text+=s});if(fixture.trap)assert.throws(()=>r.call('main'),e=>e.code==='R012');else r.call('main');assert.equal(text,fixture.expected_stdout);zero(r);r.dispose();
 const descriptor=await buildPartialDescriptor(manifest.types,manifest.ownership_contract.layout_sha256);let instance,raw='';const host=createPartialBufferRuntime({descriptor,memory:()=>instance?.exports.memory,observeReleases:true});
 instance=await WebAssembly.instantiate(await WebAssembly.compile(bytes),{env:{...host.imports,khan_fail(code){throw new Error(`R${code}`);},khan_print_i64(v,n){raw+=`${v}${n?'\n':''}`;}}});
 if(fixture.trap)assert.throws(()=>instance.exports[manifest.functions.main.export]());else instance.exports[manifest.functions.main.export]();
 assert.equal(raw,fixture.expected_stdout);host.dispose();assert.deepEqual(Array.from({length:host.releaseCount()},(_,i)=>host.releaseBytesAt(i)),fixture.releases);assert.equal(host.snapshot().liveRoots,0);assert.equal(host.snapshot().liveHandles,0);assert.equal(host.snapshot().liveBytes,0);
 if(fixture.trap){const scheduler=createWorkerScheduler({platform:'node'});let workerText='';try{const result=await scheduler.submit({manifest,bytes,name:'main',args:[],output:s=>workerText+=s}).result;assert.equal(result.status,'failed');assert.equal(result.error.code,'R012');assert.equal(workerText,fixture.expected_stdout);}finally{await scheduler.dispose();}}else await worker(artifact,'main',[],fixture.expected_stdout,undefined);
});
test('rejected public selection and source authority install no Wasm, sidecar or LLVM',async()=>{
 const cases=[['unknown',multiSource,['--export','missing=foo']],['aggregate',multiSource,['--export','make=foo']],['duplicate',multiSource,['--export','partial=foo','--export','twice=foo']],['duplicate-physical',multiSource,['--export','partial=foo','--export','partial=bar']],['public-name',multiSource,['--export','partial=1bad']],['buffer','record Box {a Buffer<i64>,b Buffer<i64>} fn main()->Buffer<i64> effects [allocation trap] {3 buffer.new 5 buffer.new record.new Box field.take Box a}',['--export','main=main']]];
 for(const [id,source,options] of cases)for(const format of ['wasm','llvm']){const dir=fs.mkdtempSync(path.join(root,'artifacts',`reject-${id}-`)),input=path.join(dir,'source.kh'),output=path.join(dir,`program.${format}`);fs.writeFileSync(input,source);const result=await run(cli,['build',input,...profile,'--target','wasm32-web',...options,...(format==='llvm'?['--emit','llvm']:[]),'-o',output]);assert.notEqual(result.status,0);assert(!fs.existsSync(output));assert(!fs.existsSync(path.join(dir,'program.web.json')));}
});
test('standard scalar, Copy-record and owning-record goldens preserve schema 1/2/3 behavior',async()=>{
 const controls=[
  ['scalar','fn answer() -> i64 {42} fn main() {}',1,[]],
  ['copy','record R {n i64} fn answer()->i64 effects [] {42 record.new R field.get R n} fn main() effects [] {}',2,profile],
  ['owning','record R {b Buffer<i64>} fn answer()->i64 {42} fn main() effects [allocation trap host-io] {1 buffer.new record.new R drop 42 println}',3,profile],
 ];
 for(const [id,source,schema,flags] of controls){
  const directory=path.join(root,'artifacts',`golden-${id}`);fs.mkdirSync(directory,{recursive:true});const input=path.join(directory,'source.kh');fs.writeFileSync(input,source);
  const compile=async name=>{const outputDirectory=path.join(directory,name);fs.mkdirSync(outputDirectory);const output=path.join(outputDirectory,'program.wasm');const result=await run(cli,['build',input,...flags,'--target','wasm32-web','-o',output]);assert.equal(result.status,0,result.stderr);return {bytes:new Uint8Array(fs.readFileSync(output)),manifest:JSON.parse(fs.readFileSync(output.replace(/\.wasm$/,'.web.json')))};};
  const first=await compile('first'),second=await compile('second');assert.equal(first.manifest.schema_version,schema);assert.deepEqual(first.bytes,second.bytes);assert.deepEqual(first.manifest,second.manifest);
  let stdout='';const runtime=await instantiatePackage(first.manifest,first.bytes,{output:text=>stdout+=text});if(schema<3)assert.equal(runtime.call('answer'),42n);else assert.deepEqual(Object.keys(first.manifest.functions),['main']);runtime.call('main');assert.equal(stdout,schema===3?'42\n':'');const snapshot=runtime.snapshot();if(schema===3){assert.equal(snapshot.resource_bytes,0);assert.equal(snapshot.resource_handles,0);}else {assert(!Object.hasOwn(snapshot,'resource_bytes'));assert(!Object.hasOwn(snapshot,'resource_handles'));}assert(!Object.hasOwn(snapshot,'resource_roots'));runtime.dispose();if(schema<3)await worker(first,'answer',[],'',42n);else await worker(first,'main',[],'42\n',undefined);
 }
});
test('original schema4 layout/type and embedded/import tampering rejects before output',async()=>{
 const {manifest,bytes}=await build('tampering',multiSource);let calls=0;
 for(const change of [m=>m.schema_version=3,m=>m.ownership_contract.layout_sha256='0'.repeat(64),m=>m.types[0].id='0'.repeat(64),m=>m.functions.partial.export='khan_0000',m=>m.ownership_contract.extra=true]){const m=structuredClone(manifest);change(m);await assert.rejects(()=>instantiatePackage(m,bytes,{output(){calls++;}}));}
 const changed=new Uint8Array(bytes);changed[changed.length-1]^=1;const m=structuredClone(manifest);m.module.sha256=hash(changed);await assert.rejects(()=>instantiatePackage(m,changed,{output(){calls++;}}));assert.equal(calls,0);
});
test.after(cleanup);
test('actual emitted freestanding helper bounds writes by one MiB and fresh private memory',async()=>{
 const dir=fs.mkdtempSync(path.join(root,'artifacts','helper-bound-')),source=path.join(dir,'source.kh'),ir=path.join(dir,'program.ll'),wasm=path.join(dir,'helper.wasm');fs.writeFileSync(source,multiSource);
 assert.equal((await run(cli,['build',source,...profile,'--target','wasm32-web','--emit','llvm','-o',ir])).status,0);
 const linked=await run('clang',['--target=wasm32-unknown-unknown','-mcpu=mvp','-O2','--no-wasm-opt','-nostdlib','-Wno-override-module','-Wl,--no-entry','-Wl,--allow-undefined','-Wl,--initial-memory=2097152','-Wl,--max-memory=16777216','-Wl,--export-memory','-Wl,--export=memset',ir,'-o',wasm]);assert.equal(linked.status,0,linked.stderr);
 const module=await WebAssembly.compile(fs.readFileSync(wasm));assert.deepEqual(WebAssembly.Module.imports(module).map(i=>i.name),['khan_fail']);
 const instance=await WebAssembly.instantiate(module,{env:{khan_fail(code){throw new Error(`R${code}`);}}}),memory=instance.exports.memory,fill=instance.exports.memset;
 const size=memory.buffer.byteLength;const bytes=new Uint8Array(memory.buffer);bytes.fill(19);const before=hash(bytes);
 for(const [address,count] of [[0,1048577],[size-1,2],[size+1,0],[-8,16],[0,-1]]){assert.throws(()=>fill(address,7,count),/R103/);assert.equal(hash(new Uint8Array(memory.buffer)),before);}
 assert.equal(fill(0,7,1048576),0);assert(new Uint8Array(memory.buffer,0,1048576).every(b=>b===7));assert(new Uint8Array(memory.buffer,1048576,size-1048576).every(b=>b===19));assert.equal(fill(size,0,0),size);
 memory.grow(1);assert.equal(fill(size+7,23,1),size+7);assert.equal(new Uint8Array(memory.buffer)[size+7],23);
});
test('wide full-source LLVM reservation rejects before installing the artifact',async()=>{
 const source=fs.readFileSync(path.join(fixtureRoot,'wide-scratch.kh'),'utf8');const dir=fs.mkdtempSync(path.join(root,'artifacts','reservation-')),input=path.join(dir,'source.kh'),output=path.join(dir,'program.wasm');fs.writeFileSync(input,source);
 const result=await run(cli,['build',input,...profile,'--target','wasm32-web','-o',output]);assert.notEqual(result.status,0);assert.match(result.stderr,/B001.*partial native LLVM expansion reservation exhausted/);assert(!fs.existsSync(output));assert(!fs.existsSync(path.join(dir,'program.web.json')));
});

test('source helper and entry names shaped like wrapper prefixes cannot collide',async()=>{
 const source=multiSource+'\nfn partial_entry_partial()->i64 effects [] {17} fn partial_entry_main()->i64 effects [] {29}\n';
 const artifact=await build('prefix-collision',source);const r=await instantiatePackage(artifact.manifest,artifact.bytes,{output(){}});
 assert.equal(r.call('partial',[3n]),3n);assert.equal(r.call('partial_entry_partial'),17n);assert.equal(r.call('partial_entry_main'),29n);zero(r);r.dispose();
});
test('full-source generic specializations retain canonical type/layout identity and internal calls',async()=>{
 const source='record Box generic [T] where [T Copy] {b Buffer<i64>,value T} word renew generic [T] where [T Copy] [Box[T] -- Box[T]] effects [] {let p p field.take Box[T] value p field.init Box[T] value p} fn main() effects [allocation trap] {1 buffer.new 7 record.new Box[i64] generic.call renew [i64] drop 2 buffer.new true record.new Box[bool] generic.call renew [bool] drop}';
 const artifact=await build('generic',source);assert.deepEqual(Object.keys(artifact.manifest.functions),['main']);assert.equal(artifact.manifest.types.filter(t=>t.kind==='record').length,2);
 const r=await instantiatePackage(artifact.manifest,artifact.bytes,{output(){}});r.call('main');zero(r);r.dispose();await worker(artifact,'main',[],'',undefined);
 const descriptor=await buildPartialDescriptor(artifact.manifest.types,artifact.manifest.ownership_contract.layout_sha256);let instance;const host=createPartialBufferRuntime({descriptor,memory:()=>instance?.exports.memory,observeReleases:true});instance=await WebAssembly.instantiate(await WebAssembly.compile(artifact.bytes),{env:{...host.imports,khan_fail(code){throw new Error(`R${code}`);}}});instance.exports[artifact.manifest.functions.main.export]();host.dispose();assert.deepEqual(Array.from({length:host.releaseCount()},(_,i)=>host.releaseBytesAt(i)),[8,16]);
});

test('actual scalar fixture isolates callback failure, output quota and reentry while draining every owner',async()=>{
 const artifact=await build('callback-cleanup',multiSource);let callbacks=0;
 const failed=await instantiatePackage(artifact.manifest,artifact.bytes,{output(){callbacks++;throw new Error('observer failed');}});
 assert.throws(()=>failed.call('main'),e=>e.code==='R104');assert.equal(callbacks,1);zero(failed);assert.equal(failed.snapshot().state,'poisoned');failed.dispose();failed.dispose();
 const bounded=await instantiatePackage(artifact.manifest,artifact.bytes,{output(){},maxOutputBytes:0});assert.throws(()=>bounded.call('main'),e=>e.code==='R102');zero(bounded);bounded.dispose();
 let runtime,reentries=0;runtime=await instantiatePackage(artifact.manifest,artifact.bytes,{output(){assert.throws(()=>runtime.call('main'),/executing/);assert.throws(()=>runtime.dispose(),/executing/);reentries++;}});runtime.call('main');assert.equal(reentries,1);zero(runtime);runtime.dispose();
 const scheduler=createWorkerScheduler({platform:'node'});try{const outcome=await scheduler.submit({...artifact,name:'main',maxOutputBytes:0,output(){throw new Error('no callback should pass zero output budget');}}).result;assert.equal(outcome.status,'failed');assert.equal(outcome.error.code,'R102');assert.equal(scheduler.snapshot().active,0);assert.equal(scheduler.snapshot().queued,0);}finally{await scheduler.dispose();}
 const m=structuredClone(artifact.manifest);let invoked=0;Object.defineProperty(m.ownership_contract,'layout_sha256',{get(){invoked++;return artifact.manifest.ownership_contract.layout_sha256;},enumerable:true});assert.throws(()=>snapshotPackageManifest(m),/accessor/);assert.equal(invoked,0);
});
test('actual CLI resource quota failure poisons and drains direct host and Worker; boundary control succeeds',async()=>{
 const source=fixtures.find(f=>f.id==='quota').source;
 const boundary=await build('quota-boundary',source);await worker(boundary,'main',[],'42\n',undefined);
 const exceeded=await build('quota-exceeded',source.replace('2097152 buffer.new','2097153 buffer.new'));let output='';
 const runtime=await instantiatePackage(exceeded.manifest,exceeded.bytes,{output:s=>output+=s});assert.throws(()=>runtime.call('main'),e=>e.code==='R105');assert.equal(output,'');assert.equal(runtime.snapshot().state,'poisoned');zero(runtime);runtime.dispose();
 const scheduler=createWorkerScheduler({platform:'node'});try{const outcome=await scheduler.submit({...exceeded,name:'main',output:s=>output+=s}).result;assert.equal(outcome.status,'failed');assert.equal(outcome.error.code,'R105');assert.equal(output,'');assert.equal(scheduler.snapshot().active,0);assert.equal(scheduler.snapshot().queued,0);}finally{await scheduler.dispose();}
});
test('real partial-root infinite Worker cancels, terminates, expires and rejects output callbacks with started controls', {timeout:15000},async()=>{
 const artifact=await build('worker-spin',fs.readFileSync(path.join(fixtureRoot,'spin.kh'),'utf8'));
 for(const mode of ['cancelled','terminated','timed_out','output_failed']){
  const scheduler=createWorkerScheduler({platform:'node',timeoutMs:1000});let job,printed='';
  try {
   job=scheduler.submit({...artifact,name:'main',output(text){printed+=text;if(mode==='cancelled')job.cancel();if(mode==='terminated')job.terminate();if(mode==='output_failed')throw new Error('consumer failed');}});
   const outcome=await job.result;assert.equal(outcome.status,mode==='output_failed'?'failed':mode,JSON.stringify(outcome));if(mode==='output_failed')assert.equal(outcome.error.code,'R104');assert.equal(printed,'17\n');assert.equal(scheduler.snapshot().active,0);assert.equal(scheduler.snapshot().queued,0);
  } finally {await scheduler.dispose();}
 }
 // Forced termination destroys the private isolate. Synchronous Wasm cannot
 // run a JS finally, so this test claims scheduler cleanup, not host counters.
 const fresh=await build('worker-after-termination',multiSource);await worker(fresh,'main',[],'11\n',11n);
});
function leb(n){const b=[];do{let x=n&127;n>>>=7;if(n)x|=128;b.push(x);}while(n);return Uint8Array.from(b);}
function replaceImport(input,oldName,newName){
 const bytes=new Uint8Array(input),old=new TextEncoder().encode(oldName),next=new TextEncoder().encode(newName);let at=8;
 function read(){let n=0,s=0,b;do{b=bytes[at++];n+=(b&127)*2**s;s+=7;}while(b&128);return n;}
 while(at<bytes.length){const start=at,id=bytes[at++],size=read(),payload=at,end=payload+size;at=end;if(id!==2)continue;
  const source=bytes.subarray(payload,end);let hit=-1;for(let i=0;i<=source.length-old.length;i++){if(source[i-1]===old.length&&old.every((b,j)=>source[i+j]===b)){hit=i;break;}}assert(hit>=0);
  const changed=new Uint8Array(size+next.length-old.length);changed.set(source.subarray(0,hit-1));changed[hit-1]=next.length;changed.set(next,hit);changed.set(source.subarray(hit+old.length),hit+next.length);
  const length=leb(changed.length),result=new Uint8Array(start+1+length.length+changed.length+bytes.length-end);result.set(bytes.subarray(0,start));result[start]=id;result.set(length,start+1);result.set(changed,start+1+length.length);result.set(bytes.subarray(end),start+1+length.length+changed.length);return result;
 }throw new Error('missing import section');
}

test('actual artifact shared memory, embedded layout and alternate ownership import reject before output',async()=>{
 const artifact=await build('physical-tampering',multiSource);
 const changedImport=replaceImport(artifact.bytes,'khan_partial_owner_txn_v1','khan_owning_record_rekey_v1');
 const mutations=[
  bytes=>{let at=8;const read=()=>{let n=0,shift=0,b;do{b=bytes[at++];n+=(b&127)*2**shift;shift+=7;}while(b&128);return n;};while(at<bytes.length){const id=bytes[at++],size=read(),end=at+size;if(id===5){assert.equal(bytes[at],1);assert.equal(bytes[at+1],1);bytes[at+1]=3;return bytes;}at=end;}throw new Error('missing memory section');},
  bytes=>{const needle=new TextEncoder().encode(artifact.manifest.ownership_contract.layout_sha256);for(let i=0;i<=bytes.length-needle.length;i++)if(needle.every((value,j)=>bytes[i+j]===value)){bytes[i]=bytes[i]===48?49:48;return bytes;}throw new Error('missing embedded ownership digest');},
  ()=>changedImport,
 ];
 for(const mutate of mutations){const bytes=mutate(new Uint8Array(artifact.bytes)),manifest=structuredClone(artifact.manifest);manifest.module.sha256=hash(bytes);let output=0;await assert.rejects(()=>instantiatePackage(manifest,bytes,{output(){output++;}}),/MVP maximum|ownership contract mismatch|undeclared Wasm host import/);assert.equal(output,0);}
});
