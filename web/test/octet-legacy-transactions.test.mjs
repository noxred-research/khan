import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {webcrypto} from 'node:crypto';
import {createOctetBufferRuntime,decodeOctetDescriptor} from '../octet-buffer-runtime.mjs';
import {createBufferRuntime} from '../buffer-runtime.mjs';
import {validOwner} from '../owner-namespace.mjs';
import {partialLayoutDigest} from '../partial-descriptor.mjs';
if(!globalThis.crypto)globalThis.crypto=webcrypto;
const fixtures=new URL('./fixtures/partial-records/',import.meta.url);
const originalDescriptor=new Uint8Array(fs.readFileSync(new URL('../../runtime/canonical-fixture.bin',import.meta.url)));
const descriptor=versionTwo(originalDescriptor,0x3254504b);
function versionTwo(input,magic=0x3258504b){const b=new Uint8Array(input),v=new DataView(b.buffer);v.setUint32(0,magic,true);v.setUint16(4,2,true);return b;}
function setup(options={}){const memory=new WebAssembly.Memory({initial:16,maximum:256}),runtime=createOctetBufferRuntime({descriptor,memory:()=>memory,observeReleases:true,...options});return {runtime,memory,imports:runtime.imports};}
const copy=(descriptor)=>({kind:0,descriptor,token:0n,revision:0n});
const buffer=token=>({kind:1,descriptor:3,token,revision:0n});
const record=(descriptor,out)=>({kind:2,descriptor,token:out.token,revision:out.revision});
function wire(op,descriptor,token=0n,revision=0n,path=[],operands=[],capacity=16){
 if(op>=6)capacity=0;
 const pathAt=128,operandAt=(128+path.length*4+7)&~7,resultAt=operandAt+24*operands.length,n=resultAt+32*capacity,b=new Uint8Array(n),v=new DataView(b.buffer);
 v.setUint32(0,0x3258504b,true);v.setUint16(4,2,true);v.setUint16(6,op,true);v.setUint32(8,n,true);v.setBigUint64(16,1n,true);v.setUint32(24,descriptor,true);v.setUint32(28,capacity,true);v.setBigUint64(32,token,true);v.setBigUint64(40,revision,true);
 for(const [at,value]of [[48,path.length?pathAt:0],[52,path.length],[56,operands.length?operandAt:0],[60,operands.length],[64,capacity?resultAt:0]])v.setUint32(at,value,true);
 path.forEach((x,i)=>v.setUint32(pathAt+i*4,x,true));operands.forEach((o,i)=>{const at=operandAt+i*24;v.setUint32(at,o.kind,true);v.setUint32(at+4,o.descriptor,true);v.setBigUint64(at+8,o.token,true);v.setBigUint64(at+16,o.revision,true);});return b;
}
function execute(env,b,pointer=8){new Uint8Array(env.memory.buffer,pointer,b.length).set(b);env.imports.khan_partial_owner_txn_v2(pointer,BigInt(b.length));const v=new DataView(env.memory.buffer,pointer,b.length),rows=[];for(let i=0;i<v.getUint32(104,true);i++){const at=v.getUint32(64,true)+i*32;rows.push({kind:v.getUint32(at,true),descriptor:v.getUint32(at+4,true),old:v.getBigUint64(at+8,true),new:v.getBigUint64(at+16,true),revision:v.getBigUint64(at+24,true)});}return {token:v.getBigUint64(72,true),revision:v.getBigUint64(80,true),extracted:v.getBigUint64(88,true),extractedRevision:v.getBigUint64(96,true),rows};}
function pair(env,length=1n){return execute(env,wire(1,0,0n,0n,[],[buffer(env.imports.khan_buffer_new(length)),copy(6)]));}
function outer(env){return execute(env,wire(1,5,0n,0n,[],[record(0,pair(env,2n)),record(0,pair(env,3n)),copy(2)]));}
function access(env,out,row=0,path=[]){return execute(env,wire(8,row,out.token,out.revision,path));}
function failed(env,b,code='R106'){
 const before=env.runtime.snapshot();new Uint8Array(env.memory.buffer,8,b.length).set(b);assert.throws(()=>env.imports.khan_partial_owner_txn_v2(8,BigInt(b.length)),e=>e.code===code);assert.deepEqual(new Uint8Array(env.memory.buffer,8,b.length),b);const after=env.runtime.snapshot();for(const k of ['state','liveBytes','liveHandles','liveRoots','metadataBytes'])assert.equal(after[k],before[k]);assert(after.ownershipWork<before.ownershipWork);
}
const releases=runtime=>Array.from({length:runtime.releaseCount()},(_,i)=>runtime.releaseBytesAt(i));
test('version2 Buffer regression: compiler-produced descriptor and exact scratch templates run against real host imports',async()=>{
 assert.equal(await partialLayoutDigest(originalDescriptor),JSON.parse(fs.readFileSync(new URL('canonical-fixture.json',fixtures))).layout_sha256);
 const env=setup(),b=versionTwo(fs.readFileSync(new URL('create-pair-template.bin',fixtures))),v=new DataView(b.buffer);v.setBigUint64(16,1n,true);v.setBigUint64(v.getUint32(56,true)+8,env.imports.khan_buffer_new(2n),true);const out=execute(env,b);assert.equal(out.revision,1n);assert.equal(out.rows.length,1);
 for(const name of ['access-pair','drop-pair']){const b=versionTwo(fs.readFileSync(new URL(`${name}-template.bin`,fixtures))),v=new DataView(b.buffer);v.setBigUint64(16,1n,true);v.setBigUint64(32,out.token,true);v.setBigUint64(40,out.revision,true);execute(env,b);}
 assert.equal(env.runtime.snapshot().liveRoots,0);assert.deepEqual(releases(env.runtime),[16]);env.runtime.dispose();assert.deepEqual(releases(env.runtime),[16]);
});
test('version2 Buffer regression: leafless roots, Copy holes, init and whole move preserve real identity',()=>{
 const env=setup();let out=pair(env);const take=execute(env,wire(2,0,out.token,out.revision,[0]));out=take;assert(take.extracted>0n&&take.extracted<(1n<<62n));assert.equal(env.runtime.snapshot().liveRoots,1);failed(env,wire(8,0,out.token,out.revision));
 out=execute(env,wire(2,0,out.token,out.revision,[1]));assert.equal(out.extracted,0n);failed(env,wire(8,0,out.token,out.revision,[1]));out=execute(env,wire(5,0,out.token,out.revision));failed(env,wire(8,0,out.token,out.revision,[1]));out=execute(env,wire(3,0,out.token,out.revision,[1],[copy(6)]));access(env,out,0,[1]);out=execute(env,wire(3,0,out.token,out.revision,[0],[buffer(take.extracted)]));access(env,out);execute(env,wire(6,0,out.token,out.revision));assert.equal(env.runtime.snapshot().liveHandles,0);assert.equal(env.runtime.snapshot().liveRoots,0);
});
test('version2 Buffer regression: nested mutation returns ancestor revision rows and preserves disjoint child views',()=>{
 const env=setup(),out=outer(env),left=out.rows.find(r=>r.kind===2),right=out.rows.filter(r=>r.kind===2)[1],leftView={token:left.new,revision:left.revision},rightView={token:right.new,revision:right.revision};
 const taken=execute(env,wire(2,5,out.token,out.revision,[0,0]));assert.equal(taken.rows.length,2);assert.equal(taken.rows[0].old,leftView.token);assert.equal(taken.rows[0].new,leftView.token);failed(env,wire(8,0,leftView.token,leftView.revision,[1]));access(env,rightView,0,[0]);
 failed(env,wire(2,0,rightView.token,rightView.revision,[0]));failed(env,wire(5,0,rightView.token,rightView.revision));failed(env,wire(6,0,rightView.token,rightView.revision));
 const next=execute(env,wire(2,5,taken.token,taken.revision,[1]));failed(env,wire(8,0,rightView.token,rightView.revision,[0]));access(env,{token:next.extracted,revision:next.extractedRevision},0);env.runtime.dispose();assert.equal(env.runtime.snapshot().liveRoots,0);assert.deepEqual(releases(env.runtime),[24,16]);
});
test('version2 Buffer regression: membership rejects attached primitive drop/move and retired generations',()=>{
 const env=setup(),out=pair(env,2n),token=out.rows[0].new;assert.throws(()=>env.imports.khan_buffer_move(token),e=>e.code==='R106');assert.throws(()=>env.imports.khan_buffer_drop(token,0),e=>e.code==='R106');assert.equal(env.imports.khan_buffer_len(token),2n);
 const take=execute(env,wire(2,0,out.token,out.revision,[0]));assert.throws(()=>env.imports.khan_buffer_len(token),e=>e.code==='R106');env.imports.khan_buffer_drop(take.extracted,0);env.runtime.dispose();assert.deepEqual(releases(env.runtime),[16]);
});
test('version2 Buffer regression: wrong context, duplicate/second operand, overlap, reserved and capacity failures are atomic',()=>{
 const env=setup(),out=outer(env);let b=wire(2,5,out.token,out.revision,[0,0],[],1);failed(env,b,'R105');access(env,out,5);
 b=wire(2,5,out.token,out.revision,[0,0]);new DataView(b.buffer).setBigUint64(16,2n,true);failed(env,b);
 b=wire(2,5,out.token,out.revision,[0,0]);new DataView(b.buffer).setUint32(48,129,true);failed(env,b);
 b=wire(2,5,out.token,out.revision,[0,0]);b[112]=1;failed(env,b);
 const p=pair(env);failed(env,wire(1,5,0n,0n,[],[record(0,p),record(0,p),copy(2)]));access(env,p);
 const leaf=env.imports.khan_buffer_new(1n);failed(env,wire(1,0,0n,0n,[],[buffer(leaf),copy(2)]));assert.equal(env.imports.khan_buffer_len(leaf),1n);
 failed(env,wire(4,5,out.token,out.revision,[0],[record(5,out)]));access(env,out,5);env.runtime.dispose();
});
test('version2 Buffer regression: incomplete incoming roots and supplying self root fail before publication',()=>{
 const env=setup();let out=outer(env),p=pair(env);p=execute(env,wire(2,0,p.token,p.revision,[1]));failed(env,wire(4,5,out.token,out.revision,[0],[record(0,p)]));access(env,out,5);env.runtime.dispose();
});
test('version2 Buffer regression: replacement release and terminal chronology follow declaration event/path, not allocation order',()=>{
 const env=setup();env.imports.khan_buffer_new(1n);let out=outer(env);env.imports.khan_buffer_new(4n);const incoming=pair(env,5n);out=execute(env,wire(4,5,out.token,out.revision,[0],[record(0,incoming)]));assert.deepEqual(releases(env.runtime),[16]);env.runtime.dispose();assert.deepEqual(releases(env.runtime),[16,32,24,40,8]);assert.equal(env.runtime.snapshot().liveBytes,0);env.runtime.dispose();assert.deepEqual(releases(env.runtime),[16,32,24,40,8]);
});
test('version2 Buffer regression: conditional drop requires current revision; retired exact descriptor no-ops; future/foreign reject',()=>{
 const env=setup(),out=pair(env),moved=execute(env,wire(5,0,out.token,out.revision));execute(env,wire(7,0,out.token,out.revision));failed(env,wire(7,0,moved.token,moved.revision+1n));access(env,moved);failed(env,wire(7,5,out.token,out.revision));failed(env,wire(7,0,moved.token+100n,1n));const other=setup(),foreign=pair(other);failed(env,wire(7,0,foreign.token,foreign.revision));execute(env,wire(6,0,moved.token,moved.revision));execute(env,wire(7,0,moved.token,moved.revision));other.runtime.dispose();env.runtime.dispose();
});
test('version2 Buffer regression: private memory freshness, malformed pointers, counts, reentry and cumulative failed work',()=>{
 const env=setup(),out=pair(env);env.memory.grow(1);access(env,out);assert.throws(()=>env.imports.khan_partial_owner_txn_v2(9,128n),e=>e.code==='R106');assert.throws(()=>env.imports.khan_partial_owner_txn_v2(0xfffffff8,128n),e=>e.code==='R106');
 const b=wire(8,0,out.token,out.revision);new DataView(b.buffer).setUint32(52,257,true);failed(env,b,'R105');
 const huge=new Uint8Array(1048576);huge.set(wire(8,0,out.token,out.revision));let count=0;while(env.runtime.snapshot().ownershipWork>0){new Uint8Array(env.memory.buffer,0,huge.length).set(huge);assert.throws(()=>env.imports.khan_partial_owner_txn_v2(0,BigInt(huge.length)),e=>e.code==='R106'||e.code==='R105');assert(++count<12);}env.runtime.dispose();assert.equal(env.runtime.snapshot().liveRoots,0);
});
test('version2 Buffer regression: allocation failure sweep preserves prior owners and writable scratch, terminal drain needs no reservation',()=>{
 let failures=0,succeeded=false;
 for(let failAt=0;failAt<40;failAt++){const env=setup({failAt}),leaf=env.imports.khan_buffer_new(3n),b=wire(1,0,0n,0n,[],[buffer(leaf),copy(6)]);new Uint8Array(env.memory.buffer,8,b.length).set(b);
  try{env.imports.khan_partial_owner_txn_v2(8,BigInt(b.length));succeeded=true;}catch(e){assert.equal(e.code,'R105');assert.equal(env.imports.khan_buffer_len(leaf),3n);assert.deepEqual(new Uint8Array(env.memory.buffer,8,b.length),b);assert.equal(env.runtime.snapshot().liveRoots,0);failures++;}
  env.runtime.dispose();assert.equal(env.runtime.snapshot().liveBytes,0);assert.equal(env.runtime.snapshot().liveRoots,0);assert.deepEqual(releases(env.runtime),[24]);if(succeeded)break;
 }assert(succeeded&&failures>=5);
});
test('version2 Buffer regression: legacy owner bound preserved, partial namespace bounded, mixed profile tokens reject',()=>{
 assert(validOwner(1n<<31n));assert(!validOwner(1n<<31n,true));assert(validOwner((1n<<31n)-1n,true));assert(((((1n<<31n)-1n)<<31n)|((1n<<31n)-1n))<(1n<<62n));assert(((1n<<62n)|(((1n<<31n)-1n)<<31n)|((1n<<31n)-1n))<(1n<<63n));
 const legacy=createBufferRuntime({maxResourceBytes:64,maxResourceHandles:4}),token=legacy.imports.khan_buffer_new(1n),env=setup();assert.throws(()=>env.imports.khan_buffer_len(token),e=>e.code==='R106');legacy.dispose();env.runtime.dispose();
});
test('version2 Buffer regression: descriptor cycles, duplicate identities and wrong edge owner reject before execution',()=>{
 for(const mutation of [b=>b.set(b.subarray(64,96),112),b=>new DataView(b.buffer).setUint32(448,7,true),b=>new DataView(b.buffer).setUint32(452,0,true)]){const b=new Uint8Array(descriptor);mutation(b);assert.throws(()=>decodeOctetDescriptor(b));}
});
test('version2 Buffer regression: full zero-leaf root quota is independent from buffers and exhausted capacity preserves incoming owner',()=>{
 const env=setup();for(let i=0;i<4096;i++){const token=env.imports.khan_buffer_new(0n),out=execute(env,wire(1,0,0n,0n,[],[buffer(token),copy(6)],1)),take=execute(env,wire(2,0,out.token,out.revision,[0],[],1));env.imports.khan_buffer_drop(take.extracted,0);}assert.equal(env.runtime.snapshot().liveRoots,4096);assert.equal(env.runtime.snapshot().liveHandles,0);
 const token=env.imports.khan_buffer_new(1n);failed(env,wire(1,0,0n,0n,[],[buffer(token),copy(6)],1),'R105');assert.equal(env.imports.khan_buffer_len(token),1n);env.runtime.dispose();assert.equal(env.runtime.snapshot().liveRoots,0);assert.equal(env.runtime.snapshot().liveBytes,0);assert(env.runtime.releaseTruncated());
});
test('version2 Buffer regression: payload peak quota prevents replacement allocation before old payload destruction',()=>{
 const env=setup({maxResourceBytes:24,maxResourceHandles:2}),out=pair(env,2n);assert.throws(()=>env.imports.khan_buffer_new(2n),e=>e.code==='R105');access(env,out);assert.equal(env.runtime.releaseCount(),0);env.runtime.dispose();assert.deepEqual(releases(env.runtime),[16]);
});
test('version2 Buffer regression: actual allocator boundary rejects partial without consuming owner and retains legacy32-bit domain',async()=>{
 const source=fs.readFileSync(new URL('../owner-namespace.mjs',import.meta.url),'utf8').replace('let nextOwner = 1n;', 'let nextOwner = (1n << 31n) - 1n;');
 const allocator=await import(`data:text/javascript;base64,${Buffer.from(source).toString('base64')}#octet-version2-regression`);assert.equal(allocator.allocateOwner(true),(1n<<31n)-1n);assert.throws(()=>allocator.allocateOwner(true),e=>e.code==='R105');assert.equal(allocator.allocateOwner(false),1n<<31n);assert.throws(()=>allocator.allocateOwner(true),e=>e.code==='R105');assert.throws(()=>allocator.allocateOwner(false),e=>e.code==='R105');
});
test('version2 Buffer regression: host memory authority reentry is rejected without mutation',()=>{
 const memory=new WebAssembly.Memory({initial:1,maximum:256});let runtime,reentry=false;
 runtime=createOctetBufferRuntime({descriptor,memory(){if(reentry)runtime.imports.khan_buffer_new(1n);return memory;}});const env={runtime,memory,imports:runtime.imports},out=pair(env);reentry=true;failed(env,wire(8,0,out.token,out.revision));reentry=false;access(env,out);runtime.dispose();
});
test('version2 Buffer regression: generation, revision and shared event exhaustion reject atomically under reduced real counter ceilings',()=>{
 for(const [options,operation]of [
  [{testCounterCeilings:{sequence:3n}},(env,out)=>wire(5,0,out.token,out.revision)],
  [{testCounterCeilings:{revision:1n}},(env,out)=>wire(2,0,out.token,out.revision,[1])],
  [{testCounterCeilings:{event:3n}},(env,out)=>wire(2,0,out.token,out.revision,[0])],
 ]){const env=setup(options);let out=pair(env);if(options.testCounterCeilings.sequence){out=execute(env,wire(5,0,out.token,out.revision));}failed(env,operation(env,out),'R105');access(env,out);env.runtime.dispose();assert.deepEqual(releases(env.runtime),[8]);}
});
test('version2 Buffer regression: small retained metadata ceiling exhausts issued history without making old tokens valid',()=>{
 const env=setup({maxRoots:1,maxResourceHandles:1,maxMetadataBytes:144});let retired;
 for(let i=0;i<2;i++){const out=pair(env,0n);execute(env,wire(6,0,out.token,out.revision));retired=out;}
 const token=env.imports.khan_buffer_new(0n);failed(env,wire(1,0,0n,0n,[],[buffer(token),copy(6)],1),'R105');execute(env,wire(7,0,retired.token,retired.revision));assert.equal(env.imports.khan_buffer_len(token),0n);env.runtime.dispose();
});
// Structurally valid private wire controls exercise the real host, not a model.
// Ground identities here are ordered fixture IDs; no source/loader qualification.
function wideDescriptor(width,copyFields=false){
 const count=copyFields?3:2,typesEnd=64+count*48,b=new Uint8Array(typesEnd+width*8),v=new DataView(b.buffer),recordRow=count-1;
 v.setUint32(0,0x3254504b,true);v.setUint16(4,2,true);v.setUint32(8,b.length,true);v.setUint32(12,count,true);v.setUint32(16,width,true);v.setUint32(20,64,true);v.setUint32(24,typesEnd,true);
 for(let i=0;i<count;i++)b[64+i*48+31]=i+1;v.setUint32(100,6,true);if(copyFields)v.setUint32(148,1,true);v.setUint32(64+recordRow*48+32,1,true);v.setUint32(64+recordRow*48+44,width,true);
 for(let i=0;i<width;i++){v.setUint32(typesEnd+i*8,recordRow,true);v.setUint32(typesEnd+i*8+4,copyFields&&i!==0?1:0,true);}return b;
}
test('version2 Buffer regression: review regression: full4096-leaf CREATE uses bounded indexed lookup and still admits full quota',()=>{
 const env=setup({descriptor:wideDescriptor(4096)}),operands=[];for(let i=0;i<4096;i++)operands.push({kind:1,descriptor:0,token:env.imports.khan_buffer_new(0n),revision:0n});
 const before=env.runtime.snapshot().ownershipWork,out=execute(env,wire(1,1,0n,0n,[],operands,4096)),consumed=before-env.runtime.snapshot().ownershipWork;
 assert.equal(out.rows.length,4096);assert.equal(env.runtime.snapshot().liveHandles,4096);assert.equal(env.runtime.snapshot().liveRoots,1);assert(consumed<1048576,`actual charged work ${consumed}`);assert(consumed<300000,`regression bound ${consumed}`);
 access(env,out,1,[4095]);execute(env,wire(6,1,out.token,out.revision));assert.equal(env.runtime.snapshot().liveHandles,0);assert.equal(env.runtime.snapshot().liveRoots,0);env.runtime.dispose();
});
test('version2 Buffer regression: maximum legal wire cannot evade per-transaction work through Copy operand validation; failed replays charge cumulatively',()=>{
 const width=43670,env=setup({descriptor:wideDescriptor(width,true)}),token=env.imports.khan_buffer_new(1n),operands=[{kind:1,descriptor:0,token,revision:0n}];for(let i=1;i<width;i++)operands.push(copy(1));
 const b=wire(1,2,0n,0n,[],operands,1);assert(b.length<=1048576);let failedAttempts=0;
 while(env.runtime.snapshot().ownershipWork>0){const previous=env.runtime.snapshot().ownershipWork;failed(env,b,'R105');assert(previous-env.runtime.snapshot().ownershipWork>=Math.min(previous,b.length));assert.equal(env.imports.khan_buffer_len(token),1n);assert(++failedAttempts<10);}
 env.runtime.dispose();assert.equal(env.runtime.snapshot().liveBytes,0);assert.equal(env.runtime.snapshot().liveRoots,0);
});
test('version2 Buffer regression: reserved leaf index deletion/rekey handles collisions, removes retired keys and preserves unrelated owners',()=>{
 const env=setup({maxResourceHandles:8});let tokens=Array.from({length:8},(_,i)=>env.imports.khan_buffer_new(BigInt(i+1)));
 for(let round=0;round<200;round++){const i=(round*7)%8,old=tokens[i];tokens[i]=env.imports.khan_buffer_move(old);assert.throws(()=>env.imports.khan_buffer_len(old),e=>e.code==='R106');for(let j=0;j<8;j++)assert.equal(env.imports.khan_buffer_len(tokens[j]),BigInt(j+1));}
 for(let i=0;i<8;i+=2){env.imports.khan_buffer_drop(tokens[i],0);env.imports.khan_buffer_drop(tokens[i],1);tokens[i]=env.imports.khan_buffer_new(BigInt(i+1));}
 for(let i=0;i<8;i++)assert.equal(env.imports.khan_buffer_len(tokens[i]),BigInt(i+1));env.runtime.dispose();assert.equal(env.runtime.snapshot().liveHandles,0);
});
