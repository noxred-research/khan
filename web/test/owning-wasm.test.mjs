import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {instantiatePackage,snapshotPackageManifest} from '../wasm-runtime.mjs';
import {createWorkerScheduler} from '../worker-runtime.mjs';
import {createBufferRuntime} from '../buffer-runtime.mjs';
import {owningFixtures} from './support.mjs';

const hash=bytes=>createHash('sha256').update(bytes).digest('hex');
async function inputs(){
  owningFixtures();
  const locator=JSON.parse(await readFile(new URL('../../target/owning-wasm-tests/inputs.json',import.meta.url),'utf8'));
  assert.equal(locator.schema_version,1);
  assert.equal(hash(await readFile(locator.source)),locator.source_sha256);
  assert.equal(hash(await readFile(locator.compiler)),locator.compiler_sha256);
  const manifest=JSON.parse(await readFile(locator.manifest,'utf8'));
  const bytes=new Uint8Array(await readFile(locator.module));
  assert.equal(hash(bytes),manifest.module.sha256);return {manifest,bytes};
}
const u32=value=>{const bytes=[];do{const low=value&127;value>>>=7;bytes.push(low|(value?128:0));}while(value);return bytes;};
const string=text=>{const bytes=[...new TextEncoder().encode(text)];return [...u32(bytes.length),...bytes];};
const section=(id,payload)=>[id,...u32(payload.length),...payload];
function abiRecord(manifest){
  const {module,kind,experimental,...record}=manifest;return structuredClone({...record,kind:'khan-wasm-abi'});
}
function embedded(bytes,record){
  let at=8;const parts=[bytes.subarray(0,8)];
  const read=()=>{let n=0,shift=0,b;do{b=bytes[at++];n+=(b&127)*2**shift;shift+=7;}while(b&128);return n;};
  while(at<bytes.length){const start=at,id=bytes[at++],size=read(),end=at+size;let reserved=false;
    if(id===0){const len=read();reserved=new TextDecoder().decode(bytes.subarray(at,at+len))==='khan.abi';}
    if(!reserved)parts.push(bytes.subarray(start,end));at=end;
  }
  parts.push(Uint8Array.from(section(0,[...string('khan.abi'),...new TextEncoder().encode(JSON.stringify(record))])));
  const result=new Uint8Array(parts.reduce((n,p)=>n+p.length,0));let offset=0;
  for(const part of parts){result.set(part,offset);offset+=part.length;}return result;
}
function rehash(manifest,bytes){return {...manifest,module:{...manifest.module,sha256:hash(bytes)}};}
function canonical(type){
  const count=n=>{const b=Buffer.alloc(8);b.writeBigUInt64LE(BigInt(n));return b;};
  const name=text=>{const b=Buffer.from(text);return [count(b.length),b];};
  const parts=[Buffer.from('khan-ground-type\0v1\0')];
  if(type.kind==='primitive')parts.push(Buffer.from([0,['i64','i32','bool','f32','f64','Buffer<i64>'].indexOf(type.name)]));
  else {parts.push(Buffer.from([1]),Buffer.from(type.identity.source_sha256,'hex'),...name(type.identity.declaration),count(type.identity.arguments.length));
    for(const id of type.identity.arguments)parts.push(Buffer.from(id,'hex'));
    parts.push(count(type.fields.length));for(const field of type.fields)parts.push(...name(field.name),Buffer.from(field.type,'hex'));
  }
  return hash(Buffer.concat(parts));
}

test('actual owning artifact runs nested projections and whole take with only scalar wrappers',async()=>{
  const data=await inputs();let output='';
  assert.equal(data.manifest.schema_version,3);assert.equal(data.manifest.abi_version,'owning-records-wasm-0');
  const runtime=await instantiatePackage(data.manifest,data.bytes,{output:text=>output+=text});
  runtime.call('main');assert.equal(output,'7\n99\n');
  assert.equal(runtime.snapshot().resource_bytes,0);assert.equal(runtime.snapshot().resource_handles,0);
  const module=await WebAssembly.compile(data.bytes);
  assert.ok(WebAssembly.Module.imports(module).some(x=>x.name==='khan_owning_record_rekey_v1'));
  assert.deepEqual(WebAssembly.Module.exports(module).filter(x=>x.kind==='function').map(x=>x.name).sort(),Object.values(data.manifest.functions).map(x=>x.export).sort());
  assert.deepEqual(Object.keys(data.manifest.functions).sort(),['main','spin','trap_owned']);
  assert.equal(runtime.instance,undefined);assert.throws(()=>runtime.call('pass'),/unsupported/);runtime.dispose();
  const limited=await instantiatePackage({...data.manifest,max_resource_bytes:24,max_resource_handles:2},data.bytes,{output(){}});
  for(let i=0;i<20;i++){
    limited.call('main');assert.equal(limited.snapshot().resource_bytes,0);assert.equal(limited.snapshot().resource_handles,0);
  }
  limited.dispose();
});

