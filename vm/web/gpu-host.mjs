import {GpuRuntime,gpuVmRuntimeOperations} from '../../web/runtime.mjs';
import {GPU_SCHEMA} from '../generated/gpu-contract.mjs';
import {bytes, freeze, uint} from './contract.mjs';
import {gpuVmPackageData, vmEnsure, vmRecord, vmArray, GpuVmError} from './gpu-package.mjs';
export {loadGpuVmPackage, GpuVmError} from './gpu-package.mjs';

const requests = new WeakMap();
function issueRequest(kind, data) { const token = Object.freeze({kind:'KhanPrivateGpuVmRequest'}); requests.set(token,{kind,data}); return token; }
/** Internal one-use capability. Neither request tokens nor raw resource handles escape a session. */
export function consumeGpuVmRequest(token, kind) {
  const request = requests.get(token);
  vmEnsure(request?.kind === kind, 'VM_AUTHORITY', 'Only the production GPU VM host may issue this request');
  requests.delete(token); return request.data;
}
function wordsToBytes(words) {
  const result = new Uint8Array(words.length * 4), view = new DataView(result.buffer);
  words.forEach((word,i) => view.setUint32(i*4,word,true)); return result;
}
function bytesToWords(bytes) {
  const view = new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength);
  return Array.from({length:bytes.byteLength/4},(_,i) => view.getUint32(i*4,true));
}
function equalBytes(a,b) { return a.byteLength === b.byteLength && a.every((value,i) => value === b[i]); }
/**
 * The host's per-lane readback check, exported so the qualification harness drives the exact production predicate over raw device
 * readbacks. Every lane must have advanced exactly one revision, kept identity and fuel, and spent exactly `slots` of fuel; a lane the
 * dispatch never reached (under-dispatch) or an inconsistent lane therefore fails here and is never reported as success.
 */
export function validateGpuVmControlWords({data,lanes,resourceGeneration,revision,nextFuel,slots,words,before}) {
  const p=data.verified, stride=data.reflection.controlLaneWords;
  const digestWords=bytesToWords(Uint8Array.from(data.programSha256.match(/../g),value => Number.parseInt(value,16)));
  vmEnsure(words.length === lanes*stride && before.length === words.length,'VM_PROTOCOL','Control word count differs from launch lanes');
  for (let lane=0; lane<lanes; lane++) {
    const at=lane*stride,s=words.slice(at,at+stride),old=before.slice(at,at+stride);
    vmEnsure(s[0] === GPU_SCHEMA.formatVersion && s[1] === GPU_SCHEMA.profileId && s[2] === resourceGeneration && s[3] === revision+1 &&
      digestWords.every((word,i)=>s[4+i] === word) && s[17] === nextFuel-slots,'VM_PROTOCOL','Full-width continuation identity/fuel changed');
    vmEnsure(s[14] <= 1 && s[15] <= 1 && s[16] <= GPU_SCHEMA.faults.HOST_QUOTA && s[13] <= p.stack_limit &&
      s[18] >= old[18] && s[19] >= old[19] && s[18]-old[18]+s[19]-old[19] === slots,'VM_PROTOCOL','Illegal status or fuel accounting');
    vmEnsure(s[12] % 4 === 0 && s[12] < p.instructions.length*4,'VM_PROTOCOL','Invalid full-width instruction position');
    if (s[16] === 0) {
      const fact=data.pcFacts[s[12]/4];
      vmEnsure(Array.isArray(fact) && s[13] === fact.length,'VM_PROTOCOL','Checkpoint differs from production verifier stack facts');
      fact.forEach((kind,i)=>vmEnsure(kind !== 3 || s[84+i] <= 1,'VM_PROTOCOL','Noncanonical stack bool'));
      p.register_types.forEach((kind,i)=>vmEnsure(kind !== 3 || s[20+i] <= 1,'VM_PROTOCOL','Noncanonical output bool'));
    }
  }
}
function capture(input) {
  const options = vmRecord(input,['vmPackage','runtime','launch','memory','initial'],'options');
  const data = gpuVmPackageData(options.vmPackage), p = data.verified;
  const operations = options.runtime === null ? null : gpuVmRuntimeOperations(options.runtime);
  const launch = vmRecord(options.launch,['lanes','workgroup_size','workgroups','quantum','fuel','generation'],'launch');
  Object.keys(launch).filter(key => key !== 'workgroups').forEach(key => uint(launch[key],key));
  launch.workgroups = vmArray(launch.workgroups,3,'workgroups').map(value => uint(value,'workgroup'));
  vmEnsure(launch.lanes > 0 && launch.lanes <= data.limits.lanes && launch.workgroup_size === 1 &&
    launch.workgroups.length === 3 && launch.workgroups[0] === launch.lanes && launch.workgroups[1] === 1 && launch.workgroups[2] === 1,
    'VM_LAUNCH','Exact one-dimensional dispatch must match every lane and partition');
  vmEnsure(launch.quantum > 0 && launch.quantum <= data.limits.quantum && launch.generation > 0,'VM_LAUNCH','Invalid quantum/generation');
  const inputMemory = vmRecord(options.memory,['read_only','lane_partitioned','atomic'],'memory');
  const memory = ['read_only','lane_partitioned','atomic'].map(key => vmArray(inputMemory[key],data.limits.guestWords,key).map(value => uint(value,key)));
  const total = memory.reduce((sum,words) => sum+words.length,0);
  vmEnsure(total <= data.limits.guestWords,'VM_QUOTA','Aggregate guest memory capacity');
  for (const [cls,kind,base,length,stride,partitions] of p.regions) {
    vmEnsure(cls !== 2 || partitions === launch.lanes,'VM_LAUNCH','Partition count and invocation count differ');
    const words = memory[cls-1]; vmEnsure(base+length <= words.length,'VM_BOUNDS','Physical guest backing is too short');
    if (kind === 3) vmEnsure(words.slice(base,base+length).every(value => value <= 1),'VM_INPUT','Noncanonical guest bool');
  }
  const initial = options.initial === null ? null : vmArray(options.initial,launch.lanes,'initial').map(row => vmArray(row,64,'register row').map(value => uint(value,'register')));
  if (initial !== null) {
    vmEnsure(initial.length === launch.lanes && initial.every(row => row.length === p.register_types.length),'VM_INPUT','One exact register input row per lane');
    for (const row of initial) row.forEach((value,i) => vmEnsure(p.register_types[i] !== 3 || value <= 1,'VM_INPUT','Noncanonical register bool'));
  }
  return {vmPackage:options.vmPackage,runtime:options.runtime,operations,data,launch:freeze(launch),memory:freeze(memory),initial:freeze(initial),
    work:total*3+launch.lanes*128+data.imageWords.length*2};
}

