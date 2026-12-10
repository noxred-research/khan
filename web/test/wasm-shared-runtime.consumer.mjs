import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {dirname,resolve} from 'node:path';
import {createHash} from 'node:crypto';
import {createRequire,syncBuiltinESMExports} from 'node:module';
import {instantiateSharedPackage} from '../wasm-shared-runtime.mjs';

// Parent producer gate supplies real source-compiled, finally linked packages for both targets.
async function fixture(mode,pure=false){
 const key=`KHAN_SHARED_WASM_${mode.toUpperCase()}${pure?'_PURE':''}_MANIFEST`,path=process.env[key];
 assert.ok(path,`${key} must name a real emitted sidecar`);
 const manifest=JSON.parse(await readFile(path,'utf8'));
 return {manifest,bytes:new Uint8Array(await readFile(resolve(dirname(path),manifest.module.path)))};
}
function diagnosticSource(manifest){
 if(manifest.sources.length===1)return 0;
 const unit=manifest.sources.find(source=>source.name==='dep/src/main.kh');
 assert.ok(unit,'package fixture must retain original dependency source');return unit.id;
}
function integer(n){const out=[];do{const b=n&127;n=Math.floor(n/128);out.push(b|(n?128:0));}while(n);return out;}
function unsigned(bytes,cursor){let n=0,shift=0,b;do{b=bytes[cursor.at++];n+=(b&127)*2**shift;shift+=7;}while(b&128);return n;}
function sections(bytes){
 const result=[],cursor={at:8};
 while(cursor.at<bytes.length){const id=bytes[cursor.at++],length=unsigned(bytes,cursor);result.push({id,data:bytes.slice(cursor.at,cursor.at+length)});cursor.at+=length;}
 return result;
}
function rebuild(parts){return new Uint8Array([0,97,115,109,1,0,0,0,...parts.flatMap(s=>[s.id,...integer(s.data.length),...s.data])]);}
function name(bytes,cursor){const n=unsigned(bytes,cursor),start=cursor.at;cursor.at+=n;return new TextDecoder().decode(bytes.subarray(start,start+n));}
function rehash(manifest,bytes){return {...manifest,module:{...manifest.module,sha256:createHash('sha256').update(bytes).digest('hex')}};}
function trapEntry(bytes,symbol){
 const parts=sections(bytes),exports=parts.find(s=>s.id===7),c={at:0};let entry;
 for(let n=unsigned(exports.data,c);n>0;n--){const text=name(exports.data,c),kind=exports.data[c.at++],index=unsigned(exports.data,c);if(text===symbol){assert.equal(kind,0);entry=index;}}
 // Exactly one function import is admitted, regardless of the additional Atomic memory import.
 const code=parts.find(s=>s.id===10),cursor={at:0},count=unsigned(code.data,cursor),bodies=[];
 for(let i=0;i<count;i++){const size=unsigned(code.data,cursor);const body=i===entry-1?new Uint8Array([0,0,0x0b]):code.data.slice(cursor.at,cursor.at+size);cursor.at+=size;bodies.push(...integer(body.length));for(const byte of body)bodies.push(byte);}
 code.data=new Uint8Array([...integer(count),...bodies]);return rebuild(parts);
}
function extraExport(bytes,symbol){
 const parts=sections(bytes),s=parts.find(s=>s.id===7),c={at:0},count=unsigned(s.data,c),start=c.at;let index;
 for(let i=0;i<count;i++){const text=name(s.data,c),kind=s.data[c.at++],value=unsigned(s.data,c);if(text===symbol){assert.equal(kind,0);index=value;}}
 const text=[...new TextEncoder().encode('hidden_authority')];
 s.data=new Uint8Array([...integer(count+1),...s.data.subarray(start),...integer(text.length),...text,0,...integer(index)]);return rebuild(parts);
}
function ambientImport(bytes){
 const parts=sections(bytes),s=parts.find(s=>s.id===2),c={at:0};assert.ok(unsigned(s.data,c)>0);
 const length=unsigned(s.data,c);assert.equal(length,3);s.data.set(new TextEncoder().encode('wsi'),c.at);return rebuild(parts);
}
function wrongUniformCoreType(bytes){
 const parts=sections(bytes),s=parts.find(s=>s.id===1),c={at:0},count=unsigned(s.data,c);let changed=false;
 for(let i=0;i<count;i++){
  assert.equal(s.data[c.at++],0x60);const parameters=unsigned(s.data,c),at=c.at,inputs=Array.from(s.data.subarray(at,at+parameters));c.at+=parameters;
  const results=unsigned(s.data,c),output=Array.from(s.data.subarray(c.at,c.at+results));c.at+=results;
  if(parameters===3&&inputs.every(v=>v===0x7f)&&results===1&&output[0]===0x7f){s.data[at]=0x7e;changed=true;}
 }
 assert.ok(changed);return rebuild(parts);
}
for(const mode of ['local','atomic']){
 test(`${mode}: pure scalar source without host-io remains admitted after linker garbage collection`,async()=>{
  const {manifest,bytes}=await fixture(mode,true);let text='';
  const runtime=await instantiateSharedPackage(manifest,bytes,{output:chunk=>{text+=chunk;}});
  try{
   assert.equal(await runtime.call('square',[7n]),49n);
   assert.equal(await runtime.call('square',[-3n]),9n);
   const snapshot=runtime.snapshot();
   assert.equal(text,'');
   assert.deepEqual([snapshot.report.live_resource_bytes,snapshot.report.live_owner_count,snapshot.report.live_view_count],[0n,0,0]);
  }finally{await runtime.dispose();}
 });
 test(`${mode}: real private heap route exposes only scalar calls and immutable observations`,async()=>{
  const {manifest,bytes}=await fixture(mode);let text='';
  const runtime=await instantiateSharedPackage(manifest,bytes,{output:chunk=>{text+=chunk;}});
  try{
   assert.deepEqual(Object.keys(runtime).sort(),['call','dispose','snapshot']);assert.ok(Object.isFrozen(runtime));
   assert.equal(await runtime.call('square',[7n]),49n);await runtime.call('main',[]);assert.equal(text,'144\n');
   const snapshot=runtime.snapshot();assert.equal(snapshot.state,'ready');assert.equal(snapshot.report.status,0);
   assert.equal(snapshot.report.live_resource_bytes,0n);assert.equal(snapshot.report.live_owner_count,0);assert.equal(snapshot.report.live_view_count,0);
   assert.ok(Object.isFrozen(snapshot));assert.ok(Object.isFrozen(snapshot.report));assert.ok(Object.isFrozen(snapshot.output));assert.ok(Object.isFrozen(snapshot.reservation));
   assert.equal(snapshot.reservation.bytes,mode==='local'?33554432:67108864);assert.equal(snapshot.reservation.retained,true);
   assert.equal(runtime.instance,undefined);assert.equal(runtime.memory,undefined);assert.equal(runtime.context,undefined);
   await assert.rejects(runtime.call('square',[7]),/BigInt/);await assert.rejects(runtime.call('square',new Array(1)),/dense/);
   assert.equal(await runtime.call('square',[-3n]),9n);
  }finally{await runtime.dispose();}
  assert.equal(runtime.snapshot().state,'disposed');assert.equal(runtime.snapshot().reservation.retained,false);
  await assert.rejects(runtime.call('square',[2n]),/disposed/);
 });
 test(`${mode}: every scalar cell preserves signed bounds, booleans, IEEE values and confined Local graphs`,async()=>{
  const {manifest,bytes}=await fixture(mode),runtime=await instantiateSharedPackage(manifest,bytes,{output(){}});
  try{
   for(const value of [-(1n<<63n),(1n<<63n)-1n])assert.equal(await runtime.call('echo_i64',[value]),value);
   for(const value of [-2147483648,2147483647])assert.equal(await runtime.call('echo_i32',[value]),value);
   for(const value of [false,true])assert.equal(await runtime.call('echo_bool',[value]),value);
   for(const value of [-0,1.25,Infinity,-Infinity,NaN])assert.ok(Object.is(await runtime.call('echo_f32',[value]),Math.fround(value)));
   for(const value of [-0,Number.MAX_VALUE,Infinity,-Infinity,NaN])assert.ok(Object.is(await runtime.call('echo_f64',[value]),value));
   await assert.rejects(runtime.call('echo_i64',[1n<<63n]),/range/);
   await assert.rejects(runtime.call('echo_i32',[2147483648]),/range/);
   await assert.rejects(runtime.call('echo_bool',[1]),/boolean/);
   await assert.rejects(runtime.call('echo_f32',[3.5e38]),/range/);
   assert.equal(await runtime.call('confined_local',[]),7n);
   const report=runtime.snapshot().report;
   assert.deepEqual([report.live_resource_bytes,report.live_owner_count,report.live_view_count],[0n,0,0]);
  }finally{await runtime.dispose();}
 });
 test(`${mode}: source step and depth exhaustion clean live counted owners and recover`,async()=>{
  const {manifest,bytes}=await fixture(mode),runtime=await instantiateSharedPackage(manifest,bytes,{output(){}});
  try{
   for(const [entry,code] of [['step_limit','R100'],['depth_limit','R101']]){
    await assert.rejects(runtime.call(entry,[]),error=>{
     assert.equal(error.code,code);assert.equal(error.report.source,diagnosticSource(manifest));
     assert.equal(error.poisoned,false);return true;
    });
    const report=runtime.snapshot().report;
    assert.deepEqual([report.live_resource_bytes,report.live_owner_count,report.live_view_count],[0n,0,0]);
    assert.equal(await runtime.call('square',[8n]),64n);
   }
  }finally{await runtime.dispose();}
 });
 test(`${mode}: original recursive payloads, active sums, counts and returned loans execute without retained resources`,async()=>{
  const {manifest,bytes}=await fixture(mode),runtime=await instantiateSharedPackage(manifest,bytes,{output(){}});
  try{
   for(const [entry,expected] of [['loans',263n],['recursive',42n],['weak_counts',56n],['binary_arm',255n]]){
    assert.equal(await runtime.call(entry,[]),expected,entry);
    const report=runtime.snapshot().report;
    assert.deepEqual([report.live_resource_bytes,report.live_owner_count,report.live_view_count],[0n,0,0],entry);
   }
  }finally{await runtime.dispose();}
 });
 test(`${mode}: original UTF-8 and heap quota failures preserve checked identity and clean recovery`,async()=>{
  const {manifest,bytes}=await fixture(mode),runtime=await instantiateSharedPackage(manifest,bytes,{output(){}});
  try{
   await assert.rejects(runtime.call('invalid_utf8',[]),error=>{
    assert.equal(error.code,'TX102');assert.equal(error.report.error_offset,0n);
    assert.equal(error.report.source,diagnosticSource(manifest));assert.equal(error.poisoned,false);return true;
   });
   assert.equal(await runtime.call('square',[11n]),121n);
   await assert.rejects(runtime.call('quota',[]),error=>{
    assert.equal(error.code,'R105');assert.equal(error.report.source,diagnosticSource(manifest));
    assert.equal(error.poisoned,false);return true;
   });
   assert.equal(await runtime.call('square',[12n]),144n);
   const report=runtime.snapshot().report;
   assert.deepEqual([report.live_resource_bytes,report.live_owner_count,report.live_view_count],[0n,0,0]);
  }finally{await runtime.dispose();}
 });
 test(`${mode}: R012 keeps source report and permits a fresh context`,async()=>{
  const {manifest,bytes}=await fixture(mode),runtime=await instantiateSharedPackage(manifest,bytes,{output(){}});
  try{
   await assert.rejects(runtime.call('recover',[]),error=>{assert.match(error.message,/R012/);assert.equal(error.kind,'checked');assert.equal(error.report.status,12);assert.equal(error.report.source,diagnosticSource(manifest));assert.equal(error.poisoned,false);return true;});
   assert.equal(runtime.snapshot().state,'ready');assert.equal(runtime.snapshot().report.live_resource_bytes,0n);
   assert.equal(await runtime.call('square',[9n]),81n);
  }finally{await runtime.dispose();}
 });
 test(`${mode}: writer refusal stops source before later R012 and permits checked recovery`,async()=>{
  const {manifest,bytes}=await fixture(mode);let refuse=true,attempts=0,text='';
  const runtime=await instantiateSharedPackage(manifest,bytes,{output:chunk=>{attempts++;if(refuse)throw Error('consumer refused');text+=chunk;}});
  try{
   await assert.rejects(runtime.call('after_output_failure',[]),error=>{assert.equal(error.report.status,104);assert.equal(error.poisoned,false);return true;});
   assert.equal(attempts,1);assert.deepEqual(runtime.snapshot().output,[]);assert.equal(runtime.snapshot().report.acknowledged_output_bytes,0n);
   assert.equal(runtime.snapshot().state,'ready');refuse=false;await runtime.call('main',[]);assert.equal(text,'144\n');
  }finally{await runtime.dispose();}
 });
 test(`${mode}: asynchronous output is rejected, consumed and never acknowledged`,async()=>{
  const {manifest,bytes}=await fixture(mode);let attempts=0;
  const runtime=await instantiateSharedPackage(manifest,bytes,{output:()=>{attempts++;return Promise.reject(Error('async writer failure'));}});
  try{
   await assert.rejects(runtime.call('after_output_failure',[]),error=>{assert.equal(error.report.status,104);return true;});
   await new Promise(resolve=>setImmediate(resolve));assert.equal(attempts,1);assert.deepEqual(runtime.snapshot().output,[]);
   assert.equal(await runtime.call('square',[4n]),16n);
  }finally{await runtime.dispose();}
 });
 test(`${mode}: multi-chunk UTF-8 output keeps only complete acknowledged prefix`,async()=>{
  const {manifest,bytes}=await fixture(mode);let calls=0,prefix='';
  const runtime=await instantiateSharedPackage(manifest,bytes,{output:chunk=>{
   calls++;assert.ok(new TextEncoder().encode(chunk).length<=512);
   if(calls===2)throw Error('second chunk refused');prefix+=chunk;
  }});
  try{
   await assert.rejects(runtime.call('chunked_output',[]),error=>{assert.equal(error.report.status,104);return true;});
   assert.equal(calls,2);
   const expectedPrefix=new TextDecoder('utf-8',{fatal:true}).decode(new TextEncoder().encode('Aλ🙂'.repeat(190)).subarray(0,512));
   assert.equal(prefix,expectedPrefix);assert.equal(runtime.snapshot().output.join(''),prefix);
   assert.equal(runtime.snapshot().report.acknowledged_output_bytes,BigInt(new TextEncoder().encode(prefix).length));
   assert.equal(await runtime.call('square',[8n]),64n);
  }finally{await runtime.dispose();}
 });
 test(`${mode}: callback cannot reenter or dispose the executing instance`,async()=>{
  const {manifest,bytes}=await fixture(mode);let runtime;const nested=[];
  runtime=await instantiateSharedPackage(manifest,bytes,{output(){nested.push(assert.rejects(runtime.call('square',[2n]),/executing/));nested.push(assert.rejects(runtime.dispose(),/executing/));}});
  try{await runtime.call('main',[]);await Promise.all(nested);assert.ok(nested.length>=2);assert.equal(await runtime.call('square',[5n]),25n);}
  finally{await runtime.dispose();}
 });
 test(`${mode}: instruction and nested metadata inputs are owned before hashing`,async()=>{
  const {manifest,bytes}=await fixture(mode),pending=instantiateSharedPackage(manifest,bytes,{output(){}});
  manifest.functions.square.export='khan_dead';manifest.runtime_limits.max_steps=0;bytes.fill(0);
  const runtime=await pending;
  try{assert.equal(await runtime.call('square',[6n]),36n);}finally{await runtime.dispose();}
 });
 test(`${mode}: real engine trap poisons instead of becoming source R012 or speculative cleanup`,async()=>{
  const {manifest,bytes}=await fixture(mode),trapped=trapEntry(bytes,manifest.functions.square.export);
  const runtime=await instantiateSharedPackage(rehash(manifest,trapped),trapped,{output(){}});
  try{
   await assert.rejects(runtime.call('square',[2n]),error=>{assert.equal(error.kind,'engine-trap');assert.equal(error.poisoned,true);return true;});
   assert.equal(runtime.snapshot().state,'poisoned');assert.equal(runtime.snapshot().reservation.retained,true);
   await assert.rejects(runtime.call('square',[2n]),/poisoned/);
  }finally{await runtime.dispose();}
  assert.equal(runtime.snapshot().reservation.retained,false);
 });
 test(`${mode}: a real finish trap preserves the first source diagnostic and poisons the retained owner`,async()=>{
  const {manifest,bytes}=await fixture(mode),trapped=trapEntry(bytes,'khan_wasm_context_finish_v1');
  const runtime=await instantiateSharedPackage(rehash(manifest,trapped),trapped,{output(){}});
  try{
   await assert.rejects(runtime.call('recover',[]),error=>{
    assert.equal(error.code,'R012');assert.equal(error.report.status,12);
    assert.equal(error.report.source,diagnosticSource(manifest));
    assert.equal(error.poisoned,true);return true;
   });
   assert.equal(runtime.snapshot().state,'poisoned');
   assert.equal(runtime.snapshot().reservation.retained,true);
   await assert.rejects(runtime.call('square',[2n]),/poisoned/);
  }finally{await runtime.dispose();}
  assert.equal(runtime.snapshot().reservation.retained,false);
 });
 test(`${mode}: altered authority and metadata cannot widen the original emitted binary`,async()=>{
  const {manifest,bytes}=await fixture(mode);
  await assert.rejects(instantiateSharedPackage({...manifest,extra:true},bytes),/field/);
  await assert.rejects(instantiateSharedPackage({...manifest,target_contract:{...manifest.target_contract,artifact_version:1}},bytes),/target/);
  await assert.rejects(instantiateSharedPackage({...manifest,memory:{...manifest.memory,shared:!manifest.memory.shared}},bytes),/memory/);
  await assert.rejects(instantiateSharedPackage({...manifest,runtime_limits:{...manifest.runtime_limits,max_steps:10000001}},bytes),/max_steps/);
  await assert.rejects(instantiateSharedPackage({...manifest,runtime_limits:{...manifest.runtime_limits,max_steps:'10'}},bytes),/max_steps/);
  await assert.rejects(instantiateSharedPackage({...manifest,source_contract_sha256:'A'.repeat(64)},bytes),/sha256/);
  const mismatch=structuredClone(manifest);mismatch.functions.square.inputs=['f64'];
  await assert.rejects(instantiateSharedPackage(mismatch,bytes),/embedded/);
  const extra=extraExport(bytes,manifest.functions.square.export);
  await assert.rejects(instantiateSharedPackage(rehash(manifest,extra),extra),/export/);
  const ambient=ambientImport(bytes);
  await assert.rejects(instantiateSharedPackage(rehash(manifest,ambient),ambient),/ambient/);
  const core=wrongUniformCoreType(bytes);
  await assert.rejects(instantiateSharedPackage(rehash(manifest,core),core),/signature/);
  const corrupted=bytes.slice();corrupted[corrupted.length-1]^=1;
  await assert.rejects(instantiateSharedPackage(manifest,corrupted),/digest/);
  let read=false;const accessor=structuredClone(manifest);Object.defineProperty(accessor.memory,'shared',{enumerable:true,get(){read=true;return false;}});
  await assert.rejects(instantiateSharedPackage(accessor,bytes),/accessor/);assert.equal(read,false);
  const json=JSON.stringify(manifest).replace('"schema_version":8','"schema_version":8,"schema_version":8');
  await assert.rejects(instantiateSharedPackage(json,bytes),/duplicate/);
  const fractional=JSON.stringify(manifest).replace('"schema_version":8','"schema_version":8.0');
  await assert.rejects(instantiateSharedPackage(fractional,bytes),/integers/);
  const resourceSignature=structuredClone(manifest);resourceSignature.functions.square.inputs=['Buffer<i64>'];
  await assert.rejects(instantiateSharedPackage(resourceSignature,bytes),/scalar/);
 });
}

test('Atomic observed Node exit independently proves quiescence without guessing cleanup',async()=>{
 const {manifest,bytes}=await fixture('atomic'),threads=createRequire(import.meta.url)('node:worker_threads'),NativeWorker=threads.Worker;
 let worker,runtime;
 try{
  // Wrap the real host Worker only for an abrupt-exit fault; the guest and its protocol remain real.
  threads.Worker=class extends NativeWorker{constructor(...args){super(...args);worker=this;}};syncBuiltinESMExports();
  runtime=await instantiateSharedPackage(manifest,bytes,{output(){}});
 }finally{threads.Worker=NativeWorker;syncBuiltinESMExports();}
 try{
  assert.equal(await runtime.call('square',[7n]),49n);await worker.terminate();
  assert.equal(runtime.snapshot().state,'poisoned');assert.equal(runtime.snapshot().reservation.retained,false);
  await assert.rejects(runtime.call('square',[7n]),/poisoned/);
 }finally{await runtime.dispose();}
 assert.equal(runtime.snapshot().state,'disposed');
});
