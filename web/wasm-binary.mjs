import {SHARED_LIFECYCLE,sharedEnsure,compareSharedEmbedded,parseSharedJson} from './wasm-shared-contract.mjs';
import {RETURNED_IMPORT_SIGNATURES} from './returned-buffer-runtime.mjs';
import {verifyReturnedRecord} from './returned-contract.mjs';
import {LEXICAL_IMPORT_SIGNATURES} from './lexical-buffer-runtime.mjs';
import {verifyLexicalRecord} from './lexical-contract.mjs';
import {OCTET_IMPORT_SIGNATURES} from './octet-buffer-runtime.mjs';
import {parseOctetJson} from './octet-json.mjs';
import {BUFFER_IMPORT_SIGNATURES,OWNING_RECORD_IMPORT_SIGNATURES} from './buffer-runtime.mjs';
import {PARTIAL_IMPORT_SIGNATURES} from './partial-buffer-runtime.mjs';
/** Declaration/ABI verifier for scalar, private-resource and internal-record profiles.
 * WebAssembly.compile remains the complete instruction/type validator.
 */
const TYPE_CODE=Object.freeze({i32:0x7f,i64:0x7e,bool:0x7f,f32:0x7d,f64:0x7c,'Buffer<i64>':0x7e});
export const IMPORT_TYPES=Object.freeze({khan_fail:[0x7f],khan_print_i64:[0x7e,0x7f],khan_print_i32:[0x7f,0x7f],khan_print_bool:[0x7f,0x7f],khan_print_f32:[0x7d,0x7f],khan_print_f64:[0x7c,0x7f]});
const RETURNED_IMPORT_LIMIT=Object.keys(IMPORT_TYPES).length+Object.keys(RETURNED_IMPORT_SIGNATURES).length;
function ensure(c,m){if(!c)throw new Error(m);}
class Reader{
 constructor(bytes,start=0,end=bytes.length){this.bytes=bytes;this.at=start;this.end=end;}
 byte(){ensure(this.at<this.end,'truncated Wasm declarations');return this.bytes[this.at++];}
 u32(){let result=0;for(let i=0;i<5;i++){const b=this.byte();if(i===4)ensure((b&0x7f)<=15,'Wasm integer overflow');result+=(b&0x7f)*2**(7*i);if(!(b&128))return result;}throw new Error('oversized Wasm integer');}
 count(max=8192){const n=this.u32();ensure(n<=max,'Wasm declaration count budget exhausted');return n;}
 name(){const n=this.u32();ensure(n<=65536&&n<=this.end-this.at,'Wasm name budget exhausted');const b=this.bytes.subarray(this.at,this.at+n);this.at+=n;return new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(b);}
 types(){const n=this.count();const values=[];for(let i=0;i<n;i++){const t=this.byte();ensure([0x7f,0x7e,0x7d,0x7c].includes(t),'non-scalar Wasm type');values.push(t);}return values;}
 limits(cap,kind){const flags=this.u32();ensure(flags===1,`${kind} needs an explicit MVP maximum`);const minimum=this.u32(),maximum=this.u32();ensure(minimum<=maximum&&maximum<=cap,`${kind} declaration exceeds budget`);return {minimum,maximum};}
}
const equal=(a,b)=>a.length===b.length&&a.every((v,i)=>v===b[i]);
function recordKeys(value,allowed){
 ensure(value&&typeof value==='object'&&!Array.isArray(value),'invalid embedded ABI record object');
 const fields=Object.keys(value);
 ensure(fields.length===allowed.length&&fields.every(k=>allowed.includes(k))&&allowed.every(k=>Object.hasOwn(value,k)),'invalid embedded ABI record fields');
}
function verifyRecord(record,manifest,functions){
 if(manifest.schema_version===7){verifyReturnedRecord(record,manifest);return;}
 if(manifest.schema_version===6){verifyLexicalRecord(record,manifest);return;}
 const octets=record?.schema_version===5;
 const partial=record?.schema_version===4||octets;
 const owning=record?.schema_version===3||partial;
 const records=record?.schema_version===2||owning;
 const resource=owning||(records?record.resource_mode==='buffer-i64-v0':record?.abi_version==='resource-wasm-0');
 recordKeys(record,['schema_version','kind','abi_version','feature_set','max_memory_bytes','functions',...(resource?['max_resource_bytes','max_resource_handles']:[]),...(records?['language_profile','resource_mode','types']:[]),...(partial?['ownership_contract']:[]),...(octets?['max_octet_work','max_output_bytes']:[])]);
 ensure(record.kind==='khan-wasm-abi'&&(octets?record.language_profile==='text-bytes-experiment-0'&&record.abi_version==='text-bytes-wasm-0'&&record.resource_mode==='buffer-i64-octets-partial-records-v2':records?record.language_profile==='data-types-experiment-0'&&(owning?(partial?record.abi_version==='partial-records-wasm-0'&&record.resource_mode==='buffer-i64-partial-records-v1':record.abi_version==='owning-records-wasm-0'&&record.resource_mode==='buffer-i64-owned-records-v1'):record.abi_version==='copy-records-wasm-0'&&['none','buffer-i64-v0'].includes(record.resource_mode)):record.schema_version===1&&['scalar-wasm-0','resource-wasm-0'].includes(record.abi_version)),'unknown embedded ABI record schema/profile');
 ensure(record.schema_version===manifest.schema_version,'embedded ABI record schema mismatch');
 if(partial){recordKeys(record.ownership_contract,['version','layout_sha256','max_roots','max_metadata_bytes','max_transaction_bytes']);for(const k of Object.keys(record.ownership_contract))ensure(record.ownership_contract[k]===manifest.ownership_contract[k],'embedded ownership contract mismatch');}
 if(records){
  ensure(record.language_profile===manifest.language_profile&&record.resource_mode===manifest.resource_mode,'embedded ABI record language/resource profile mismatch');
  ensure(Array.isArray(record.types)&&record.types.length<=4096&&record.types.length===manifest.types.length,'embedded ABI record descriptor budget/table mismatch');
  // The sidecar graph is canonical and validated; compare each flat declaration
  // without recursively visiting attacker-controlled embedded JSON.
  let edges=0;
  for(let i=0;i<record.types.length;i++){
   const embedded=record.types[i],declared=manifest.types[i];
   recordKeys(embedded,declared.kind==='primitive'?['id','kind','name']:declared.kind==='owned-text'||declared.kind==='owned-bytes'?['id','kind']:['id','kind','identity','fields']);
   ensure(embedded.id===declared.id&&embedded.kind===declared.kind,'embedded ABI record type identity mismatch');
   if(declared.kind==='primitive')ensure(embedded.name===declared.name,'embedded ABI record primitive mismatch');
   else if(declared.kind==='record'){
    recordKeys(embedded.identity,['source_sha256','declaration','arguments']);
    ensure(embedded.identity.source_sha256===declared.identity.source_sha256&&embedded.identity.declaration===declared.identity.declaration&&Array.isArray(embedded.identity.arguments)&&embedded.identity.arguments.length<=4096&&equal(embedded.identity.arguments,declared.identity.arguments),'embedded ABI record nominal identity mismatch');
    ensure(Array.isArray(embedded.fields)&&embedded.fields.length===declared.fields.length&&embedded.fields.length<=65536,'embedded ABI record field budget/table mismatch');
    edges+=embedded.fields.length+embedded.identity.arguments.length;ensure(edges<=65536,'embedded ABI record edge budget exhausted');
    for(let field=0;field<embedded.fields.length;field++){recordKeys(embedded.fields[field],['name','type']);ensure(embedded.fields[field].name===declared.fields[field].name&&embedded.fields[field].type===declared.fields[field].type,'embedded ABI record field mismatch');}
   }
  }
 }
 ensure(record.abi_version===manifest.abi_version&&record.feature_set===manifest.feature_set,'embedded ABI record profile/feature mismatch');
 for(const [field,maximum] of [['max_memory_bytes',16777216],...(resource?[['max_resource_bytes',16777216],['max_resource_handles',4096]]:[]),...(octets?[['max_octet_work',8388608],['max_output_bytes',1048576]]:[])]){
  ensure(Number.isSafeInteger(record[field])&&record[field]>0&&record[field]<=maximum,'invalid embedded ABI record resource/memory ceiling');
  ensure(manifest[field]<=record[field],'manifest ceiling expands embedded ABI record grant');
 }
 ensure(record.functions&&typeof record.functions==='object'&&!Array.isArray(record.functions),'invalid embedded ABI record functions');
 const names=Object.keys(record.functions);
 ensure(names.length===functions.size&&names.every(name=>functions.has(name)),'embedded ABI record function table mismatch');
 for(const [name,declared] of functions){
  const embedded=record.functions[name];recordKeys(embedded,['export','inputs','outputs','callable']);
  ensure(embedded.export===declared.export&&embedded.callable===declared.callable&&Array.isArray(embedded.inputs)&&Array.isArray(embedded.outputs)&&equal(embedded.inputs,declared.inputs)&&equal(embedded.outputs,declared.outputs),`embedded ABI record signature/callability mismatch for ${name}`);
 }
}
/** Host-import signature table of the profile a manifest selects (type bytes); the loader and the pinned release profiles both read it. */
export function importSignaturesFor(manifest){
 const lexical=manifest.schema_version===6,returned=manifest.schema_version===7;
 const octets=manifest.schema_version===5||lexical||returned;
 const partial=manifest.schema_version===4||octets;
 const owning=manifest.schema_version===3||partial;
 return returned?RETURNED_IMPORT_SIGNATURES:lexical?LEXICAL_IMPORT_SIGNATURES:octets?OCTET_IMPORT_SIGNATURES:partial?PARTIAL_IMPORT_SIGNATURES:owning?OWNING_RECORD_IMPORT_SIGNATURES:BUFFER_IMPORT_SIGNATURES;
}
/* ---- Consolidated release-artifact scan (P009-T01/T02, ADR-K019/K020) ----
 * The pin block below is generated from real compiler artifacts by web/abi/derive-profile-pins.mjs and read verbatim by
 * src/wasm_features.rs (web/abi/wasm-profile-pins.json is its source). Edit neither by hand.
 */
