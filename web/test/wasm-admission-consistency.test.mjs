import {test} from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {createHash} from 'node:crypto';
import {instantiatePackage} from '../wasm-runtime.mjs';
const baseline=JSON.parse(fs.readFileSync(new URL('./fixtures/admission-consistency/provenance.json',import.meta.url)));
for(const c of baseline.cases)for(const [name,hash]of Object.entries(c.files)){const file=new URL(`./fixtures/admission-consistency/${c.id}/${name}`,import.meta.url);assert.equal(createHash('sha256').update(fs.readFileSync(file)).digest('hex'),hash);}
const decode=(b,p)=>{let n=0,s=0;for(;;){const x=b[p.at++];n+=(x&127)*2**s;if(!(x&128))return n;s+=7;}};
const encode=n=>{const b=[];do{const x=n&127;n=Math.floor(n/128);b.push(x|(n?128:0));}while(n);return b;};
function mutate(bytes,mode){
 const parts=[bytes.subarray(0,8)],p={at:8};let changed=false;
 while(p.at<bytes.length){const start=p.at,id=bytes[p.at++],size=decode(bytes,p),at=p.at,end=at+size;p.at=end;
  if(mode==='name'&&id===7){const c={at},count=decode(bytes,c),out=encode(count);for(let i=0;i<count;i++){const n=decode(bytes,c),name=bytes.subarray(c.at,c.at+n);c.at+=n;const kind=bytes[c.at++],index=decode(bytes,c),renamed=kind===2?Uint8Array.of(239,187,191,...name):name;out.push(...encode(renamed.length),...renamed,kind,...encode(index));if(kind===2)changed=true;}parts.push(Uint8Array.of(id,...encode(out.length),...out));continue;}
  if(mode==='json'&&id===0){const c={at},n=decode(bytes,c),name=new TextDecoder().decode(bytes.subarray(c.at,c.at+n));c.at+=n;if(name==='khan.abi'){const original=new TextDecoder().decode(bytes.subarray(c.at,end));const text=original.replace(/"schema_version":([1-4])/,'"schema_version":0,"schema_version":$1');assert.notEqual(text,original);const json=new TextEncoder().encode(text),prefix=bytes.subarray(at,c.at),out=new Uint8Array(Buffer.concat([prefix,json]));parts.push(Uint8Array.of(id,...encode(out.length)),out);changed=true;continue;}}
  parts.push(bytes.subarray(start,end));
 }
 assert(changed);return new Uint8Array(Buffer.concat(parts));
}
for(const c of baseline.cases){
 test(`unchanged canonical schema${c.schema} original artifact executes`,async()=>{
  const root=new URL(`./fixtures/admission-consistency/${c.id}/`,import.meta.url),manifest=JSON.parse(fs.readFileSync(new URL('main.web.json',root))),bytes=new Uint8Array(fs.readFileSync(new URL('main.wasm',root)));let output='';
  const pkg=await instantiatePackage(manifest,bytes,{output:s=>output+=s});pkg.call('main');assert.equal(output,c.schema===1||c.schema===2?'42\n':c.schema===3?'1\n':'');pkg.dispose();
 });
 for(const mode of ['name','json'])test(`schema${c.schema} rejects ${mode==='name'?'BOM memory alias':'duplicate embedded key'} before activation`,async()=>{
  const root=new URL(`./fixtures/admission-consistency/${c.id}/`,import.meta.url),manifest=JSON.parse(fs.readFileSync(new URL('main.web.json',root))),bytes=mutate(new Uint8Array(fs.readFileSync(new URL('main.wasm',root))),mode);manifest.module.sha256=createHash('sha256').update(bytes).digest('hex');let output='';
  await assert.rejects(()=>instantiatePackage(manifest,bytes,{output:s=>output+=s}));assert.equal(output,'');
 });
}
