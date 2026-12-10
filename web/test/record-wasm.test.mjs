import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFile} from 'node:fs/promises';
import {instantiatePackage} from '../wasm-runtime.mjs';
import {recordFixtures} from './support.mjs';
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const uleb = n => {const bytes=[]; do {let b=n&127;n=Math.floor(n/128);if(n)b|=128;bytes.push(b);} while(n);return bytes;};
const textBytes = text => [...new TextEncoder().encode(text)];
const stringBytes = text => {const b=textBytes(text);return [...uleb(b.length),...b];};
const section = (id,bytes) => [id,...uleb(bytes.length),...bytes];
function control() {
 const types=['i64','i32','bool','f32','f64','Buffer<i64>'].map((name,index)=>({id:hash(Buffer.concat([Buffer.from('khan-ground-type\0v1\0'),Buffer.from([0,index])])),kind:'primitive',name})).sort((a,b)=>a.id.localeCompare(b.id));
 const abi={schema_version:2,kind:'khan-wasm-abi',abi_version:'copy-records-wasm-0',language_profile:'data-types-experiment-0',resource_mode:'none',feature_set:'mvp',max_memory_bytes:16777216,types,functions:{id:{export:'khan_6964',inputs:['i32'],outputs:['i32'],callable:true}}};
 const bytes=new Uint8Array([0,97,115,109,1,0,0,0,...section(0,[...stringBytes('khan.abi'),...textBytes(JSON.stringify(abi))]),...section(1,[1,0x60,1,0x7f,1,0x7f]),...section(3,[1,0]),...section(7,[1,...stringBytes('khan_6964'),0,0]),...section(10,[1,4,0,0x20,0,0x0b])]);
 const manifest={...abi,kind:'khan-web-package',experimental:true,module:{path:'control.wasm',sha256:hash(bytes)}};
 return {manifest,bytes};
}
// Handmade declaration controls validate loader policy; actual compiler-produced
// fixtures below separately establish language/code-generation behavior.
test('schema2 declaration control admits only its scalar wrapper',async()=>{
 const {manifest,bytes}=control();const runtime=await instantiatePackage(manifest,bytes);
 assert.equal(runtime.call('id',[19]),19);assert.equal(runtime.snapshot().abi_version,'copy-records-wasm-0');runtime.dispose();
});
test('schema2 metadata snapshots reject oversized sparse arrays and accessors without reading them',async()=>{
 const {manifest,bytes}=control();let reads=0;
 manifest.types=new Array(4097);Object.defineProperty(manifest.types,0,{get(){reads++;throw Error('getter invoked');}});
 await assert.rejects(instantiatePackage(manifest,bytes),/budget|array/);assert.equal(reads,0);
 const again=control();Object.defineProperty(again.manifest,'types',{get(){reads++;throw Error('getter invoked');}});
 await assert.rejects(instantiatePackage(again.manifest,again.bytes),/accessor|data/);assert.equal(reads,0);
});
test('schema2 rejects sidecar graph/profile/signature mutations against unchanged module',async()=>{
 for(const mutate of [m=>m.types[0].id='0'.repeat(64),m=>m.types[0].name='text',m=>m.language_profile='row-effects-0',m=>m.resource_mode='buffer-i64-v0',m=>m.functions.id.callable=false,m=>m.functions.id.outputs=['f64'],m=>m.types.push(m.types[0])]){
  const {manifest,bytes}=control();mutate(manifest);await assert.rejects(instantiatePackage(manifest,bytes));
 }
});
export async function recordInputs(kind='plain') {
 recordFixtures();
 const root=new URL('../../target/wasm-record-tests/',import.meta.url);
 return {manifest:JSON.parse(await readFile(new URL(`${kind}.web.json`,root),'utf8')),bytes:new Uint8Array(await readFile(new URL(`${kind}.wasm`,root)))};
}