// BEGIN GENERATED PROFILE PINS
export const PROFILE_PINS={"schema_version":1,"kind":"khan-wasm-profile-pins","note":"Derived by web/abi/derive-profile-pins.mjs from artifacts of the production `khan build --target wasm32-web` (profile-catalog.json), from the schema-8 shared artifacts of tools/test_shared_wasm_runtime.py and from real web-dists. Per profile: the exact host-import set with signatures, the memory ceiling and, per feature set, the fixed exports besides the manifest functions. Scalar and resource artifacts still export wasm-ld linker symbols (__data_end, __dso_handle, ...); they are pinned as emitted, not endorsed.","page_bytes":65536,"toolchain":{"llvm_tag":"llvmorg-23.1.7","llvm_commit":"6532c21545b74e8dbc62183785d397da73e2442e","llvm_source_archive_sha256":"dad1251bcc0b96000c6dc68097b571b7de9794cb77c30c0adbd35d297de6923c","pin_file":"khan/bootstrap/pins.json","lock":"pin file committed in this repository; its digests are the lock","exception_lowering":"none: no exception-handling proposal construct is admitted (feature scan F001) and failures cross the ABI through env.khan_fail","memory_ceiling":"per profile below; every artifact declares maximum == manifest.max_memory_bytes / 65536"},"error_table_sha256":"16f552d9c07ea693b0d301180ea25fd9270d69b5f7a2cbc80a542da71d8bdbbc","lifecycle":{"states":["ready","executing","poisoned","disposed"],"initial":"ready","entry":"non-reentrant","poison_on":["wasm-trap","khan-defined-failure","output-failure"],"dispose":"idempotent; rejected while executing","error_table":"web/bindings/error-table.json"},"release_scan":{"debug_section_names":["build_id","dylink.0","external_debug_info","linking","sourceMappingURL"],"debug_section_prefixes":[".debug_","reloc."],"host_path_prefixes":["/home/","/Users/","/tmp/","/var/","/root/","/workspace","/mnt/","/opt/","/usr/","/rustc/","/nix/","C:\\","C:/","\\\\?\\","file://"],"custom_sections":{"all":["khan.abi","name"],"simd128":["target_features"],"threads":["target_features"]}},"profiles":{"copy-records-wasm-0":{"kind":"package","manifest":{"schema_version":2,"abi_version":"copy-records-wasm-0"},"memory_ceiling_bytes":16777216,"imports":{"khan_buffer_drop":{"params":["i64","i32"],"results":[]},"khan_buffer_get":{"params":["i64","i64"],"results":["i64"]},"khan_buffer_len":{"params":["i64"],"results":["i64"]},"khan_buffer_move":{"params":["i64"],"results":["i64"]},"khan_buffer_new":{"params":["i64"],"results":["i64"]},"khan_buffer_set":{"params":["i64","i64","i64"],"results":[]},"khan_fail":{"params":["i32"],"results":[]},"khan_print_bool":{"params":["i32","i32"],"results":[]},"khan_print_f32":{"params":["f32","i32"],"results":[]},"khan_print_f64":{"params":["f64","i32"],"results":[]},"khan_print_i32":{"params":["i32","i32"],"results":[]},"khan_print_i64":{"params":["i64","i32"],"results":[]}},"feature_sets":{"mvp":{"memory":"declared","observed_manifest":{"language_profile":"data-types-experiment-0","resource_mode":"none"},"minimum_pages":32,"maximum_pages":256,"exports":[{"name":"__heap_base","kind":"global"},{"name":"memory","kind":"memory"}],"required_exports":[{"name":"memory","kind":"memory"}]}}},"khan-shared-wasm32-checked-atomic-v1":{"kind":"shared","manifest":{"schema_version":8,"abi_version":"khan-shared-wasm32-checked-atomic-v1","package_kind":"khan-wasm-shared-package","language_profile":"shared-ownership-experiment-0","resource_mode":"compiled-rust-shared"},"memory_ceiling_bytes":67108864,"memory_contract":{"initial_pages":1024,"maximum_pages":1024,"shared":true,"stack_bytes":8388608},"runtime_limit_maxima":{"max_steps":10000000,"max_call_depth":16,"max_resource_bytes":16777216,"max_resource_handles":4096,"max_output_bytes":1048576},"start_section":"tls-initializer","custom_sections":["khan.abi","name","producers","target_features"],"imports":{"khan_wasm_output_v1":{"params":["i32","i32"],"results":["i32"]}},"entry_signature":{"params":["i32","i32","i32"],"results":["i32"]},"lifecycle_exports":{"khan_wasm_context_new_v1":{"params":["i64","i32","i32","i32","i32","i32","i32"],"results":["i32"]},"khan_wasm_context_inputs_v1":{"params":["i32"],"results":["i32"]},"khan_wasm_context_outputs_v1":{"params":["i32"],"results":["i32"]},"khan_wasm_context_report_v1":{"params":["i32"],"results":["i32"]},"khan_wasm_context_finish_v1":{"params":["i32"],"results":["i32"]},"khan_wasm_context_drop_v1":{"params":["i32"],"results":["i32"]},"khan_wasm_bootstrap_status_v1":{"params":[],"results":["i32"]},"khan_wasm_bootstrap_alloc_v1":{"params":["i32","i32"],"results":["i32"]}},"feature_sets":{"atomics-bulk-memory":{"memory":"imported-shared","minimum_pages":1024,"maximum_pages":1024,"exports":[{"name":"__stack_pointer","kind":"global"},{"name":"__tls_align","kind":"global"},{"name":"__tls_size","kind":"global"},{"name":"__wasm_init_tls","kind":"function"},{"name":"khan_wasm_bootstrap_alloc_v1","kind":"function"},{"name":"khan_wasm_bootstrap_status_v1","kind":"function"},{"name":"khan_wasm_context_drop_v1","kind":"function"},{"name":"khan_wasm_context_finish_v1","kind":"function"},{"name":"khan_wasm_context_inputs_v1","kind":"function"},{"name":"khan_wasm_context_new_v1","kind":"function"},{"name":"khan_wasm_context_outputs_v1","kind":"function"},{"name":"khan_wasm_context_report_v1","kind":"function"},{"name":"memory","kind":"memory"}],"required_exports":[{"name":"memory","kind":"memory"}]}}},"khan-shared-wasm32-checked-local-v1":{"kind":"shared","manifest":{"schema_version":8,"abi_version":"khan-shared-wasm32-checked-local-v1","package_kind":"khan-wasm-shared-package","language_profile":"shared-ownership-experiment-0","resource_mode":"compiled-rust-shared"},"memory_ceiling_bytes":33554432,"memory_contract":{"initial_pages":512,"maximum_pages":512,"shared":false,"stack_bytes":8388608},"runtime_limit_maxima":{"max_steps":10000000,"max_call_depth":16,"max_resource_bytes":16777216,"max_resource_handles":4096,"max_output_bytes":1048576},"start_section":"forbidden","custom_sections":["khan.abi","name","producers"],"imports":{"khan_wasm_output_v1":{"params":["i32","i32"],"results":["i32"]}},"entry_signature":{"params":["i32","i32","i32"],"results":["i32"]},"lifecycle_exports":{"khan_wasm_context_new_v1":{"params":["i64","i32","i32","i32","i32","i32","i32"],"results":["i32"]},"khan_wasm_context_inputs_v1":{"params":["i32"],"results":["i32"]},"khan_wasm_context_outputs_v1":{"params":["i32"],"results":["i32"]},"khan_wasm_context_report_v1":{"params":["i32"],"results":["i32"]},"khan_wasm_context_finish_v1":{"params":["i32"],"results":["i32"]},"khan_wasm_context_drop_v1":{"params":["i32"],"results":["i32"]},"khan_wasm_bootstrap_status_v1":{"params":[],"results":["i32"]},"khan_wasm_bootstrap_alloc_v1":{"params":["i32","i32"],"results":["i32"]}},"feature_sets":{"mvp":{"memory":"declared","minimum_pages":512,"maximum_pages":512,"exports":[{"name":"khan_wasm_bootstrap_alloc_v1","kind":"function"},{"name":"khan_wasm_bootstrap_status_v1","kind":"function"},{"name":"khan_wasm_context_drop_v1","kind":"function"},{"name":"khan_wasm_context_finish_v1","kind":"function"},{"name":"khan_wasm_context_inputs_v1","kind":"function"},{"name":"khan_wasm_context_new_v1","kind":"function"},{"name":"khan_wasm_context_outputs_v1","kind":"function"},{"name":"khan_wasm_context_report_v1","kind":"function"},{"name":"memory","kind":"memory"}],"required_exports":[{"name":"memory","kind":"memory"}]}}},"lexical-octets-wasm-v1":{"kind":"package","manifest":{"schema_version":6,"abi_version":"lexical-octets-wasm-v1"},"memory_ceiling_bytes":16777216,"imports":{"khan_buffer_drop":{"params":["i64","i32"],"results":[]},"khan_buffer_get":{"params":["i64","i64"],"results":["i64"]},"khan_buffer_len":{"params":["i64"],"results":["i64"]},"khan_buffer_move":{"params":["i64"],"results":["i64"]},"khan_buffer_new":{"params":["i64"],"results":["i64"]},"khan_buffer_set":{"params":["i64","i64","i64"],"results":[]},"khan_fail":{"params":["i32"],"results":[]},"khan_octets_convert_v1":{"params":["i64","i32"],"results":["i64"]},"khan_octets_drop_v1":{"params":["i64","i32","i32"],"results":[]},"khan_octets_move_v1":{"params":["i64","i32"],"results":["i64"]},"khan_octets_new_wasm_v1":{"params":["i32","i32","i32"],"results":["i64"]},"khan_octets_view_begin_v1":{"params":["i64","i32","i64","i64"],"results":["i64"]},"khan_octets_view_byte_v1":{"params":["i64","i32","i64"],"results":["i64"]},"khan_octets_view_copy_v1":{"params":["i64","i32","i64","i64"],"results":["i64"]},"khan_octets_view_end_v1":{"params":["i64"],"results":[]},"khan_octets_view_len_v1":{"params":["i64","i32"],"results":["i64"]},"khan_octets_view_print_v1":{"params":["i64"],"results":[]},"khan_octets_view_scalar_v1":{"params":["i64","i64"],"results":["i64"]},"khan_octets_view_scalars_v1":{"params":["i64"],"results":["i64"]},"khan_partial_owner_txn_v2":{"params":["i32","i64"],"results":[]},"khan_print_bool":{"params":["i32","i32"],"results":[]},"khan_print_f32":{"params":["f32","i32"],"results":[]},"khan_print_f64":{"params":["f64","i32"],"results":[]},"khan_print_i32":{"params":["i32","i32"],"results":[]},"khan_print_i64":{"params":["i64","i32"],"results":[]},"khan_views_enter_v1":{"params":[],"results":[]},"khan_views_leave_v1":{"params":[],"results":[]},"khan_views_tick_v1":{"params":[],"results":[]}},"feature_sets":{"mvp":{"memory":"declared","observed_manifest":{"language_profile":"text-views-experiment-0","resource_mode":"lexical-extents-active-tag-product-v1"},"minimum_pages":32,"maximum_pages":256,"exports":[{"name":"__heap_base","kind":"global"},{"name":"memory","kind":"memory"}],"required_exports":[{"name":"memory","kind":"memory"}]}}},"owning-records-wasm-0":{"kind":"package","manifest":{"schema_version":3,"abi_version":"owning-records-wasm-0"},"memory_ceiling_bytes":16777216,"imports":{"khan_buffer_drop":{"params":["i64","i32"],"results":[]},"khan_buffer_get":{"params":["i64","i64"],"results":["i64"]},"khan_buffer_len":{"params":["i64"],"results":["i64"]},"khan_buffer_move":{"params":["i64"],"results":["i64"]},"khan_buffer_new":{"params":["i64"],"results":["i64"]},"khan_buffer_set":{"params":["i64","i64","i64"],"results":[]},"khan_fail":{"params":["i32"],"results":[]},"khan_owning_record_rekey_v1":{"params":["i32","i64"],"results":[]},"khan_print_bool":{"params":["i32","i32"],"results":[]},"khan_print_f32":{"params":["f32","i32"],"results":[]},"khan_print_f64":{"params":["f64","i32"],"results":[]},"khan_print_i32":{"params":["i32","i32"],"results":[]},"khan_print_i64":{"params":["i64","i32"],"results":[]}},"feature_sets":{"mvp":{"memory":"declared","observed_manifest":{"language_profile":"data-types-experiment-0","resource_mode":"buffer-i64-owned-records-v1"},"minimum_pages":32,"maximum_pages":256,"exports":[{"name":"__heap_base","kind":"global"},{"name":"memory","kind":"memory"}],"required_exports":[{"name":"memory","kind":"memory"}]}}},"partial-records-wasm-0":{"kind":"package","manifest":{"schema_version":4,"abi_version":"partial-records-wasm-0"},"memory_ceiling_bytes":16777216,"imports":{"khan_buffer_drop":{"params":["i64","i32"],"results":[]},"khan_buffer_get":{"params":["i64","i64"],"results":["i64"]},"khan_buffer_len":{"params":["i64"],"results":["i64"]},"khan_buffer_move":{"params":["i64"],"results":["i64"]},"khan_buffer_new":{"params":["i64"],"results":["i64"]},"khan_buffer_set":{"params":["i64","i64","i64"],"results":[]},"khan_fail":{"params":["i32"],"results":[]},"khan_partial_owner_txn_v1":{"params":["i32","i64"],"results":[]},"khan_print_bool":{"params":["i32","i32"],"results":[]},"khan_print_f32":{"params":["f32","i32"],"results":[]},"khan_print_f64":{"params":["f64","i32"],"results":[]},"khan_print_i32":{"params":["i32","i32"],"results":[]},"khan_print_i64":{"params":["i64","i32"],"results":[]}},"feature_sets":{"mvp":{"memory":"declared","observed_manifest":{"language_profile":"data-types-experiment-0","resource_mode":"buffer-i64-partial-records-v1"},"minimum_pages":32,"maximum_pages":256,"exports":[{"name":"__heap_base","kind":"global"},{"name":"memory","kind":"memory"}],"required_exports":[{"name":"memory","kind":"memory"}]}}},"resource-wasm-0":{"kind":"package","manifest":{"schema_version":1,"abi_version":"resource-wasm-0"},"memory_ceiling_bytes":16777216,"imports":{"khan_buffer_drop":{"params":["i64","i32"],"results":[]},"khan_buffer_get":{"params":["i64","i64"],"results":["i64"]},"khan_buffer_len":{"params":["i64"],"results":["i64"]},"khan_buffer_move":{"params":["i64"],"results":["i64"]},"khan_buffer_new":{"params":["i64"],"results":["i64"]},"khan_buffer_set":{"params":["i64","i64","i64"],"results":[]},"khan_fail":{"params":["i32"],"results":[]},"khan_print_bool":{"params":["i32","i32"],"results":[]},"khan_print_f32":{"params":["f32","i32"],"results":[]},"khan_print_f64":{"params":["f64","i32"],"results":[]},"khan_print_i32":{"params":["i32","i32"],"results":[]},"khan_print_i64":{"params":["i64","i32"],"results":[]}},"feature_sets":{"mvp":{"memory":"declared","observed_manifest":{"language_profile":null,"resource_mode":null},"minimum_pages":32,"maximum_pages":256,"exports":[{"name":"__data_end","kind":"global"},{"name":"__dso_handle","kind":"global"},{"name":"__global_base","kind":"global"},{"name":"__heap_base","kind":"global"},{"name":"__heap_end","kind":"global"},{"name":"__memory_base","kind":"global"},{"name":"__rodata_end","kind":"global"},{"name":"__rodata_start","kind":"global"},{"name":"__stack_high","kind":"global"},{"name":"__stack_low","kind":"global"},{"name":"__table_base","kind":"global"},{"name":"__tls_base","kind":"global"},{"name":"__wasm_call_ctors","kind":"function"},{"name":"__wasm_first_page_end","kind":"global"},{"name":"memory","kind":"memory"}],"required_exports":[{"name":"memory","kind":"memory"}]},"simd128":{"memory":"declared","observed_manifest":{"language_profile":null,"resource_mode":null},"minimum_pages":32,"maximum_pages":256,"exports":[{"name":"__data_end","kind":"global"},{"name":"__dso_handle","kind":"global"},{"name":"__global_base","kind":"global"},{"name":"__heap_base","kind":"global"},{"name":"__heap_end","kind":"global"},{"name":"__memory_base","kind":"global"},{"name":"__rodata_end","kind":"global"},{"name":"__rodata_start","kind":"global"},{"name":"__stack_high","kind":"global"},{"name":"__stack_low","kind":"global"},{"name":"__table_base","kind":"global"},{"name":"__tls_base","kind":"global"},{"name":"__wasm_call_ctors","kind":"function"},{"name":"__wasm_first_page_end","kind":"global"},{"name":"memory","kind":"memory"}],"required_exports":[{"name":"memory","kind":"memory"}]}}},"returned-loans-wasm-v2":{"kind":"package","manifest":{"schema_version":7,"abi_version":"returned-loans-wasm-v2"},"memory_ceiling_bytes":16777216,"imports":{"khan_buffer_drop":{"params":["i64","i32"],"results":[]},"khan_buffer_get":{"params":["i64","i64"],"results":["i64"]},"khan_buffer_len":{"params":["i64"],"results":["i64"]},"khan_buffer_move":{"params":["i64"],"results":["i64"]},"khan_buffer_new":{"params":["i64"],"results":["i64"]},"khan_buffer_set":{"params":["i64","i64","i64"],"results":[]},"khan_fail":{"params":["i32"],"results":[]},"khan_octets_byte_v1":{"params":["i64","i32","i64"],"results":["i64"]},"khan_octets_convert_v1":{"params":["i64","i32"],"results":["i64"]},"khan_octets_copy_v1":{"params":["i64","i32","i64","i64"],"results":["i64"]},"khan_octets_drop_v1":{"params":["i64","i32","i32"],"results":[]},"khan_octets_len_v1":{"params":["i64","i32"],"results":["i64"]},"khan_octets_move_v1":{"params":["i64","i32"],"results":["i64"]},"khan_octets_new_wasm_v1":{"params":["i32","i32","i32"],"results":["i64"]},"khan_octets_print_v1":{"params":["i64"],"results":[]},"khan_octets_scalar_v1":{"params":["i64","i64"],"results":["i64"]},"khan_octets_scalars_v1":{"params":["i64"],"results":["i64"]},"khan_octets_view_begin_v1":{"params":["i64","i32","i64","i64"],"results":["i64"]},"khan_octets_view_end_v1":{"params":["i64"],"results":[]},"khan_partial_owner_txn_v2":{"params":["i32","i64"],"results":[]},"khan_print_bool":{"params":["i32","i32"],"results":[]},"khan_print_f32":{"params":["f32","i32"],"results":[]},"khan_print_f64":{"params":["f64","i32"],"results":[]},"khan_print_i32":{"params":["i32","i32"],"results":[]},"khan_print_i64":{"params":["i64","i32"],"results":[]},"khan_returned_adopt_v1":{"params":["i64"],"results":[]},"khan_returned_borrow_v1":{"params":["i64","i64","i32"],"results":["i64"]},"khan_returned_end_v1":{"params":["i64","i32"],"results":[]},"khan_returned_enter_v1":{"params":[],"results":[]},"khan_returned_handoff_v2":{"params":["i32","i64"],"results":[]},"khan_returned_leave_v1":{"params":[],"results":[]},"khan_returned_move_v1":{"params":["i64","i32"],"results":["i64"]},"khan_returned_record_reserve_v1":{"params":["i32"],"results":[]},"khan_returned_record_sync_v1":{"params":["i32","i64","i32","i32"],"results":[]},"khan_returned_tick_v1":{"params":[],"results":[]}},"feature_sets":{"mvp":{"memory":"declared","observed_manifest":{"language_profile":"returned-loans-experiment-0","resource_mode":"returned-loans-records-v1"},"minimum_pages":32,"maximum_pages":256,"exports":[{"name":"__heap_base","kind":"global"},{"name":"memory","kind":"memory"}],"required_exports":[{"name":"memory","kind":"memory"}]}}},"scalar-wasm-0":{"kind":"package","manifest":{"schema_version":1,"abi_version":"scalar-wasm-0"},"memory_ceiling_bytes":16777216,"imports":{"khan_fail":{"params":["i32"],"results":[]},"khan_print_bool":{"params":["i32","i32"],"results":[]},"khan_print_f32":{"params":["f32","i32"],"results":[]},"khan_print_f64":{"params":["f64","i32"],"results":[]},"khan_print_i32":{"params":["i32","i32"],"results":[]},"khan_print_i64":{"params":["i64","i32"],"results":[]}},"feature_sets":{"mvp":{"memory":"declared","observed_manifest":{"language_profile":null,"resource_mode":null},"minimum_pages":32,"maximum_pages":256,"exports":[{"name":"__data_end","kind":"global"},{"name":"__dso_handle","kind":"global"},{"name":"__global_base","kind":"global"},{"name":"__heap_base","kind":"global"},{"name":"__heap_end","kind":"global"},{"name":"__memory_base","kind":"global"},{"name":"__rodata_end","kind":"global"},{"name":"__rodata_start","kind":"global"},{"name":"__stack_high","kind":"global"},{"name":"__stack_low","kind":"global"},{"name":"__table_base","kind":"global"},{"name":"__tls_base","kind":"global"},{"name":"__wasm_call_ctors","kind":"function"},{"name":"__wasm_first_page_end","kind":"global"},{"name":"memory","kind":"memory"}],"required_exports":[{"name":"memory","kind":"memory"}]},"simd128":{"memory":"declared","observed_manifest":{"language_profile":null,"resource_mode":null},"minimum_pages":32,"maximum_pages":256,"exports":[{"name":"__data_end","kind":"global"},{"name":"__dso_handle","kind":"global"},{"name":"__global_base","kind":"global"},{"name":"__heap_base","kind":"global"},{"name":"__heap_end","kind":"global"},{"name":"__memory_base","kind":"global"},{"name":"__rodata_end","kind":"global"},{"name":"__rodata_start","kind":"global"},{"name":"__stack_high","kind":"global"},{"name":"__stack_low","kind":"global"},{"name":"__table_base","kind":"global"},{"name":"__tls_base","kind":"global"},{"name":"__wasm_call_ctors","kind":"function"},{"name":"__wasm_first_page_end","kind":"global"},{"name":"memory","kind":"memory"}],"required_exports":[{"name":"memory","kind":"memory"}]},"threads":{"memory":"imported-shared","observed_manifest":{"language_profile":null,"resource_mode":null},"minimum_pages":32,"maximum_pages":256,"exports":[{"name":"__data_end","kind":"global"},{"name":"__dso_handle","kind":"global"},{"name":"__global_base","kind":"global"},{"name":"__heap_base","kind":"global"},{"name":"__heap_end","kind":"global"},{"name":"__memory_base","kind":"global"},{"name":"__rodata_end","kind":"global"},{"name":"__rodata_start","kind":"global"},{"name":"__stack_high","kind":"global"},{"name":"__stack_low","kind":"global"},{"name":"__table_base","kind":"global"},{"name":"__tls_align","kind":"global"},{"name":"__tls_size","kind":"global"},{"name":"__wasm_call_ctors","kind":"function"},{"name":"__wasm_first_page_end","kind":"global"},{"name":"__wasm_init_tls","kind":"function"}],"required_exports":[]}}},"text-bytes-wasm-0":{"kind":"package","manifest":{"schema_version":5,"abi_version":"text-bytes-wasm-0"},"memory_ceiling_bytes":16777216,"imports":{"khan_buffer_drop":{"params":["i64","i32"],"results":[]},"khan_buffer_get":{"params":["i64","i64"],"results":["i64"]},"khan_buffer_len":{"params":["i64"],"results":["i64"]},"khan_buffer_move":{"params":["i64"],"results":["i64"]},"khan_buffer_new":{"params":["i64"],"results":["i64"]},"khan_buffer_set":{"params":["i64","i64","i64"],"results":[]},"khan_fail":{"params":["i32"],"results":[]},"khan_octets_byte_v1":{"params":["i64","i32","i64"],"results":["i64"]},"khan_octets_convert_v1":{"params":["i64","i32"],"results":["i64"]},"khan_octets_copy_v1":{"params":["i64","i32","i64","i64"],"results":["i64"]},"khan_octets_drop_v1":{"params":["i64","i32","i32"],"results":[]},"khan_octets_len_v1":{"params":["i64","i32"],"results":["i64"]},"khan_octets_move_v1":{"params":["i64","i32"],"results":["i64"]},"khan_octets_new_wasm_v1":{"params":["i32","i32","i32"],"results":["i64"]},"khan_octets_print_v1":{"params":["i64"],"results":[]},"khan_octets_scalar_v1":{"params":["i64","i64"],"results":["i64"]},"khan_octets_scalars_v1":{"params":["i64"],"results":["i64"]},"khan_partial_owner_txn_v2":{"params":["i32","i64"],"results":[]},"khan_print_bool":{"params":["i32","i32"],"results":[]},"khan_print_f32":{"params":["f32","i32"],"results":[]},"khan_print_f64":{"params":["f64","i32"],"results":[]},"khan_print_i32":{"params":["i32","i32"],"results":[]},"khan_print_i64":{"params":["i64","i32"],"results":[]}},"feature_sets":{"mvp":{"memory":"declared","observed_manifest":{"language_profile":"text-bytes-experiment-0","resource_mode":"buffer-i64-octets-partial-records-v2"},"minimum_pages":32,"maximum_pages":256,"exports":[{"name":"__heap_base","kind":"global"},{"name":"memory","kind":"memory"}],"required_exports":[{"name":"memory","kind":"memory"}]}}}},"web_dist":{"manifest":{"schema_version":1,"kind":"khan-web-manifest","profile":"release","world":"khan-env-abi-v1","top_level_keys":["authorities","build","custom_sections","experimental","fallbacks","features","files","gpu","kind","package","profile","resources","scheduler","schema_version"],"build_keys":["build_id","compiler","toolchain"],"package_keys":["abi_schema_version","abi_version","entry_points","loader","modules","name","workers","world"],"features_keys":["baseline","entries"],"fallbacks_keys":["entries","implementations","preference","terminal"],"scheduler_keys":["default","fallbacks","isolation","modes","shared_memory_scheduler"],"resources_keys":["host_limits","memory","resource_ceilings"],"file_roles":{"data":"application/json","loader":"text/javascript","module":"text/javascript","reflection":"application/json","wasm":"application/wasm","wgsl":"text/wgsl","worker":"text/javascript"}},"authorities":{"keys":["approved_imports","granted","target"],"targets":["cpu-only","webgpu"],"granted_vocabulary":["output.print","resource.host-buffers"],"observed_granted":["output.print"],"approved_imports":"empty: only a host package (khan-web-host-v1) approves imports"},"gpu":{"keys":["shaders"],"shader_keys":["bindings","entry","fallback_entry","reflection","wgsl","workgroup_size"],"asset_roles":{"wgsl":"text/wgsl","reflection":"application/json"},"max_asset_bytes":1048576,"requires_target":"webgpu","cpu_only_value":null},"custom_sections":{"allowlist":["khan.abi","name","target_features"]},"host_registry":{"profile":"khan-web-host-v1","module":"khan_host","authorities":["console.write","dom.text","storage.session","fetch.get","clock.coarse","random.fill","webgpu.compute","webgpu.adapter-kind","webgpu.coarse-adapter-info"],"forbidden":["gpu_adapter_device","gpu_adapter_description","gpu_adapter_info","gpu_adapter_info_raw","selftest_raw","selftest_output","numeric_selftest_output","clock_raw","clock_ns","performance_now","timestamp_query","gpu_timestamp_query","fetch_any","eval","dom_query_selector","dom_inner_html","storage_local","cookie_get"],"imports":{"console_write":{"authority":"console.write","params":["i32","i32"],"results":["i32"]},"dom_set_text":{"authority":"dom.text","params":["i32","i32","i32"],"results":["i32"]},"storage_get":{"authority":"storage.session","params":["i32","i32","i32","i32"],"results":["i32"]},"storage_set":{"authority":"storage.session","params":["i32","i32","i32","i32"],"results":["i32"]},"fetch_start":{"authority":"fetch.get","params":["i32","i32"],"results":["i32"]},"async_status":{"authority":"fetch.get","params":["i32"],"results":["i32"]},"async_result":{"authority":"fetch.get","params":["i32","i32","i32"],"results":["i32"]},"async_cancel":{"authority":"fetch.get","params":["i32"],"results":["i32"]},"async_release":{"authority":"fetch.get","params":["i32"],"results":["i32"]},"clock_coarse_ms":{"authority":"clock.coarse","params":[],"results":["i64"]},"random_fill":{"authority":"random.fill","params":["i32","i32"],"results":["i32"]},"gpu_compute_granted":{"authority":"webgpu.compute","params":[],"results":["i32"]},"gpu_adapter_kind":{"authority":"webgpu.adapter-kind","params":[],"results":["i32"]},"gpu_coarse_vendor":{"authority":"webgpu.coarse-adapter-info","params":["i32","i32"],"results":["i32"]},"gpu_coarse_architecture":{"authority":"webgpu.coarse-adapter-info","params":["i32","i32"],"results":["i32"]}}}}};
// END GENERATED PROFILE PINS
const VALUE_NAME={0x7f:'i32',0x7e:'i64',0x7d:'f32',0x7c:'f64'};
const KIND_NAME=['function','table','memory','global','tag'];
function scanFail(code,message){return Object.assign(new Error(`${code}: ${message}`),{code});}
function memoryLimits(section){
 const flags=section.u32();ensure(flags<=7,'unsupported Wasm limits flags');
 if(flags&4){section.at=section.end;return {flags,memory64:true};}
 const minimum=section.u32();const maximum=flags&1?section.u32():undefined;
 return {flags,minimum,maximum,shared:(flags&2)!==0,memory64:false};
}
/** Declarations of a module (types, imports, memories, exports, custom sections) without executing or instantiating it. */
export function describeModule(bytes){
 ensure(bytes.length>=8&&[0,97,115,109,1,0,0,0].every((b,i)=>bytes[i]===b),'invalid MVP Wasm header');
 const r=new Reader(bytes,8);const out={types:[],imports:[],memories:[],exports:[],customSections:[],hasStart:false};
 while(r.at<r.end){
  const id=r.byte();const size=r.u32();const end=r.at+size;ensure(end<=r.end,'truncated Wasm section');const section=new Reader(bytes,r.at,end);r.at=end;
  if(id===0){const name=section.name();out.customSections.push({name,start:section.at,end});}
  else if(id===1){const n=section.count();for(let i=0;i<n;i++){ensure(section.byte()===0x60,'non-function Wasm type');out.types.push({params:section.types().map(t=>VALUE_NAME[t]),results:section.types().map(t=>VALUE_NAME[t])});}}
  else if(id===2){const n=section.count();for(let i=0;i<n;i++){
   const module=section.name(),name=section.name(),kind=section.byte();const item={module,name,kind:KIND_NAME[kind]??`kind-${kind}`};
   if(kind===0)item.type=section.u32();
   else if(kind===2)Object.assign(item,{limits:memoryLimits(section)});
   else if(kind===1){section.byte();memoryLimits(section);}
   else if(kind===3){section.byte();section.byte();}
   else if(kind===4){section.byte();section.u32();}
   else{out.imports.push(item);section.at=section.end;break;}
   out.imports.push(item);
  }}
  else if(id===5){const n=section.count(8);for(let i=0;i<n;i++)out.memories.push(memoryLimits(section));}
  else if(id===7){const n=section.count();for(let i=0;i<n;i++){const name=section.name(),kind=section.byte(),index=section.u32();out.exports.push({name,kind:KIND_NAME[kind]??`kind-${kind}`,index});}}
  else if(id===8)out.hasStart=true;
 }
 return out;
}
function latin1(bytes){return new TextDecoder('latin1').decode(bytes);}
/**
 * Scan one release artifact against the pinned contract of its profile. Throws `Fxxx: ...` errors carrying `.code`:
 * F020 export list/profile, F021 private debug or linking section, F022 host path, F023 memory, F024 import, F025 custom-section allowlist, F026 start section.
 * `release:true` (the build-time gate) additionally requires the pinned memory and fixed exports to be present; the loader
 * runs the same scan without it so hand-assembled scalar modules stay loadable. `hostPaths` are exact build-host strings that must not occur anywhere in the bytes.
 */
