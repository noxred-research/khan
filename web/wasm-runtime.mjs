import {createReturnedBufferRuntime,RETURNED_IMPORT_SIGNATURES} from './returned-buffer-runtime.mjs';
import {validateReturnedEnvelope} from './returned-contract.mjs';
import {createLexicalBufferRuntime,LEXICAL_IMPORT_SIGNATURES} from './lexical-buffer-runtime.mjs';
import {buildLexicalDescriptor,validateLexicalEnvelope} from './lexical-contract.mjs';
import {createOctetBufferRuntime,OCTET_IMPORT_SIGNATURES} from './octet-buffer-runtime.mjs';
import {buildOctetDescriptor,validateOctetOwnershipContract} from './octet-descriptor.mjs';
import {scanReleaseArtifact,validateDeclarations} from './wasm-binary.mjs';
import {createBufferRuntime,BUFFER_IMPORT_SIGNATURES,OWNING_RECORD_IMPORT_SIGNATURES} from './buffer-runtime.mjs';
import {formatF32,formatF64} from './format-scalars.mjs';
import {createPartialBufferRuntime,PARTIAL_IMPORT_SIGNATURES} from './partial-buffer-runtime.mjs';
import {buildPartialDescriptor,validateOwnershipContract} from './partial-descriptor.mjs';
/** Integrity-checked experimental scalar, private-resource and internal-record Wasm ABIs. */
const TYPES=new Set(['i32','i64','bool','f32','f64']);
const PRINTS=new Set(['khan_print_i64','khan_print_i32','khan_print_bool','khan_print_f32','khan_print_f64']);
function requireValue(condition,message){if(!condition)throw new Error(message);}
function keys(value,allowed){requireValue(value&&typeof value==='object'&&!Array.isArray(value),'expected manifest object');requireValue(Object.keys(value).every(k=>allowed.includes(k)),'unknown schema field');}
function scalar(value,type){
 if(type==='i64'){requireValue(typeof value==='bigint','i64 requires BigInt');requireValue(value>=-(1n<<63n)&&value<(1n<<63n),'i64 argument out of range');return value;}
 if(type==='i32'){requireValue(Number.isInteger(value)&&value>=-2147483648&&value<=2147483647,'i32 argument out of range');return value;}
 if(type==='bool'){requireValue(typeof value==='boolean','bool requires boolean');return value?1:0;}
 requireValue(typeof value==='number',`${type} requires number`);
 if(type==='f32'){requireValue(!Number.isFinite(value)||Math.abs(value)<=3.4028234663852886e38,'f32 argument out of range');return Math.fround(value);}
 return value;
}
/** Snapshot the new profile without invoking getters/toJSON or allocating giant arrays. */
export function snapshotPackageManifest(input){
 const schema=Object.getOwnPropertyDescriptor(input??{},'schema_version');
 if(schema?.value!==2&&schema?.value!==3&&schema?.value!==4&&schema?.value!==5&&schema?.value!==6&&schema?.value!==7){
  requireValue(!schema||Object.hasOwn(schema,'value'),'manifest accessor is forbidden');
  const encoded=JSON.stringify(input);
  requireValue(typeof encoded==='string'&&new TextEncoder().encode(encoded).length<=1048576,'invalid manifest byte budget');
  return JSON.parse(encoded);
 }
 let budget=1048576,nodes=0;
 function charge(n){budget-=n;requireValue(budget>=0,'manifest byte budget exhausted');}
 function clone(value,depth,key){
  requireValue(depth<=32&&++nodes<=262144,'manifest nesting/node budget exhausted');
  if(value===null||typeof value==='boolean'||typeof value==='number'){requireValue(value===null||typeof value!=='number'||Number.isFinite(value),'non-JSON manifest data');charge(8);return value;}
  if(typeof value==='string'){requireValue(value.length<=1048576,'manifest string budget exhausted');charge(new TextEncoder().encode(value).length+2);return value;}
  requireValue(value&&typeof value==='object','non-JSON manifest data');
  if(Array.isArray(value)){
   requireValue(value.length<=(key==='types'?4096:65536),'manifest array budget exhausted');charge(2+value.length);
   const result=[];
   for(let i=0;i<value.length;i++){const d=Object.getOwnPropertyDescriptor(value,String(i));requireValue(d&&Object.hasOwn(d,'value'),'manifest array must contain dense data');result.push(clone(d.value,depth+1,''));}
   return result;
  }
  requireValue(Object.getPrototypeOf(value)===Object.prototype||Object.getPrototypeOf(value)===null,'manifest requires plain data objects');
  const result=Object.create(null);let count=0;charge(2);
  for(const name in value){if(!Object.hasOwn(value,name))continue;requireValue(++count<=4096,'manifest object field budget exhausted');charge(name.length+3);const d=Object.getOwnPropertyDescriptor(value,name);requireValue(d&&Object.hasOwn(d,'value'),'manifest accessor is forbidden');result[name]=clone(d.value,depth+1,name);}
  return result;
 }
 const result=clone(input,0,'');
 requireValue(new TextEncoder().encode(JSON.stringify(result)).length<=1048576,'invalid manifest byte budget');
 return result;
}
const HEX=/^[a-f0-9]{64}$/;
const UNSAFE=new WeakMap();
/** Raw exports and memory of a live runtime. Only the generated `unsafe` binding subpath may import this; it is not part of any public binding. */
export function unsafeInternals(runtime){
 const access=UNSAFE.get(runtime);requireValue(access,'not a Khan Wasm runtime');return access();
}
async function validateRecordTypes(types,owning=false,partial=false,octets=false){
 requireValue(Array.isArray(types)&&types.length>=6&&types.length<=4096,'invalid record type descriptor budget');
 const byId=new Map(),primitives=new Set(),nominals=new Set(),primitiveTags=new Map(['i64','i32','bool','f32','f64','Buffer<i64>'].map((name,i)=>[name,i]));
 let previous='',edges=0;
 for(const type of types){
  keys(type,type.kind==='primitive'?['id','kind','name']:type.kind==='owned-text'||type.kind==='owned-bytes'?['id','kind']:['id','kind','identity','fields']);
  requireValue(HEX.test(type.id)&&type.id>previous,'invalid/duplicate/noncanonical type identity order');previous=type.id;byId.set(type.id,type);
  if(type.kind==='primitive'){requireValue(primitiveTags.has(type.name)&&!primitives.has(type.name),'invalid/duplicate primitive type');primitives.add(type.name);}
  else if(octets&&(type.kind==='owned-text'||type.kind==='owned-bytes')){requireValue(!primitives.has(type.kind),'duplicate octet descriptor');primitives.add(type.kind);}
  else{
   requireValue(type.kind==='record','unsupported owning type family');keys(type.identity,['source_sha256','declaration','arguments']);
   requireValue(HEX.test(type.identity.source_sha256)&&typeof type.identity.declaration==='string'&&/^[A-Za-z_][A-Za-z0-9_]*$/.test(type.identity.declaration)&&type.identity.declaration.length<=256,'invalid nominal record identity');
   requireValue(Array.isArray(type.identity.arguments)&&type.identity.arguments.length<=4096&&type.identity.arguments.every(id=>HEX.test(id)),'invalid ground arguments');
   const nominal=JSON.stringify([type.identity.source_sha256,type.identity.declaration,type.identity.arguments]);requireValue(!nominals.has(nominal),'duplicate nominal record identity');nominals.add(nominal);
   requireValue(Array.isArray(type.fields)&&type.fields.length<=65536,'invalid record field budget');const names=new Set();
   for(const field of type.fields){keys(field,['name','type']);requireValue(typeof field.name==='string'&&/^[A-Za-z_][A-Za-z0-9_.]*$/.test(field.name)&&field.name.length<=256&&!names.has(field.name)&&HEX.test(field.type),'invalid/duplicate record field');names.add(field.name);}
   edges+=type.identity.arguments.length+type.fields.length;requireValue(edges<=65536,'record edge budget exhausted');
  }
 }
 requireValue([...primitiveTags.keys()].every(k=>primitives.has(k))&&primitives.size<=8,'missing primitive type identities');
 // Iterative postorder bounds depth by graph size and never unfolds shared DAGs.
 const done=new Map();let pathBytes=0,owners=0;
 for(const root of types){
  if(done.has(root.id))continue;
  const active=new Set(),stack=[{type:root,leave:false}];
  while(stack.length){const frame=stack.pop(),type=frame.type;
   if(frame.leave){
    active.delete(type.id);
    const children=type.kind==='record'?type.fields.map(f=>done.get(f.type)):[];
    const copy=type.kind==='primitive'?type.name!=='Buffer<i64>':type.kind==='record'?children.every(child=>child.copy):false;
    requireValue(owning||type.kind!=='record'||copy,'record fields must derive Copy');
    const leaves=type.kind!=='record'?(copy?0:1):children.reduce((n,child)=>n+child.leaves,0);
    const depth=type.kind!=='record'?1:children.reduce((n,child)=>Math.max(n,child.depth),0)+1;
    const bytes=type.kind!=='record'?8:children.reduce((n,child)=>n+child.bytes,8);
    if(owning&&!partial){
     requireValue(bytes<=16777216,'record physical expansion budget exhausted');
     if(!copy){
      requireValue(leaves<=4096&&depth<=256,'record ownership leaf/depth budget exhausted');
      pathBytes+=leaves*(256*8+24);
      requireValue(pathBytes<=16777216,'record ownership path expansion budget exhausted');
      if(type.kind==='record')owners++;
     }
    }
    done.set(type.id,{copy,leaves,depth,bytes});continue;
   }
   if(done.has(type.id))continue;requireValue(!active.has(type.id),'cyclic record type graph');active.add(type.id);stack.push({type,leave:true});
   if(type.kind==='record')for(const id of [...type.identity.arguments,...type.fields.map(f=>f.type)].reverse()){const child=byId.get(id);requireValue(child,'unknown record child identity');stack.push({type:child,leave:false});}
  }
 }
 requireValue(octets||!owning||(partial?types.some(t=>t.kind==='record'&&!done.get(t.id).copy):owners>0),'owning schema requires an owning record descriptor');
 const encoder=new TextEncoder();
 const fromHex=value=>Uint8Array.from(value.match(/../g),byte=>parseInt(byte,16));
 const count=value=>{const bytes=new Uint8Array(8);new DataView(bytes.buffer).setBigUint64(0,BigInt(value),true);return bytes;};
 for(const type of types){
  const parts=[encoder.encode('khan-ground-type\0v1\0')];
  if(type.kind==='primitive')parts.push(Uint8Array.of(0,primitiveTags.get(type.name)));
  else if(type.kind==='owned-text'||type.kind==='owned-bytes')parts.push(Uint8Array.of(type.kind==='owned-text'?3:4));
  else{parts.push(Uint8Array.of(1),fromHex(type.identity.source_sha256));const declaration=encoder.encode(type.identity.declaration);parts.push(count(declaration.length),declaration,count(type.identity.arguments.length));for(const id of type.identity.arguments)parts.push(fromHex(id));parts.push(count(type.fields.length));for(const field of type.fields){const name=encoder.encode(field.name);parts.push(count(name.length),name,fromHex(field.type));}}
  const length=parts.reduce((n,p)=>n+p.length,0),canonical=new Uint8Array(length);let at=0;for(const part of parts){canonical.set(part,at);at+=part.length;}
  const digest=Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',canonical)),b=>b.toString(16).padStart(2,'0')).join('');
  requireValue(digest===type.id,'canonical ground type identity mismatch');
 }
}
function metadata(input){
 const manifest=snapshotPackageManifest(input);
 const lexical=manifest?.schema_version===6;
 const returned=manifest?.schema_version===7;
 if(returned)validateReturnedEnvelope(manifest,'khan-web-package');
 if(lexical)validateLexicalEnvelope(manifest,'khan-web-package');
 const octets=manifest?.schema_version===5||lexical||returned;
 const partial=manifest?.schema_version===4||octets;
 const owning=manifest?.schema_version===3||partial;
 const records=manifest?.schema_version===2||owning;
 const resource=owning|| (records?manifest.resource_mode==='buffer-i64-v0':manifest?.abi_version==='resource-wasm-0');
 keys(manifest,['schema_version','kind','abi_version','experimental','module','feature_set','max_memory_bytes','functions',...(resource?['max_resource_bytes','max_resource_handles']:[]),...(records?['language_profile','resource_mode','types']:[]),...(partial?['ownership_contract']:[]),...(octets?['max_octet_work','max_output_bytes']:[]),...(lexical||returned?['max_views','max_view_work']:[]),...(returned?['returned_contract']:[])]);
 if(!lexical&&!returned){
 requireValue(manifest.kind==='khan-web-package'&&manifest.experimental===true&&(octets?manifest.abi_version==='text-bytes-wasm-0'&&manifest.language_profile==='text-bytes-experiment-0'&&manifest.resource_mode==='buffer-i64-octets-partial-records-v2':records?manifest.language_profile==='data-types-experiment-0'&&(owning?(partial?manifest.abi_version==='partial-records-wasm-0'&&manifest.resource_mode==='buffer-i64-partial-records-v1':manifest.abi_version==='owning-records-wasm-0'&&manifest.resource_mode==='buffer-i64-owned-records-v1'):manifest.abi_version==='copy-records-wasm-0'&&['none','buffer-i64-v0'].includes(manifest.resource_mode)):manifest.schema_version===1&&['scalar-wasm-0','resource-wasm-0'].includes(manifest.abi_version)),'unknown Wasm package schema/ABI');
 }
 keys(manifest.module,['path','sha256']);requireValue(typeof manifest.module.path==='string'&&/^[A-Za-z0-9_.-]+$/.test(manifest.module.path)&&manifest.module.path!=='.'&&manifest.module.path!=='..','unsafe module path');
 requireValue(/^[a-f0-9]{64}$/.test(manifest.module.sha256),'invalid module digest');
 requireValue((manifest.feature_set==='mvp'||(!records&&(manifest.feature_set==='simd128'||(manifest.feature_set==='threads'&&!resource))))&&Number.isSafeInteger(manifest.max_memory_bytes)&&manifest.max_memory_bytes>0&&manifest.max_memory_bytes<=16777216,'invalid feature/memory contract');
 if(resource){
  requireValue(Number.isSafeInteger(manifest.max_resource_bytes)&&manifest.max_resource_bytes>=(lexical?0:1)&&manifest.max_resource_bytes<=16777216,'invalid resource byte budget');
  requireValue(Number.isSafeInteger(manifest.max_resource_handles)&&manifest.max_resource_handles>=(lexical?0:1)&&manifest.max_resource_handles<=4096,'invalid resource handle budget');
 }
 requireValue(manifest.functions&&typeof manifest.functions==='object'&&!Array.isArray(manifest.functions)&&Object.keys(manifest.functions).length<=4096,'invalid function table');
 const functions=new Map();const exports=new Set();
 for(const [name,f] of Object.entries(manifest.functions)){
  requireValue(/^[A-Za-z_][A-Za-z0-9_.]*$/.test(name)&&(!records||name.length<=256),'invalid function name');keys(f,['export','inputs','outputs','callable']);
  requireValue(typeof f.export==='string'&&/^khan_[a-f0-9]+$/.test(f.export)&&!exports.has(f.export),'invalid/duplicate export');exports.add(f.export);
  const validType=t=>TYPES.has(t)||(!records&&resource&&t==='Buffer<i64>');
  requireValue(Array.isArray(f.inputs)&&f.inputs.length<=4096&&f.inputs.every(validType)&&Array.isArray(f.outputs)&&f.outputs.length<=65536&&f.outputs.every(validType),'invalid scalar/resource signature');
  const callable=f.outputs.length<=1&&![...f.inputs,...f.outputs].includes('Buffer<i64>');
  requireValue(typeof f.callable==='boolean'&&f.callable===callable&&(!records||callable),'invalid scalar/resource callable ABI');functions.set(name,f);
 }
 if(!lexical){
 if(octets){validateOctetOwnershipContract(manifest.ownership_contract);requireValue(Number.isSafeInteger(manifest.max_octet_work)&&manifest.max_octet_work>0&&manifest.max_octet_work<=8388608&&Number.isSafeInteger(manifest.max_output_bytes)&&manifest.max_output_bytes>0&&manifest.max_output_bytes<=1048576,'invalid octet/output limits');}
 else if(partial)validateOwnershipContract(manifest.ownership_contract);
 }
 return {manifest,functions,resource,records,owning,partial,octets,lexical,returned};
}
export async function instantiatePackage(input,bytes,{output,maxOutputBytes=1048576}={}){
 const {manifest,functions,resource,records,owning,partial,octets,lexical,returned}=metadata(input);
 requireValue(bytes instanceof Uint8Array&&bytes.byteLength>0&&bytes.byteLength<=8*1024*1024,'invalid Wasm byte budget');
 requireValue(Number.isSafeInteger(maxOutputBytes)&&maxOutputBytes>=0&&maxOutputBytes<=1048576,'invalid output budget');
 // Copy before asynchronous hashing so callers cannot change verified instruction bytes.
 const owned=new Uint8Array(bytes);
 if(records&&!lexical)await validateRecordTypes(manifest.types,owning,partial,octets);
 const hash=Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',owned)),b=>b.toString(16).padStart(2,'0')).join('');
 requireValue(hash===manifest.module.sha256,'Wasm module digest mismatch');
 const declared=validateDeclarations(owned,manifest,functions);
 scanReleaseArtifact(owned,manifest);
 const module=await WebAssembly.compile(owned);
 const importSignatures=returned?RETURNED_IMPORT_SIGNATURES:lexical?LEXICAL_IMPORT_SIGNATURES:octets?OCTET_IMPORT_SIGNATURES:partial?PARTIAL_IMPORT_SIGNATURES:owning?OWNING_RECORD_IMPORT_SIGNATURES:BUFFER_IMPORT_SIGNATURES;
 for(const item of WebAssembly.Module.imports(module)){
  requireValue(item.module==='env'&&(item.kind==='memory'?item.name==='memory'&&declared.sharedMemory!==undefined:item.kind==='function'&&(item.name==='khan_fail'||PRINTS.has(item.name)||(resource&&Object.hasOwn(importSignatures,item.name)))),'undeclared Wasm host import');
  if(PRINTS.has(item.name)||item.name==='khan_octets_print_v1'||item.name==='khan_octets_view_print_v1')requireValue(typeof output==='function','module requires explicit output authority');
 }
 if(octets)maxOutputBytes=Math.min(maxOutputBytes,manifest.max_output_bytes);
 let state='initializing';let outputBytes=0;
 function emit(value,newline){
  const text=String(value)+(newline?'\n':'');const size=new TextEncoder().encode(text).length;
  if(size>maxOutputBytes-outputBytes)throw Object.assign(new Error(`${octets?'R104':'R102'}: output byte budget exhausted`),{code:octets?'R104':'R102',abiCode:octets?104:102});
  outputBytes+=size;
  try { output(text); }
  catch (cause) { throw Object.assign(new Error('R104: output callback failed',{cause}),{code:'R104',abiCode:104}); }
 }
 let instance;
 const descriptor=lexical?await buildLexicalDescriptor(manifest.types,manifest.ownership_contract.layout_sha256,manifest.language_profile):octets?await buildOctetDescriptor(manifest.types,manifest.ownership_contract.layout_sha256):partial?await buildPartialDescriptor(manifest.types,manifest.ownership_contract.layout_sha256):undefined;
 const lexicalOptions={descriptor,memory:()=>instance?.exports.memory,maxResourceBytes:manifest.max_resource_bytes,maxResourceHandles:manifest.max_resource_handles,maxOctetWork:manifest.max_octet_work,maxOutputBytes,output:text=>emit(text,false),maxViews:manifest.max_views,maxViewWork:manifest.max_view_work};
 const buffers=returned?createReturnedBufferRuntime(lexicalOptions):lexical?createLexicalBufferRuntime(lexicalOptions):octets?createOctetBufferRuntime({descriptor,memory:()=>instance?.exports.memory,maxResourceBytes:manifest.max_resource_bytes,maxResourceHandles:manifest.max_resource_handles,maxOctetWork:manifest.max_octet_work,maxOutputBytes,output:text=>emit(text,false)}):partial?createPartialBufferRuntime({descriptor,memory:()=>instance?.exports.memory,maxResourceBytes:manifest.max_resource_bytes,maxResourceHandles:manifest.max_resource_handles}):resource?createBufferRuntime({maxResourceBytes:manifest.max_resource_bytes,maxResourceHandles:manifest.max_resource_handles,owningRecords:owning,memory:()=>instance?.exports.memory}):undefined;
 const env={...buffers?.imports,khan_print_i64:emit,khan_print_i32:emit,khan_print_bool:(value,newline)=>emit(value!==0,newline),khan_print_f32:(value,newline)=>emit(formatF32(value),newline),khan_print_f64:(value,newline)=>emit(formatF64(value),newline),khan_fail:code=>{throw Object.assign(new Error(`R${String(code).padStart(3,'0')}: Khan defined failure`),{code:`R${String(code).padStart(3,'0')}`,abiCode:code});}};
 let sharedMemory;
 function memoryCheck(){const memory=sharedMemory??instance.exports.memory;if(memory instanceof WebAssembly.Memory)requireValue(memory.buffer.byteLength<=manifest.max_memory_bytes,'Wasm memory exceeds declared budget');}
 try{
  if(declared.sharedMemory)sharedMemory=new WebAssembly.Memory({initial:declared.sharedMemory.minimum,maximum:declared.sharedMemory.maximum,shared:true});
  instance=await WebAssembly.instantiate(module,{env:sharedMemory?{...env,memory:sharedMemory}:env});memoryCheck();
  for(const [name,f] of functions)if(f.callable){requireValue(typeof instance.exports[f.export]==='function'&&instance.exports[f.export].length===f.inputs.length,`Wasm signature/export mismatch for ${name}`);}
 }catch(error){buffers?.dispose();instance=null;throw error;}
 state='ready';
 const runtime=Object.freeze({
  call(name,args=[]){
   requireValue(state==='ready',`Wasm instance is ${state}`);
   state='executing';
   let entered=false;
   try{
    const f=functions.get(name);requireValue(f?.callable,'unknown or unsupported function result ABI');
    requireValue(Array.isArray(args)&&args.length===f.inputs.length,'Wasm argument count mismatch');
    const normalized=[];
    for(let i=0;i<f.inputs.length;i++){requireValue(Object.hasOwn(args,i),'missing dense argument');normalized.push(scalar(args[i],f.inputs[i]));}
    entered=true;
    const result=instance.exports[f.export](...normalized);memoryCheck();
    let converted=result;
    if(!f.outputs.length)requireValue(result===undefined,'unexpected Wasm result');
    else {const type=f.outputs[0];if(type==='bool'){requireValue(result===0||result===1,'invalid bool result');converted=result===1;}else scalar(result,type);}
    state='ready';return converted;
   }catch(error){state=entered?'poisoned':'ready';if(entered){buffers?.dispose();instance=null;}throw error;}
  },
  snapshot(){const resources=buffers?.snapshot();return Object.freeze({state,output_bytes:outputBytes,abi_version:manifest.abi_version,experimental:true,...(resources?{resource_bytes:resources.liveBytes,resource_handles:resources.liveHandles,...(partial?{resource_roots:resources.liveRoots}:{}),...(lexical||returned?{resource_views:resources.liveViews,view_work_remaining:resources.viewWork}:{})}:{})});},
  dispose(){requireValue(state!=='executing','cannot dispose an executing Wasm instance');buffers?.dispose();state='disposed';instance=null;},
 });
 UNSAFE.set(runtime,()=>{requireValue(instance,`Wasm instance is ${state}`);const memory=sharedMemory??instance.exports.memory;return Object.freeze({exports:instance.exports,memory:memory instanceof WebAssembly.Memory?memory:null});});
 return runtime;
}
