import {allocateOwner} from './owner-namespace.mjs';
import {createOctetBufferRuntime,OCTET_IMPORT_SIGNATURES} from './octet-buffer-runtime.mjs';
const signature=(inputs,outputs=[])=>Object.freeze({inputs:Object.freeze(inputs),outputs:Object.freeze(outputs)});
export const RETURNED_IMPORT_SIGNATURES=Object.freeze({...OCTET_IMPORT_SIGNATURES,
 khan_returned_tick_v1:signature([]),khan_returned_enter_v1:signature([]),khan_returned_leave_v1:signature([]),
 khan_returned_adopt_v1:signature([0x7e]),
 khan_returned_record_reserve_v1:signature([0x7f]),khan_returned_record_sync_v1:signature([0x7f,0x7e,0x7f,0x7f]),
 khan_octets_view_begin_v1:signature([0x7e,0x7f,0x7e,0x7e],[0x7e]),khan_octets_view_end_v1:signature([0x7e]),
 khan_returned_borrow_v1:signature([0x7e,0x7e,0x7f],[0x7e]),
 khan_returned_move_v1:signature([0x7e,0x7f],[0x7e]),
 khan_returned_end_v1:signature([0x7e,0x7f]),
 khan_returned_handoff_v2:signature([0x7f,0x7e])});
