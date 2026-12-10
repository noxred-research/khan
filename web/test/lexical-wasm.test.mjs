import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {webcrypto} from 'node:crypto';
import {createLexicalBufferRuntime} from '../lexical-buffer-runtime.mjs';
import {buildOctetDescriptor} from '../octet-descriptor.mjs';
import {instantiatePackage} from '../wasm-runtime.mjs';
import {createWorkerScheduler} from '../worker-runtime.mjs';
if(!globalThis.crypto)globalThis.crypto=webcrypto;
const directory=process.env.KHAN_LEXICAL_WASM_DIR;
async function privateRuntime(options={}){
 // Genuine compiler-produced descriptor graph, not a test-local runtime model.
 const manifest=JSON.parse(await readFile(new URL('./fixtures/text-wasm/embedded-nul-output/main.web.json',import.meta.url),'utf8'));
 const descriptor=await buildOctetDescriptor(manifest.types,manifest.ownership_contract.layout_sha256);
 const memory=new WebAssembly.Memory({initial:1,maximum:1});
 const bytes=new TextEncoder().encode('İ😀\0');new Uint8Array(memory.buffer,0,bytes.length).set(bytes);
 let output='';const runtime=createLexicalBufferRuntime({descriptor,memory:()=>memory,output:text=>{output+=text;},observeReleases:true,...options});
 return {runtime,imports:runtime.imports,owner:runtime.imports.khan_octets_new_wasm_v1(1,0,bytes.length),output:()=>output};
}
const code=wanted=>error=>error?.code===wanted;
test('nested borrowed extents preserve UTF8/NUL without owners or release events',async()=>{
 const {runtime,imports:i,owner,output}=await privateRuntime({maxResourceBytes:7,maxResourceHandles:1});
 const outer=i.khan_octets_view_begin_v1(owner,1,2n,7n);
 const inner=i.khan_octets_view_begin_v1(outer,1,4n,5n);
 assert.equal(i.khan_octets_view_len_v1(outer,1),5n);
 assert.equal(i.khan_octets_view_scalars_v1(outer),2n);
 assert.equal(i.khan_octets_view_scalar_v1(outer,0n),0x1f600n);
 assert.equal(i.khan_octets_view_byte_v1(inner,1,0n),0n);
 i.khan_octets_view_print_v1(outer);assert.equal(output(),'😀\0');
 assert.equal(runtime.snapshot().liveBytes,7);assert.equal(runtime.snapshot().liveHandles,1);
 assert.equal(runtime.snapshot().liveViews,2);assert.equal(runtime.releaseCount(),0);
 i.khan_octets_view_end_v1(inner);i.khan_octets_view_end_v1(outer);i.khan_octets_drop_v1(owner,1,0);
 assert.equal(runtime.snapshot().liveBytes,0);assert.equal(runtime.snapshot().liveViews,0);
 assert.equal(runtime.releaseCount(),1);assert.equal(runtime.releaseBytesAt(0),7);runtime.dispose();
});
test('stale, relabelled, forged, foreign and ancestor-first leases reject',async()=>{
 const {runtime,imports:i,owner}=await privateRuntime();
 const outer=i.khan_octets_view_begin_v1(owner,1,0n,7n),inner=i.khan_octets_view_begin_v1(outer,1,2n,6n);
 for(const operation of [()=>i.khan_octets_view_len_v1(inner,2),()=>i.khan_octets_view_len_v1(inner+123n,1),()=>i.khan_octets_view_end_v1(outer),()=>i.khan_octets_move_v1(owner,1),()=>i.khan_octets_drop_v1(owner,1,0),()=>i.khan_octets_convert_v1(owner,1),()=>i.khan_octets_move_v1(inner,1)])assert.throws(operation,code('R106'));
 const other=await privateRuntime();assert.throws(()=>other.imports.khan_octets_view_len_v1(inner,1),code('R106'));other.runtime.dispose();
 assert.throws(()=>i.khan_octets_view_begin_v1(inner,1,0n,5n),code('TX101'));
 assert.throws(()=>i.khan_octets_view_begin_v1(inner,1,1n,4n),code('TX103'));
 for(const index of [-(1n<<63n),(1n<<63n)-1n,9007199254740993n]){
  assert.throws(()=>i.khan_octets_view_begin_v1(inner,1,index,4n),code('TX101'));
  assert.throws(()=>i.khan_octets_view_byte_v1(inner,1,index),code('TX101'));
  assert.throws(()=>i.khan_octets_view_scalar_v1(inner,index),code('TX101'));
 }
 assert.throws(()=>i.khan_octets_view_begin_v1(inner,1,4n,0n),code('TX101'));
 assert.throws(()=>i.khan_octets_view_begin_v1(inner,1,0n,2n),code('TX103'));
 assert.throws(()=>i.khan_octets_view_byte_v1(inner,1,4n),code('TX101'));
 i.khan_octets_view_end_v1(inner);assert.throws(()=>i.khan_octets_view_len_v1(inner,1),code('R106'));
 const newer=i.khan_octets_view_begin_v1(outer,1,2n,6n);assert.notEqual(newer,inner);
 i.khan_octets_view_end_v1(newer);i.khan_octets_view_end_v1(outer);runtime.dispose();
 assert.equal(runtime.snapshot().liveViews,0);assert.equal(runtime.snapshot().liveBytes,0);
});
test('explicit copying charges payload and owner quotas; controls remain separate',async()=>{
 const {runtime,imports:i,owner}=await privateRuntime({maxResourceBytes:7,maxResourceHandles:1,maxViews:1});
 const v=i.khan_octets_view_begin_v1(owner,1,2n,6n);
 assert.throws(()=>i.khan_octets_view_begin_v1(v,1,0n,4n),code('R105'));
 assert.throws(()=>i.khan_octets_view_copy_v1(v,1,0n,4n),code('R105'));
 runtime.dispose();assert.equal(runtime.snapshot().liveViews,0);assert.equal(runtime.releaseCount(),1);
});
test('Bytes decoding precharges lexical payload work before changing its family',async()=>{
 const manifest=JSON.parse(await readFile(new URL('./fixtures/text-wasm/embedded-nul-output/main.web.json',import.meta.url),'utf8'));
 const descriptor=await buildOctetDescriptor(manifest.types,manifest.ownership_contract.layout_sha256);
 const memory=new WebAssembly.Memory({initial:1,maximum:1});
 new Uint8Array(memory.buffer,0,1024).fill(65);
 const runtime=createLexicalBufferRuntime({descriptor,memory:()=>memory,output:()=>{},maxViewWork:1124});
 const i=runtime.imports,owner=i.khan_octets_new_wasm_v1(2,0,1024);
 assert.throws(()=>i.khan_octets_convert_v1(owner,2),code('R100'));
 assert.equal(runtime.snapshot().liveBytes,1024);
 assert.equal(runtime.snapshot().liveHandles,1);
 i.khan_octets_drop_v1(owner,2,0);
 assert.equal(runtime.snapshot().liveBytes,0);
 runtime.dispose();
});
async function artifact(name){return {manifest:JSON.parse(await readFile(join(directory,`${name}.web.json`),'utf8')),bytes:new Uint8Array(await readFile(join(directory,`${name}.wasm`)))};}
test('actual CLI Wasm artifacts execute direct and Node Worker with exact terminal cleanup',{skip:directory?false:'KHAN_LEXICAL_WASM_DIR is unset: these two tests are driven by cargo test --test lexical_wasm, which builds the artifacts and runs them with it set'},async()=>{
 const scheduler=createWorkerScheduler({platform:'node',timeoutMs:10000});
 try{
  for(const [name,expected,failure] of [['unicode','2\n7\n'],['print-nul','😀\0'],['nested','3\n'],['returned',''],['no-copy','1\n'],['boundary','', 'TX103'],['end-boundary','', 'TX103'],['bounds','', 'TX101'],['min-index','', 'TX101'],['max-index','', 'TX101'],['unsafe-number-index','', 'TX101'],['reversed','', 'TX101'],['fuel','', 'R100'],['zero','', 'R100'],['decode-fuel','', 'R100']]){
   const {manifest,bytes}=await artifact(name);let direct='';
   const instance=await instantiatePackage(manifest,bytes,{output:text=>{direct+=text;}});
   if(failure){assert.throws(()=>instance.call('main'),code(failure));assert.equal(instance.snapshot().state,'poisoned');}
   else instance.call('main');
   assert.equal(direct,expected,name);
   const snapshot=instance.snapshot();assert.equal(snapshot.resource_bytes,0,name);assert.equal(snapshot.resource_handles,0,name);assert.equal(snapshot.resource_roots,0,name);assert.equal(snapshot.resource_views,0,name);instance.dispose();
   let workerOutput='';const result=await scheduler.submit({manifest,bytes,name:'main',output:text=>{workerOutput+=text;}}).result;
   assert.equal(workerOutput,expected,name);assert.equal(result.status,failure?'failed':'success',name);if(failure)assert.equal(result.error.code,failure,name);
  }
 }finally{await scheduler.dispose();}
});
test('schema6 rejects metadata-only downgrade, full sum relabel and exact limit/layout mutation',{skip:directory?false:'KHAN_LEXICAL_WASM_DIR is unset: these two tests are driven by cargo test --test lexical_wasm, which builds the artifacts and runs them with it set'},async()=>{
 const {manifest,bytes}=await artifact('nested');
 for(const mutate of [m=>{m.schema_version=5;},m=>{m.abi_version='text-bytes-wasm-0';},m=>{m.max_view_work--;},m=>{m.ownership_contract.layout_sha256='0'.repeat(64);},m=>{m.types.find(t=>t.kind==='sum').variants.reverse();},m=>{m.functions.main.outputs=['i64'];},m=>{m.unknown=true;}]){
  const changed=structuredClone(manifest);mutate(changed);await assert.rejects(instantiatePackage(changed,bytes,{output:()=>{}}));
 }
 const accessor=structuredClone(manifest);Object.defineProperty(accessor,'max_views',{get(){throw new Error('accessor invoked');},enumerable:true});
 await assert.rejects(instantiatePackage(accessor,bytes,{output:()=>{}}),/accessor is forbidden/);
});