export function scanReleaseArtifact(bytes,manifest,{hostPaths=[],release=false}={}){
 requireScanPins();
 const pins=PROFILE_PINS,rules=pins.release_scan;
 const profile=pins.profiles[manifest?.abi_version];
 if(!profile||profile.manifest.schema_version!==manifest.schema_version)throw scanFail('F020',`no pinned release profile for schema ${manifest?.schema_version} ABI ${manifest?.abi_version}`);
 const pin=profile.feature_sets[manifest.feature_set];
 if(!pin)throw scanFail('F020',`profile ${manifest.abi_version} has no pinned ${manifest.feature_set} feature set`);
 let module;try{module=describeModule(bytes);}catch(cause){throw scanFail('F020',`module declarations unreadable: ${cause.message}`);}
 const decoded=latin1(bytes);
 const sharedProfile=profile.kind==='shared';
 const allowedCustom=new Set(sharedProfile?profile.custom_sections:[...rules.custom_sections.all,...(rules.custom_sections[manifest.feature_set]??[])]);
 for(const {name,start,end} of module.customSections){
  if(rules.debug_section_names.includes(name)||rules.debug_section_prefixes.some(p=>name.startsWith(p)))throw scanFail('F021',`private debug/linking section ${name} in a release artifact`);
  // The original source names of a shared package are bound by its contract (as passed to the compiler); they are not scanned as build-host paths.
  let payload=decoded.slice(start,end);
  if(sharedProfile&&name==='khan.abi')for(const source of manifest.sources??[])payload=payload.split(latin1(new TextEncoder().encode(source.name))).join('');
  const found=rules.host_path_prefixes.find(p=>payload.includes(p));
  if(found!==undefined)throw scanFail('F022',`absolute host path ${JSON.stringify(found)} in custom section ${name}`);
  if(!allowedCustom.has(name))throw scanFail('F025',`custom section ${name} outside the allowlist`);
 }
 for(const item of [...module.imports.flatMap(i=>[i.module,i.name]),...module.exports.map(e=>e.name)]){
  const found=rules.host_path_prefixes.find(p=>item.includes(p));
  if(found!==undefined)throw scanFail('F022',`absolute host path ${JSON.stringify(found)} in an import/export name`);
 }
 for(const path of hostPaths){
  ensure(typeof path==='string'&&path.length>0,'host path must be a non-empty string');
  if(decoded.includes(latin1(new TextEncoder().encode(path))))throw scanFail('F022',`build-host path ${JSON.stringify(path)} occurs in the artifact`);
 }
 if(module.hasStart&&profile.start_section!=='tls-initializer')throw scanFail('F026','release artifacts may not contain a start section');
 if(sharedProfile&&JSON.stringify(manifest.memory)!==JSON.stringify(profile.memory_contract))throw scanFail('F023','shared manifest memory contract differs from its pin');
 const ceiling=sharedProfile?manifest.memory.maximum_pages*pins.page_bytes:manifest.max_memory_bytes;
 if(!Number.isSafeInteger(ceiling)||ceiling<=0||ceiling%pins.page_bytes!==0||ceiling>profile.memory_ceiling_bytes)throw scanFail('F023',`manifest memory ceiling ${ceiling} is not a page multiple within the profile ceiling ${profile.memory_ceiling_bytes}`);
 const threads=pin.memory==='imported-shared';
 const memories=[...module.imports.filter(i=>i.kind==='memory').map(i=>({...i.limits,imported:true})),...module.memories.map(m=>({...m,imported:false}))];
 if(memories.length>1)throw scanFail('F023','more than one linear memory');
 if(release&&memories.length!==1)throw scanFail('F023','a release artifact declares exactly one linear memory');
 for(const m of memories){
  if(m.memory64)throw scanFail('F023','memory64 is not part of any pinned profile');
  if(m.imported!==threads||m.shared!==threads)throw scanFail('F023',`${manifest.feature_set} artifacts ${threads?'import a shared':'declare a private'} memory`);
  if(m.maximum===undefined||m.maximum*pins.page_bytes!==ceiling)throw scanFail('F023',`declared memory maximum ${m.maximum===undefined?'absent':m.maximum*pins.page_bytes} differs from the pinned ceiling ${ceiling}`);
  if(m.minimum>m.maximum)throw scanFail('F023','memory minimum exceeds maximum');
  if(sharedProfile&&m.minimum!==manifest.memory.initial_pages)throw scanFail('F023','memory minimum differs from the shared manifest');
 }
 for(const item of module.imports){
  if(item.kind==='memory'){if(item.module==='env'&&item.name==='memory'&&threads)continue;throw scanFail('F024',`unauthorized memory import ${item.module}.${item.name}`);}
  if(item.module!=='env'||item.kind!=='function')throw scanFail('F024',`unauthorized ${item.kind} import ${item.module}.${item.name}`);
  const expected=profile.imports[item.name];
  if(!expected)throw scanFail('F024',`import env.${item.name} is outside the pinned ${manifest.abi_version} import set`);
  const actual=module.types[item.type];
  if(!actual||actual.params.join()!==expected.params.join()||actual.results.join()!==expected.results.join())throw scanFail('F024',`import env.${item.name} has a signature that differs from its pin`);
 }
 const declared=new Map();
 for(const [name,f] of Object.entries(manifest.functions??{}))declared.set(f.export,name);
 const seen=new Set();
 for(const e of module.exports){
  if(seen.has(e.name))throw scanFail('F020',`duplicate export ${e.name}`);seen.add(e.name);
  if(declared.has(e.name)){if(e.kind!=='function')throw scanFail('F020',`declared export ${e.name} is a ${e.kind}`);continue;}
  if(!pin.exports.some(x=>x.name===e.name&&x.kind===e.kind))throw scanFail('F020',`export ${e.kind} ${e.name} is outside the pinned ${manifest.abi_version}/${manifest.feature_set} export list`);
 }
 for(const [exportName,name] of declared)if(!seen.has(exportName))throw scanFail('F020',`declared function ${name} (${exportName}) is not exported`);
 if(release||sharedProfile)for(const x of pin.required_exports)if(!module.exports.some(e=>e.name===x.name&&e.kind===x.kind))throw scanFail('F020',`pinned export ${x.kind} ${x.name} is missing`);
 if(sharedProfile){try{validateSharedDeclarations(bytes,manifest);}catch(cause){throw scanFail('F020',`shared declaration validation failed: ${cause.message}`);}}
 return Object.freeze({profile:manifest.abi_version,featureSet:manifest.feature_set,exports:module.exports.map(e=>e.name),customSections:module.customSections.map(s=>s.name)});
}
function requireScanPins(){if(PROFILE_PINS===null)throw new Error('release-scan profile pins are not generated');}
export function validateDeclarations(bytes,manifest,functions){
 const lexical=manifest.schema_version===6;
 const returned=manifest.schema_version===7;
 const octets=manifest.schema_version===5||lexical||returned;
 const partial=manifest.schema_version===4||octets;
 const owning=manifest.schema_version===3||partial;
 const records=manifest.schema_version===2||owning;
 const resource=owning||(records?manifest.resource_mode==='buffer-i64-v0':manifest.abi_version==='resource-wasm-0');
 const importSignatures=importSignaturesFor(manifest);
 const header=[0,97,115,109,1,0,0,0];ensure(bytes.length>=8&&header.every((b,i)=>bytes[i]===b),'invalid MVP Wasm header');
 const r=new Reader(bytes,8);const types=[];const imported=[];const defined=[];const globals=[];const exports=new Map();const seen=new Set();let memoryCount=0;let abiRecord;let sharedMemory;const threads=manifest.feature_set==='threads';
 while(r.at<r.end){
  const id=r.byte();const size=r.u32();const end=r.at+size;ensure(end<=r.end,'truncated Wasm section');const section=new Reader(bytes,r.at,end);r.at=end;
  if(id===0){
   const name=section.name();
   if(name==='khan.abi'){
    ensure(abiRecord===undefined,'duplicate embedded ABI record');
    ensure(section.end-section.at>0&&section.end-section.at<=1048576,'embedded ABI record payload budget exhausted');
    try{const text=new TextDecoder('utf-8',{fatal:true}).decode(bytes.subarray(section.at,section.end));abiRecord=parseOctetJson(text);}
    catch(cause){throw new Error(`invalid embedded ABI record UTF-8/JSON: ${cause.message}`,{cause});}
    // JSON null/undefined cannot act as absence or allow a duplicate record.
    ensure(abiRecord&&typeof abiRecord==='object'&&!Array.isArray(abiRecord),'invalid embedded ABI record object');
   }
   continue;
  }
  ensure(id<=11&&!seen.has(id),'unsupported or duplicate Wasm section');seen.add(id);
  if(id===8)throw new Error('start sections are forbidden in Khan Wasm packages');
  if(id===1){const n=section.count();for(let i=0;i<n;i++){ensure(section.byte()===0x60,'non-function Wasm type');const inputs=section.types(),outputs=section.types();ensure(outputs.length<=1,'non-MVP result declaration');types.push({inputs,outputs});}}
  else if(id===2){const n=section.count((returned?RETURNED_IMPORT_LIMIT:lexical?28:octets?23:owning?13:resource?12:6)+(threads?1:0));const names=new Set();for(let i=0;i<n;i++){const module=section.name(),name=section.name(),kind=section.byte();if(threads&&kind===2){ensure(module==='env'&&name==='memory'&&sharedMemory===undefined,'undeclared Wasm memory import');ensure(section.u32()===3,'threads memory import must be shared with an explicit maximum');const minimum=section.u32(),maximum=section.u32();ensure(minimum<=maximum&&maximum<=Math.floor(manifest.max_memory_bytes/65536),'shared memory declaration exceeds budget');sharedMemory={minimum,maximum};memoryCount=1;continue;}ensure(module==='env'&&kind===0&&(Object.hasOwn(IMPORT_TYPES,name)||(resource&&Object.hasOwn(importSignatures,name)))&&!names.has(name),'undeclared Wasm host import');names.add(name);imported.push({name,type:section.u32()});}}
  else if(id===3){const n=section.count();for(let i=0;i<n;i++)defined.push(section.u32());}
  else if(id===4){const n=section.count(1);for(let i=0;i<n;i++){ensure(section.byte()===0x70,'non-MVP table type');section.limits(4096,'Wasm table');}}
  else if(id===5){ensure(!threads,'threads modules import their shared memory');memoryCount=section.count(1);for(let i=0;i<memoryCount;i++)section.limits(Math.floor(manifest.max_memory_bytes/65536),'Wasm memory');}
  else if(id===6&&records){const n=section.count();for(let i=0;i<n;i++){const type=section.byte(),mutable=section.byte();ensure([0x7f,0x7e,0x7d,0x7c].includes(type)&&mutable<=1,'unsupported Wasm global declaration');globals.push({type,mutable});const opcode=section.byte();if(opcode===0x41||opcode===0x23)section.u32();else if(opcode===0x42){let done=false;for(let b=0;b<10;b++){if(!(section.byte()&128)){done=true;break;}}ensure(done,'oversized Wasm global initializer');}else if(opcode===0x43||opcode===0x44){const width=opcode===0x43?4:8;for(let b=0;b<width;b++)section.byte();}else throw new Error('unsupported Wasm global initializer');ensure(section.byte()===0x0b,'unsupported Wasm global initializer expression');}}
  else if(id===7){const n=section.count();for(let i=0;i<n;i++){const name=section.name(),kind=section.byte(),index=section.u32();ensure(!exports.has(name),'duplicate Wasm export');exports.set(name,{kind,index});}}
  else{section.count();continue;}
  ensure(section.at===section.end,'trailing Wasm declaration bytes');
 }
 ensure(abiRecord!==undefined||(!resource&&!records),'resource/record profile requires embedded ABI record');
 ensure(!threads||sharedMemory!==undefined,'threads feature set requires an imported shared memory');
 for(const [name,item] of exports)if(item.kind===2)ensure(name==='memory'&&item.index===0&&memoryCount===1,'noncanonical private memory export');
 if(abiRecord!==undefined)verifyRecord(abiRecord,manifest,functions);
 for(const item of imported){const signature=types[item.type];const expected=Object.hasOwn(IMPORT_TYPES,item.name)?{inputs:IMPORT_TYPES[item.name],outputs:[]}:importSignatures[item.name];ensure(signature&&expected&&equal(signature.inputs,expected.inputs)&&equal(signature.outputs,expected.outputs),'Wasm host signature mismatch');}
 const functionTypes=[...imported.map(i=>i.type),...defined];ensure(functionTypes.every(t=>types[t]),'unknown Wasm function type');
 for(const [name,f] of functions){
  const e=exports.get(f.export);ensure(e?.kind===0&&e.index<functionTypes.length,`Wasm signature/export mismatch for ${name}`);
  ensure(!(e.index<imported.length&&Object.hasOwn(importSignatures,imported[e.index].name)),'resource host imports cannot be public function exports');
  ensure(resource||![...f.inputs,...f.outputs].includes('Buffer<i64>'),'resource signature requires resource-wasm-0');
  if(f.outputs.length<=1){const t=types[functionTypes[e.index]];ensure(equal(t.inputs,f.inputs.map(i=>TYPE_CODE[i]))&&equal(t.outputs,f.outputs.map(i=>TYPE_CODE[i])),`Wasm binary signature mismatch for ${name}`);}
 }
 if(partial)ensure(memoryCount===1&&exports.get('memory')?.kind===2,'partial transaction requires private exported memory');
 if(owning&&imported.some(item=>item.name==='khan_owning_record_rekey_v1'))ensure(memoryCount===1&&exports.get('memory')?.kind===2,'owning record batch requires private exported memory');
 const declaredExports=new Set([...functions.values()].map(f=>f.export));
 const physicalFunctions=new Set();
 for(const [name,item] of exports){
  if(item.kind===2)ensure(item.index<memoryCount,'invalid Wasm memory export');
  if(records){
   if(item.kind===0){
    ensure(declaredExports.has(name)&&item.index>=imported.length,'undeclared or imported record-profile function export');
    ensure(!physicalFunctions.has(item.index),'duplicate physical function mapping');physicalFunctions.add(item.index);
   }
   else if(item.kind===3&&name==='__heap_base')ensure(globals[item.index]?.type===0x7f&&globals[item.index]?.mutable===0,'invalid record-profile heap global export');
   else ensure(item.kind===2&&name==='memory','unsupported record-profile export');
  }
 }
 return Object.freeze({memoryCount,functionCount:functionTypes.length,sharedMemory});
}

