import test from 'node:test';
import assert from 'node:assert/strict';
import {validateReturnedEnvelope,verifyReturnedRecord} from '../returned-contract.mjs';
import {instantiatePackage} from '../wasm-runtime.mjs';

function envelope(kind='khan-wasm-abi'){
 return {
  schema_version:7,kind,abi_version:'returned-loans-wasm-v2',
  language_profile:'returned-loans-experiment-0',resource_mode:'returned-loans-records-v1',
  feature_set:'mvp',max_memory_bytes:16777216,max_resource_bytes:16777216,
  max_resource_handles:4096,max_octet_work:8388608,max_output_bytes:1048576,
  max_views:1024,max_view_work:8388608,types:[],functions:{},
  ownership_contract:{version:'text-bytes-records-v2',layout_sha256:'0'.repeat(64),max_roots:4096,max_metadata_bytes:1048576,max_transaction_bytes:1048576},
  returned_contract:{version:2,relationships_sha256:'1'.repeat(64)},
  ...(kind==='khan-web-package'?{experimental:true,module:{path:'returned.wasm',sha256:'2'.repeat(64)}}:{}),
 };
}

test('v2 returned envelopes and matching embedded records retain v1 storage and octet ownership',()=>{
 const record=envelope(),manifest=envelope('khan-web-package');
 assert.doesNotThrow(()=>validateReturnedEnvelope(record,'khan-wasm-abi'));
 assert.doesNotThrow(()=>validateReturnedEnvelope(manifest,'khan-web-package'));
 assert.doesNotThrow(()=>verifyReturnedRecord(record,manifest));
});

test('old ABI and version1 reject even when embedded record matches expected manifest',async()=>{
 for(const [abi,version,error] of [
  ['returned-loans-wasm-0',1,/invalid returned-loans Wasm contract/],
  ['returned-loans-wasm-0',2,/invalid returned-loans Wasm contract/],
  ['returned-loans-wasm-v1',2,/invalid returned-loans Wasm contract/],
  ['returned-loans-wasm-v2',1,/invalid returned relationship identity/],
 ]){
  const record=envelope(),manifest=envelope('khan-web-package');
  for(const value of [record,manifest]){
   value.abi_version=abi;
   value.returned_contract.version=version;
   assert.throws(()=>validateReturnedEnvelope(value,value.kind),error);
  }
  // Matching stale metadata must not pass merely because both sides agree.
  assert.throws(()=>verifyReturnedRecord(record,manifest),error);
  // The production loader must reject before inspecting or instantiating guest bytes.
  await assert.rejects(instantiatePackage(manifest,new Uint8Array()),error);
 }
});

test('returned identity fields and embedded relationship binding remain exact',()=>{
 for(const contract of [
  {relationships_sha256:'1'.repeat(64)},
  {version:'2',relationships_sha256:'1'.repeat(64)},
  {version:2,relationships_sha256:'1'.repeat(63)},
  {version:2,relationships_sha256:'1'.repeat(64),extra:true},
 ]){
  const record=envelope();record.returned_contract=contract;
  assert.throws(()=>validateReturnedEnvelope(record,'khan-wasm-abi'),/invalid returned/);
 }
 const record=envelope(),manifest=envelope('khan-web-package');
 manifest.returned_contract.relationships_sha256='3'.repeat(64);
 assert.throws(()=>verifyReturnedRecord(record,manifest),/returned embedded contract mismatch: returned_contract/);
});
