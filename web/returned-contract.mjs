import {validateOctetOwnershipContract} from './octet-descriptor.mjs';
function check(ok,message){if(!ok)throw new Error(message);}
function keys(value,allowed){check(value&&typeof value==='object'&&!Array.isArray(value)&&Object.keys(value).length===allowed.length&&Object.keys(value).every(k=>allowed.includes(k)),'invalid returned contract fields');}
export function validateReturnedEnvelope(record,kind){
 check(record?.schema_version===7&&record.kind===kind&&record.abi_version==='returned-loans-wasm-v2'&&record.language_profile==='returned-loans-experiment-0'&&record.resource_mode==='returned-loans-records-v1','invalid returned-loans Wasm contract');
 if(kind==='khan-web-package')check(record.experimental===true,'returned-loans Wasm must remain experimental');
 keys(record.returned_contract,['version','relationships_sha256']);
 check(record.returned_contract.version===2&&/^[a-f0-9]{64}$/.test(record.returned_contract.relationships_sha256),'invalid returned relationship identity');
 validateOctetOwnershipContract(record.ownership_contract);
 check(Number.isSafeInteger(record.max_views)&&record.max_views>0&&record.max_views<=1024&&Number.isSafeInteger(record.max_view_work)&&record.max_view_work>0&&record.max_view_work<=8388608,'invalid returned control budget');
}
export function verifyReturnedRecord(record,manifest){
 validateReturnedEnvelope(record,'khan-wasm-abi');
 const fields=['schema_version','kind','abi_version','language_profile','resource_mode','feature_set','max_memory_bytes','max_resource_bytes','max_resource_handles','max_octet_work','max_output_bytes','max_views','max_view_work','types','functions','ownership_contract','returned_contract'];
 keys(record,fields);
 for(const field of fields){
  if(field==='kind')continue;
  if(field.startsWith('max_')){check(Number.isSafeInteger(record[field])&&record[field]>0&&manifest[field]<=record[field],`returned embedded ceiling mismatch: ${field}`);continue;}
  check(JSON.stringify(record[field])===JSON.stringify(manifest[field]),`returned embedded contract mismatch: ${field}`);
 }
}
