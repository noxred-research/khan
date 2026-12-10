import {buildOctetDescriptor} from './octet-descriptor.mjs';
const HEX=/^[a-f0-9]{64}$/;
const BUILTINS=['i64','i32','bool','f32','f64','Buffer<i64>'];
const encoder=new TextEncoder();
function ensure(ok,message){if(!ok)throw new Error(message);}
function keys(value,allowed){ensure(value&&typeof value==='object'&&!Array.isArray(value)&&Object.keys(value).length===allowed.length&&allowed.every(k=>Object.hasOwn(value,k)),'invalid lexical contract fields');}
export function validateLexicalOwnershipContract(value){
 keys(value,['version','layout_sha256','max_roots','max_metadata_bytes','max_transaction_bytes']);
 ensure(value.version==='lexical-octets-wasm-v1'&&HEX.test(value.layout_sha256)&&value.max_roots===4096&&value.max_metadata_bytes===1048576&&value.max_transaction_bytes===1048576,'unknown lexical ownership contract');
}
export const LEXICAL_FIELDS=Object.freeze(['schema_version','kind','abi_version','feature_set','max_memory_bytes','functions','max_resource_bytes','max_resource_handles','language_profile','resource_mode','types','ownership_contract','max_octet_work','max_output_bytes','max_views','max_view_work']);
export function validateLexicalEnvelope(value,kind){
 keys(value,kind==='khan-web-package'?[...LEXICAL_FIELDS,'experimental','module']:LEXICAL_FIELDS);
 ensure(value.schema_version===6&&value.kind===kind&&value.abi_version==='lexical-octets-wasm-v1'&&['text-views-experiment-0','text-views-variants-experiment-0'].includes(value.language_profile)&&value.resource_mode==='lexical-extents-active-tag-product-v1'&&value.feature_set==='mvp','unknown lexical Wasm contract');
 validateLexicalOwnershipContract(value.ownership_contract);
 for(const [field,min,max] of [['max_memory_bytes',16777216,16777216],['max_resource_bytes',0,16777216],['max_resource_handles',0,4096],['max_views',1,1024],['max_view_work',0,262144],['max_octet_work',8388608,8388608],['max_output_bytes',1048576,1048576]])ensure(Number.isSafeInteger(value[field])&&value[field]>=min&&value[field]<=max,`invalid lexical ${field}`);
 if(kind==='khan-web-package')ensure(value.experimental===true,'lexical package must be experimental');
}
function same(a,b){if(a===b)return true;if(!a||!b||typeof a!=='object'||typeof b!=='object'||Array.isArray(a)!==Array.isArray(b))return false;const ak=Object.keys(a),bk=Object.keys(b);return ak.length===bk.length&&ak.every(k=>Object.hasOwn(b,k)&&same(a[k],b[k]));}
export function verifyLexicalRecord(record,manifest){
 validateLexicalEnvelope(record,'khan-wasm-abi');
 for(const key of LEXICAL_FIELDS)if(key!=='kind')ensure(same(record[key],manifest[key]),`embedded lexical ${key} mismatch`);
}
function hex(value){return Uint8Array.from(value.match(/../g),b=>parseInt(b,16));}
function count(n){const b=new Uint8Array(8);new DataView(b.buffer).setBigUint64(0,BigInt(n),true);return b;}
async function canonical(type){
 const parts=[encoder.encode('khan-ground-type\0v1\0'),Uint8Array.of(type.kind==='primitive'?0:type.kind==='record'?1:type.kind==='sum'?2:type.kind==='owned-text'?3:4)];
 const name=n=>{const b=encoder.encode(n);parts.push(count(b.length),b);};
 const fields=items=>{parts.push(count(items.length));for(const f of items){name(f.name);parts.push(hex(f.type));}};
 if(type.identity){parts.push(hex(type.identity.source_sha256));name(type.identity.declaration);parts.push(count(type.identity.arguments.length));for(const id of type.identity.arguments)parts.push(hex(id));}
 if(type.kind==='primitive')parts.push(Uint8Array.of(BUILTINS.indexOf(type.name)));
 else if(type.kind==='record')fields(type.fields);
 else if(type.kind==='sum'){parts.push(count(type.variants.length));for(const v of type.variants){name(v.name);fields(v.fields);}}
 const bytes=new Uint8Array(parts.reduce((n,b)=>n+b.length,0));let at=0;for(const b of parts){bytes.set(b,at);at+=b.length;}
 return Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',bytes)),b=>b.toString(16).padStart(2,'0')).join('');
}
/** Validate full canonical carrier graph, then derive the private payload-only descriptor. */
export async function buildLexicalDescriptor(types,expected,profile){
 ensure(Array.isArray(types)&&types.length>=6&&types.length<=4096&&HEX.test(expected),'invalid lexical type budget');
 const byId=new Map(),builtins=new Set(),nominals=new Set();let previous='',edges=0;
 const validName=n=>typeof n==='string'&&/^[A-Za-z_][A-Za-z0-9_.]*$/.test(n)&&n.length<=256;
 function fieldList(items){ensure(Array.isArray(items)&&items.length<=65536,'invalid lexical fields');const names=new Set();for(const f of items){keys(f,['name','type']);ensure(validName(f.name)&&!names.has(f.name)&&HEX.test(f.type),'invalid lexical field');names.add(f.name);}edges+=items.length;}
 for(const t of types){
  keys(t,t.kind==='primitive'?['id','kind','name']:t.kind==='owned-text'||t.kind==='owned-bytes'?['id','kind']:['id','kind','identity',t.kind==='sum'?'variants':'fields']);
  ensure(HEX.test(t.id)&&t.id>previous,'noncanonical lexical type order');previous=t.id;byId.set(t.id,t);
  if(t.kind==='primitive'){ensure(BUILTINS.includes(t.name)&&!builtins.has(t.name),'invalid lexical primitive');builtins.add(t.name);}
  else if(t.kind==='owned-text'||t.kind==='owned-bytes'){ensure(!builtins.has(t.kind),'duplicate lexical octet family');builtins.add(t.kind);}
  else{
   ensure(t.kind==='record'||t.kind==='sum','unsupported lexical carrier family');keys(t.identity,['source_sha256','declaration','arguments']);ensure(HEX.test(t.identity.source_sha256)&&validName(t.identity.declaration)&&Array.isArray(t.identity.arguments)&&t.identity.arguments.length<=4096&&t.identity.arguments.every(id=>HEX.test(id)),'invalid lexical nominal identity');
   const nominal=JSON.stringify(t.identity);ensure(!nominals.has(nominal),'duplicate lexical nominal identity');nominals.add(nominal);edges+=t.identity.arguments.length;
   if(t.kind==='record')fieldList(t.fields);
   else{ensure(profile==='text-views-variants-experiment-0'&&Array.isArray(t.variants)&&t.variants.length>0&&t.variants.length<=65536,'invalid lexical sum');const names=new Set();for(const v of t.variants){keys(v,['name','fields']);ensure(validName(v.name)&&!names.has(v.name),'invalid lexical variant');names.add(v.name);fieldList(v.fields);ensure(v.fields.length===1,'lexical sum requires one payload per case');}edges+=t.variants.length;}
  }
  ensure(edges<=65536,'lexical edge budget exhausted');
 }
 ensure(BUILTINS.every(name=>builtins.has(name)),'missing lexical primitives');
 const done=new Map(),active=new Set();
 async function visit(id,depth){
  ensure(depth<=64&&!active.has(id),'cyclic/deep lexical graph');if(done.has(id))return done.get(id);const t=byId.get(id);ensure(t,'unknown lexical child');active.add(id);
  const ids=t.identity?[...t.identity.arguments,...(t.kind==='record'?t.fields:t.variants.flatMap(v=>v.fields)).map(f=>f.type)]:[];
  for(const child of ids)await visit(child,depth+1);
  ensure(await canonical(t)===t.id,'canonical lexical ground identity mismatch');
  let size=8;
  if(t.kind==='record'){size=16;for(const f of t.fields){ensure(byId.get(f.type).kind!=='sum','record containing sum has no lexical storage grant');size+=done.get(f.type).size;}}
  else if(t.kind==='sum')for(const v of t.variants)size+=done.get(v.fields[0].type).size;
  ensure(size<=4096,'lexical carrier size budget exhausted');
  let payload;
  if(t.identity){payload={kind:'record',identity:{...t.identity,arguments:t.identity.arguments.map(id=>done.get(id).payload.id)},fields:t.kind==='sum'?[]:t.fields.map(f=>({...f,type:done.get(f.type).payload.id}))};}
  else payload={...t};
  payload.id=await canonical(payload);const result={size,payload};done.set(id,result);active.delete(id);return result;
 }
 for(const t of types)await visit(t.id,0);
 const payloads=types.map(t=>done.get(t.id).payload).sort((a,b)=>a.id.localeCompare(b.id));
 return buildOctetDescriptor(payloads,expected);
}
