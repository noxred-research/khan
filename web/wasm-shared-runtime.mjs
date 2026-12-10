import {snapshotSharedManifest,validateSharedManifest,sharedDigest,sharedEnsure as check,freezeShared} from './wasm-shared-contract.mjs';
import {validateSharedDeclarations} from './wasm-binary.mjs';
import {createSharedEngine,sharedArguments,sharedFailure} from './wasm-shared-engine.mjs';

// Uncertain browser termination cannot make a shared reservation reusable.
const quarantinedReservations=new Set();
function synchronousWriter(output,history,limit){
 let acknowledged=0,failed=false;
 return (packet,text)=>{
  if(failed)return 104;
  try{
   check(packet.byteLength<=512&&acknowledged+packet.byteLength<=limit,'shared output quota exhausted');
   check(typeof output==='function','missing shared output authority');
   const result=output(text);
   if(result!==null&&(typeof result==='object'||typeof result==='function')){
    let nativePromise=false;
    try{Promise.prototype.then.call(result,undefined,()=>{});nativePromise=true;}catch{nativePromise=result instanceof Promise;}
    if(nativePromise){
     // Await consumes native rejection even if a callback shadows its public .then property.
     void(async()=>{try{await result;}catch{}})();
     throw Error('shared output callback must be synchronous');
    }
    const then=result.then;
    if(typeof then==='function'){
     // Observe rejected async callbacks, but never acknowledge their output.
     Promise.resolve(result).catch(()=>{});
     throw Error('shared output callback must be synchronous');
    }
   }
   acknowledged+=packet.byteLength;if(packet.byteLength)history.push(text);return 0;
  }catch{failed=true;return 104;}
 };
}
function remoteError(value){return sharedFailure(typeof value?.message==='string'?value.message:'Atomic Worker failure',{kind:value?.kind??'engine',poisoned:value?.poisoned!==false,report:value?.report?freezeShared(value.report):null});}
async function atomicExecutor(bytes,manifest,write,onFailure){
 const node=typeof process!=='undefined'&&process.versions?.node;
 check(typeof SharedArrayBuffer==='function'&&typeof globalThis.Atomics?.wait==='function','Atomic shared-memory support is required');
 if(!node)check(globalThis.crossOriginIsolated===true&&typeof Worker==='function','Atomic browser execution requires cross-origin isolation and Workers');
 let memory=new WebAssembly.Memory({initial:1024,maximum:1024,shared:true});
 check(memory.buffer instanceof SharedArrayBuffer,'Atomic memory must actually be shared');
 const control=new Int32Array(new SharedArrayBuffer(16));
 const WorkerType=node?(await import('node:worker_threads')).Worker:globalThis.Worker;
 let worker;
 try{worker=new WorkerType(new URL('./wasm-shared-worker.mjs',import.meta.url),{type:'module'});}
 catch(error){memory=null;throw error;}
 let nextId=0,pending=null,readyResolve,readyReject,disposeResolve,disposed=false,quiescent=false,exited=false,broken=false,lastSequence=0,timer;
 const ready=new Promise((resolve,reject)=>{readyResolve=resolve;readyReject=reject;});
 const reservation={bytes:67108864,retained:true,quarantined:false};
 function release(){if(quiescent||exited){quarantinedReservations.delete(memory);memory=null;reservation.retained=false;reservation.quarantined=false;}}
 function quarantine(){if(reservation.retained){reservation.quarantined=true;quarantinedReservations.add(memory);}}
 function finishDisposal(){clearTimeout(timer);release();if(!reservation.retained||reservation.quarantined){disposed=true;disposeResolve?.();}}
 function terminateUncertain(){
  if(quiescent||exited){finishDisposal();return;}
  if(node){
   try{
    void worker.terminate().then(()=>{if(!quiescent&&!exited)quarantine();finishDisposal();},()=>{quarantine();finishDisposal();});
   }catch{quarantine();finishDisposal();}
  }else{
   quarantine();try{worker.terminate();}catch{}finishDisposal();
  }
 }
 function fail(error){
  if(broken||disposed)return;broken=true;
  readyReject(error);
  if(pending){pending.reject(error);pending=null;}
  onFailure(error);
 }
 function message(value){
  if(disposed)return;
  try{
   check(value&&typeof value==='object','invalid Atomic Worker response');
   if(value.type==='ready'){check(!broken&&!quiescent,'invalid Atomic readiness');readyResolve();}
   else if(value.type==='output'){
    const packet=value.packet;
    let status=104;
    try{
     check(pending&&!broken&&!quiescent&&Number.isInteger(value.sequence)&&value.sequence===lastSequence+1&&Atomics.load(control,0)===value.sequence,'invalid Atomic output sequence');
     check(packet instanceof Uint8Array&&packet.byteLength<=512,'invalid Atomic output packet');
     const text=new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(packet);
     lastSequence=value.sequence;status=write(packet,text);
    }catch{status=104;}
    // Publish status first, then the matching sequence with release ordering.
    if(Number.isInteger(value.sequence)&&value.sequence>0&&value.sequence<=2147483647){Atomics.store(control,2,status);Atomics.store(control,1,value.sequence);Atomics.notify(control,1);}
   }else if(value.type==='result'||value.type==='failure'){
    check(pending&&pending.id===value.id&&!quiescent,'unmatched Atomic source result');
    const call=pending;pending=null;
    if(value.type==='failure')call.reject(remoteError(value.error));else call.resolve({result:value.result,report:freezeShared(value.report)});
   }else if(value.type==='quiescent'){
    check(!pending,'Atomic quiescence during active source call');quiescent=true;release();
    if(!node){try{worker.terminate();}catch{}}finishDisposal();
   }else if(value.type==='fatal'){fail(remoteError(value.error));}
   else throw Error('unknown Atomic Worker response');
  }catch(error){fail(sharedFailure(error.message,{poisoned:true,kind:'protocol'}));}
 }
 if(node){
  worker.on('message',message);
  worker.on('error',error=>fail(sharedFailure(`Atomic Worker error: ${error.message}`,{poisoned:true,kind:'worker'})));
  worker.on('exit',code=>{
   exited=true;release();
   if(!quiescent)fail(sharedFailure(`Atomic Worker exited without quiescence (${code})`,{poisoned:true,kind:'worker-exit'}));
   finishDisposal();
  });
 }else{
  worker.addEventListener('message',event=>message(event.data));
  worker.addEventListener('error',event=>{fail(sharedFailure(`Atomic Worker error: ${event.message}`,{poisoned:true,kind:'worker'}));terminateUncertain();});
  worker.addEventListener('messageerror',()=>{fail(sharedFailure('Atomic Worker message failure',{poisoned:true,kind:'protocol'}));terminateUncertain();});
 }
 async function dispose(){
  if(disposed)return;
  check(!pending,'cannot dispose executing Atomic Worker');
  if(quiescent||exited){release();disposed=true;return;}
  if(reservation.quarantined){disposed=true;return;}
  const completion=new Promise(resolve=>{disposeResolve=resolve;});
  // A lost acknowledgement is uncertainty, not permission to free a browser reservation.
  timer=setTimeout(terminateUncertain,5000);
  try{worker.postMessage({type:'dispose'});}catch{terminateUncertain();}
  return completion;
 }
 try{worker.postMessage({type:'initialize',bytes,manifest,memory,control:control.buffer});}catch(error){readyReject(error);}
 try{await ready;}catch(error){await dispose();throw error;}
 return Object.freeze({
  execute(name,args){
   check(!broken&&!disposed&&!quiescent&&!exited&&!pending,'Atomic Worker is unavailable');
   const id=++nextId;
   return new Promise((resolve,reject)=>{pending={id,resolve,reject};try{worker.postMessage({type:'call',id,name,args});}catch(error){pending=null;reject(sharedFailure(error.message,{poisoned:true,kind:'worker'}));}});
  },
  dispose,
  reservation(){return Object.freeze({...reservation});},
 });
}