test('actual Khan schema2 executes nested, zero-size, generic and control-flow records',async()=>{
 const {manifest,bytes}=await recordInputs();let output='';const runtime=await instantiatePackage(manifest,bytes,{output:text=>output+=text});
 assert.equal(runtime.call('answer'),24n);assert.equal(runtime.call('scalar_fields'),2.5);assert.equal(runtime.call('counted'),5n);runtime.call('main');assert.equal(output,'24\n2.5\n');
 const module=await WebAssembly.compile(bytes);const exports=WebAssembly.Module.exports(module).filter(e=>e.kind==='function').map(e=>e.name).sort();
 assert.deepEqual(exports,Object.values(manifest.functions).map(f=>f.export).sort());
 for(const name of ['make','pick','pass','passthrough']){assert.equal(manifest.functions[name],undefined);assert.throws(()=>runtime.call(name),/unsupported/);}
 assert.equal(runtime.instance,undefined);assert.equal(runtime.memory,undefined);runtime.dispose();assert.throws(()=>runtime.call('answer'),/disposed/);
});
test('actual Khan record and private buffer execution share bounded resource lifetime',async()=>{
 const {manifest,bytes}=await recordInputs('resource');let output='';const runtime=await instantiatePackage(manifest,bytes,{output:t=>output+=t});
 assert.equal(runtime.call('answer'),42n);runtime.call('main');assert.equal(output,'42\n');assert.equal(runtime.snapshot().resource_bytes,0);assert.equal(runtime.snapshot().resource_handles,0);
 const limited=structuredClone(manifest);limited.max_resource_bytes=1;const denied=await instantiatePackage(limited,bytes,{output(){}});assert.throws(()=>denied.call('answer'),/R105/);assert.equal(denied.snapshot().state,'poisoned');assert.throws(()=>denied.call('answer'),/poisoned/);
 runtime.dispose();assert.equal(runtime.snapshot().resource_bytes,0);
});
test('actual schema2 rejects mutated nominal fields, signatures and legacy downgrade',async()=>{
 const original=await recordInputs();
 for(const mutate of [m=>m.types.find(t=>t.kind==='record'&&t.fields.length).fields[0].name='renamed',m=>m.types.find(t=>t.kind==='record').identity.declaration='Other',m=>m.types.find(t=>t.kind==='record').identity.source_sha256='1'.repeat(64),m=>m.types.find(t=>t.kind==='record').identity.arguments.push(m.types[0].id),m=>m.functions.answer.inputs=['i64'],m=>m.max_memory_bytes=16777217]){
  const manifest=structuredClone(original.manifest);mutate(manifest);await assert.rejects(instantiatePackage(manifest,original.bytes,{output(){}}));
 }
 const {language_profile,resource_mode,types,...legacy}=original.manifest;
 await assert.rejects(instantiatePackage({...legacy,schema_version:1,abi_version:'scalar-wasm-0'},original.bytes,{output(){}}),/schema|profile/);
});
test('actual schema2 snapshots bytes and descriptors before async canonical hashing',async()=>{
 const {manifest,bytes}=await recordInputs();const pending=instantiatePackage(manifest,bytes,{output(){}});manifest.types[0].name='bad';manifest.functions.answer.export='bad';bytes.fill(0);const runtime=await pending;assert.equal(runtime.call('answer'),24n);runtime.dispose();
});