/** No CPU fallback. Shader execution remains experimental until separately qualified on the recorded device. */
export async function createGpuVmSession(input) {
  const captured = capture(input);
  const {data,launch,initial} = captured, p = data.verified;
  const stride = data.reflection.controlLaneWords, digestWords = bytesToWords(Uint8Array.from(data.programSha256.match(/../g),value => Number.parseInt(value,16)));
  let control = new Uint8Array(launch.lanes*stride*4), resource;
  let runtime = captured.runtime, operations = captured.operations, ownedRuntime = runtime === null;
  let state='Ready', revision=0, fuel=launch.fuel, work=captured.work, activeJob=null, disposed=false, pendingTicket=null;
  let memory = captured.memory.map(words => words.slice());
  const guestWords=memory.reduce((sum,words)=>sum+words.length,0);
  const mutableWords=memory[1].length+memory[2].length;
  const mutablePhysicalWords=Math.max(1,memory[1].length+launch.lanes)+Math.max(1,memory[2].length);
  // Reserve word work for GPU copies, mapped copies, decode/trim, result copies/freezing and checkpoints.
  // Read-only guest memory persists on device; it pays for result copies, not mutable GPU readbacks.
  const readbackWork=3*mutablePhysicalWords+mutableWords;
  const observationWork=4*launch.lanes*stride+2*guestWords+launch.lanes;
  const checkpointWork=4*launch.lanes*stride+15;
  const tickets = new WeakMap();
  for (let lane=0; lane<launch.lanes; lane++) {
    const words = [GPU_SCHEMA.formatVersion,GPU_SCHEMA.profileId,0,0,...digestWords,p.entry,0,0,0,0,fuel,0,0,
      ...(initial === null ? Array(64).fill(0) : [...initial[lane],...Array(64-initial[lane].length).fill(0)]),...Array(64).fill(0)];
    control.set(wordsToBytes(words),lane*stride*4);
  }
  try {
    if (ownedRuntime) { runtime=await GpuRuntime.create({vmPackage:captured.vmPackage}); operations=gpuVmRuntimeOperations(runtime); }
    resource=await operations.createResources(issueRequest('init',{vmPackage:captured.vmPackage,memory:captured.memory,control,lanes:launch.lanes}));
    const view=new DataView(control.buffer);
    for (let lane=0; lane<launch.lanes; lane++) view.setUint32((lane*stride+2)*4,resource.generation,true);
  } catch (error) { if (ownedRuntime && operations) operations.destroy(); throw error; }
  const deviceGeneration=resource.deviceGeneration;
  function active() {
    vmEnsure(!disposed,'VM_DISPOSED','GPU VM session is disposed');
    const snapshot=operations.snapshot();
    vmEnsure(snapshot.state === 'active' && snapshot.generation === deviceGeneration,'VM_GENERATION','GPU VM device generation is no longer live');
    vmEnsure(state !== 'Failed','VM_FAILED','GPU VM failed; no checkpoint or output remains valid');
  }
  function chargeCopies(cost) {
    vmEnsure(cost <= data.limits.dispatchWork && work+cost <= data.limits.sessionWork,'VM_QUOTA','Host copy/output work budget exceeded');
    work+=cost;
  }
  function checkpoint(prepaid=false) {
    active(); vmEnsure(!activeJob,'VM_BUSY','Checkpoint is unavailable while GPU work holds leases');
    if (!prepaid) chargeCopies(checkpointWork);
    return wordsToBytes([GPU_SCHEMA.formatVersion,GPU_SCHEMA.profileId,resource.generation,revision,fuel,launch.lanes,launch.quantum,...digestWords,...bytesToWords(control)]);
  }
  function preflight(nextFuel) {
    active(); vmEnsure(!activeJob,'VM_BUSY','Only one quantum per session may be pending');
    const cost=Math.min(nextFuel,launch.quantum)*launch.lanes+launch.lanes*stride*6+1+
      readbackWork+observationWork+checkpointWork+(revision === 0 ? 2*guestWords : 0);
    vmEnsure(cost <= data.limits.dispatchWork && work+cost <= data.limits.sessionWork,'VM_QUOTA','Dispatch/cumulative work budget exceeded');
    vmEnsure(revision < 0xffffffff,'VM_REVISION','Continuation revision exhausted'); return cost;
  }
  function observation(prepaid=false) {
    active(); vmEnsure(!activeJob,'VM_BUSY','Observation is unavailable until queue and scopes complete');
    if (!prepaid) chargeCopies(observationWork);
    const words=bytesToWords(control), lanes=[];
    for (let lane=0; lane<launch.lanes; lane++) {
      const s=words.slice(lane*stride,(lane+1)*stride);
      lanes.push({pc:s[12],sp:s[13],zero:s[14],halted:s[15],fault:s[16],fuel:s[17],executed:s[18],padding:s[19],
        registers:s.slice(20,20+p.register_types.length),stack:s.slice(84,148)});
    }
    return freeze({status:state,fuel,executed:lanes.reduce((sum,s)=>sum+s.executed,0),padding:lanes.reduce((sum,s)=>sum+s.padding,0),
      outputs:state === 'Complete' ? p.output === null ? [] : lanes.map(s=>s.registers[p.output]) : null,
      memory:{read_only:memory[0].slice(),lane_partitioned:memory[1].slice(),atomic:memory[2].slice()},lanes});
  }
  function validateResult(result,nextFuel,slots) {
    vmEnsure(result.deviceGeneration === deviceGeneration && result.resourceGeneration === resource.generation,'VM_GENERATION','Readback belongs to stale resources');
    vmEnsure(result.control.byteLength === control.byteLength,'VM_PROTOCOL','Control byte length changed');
    const words=bytesToWords(result.control);
    validateGpuVmControlWords({data,lanes:launch.lanes,resourceGeneration:resource.generation,revision,nextFuel,slots,words,before:bytesToWords(control)});
    return words;
  }
  function cleanup() {
    if (ownedRuntime) operations.destroy();
    else operations.dispose(resource);
  }
  function dispatch(nextFuel,cost) {
    work+=cost; // Reserve every mandatory transfer/copy before upload construction or GPU submission.
    const slots=Math.min(nextFuel,launch.quantum), launchWords=[p.instructions.length*4,p.register_types.length,p.stack_limit,p.constants.length,p.regions.length,
      launch.lanes,launch.quantum,nextFuel,GPU_SCHEMA.formatVersion,GPU_SCHEMA.profileId,resource.generation,revision,...digestWords];
    const uploaded=new Uint8Array(control), view=new DataView(uploaded.buffer);
    for (let lane=0; lane<launch.lanes; lane++) view.setUint32((lane*stride+17)*4,nextFuel,true);
    const job=operations.submit(resource,issueRequest('dispatch',{resources:resource,launch:wordsToBytes(launchWords),control:uploaded}));
    activeJob=job;
    return job.wait().then(({value:result})=>{
      active(); const words=validateResult(result,nextFuel,slots);
      control=new Uint8Array(result.control); fuel=nextFuel-slots; revision++;
      memory[1]=bytesToWords(result.lane).slice(0,memory[1].length); memory[2]=bytesToWords(result.atomic).slice(0,memory[2].length);
      state=Array.from({length:launch.lanes},(_,lane)=>words[lane*stride+16]).some(Boolean) ? 'Faulted' :
        Array.from({length:launch.lanes},(_,lane)=>words[lane*stride+15]).every(Boolean) ? 'Complete' : fuel === 0 ? 'FuelExhausted' : 'Yielded';
      activeJob=null; pendingTicket=null;
      if (state === 'Yielded' || state === 'FuelExhausted') {
        pendingTicket=Object.freeze({kind:'KhanGpuVmContinuation'});
        tickets.set(pendingTicket,{version:GPU_SCHEMA.formatVersion,profile:GPU_SCHEMA.profileId,program:data.programSha256,
          deviceGeneration,resourceGeneration:resource.generation,revision,fuel,quantum:launch.quantum,snapshot:checkpoint(true)});
      }
      return Object.freeze({observation:observation(true),continuation:pendingTicket});
    }).catch(error=>{ state='Failed'; pendingTicket=null; throw error; }).finally(()=>{
      activeJob=null;
      if (disposed) cleanup();
    });
  }
  const session=Object.freeze({
    run() { active(); vmEnsure(state === 'Ready' && pendingTicket === null,'VM_ORDER','Session already started'); const cost=preflight(fuel); return dispatch(fuel,cost); },
    resume(ticket,refill=0,snapshot) {
      active(); uint(refill,'fuel refill'); const record=tickets.get(ticket);
      vmEnsure(record && ticket === pendingTicket,'VM_CONTINUATION','Foreign, copied, consumed or reordered continuation');
      vmEnsure(record.version === GPU_SCHEMA.formatVersion && record.profile === GPU_SCHEMA.profileId && record.program === data.programSha256 &&
        record.deviceGeneration === deviceGeneration && record.resourceGeneration === resource.generation && record.revision === revision &&
        record.fuel === fuel && record.quantum === launch.quantum,'VM_CONTINUATION','Continuation full-width identity mismatch');
      if (snapshot !== undefined) chargeCopies(checkpointWork);
      const supplied=snapshot === undefined ? checkpoint() : bytes(snapshot,control.byteLength+60,'checkpoint');
      vmEnsure(equalBytes(supplied,record.snapshot) && equalBytes(supplied,checkpoint()),'VM_CONTINUATION','Authenticated checkpoint changed');
      vmEnsure(fuel+refill <= 0xffffffff,'VM_FUEL','u32 refill overflow'); const nextFuel=fuel+refill,cost=preflight(nextFuel);
      const promise=dispatch(nextFuel,cost); tickets.delete(ticket); pendingTicket=null; return promise;
    },
    snapshot() { return checkpoint(); }, observation() { return observation(); },
    cancel() { active(); return activeJob?.cancel() ?? false; },
    abandon() { active(); activeJob?.abandon(); },
    dispose() { if (disposed) return; disposed=true; pendingTicket=null; if (activeJob) activeJob.cancel(); else cleanup(); },
    inspect() { return Object.freeze({state:disposed ? 'Disposed':state,deviceGeneration,resourceGeneration:resource.generation,revision,fuel,quantum:launch.quantum,
      busy:activeJob !== null,runtime:operations.snapshot()}); },
  });
  return session;
}
