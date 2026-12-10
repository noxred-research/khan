import {GpuRuntime,gpuVmRuntimeOperations} from '../../web/runtime.mjs';
import {createGpuVmSession,loadGpuVmPackage} from './gpu-host.mjs';
function ordered(value) {
  if (Array.isArray(value)) return value.map(ordered);
  if (value && typeof value === 'object') return Object.fromEntries(Object.keys(value).sort().map(key=>[key,ordered(value[key])]));
  return value;
}
function equal(actual,expected,context) {
  if (JSON.stringify(ordered(actual)) !== JSON.stringify(ordered(expected))) throw new Error(`${context}: GPU result differs from independent CPU/reference oracle`);
}
async function refuses(operation,context) {
  let rejected=false; try {await operation();} catch {rejected=true;}
  if (!rejected) throw new Error(`${context}: invalid input accepted`);
}
/** Real production WebGPU path only. No injected interpreter or simulated-device model. */
export async function runGpuVmDifferential({baseUrl=new URL('../target/gpu-vm/',import.meta.url),gpu=globalThis.navigator?.gpu}={}) {
  const manifest=await (await fetch(new URL('gpu-corpus.json',baseUrl))).json();
  if (manifest.kind !== 'khan-gpu-vm-differential-corpus') throw new Error('Unexpected corpus identity');
  const load=async info=>loadGpuVmPackage(new Uint8Array(await (await fetch(new URL(info.artifact,baseUrl))).arrayBuffer()),{sha256:info.sha256});
  const first=await load(manifest.cases[0].packages[0]);
  const adapter=await gpu.requestAdapter({powerPreference:'high-performance'});
  if (!adapter) throw new Error('No real WebGPU adapter');
  const info=adapter.info ?? {}, software=adapter.isFallbackAdapter === true || info.isFallbackAdapter === true;
  const runtime=await GpuRuntime.create({gpu,vmPackage:first,maxKernelPackages:128});
  const samples=[], outcomes=[], live=new Set(); let negativeCases=0;
  try {
    for (const c of manifest.cases) {
      equal(c.reference,c.cpu.at(-1),`${c.name}/independent-reference`);
      for (const packageInfo of c.packages) {
        const vmPackage=await load(packageInfo), options={vmPackage,runtime,...structuredClone(c.options)};
        const session=await createGpuVmSession(options); live.add(session);
        if (!Object.isFrozen(session) || 'device' in session || 'buffer' in session || 'memory' in session) throw new Error('GPU session leaks raw authority');
        const start=performance.now(); let result=await session.run();
        equal(result.observation,c.cpu[0],`${c.name}/${packageInfo.form}/run`);
        if (c.name === 'fuel-resume') {
          const checkpoint=session.snapshot();
          for (const index of [0,4,8,12,16,24,28,60,64,68,72,128]) {
            const altered=new Uint8Array(checkpoint); altered[index]^=1;
            await refuses(()=>session.resume(result.continuation,0,altered),'authenticated checkpoint mutation'); negativeCases++;
          }
          await refuses(()=>session.resume({...result.continuation},0),'copied authority'); negativeCases++;
          await refuses(()=>session.resume(result.continuation,0x100000000),'fuel width'); negativeCases++;
          const other=await createGpuVmSession(options); live.add(other); await other.run();
          await refuses(()=>other.resume(result.continuation,0),'cross-session/resource-generation authority'); negativeCases++;
          other.dispose(); live.delete(other);
        }
        if (c.name === 'full-width-fuel' && result.observation.fuel !== 4294967287) throw new Error('Fuel narrowed below u32');
        const statuses=[result.observation.status];
        for (const [index,refill] of c.refills.entries()) {
          if (result.observation.fuel > 0) { await refuses(()=>session.resume(result.continuation,0xffffffff),'u32 refill overflow'); negativeCases++; }
          const previous=result.continuation; result=await session.resume(previous,refill);
          equal(result.observation,c.cpu[index+1],`${c.name}/${packageInfo.form}/resume/${index}`);
          await refuses(()=>session.resume(previous,0),'consumed continuation replay'); negativeCases++;
          statuses.push(result.observation.status);
        }
        for (const [key,value] of Object.entries(c.manual)) {
          const actual=key === 'faults' ? result.observation.lanes.map(lane=>lane.fault) : key === 'zero_flags' ? result.observation.lanes.map(lane=>lane.zero) : result.observation[key];
          equal(actual,value,`${c.name}/${packageInfo.form}/manual/${key}`);
        }
        if (['cross-lane-offset','status-overwrite-offset'].includes(c.name)) equal(result.observation.memory,c.options.memory,'guest control separation');
        samples.push({case:c.name,form:packageInfo.form,elapsedMs:performance.now()-start,statuses,completed:result.observation.status === 'Complete',
          executed:result.observation.executed,padding:result.observation.padding,fuel:result.observation.fuel});
        outcomes.push({case:c.name,form:packageInfo.form,packageSha256:packageInfo.sha256,status:result.observation.status,outputs:result.observation.outputs});
        session.dispose(); live.delete(session);
        if (runtime.snapshot().allocatedBytes !== 0 || runtime.snapshot().pendingJobs !== 0) throw new Error('VM session disposal retained known idle resources');
      }
    }
    // Launch mismatches fail at the production host before any dispatch.
    const memoryCase=manifest.cases.find(c=>c.name === 'memory-U32'), vmPackage=await load(memoryCase.packages[0]);
    for (const mutate of [options=>options.launch.workgroups[0]=1,options=>{options.launch.lanes=1;options.launch.workgroups[0]=1;},options=>options.launch.workgroup_size=2,
      options=>options.memory.lane_partitioned=[],options=>options.launch.quantum=0]) {
      const options={vmPackage,runtime,...structuredClone(memoryCase.options)}; mutate(options);
      await refuses(()=>createGpuVmSession(options),'exact dispatch/partition/backing/quantum'); negativeCases++;
    }
    const cancelCase=manifest.cases.find(c=>c.name === 'fuel-resume'), cancelPackage=await load(cancelCase.packages[0]);
    const cancelled=await createGpuVmSession({vmPackage:cancelPackage,runtime,...structuredClone(cancelCase.options)}); live.add(cancelled);
    const cancelledRun=cancelled.run();
    if (!cancelled.cancel()) throw new Error('Recorded VM quantum could not be cancelled before submit');
    await refuses(()=>cancelledRun,'cancel-before-submit completion'); negativeCases++;
    await refuses(()=>cancelled.observation(),'cancelled outputs invalid'); negativeCases++;
    cancelled.dispose(); live.delete(cancelled);
    const wrapCase=manifest.cases.find(c=>c.name === 'ADD_U32'), wrapPackage=await load(wrapCase.packages[0]);
    const brandedRuntime=await GpuRuntime.create({gpu,vmPackage:wrapPackage}), fixed=gpuVmRuntimeOperations(brandedRuntime);
    let overriddenHooks=0;
    for (const name of ['createVmResources','submitVm','disposeVmResources','snapshot','destroy']) {
      Object.defineProperty(brandedRuntime,name,{value(){overriddenHooks++; throw new Error('caller runtime override invoked');}});
    }
    try {
      const safe=await createGpuVmSession({vmPackage:wrapPackage,runtime:brandedRuntime,...structuredClone(wrapCase.options)});
      const actual=await safe.run(); equal(actual.observation,wrapCase.cpu[0],'fixed private-brand runtime route');
      safe.dispose();
      if (overriddenHooks !== 0 || fixed.snapshot().allocatedBytes !== 0) throw new Error('VM used caller-overridable runtime authority');
      negativeCases++;
    } finally {fixed.destroy();}
    // Zero instruction fuel still pays for mandatory mutable readbacks and readonly/result copies.
    // Assert exhaustion before more work is submitted, without pinning incidental counter totals.
    for (const region of ['lane_partitioned','read_only']) {
      const options={vmPackage:cancelPackage,runtime,...structuredClone(cancelCase.options)};
      options.launch.fuel=0; options.memory[region]=Array(1048576).fill(0);
      const bounded=await createGpuVmSession(options); live.add(bounded);
      let result=await bounded.run(), exhausted=false;
      for (let attempt=0; attempt<64; attempt++) {
        const before=bounded.inspect();
        try {
          if (region === 'read_only') bounded.observation();
          else result=await bounded.resume(result.continuation,0);
        } catch (error) {
          if (error.code !== 'VM_QUOTA') throw error;
          const after=bounded.inspect();
          if (after.revision !== before.revision || after.fuel !== 0 || after.busy || runtime.snapshot().pendingJobs !== 0) throw new Error('Copy quota rejection submitted or mutated a quantum');
          exhausted=true; negativeCases++; break;
        }
      }
      if (!exhausted) throw new Error(`${region}: mandatory guest/result copy work bypassed cumulative quota`);
      bounded.dispose(); live.delete(bounded);
    }
    const doomedRuntime=await GpuRuntime.create({gpu,vmPackage:cancelPackage});
    const doomed=await createGpuVmSession({vmPackage:cancelPackage,runtime:doomedRuntime,...structuredClone(cancelCase.options)});
    try {
      const pending=doomed.run(); doomedRuntime.destroy();
      await refuses(()=>pending,'real device destruction rejects pending VM'); negativeCases++;
      await refuses(()=>doomed.observation(),'destroyed generation rejects observation'); negativeCases++;
    } finally {doomed.dispose(); doomedRuntime.destroy();}
    const remaining=runtime.snapshot();
    return {ok:true,executionFamily:'optional-common32-gpu-vm',claimClass:software ? 'software-device-execution-not-physical' : 'real-webgpu-execution-unqualified',
      adapter:{vendor:info.vendor ?? '',architecture:info.architecture ?? '',isFallbackAdapter:software},coveredOpcodes:manifest.coveredOpcodes,
      cases:outcomes.length,negativeCases,outcomes,samples,remaining,
      nonClaims:['no-wallclock-preemption','no-profile-qualification','no-four-family-performance-promotion','not-proof-of-hardware-authentication']};
  } finally {for (const session of live) session.dispose(); runtime.destroy();}
}
