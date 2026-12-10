import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {instantiatePackage} from '../wasm-runtime.mjs';
const root=new URL('./fixtures/text-wasm/empty-text-owner/',import.meta.url);
function u32(bytes,cursor){let n=0,shift=0;for(;;){const b=bytes[cursor.at++];n+=(b&127)*2**shift;if(!(b&128))return n;shift+=7;}}
function encode(n){const a=[];do{const b=n&127;n=Math.floor(n/128);a.push(b|(n?128:0));}while(n);return a;}
function renameExports(bytes,prefix,kind){
 const parts=[bytes.subarray(0,8)],cursor={at:8};let renamed=0;
 while(cursor.at<bytes.length){const start=cursor.at,id=bytes[cursor.at++],size=u32(bytes,cursor),begin=cursor.at,end=begin+size;cursor.at=end;
  if(id!==7){parts.push(bytes.subarray(start,end));continue;}
  const p={at:begin},count=u32(bytes,p),output=encode(count);
  for(let i=0;i<count;i++){const length=u32(bytes,p),name=bytes.subarray(p.at,p.at+length);p.at+=length;const current=bytes[p.at++],index=u32(bytes,p);
   const changed=current===kind?Uint8Array.of(...prefix,...name):name;if(current===kind)renamed++;
   output.push(...encode(changed.length),...changed,current,...encode(index));
  }
  parts.push(Uint8Array.of(7,...encode(output.length),...output));
 }
 assert(renamed);return new Uint8Array(Buffer.concat(parts));
}
for(const [label,prefix,kind]of [
 ['memory BOM',[239,187,191],2],['public function BOM',[239,187,191],0],
 ['memory NUL',[0],2],['public function NUL',[0],0],
])test(`schema5 rejects physical ${label} declaration before initialization`,async()=>{
 const manifest=JSON.parse(await readFile(new URL('main.web.json',root),'utf8')),original=new Uint8Array(await readFile(new URL('main.wasm',root))),bytes=renameExports(original,prefix,kind);
 manifest.module.sha256=createHash('sha256').update(bytes).digest('hex');
 const exports=WebAssembly.Module.exports(new WebAssembly.Module(bytes));assert(exports.some(e=>e.name.charCodeAt(0)===(prefix[0]===0?0:65279)));
 let output='';await assert.rejects(()=>instantiatePackage(manifest,bytes,{output:s=>output+=s}));assert.equal(output,'');
});