/** Execute authenticated producer packages through a private Rust heap and scalar-only source boundary. */
export async function instantiateSharedPackage(input,bytes,{output}={}){
 const manifest=snapshotSharedManifest(input),atomic=validateSharedManifest(manifest);
 check(bytes instanceof Uint8Array,'invalid shared Wasm bytes');
 const typedArray=Object.getPrototypeOf(Uint8Array.prototype);
 const byteLength=Object.getOwnPropertyDescriptor(typedArray,'byteLength').get.call(bytes);
 const buffer=Object.getOwnPropertyDescriptor(typedArray,'buffer').get.call(bytes);
 check(byteLength>0&&byteLength<=8388608,'invalid shared Wasm byte budget');
 check(output===undefined||typeof output==='function','invalid shared output authority');
 check(!(typeof SharedArrayBuffer!=='undefined'&&buffer instanceof SharedArrayBuffer),'shared input instruction bytes are forbidden');
 const owned=new Uint8Array(bytes);
 check(await sharedDigest(owned)===manifest.module.sha256,'shared Wasm module digest mismatch');
 validateSharedDeclarations(owned,manifest);
 let state='initializing',lastReport=null,history=[],writer,executor;
 let localRetained=!atomic;
 const failure=()=>{if(state!=='disposed'&&state!=='disposing')state='poisoned';};
 const write=(packet,text)=>writer?writer(packet,text):104;
 if(atomic)executor=await atomicExecutor(owned,manifest,write,failure);
 else{
  const module=await WebAssembly.compile(owned);
  const engine=await createSharedEngine(module,manifest,{write});
  executor={execute:(name,args)=>engine.execute(name,args),dispose:async()=>{engine.disable();localRetained=false;},reservation:()=>Object.freeze({bytes:33554432,retained:localRetained,quarantined:false})};
 }
 state='ready';
 let disposal;
 return Object.freeze({
  async call(name,args){
   check(state==='ready',`shared instance is ${state}`);
   state='executing';history=[];
   try{
    check(typeof name==='string'&&Object.hasOwn(manifest.functions,name),'unknown shared source function');
    const values=sharedArguments(manifest.functions[name],args);
    writer=synchronousWriter(output,history,manifest.runtime_limits.max_output_bytes);
    const result=await executor.execute(name,values);
    lastReport=result.report;state='ready';return result.result;
   }catch(error){
    if(error?.report)lastReport=error.report;
    if(state==='executing')state=error?.poisoned?'poisoned':'ready';
    throw error;
   }finally{writer=null;}
  },
  snapshot(){return freezeShared({state,report:lastReport,output:history.slice(),reservation:executor.reservation()});},
  async dispose(){
   check(state!=='executing','cannot dispose executing shared instance');
   if(state==='disposed')return;
   if(state==='disposing')return disposal;
   state='disposing';
   disposal=executor.dispose().then(()=>{state='disposed';},error=>{state='poisoned';throw error;});
   return disposal;
  },
 });
}