/** Separate schema8 gate. Legacy declaration admission above is unchanged. */
export function validateSharedDeclarations(bytes,manifest){
 const check=sharedEnsure,atomic=manifest.memory.shared;
 check(bytes instanceof Uint8Array&&bytes.length>=8&&bytes.length<=8388608,'invalid shared Wasm byte budget');
 check([0,97,115,109,1,0,0,0].every((v,i)=>bytes[i]===v),'invalid shared Wasm header');
 const reader=new Reader(bytes,8),types=[],imports=[],defined=[],globals=[],exports=new Map(),seen=new Set();
 let memories=0,tables=0,record,output=false,start;
 const signature=(type,expected)=>type&&equal(type.inputs,expected[0])&&equal(type.outputs,expected[1]);
 function memory(r,imported){
  const flags=r.u32();check(flags===(atomic?3:1),'shared memory mode/maximum mismatch');
  const minimum=r.u32(),maximum=r.u32(),pages=atomic?1024:512;
  check(minimum===pages&&maximum===pages&&imported===atomic,'shared memory limits/authority mismatch');memories++;
 }
 function leb(r,width){for(let i=0;i<width;i++)if(!(r.byte()&128))return;throw Error('oversized shared global initializer');}
 while(reader.at<reader.end){
  const id=reader.byte(),size=reader.u32(),end=reader.at+size;
  check(end<=reader.end,'truncated shared Wasm section');
  const r=new Reader(bytes,reader.at,end);reader.at=end;
  if(id===0){
   const name=r.name();
   if(name==='khan.abi'){
    check(record===undefined,'duplicate embedded shared ABI record');
    check(r.end-r.at>0&&r.end-r.at<=1048576,'embedded shared ABI record budget exhausted');
    record=parseSharedJson(new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(bytes.subarray(r.at,r.end)));
    check(record&&typeof record==='object','invalid embedded shared ABI record');
   }
   continue;
  }
  check(id<=12&&!seen.has(id),'unsupported or duplicate shared Wasm section');seen.add(id);
  if(id===8){start=r.u32();check(r.at===r.end,'trailing shared start declaration');continue;}
  if(id===1){
   const n=r.count();for(let i=0;i<n;i++){check(r.byte()===0x60,'non-function shared Wasm type');const inputs=r.types(),outputs=r.types();check(outputs.length<=1,'unsupported shared multi-result type');types.push({inputs,outputs});}
  }else if(id===2){
   const n=r.count(atomic?2:1);
   for(let i=0;i<n;i++){
    const module=r.name(),name=r.name(),kind=r.byte();check(module==='env','ambient shared Wasm import');
    if(kind===0){check(name==='khan_wasm_output_v1'&&!output,'undeclared shared function import');output=true;imports.push(r.u32());}
    else{check(kind===2&&atomic&&name==='memory'&&memories===0,'undeclared shared memory/table/global import');memory(r,true);}
   }
  }else if(id===3){const n=r.count(65536);for(let i=0;i<n;i++)defined.push(r.u32());}
  else if(id===4){const n=r.count(1);tables+=n;for(let i=0;i<n;i++){check(r.byte()===0x70,'shared table must be private funcref');r.limits(65536,'shared Wasm table');}}
  else if(id===5){const n=r.count(1);for(let i=0;i<n;i++)memory(r,false);}
  else if(id===6){
   const n=r.count();for(let i=0;i<n;i++){
    const type=r.byte(),mutable=r.byte();check([0x7f,0x7e,0x7d,0x7c].includes(type)&&mutable<=1,'unsupported shared global');
    globals.push({type,mutable});
    const op=r.byte();
    if(op===0x41)leb(r,5);else if(op===0x42)leb(r,10);
    else if(op===0x43||op===0x44){for(let j=0;j<(op===0x43?4:8);j++)r.byte();}
    else throw Error('unsupported shared global initializer');
    check(r.byte()===0x0b,'unsupported shared global expression');
   }
  }else if(id===7){
   const n=r.count();for(let i=0;i<n;i++){const name=r.name(),kind=r.byte(),index=r.u32();check(!exports.has(name),'duplicate shared export');exports.set(name,{kind,index});}
  }else continue; // Engine validates code, elements, data and data-count sections.
  check(r.at===r.end,'trailing shared declaration bytes');
 }
 check(record!==undefined,'missing embedded shared ABI record');compareSharedEmbedded(record,manifest);
 check(memories===1&&tables<=1&&output,'missing/duplicate shared memory or output import');
 check(imports.every(i=>signature(types[i],[[0x7f,0x7f],[0x7f]])),'shared output Core signature mismatch');
 const functions=[...imports,...defined];check(functions.every(i=>types[i]),'invalid shared function type');
 if(start!==undefined)check(start>=imports.length&&signature(types[functions[start]],[[],[]]),'invalid shared initialization start signature');
 const expected=new Map(Object.entries(SHARED_LIFECYCLE));
 for(const f of Object.values(manifest.functions))expected.set(f.export,[[0x7f,0x7f,0x7f],[0x7f]]);
 if(atomic)expected.set('__wasm_init_tls',[[0x7f],[]]);
 const physical=new Set();
 for(const [name,sig] of expected){
  const e=exports.get(name);
  check(e?.kind===0&&e.index>=imports.length&&signature(types[functions[e.index]],sig),`shared Core signature/export mismatch: ${name}`);
  check(!physical.has(e.index),'aliased shared physical function export');physical.add(e.index);
 }
 check(exports.get('memory')?.kind===2&&exports.get('memory').index===0,'missing private shared memory export');
 for(const [name,e] of exports){
  if(expected.has(name))continue;
  if(name==='memory'&&e.kind===2&&e.index===0)continue;
  if(atomic&&['__tls_size','__tls_align','__stack_pointer'].includes(name)){
   const global=globals[e.index];check(e.kind===3&&global?.type===0x7f&&global.mutable===(name==='__stack_pointer'?1:0),'invalid Atomic TLS/stack global');continue;
  }
  throw Error(`undeclared shared Wasm export: ${name}`);
 }
 if(atomic)for(const name of ['__tls_size','__tls_align','__stack_pointer'])check(exports.has(name),`missing Atomic startup global: ${name}`);
 return Object.freeze({memoryCount:memories,functionCount:functions.length});
}
