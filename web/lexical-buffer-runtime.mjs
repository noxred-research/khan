import {createOctetBufferRuntime,OCTET_IMPORT_SIGNATURES} from './octet-buffer-runtime.mjs';
import {allocateOwner} from './owner-namespace.mjs';
const signature=(inputs,outputs=[])=>Object.freeze({inputs:Object.freeze(inputs),outputs:Object.freeze(outputs)});
const renamed={};
for(const [name,value] of Object.entries(OCTET_IMPORT_SIGNATURES)){
 const match=/^khan_octets_(len|byte|scalars|scalar|copy|print)_v1$/.exec(name);
 renamed[match?`khan_octets_view_${match[1]}_v1`:name]=value;
}
export const LEXICAL_IMPORT_SIGNATURES=Object.freeze({...renamed,
 khan_views_tick_v1:signature([]),khan_views_enter_v1:signature([]),khan_views_leave_v1:signature([]),
 khan_octets_view_begin_v1:signature([0x7e,0x7f,0x7e,0x7e],[0x7e]),
 khan_octets_view_end_v1:signature([0x7e])});
function fault(code,message){throw Object.assign(new Error(`${code}: ${message}`),{code});}
function check(ok,message){if(!ok)fault('R106',message);}
/** Separate lexical authority. Tokens never enter the owning transaction issuer. */
export function createLexicalBufferRuntime(options={}){
 const {maxViews=1024,maxViewWork=262144,output,maxOutputBytes=1048576}=options;
 check(Number.isSafeInteger(maxViews)&&maxViews>0&&maxViews<=1024,'invalid lexical view ceiling');
 check(Number.isSafeInteger(maxViewWork)&&maxViewWork>=0&&maxViewWork<=262144,'invalid lexical work ceiling');
 check(typeof output==='function','explicit lexical output authority required');
 const namespace=allocateOwner(true),views=new Map(),loans=new Map(),frames=[];
 let sequence=1n,work=maxViewWork,outputBytes=0,state='ready';
 function ready(){check(state==='ready','lexical runtime disposed');}
 function charge(n=1){ready();if(!Number.isSafeInteger(n)||n<0||n>work){work=0;fault('R100','lexical view work budget exhausted');}work-=n;}
 const borrowState={
  checkMutation(token){check(!loans.has(token),'borrowed origin cannot move, convert or drop');},
  dispose(){views.clear();loans.clear();frames.length=0;state='disposed';}
 };
 const base=createOctetBufferRuntime({...options,borrowState});
 function view(token){
  check(typeof token==='bigint'&&token<0n&&token>=-(1n<<63n),'invalid view token domain');
  const raw=BigInt.asUintN(64,token);
  check(((raw&((1n<<63n)-1n))>>31n)===namespace,'foreign view token');
  const v=views.get(token);check(v,'stale or forged view token');return v;
 }
 function extent(token,k){
  ready();check(k===1||k===2,'invalid view family');
  if(typeof token==='bigint'&&token<0n){
   const v=view(token);check(v.kind===k,'relabelled view family');
   const bytes=base.borrowAuthority.inspect(v.origin,k);
   check(v.end<=bytes.length,'stale view extent');
   if(v.parent!==null)view(v.parent);
   return {bytes,start:v.start,end:v.end,origin:v.origin,parent:token};
  }
  const bytes=base.borrowAuthority.inspect(token,k);
  return {bytes,start:0,end:bytes.length,origin:token,parent:null};
 }
 function index(value){if(typeof value!=='bigint'||value<0n||value>16777216n)fault('TX101','negative or oversized view index');return Number(value);}
 function bounds(e,start,end,k){const a=index(start),z=index(end);if(z<a||z>e.end-e.start)fault('TX101','view byte range out of bounds');const first=e.start+a,last=e.start+z;
  if(k===1&&((first<e.bytes.length&&(e.bytes[first]&192)===128)||(last<e.bytes.length&&(e.bytes[last]&192)===128)))fault('TX103','text view splits a Unicode scalar');
  return [first,last];
 }
 function scalars(e,selected){charge(e.end-e.start);let n=0;for(let i=e.start;i<e.end;){const a=e.bytes[i++];let cp=a;if(a>=240){cp=(a&7)<<18|(e.bytes[i++]&63)<<12|(e.bytes[i++]&63)<<6|e.bytes[i++]&63;}else if(a>=224){cp=(a&15)<<12|(e.bytes[i++]&63)<<6|e.bytes[i++]&63;}else if(a>=192){cp=(a&31)<<6|e.bytes[i++]&63;}if(selected===n)return BigInt(cp);n++;}if(selected!==undefined)fault('TX101','view scalar index out of bounds');return BigInt(n);}
 const imports={...base.imports};
 for(const name of ['len','byte','scalars','scalar','copy','print'])delete imports[`khan_octets_${name}_v1`];
 Object.assign(imports,{
  khan_views_tick_v1(){charge();},
  khan_views_enter_v1(){ready();if(frames.length>=256)fault('R101','lexical call depth exhausted');frames.push(views.size);},
  khan_views_leave_v1(){ready();check(frames.length>0&&frames.at(-1)===views.size,'view escaped call frame');frames.pop();},
  khan_octets_view_begin_v1(token,k,start,end){charge();const e=extent(token,k),[a,z]=bounds(e,start,end,k);if(views.size>=maxViews||sequence>0x7fffffffn)fault('R105','lexical view capacity exhausted');
   const issued=BigInt.asIntN(64,(1n<<63n)|(namespace<<31n)|sequence);
   const v={origin:e.origin,parent:e.parent,start:a,end:z,kind:k,children:0};
   views.set(issued,v);loans.set(e.origin,(loans.get(e.origin)??0)+1);if(e.parent!==null)view(e.parent).children++;sequence++;return issued;
  },
  khan_octets_view_end_v1(token){ready();const v=view(token);check(v.children===0,'child view must end first');base.borrowAuthority.inspect(v.origin,v.kind);if(v.parent!==null)view(v.parent).children--;const count=loans.get(v.origin);check(count>0,'invalid origin lease');if(count===1)loans.delete(v.origin);else loans.set(v.origin,count-1);views.delete(token);},
  khan_octets_view_len_v1(token,k){charge();const e=extent(token,k);return BigInt(e.end-e.start);},
  khan_octets_view_byte_v1(token,k,at){charge();const e=extent(token,k),i=index(at);if(i>=e.end-e.start)fault('TX101','view byte index out of bounds');return BigInt(e.bytes[e.start+i]);},
  khan_octets_view_scalars_v1(token){charge();return scalars(extent(token,1));},
  khan_octets_view_scalar_v1(token,at){charge();return scalars(extent(token,1),index(at));},
  khan_octets_view_copy_v1(token,k,start,end){charge();const e=extent(token,k),[a,z]=bounds(e,start,end,k);charge((z-a)*(k===1?3:1));return base.imports.khan_octets_copy_v1(e.origin,k,BigInt(a),BigInt(z));},
  khan_octets_view_print_v1(token){charge();const e=extent(token,1),n=e.end-e.start;charge(n);if(n>maxOutputBytes-outputBytes)fault('R104','output byte budget exhausted');outputBytes+=n;try{output(new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(e.bytes.subarray(e.start,e.end)));}catch(cause){if(cause?.code)throw cause;fault('R104','output callback failed');}}
 });
 const create=imports.khan_octets_new_wasm_v1;
 imports.khan_octets_new_wasm_v1=(k,p,n)=>{charge(1+(n>>>0)*(k===1?3:1));return create(k,p,n);};
 const move=imports.khan_octets_move_v1;
 imports.khan_octets_move_v1=(...args)=>{charge();return move(...args);};
 const convert=imports.khan_octets_convert_v1;
 imports.khan_octets_convert_v1=(token,k)=>{
  charge();const bytes=base.borrowAuthority.inspect(token,k);borrowState.checkMutation(token);
  if(k===2)charge(bytes.byteLength*2);
  return convert(token,k);
 };
 return Object.freeze({imports:Object.freeze(imports),snapshot(){return Object.freeze({...base.snapshot(),liveViews:views.size,viewWork:work});},
  releaseCount:base.releaseCount,releaseBytesAt:base.releaseBytesAt,releaseTruncated:base.releaseTruncated,dispose:base.dispose});
}
