import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {instantiatePackage} from '../wasm-runtime.mjs';
import {wasmFixtures} from './support.mjs';
const root=new URL('../../target/wasm-tests/',import.meta.url);
async function inputs(){wasmFixtures();return {manifest:JSON.parse(await readFile(new URL('scalar.web.json',root),'utf8')),bytes:await readFile(new URL('scalar.wasm',root))};}
test('executes actual Khan Wasm with checked BigInt ABI and output',async()=>{
 const {manifest,bytes}=await inputs();let output='';const runtime=await instantiatePackage(manifest,bytes,{output:text=>output+=text});
 assert.equal(runtime.call('square',[7n]),49n);runtime.call('main',[]);assert.equal(output,'144\n');assert.equal(runtime.snapshot().state,'ready');
 assert.throws(()=>runtime.call('square',[7]),/i64 requires BigInt/);assert.throws(()=>runtime.call('square',[1n<<63n]),/range/);
 assert.equal(runtime.call('square',[-3n]),9n);assert.equal(runtime.call('square',[3n]),9n);
 assert.throws(()=>runtime.call('square',[1n,2n]),/argument count/);
});
test('rejects corrupt bytes, unknown schema and missing output authority',async()=>{
 const {manifest,bytes}=await inputs();const corrupted=Buffer.from(bytes);corrupted[0]^=1;
 await assert.rejects(instantiatePackage(manifest,corrupted,{output(){}}),/digest/);
 await assert.rejects(instantiatePackage({...manifest,schema_version:2},bytes,{output(){}}),/schema/);
 await assert.rejects(instantiatePackage(manifest,bytes),/output authority/);
});
test('does not expose raw instance or mutable manifest objects',async()=>{
 const {manifest,bytes}=await inputs();const runtime=await instantiatePackage(manifest,bytes,{output(){}});
 manifest.functions.square.export='nonexistent';assert.equal(runtime.call('square',[5n]),25n);
 assert.equal(runtime.instance,undefined);runtime.dispose();assert.throws(()=>runtime.call('square',[1n]),/disposed/);
});

test('defined Wasm trap preserves prior output and poisons subsequent calls',async()=>{
 const {manifest,bytes}=await inputs();let output='';const runtime=await instantiatePackage(manifest,bytes,{output:text=>output+=text});
 assert.throws(()=>runtime.call('fail',[]),/R001/);assert.equal(output,'7\n');assert.equal(runtime.snapshot().state,'poisoned');assert.throws(()=>runtime.call('square',[7n]),/poisoned/);
});

function section(id,payload){return [id,payload.length,...payload];}
function stringBytes(text){const b=[...new TextEncoder().encode(text)];return [b.length,...b];}
function moduleBytes(sections){return new Uint8Array([0,97,115,109,1,0,0,0,...sections.flat()]);}
function packageFor(bytes,name,inputs,outputs,memory=16777216){
 const symbol='khan_'+[...new TextEncoder().encode(name)].map(b=>b.toString(16).padStart(2,'0')).join('');
 return {schema_version:1,kind:'khan-web-package',abi_version:'scalar-wasm-0',experimental:true,module:{path:'fixture.wasm',sha256:createHash('sha256').update(bytes).digest('hex')},feature_set:'mvp',max_memory_bytes:memory,functions:{[name]:{export:symbol,inputs,outputs,callable:outputs.length<=1}}};
}
function i32Identity(){return moduleBytes([section(1,[1,0x60,1,0x7f,1,0x7f]),section(3,[1,0]),section(7,[1,...stringBytes('khan_6964'),0,0]),section(10,[1,4,0,0x20,0,0x0b])]);}
test('actual binary signatures reject a falsely relabeled f64 interface',async()=>{
 const bytes=i32Identity();assert.equal((await WebAssembly.instantiate(bytes)).instance.exports.khan_6964(1.75),1);
 await assert.rejects(instantiatePackage(packageFor(bytes,'id',['f64'],['f64']),bytes),/signature/);
});
test('hidden unbounded memory is rejected before instantiation',async()=>{
 const body=[0,0x41,2,0x40,0,0x1a,0x3f,0,0x0b];
 const bytes=moduleBytes([section(1,[1,0x60,0,1,0x7f]),section(3,[1,0]),section(5,[1,0,1]),section(7,[1,...stringBytes('khan_67726f77'),0,0]),section(10,[1,body.length,...body])]);
 assert.equal((await WebAssembly.instantiate(bytes)).instance.exports.khan_67726f77(),3);
 await assert.rejects(instantiatePackage(packageFor(bytes,'grow',[],['i32'],65536),bytes),/memory/);
});
test('sparse arguments cannot become successful implicit zero values',async()=>{
 const bytes=i32Identity();const runtime=await instantiatePackage(packageFor(bytes,'id',['i32'],['i32']),bytes);
 assert.throws(()=>runtime.call('id',new Array(1)),/argument|i32/);assert.equal(runtime.call('id',[17]),17);
});
test('start sections cannot perform output before package validation',async()=>{
 const body=[0,0x42,7,0x41,1,0x10,0,0x0b];
 const bytes=moduleBytes([section(1,[2,0x60,2,0x7e,0x7f,0,0x60,0,0]),section(2,[1,...stringBytes('env'),...stringBytes('khan_print_i64'),0,0]),section(3,[1,1]),section(7,[1,...stringBytes('khan_6d61696e'),0,1]),section(8,[1]),section(10,[1,body.length,...body])]);
 let output='';await assert.rejects(instantiatePackage(packageFor(bytes,'main',['i64'],[]),bytes,{output:t=>output+=t}));assert.equal(output,'');
});
test('host output callbacks cannot reenter or dispose a running instance',async()=>{
 const {manifest,bytes}=await inputs();let runtime;let entered=false;let disposed=false;
 runtime=await instantiatePackage(manifest,bytes,{output(){try{runtime.call('square',[2n]);entered=true;}catch(e){assert.match(e.message,/executing/);}try{runtime.dispose();disposed=true;}catch(e){assert.match(e.message,/executing/);}}});
 runtime.call('main',[]);assert.equal(entered,false);assert.equal(disposed,false);assert.equal(runtime.snapshot().state,'ready');
});

test('argument access happens under the same nonreentrant entry guard',async()=>{
 const {manifest,bytes}=await inputs();let output='';const runtime=await instantiatePackage(manifest,bytes,{output:t=>output+=t});
 const args=[7n];let nested;
 Object.defineProperty(args,0,{get(){try{runtime.call('fail',[]);}catch(e){nested=e.message;}return 7n;}});
 assert.equal(runtime.call('square',args),49n);assert.match(nested,/executing/);assert.equal(output,'');assert.equal(runtime.snapshot().state,'ready');
});
test('custom argument iterators do not change indexed ABI values',async()=>{
 const bytes=i32Identity();const runtime=await instantiatePackage(packageFor(bytes,'id',['i32'],['i32']),bytes);
 const args=[17];args[Symbol.iterator]=function*(){yield 99;};assert.equal(runtime.call('id',args),17);
});