test('actual owning trap, quota, output quota and callback failures poison and drain once',async()=>{
  const data=await inputs();
  for(const [name,options,code] of [
    ['trap_owned',{},'R012'],['main',{manifest:{...data.manifest,max_resource_bytes:16}},'R105'],
    ['main',{maxOutputBytes:1},'R102'],['main',{throwOutput:true},'R104'],
  ]){
    let output='',runtime;
    runtime=await instantiatePackage(options.manifest??data.manifest,data.bytes,{maxOutputBytes:options.maxOutputBytes,
      output:text=>{output+=text;assert.equal(runtime.snapshot().state,'executing');
        assert.throws(()=>runtime.call('main'),/executing/);assert.throws(()=>runtime.dispose(),/executing/);
        if(options.throwOutput)throw Error('consumer failure');}});
    assert.throws(()=>runtime.call(name),{code});
    assert.equal(runtime.snapshot().state,'poisoned');assert.equal(runtime.snapshot().resource_bytes,0);assert.equal(runtime.snapshot().resource_handles,0);
    assert.throws(()=>runtime.call('main'),/poisoned/);
    if(name==='trap_owned')assert.equal(output,'17\n');if(options.throwOutput)assert.equal(output,'7\n');
    runtime.dispose();runtime.dispose();assert.equal(runtime.snapshot().resource_bytes,0);
  }
});

test('actual trap cleanup orders record fields rather than original allocation chronology',async()=>{
  const data=await inputs();let instance;
  const buffers=createBufferRuntime({maxResourceBytes:128,maxResourceHandles:4,owningRecords:true,memory:()=>instance.exports.memory});
  const released=[];
  const env={...buffers.imports,khan_buffer_drop(token,conditional){
    const before=buffers.snapshot();buffers.imports.khan_buffer_drop(token,conditional);
    const after=buffers.snapshot();if(after.liveHandles<before.liveHandles)released.push(before.liveBytes-after.liveBytes);
  },khan_print_i64(){},khan_fail(){throw Object.assign(Error('trap'),{code:'R012'});}};
  instance=(await WebAssembly.instantiate(data.bytes,{env})).instance;
  assert.throws(()=>instance.exports[data.manifest.functions.trap_owned.export](),{code:'R012'});
  released.push(...buffers.dispose());assert.deepEqual(released,[8,16]);
  assert.equal(buffers.snapshot().liveBytes,0);assert.equal(buffers.snapshot().liveHandles,0);
});

test('owning metadata, canonical shapes and embedded binding reject before instance creation',async()=>{
  const data=await inputs();const original=WebAssembly.instantiate;let instances=0;
  WebAssembly.instantiate=(...args)=>{instances++;return original(...args);};
  try {
    for(const mutate of [
      m=>{m.schema_version=2;m.abi_version='copy-records-wasm-0';m.resource_mode='buffer-i64-v0';},
      m=>{m.resource_mode='buffer-i64-v0';},m=>{m.types.find(t=>t.identity?.declaration==='Pair').fields.reverse();},
      m=>{m.types.find(t=>t.identity?.declaration==='Outer').identity.arguments=['0'.repeat(64)];},
      m=>{m.types.find(t=>t.identity?.declaration==='Pair').copy=true;},
      m=>{m.functions.main.inputs=['Buffer<i64>'];},m=>{m.functions.main.callable=false;},
      m=>{m.max_resource_handles=4097;},
    ]){const manifest=structuredClone(data.manifest);mutate(manifest);
      await assert.rejects(instantiatePackage(manifest,data.bytes));assert.equal(instances,0);
    }
    const changed=abiRecord(data.manifest);changed.types.find(t=>t.identity?.declaration==='Pair').fields[0].name='forged';
    const bytes=embedded(data.bytes,changed);
    await assert.rejects(instantiatePackage(rehash(data.manifest,bytes),bytes),/embedded ABI/);assert.equal(instances,0);
    for(const shape of ['leaves','depth','copy-expansion']){
      const manifest=structuredClone(data.manifest);const primitives=manifest.types.filter(t=>t.kind==='primitive');
      let child=primitives.find(t=>t.name===(shape==='copy-expansion'?'i64':'Buffer<i64>')).id;
      const types=[...primitives];
      for(let i=0;i<(shape==='depth'?257:25);i++){
        const type={kind:'record',identity:{source_sha256:'1'.repeat(64),declaration:`Shape${i}`,arguments:[]},
          fields:[{name:'left',type:child},...(shape==='depth'?[]:[{name:'right',type:child}])]};
        type.id=canonical(type);types.push(type);child=type.id;
      }
      manifest.types=types.sort((a,b)=>a.id.localeCompare(b.id));
      await assert.rejects(instantiatePackage(manifest,data.bytes),/ownership|physical expansion/);assert.equal(instances,0);
    }
  } finally {WebAssembly.instantiate=original;}
});

