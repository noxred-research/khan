import {parseOctetJson} from './octet-json.mjs';

export const SHARED_LIFECYCLE=freezeShared({
 khan_wasm_context_new_v1:[[0x7e,0x7f,0x7f,0x7f,0x7f,0x7f,0x7f],[0x7f]],
 khan_wasm_context_inputs_v1:[[0x7f],[0x7f]],
 khan_wasm_context_outputs_v1:[[0x7f],[0x7f]],
 khan_wasm_context_report_v1:[[0x7f],[0x7f]],
 khan_wasm_context_finish_v1:[[0x7f],[0x7f]],
 khan_wasm_context_drop_v1:[[0x7f],[0x7f]],
 khan_wasm_bootstrap_status_v1:[[],[0x7f]],
 khan_wasm_bootstrap_alloc_v1:[[0x7f,0x7f],[0x7f]],
});
export function sharedEnsure(condition,message){if(!condition)throw new Error(message);}
const encoder=new TextEncoder();
const TYPES=new Set(['i32','i64','bool','f32','f64']);
const DIGEST=/^[a-f0-9]{64}$/;
const TOP=['schema_version','kind','abi_version','language_profile','resource_mode','feature_set','target_contract','source_contract_sha256','physical_layout_sha256','runtime_fingerprint_sha256','memory','runtime_limits','sources','functions'];
export function exactSharedKeys(value,expected){
 sharedEnsure(value&&typeof value==='object'&&!Array.isArray(value),'expected shared manifest record');
 const keys=Object.keys(value);
 sharedEnsure(keys.length===expected.length&&keys.every(k=>expected.includes(k)),'unknown or missing shared manifest field');
}
export function freezeShared(value){if(value&&typeof value==='object'){for(const key of Object.keys(value))freezeShared(value[key]);Object.freeze(value);}return value;}
export function parseSharedJson(text){
 sharedEnsure(typeof text==='string'&&text.length<=1048576&&encoder.encode(text).length<=1048576,'shared JSON byte budget exhausted');
 const value=parseOctetJson(text);
 // Every numeric field in schema8 is an integer. Preserve this lexical distinction before JSON loses it.
 for(let at=0;at<text.length;at++){
  if(text[at]==='"'){for(at++;at<text.length;at++){if(text[at]==='\\')at++;else if(text[at]==='"')break;}continue;}
  if(text[at]==='-'||/[0-9]/.test(text[at])){
   const start=at;while(at<text.length&&/[0-9eE+.-]/.test(text[at]))at++;
   sharedEnsure(/^-?(0|[1-9][0-9]*)$/.test(text.slice(start,at)),'shared JSON numbers must be integers');at--;
  }
 }
 return value;
}
/** Copy data properties only, before any asynchronous operation. Never invoke user accessors. */
export function snapshotSharedManifest(input){
 if(typeof input==='string')input=parseSharedJson(input);
 let bytes=0,nodes=0;
 function charge(n){bytes+=n;sharedEnsure(bytes<=1048576,'shared manifest byte budget exhausted');}
 function copy(value,depth){
  sharedEnsure(depth<=32&&++nodes<=262144,'shared manifest nesting/node budget exhausted');
  if(value===null||typeof value==='boolean'){charge(JSON.stringify(value).length);return value;}
  if(typeof value==='number'){sharedEnsure(Number.isFinite(value),'non-JSON shared manifest number');charge(JSON.stringify(value).length);return value;}
  if(typeof value==='string'){sharedEnsure(value.length<=1048576,'shared manifest string budget exhausted');charge(encoder.encode(JSON.stringify(value)).length);return value;}
  sharedEnsure(value&&typeof value==='object','non-JSON shared manifest value');
  const array=Array.isArray(value),prototype=Object.getPrototypeOf(value);
  sharedEnsure(array?prototype===Array.prototype:prototype===Object.prototype||prototype===null,'non-data shared manifest object');
  const names=Reflect.ownKeys(value);
  sharedEnsure(names.length<=65537&&names.every(k=>typeof k==='string'),'shared manifest key budget exhausted');
  if(array){
   sharedEnsure(value.length<=65536&&names.length===value.length+1,'shared manifest arrays must be dense data');charge(2+Math.max(value.length-1,0));
   const result=[];
   for(let i=0;i<value.length;i++){const d=Object.getOwnPropertyDescriptor(value,String(i));sharedEnsure(d&&Object.hasOwn(d,'value')&&d.enumerable,'shared manifest accessor or sparse array');result.push(copy(d.value,depth+1));}
   return result;
  }
  const result=Object.create(null);charge(2+Math.max(names.length-1,0));
  for(const name of names){const d=Object.getOwnPropertyDescriptor(value,name);sharedEnsure(d&&Object.hasOwn(d,'value')&&d.enumerable,'shared manifest accessor/non-data field');charge(encoder.encode(JSON.stringify(name)).length+1);result[name]=copy(d.value,depth+1);}
  return result;
 }
 return freezeShared(copy(input,0));
}
function integer(value,max,name,min=0){sharedEnsure(Number.isSafeInteger(value)&&value>=min&&value<=max,`invalid shared ${name}`);}
export function validateSharedManifest(manifest,{embedded=false}={}){
 exactSharedKeys(manifest,embedded?TOP:[...TOP,'module']);
 sharedEnsure(manifest.schema_version===8&&manifest.kind==='khan-wasm-shared-package'&&manifest.language_profile==='shared-ownership-experiment-0'&&manifest.resource_mode==='compiled-rust-shared','unknown shared schema/profile');
 const atomic=manifest.abi_version==='khan-shared-wasm32-checked-atomic-v1';
 sharedEnsure(atomic||manifest.abi_version==='khan-shared-wasm32-checked-local-v1','unknown shared ABI');
 sharedEnsure(manifest.feature_set===(atomic?'atomics-bulk-memory':'mvp'),'shared feature mismatch');
 for(const key of ['source_contract_sha256','physical_layout_sha256','runtime_fingerprint_sha256'])sharedEnsure(typeof manifest[key]==='string'&&DIGEST.test(manifest[key]),`invalid shared ${key}`);
 const t=manifest.target_contract;
 exactSharedKeys(t,['triple','data_layout','little_endian','pointer_bits','count_bits','count_limit','handle_size','handle_alignment','family_mode','artifact_version','runtime_version','allocator_version','failure_version']);
 sharedEnsure(t.triple==='wasm32-unknown-unknown'&&t.data_layout==='e-m:e-p:32:32-p10:8:8-p20:8:8-i64:64-i128:128-n32:64-S128-ni:1:10:20','invalid shared target layout');
 sharedEnsure(t.little_endian===true&&t.pointer_bits===32&&t.count_bits===32&&t.count_limit===2147483647&&t.handle_size===24&&t.handle_alignment===8&&t.family_mode===(atomic?'atomic':'local')&&t.artifact_version===2&&t.runtime_version===1&&t.allocator_version===1&&t.failure_version===1,'incompatible shared target contract');
 exactSharedKeys(manifest.memory,['initial_pages','maximum_pages','shared','stack_bytes']);
 const pages=atomic?1024:512;
 sharedEnsure(manifest.memory.initial_pages===pages&&manifest.memory.maximum_pages===pages&&manifest.memory.shared===atomic&&manifest.memory.stack_bytes===8388608,'invalid shared memory contract');
 const limits=manifest.runtime_limits;
 exactSharedKeys(limits,['max_steps','max_call_depth','max_resource_bytes','max_resource_handles','max_output_bytes']);
 for(const [name,max] of Object.entries({max_steps:10000000,max_call_depth:16,max_resource_bytes:16777216,max_resource_handles:4096,max_output_bytes:1048576}))integer(limits[name],max,name);
 sharedEnsure(Array.isArray(manifest.sources)&&manifest.sources.length>0&&manifest.sources.length<=4096,'invalid shared source table');
 for(let i=0;i<manifest.sources.length;i++){const s=manifest.sources[i];exactSharedKeys(s,['id','name','sha256']);sharedEnsure(s.id===i&&typeof s.name==='string'&&s.name.length>0&&s.name.length<=4096&&!s.name.includes('\0')&&typeof s.sha256==='string'&&DIGEST.test(s.sha256),'invalid shared original source');}
 sharedEnsure(manifest.functions&&typeof manifest.functions==='object'&&!Array.isArray(manifest.functions),'invalid shared function table');
 const names=Object.keys(manifest.functions),exports=new Set();
 sharedEnsure(names.length>0&&names.length<=4096,'invalid shared function count');
 for(const name of names){
  sharedEnsure(name.length<=256&&/^[A-Za-z_][A-Za-z0-9_.]*$/.test(name),'invalid shared function name');
  const f=manifest.functions[name];exactSharedKeys(f,['export','inputs','outputs','callable']);
  sharedEnsure(typeof f.export==='string'&&/^khan_wasm_entry_(?:[a-f0-9]{2})+$/.test(f.export)&&f.export.length<=1024&&!exports.has(f.export),'invalid/duplicate shared export');exports.add(f.export);
  sharedEnsure(f.callable===true&&Array.isArray(f.inputs)&&f.inputs.length<=4096&&f.inputs.every(t=>TYPES.has(t))&&Array.isArray(f.outputs)&&f.outputs.length<=1&&f.outputs.every(t=>TYPES.has(t)),'invalid shared scalar signature');
 }
 if(!embedded){exactSharedKeys(manifest.module,['path','sha256']);sharedEnsure(typeof manifest.module.path==='string'&&manifest.module.path.length<=255&&/^[A-Za-z0-9_][A-Za-z0-9_.-]*\.wasm$/.test(manifest.module.path)&&typeof manifest.module.sha256==='string'&&DIGEST.test(manifest.module.sha256),'invalid shared module identity');}
 return atomic;
}
export function compareSharedEmbedded(record,manifest){
 validateSharedManifest(record,{embedded:true});
 function equal(a,b){if(a===b)return true;if(!a||!b||typeof a!=='object'||typeof b!=='object'||Array.isArray(a)!==Array.isArray(b))return false;const keys=Object.keys(a);return keys.length===Object.keys(b).length&&keys.every(k=>Object.hasOwn(b,k)&&equal(a[k],b[k]));}
 for(const key of TOP)sharedEnsure(equal(record[key],manifest[key]),`embedded shared contract mismatch: ${key}`);
}
export async function sharedDigest(bytes){const result=await globalThis.crypto.subtle.digest('SHA-256',bytes);return Array.from(new Uint8Array(result),b=>b.toString(16).padStart(2,'0')).join('');}
