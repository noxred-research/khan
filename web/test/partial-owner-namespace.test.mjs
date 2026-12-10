import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
const data=s=>`data:text/javascript;base64,${Buffer.from(s).toString('base64')}`;
const descriptor=new Uint8Array(fs.readFileSync(new URL('../../runtime/canonical-fixture.bin',import.meta.url)));
let identity=0;
async function factories(start=1n){
 const original=fs.readFileSync(new URL('../owner-namespace.mjs',import.meta.url),'utf8');
 const source=original.replace('let nextOwner = 1n;',`let nextOwner = ${start}n;`)+`\n// Unique privileged test module ${identity++}.\nexport function advanceOwner(value){if(value<nextOwner)throw Error('nonmonotonic test jump');nextOwner=value;}\nexport function counters(){return {nextOwner,highestPartialOwner};}\n`;
 const namespaceURL=data(source),legacyURL=data(fs.readFileSync(new URL('../buffer-runtime.mjs',import.meta.url),'utf8').replace("'./owner-namespace.mjs'",JSON.stringify(namespaceURL))),partialURL=data(fs.readFileSync(new URL('../partial-buffer-runtime.mjs',import.meta.url),'utf8').replace("'./owner-namespace.mjs'",JSON.stringify(namespaceURL)).replace("'./buffer-runtime.mjs'",JSON.stringify(legacyURL)));
 return {namespace:await import(namespaceURL),legacy:await import(legacyURL),partial:await import(partialURL)};
}
function create(host,memory){const token=host.imports.khan_buffer_new(2n),bytes=new Uint8Array(208),v=new DataView(bytes.buffer);
 for(const [at,n]of [[0,0x3158504b],[8,208],[28,1],[56,128],[60,2],[64,176],[128,1],[132,3],[156,6]])v.setUint32(at,n,true);v.setUint16(4,1,true);v.setUint16(6,1,true);v.setBigUint64(16,1n,true);v.setBigUint64(136,token,true);new Uint8Array(memory.buffer,8,208).set(bytes);host.imports.khan_partial_owner_txn_v1(8,208n);const out=new DataView(memory.buffer,8,208);return {token:out.getBigUint64(72,true),revision:out.getBigUint64(80,true)};
}
function request(op,token,revision){const b=new Uint8Array(128),v=new DataView(b.buffer);v.setUint32(0,0x3158504b,true);v.setUint16(4,1,true);v.setUint16(6,op,true);v.setUint32(8,128,true);v.setBigUint64(16,1n,true);v.setBigUint64(32,token,true);v.setBigUint64(40,revision,true);return b;}
function reject(host,memory,bytes){const before=host.snapshot();new Uint8Array(memory.buffer,8,bytes.length).set(bytes);assert.throws(()=>host.imports.khan_partial_owner_txn_v1(8,BigInt(bytes.length)),e=>e.code==='R106');assert.deepEqual(new Uint8Array(memory.buffer,8,bytes.length),bytes);const after=host.snapshot();for(const k of ['state','liveBytes','liveHandles','liveRoots','metadataBytes'])assert.equal(after[k],before[k]);assert(after.ownershipWork<before.ownershipWork);}
test('physical partner reservation fixes original actual-factory namespace collision in both directions',async()=>{
 const f=await factories(),memory=new WebAssembly.Memory({initial:1,maximum:256}),host=f.partial.createPartialBufferRuntime({descriptor,memory:()=>memory,observeReleases:true}),root=create(host,memory);
 assert.equal(root.token,4611686020574871553n);f.namespace.advanceOwner((1n<<31n)+1n);
 const old=f.legacy.createBufferRuntime({maxResourceBytes:64,maxResourceHandles:1}),foreign=old.imports.khan_buffer_new(1n);assert.equal(foreign>>31n,(1n<<31n)+2n);assert.notEqual(root.token,foreign);
 for(const op of [6,7,8])reject(host,memory,request(op,foreign,root.revision));
 for(const invoke of [()=>old.imports.khan_buffer_len(root.token),()=>old.imports.khan_buffer_get(root.token,0n),()=>old.imports.khan_buffer_move(root.token),()=>old.imports.khan_buffer_drop(root.token,0),()=>old.imports.khan_buffer_drop(root.token,1)])assert.throws(invoke,e=>e.code==='R106');
 assert.equal(old.imports.khan_buffer_len(foreign),1n);assert.equal(host.snapshot().liveBytes,16);assert.equal(host.releaseCount(),0);old.dispose();host.dispose();assert.equal(host.releaseBytesAt(0),16);
});
test('physical reservations survive root retirement and complete instance disposal',async()=>{
 const f=await factories(),memory=new WebAssembly.Memory({initial:1,maximum:256}),host=f.partial.createPartialBufferRuntime({descriptor,memory:()=>memory}),oldRoot=create(host,memory),drop=request(6,oldRoot.token,oldRoot.revision);
 new Uint8Array(memory.buffer,8,128).set(drop);host.imports.khan_partial_owner_txn_v1(8,128n);assert.equal(host.snapshot().liveRoots,0);host.dispose();
 const before=f.namespace.counters();assert.equal(before.highestPartialOwner,1n);f.namespace.advanceOwner((1n<<31n)+1n);const old=f.legacy.createBufferRuntime({maxResourceBytes:64,maxResourceHandles:1}),leaf=old.imports.khan_buffer_new(1n);assert.notEqual(leaf,oldRoot.token);assert.equal(leaf>>31n,(1n<<31n)+2n);assert.throws(()=>old.imports.khan_buffer_drop(oldRoot.token,1),e=>e.code==='R106');old.dispose();assert.equal(f.namespace.counters().highestPartialOwner,1n);
});
test('interleaved lower profiles reserve a bounded conservative frontier while upper legacy limit stays intact',async()=>{
 const f=await factories();assert.equal(f.namespace.allocateOwner(false),1n);assert.equal(f.namespace.allocateOwner(true),2n);assert.equal(f.namespace.allocateOwner(false),3n);assert.equal(f.namespace.allocateOwner(true),4n);assert.equal(f.namespace.allocateOwner(false),5n);assert.equal(f.namespace.counters().highestPartialOwner,4n);
 f.namespace.advanceOwner(1n<<31n);assert.equal(f.namespace.allocateOwner(false),1n<<31n);assert.equal(f.namespace.allocateOwner(false),(1n<<31n)+5n);f.namespace.advanceOwner((1n<<32n)-1n);
 const old=f.legacy.createBufferRuntime({maxResourceBytes:64,maxResourceHandles:1}),leaf=old.imports.khan_buffer_new(1n);assert.equal(leaf>>31n,(1n<<32n)-1n);assert.equal(old.imports.khan_buffer_len(leaf),1n);old.dispose();const exhausted=f.namespace.counters();assert.throws(()=>f.namespace.allocateOwner(false),e=>e.code==='R105');assert.deepEqual(f.namespace.counters(),exhausted);
});
test('last partial physical reservation and rejected factories leave namespace counters unchanged',async()=>{
 const f=await factories((1n<<31n)-1n),memory=new WebAssembly.Memory({initial:1,maximum:256}),host=f.partial.createPartialBufferRuntime({descriptor,memory:()=>memory}),root=create(host,memory);assert.equal((root.token&~(1n<<62n))>>31n,(1n<<31n)-1n);assert(root.token<(1n<<63n));
 let before=f.namespace.counters();assert.throws(()=>f.partial.createPartialBufferRuntime({descriptor,memory:()=>memory}),e=>e.code==='R105');assert.deepEqual(f.namespace.counters(),before);
 const boundary=f.legacy.createBufferRuntime({maxResourceBytes:64,maxResourceHandles:1}),leaf=boundary.imports.khan_buffer_new(1n);assert.equal(leaf>>31n,1n<<31n);assert.notEqual(root.token,leaf);before=f.namespace.counters();
 for(let i=0;i<3;i++){assert.throws(()=>f.legacy.createBufferRuntime({maxResourceBytes:64,maxResourceHandles:1}),e=>e.code==='R105');assert.deepEqual(f.namespace.counters(),before);}host.dispose();boundary.dispose();assert.equal(f.namespace.counters().highestPartialOwner,(1n<<31n)-1n);
});