test('schema 3 snapshots reject accessors before invoking them and retain async-independent authority',async()=>{
  const data=await inputs();let invoked=0;
  for(const key of ['types','functions','resource_mode']){
    const manifest=structuredClone(data.manifest);Object.defineProperty(manifest,key,{enumerable:true,get(){invoked++;return data.manifest[key];}});
    assert.throws(()=>snapshotPackageManifest(manifest),/accessor/);
    await assert.rejects(instantiatePackage(manifest,data.bytes),/accessor/);
  }
  assert.equal(invoked,0);
  const manifest=structuredClone(data.manifest),bytes=new Uint8Array(data.bytes);let output='';
  const pending=instantiatePackage(manifest,bytes,{output:text=>output+=text});
  manifest.types[0].id='0'.repeat(64);manifest.max_resource_bytes=0;bytes.fill(0);
  const runtime=await pending;runtime.call('main');assert.equal(output,'7\n99\n');runtime.dispose();
});

test('owning batch physical pointer/count/result signature is exact and old schemas cannot import it',async()=>{
  const data=await inputs();const original=WebAssembly.instantiate;let instances=0;
  WebAssembly.instantiate=(...args)=>{instances++;return original(...args);};
  try {
    for(const [params,results] of [[[0x7e,0x7e],[]],[[0x7f,0x7f],[]],[[0x7f,0x7e],[0x7e]]]){
      const manifest=structuredClone(data.manifest);manifest.functions={};
      const raw=Uint8Array.from([0,97,115,109,1,0,0,0,
        ...section(1,[1,0x60,params.length,...params,results.length,...results]),
        ...section(2,[1,...string('env'),...string('khan_owning_record_rekey_v1'),0,0])]);
      const bytes=embedded(raw,abiRecord(manifest));
      await assert.rejects(instantiatePackage(rehash(manifest,bytes),bytes),/host signature/);assert.equal(instances,0);
    }
    for(const schema of [1,2]){
      const manifest=structuredClone(data.manifest);manifest.schema_version=schema;manifest.functions={};
      manifest.abi_version=schema===1?'resource-wasm-0':'copy-records-wasm-0';
      if(schema===1){delete manifest.language_profile;delete manifest.resource_mode;delete manifest.types;}
      else {manifest.resource_mode='buffer-i64-v0';manifest.types=manifest.types.filter(t=>t.kind==='primitive');}
      const raw=Uint8Array.from([0,97,115,109,1,0,0,0,
        ...section(1,[1,0x60,2,0x7f,0x7e,0]),
        ...section(2,[1,...string('env'),...string('khan_owning_record_rekey_v1'),0,0])]);
      const bytes=embedded(raw,abiRecord(manifest));
      await assert.rejects(instantiatePackage(rehash(manifest,bytes),bytes),/host import/);assert.equal(instances,0);
    }
  } finally {WebAssembly.instantiate=original;}
});

test('actual owning Workers run copied jobs and cancel or expire a loop with live aggregate leaves',async t=>{
  const scheduler=createWorkerScheduler({platform:'node',timeoutMs:10000});t.after(()=>scheduler.dispose());
  const data=await inputs();let output='';
  assert.equal((await scheduler.submit({...data,name:'main',output:text=>output+=text}).result).status,'success');
  assert.equal(output,'7\n99\n');
  const failed=await scheduler.submit({...data,name:'trap_owned',output(){}}).result;
  assert.equal(failed.status,'failed');assert.equal(failed.error.code,'R012');
  let callbacks=0;
  const outputFailure=await scheduler.submit({...data,name:'main',output(){callbacks++;throw Error('consumer failure');}}).result;
  assert.equal(outputFailure.status,'failed');assert.equal(outputFailure.error.code,'R104');assert.equal(callbacks,1);
  const outputQuota=await scheduler.submit({...data,name:'main',maxOutputBytes:1,output(){throw Error('output should be rejected before delivery');}}).result;
  assert.equal(outputQuota.status,'failed');assert.equal(outputQuota.error.code,'R102');assert.equal(scheduler.snapshot().active,0);
  const controller=new AbortController();let started;const start=new Promise(resolve=>started=resolve);
  const task=scheduler.submit({...data,name:'spin',signal:controller.signal,output:text=>{assert.equal(text,'1\n');started();}});
  await Promise.race([start,task.result.then(result=>{throw Error(`loop ended before start ${result.status}`);})]);
  let ticks=0;const timer=setInterval(()=>ticks++,5);await new Promise(resolve=>setTimeout(resolve,30));clearInterval(timer);assert.ok(ticks>=2);
  controller.abort();assert.equal((await task.result).status,'cancelled');assert.equal(scheduler.snapshot().active,0);
  let observed=false;assert.equal((await scheduler.submit({...data,name:'spin',timeoutMs:1000,output(){observed=true;}}).result).status,'timed_out');
  assert.equal(observed,true);assert.equal(scheduler.snapshot().active,0);
  const copied=await inputs();let copiedOutput='';const job=scheduler.submit({...copied,name:'main',output:text=>copiedOutput+=text});
  copied.bytes.fill(0);copied.manifest.types[0].id='f'.repeat(64);
  assert.equal((await job.result).status,'success');assert.equal(copiedOutput,'7\n99\n');
});
