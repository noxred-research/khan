import {createReturnedRecordStorage} from './returned-record-storage.mjs';
import {allocateOwner} from './owner-namespace.mjs';
import {BUFFER_IMPORT_SIGNATURES} from './buffer-runtime.mjs';
export const OCTET_IMPORT_SIGNATURES = Object.freeze({...BUFFER_IMPORT_SIGNATURES,
  khan_partial_owner_txn_v2:Object.freeze({inputs:Object.freeze([0x7f,0x7e]),outputs:Object.freeze([])}),
  ...Object.fromEntries(Object.entries({
   khan_octets_new_wasm_v1:[[0x7f,0x7f,0x7f],[0x7e]],
   khan_octets_move_v1:[[0x7e,0x7f],[0x7e]],khan_octets_drop_v1:[[0x7e,0x7f,0x7f],[]],
   khan_octets_len_v1:[[0x7e,0x7f],[0x7e]],khan_octets_byte_v1:[[0x7e,0x7f,0x7e],[0x7e]],
   khan_octets_scalars_v1:[[0x7e],[0x7e]],khan_octets_scalar_v1:[[0x7e,0x7e],[0x7e]],
   khan_octets_copy_v1:[[0x7e,0x7f,0x7e,0x7e],[0x7e]],
   khan_octets_convert_v1:[[0x7e,0x7f],[0x7e]],khan_octets_print_v1:[[0x7e],[]]
  }).map(([name,[inputs,outputs]])=>[name,Object.freeze({inputs:Object.freeze(inputs),outputs:Object.freeze(outputs)})]))});
const TAG=1n<<62n, SEQUENCE=(1n<<31n)-1n, U64=(1n<<64n)-1n;
const LIMITS=Object.freeze({roots:4096,leaves:4096,metadata:1048576,scratch:1048576,rows:8192,work:8388608,callWork:1048576});
function fault(code,message,cause){throw Object.assign(new Error(`${code}: ${message}`,cause===undefined?undefined:{cause}),{code});}
function check(ok,message='invalid partial ownership transaction'){if(!ok)fault('R106',message);}
function limit(ok,message='partial ownership budget exhausted'){if(!ok)fault('R105',message);}
function span(offset,count,width,alignment,length,header){
  if(count===0&&offset===0)return [header,header];
  check(offset>=header&&offset<=length&&offset%alignment===0&&count*width<=length-offset,'invalid wire section');
  return [offset,offset+count*width];
}
function sections(length,header,ranges){
 let bytes=header;for(let i=0;i<ranges.length;i++){const a=ranges[i];bytes+=a[1]-a[0];for(let j=0;j<i;j++){const b=ranges[j];check(a[0]===a[1]||b[0]===b[1]||a[0]>=b[1]||b[0]>=a[1],'overlapping wire sections');}}
 check(bytes<=length&&length-bytes<=4,'unclaimed wire bytes');
}
const prefix=(a,b)=>a.length<=b.length&&a.every((v,i)=>v===b[i]);
export function decodeOctetDescriptor(input){
 check(input instanceof Uint8Array&&input.length>=64&&input.length<=LIMITS.scratch,'invalid descriptor budget');
 const bytes=new Uint8Array(input),v=new DataView(bytes.buffer),u=(n)=>v.getUint32(n,true);
 check(u(0)===0x3254504b&&v.getUint16(4,true)===2&&v.getUint16(6,true)===0&&u(8)===bytes.length&&u(28)===0,'invalid descriptor header');
 const count=u(12),edges=u(16);limit(count>0&&count<=4096&&edges<=65536,'invalid descriptor count');
 check(bytes.length===64+count*48+edges*8,'invalid descriptor geometry');
 const tr=span(u(20),count,48,8,bytes.length,64),er=span(u(24),edges,8,8,bytes.length,64);sections(bytes.length,64,[tr,er]);
 const types=new Array(count),families=new Set();let previous='';
 for(let i=0;i<count;i++){
  const at=tr[0]+i*48,id=Array.from(bytes.subarray(at,at+32),b=>b.toString(16).padStart(2,'0')).join(''),kind=u(at+32),primitive=u(at+36),first=u(at+40),n=u(at+44);
  check(id>previous&&kind<=3&&first<=edges&&n<=edges-first,'invalid descriptor row');previous=id;
  check(kind===0?(primitive>=1&&primitive<=6&&n===0&&first===0):kind===1?primitive===0:primitive===0&&n===0&&first===0,'invalid descriptor kind');
  if(kind!==1){const family=kind===0?`primitive:${primitive}`:`octet:${kind}`;check(!families.has(family),'duplicate built in descriptor family');families.add(family);}
  types[i]={id,rowKind:kind,primitive,children:new Array(n),owned:primitive===6||kind>=2,depth:1,roots:0,leaves:primitive===6||kind>=2?1:0,bytes:kind>=2?8:[0,8,4,1,4,8,8][primitive],alignment:kind>=2?8:[1,8,4,1,4,8,8][primitive]};
  for(let j=0;j<n;j++){const edge=er[0]+(first+j)*8;check(u(edge)===i&&u(edge+4)<count,'invalid descriptor edge');types[i].children[j]=u(edge+4);}
 }
 let declared=0;for(const t of types)declared+=t.children.length;check(declared===edges,'unclaimed descriptor edges');
 const colors=new Uint8Array(count);
 function visit(i,depth){check(depth<=256&&colors[i]!==1,'cyclic/deep descriptor graph');if(colors[i]===2)return;colors[i]=1;const t=types[i];let payload=0;
  for(const child of t.children){visit(child,depth+1);const c=types[child];t.owned||=c.owned;t.depth=Math.max(t.depth,c.depth+1);t.roots+=c.roots;t.leaves+=c.leaves;t.alignment=Math.max(t.alignment,c.alignment);payload=Math.ceil(payload/c.alignment)*c.alignment+c.bytes;limit(payload<=16777216,'physical layout budget exhausted');}
  if(t.rowKind===1){t.bytes=Math.ceil(payload/t.alignment)*t.alignment;if(t.owned){t.roots++;t.bytes+=16;t.alignment=8;t.bytes=Math.ceil(t.bytes/8)*8;}}
  limit(t.depth<=256&&t.roots<=4096&&t.leaves<=4096&&t.bytes<=16777216,'descriptor expansion budget exhausted');colors[i]=2;
 }
 for(let i=0;i<count;i++)visit(i,1);
 limit(types.reduce((n,t)=>n+t.bytes,0)<=16777216,'module expansion budget exhausted');
 for(const t of types){Object.freeze(t.children);Object.freeze(t);}return Object.freeze({bytes,types:Object.freeze(types)});
}
/** Instance-private transaction runtime; sealed KIR retains source permission authority.
 * failAt is a scalar test-only preflight reservation counter, never called in commit/drain.
 */
