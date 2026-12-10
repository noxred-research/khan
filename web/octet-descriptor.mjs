import {LAYOUT_DOMAIN,LAYOUT_SEMANTICS,LAYOUT_WORDS} from './octet-layout-contract.mjs';
import {decodeOctetDescriptor} from './octet-buffer-runtime.mjs';
const HEX=/^[a-f0-9]{64}$/;
function ensure(ok,message){if(!ok)throw new Error(message);}
export function validateOctetOwnershipContract(value){
 const allowed=['version','layout_sha256','max_roots','max_metadata_bytes','max_transaction_bytes'];
 ensure(value&&typeof value==='object'&&!Array.isArray(value)&&Object.keys(value).length===allowed.length&&allowed.every(k=>Object.hasOwn(value,k)),'invalid ownership contract fields');
 ensure(value.version==='text-bytes-records-v2'&&HEX.test(value.layout_sha256)&&value.max_roots===4096&&value.max_metadata_bytes===1048576&&value.max_transaction_bytes===1048576,'unknown partial ownership contract');
}
export async function octetLayoutDigest(wire){
 ensure(wire instanceof Uint8Array&&wire.length>=64&&wire.length<=1048576,'invalid layout descriptor budget');
 const encoder=new TextEncoder(),domain=encoder.encode(LAYOUT_DOMAIN),semantics=encoder.encode(LAYOUT_SEMANTICS),bytes=new Uint8Array(domain.length+semantics.length+LAYOUT_WORDS.length*4+wire.length);
 let at=0;bytes.set(domain,at);at+=domain.length;bytes.set(semantics,at);at+=semantics.length;
 const v=new DataView(bytes.buffer);for(const word of LAYOUT_WORDS){v.setUint32(at,word,true);at+=4;}bytes.set(wire,at);bytes.fill(0,at+32,at+64);
 return Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',bytes)),b=>b.toString(16).padStart(2,'0')).join('');
}
export async function buildOctetDescriptor(types,expected){
 ensure(Array.isArray(types)&&types.length>=6&&types.length<=4096&&HEX.test(expected),'invalid partial descriptor inputs');
 const byId=new Map(types.map((t,i)=>[t.id,i]));let edges=0;for(const t of types)if(t.kind==='record')edges+=t.fields.length;
 ensure(edges<=65536,'partial descriptor edge budget exhausted');const end=64+48*types.length,total=end+8*edges;ensure(total<=1048576,'partial descriptor byte budget exhausted');
 const bytes=new Uint8Array(total),v=new DataView(bytes.buffer),u=(at,n)=>v.setUint32(at,n,true);
 u(0,0x3254504b);v.setUint16(4,2,true);u(8,total);u(12,types.length);u(16,edges);u(20,64);u(24,edges===0?0:end);
 const tags=['i64','i32','bool','f32','f64','Buffer<i64>'];let edge=0;
 for(let i=0;i<types.length;i++){const t=types[i],at=64+48*i;ensure(HEX.test(t.id),'invalid descriptor identity');bytes.set(Uint8Array.from(t.id.match(/../g),b=>parseInt(b,16)),at);
  if(t.kind==='primitive'){ensure(tags.includes(t.name),'unknown primitive');u(at+36,tags.indexOf(t.name)+1);}
  else if(t.kind==='owned-text'||t.kind==='owned-bytes'){u(at+32,t.kind==='owned-text'?2:3);}
  else{ensure(t.kind==='record','unknown descriptor kind');u(at+32,1);u(at+40,edge);u(at+44,t.fields.length);for(const f of t.fields){ensure(byId.has(f.type),'unknown field descriptor');u(end+8*edge,i);u(end+8*edge+4,byId.get(f.type));edge++;}}
 }
 decodeOctetDescriptor(bytes);const digest=await octetLayoutDigest(bytes);ensure(digest===expected,'partial layout digest mismatch');bytes.set(Uint8Array.from(digest.match(/../g),b=>parseInt(b,16)),32);return bytes;
}
