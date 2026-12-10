import {instantiateSharedPackage} from '../wasm-shared-runtime.mjs';

function expect(condition,message){if(!condition)throw Error(message);}
async function load(url){
 const response=await fetch(url);expect(response.ok,'browser fixture sidecar fetch failed');
 const manifest=await response.json(),binary=await fetch(new URL(manifest.module.path,url));
 expect(binary.ok,'browser fixture Wasm fetch failed');return {manifest,bytes:new Uint8Array(await binary.arrayBuffer())};
}
async function rejects(action,pattern){try{await action();}catch(error){expect(pattern.test(error.message),`unexpected rejection: ${error.message}`);return error;}throw Error('expected browser consumer rejection');}
function originalSource(manifest){
 if(manifest.sources.length===1)return 0;
 const source=manifest.sources.find(source=>source.name==='dep/src/main.kh');
 expect(source,'browser package fixture lost original dependency source');return source.id;
}
async function payloads(runtime){
 for(const [entry,expected] of [['loans',263n],['recursive',42n],['weak_counts',56n],['binary_arm',255n],['confined_local',7n]]){
  expect(await runtime.call(entry,[])===expected,`browser source payload failed: ${entry}`);
  const report=runtime.snapshot().report;
  expect(report.live_resource_bytes===0n&&report.live_owner_count===0&&report.live_view_count===0,`browser source resources retained: ${entry}`);
 }
}

/** Run against real finally-linked producer packages served with, and without, COOP/COEP headers. */
export async function runSharedBrowserConsumerTests(localManifestUrl,atomicManifestUrl){
 const local=await load(new URL(localManifestUrl,location.href)),atomic=await load(new URL(atomicManifestUrl,location.href));
 let text='';const caller=await instantiateSharedPackage(local.manifest,local.bytes,{output:chunk=>{text+=chunk;}});
 try{
  expect(await caller.call('square',[7n])===49n,'Local browser scalar execution failed');await caller.call('main',[]);expect(text==='144\n','Local browser output differs');
  await payloads(caller);
  const error=await rejects(()=>caller.call('recover',[]),/R012/);expect(error.report.status===12&&error.report.source===originalSource(local.manifest)&&!error.poisoned,'Local original source trap was not recoverable');
  expect(await caller.call('square',[3n])===9n,'Local fresh context failed');
 }finally{await caller.dispose();}
 expect(caller.snapshot().reservation.retained===false,'Local browser disposal retained private module');
 if(!globalThis.crossOriginIsolated){
  await rejects(()=>instantiateSharedPackage(atomic.manifest,atomic.bytes,{output(){}}),/isolation|shared-memory/);
  return Object.freeze({local:true,payloadLoanClosure:true,originalSourceDiagnostics:true,atomicIsolationRefused:true});
 }
 let failWriter=true,attempts=0;const nested=[];let shared;
 shared=await instantiateSharedPackage(atomic.manifest,atomic.bytes,{output(){
  attempts++;nested.push(rejects(()=>shared.call('square',[2n]),/executing/));nested.push(rejects(()=>shared.dispose(),/executing/));
  if(failWriter)throw Error('browser writer refused');
 }});
 try{
  const failure=await rejects(()=>shared.call('after_output_failure',[]),/R104/);expect(failure.report.status===104,'Atomic output failure reached later source trap');
  expect(attempts===1&&shared.snapshot().output.length===0,'Atomic unacknowledged output escaped');
  failWriter=false;await shared.call('main',[]);await Promise.all(nested);
  expect(await shared.call('square',[5n])===25n,'Atomic browser fresh context failed');
  await payloads(shared);
  const trapped=await rejects(()=>shared.call('recover',[]),/R012/);
  expect(trapped.report.source===originalSource(atomic.manifest)&&!trapped.poisoned,'Atomic original source diagnostic was lost');
  expect(await shared.call('square',[6n])===36n,'Atomic source trap did not permit recovery');
 }finally{await shared.dispose();}
 expect(shared.snapshot().reservation.retained===false,'trusted browser quiescence did not release reservation');

 // Fault injection wraps the real browser Worker constructor. It does not emulate a guest or protocol.
 const NativeWorker=globalThis.Worker;let worker,abrupt;
 try{
  globalThis.Worker=class extends NativeWorker{constructor(...args){super(...args);worker=this;}};
  abrupt=await instantiateSharedPackage(atomic.manifest,atomic.bytes,{output(){}});
 }finally{globalThis.Worker=NativeWorker;}
 expect(worker instanceof NativeWorker,'real Atomic Worker was not created');
 worker.terminate(); // Browser return gives no observed exit or trusted quiescence evidence.
 await abrupt.dispose();
 const observation=abrupt.snapshot();
 expect(observation.state==='disposed'&&observation.reservation.retained&&observation.reservation.quarantined,'abrupt browser termination released an unproven reservation');
 return Object.freeze({local:true,atomic:true,payloadLoanClosure:true,originalSourceDiagnostics:true,atomicConfinedLocal:true,synchronousAcknowledgement:true,quiescentRelease:true,abruptReservationQuarantined:true});
}