export function createOctetBufferRuntime({descriptor,memory,maxResourceBytes=16777216,maxResourceHandles=4096,
 maxRoots=4096,maxMetadataBytes=1048576,maxTransactionBytes=1048576,observeReleases=false,failAt=-1,testCounterCeilings,maxOctetWork=8388608,maxOutputBytes=1048576,output=()=>{},borrowState,recordStorage=false}={}){
 check(typeof memory==='function','private memory authority required');
 check(typeof recordStorage==='boolean'&&(!recordStorage||typeof borrowState?.recordTarget==='function'),'invalid private returned record authority');
 for(const [n,max] of [[maxResourceBytes,16777216],[maxResourceHandles,4096],[maxRoots,4096],[maxMetadataBytes,1048576],[maxTransactionBytes,1048576]])check(Number.isSafeInteger(n)&&n>=(borrowState&&(max===16777216||max===4096)?0:1)&&n<=max,'invalid runtime ceiling');
 check(Number.isSafeInteger(failAt)&&failAt>=-1,'invalid failure control');
 const sequenceCeiling=testCounterCeilings?.sequence??SEQUENCE,revisionCeiling=testCounterCeilings?.revision??U64,eventCeiling=testCounterCeilings?.event??U64;
 for(const [n,maximum] of [[sequenceCeiling,SEQUENCE],[revisionCeiling,U64],[eventCeiling,U64]])check(typeof n==='bigint'&&n>0n&&n<=maximum,'invalid test counter ceiling');
 check(Number.isSafeInteger(maxOctetWork)&&maxOctetWork>0&&maxOctetWork<=8388608&&Number.isSafeInteger(maxOutputBytes)&&maxOutputBytes>=0&&maxOutputBytes<=1048576&&typeof output==='function','invalid octet/output budget or authority');
 const d=decodeOctetDescriptor(descriptor);
 // Reserved stable slots, issued root type history and scalar release/drain storage.
 const roots=new Array(maxRoots).fill(null),leaves=new Array(maxResourceHandles).fill(null);
 let indexCapacity=2;while(indexCapacity<maxResourceHandles*2)indexCapacity*=2;
 const leafIndexSequences=new Uint32Array(indexCapacity),leafIndexSlots=new Uint16Array(indexCapacity),indexMask=indexCapacity-1;
 const freeRootSlots=new Uint16Array(maxRoots),freeLeafSlots=new Uint16Array(maxResourceHandles);for(let i=0;i<maxRoots;i++)freeRootSlots[i]=maxRoots-i-1;for(let i=0;i<maxResourceHandles;i++)freeLeafSlots[i]=maxResourceHandles-i-1;
 let freeRootCount=maxRoots,freeLeafCount=maxResourceHandles;
 const bufferDescriptor=d.types.findIndex(t=>t.primitive===6),textDescriptor=d.types.findIndex(t=>t.rowKind===2),bytesDescriptor=d.types.findIndex(t=>t.rowKind===3);
 const baseline=maxRoots*66+maxResourceHandles*34+indexCapacity*6;
 limit(baseline<=maxMetadataBytes,'metadata reserve budget exhausted');
 const historyCapacity=Math.floor((maxMetadataBytes-baseline)/8),historySlots=new Int32Array(historyCapacity),historyTypes=new Uint32Array(historyCapacity);
 const drain=new Int32Array(maxResourceHandles),trace=new Uint32Array(4096),pathA=new Uint32Array(256),pathB=new Uint32Array(256);
 const owner=allocateOwner(true);
 let rootSequence=1n,leafSequence=1n,event=1n,liveBytes=0,liveLeaves=0,liveRoots=0,metadataBytes=baseline,work=LIMITS.work-d.types.length*2-d.types.reduce((n,t)=>n+t.children.length,0),state='ready',busy=false,traceCount=0,traceTruncated=false,reservations=0;
 let callWork=0,scratch=0;
 let octetWork=maxOctetWork,outputBytes=0,octetBusy=false,octetCleanup=false;
 const records=recordStorage?createReturnedRecordStorage({
  descriptor:d,roots,leaves,memory,maxBytes:maxResourceBytes,leafBytes:()=>liveBytes,nextRootSlot:()=>freeRootSlots[freeRootCount-1],
  currentRoot(token,row){const seq=tokenSequence(token,true),value=roots[historySlots[seq-1]];check(historyTypes[seq-1]===row&&value?.token===token&&value.descriptor===row,'stale record allocation generation');return value;},
  retiredRoot(token,row){const seq=tokenSequence(token,true);check(historyTypes[seq-1]===row,'retired record descriptor mismatch');return roots[historySlots[seq-1]]?.token!==token;},
  controlTarget:token=>borrowState.recordTarget(token),charge,limit,check,
  begin(){ready();busy=true;callWork=0;scratch=0;},end(){busy=false;}
 }):undefined;
 function availableBytes(){return maxResourceBytes-liveBytes-(records?.liveBytes()??0);}
 function chargeOctets(n){const allowed=Number.isSafeInteger(n)&&n>=0&&n<=octetWork;octetWork=Math.max(0,octetWork-n);if(!allowed)fault('R100','text/bytes work budget exhausted');}
 function octetCall(fn,cleanup=false){ready();octetBusy=true;octetCleanup=cleanup;scratch=0;try{return fn();}finally{octetCleanup=false;octetBusy=false;}}
 function numeric(b){check(b.descriptor===bufferDescriptor&&b.values instanceof BigInt64Array,'incorrect numeric buffer family');return b;}
 function octetKind(k){check(k===1||k===2,'unknown octet kind');const row=k===1?textDescriptor:bytesDescriptor;check(row>=0,'octet kind absent from descriptor');return row;}
 function octet(token,k){const row=octetKind(k),b=leaf(token);check(b.descriptor===row&&b.values instanceof Uint8Array,'incorrect octet operand family');return b;}
 function octetIndex(index){if(typeof index!=='bigint'||index<0n||index>16777216n)fault('TX101','negative or oversized byte/scalar index');return Number(index);}
 function utf8(bytes){
  for(let i=0;i<bytes.length;){const at=i,a=bytes[i++];if(a<128)continue;let n,min=128,max=191;
   if(a>=194&&a<=223)n=1;else if(a>=224&&a<=239){n=2;if(a===224)min=160;if(a===237)max=159;}else if(a>=240&&a<=244){n=3;if(a===240)min=144;if(a===244)max=143;}else fault('TX102',`invalid UTF-8 at byte ${at}`);
   if(i+n>bytes.length||bytes[i]<min||bytes[i]>max)fault('TX102',`invalid UTF-8 at byte ${at}`);i++;
   for(let j=1;j<n;j++){if(bytes[i]<128||bytes[i]>191)fault('TX102',`invalid UTF-8 at byte ${at}`);i++;}
  }
  return new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(bytes);
 }
 function publishOctet(k,bytes,text=null){
  const row=octetKind(k);limit(bytes.byteLength<=availableBytes()&&liveLeaves<maxResourceHandles,'octet resource capacity exhausted');
  const slot=freeLeafSlots[freeLeafCount-1];check(leaves[slot]===null,'invalid free octet slot');const token=issue(leafSequence,false);limit(event<eventCeiling,'event exhausted');
  let values,next,plan;try{reserve(32);values=new Uint8Array(bytes);next={kind:1,slot,token,descriptor:row,values,text,parent:null,field:0,event};plan=stageLeafIndex([[slot,next]]);}catch(cause){if(cause?.code)throw cause;fault('R105','octet allocation failed',cause);}
  publishLeafIndex(plan);leaves[slot]=next;freeLeafCount--;event++;leafSequence++;liveLeaves++;liveBytes+=values.byteLength;return token;
 }
 function moveOctet(token,k){const b=octet(token,k);borrowState?.checkMutation(token);check(b.parent===null,'attached octet cannot move');const moved=issue(leafSequence,false);limit(event<eventCeiling,'event exhausted');let next,plan;
  try{reserve(32);next={...b,token:moved,event};plan=stageLeafIndex([[b.slot,next]]);}catch(cause){if(cause?.code)throw cause;fault('R105','octet move reservation failed',cause);}
  publishLeafIndex(plan);leaves[b.slot]=next;event++;leafSequence++;return moved;
 }
 function dropOctet(token,k,conditional){octetKind(k);check(conditional===0||conditional===1,'invalid conditional octet drop');const b=indexedLeaf(token,true);if(!b){check(conditional===1,'retired octet token');return;}octet(token,k);check(b.parent===null,'attached octet cannot drop');let plan;
  borrowState?.checkMutation(token);
  try{plan=stageLeafIndex([[b.slot,null]]);}catch(cause){if(cause?.code)throw cause;fault('R105','octet drop reservation failed',cause);}
  publishLeafIndex(plan);leaves[b.slot]=null;freeLeafSlots[freeLeafCount++]=b.slot;liveBytes-=b.values.byteLength;liveLeaves--;observe(b.values.byteLength);
 }
 function octetImports(){return {
  khan_octets_new_wasm_v1(k,pointer,length){return octetCall(()=>{chargeOctets(1);octetKind(k);check(Number.isInteger(pointer)&&pointer>=-2147483648&&pointer<=4294967295&&Number.isInteger(length)&&length>=-2147483648&&length<=4294967295,'invalid u32 constructor operands');const at=pointer>>>0,n=length>>>0;check(at+n<=4294967295,'octet pointer addition overflow');
   const m=memory();check(m instanceof WebAssembly.Memory&&!(typeof SharedArrayBuffer!=='undefined'&&m.buffer instanceof SharedArrayBuffer),'invalid private memory');const backing=m.buffer;check(at<=backing.byteLength&&n<=backing.byteLength-at,'octet range outside memory');limit(n<=availableBytes()&&liveLeaves<maxResourceHandles,'octet resource capacity exhausted');chargeOctets(n*(k===1?3:1));
   const bytes=new Uint8Array(backing,at,n);let text=null;try{if(k===1)text=utf8(bytes);}catch(error){if(error?.code)throw error;fault('R105','text decoding allocation failed',error);}return publishOctet(k,bytes,text);});},
  khan_octets_len_v1(token,k){return octetCall(()=>{chargeOctets(1);return BigInt(octet(token,k).values.byteLength);});},
  khan_octets_byte_v1(token,k,index){return octetCall(()=>{chargeOctets(1);const b=octet(token,k),i=octetIndex(index);if(i>=b.values.byteLength)fault('TX101','byte index out of bounds');return BigInt(b.values[i]);});},
  khan_octets_scalars_v1(token){return octetCall(()=>{chargeOctets(1);const b=octet(token,1);chargeOctets(b.values.byteLength);let n=0;for(const c of b.text)n++;return BigInt(n);});},
  khan_octets_scalar_v1(token,index){return octetCall(()=>{chargeOctets(1);const b=octet(token,1),i=octetIndex(index);chargeOctets(b.values.byteLength);let n=0;for(const c of b.text){if(n++===i)return BigInt(c.codePointAt(0));}fault('TX101','scalar index out of bounds');});},
  khan_octets_copy_v1(token,k,start,end){return octetCall(()=>{chargeOctets(1);const b=octet(token,k),a=octetIndex(start),z=octetIndex(end);if(z<a||z>b.values.byteLength)fault('TX101','byte range out of bounds');if(k===1&&((a<b.values.length&&(b.values[a]&192)===128)||(z<b.values.length&&(b.values[z]&192)===128)))fault('TX103','text slice splits a Unicode scalar');
   limit(z-a<=availableBytes()&&liveLeaves<maxResourceHandles,'octet resource capacity exhausted');chargeOctets((z-a)*(k===1?3:1));const bytes=b.values.subarray(a,z);let text=null;try{if(k===1)text=utf8(bytes);}catch(error){if(error?.code)throw error;fault('R105','text copy reservation failed',error);}return publishOctet(k,bytes,text);});},
  khan_octets_move_v1(token,k){return octetCall(()=>{chargeOctets(1);return moveOctet(token,k);});},
  khan_octets_drop_v1(token,k,conditional){return octetCall(()=>dropOctet(token,k,conditional),true);},
  khan_octets_convert_v1(token,k){return octetCall(()=>{chargeOctets(1);const b=octet(token,k);borrowState?.checkMutation(token);check(b.parent===null,'attached octet cannot convert');const row=octetKind(k===1?2:1);let text=null;if(k===2){chargeOctets(b.values.byteLength*2);try{text=utf8(b.values);}catch(error){if(error?.code)throw error;fault('R105','decode reservation failed',error);}}b.descriptor=row;b.text=text;return token;});},
  khan_octets_print_v1(token){return octetCall(()=>{chargeOctets(1);const b=octet(token,1);chargeOctets(b.values.byteLength);if(b.values.byteLength>maxOutputBytes-outputBytes)fault('R104','output byte budget exhausted');outputBytes+=b.values.byteLength;try{output(b.text);}catch(cause){fault('R104','output callback failed',cause);}});}
 };}
 const kind=row=>{const t=d.types[row];check(t,'unknown descriptor row');return t.primitive===6||t.rowKind>=2?1:t.owned?2:0;};
 const child=(row,field)=>{const t=d.types[row];check(t&&t.primitive===0&&field<t.children.length,'invalid declaration path');return t.children[field];};
 function ready(){check(state==='ready'&&!busy&&!octetBusy,'resource runtime disposed or reentered');}
 function charge(n){const admitted=n<=work&&n<=LIMITS.callWork-callWork;work=Math.max(0,work-n);callWork+=n;limit(admitted,'ownership work budget exhausted');}
 function reserve(n){scratch+=n;limit(scratch<=maxTransactionBytes,'staging scratch budget exhausted');if(failAt===reservations++)fault('R105','injected preflight allocation failure');}
 function issue(sequence,root){limit(sequence<=sequenceCeiling,'ownership token identifiers exhausted');return (root?TAG:0n)|(owner<<31n)|sequence;}
 function tokenSequence(token,root){check(typeof token==='bigint'&&token>0n&&token<(1n<<63n)&&!!(token&TAG)===root,'invalid token domain');check(((token&~TAG)>>31n)===owner,'foreign instance token');const seq=token&SEQUENCE;check(seq>0n&&seq<(root?rootSequence:leafSequence),'unissued token');return Number(seq);}
 function indexHash(sequence){return Math.imul(sequence,0x9e3779b1)&indexMask;}
 function indexProbe(){if(busy)charge(1);else if(octetBusy&&!octetCleanup)chargeOctets(1);}
 function indexedLeaf(token,conditional=false){const sequence=tokenSequence(token,false);let at=indexHash(sequence);
  for(let probes=0;probes<indexCapacity;probes++){indexProbe();const key=leafIndexSequences[at];if(key===sequence){const value=leaves[leafIndexSlots[at]];check(value?.token===token,'invalid leaf index membership');return value;}if(key===0){if(conditional)return null;fault('R106','retired buffer token');}at=(at+1)&indexMask;}
  if(conditional)return null;fault('R106','retired buffer token');
 }
 function leaf(token){return indexedLeaf(token);}
 // Linear probing at <=50% live load; backward-shift deletion avoids tombstone
 // accumulation. Every examined bucket is charged during transaction preflight.
 function stageLeafIndex(changes){const buckets=new Map();
  const keyAt=i=>buckets.has(i)?buckets.get(i).sequence:leafIndexSequences[i];
  const slotAt=i=>buckets.has(i)?buckets.get(i).slot:leafIndexSlots[i];
  function put(i,sequence,slot){if((busy||octetBusy)&&!buckets.has(i))reserve(12);buckets.set(i,{sequence,slot});}
  function remove(sequence){let at=indexHash(sequence);for(let n=0;n<indexCapacity;n++){indexProbe();const key=keyAt(at);check(key!==0,'missing leaf index removal');if(key===sequence)break;at=(at+1)&indexMask;if(n===indexCapacity-1)fault('R106','invalid leaf index');}
   let hole=at,next=(at+1)&indexMask;for(let n=0;n<indexCapacity;n++){indexProbe();const key=keyAt(next);if(key===0){put(hole,0,0);return;}const home=indexHash(key);if(((hole-home)&indexMask)<((next-home)&indexMask)){put(hole,key,slotAt(next));hole=next;}next=(next+1)&indexMask;}fault('R106','invalid full leaf index');
  }
  function insert(sequence,slot){let at=indexHash(sequence);for(let n=0;n<indexCapacity;n++){indexProbe();const key=keyAt(at);check(key!==sequence,'duplicate leaf index token');if(key===0){put(at,sequence,slot);return;}at=(at+1)&indexMask;}fault('R105','leaf index capacity exhausted');}
  for(let i=0;i<changes.length;i++){const slot=changes[i][0],next=changes[i][1],old=leaves[slot];if(old&&old.token!==next?.token)remove(Number(old.token&SEQUENCE));}
  for(let i=0;i<changes.length;i++){const slot=changes[i][0],next=changes[i][1],old=leaves[slot];if(next&&old?.token!==next.token)insert(Number(next.token&SEQUENCE),slot);}
  if(busy||octetBusy)reserve(buckets.size*16);return Array.from(buckets);
 }
 function publishLeafIndex(plan){for(let i=0;i<plan.length;i++){const at=plan[i][0],bucket=plan[i][1];leafIndexSequences[at]=bucket.sequence;leafIndexSlots[at]=bucket.slot;}}
 function root(token,row,revision){const seq=tokenSequence(token,true),slot=historySlots[seq-1];check(historyTypes[seq-1]===row,'wrong root descriptor');const r=roots[slot];check(r?.token===token&&r.revision===revision&&r.descriptor===row,'retired root or stale revision');return r;}
 function facts(r,path,subtree){charge(r.facts.length*(path.length+1));for(const f of r.facts){charge(f.path.length);check(!(prefix(f.path,path)||(subtree&&prefix(path,f.path)))||(f.present&&f.readable),'absent or unreadable path');}}
 function chain(r){let depth=0;while(r.parent!==null){charge(1);check(++depth<=256,'cyclic membership');const p=roots[r.parent];check(p&&p.children.get(r.field)?.slot===r.slot&&p.children.get(r.field)?.kind===2,'invalid parent association');facts(p,[r.field],false);r=p;}}
 function observe(bytes){if(!observeReleases)return;if(traceCount===trace.length){traceTruncated=true;return;}trace[traceCount++]=bytes;}
 function decode(pointer,length){
  check(Number.isInteger(pointer)&&pointer>=0&&pointer<=0xffffffff&&pointer%8===0,'invalid scratch pointer');check(typeof length==='bigint'&&length>=128n&&length<=BigInt(maxTransactionBytes),'invalid transaction length');
  const m=memory();check(m instanceof WebAssembly.Memory&&!(typeof SharedArrayBuffer!=='undefined'&&m.buffer instanceof SharedArrayBuffer),'invalid private memory');const backing=m.buffer,n=Number(length);check(pointer<=backing.byteLength&&n<=backing.byteLength-pointer,'scratch outside memory');charge(n);reserve(16);
  const v=new DataView(backing,pointer,n),u=at=>v.getUint32(at,true),q=at=>v.getBigUint64(at,true);
  check(u(0)===0x3258504b&&v.getUint16(4,true)===2&&u(8)===n,'invalid transaction header');
  for(const [a,b] of [[12,16],[68,128]])for(let i=a;i<b;i++)check(v.getUint8(i)===0,'nonzero reserved/output byte');
  const opcode=v.getUint16(6,true),pc=u(52),oc=u(60),capacity=u(28);check(opcode>=1&&opcode<=8&&q(16)===1n,'invalid opcode/context');limit(pc<=256&&oc<=65536&&capacity<=8192,'invalid transaction count');
  const pr=span(u(48),pc,4,4,n,128),or=span(u(56),oc,24,8,n,128),rr=span(u(64),capacity,32,8,n,128);sections(n,128,[pr,or,rr]);
  const claimed=[pr,or,rr].filter(r=>r[0]!==r[1]).sort((a,b)=>a[0]-b[0]);let unclaimed=128;for(const range of claimed){for(let i=unclaimed;i<range[0];i++)check(v.getUint8(i)===0,'nonzero scratch padding');unclaimed=range[1];}for(let i=unclaimed;i<n;i++)check(v.getUint8(i)===0,'nonzero scratch padding');
  reserve(pc*4+oc*24);const path=new Array(pc),operands=new Array(oc);for(let i=0;i<pc;i++)path[i]=u(pr[0]+i*4);
  for(let i=0;i<oc;i++){const at=or[0]+i*24,o={kind:u(at),descriptor:u(at+4),token:q(at+8),revision:q(at+16)};check(o.kind<=2&&(o.kind!==0||(o.token===0n&&o.revision===0n))&&(o.kind!==1||o.revision===0n),'invalid operand row');operands[i]=o;}
  return {opcode,descriptor:u(24),token:q(32),revision:q(40),path,operands,capacity,result:rr[0],view:v};
 }
 function transaction(pointer,length){
  ready();busy=true;callWork=0;scratch=0;
  try{
   charge(1);const req=decode(pointer,length);check(kind(req.descriptor)===2,'target must be owning record');
   if(borrowState?.access){
    req.token=BigInt.asIntN(64,req.token);
    req.viewAuthority=req.token<0n?req.token:null;
    check(req.token>=0n||req.opcode===8||(req.opcode>=2&&req.opcode<=4),'view cannot supply owner transaction authority');
    if(req.token!==0n){
     let retired=false;
     if(req.opcode===7&&req.token>0n){const seq=tokenSequence(req.token,true);check(historyTypes[seq-1]===req.descriptor,'retired descriptor mismatch');retired=roots[historySlots[seq-1]]?.token!==req.token;}
     if(!retired)req.token=borrowState.access(req.token,req.path,req.opcode!==8);
    }
    for(const operand of req.operands){check(BigInt.asIntN(64,operand.token)>=0n,'view cannot be consumed');if(operand.token!==0n)borrowState.checkMutation(operand.token);}
   }
   const op=req.opcode;
   if(op===1&&records)check(records.reserved(freeRootSlots[freeRootCount-1],req.descriptor),'record storage was not reserved before ownership publication');
   if(op>=6)check(req.capacity===0,'read/drop cannot return rows');
   if(op===8){check(req.operands.length===0,'access operands forbidden');const r=root(req.token,req.descriptor,req.revision);chain(r);const target=targetPath(r,req.path);facts(target.root,target.path,true);if(kind(target.descriptor)===2){const top=req.path.length?member(target.root,target.path.at(-1),2):r;complete(top);}write(req,req.token,req.revision,0n,0n,[]);return;}
   if(op===7){check(req.path.length===0&&req.operands.length===0&&req.revision>0n,'invalid conditional drop shape');const seq=tokenSequence(req.token,true);check(historyTypes[seq-1]===req.descriptor,'retired descriptor mismatch');if(roots[historySlots[seq-1]]?.token!==req.token)return;}
   reserve(128);const changedRoots=new Map(),changedLeaves=new Map(),rows=[],destroyed=[],newHistory=[];let rs=rootSequence,ls=leafSequence,ev=event,bytes=liveBytes,nroots=liveRoots,nleaves=liveLeaves;
   function stagedRoot(slot){return changedRoots.has(slot)?changedRoots.get(slot):roots[slot];}
   function stagedLeaf(slot){return changedLeaves.has(slot)?changedLeaves.get(slot):leaves[slot];}
   function mutate(m){const map=m.kind===2?changedRoots:changedLeaves;if(!map.has(m.slot)){charge(1+(m.facts?.length??0)+(m.children?.size??0));if(m.kind===2)for(const fact of m.facts)charge(fact.path.length);reserve(m.kind===2?64+m.facts.reduce((n,f)=>n+16+4*f.path.length,0)+m.children.size*16:32);map.set(m.slot,m.kind===2?{...m,facts:m.facts.map(f=>({...f,path:f.path.slice()})),children:new Map(m.children)}:{...m});}return map.get(m.slot);}
   function nextEvent(){limit(ev<eventCeiling,'ownership event exhausted');return ev++;}
   function renew(members,newEvent){for(const m of members){const n=mutate(m),old=n.token;n.token=issue(n.kind===2?rs++:ls++,n.kind===2);n.event=newEvent;if(n.kind===2){limit(n.revision<revisionCeiling,'revision exhausted');n.revision++;newHistory.push({slot:n.slot,descriptor:n.descriptor});}reserve(32);rows.push({kind:n.kind,descriptor:n.descriptor,old,new:n.token,revision:n.kind===2?n.revision:0n});}}
   function attach(m,parent,field){const n=mutate(m);n.parent=parent;n.field=field;}
   function destroy(members){for(let i=members.length-1;i>=0;i--){const m=members[i];reserve(8);destroyed.push(m);if(m.kind===2){changedRoots.set(m.slot,null);nroots--;}else{changedLeaves.set(m.slot,null);bytes-=m.values.byteLength;nleaves--;}}}
   const seen=new Set();
   function operand(o,row){charge(1);check(o.descriptor===row&&o.kind===kind(row),'operand descriptor/kind mismatch');if(o.kind===0)return null;let m=o.kind===2?root(o.token,row,o.revision):leaf(o.token);check(m.parent===null&&!seen.has(m),'attached or duplicate operand');seen.add(m);if(o.kind===2)complete(m);else check(m.descriptor===row,'physical leaf family mismatch');return m;}
   let outToken=req.token,outRevision=req.revision,extracted=0n,extractedRevision=0n;
   if(op===1){
    check(req.token===0n&&req.revision===0n&&req.path.length===0&&req.operands.length===d.types[req.descriptor].children.length,'invalid create shape');limit(nroots<maxRoots,'root capacity exhausted');
    charge(1);const slot=freeRootSlots[freeRootCount-1];check(stagedRoot(slot)===null,'invalid free root slot');reserve(64);const incoming=[];
    for(let i=0;i<req.operands.length;i++){const m=operand(req.operands[i],child(req.descriptor,i));if(m){const members=subtree(m,false);incoming.push({m,field:i,members});}}
    const e=nextEvent(),r={kind:2,slot,token:issue(rs++,true),revision:1n,descriptor:req.descriptor,event:e,parent:null,field:0,facts:[],children:new Map()};newHistory.push({slot,descriptor:r.descriptor});changedRoots.set(slot,r);nroots++;
    for(const entry of incoming){attach(entry.m,slot,entry.field);r.children.set(entry.field,{kind:entry.m.kind,slot:entry.m.slot});renew(entry.members,e);}outToken=r.token;outRevision=1n;
   }else{
    const r=root(req.token,req.descriptor,req.revision);chain(r);check(r.parent===null||(req.viewAuthority!==null&&req.viewAuthority!==undefined&&op>=2&&op<=4),'attached root cannot be consumed');seen.add(r);
    if(op>=2&&op<=4){
     check(req.path.length>0&&req.operands.length===(op===2?0:1),'invalid mutation shape');const t=targetPath(r,req.path);
     if(op===3){charge(t.root.facts.length*(t.path.length+1));check(t.root.facts.some(f=>!f.present&&prefix(f.path,t.path)&&f.path.length===t.path.length),'init requires exact absence');}else facts(t.root,t.path,true);
     const selectedKind=kind(t.descriptor),field=t.path.at(-1),old=op!==3&&selectedKind!==0?subtree(member(t.root,field,selectedKind),false):[];
     let incoming=null,incomingMembers=[];if(op!==2){incoming=operand(req.operands[0],t.descriptor);if(incoming)incomingMembers=subtree(incoming,false);}
     for(const a of t.ancestors){const n=mutate(a);limit(n.revision<revisionCeiling,'revision exhausted');n.revision++;if(a!==r){reserve(32);rows.push({kind:2,descriptor:n.descriptor,old:n.token,new:n.token,revision:n.revision});}}
     const parent=mutate(t.root);charge(parent.facts.length*(t.path.length+1));parent.facts=parent.facts.filter(f=>!prefix(t.path,f.path));
     if(op===2){if(old.length){const e=nextEvent();renew(old,e);attach(old[0],null,0);const top=old[0].kind===2?stagedRoot(old[0].slot):stagedLeaf(old[0].slot);extracted=top.token;extractedRevision=top.kind===2?top.revision:0n;parent.children.delete(field);}reserve(16+t.path.length*4);parent.facts.push({path:t.path.slice(),present:false,readable:false});}
     else{if(incoming){attach(incoming,parent.slot,field);parent.children.set(field,{kind:incoming.kind,slot:incoming.slot});renew(incomingMembers,r.event);}if(op===4)destroy(old);}
     outRevision=stagedRoot(r.slot).revision;
    }else{
     check(req.path.length===0&&req.operands.length===0,'invalid whole operation shape');const members=subtree(r,false);
     if(op===5){renew(members,nextEvent());outToken=stagedRoot(r.slot).token;outRevision=stagedRoot(r.slot).revision;}else if(op===6||op===7){destroy(members);outToken=0n;outRevision=0n;}else fault('R106','unsupported opcode');
    }
   }
   limit(rows.length<=req.capacity,'insufficient result capacity');limit(rs-1n<=BigInt(historyCapacity),'issued root metadata exhausted');
   let factsBytes=0;
   // Incremental accounting: changed roots only; the immutable descriptor DAG is not unfolded.
   for(const [slot,n] of changedRoots){const old=roots[slot];const size=r=>{if(!r)return 0;charge(r.facts.length+r.children.size);let bytes=r.children.size*16;for(const f of r.facts){charge(f.path.length);bytes+=16+4*f.path.length;}return bytes;};factsBytes+=size(n)-size(old);}
   const nextMetadata=metadataBytes+factsBytes+newHistory.length*8;limit(nextMetadata<=maxMetadataBytes,'retained metadata exhausted');
   charge(newHistory.length+changedRoots.size+changedLeaves.size+rows.length+destroyed.length);reserve(newHistory.length*8+(changedRoots.size+changedLeaves.size)*16);const rootChanges=Array.from(changedRoots),leafChanges=Array.from(changedLeaves),indexPlan=stageLeafIndex(leafChanges);const view=req.view;check(view.buffer===memory().buffer,'scratch memory changed during preflight');
   if(borrowState)for(const [slot,next] of leafChanges){const old=leaves[slot];if(old&&(next===null||next.token!==old.token||next.descriptor!==old.descriptor))borrowState.checkMutation(old.token,req.viewAuthority);}
   let recordReceipt;
   if(records&&op>=1&&op<=5){const target=op===1?stagedRoot(freeRootSlots[freeRootCount-1]):stagedRoot(root(req.token,req.descriptor,req.revision).slot);recordReceipt=records.preparePublication(target.slot,req.viewAuthority??outToken,req.descriptor,req.path);}
   // Publication performs only bounded assignments into reserved tables/scratch.
   write(req,req.viewAuthority??outToken,outRevision,extracted,extractedRevision,rows);
   publishLeafIndex(indexPlan);
   let rootFree=freeRootCount-(op===1?1:0),leafFree=freeLeafCount;for(let i=0;i<destroyed.length;i++){const m=destroyed[i];if(m.kind===2)freeRootSlots[rootFree++]=m.slot;else freeLeafSlots[leafFree++]=m.slot;}freeRootCount=rootFree;freeLeafCount=leafFree;
   for(let i=0;i<rootChanges.length;i++)roots[rootChanges[i][0]]=rootChanges[i][1];for(let i=0;i<leafChanges.length;i++)leaves[leafChanges[i][0]]=leafChanges[i][1];
   let hi=Number(rootSequence-1n);for(let i=0;i<newHistory.length;i++){const h=newHistory[i];historySlots[hi]=h.slot;historyTypes[hi++]=h.descriptor;}
   rootSequence=rs;leafSequence=ls;event=ev;liveBytes=bytes;liveRoots=nroots;liveLeaves=nleaves;metadataBytes=nextMetadata;
   if(records){for(let i=0;i<destroyed.length;i++)if(destroyed[i].kind===2)records.retire(destroyed[i].slot);if(recordReceipt)records.publication(recordReceipt);}
   for(let i=0;i<destroyed.length;i++){const m=destroyed[i];if(m.kind===1)observe(m.values.byteLength);}
  }catch(cause){if(cause?.code==='R105'||cause?.code==='R106')throw cause;fault('R105','partial ownership preflight allocation failed',cause);}finally{busy=false;}
 }
 function member(r,field,k){charge(1);const ref=r.children.get(field);check(ref&&ref.kind===k,'missing membership');const m=k===2?roots[ref.slot]:leaves[ref.slot];check(m&&m.parent===r.slot&&m.field===field,'invalid membership');return m;}
 function targetPath(r,path){chain(r);let row=r.descriptor,relative=[],ancestors=[r];for(let i=0;i<path.length;i++){charge(1);facts(r,relative,false);row=child(row,path[i]);relative.push(path[i]);if(i+1<path.length&&kind(row)===2){facts(r,relative,false);r=member(r,path[i],2);check(r.descriptor===row,'child descriptor mismatch');ancestors.push(r);relative=[];}}return {root:r,path:relative,descriptor:row,ancestors};}
 function subtree(top,requireComplete){const out=[];function visit(m,depth){charge(1);check(depth<=256,'deep membership');limit(out.length<8192,'member count exhausted');reserve(8);out.push(m);if(m.kind===1)return;if(requireComplete){check(m.facts.length===0,'incomplete operand');charge(d.types[m.descriptor].children.length);const expected=d.types[m.descriptor].children.filter(row=>kind(row)!==0).length;check(expected===m.children.size,'incomplete membership');}charge(m.children.size);const fields=Array.from(m.children.keys()).sort((a,b)=>{charge(1);return a-b;});reserve(fields.length*4);for(const f of fields){const k=kind(child(m.descriptor,f));check(k!==0,'Copy membership forbidden');if(requireComplete)facts(m,[f],true);else{charge(m.facts.length);for(const fact of m.facts){charge(fact.path.length);check(fact.present||!prefix(fact.path,[f]),'absent member association');}}const c=member(m,f,k);check(c.descriptor===child(m.descriptor,f),'member descriptor mismatch');visit(c,depth+1);}}visit(top,1);return out;}
 function complete(r){function visit(m,depth){charge(1);check(depth<=256&&m.facts.length===0,'incomplete owning record');charge(d.types[m.descriptor].children.length);let expected=0;for(const row of d.types[m.descriptor].children)if(kind(row)!==0)expected++;check(expected===m.children.size,'incomplete membership');for(const [field,ref] of m.children){const c=member(m,field,ref.kind);check(kind(child(m.descriptor,field))===ref.kind&&c.descriptor===child(m.descriptor,field),'invalid member descriptor');if(ref.kind===2)visit(c,depth+1);}}visit(r,1);}
 function write(req,token,revision,extracted,extractedRevision,rows){const v=req.view;v.setBigUint64(72,token,true);v.setBigUint64(80,revision,true);v.setBigUint64(88,extracted,true);v.setBigUint64(96,extractedRevision,true);v.setUint32(104,rows.length,true);for(let i=0;i<rows.length;i++){const r=rows[i],at=req.result+i*32;v.setUint32(at,r.kind,true);v.setUint32(at+4,r.descriptor,true);v.setBigUint64(at+8,r.old,true);v.setBigUint64(at+16,r.new,true);v.setBigUint64(at+24,r.revision,true);}}
 function standalone(token){ready();const b=leaf(token);check(b.parent===null,'attached buffer cannot move/drop');return b;}
 function index(b,i){if(typeof i!=='bigint'||i<0n||i>=BigInt(b.values.length))fault('R005','buffer index out of bounds');return Number(i);}
 function position(b,path){let n=0,m=b;while(m.parent!==null){check(n<256,'invalid terminal membership');path[n++]=m.field;m=roots[m.parent];check(m,'invalid terminal parent');}return n;}
 function later(a,b){if(a.event!==b.event)return a.event>b.event;const na=position(a,pathA),nb=position(b,pathB);for(let i=0;i<Math.min(na,nb);i++){const av=pathA[na-1-i],bv=pathB[nb-1-i];if(av!==bv)return av>bv;}return na>nb;}
 const imports=Object.freeze({
  ...octetImports(),
  khan_partial_owner_txn_v2:transaction,
  ...(records?{khan_returned_record_reserve_v1:records.reserve,khan_returned_record_sync_v1:records.sync}:{}),
  khan_buffer_new(length){ready();limit(typeof length==='bigint'&&length>=0n,'invalid buffer length');limit(length<=BigInt(Math.floor(maxResourceBytes/8))&&Number(length)*8<=availableBytes()&&liveLeaves<maxResourceHandles,'resource capacity exhausted');const slot=freeLeafSlots[freeLeafCount-1];check(leaves[slot]===null,'invalid free leaf slot');const token=issue(leafSequence,false);limit(event<eventCeiling,'event exhausted');let values;try{values=new BigInt64Array(Number(length));}catch(cause){fault('R105','buffer allocation failed',cause);}const next={kind:1,slot,token,descriptor:bufferDescriptor,values,parent:null,field:0,event};let plan;try{plan=stageLeafIndex([[slot,next]]);}catch(cause){if(cause?.code)throw cause;fault('R105','buffer index allocation failed',cause);}publishLeafIndex(plan);leaves[slot]=next;freeLeafCount--;event++;leafSequence++;liveLeaves++;liveBytes+=values.byteLength;return token;},
  khan_buffer_move(token){const b=numeric(standalone(token)),moved=issue(leafSequence,false);limit(event<eventCeiling,'event exhausted');let next,plan;try{next={...b,token:moved,event};plan=stageLeafIndex([[b.slot,next]]);}catch(cause){if(cause?.code)throw cause;fault('R105','buffer move index allocation failed',cause);}publishLeafIndex(plan);leaves[b.slot]=next;event++;leafSequence++;return moved;},
  khan_buffer_len(token){ready();return BigInt(numeric(leaf(token)).values.length);},
  khan_buffer_get(token,i){ready();const b=numeric(leaf(token));return b.values[index(b,i)];},
  khan_buffer_set(token,i,value){ready();const b=numeric(leaf(token));check(typeof value==='bigint'&&value>=-(1n<<63n)&&value<(1n<<63n),'invalid i64 value');b.values[index(b,i)]=value;},
  khan_buffer_drop(token,conditional){ready();check(conditional===0||conditional===1,'invalid conditional drop');const b=indexedLeaf(token,true);if(!b){check(conditional===1,'retired buffer token');return;}numeric(b);check(b.parent===null,'attached buffer cannot drop');let plan;try{plan=stageLeafIndex([[b.slot,null]]);}catch(cause){if(cause?.code)throw cause;fault('R105','buffer drop index allocation failed',cause);}publishLeafIndex(plan);leaves[b.slot]=null;freeLeafSlots[freeLeafCount++]=b.slot;liveBytes-=b.values.byteLength;liveLeaves--;observe(b.values.byteLength);},
 });
 return Object.freeze({imports,
  ...(borrowState?{borrowAuthority:Object.freeze({
   inspect(token,k){return octetCall(()=>{chargeOctets(1);const b=octet(token,k);if(b.parent!==null){callWork=0;const p=roots[b.parent];check(p,'invalid borrowed parent');chain(p);facts(p,[b.field],true);}return b.values;});},
   scan(n){ready();chargeOctets(n);},
   printExtent(token,start,end){return octetCall(()=>{
    const b=octet(token,1);check(start>=0&&end>=start&&end<=b.values.length,'invalid lexical print extent');
    chargeOctets(end-start);
    if(end-start>maxOutputBytes-outputBytes)fault('R104','output byte budget exhausted');
    const text=utf8(b.values.subarray(start,end));outputBytes+=end-start;
    try{output(text);}catch(cause){fault('R104','output callback failed',cause);}
   });},
   footprint(token,initialized=false){
    let member;
    if(token&TAG){const sequence=tokenSequence(token,true),slot=historySlots[sequence-1];member=roots[slot];check(member?.token===token,'stale nominal root');}
    else member=leaf(token);
    const numeric=member.kind===1&&member.descriptor===bufferDescriptor;
    if(initialized&&member.kind===2){callWork=0;complete(member);}
    const path=[];
    while(member.parent!==null){
     check(path.length<256,'returned path depth exhausted');
     path.push(member.field);
     const parent=roots[member.parent];check(parent,'dead returned parent');
     const ref=parent.children.get(member.field);check(ref?.slot===member.slot&&ref.kind===member.kind,'forged returned membership');
     if(initialized){callWork=0;facts(parent,path.slice().reverse(),true);}
     member=parent;
    }
    path.reverse();
    return Object.freeze({root:member.token,path:Object.freeze(path),numeric});
   },
  })}:{}),
  snapshot(){return Object.freeze({state,liveBytes:liveBytes+(records?.liveBytes()??0),liveHandles:liveLeaves,liveRoots,metadataBytes,ownershipWork:work,octetWork,...(records?{recordBytes:records.liveBytes()}: {})});},
  releaseCount(){return traceCount;},releaseBytesAt(i){return Number.isInteger(i)&&i>=0&&i<traceCount?trace[i]:-1;},releaseTruncated(){return traceTruncated;},
  dispose(){if(state==='disposed')return;check(!busy&&!octetBusy,'cannot dispose active resource call');let count=0;for(let i=0;i<leaves.length;i++)if(leaves[i])drain[count++]=i;
   borrowState?.dispose();
   records?.drain();
   // In-place insertion ordering uses only reserved scalar storage and parent slots.
   for(let i=1;i<count;i++){const slot=drain[i];let j=i;while(j>0&&later(leaves[slot],leaves[drain[j-1]])){drain[j]=drain[j-1];j--;}drain[j]=slot;}
   for(let i=0;i<count;i++){const slot=drain[i],b=leaves[slot];observe(b.values.byteLength);leaves[slot]=null;}for(let i=0;i<roots.length;i++)roots[i]=null;liveBytes=0;liveLeaves=0;liveRoots=0;metadataBytes=baseline+Number(rootSequence-1n)*8;state='disposed';},
 });
}