test('record graph bounds reject cycles, missing references, owning fields and duplicate nominal definitions',async()=>{
 const makeRecord=(id,fields=[],arguments_=[])=>({id,kind:'record',identity:{source_sha256:'1'.repeat(64),declaration:'R',arguments:arguments_},fields});
 for(const [make,pattern] of [
  [types=>[makeRecord('f'.repeat(64),[{name:'n',type:'f'.repeat(64)}])],/cyclic/],
  [types=>[makeRecord('f'.repeat(64),[],['f'.repeat(64)])],/cyclic/],
  [types=>[makeRecord('f'.repeat(64),[{name:'n',type:'e'.repeat(64)}])],/unknown/],
  [types=>[makeRecord('f'.repeat(64),[{name:'n',type:types.find(t=>t.name==='Buffer<i64>').id}])],/Copy/],
  [types=>[makeRecord('e'.repeat(64)),makeRecord('f'.repeat(64),[{name:'n',type:types[0].id}])],/duplicate nominal/],
  [types=>[makeRecord('f'.repeat(64),[{name:'n',type:types[0].id},{name:'n',type:types[0].id}])],/duplicate record field/],
 ]){
  const {manifest,bytes}=control();manifest.types.push(...make(manifest.types));manifest.types.sort((a,b)=>a.id.localeCompare(b.id));await assert.rejects(instantiatePackage(manifest,bytes),pattern);
 }
});
function rewriteControl(data,{abi,extraExport,removeAbi=false}={}) {
 const bytes=data.bytes;let at=8;const parts=[];
 const read=()=>{let n=0,shift=0,b;do{b=bytes[at++];n+=(b&127)*2**shift;shift+=7;}while(b&128);return n;};
 while(at<bytes.length){const id=bytes[at++],length=read(),payload=Array.from(bytes.slice(at,at+length));at+=length;
  if(id===0){if(removeAbi)continue;if(abi){parts.push(section(0,[...stringBytes('khan.abi'),...textBytes(JSON.stringify(abi))]));continue;}}
  if(id===7&&extraExport){payload[0]++;payload.push(...stringBytes(extraExport),0,0);}
  parts.push(section(id,payload));
 }
 data.bytes=new Uint8Array([0,97,115,109,1,0,0,0,...parts.flat()]);data.manifest.module.sha256=hash(data.bytes);return data;
}
test('declaration controls reject hidden helper aliases, absent schema2 binding and altered embedded types',async()=>{
 const extra=rewriteControl(control(),{extraExport:'khan_68656c706572'});await assert.rejects(instantiatePackage(extra.manifest,extra.bytes),/undeclared/);
 const missing=rewriteControl(control(),{removeAbi:true});await assert.rejects(instantiatePackage(missing.manifest,missing.bytes),/requires embedded/);
 const altered=control();const {experimental,module,...abi}=altered.manifest;abi.kind='khan-wasm-abi';abi.types[0].name='forged';rewriteControl(altered,{abi});
 // Restore the original, independently valid sidecar while keeping the mutated bytes/digest.
 const original=control().manifest;original.module.sha256=altered.manifest.module.sha256;await assert.rejects(instantiatePackage(original,altered.bytes),/primitive mismatch/);
});
test('actual record output callbacks cannot reenter/dispose and callback failure poisons execution',async()=>{
 const data=await recordInputs();let runtime;let blocked=0;runtime=await instantiatePackage(data.manifest,data.bytes,{output(){assert.throws(()=>runtime.call('answer'),/executing/);assert.throws(()=>runtime.dispose(),/executing/);blocked++;}});runtime.call('main');assert.equal(blocked,2);assert.equal(runtime.snapshot().state,'ready');runtime.dispose();
 const failed=await instantiatePackage(data.manifest,data.bytes,{output(){throw Error('callback');}});assert.throws(()=>failed.call('main'),/R104/);assert.equal(failed.snapshot().state,'poisoned');assert.throws(()=>failed.call('answer'),/poisoned/);
});

test('actual record scalar bool/f32 inputs preserve checked wrappers and output representation',async()=>{
 const {manifest,bytes}=await recordInputs();const runtime=await instantiatePackage(manifest,bytes,{output(){}});
 assert.equal(runtime.call('truth'),true);assert.equal(runtime.call('scalar_bool',[false]),false);assert.equal(runtime.call('scalar_bool',[true]),true);assert.throws(()=>runtime.call('scalar_bool',[1]),/boolean/);
 assert.equal(runtime.call('scalar_f32',[1.1]),Math.fround(1.1));assert.throws(()=>runtime.call('scalar_f32',[1e100]),/range/);assert.equal(runtime.call('answer'),24n);runtime.dispose();
});

test('schema2 rejects duplicate physical function mappings while schema1 preserves scalar aliases',async()=>{
 const data=control();data.manifest.functions.alias={export:'khan_616c696173',inputs:['i32'],outputs:['i32'],callable:true};
 const {experimental,module,...abi}=data.manifest;abi.kind='khan-wasm-abi';rewriteControl(data,{abi,extraExport:'khan_616c696173'});
 await assert.rejects(instantiatePackage(data.manifest,data.bytes),/duplicate physical function/);
 const legacy=rewriteControl(data,{removeAbi:true});const {language_profile,resource_mode,types,...manifest}=legacy.manifest;
 manifest.schema_version=1;manifest.abi_version='scalar-wasm-0';const runtime=await instantiatePackage(manifest,legacy.bytes);assert.equal(runtime.call('id',[1]),1);assert.equal(runtime.call('alias',[2]),2);runtime.dispose();
});
