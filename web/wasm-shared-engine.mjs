import {sharedEnsure as check,freezeShared} from './wasm-shared-contract.mjs';

function extent(memory,address,length,alignment=1){
 check(Number.isInteger(address),'invalid private guest address');address>>>=0;
 check(address!==0&&address%alignment===0&&Number.isSafeInteger(length)&&length>=0&&address+length<=memory.buffer.byteLength,'invalid private guest allocation');
 return address;
}
function scalar(value,type){
 if(type==='i64'){check(typeof value==='bigint'&&value>=-(1n<<63n)&&value<(1n<<63n),'i64 requires in-range BigInt');return value;}
 if(type==='i32'){check(Number.isInteger(value)&&value>=-2147483648&&value<=2147483647,'i32 argument out of range');return value;}
 if(type==='bool'){check(typeof value==='boolean','bool requires boolean');return value;}
 check(typeof value==='number',`${type} requires number`);
 if(type==='f32'){check(!Number.isFinite(value)||Math.abs(value)<=3.4028234663852886e38,'f32 argument out of range');return Math.fround(value);}
 return value;
}
export function sharedArguments(definition,args){
 check(Array.isArray(args)&&args.length===definition.inputs.length,'shared argument count mismatch');
 const result=[];
 for(let i=0;i<args.length;i++){
  const d=Object.getOwnPropertyDescriptor(args,String(i));
  check(d&&Object.hasOwn(d,'value'),'shared arguments must be dense data properties');
  result.push(scalar(d.value,definition.inputs[i]));
 }
 return result;
}
function putCell(view,at,type,value){
 view.setBigUint64(at,0n,true);
 if(type==='i64')view.setBigInt64(at,value,true);
 else if(type==='i32')view.setInt32(at,value,true);
 else if(type==='bool')view.setUint32(at,value?1:0,true);
 else if(type==='f32')view.setFloat32(at,value,true);
 else view.setFloat64(at,value,true);
}
function getCell(view,at,type){
 if(type==='i64')return view.getBigInt64(at,true);
 if(type==='i32')return view.getInt32(at,true);
 if(type==='bool'){const bits=view.getBigUint64(at,true);check(bits===0n||bits===1n,'invalid shared bool result');return bits===1n;}
 return type==='f32'?view.getFloat32(at,true):view.getFloat64(at,true);
}
function reportFrom(memory,address,manifest){
 address=extent(memory,address,64,8);const v=new DataView(memory.buffer,address,64);
 const version=v.getUint32(0,true),status=v.getUint32(4,true),source=v.getUint32(8,true),start=v.getUint32(12,true),end=v.getUint32(16,true),flags=v.getUint32(20,true);
 const offset=v.getBigUint64(24,true),steps=v.getBigUint64(32,true),output=v.getBigUint64(40,true),resources=v.getBigUint64(48,true),owners=v.getUint32(56,true),views=v.getUint32(60,true);
 check(version===1&&(flags&~3)===0&&status<=2147483647,'invalid shared report header');
 check((source===4294967295||source<manifest.sources.length)&&start<=end,'invalid shared source report');
 const limits=manifest.runtime_limits;
 check(steps<=BigInt(limits.max_steps)&&output<=BigInt(limits.max_output_bytes)&&resources<=BigInt(limits.max_resource_bytes)&&owners<=limits.max_resource_handles&&views<=4096,'shared report counters exceed contract');
 return freezeShared({version,status,source,start,end,flags,error_offset:flags&1?offset:null,steps,acknowledged_output_bytes:output,live_resource_bytes:resources,live_owner_count:owners,live_view_count:views});
}
function diagnosticCode(status){return status===204?'R100':status>=201&&status<=203?`TX${status-100}`:`R${String(status).padStart(3,'0')}`;}
export function sharedFailure(message,{report=null,poisoned=false,kind='checked'}={}){
 const error=new Error(message);Object.defineProperties(error,{report:{value:report,enumerable:true},poisoned:{value:poisoned,enumerable:true},kind:{value:kind,enumerable:true},code:{value:report?.status?diagnosticCode(report.status):null,enumerable:true}});return error;
}
export function reportFailure(report,manifest,poisoned=false){
 const source=manifest.sources[report.source];
 return sharedFailure(`${diagnosticCode(report.status)}: checked source failure at ${source?.name??'<runtime>'}:${report.start}-${report.end}${report.error_offset===null?'':` (UTF-8 byte ${report.error_offset})`}`,{report,poisoned});
}
/** Private executor. Its instance, cells and context never cross the public loader boundary. */
export async function createSharedEngine(module,manifest,{memory:importedMemory,write}){
 let instance=null,memory=importedMemory,active=false,disabled=false,poisoned=false,acknowledged=0,outputFailed=false;
 const decoder=new TextDecoder('utf-8',{fatal:true,ignoreBOM:true});
 const expectedBytes=manifest.memory.initial_pages*65536;
 const env={khan_wasm_output_v1(address,length){
  if(!active||disabled||outputFailed)return 104;
  try{
   check(Number.isInteger(length)&&length>=0&&length<=512,'invalid shared output chunk');
   address>>>=0;
   check(memory&&memory.buffer.byteLength===expectedBytes&&address+length<=memory.buffer.byteLength,'invalid shared output extent');
   check(acknowledged+length<=manifest.runtime_limits.max_output_bytes,'shared output quota exhausted');
   const packet=new Uint8Array(length);packet.set(new Uint8Array(memory.buffer,address,length));
   const text=decoder.decode(packet);
   if(write(packet,text)!==0){outputFailed=true;return 104;}
   acknowledged+=length;return 0;
  }catch{outputFailed=true;return 104;}
 }};
 if(importedMemory)env.memory=importedMemory;
 instance=await WebAssembly.instantiate(module,{env});memory=instance.exports.memory;
 check(memory instanceof WebAssembly.Memory&&memory.buffer.byteLength===expectedBytes,'shared instance memory mismatch');
 check((typeof SharedArrayBuffer!=='undefined'&&memory.buffer instanceof SharedArrayBuffer)===manifest.memory.shared,'shared instance memory mode mismatch');
 let ex=instance.exports;
 if(manifest.memory.shared){
  const size=Number(ex.__tls_size.value),align=Number(ex.__tls_align.value);
  check(Number.isInteger(size)&&size>=0&&size<=1048576&&Number.isInteger(align)&&align>0&&align<=65536&&(align&(align-1))===0,'invalid Atomic TLS allocation');
  const stack=extent(memory,ex.khan_wasm_bootstrap_alloc_v1(8388608,16),8388608,16);
  ex.__stack_pointer.value=stack+8388608;
  const tls=extent(memory,ex.khan_wasm_bootstrap_alloc_v1(Math.max(size,1),align),Math.max(size,1),align);
  check(stack+8388608<=tls||tls+Math.max(size,1)<=stack,'overlapping Atomic bootstrap allocations');
  ex.__wasm_init_tls(tls);
 }
 check(ex.khan_wasm_bootstrap_status_v1()===0,'shared runtime bootstrap failed');
 return Object.freeze({
  execute(name,args){
   check(!disabled&&!poisoned&&!active,'private shared executor is unavailable');
   const f=manifest.functions[name];check(f,'unknown shared source function');
   active=true;acknowledged=0;outputFailed=false;
   let context=0,report=null,result,entryStatus=0,finishStatus=0,dropStatus=0;
   try{
    const limits=manifest.runtime_limits;
    context=ex.khan_wasm_context_new_v1(BigInt(limits.max_steps),limits.max_call_depth,limits.max_resource_bytes,limits.max_resource_handles,limits.max_output_bytes,f.inputs.length,f.outputs.length)>>>0;
    if(context===0){const status=ex.khan_wasm_bootstrap_status_v1();check(Number.isInteger(status)&&status>0,'context creation failed without bootstrap status');poisoned=status===125||status===126;throw sharedFailure(`R${String(status).padStart(3,'0')}: shared context creation failed`,{poisoned});}
    const inputs=ex.khan_wasm_context_inputs_v1(context)>>>0,outputs=ex.khan_wasm_context_outputs_v1(context)>>>0;
    if(f.inputs.length)extent(memory,inputs,f.inputs.length*8,8);
    if(f.outputs.length)extent(memory,outputs,8,8);
    if(f.inputs.length&&f.outputs.length)check(inputs+f.inputs.length*8<=outputs||outputs+8<=inputs,'overlapping shared scalar cells');
    const view=new DataView(memory.buffer);
    for(let i=0;i<f.inputs.length;i++)putCell(view,inputs+i*8,f.inputs[i],args[i]);
    entryStatus=ex[f.export](context,inputs,outputs);
    check(Number.isInteger(entryStatus)&&entryStatus>=0,'invalid shared entry status');
    if(entryStatus!==0)report=reportFrom(memory,ex.khan_wasm_context_report_v1(context),manifest);
    const firstReport=report;
    finishStatus=ex.khan_wasm_context_finish_v1(context);
    check(Number.isInteger(finishStatus)&&finishStatus>=0,'invalid shared finish status');
    report=reportFrom(memory,ex.khan_wasm_context_report_v1(context),manifest);
    poisoned=entryStatus===125||entryStatus===126||finishStatus===125||finishStatus===126||report.status===125||report.status===126||(report.flags&2)!==0;
    check(report.acknowledged_output_bytes===BigInt(acknowledged),'shared output acknowledgement mismatch');
    check((entryStatus===0&&finishStatus===0)===(report.status===0),'shared final status/report mismatch');
    if(entryStatus!==0)check(report.status===entryStatus,'shared first diagnostic was replaced');
    if(firstReport)check(firstReport.status===report.status&&firstReport.source===report.source&&firstReport.start===report.start&&firstReport.end===report.end&&firstReport.error_offset===report.error_offset,'shared first diagnostic location was replaced');
    if(outputFailed)check(report.status!==0,'shared output failure was ignored');
    if(!poisoned)check(report.live_resource_bytes===0n&&report.live_owner_count===0&&report.live_view_count===0,'shared finish left live resources');
    if(report.status===0&&f.outputs.length)result=getCell(new DataView(memory.buffer),outputs,f.outputs[0]);
    dropStatus=ex.khan_wasm_context_drop_v1(context);context=0;
    if(dropStatus!==0)poisoned=true;
    if(report.status!==0)throw reportFailure(report,manifest,poisoned);
    if(poisoned)throw sharedFailure('shared cleanup failed',{report,poisoned:true});
    return Object.freeze({result,report});
   }catch(error){
    if(error?.kind==='checked')throw error;
    // An engine trap or malformed private ABI is not a source diagnostic. Do not reenter corrupted Rust state.
    poisoned=true;
    const primary=report?.status?`${diagnosticCode(report.status)}: `:entryStatus?`${diagnosticCode(entryStatus)}: `:'';
    throw sharedFailure(`${primary}shared engine failure: ${error?.message??String(error)}`,{report,poisoned:true,kind:error instanceof WebAssembly.RuntimeError?'engine-trap':'engine'});
   }finally{
    // No guessed cleanup after traps. A non-dropped context remains charged until quiescence.
    active=false;
   }
  },
  disable(){check(!active,'cannot quiesce executing shared engine');disabled=true;ex=null;instance=null;memory=null;importedMemory=null;delete env.memory;},
 });
}