function fault(code,message){throw Object.assign(new Error(`${code}: ${message}`),{code});}
function check(ok,message){if(!ok)fault('R106',message);}
const prefix=(a,b)=>a.length<=b.length&&a.every((v,i)=>v===b[i]);
const contains=(a,b)=>a.root===b.root&&prefix(a.path,b.path);
const overlaps=(a,b)=>contains(a,b)||contains(b,a);
/** Private returned-loans-wasm-v2 authority. Never expose imports, tokens or memory to guest consumers. */
export function createReturnedBufferRuntime(options={}){
 const {maxViews=1024,maxViewWork=8388608,memory}=options;
 check(Number.isSafeInteger(maxViews)&&maxViews>0&&maxViews<=1024,'invalid returned view ceiling');
 check(Number.isSafeInteger(maxViewWork)&&maxViewWork>0&&maxViewWork<=8388608,'invalid returned work ceiling');
 const namespace=allocateOwner(true),views=new Map();
 let sequence=1n,work=maxViewWork,state='ready',instructions=1048576,frames=0;
 function charge(n=1){check(state==='ready','returned runtime disposed');if(!Number.isSafeInteger(n)||n<0||n>work){work=0;fault('R105','returned view work exhausted');}work-=n;}
 function tick(){check(state==='ready','returned runtime disposed');if(instructions===0)fault('R100','instruction budget exhausted');instructions--;}
 function enter(){tick();if(frames===256)fault('R101','frame budget exhausted');frames++;}
 function leave(){check(frames>0,'invalid returned frame exit');frames--;}
 function issued(token){check(typeof token==='bigint'&&token<0n&&token>=-(1n<<63n),'invalid view token domain');const raw=BigInt.asUintN(64,token)&((1n<<63n)-1n);check((raw>>31n)===namespace&&(raw&((1n<<31n)-1n))>0n&&(raw&((1n<<31n)-1n))<sequence,'foreign or unissued view token');}
 function live(token){issued(token);const view=views.get(token);check(view,'retired view token');return view;}
 function authority(token){const view=live(token);check(!view.hidden,'adopted view binding is dead');return view;}
 function target(token){return token<0n?authority(token).target:token;}
 function ancestor(parent,token){for(let depth=0;depth<=256;depth++){if(parent===token)return true;token=live(token).parent;if(token===null)return false;}fault('R105','returned parent depth exhausted');}
 function parentDepth(parent){for(let depth=0;parent!==null;depth++){check(depth<256,'returned parent depth exhausted');parent=live(parent).parent;}}
 let base;
 function access(token,path=[],write=false){
  const authority=token<0n?token:null,origin=target(token),raw=base.borrowAuthority.footprint(origin);
  const footprint={root:raw.root,path:[...raw.path,...path]};check(footprint.path.length<=256,'returned path depth exhausted');
  if(authority!==null){const view=live(authority);check(contains(view.footprint,footprint)&&(!write||view.exclusive),'view permission or path mismatch');}
  for(const [other,view] of views)if(overlaps(view.footprint,footprint)&&(write||view.exclusive))check(authority!==null&&ancestor(other,authority),'suspended returned storage access');
  return origin;
 }
 function disposeViews(){
  while(views.size){let leaf=null;for(const token of views.keys()){let child=false;for(const view of views.values())if(view.parent===token){child=true;break;}if(!child){leaf=token;break;}}check(leaf!==null,'invalid returned parent forest');views.delete(leaf);}
  state='disposed';
 }
 const borrowState={access(token,path,write){charge(views.size*257+path.length+1);return access(token,path,write);},checkMutation(token,authority=null){
  if(authority!==null&&authority!==undefined){const source=base.borrowAuthority.footprint(target(authority)),selected=base.borrowAuthority.footprint(token);check(contains(source,selected),'mutation leaves returned subtree');access(authority,selected.path.slice(source.path.length),true);}
  else access(token,[],true);
 },recordTarget(token){charge(views.size*257+1);check(authority(token).range===undefined,'lexical extent is not a record');return target(token);},dispose:disposeViews};
 base=createOctetBufferRuntime({...options,borrowState,recordStorage:true});
 function candidate(){if(sequence>=(1n<<31n)||views.size>=maxViews)fault('R105','returned control capacity exhausted');return BigInt.asIntN(64,(1n<<63n)|(namespace<<31n)|sequence);}
 function borrow(source,operand,mode){
  charge((views.size+1)*257);check(mode===0||mode===1,'invalid returned permission');
  if(source<0n)check(authority(source).range===undefined,'lexical extents cannot become retained results');
  if(operand<0n)check(authority(operand).range===undefined,'lexical extents cannot become retained results');
  const actual=target(operand),footprint=base.borrowAuthority.footprint(actual,true),sourceFootprint=base.borrowAuthority.footprint(target(source));
  check(contains(sourceFootprint,footprint),'returned projection not rooted in source');
  const parent=source<0n?source:null;
  parentDepth(parent);
  // Access uses the authentic source authority but checks precisely the acquired subtree.
  access(source,footprint.path.slice(sourceFootprint.path.length),mode===1);
  const token=candidate();
  try{views.set(token,{target:actual,footprint,exclusive:mode===1,parent,hidden:false});}catch{fault('R105','returned control reservation failed');}
  sequence++;return token;
 }
 function move(token,mode){
  charge(views.size+1);const view=authority(token);check(view.range===undefined,'lexical extents cannot move');check(mode===0||mode===1,'invalid returned move permission');check(mode===0||view.exclusive,'returned permission escalation');
  for(const other of views.values())check(other.parent!==token,'cannot move returned parent with children');
  // One replacement is allowed at the live ceiling; reservation precedes retirement.
  if(sequence>=(1n<<31n))fault('R105','returned identifiers exhausted');
  const next=BigInt.asIntN(64,(1n<<63n)|(namespace<<31n)|sequence);
  try{views.set(next,{...view,exclusive:mode===1});}catch{fault('R105','returned move reservation failed');}
  views.delete(token);sequence++;return next;
 }
 function end(token,conditional){
  charge(views.size+1);check(conditional===0||conditional===1,'invalid returned end flag');issued(token);
  if(!views.has(token)){check(conditional===1,'retired returned view');return;}
  const current=live(token);if(current.hidden){check(conditional===1,'adopted view binding is dead');return;}
  for(const view of views.values())check(view.parent!==token,'cannot end returned parent with children');
  views.delete(token);reap(current.parent);
 }
 function reap(parent){
  for(let depth=0;parent!==null;depth++){
   check(depth<=256,'hidden parent depth exhausted');const view=live(parent);
   if(!view.hidden)return;
   for(const child of views.values())if(child.parent===parent)return;
   views.delete(parent);parent=view.parent;
  }
 }
 function adopt(token){charge(views.size+1);const view=authority(token);let child=false;for(const next of views.values())if(next.parent===token){child=true;break;}check(child,'adoption requires a genuine child control');view.hidden=true;}
 function handoff(pointer,count){
  charge(views.size*257+1);check(Number.isInteger(pointer)&&pointer>=0&&pointer<=0xffffffff&&pointer%8===0,'invalid handoff scratch pointer');
  check(typeof count==='bigint'&&count>=2n&&count<=262144n,'invalid handoff cell count');
  charge(Number(count));
  const m=memory();check(m instanceof WebAssembly.Memory&&!(typeof SharedArrayBuffer!=='undefined'&&m.buffer instanceof SharedArrayBuffer),'invalid handoff memory');
  const bytes=Number(count)*8;check(pointer<=m.buffer.byteLength&&bytes<=m.buffer.byteLength-pointer,'handoff scratch outside memory');
  const wire=new DataView(m.buffer,pointer,bytes),cell=i=>{check(i>=0&&i<Number(count),'truncated handoff');return wire.getBigInt64(i*8,true);};
  const n=Number(cell(0)),results=Number(cell(1));check(Number.isInteger(n)&&n>=0&&n<=4096&&Number.isInteger(results)&&results>=0&&results<=1024,'invalid handoff inventory');
  const inputs=new Array(n),remove=new Set(),retained=new Map();
  for(let i=0;i<n;i++){const token=cell(i+2);inputs[i]=token;if(token!==0n){const input=authority(token);base.borrowAuthority.footprint(input.target,true);check(input.range===undefined&&!remove.has(token),'invalid or duplicate transient input');remove.add(token);}}
  let at=2+n;
  for(let r=0;r<results;r++){
   const token=cell(at++),ordinal=Number(cell(at++)),mode=Number(cell(at++)),length=Number(cell(at++));
   check(Number.isInteger(ordinal)&&ordinal>=0&&ordinal<n&&(mode===0||mode===1)&&Number.isInteger(length)&&length>=0&&length<=256,'invalid returned relationship');
   const cells=length*2;check(Number.isSafeInteger(cells)&&at<=Number(count)&&cells<=Number(count)-at,'truncated returned path');
   const input=inputs[ordinal],origin=authority(input),view=authority(token),path=origin.footprint.path.slice();
   check(view.range===undefined,'lexical extents cannot escape in handoff');
   for(let j=0;j<length;j++){const tag=cell(at++),field=cell(at++);check(tag===0n,'unsupported returned path tag');check(field>=0n&&field<=0xffffffffn,'invalid returned field step');path.push(Number(field));}
   check(path.length<=256&&view.footprint.root===origin.footprint.root&&path.length===view.footprint.path.length&&prefix(path,view.footprint.path)&&view.exclusive===(mode===1)&&ancestor(input,token),'unauthenticated returned relationship');
   check(!retained.has(token),'duplicate returned result');retained.set(token,origin.parent);
   for(let parent=view.parent,depth=0;parent!==null;depth++){
    check(depth<=256,'handoff parent depth exhausted');remove.add(parent);if(parent===input)break;parent=live(parent).parent;
   }
  }
  check(at===Number(count),'unclaimed handoff cells');
  for(const [token,view] of views){
   if(retained.has(token)){for(const other of retained.keys())if(other!==token){const next=live(other);check(!overlaps(view.footprint,next.footprint)||(!view.exclusive&&!next.exclusive),'overlapping returned results');}}
   else check(view.parent===null||!remove.has(view.parent)||remove.has(token),'unreturned child still depends on transient parent');
  }
  // No allocation, callback or guest execution occurs during commit.
  for(const [token,parent] of retained)live(token).parent=parent;
  for(const token of remove)if(!retained.has(token))views.delete(token);
 }
 function extent(token,kind){
  const origin=access(token),bytes=base.borrowAuthority.inspect(origin,kind),view=token<0n?authority(token):null;
  const [start,end]=view?.range??[0,bytes.length];check(end<=bytes.length,'stale lexical extent');
  check(view?.range===undefined||view.kind===kind,'relabelled lexical extent');
  return {origin,bytes,start,end};
 }
 function rangeBegin(token,kind,start,end){
  charge((views.size+1)*257);check(kind===1||kind===2,'invalid lexical family');
  parentDepth(token<0n?token:null);
  const current=extent(token,kind);check(typeof start==='bigint'&&typeof end==='bigint'&&start>=0n&&end>=start&&end<=BigInt(current.end-current.start),'lexical bounds failure');
  const a=current.start+Number(start),z=current.start+Number(end);
  if(kind===1)check((a===current.bytes.length||(current.bytes[a]&192)!==128)&&(z===current.bytes.length||(current.bytes[z]&192)!==128),'text range splits Unicode scalar');
  const next=candidate(),footprint=base.borrowAuthority.footprint(current.origin,true);
  try{views.set(next,{target:current.origin,footprint,exclusive:false,parent:token<0n?token:null,hidden:false,range:[a,z],kind});}catch{fault('R105','lexical control reservation failed');}
  sequence++;return next;
 }
 function rangeCall(name,token,args){
  const kind=['khan_octets_scalars_v1','khan_octets_scalar_v1','khan_octets_print_v1'].includes(name)?1:args[0];
  const current=extent(token,kind),length=current.end-current.start;
  if(name==='khan_octets_len_v1')return BigInt(length);
  if(name==='khan_octets_byte_v1'){const index=args[1];check(typeof index==='bigint'&&index>=0n&&index<BigInt(length),'lexical byte bounds failure');return BigInt(current.bytes[current.start+Number(index)]);}
  if(name==='khan_octets_copy_v1'){const [start,end]=args.slice(1);check(typeof start==='bigint'&&typeof end==='bigint'&&start>=0n&&end>=start&&end<=BigInt(length),'lexical copy bounds failure');return base.imports.khan_octets_copy_v1(current.origin,kind,BigInt(current.start)+start,BigInt(current.start)+end);}
  if(name==='khan_octets_print_v1')return base.borrowAuthority.printExtent(current.origin,current.start,current.end);
  base.borrowAuthority.scan(length);
  const text=new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(current.bytes.subarray(current.start,current.end));
  if(name==='khan_octets_scalars_v1'){let count=0n;for(const scalar of text)count++;return count;}
  const index=args[0];check(typeof index==='bigint'&&index>=0n,'lexical scalar bounds failure');let at=0n;for(const scalar of text)if(at++===index)return BigInt(scalar.codePointAt(0));fault('R106','lexical scalar bounds failure');
 }
 const imports={...base.imports,khan_returned_tick_v1:tick,khan_returned_enter_v1:enter,khan_returned_leave_v1:leave,khan_returned_borrow_v1:borrow,khan_returned_move_v1:move,khan_returned_end_v1:end,khan_returned_adopt_v1:adopt,khan_returned_handoff_v2:handoff,khan_octets_view_begin_v1:rangeBegin,khan_octets_view_end_v1:token=>{check(authority(token).range!==undefined,'not a lexical extent');end(token,0);}};
 for(const name of ['khan_buffer_len','khan_buffer_get','khan_buffer_set','khan_octets_len_v1','khan_octets_byte_v1','khan_octets_scalars_v1','khan_octets_scalar_v1','khan_octets_copy_v1','khan_octets_print_v1']){
  const call=base.imports[name];imports[name]=(token,...args)=>{charge(views.size*257+1);if(token<0n&&authority(token).range!==undefined){check(name.startsWith('khan_octets_'),'lexical token is not a Buffer');return rangeCall(name,token,args);}return call(access(token,[],name==='khan_buffer_set'),...args);};
 }
 for(const name of ['khan_buffer_move','khan_buffer_drop','khan_octets_move_v1','khan_octets_drop_v1','khan_octets_convert_v1']){
  const call=base.imports[name];imports[name]=(token,...args)=>{charge(views.size*257+1);check(typeof token==='bigint'&&token>0n,'view cannot supply owner authority');
   const conditional=name==='khan_buffer_drop'?args[0]:name==='khan_octets_drop_v1'?args[1]:0;
   if(conditional===1){try{base.borrowAuthority.footprint(token);}catch{return call(token,...args);}}
   access(token,[],true);return call(token,...args);};
 }
 return Object.freeze({imports:Object.freeze(imports),snapshot(){return Object.freeze({...base.snapshot(),liveViews:views.size,viewWork:work});},releaseCount:base.releaseCount,releaseBytesAt:base.releaseBytesAt,releaseTruncated:base.releaseTruncated,dispose:base.dispose});
}
