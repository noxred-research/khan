import test from 'node:test';
import assert from 'node:assert/strict';
import {createOctetBufferRuntime,decodeOctetDescriptor} from '../octet-buffer-runtime.mjs';
function descriptor(){
 const b=new Uint8Array(280),v=new DataView(b.buffer),u=(at,n)=>v.setUint32(at,n,true);
 for(const [at,n]of [[0,0x3254504b],[8,280],[12,4],[16,3],[20,64],[24,256]])u(at,n);v.setUint16(4,2,true);
 for(let n=0;n<4;n++){const at=64+48*n;b[at]=n+1;u(at+32,n===0?2:n===1?3:n===3?1:0);u(at+36,n===2?6:0);if(n===3)u(at+44,3);}
 for(let n=0;n<3;n++){u(256+8*n,3);u(260+8*n,n);}return b;
}
function setup(options={}){const memory=new WebAssembly.Memory({initial:2,maximum:256}),output=[];const runtime=createOctetBufferRuntime({descriptor:descriptor(),memory:()=>memory,output:s=>output.push(s),observeReleases:true,...options});return {memory,runtime,i:runtime.imports,output};}
function make(e,kind,bytes,offset=64){new Uint8Array(e.memory.buffer,offset,bytes.length).set(bytes);return e.i.khan_octets_new_wasm_v1(kind,offset,bytes.length);}
const releases=r=>Array.from({length:r.releaseCount()},(_,i)=>r.releaseBytesAt(i));
test('version two decoder and host preserve BOM NUL and scalar versus byte meaning',()=>{
 assert.equal(decodeOctetDescriptor(descriptor()).types[0].leaves,1);
 const e=setup(),bytes=Uint8Array.from([239,187,191,196,176,0,240,159,152,128]),t=make(e,1,bytes);
 assert.equal(e.i.khan_octets_len_v1(t,1),10n);assert.equal(e.i.khan_octets_scalars_v1(t),4n);
 assert.equal(e.i.khan_octets_scalar_v1(t,0n),65279n);assert.equal(e.i.khan_octets_scalar_v1(t,3n),128512n);
 e.i.khan_octets_print_v1(t);assert.deepEqual(e.output,['\uFEFFİ\0😀']);e.runtime.dispose();assert.deepEqual(releases(e.runtime),[10]);
});
test('strict invalid UTF8 reports original byte offset and does not publish owner',()=>{
 const e=setup();const old=e.runtime.snapshot();
 assert.throws(()=>make(e,1,Uint8Array.of(97,98,255)),x=>x.code==='TX102'&&x.message.includes('byte 2'));
 const now=e.runtime.snapshot();assert.equal(now.liveBytes,old.liveBytes);assert.equal(now.liveHandles,old.liveHandles);assert(now.octetWork<old.octetWork);e.runtime.dispose();
});
test('constructor validates u32 overflow and zero length ranges before effects',()=>{
 const e=setup();for(const [offset,length]of [[-1,1],[131073,0],[131072,1],[0,-1]])assert.throws(()=>e.i.khan_octets_new_wasm_v1(1,offset,length),x=>x.code==='R106');
 const t=e.i.khan_octets_new_wasm_v1(1,131072,0);assert.equal(e.i.khan_octets_len_v1(t,1),0n);e.runtime.dispose();
});
test('numeric byte and Text families cannot be interchanged',()=>{
 const e=setup(),t=make(e,1,Uint8Array.of(120)),b=make(e,2,Uint8Array.of(255,0));
 assert.equal(e.i.khan_octets_byte_v1(b,2,0n),255n);
 for(const f of [()=>e.i.khan_buffer_len(t),()=>e.i.khan_buffer_get(t,0n),()=>e.i.khan_buffer_move(t),()=>e.i.khan_buffer_drop(t,0),()=>e.i.khan_octets_len_v1(t,2),()=>e.i.khan_octets_len_v1(b,1)])assert.throws(f,x=>x.code==='R106');
 e.runtime.dispose();assert.deepEqual(releases(e.runtime),[2,1]);
});
test('explicit copies validate scalar boundaries and stale moves preserve live new owner',()=>{
 const e=setup(),t=make(e,1,new TextEncoder().encode('İ😀'));
 assert.throws(()=>e.i.khan_octets_copy_v1(t,1,1n,2n),x=>x.code==='TX103');
 const c=e.i.khan_octets_copy_v1(t,1,2n,6n);assert.equal(e.i.khan_octets_scalars_v1(c),1n);
 const m=e.i.khan_octets_move_v1(t,1);assert.throws(()=>e.i.khan_octets_len_v1(t,1),x=>x.code==='R106');e.i.khan_octets_drop_v1(t,1,1);assert.equal(e.i.khan_octets_len_v1(m,1),6n);
 e.runtime.dispose();assert.deepEqual(releases(e.runtime),[6,4]);
});
test('conversion preserves current token and invalid decode retains owner until terminal disposal',()=>{
 const e=setup(),t=make(e,1,new TextEncoder().encode('İ'));
 assert.equal(e.i.khan_octets_convert_v1(t,1),t);assert.equal(e.i.khan_octets_byte_v1(t,2,0n),196n);assert.equal(e.i.khan_octets_convert_v1(t,2),t);
 const b=make(e,2,Uint8Array.of(97,255));assert.throws(()=>e.i.khan_octets_convert_v1(b,2),x=>x.code==='TX102'&&x.message.includes('byte 1'));
 assert.equal(e.i.khan_octets_len_v1(b,2),2n);e.runtime.dispose();assert.deepEqual(releases(e.runtime),[2,2]);
});
test('failed work remains charged while cleanup stays available',()=>{
 const e=setup({maxOctetWork:7}),t=make(e,2,Uint8Array.of(1,2,3));
 assert.throws(()=>e.i.khan_octets_copy_v1(t,2,0n,3n),x=>x.code==='R100');
 assert.equal(e.runtime.snapshot().octetWork,0);e.i.khan_octets_drop_v1(t,2,0);assert.equal(e.runtime.snapshot().liveBytes,0);e.runtime.dispose();
});
test('output callback cannot dispose or reenter an active octet call',()=>{
 let e;
 const rejected=[];
 e=setup({output:()=>{
  for(const call of [()=>e.runtime.dispose(),()=>e.i.khan_octets_len_v1(t,1)]){
   assert.throws(call,x=>x.code==='R106');rejected.push(true);
  }
 }});
 const t=make(e,1,Uint8Array.of(120));
 e.i.khan_octets_print_v1(t);
 assert.equal(rejected.length,2);
 assert.equal(e.i.khan_octets_len_v1(t,1),1n);
 e.runtime.dispose();assert.deepEqual(releases(e.runtime),[1]);
});
test('descriptor admits a single canonical row for each built in owner family',()=>{
 for(const kind of [2,3]){
  const bytes=descriptor(),view=new DataView(bytes.buffer);
  view.setUint32(64+48*2+32,kind,true);view.setUint32(64+48*2+36,0,true);
  assert.throws(()=>decodeOctetDescriptor(bytes),e=>e.code==='R106');
 }
});
test('zero output ceiling permits nonprinting owners and fails printing with R104',()=>{
 const e=setup({maxOutputBytes:0}),t=make(e,1,Uint8Array.of(120));
 assert.equal(e.i.khan_octets_len_v1(t,1),1n);
 assert.throws(()=>e.i.khan_octets_print_v1(t),x=>x.code==='R104');
 assert.deepEqual(e.output,[]);e.runtime.dispose();assert.deepEqual(releases(e.runtime),[1]);
});
test('typed constructor allocation failure sweep publishes no owner and drains without reservations',()=>{
 let failures=0,success=false;
 for(let failAt=0;failAt<16;failAt++){
  const e=setup({failAt});
  try{make(e,1,Uint8Array.of(120));success=true;}
  catch(error){assert.equal(error.code,'R105');assert.equal(e.runtime.snapshot().liveHandles,0);assert.equal(e.runtime.snapshot().liveBytes,0);failures++;}
  e.runtime.dispose();assert.equal(e.runtime.snapshot().liveHandles,0);
  assert.deepEqual(releases(e.runtime),success?[1]:[]);
  if(success)break;
 }
 assert(success&&failures>=3);
});
test('typed move allocation failures retain current token and exact release chronology',()=>{
 let failures=0,success=false;
 for(let failAt=3;failAt<20;failAt++){
  const e=setup({failAt}),t=make(e,2,Uint8Array.of(1,2));
  try{const moved=e.i.khan_octets_move_v1(t,2);assert.equal(e.i.khan_octets_len_v1(moved,2),2n);success=true;}
  catch(error){assert.equal(error.code,'R105');assert.equal(e.i.khan_octets_len_v1(t,2),2n);failures++;}
  assert.equal(e.runtime.snapshot().liveHandles,1);e.runtime.dispose();assert.deepEqual(releases(e.runtime),[2]);
  if(success)break;
 }
 assert(success&&failures>=2);
});
function wire(op,row,token=0n,revision=0n,path=[],operands=[],capacity=16){
 if(op>=6)capacity=0;
 const pathAt=128,operandAt=(pathAt+path.length*4+7)&~7,resultAt=operandAt+24*operands.length,n=resultAt+32*capacity,b=new Uint8Array(n),v=new DataView(b.buffer);
 v.setUint32(0,0x3258504b,true);v.setUint16(4,2,true);v.setUint16(6,op,true);v.setUint32(8,n,true);v.setBigUint64(16,1n,true);v.setUint32(24,row,true);v.setUint32(28,capacity,true);v.setBigUint64(32,token,true);v.setBigUint64(40,revision,true);
 for(const [at,value]of [[48,path.length?pathAt:0],[52,path.length],[56,operands.length?operandAt:0],[60,operands.length],[64,capacity?resultAt:0]])v.setUint32(at,value,true);
 path.forEach((x,i)=>v.setUint32(pathAt+i*4,x,true));operands.forEach((o,i)=>{const at=operandAt+i*24;v.setUint32(at,1,true);v.setUint32(at+4,o.row,true);v.setBigUint64(at+8,o.token,true);});return b;
}
function transaction(e,b){const at=1024;new Uint8Array(e.memory.buffer,at,b.length).set(b);e.i.khan_partial_owner_txn_v2(at,BigInt(b.length));const v=new DataView(e.memory.buffer,at,b.length);return {token:v.getBigUint64(72,true),revision:v.getBigUint64(80,true),extracted:v.getBigUint64(88,true)};}
test('mixed typed records take convert and reject wrong-family init without losing parent authority',()=>{
 const e=setup(),t=make(e,1,new TextEncoder().encode('İ')),b=make(e,2,Uint8Array.of(255)),n=e.i.khan_buffer_new(1n);
 let r=transaction(e,wire(1,3,0n,0n,[],[{row:0,token:t},{row:1,token:b},{row:2,token:n}]));
 assert.throws(()=>e.i.khan_octets_convert_v1(t,1),x=>x.code==='R106');
 const taken=transaction(e,wire(2,3,r.token,r.revision,[0]));r=taken;
 const changed=e.i.khan_octets_convert_v1(taken.extracted,1);
 assert.throws(()=>transaction(e,wire(3,3,r.token,r.revision,[0],[{row:0,token:changed}])),x=>x.code==='R106');
 assert.equal(e.i.khan_octets_len_v1(changed,2),2n);
 e.i.khan_octets_convert_v1(changed,2);r=transaction(e,wire(3,3,r.token,r.revision,[0],[{row:0,token:changed}]));
 transaction(e,wire(6,3,r.token,r.revision));assert.equal(e.runtime.snapshot().liveRoots,0);assert.equal(e.runtime.snapshot().liveHandles,0);
 assert.deepEqual(releases(e.runtime),[8,1,2]);e.runtime.dispose();
});
test('typed owners reject foreign instances and retain bytes when guest memory grows',()=>{
 const e=setup(),other=setup(),t=make(e,1,new TextEncoder().encode('😀'));
 assert.throws(()=>other.i.khan_octets_len_v1(t,1),x=>x.code==='R106');e.memory.grow(1);new Uint8Array(e.memory.buffer).fill(255);
 assert.equal(e.i.khan_octets_scalar_v1(t,0n),128512n);assert.equal(e.i.khan_octets_byte_v1(t,1,0n),240n);
 e.runtime.dispose();other.runtime.dispose();
});
