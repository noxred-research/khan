import {createSharedEngine,sharedFailure} from './wasm-shared-engine.mjs';
import {validateSharedManifest,sharedEnsure as check,freezeShared} from './wasm-shared-contract.mjs';
import {validateSharedDeclarations} from './wasm-binary.mjs';

// Only this host module sees the control buffer. Guest memory never contains an acknowledgement cell.
const node=typeof process!=='undefined'&&process.versions?.node;
const port=node?(await import('node:worker_threads')).parentPort:null;
const send=(value,transfer=[])=>node?port.postMessage(value,transfer):globalThis.postMessage(value,transfer);
let listener,engine=null,disabled=false,busy=false,control=null,sequence=0;
const remove=()=>node?port.off('message',listener):globalThis.removeEventListener('message',listener);
function failure(error){return {message:error?.message??String(error),kind:error?.kind??'engine',poisoned:error?.poisoned!==false,report:error?.report??null};}
async function receive(message){
 if(disabled)return;
 try{
  if(message.type==='initialize'){
   check(!engine&&!busy,'duplicate Atomic initialization');busy=true;
   const {manifest,bytes,memory}=message;
   check(validateSharedManifest(manifest)&&memory instanceof WebAssembly.Memory&&memory.buffer instanceof SharedArrayBuffer,'invalid Atomic Worker initialization');
   freezeShared(manifest);
   check(message.control instanceof SharedArrayBuffer&&message.control.byteLength===16,'invalid private host control buffer');
   check(typeof Atomics.wait==='function','Atomic Worker synchronous acknowledgement support is required');
   control=new Int32Array(message.control);
   validateSharedDeclarations(bytes,manifest);
   const module=await WebAssembly.compile(bytes);
   engine=await createSharedEngine(module,manifest,{memory,write(packet){
    check(!disabled&&busy&&sequence<2147483647,'Atomic output outside execution');
    const id=++sequence;Atomics.store(control,0,id);
    send({type:'output',sequence:id,packet},[packet.buffer]);
    for(;;){const ack=Atomics.load(control,1);if(ack===id)break;check(ack<id,'invalid Atomic output acknowledgement');Atomics.wait(control,1,ack);}
    const status=Atomics.load(control,2);return status===0?0:104;
   }});
   busy=false;send({type:'ready'});
  }else if(message.type==='call'){
   check(engine&&!busy,'Atomic Worker is unavailable');busy=true;
   try{const value=engine.execute(message.name,message.args);send({type:'result',id:message.id,...value});}
   catch(error){send({type:'failure',id:message.id,error:failure(error)});}
   finally{busy=false;}
  }else if(message.type==='dispose'){
   check(!busy,'cannot dispose executing Atomic Worker');
   // Disable all message and Wasm reentry paths before sending trusted quiescence evidence.
   disabled=true;remove();engine?.disable();engine=null;control=null;
   send({type:'quiescent'});
   if(node)port.close();else globalThis.close();
  }else throw sharedFailure('unknown private Atomic Worker command',{poisoned:true,kind:'protocol'});
 }catch(error){busy=false;send({type:'fatal',error:failure(error)});}
}
listener=node?message=>void receive(message):event=>void receive(event.data);
if(node)port.on('message',listener);else globalThis.addEventListener('message',listener);
