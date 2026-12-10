import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {instantiatePackage,snapshotPackageManifest} from '../wasm-runtime.mjs';

const base=new URL('./fixtures/text-wasm/byte-vs-scalar-unicode/',import.meta.url);
async function fixture(){return {manifest:JSON.parse(await readFile(new URL('main.web.json',base),'utf8')),bytes:new Uint8Array(await readFile(new URL('main.wasm',base)))};}
for(const [name,mutate]of [
 ['profile',m=>m.language_profile='data-types-experiment-0'],
 ['ABI',m=>m.abi_version='partial-records-wasm-0'],
 ['resource family',m=>m.resource_mode='buffer-i64-partial-records-v1'],
 ['storage contract',m=>m.ownership_contract.version='partial-records-v1'],
 ['layout digest',m=>m.ownership_contract.layout_sha256='0'.repeat(64)],
 ['work ceiling expansion',m=>m.max_octet_work=8388609],
 ['output ceiling expansion',m=>m.max_output_bytes=1048577],
 ['unknown grant',m=>m.host_capability='filesystem'],
 ['Text opaque identity',m=>m.types.find(x=>x.kind==='owned-text').id='f'.repeat(64)],
 ['Text scalar relabel',m=>m.functions.main.outputs=['i64']],
 ['descriptor family relabel',m=>m.types.find(x=>x.kind==='owned-text').kind='owned-bytes'],
 ['unclaimed Text fields',m=>m.types.find(x=>x.kind==='owned-text').fields=[]],
])test(`schema5 rejects ${name} before effects`,async()=>{
 const data=await fixture();mutate(data.manifest);let output='';
 await assert.rejects(()=>instantiatePackage(data.manifest,data.bytes,{output:s=>output+=s}));assert.equal(output,'');
});
test('schema5 rejects accessor, sparse, prototype and oversized snapshots without reading getters',async()=>{
 const {manifest}=await fixture();let reads=0;
 Object.defineProperty(manifest,'types',{enumerable:true,get(){reads++;throw Error('getter');}});
 assert.throws(()=>snapshotPackageManifest(manifest),/accessor/);assert.equal(reads,0);
 const sparse=(await fixture()).manifest;sparse.types=new Array(8);assert.throws(()=>snapshotPackageManifest(sparse),/dense/);
 const inherited=(await fixture()).manifest;Object.setPrototypeOf(inherited,{grant:1});assert.throws(()=>snapshotPackageManifest(inherited),/plain/);
 const huge=(await fixture()).manifest;huge.types=new Array(4097).fill(null);assert.throws(()=>snapshotPackageManifest(huge),/budget/);
});
function readU32(bytes,cursor){let n=0,shift=0;for(;;){const b=bytes[cursor.at++];n+=(b&127)*2**shift;if(!(b&128))return n;shift+=7;}}
function u32(n){const bytes=[];do{let b=n&127;n=Math.floor(n/128);if(n)b|=128;bytes.push(b);}while(n);return bytes;}
function changeAbi(bytes,mutate){
 const parts=[bytes.subarray(0,8)],cursor={at:8};let changed=false;
 while(cursor.at<bytes.length){const start=cursor.at,id=bytes[cursor.at++],n=readU32(bytes,cursor),payload=cursor.at,end=payload+n;cursor.at=end;
  if(id===0){const p={at:payload},length=readU32(bytes,p),name=new TextDecoder().decode(bytes.subarray(p.at,p.at+length));p.at+=length;
   if(name==='khan.abi'){const text=mutate(new TextDecoder().decode(bytes.subarray(p.at,end))),body=new TextEncoder().encode(text),nameBytes=bytes.subarray(payload,p.at),size=nameBytes.length+body.length;
    parts.push(Uint8Array.of(id,...u32(size)),nameBytes,body);changed=true;continue;}}
  parts.push(bytes.subarray(start,end));
 }
 assert(changed);return new Uint8Array(Buffer.concat(parts));
}
for(const [name,mutate]of [
 ['duplicate literal key',s=>s.replace('"schema_version":5','"schema_version":4,"schema_version":5')],
 ['duplicate escaped key',s=>s.replace('"schema_version":5','"schema_version":4,"schema_\\u0076ersion":5')],
 ['nested ignored duplicate key',s=>s.replace('"max_roots":4096','"max_roots":1,"max_roots":4096')],
])test(`schema5 embedded ABI rejects ${name} with rehashed actual module`,async()=>{
 const data=await fixture();data.bytes=changeAbi(data.bytes,mutate);data.manifest.module.sha256=createHash('sha256').update(data.bytes).digest('hex');let output='';
 await assert.rejects(()=>instantiatePackage(data.manifest,data.bytes,{output:s=>output+=s}),/duplicate/);assert.equal(output,'');
});
for(const [id,name]of [['byte-vs-scalar-unicode','khan_octets_len_v1'],['partial-owned-text-record','khan_partial_owner_txn_v2']])test(`schema5 rejects wrong helper contract ${name} before effects`,async()=>{
 const root=new URL(`./fixtures/text-wasm/${id}/`,import.meta.url),manifest=JSON.parse(await readFile(new URL('main.web.json',root),'utf8')),bytes=new Uint8Array(await readFile(new URL('main.wasm',root)));
 const needle=new TextEncoder().encode(name),at=Buffer.from(bytes).indexOf(needle);assert(at>=0);bytes[at+needle.length-1]=name.endsWith('2')?49:57;
 manifest.module.sha256=createHash('sha256').update(bytes).digest('hex');let output='';await assert.rejects(()=>instantiatePackage(manifest,bytes,{output:s=>output+=s}),/import/);assert.equal(output,'');
});
test('schema5 snapshots actual instruction bytes and metadata before asynchronous validation',async()=>{
 const data=await fixture();let output='';const pending=instantiatePackage(data.manifest,data.bytes,{output:s=>output+=s});
 data.bytes.fill(0);data.manifest.types.length=0;data.manifest.functions.main.callable=false;
 const pkg=await pending;pkg.call('main');assert.equal(output,'9\n4\n196\n128512\n');pkg.dispose();
});
test('schema5 requires explicit Text output authority before instantiation',async()=>{
 const root=new URL('./fixtures/text-wasm/embedded-nul-output/',import.meta.url),manifest=JSON.parse(await readFile(new URL('main.web.json',root),'utf8')),bytes=new Uint8Array(await readFile(new URL('main.wasm',root)));
 await assert.rejects(()=>instantiatePackage(manifest,bytes),/output authority/);
});
