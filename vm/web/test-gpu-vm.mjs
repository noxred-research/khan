import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {resolve} from 'node:path';
import {createHash} from 'node:crypto';
import {readFileSync, existsSync} from 'node:fs';
import {checkVmWgsl, staticCheckMutations} from './gpu-static-check.mjs';
import {FORMS, hostRefusalRow, launchShapeCases, loadCasePackage, readbackPredicateRows} from './gpu-qualification-lib.mjs';
import {loadGpuVmPackage, gpuVmPackageData} from './gpu-package.mjs';
import {consumeGpuVmRequest, createGpuVmSession} from './gpu-host.mjs';
import {GpuRuntime,gpuVmRuntimeOperations} from '../../web/runtime.mjs';
const root=resolve(process.env.KHAN_GPU_VM_CORPUS ?? 'khan/vm/target/gpu-vm');
const manifest=JSON.parse(await readFile(resolve(root,'gpu-corpus.json'),'utf8'));
const pin=value=>createHash('sha256').update(value).digest('hex');
async function fixture() {
  const entry=manifest.cases.find(value=>value.name === 'fuel-resume'), packageInfo=entry.packages[0];
  const bytes=new Uint8Array(await readFile(resolve(root,packageInfo.artifact)));
  return {entry,bytes,sha256:packageInfo.sha256};
}
test('trusted producer admission copies bytes and recursively freezes every fact and image word',async()=>{
  const {bytes,sha256}=await fixture(), pending=loadGpuVmPackage(bytes,{sha256}); bytes.fill(0);
  const packageHandle=await pending, data=gpuVmPackageData(packageHandle);
  assert.ok(Object.isFrozen(packageHandle)); assert.ok(Object.isFrozen(data)); assert.ok(Object.isFrozen(data.imageWords));
  assert.throws(()=>{data.imageWords[0]=0;},TypeError); assert.throws(()=>{data.verified.instructions[0][0]=256;},TypeError);
  assert.equal(packageHandle.snapshot().sha256,sha256); assert.throws(()=>gpuVmPackageData({}),/Unknown trusted/);
});
test('all received mutations fail independently pinned package digest',async()=>{
  const {bytes,sha256}=await fixture();
  for (const mutate of [data=>data.formatVersion++,data=>data.profileId++,data=>data.imageHex='00'+data.imageHex.slice(2),
    data=>data.code+='\n// changed',data=>data.pcFacts[0]=[3],data=>data.reflection.bindingUsages[0]=140,
    data=>data.reflection.bindingRoles[4]='guest-lane-partitioned']) {
    const data=JSON.parse(new TextDecoder().decode(bytes)); mutate(data);
    await assert.rejects(loadGpuVmPackage(new TextEncoder().encode(JSON.stringify(data)),{sha256}),{code:'VM_DIGEST'});
  }
});
test('even an erroneously trusted incompatible producer cannot change schema, ABI, opcode width or internal identity',async()=>{
  const {bytes}=await fixture();
  for (const [mutate,code] of [[data=>data.formatVersion=0x10001,'VM_VERSION'],[data=>data.profileId=0x10001,'VM_VERSION'],
    [data=>data.schemaSha256='0'.repeat(64),'VM_VERSION'],[data=>data.reflection.programUsage=140,'VM_ABI'],
    [data=>data.reflection.controlLaneWords=147,'VM_ABI'],[data=>data.reflection.laneSpeculationScratch='none','VM_ABI'],
    [data=>data.verified.instructions[0][0]=256,'VM_OPCODE'],[data=>data.verified.instructions[0][0]=49,'VM_OPCODE'],
    [data=>data.imageHex='00'+data.imageHex.slice(2),'VM_IDENTITY'],[data=>data.code+='\n// identity mismatch','VM_IDENTITY']]) {
    const data=JSON.parse(new TextDecoder().decode(bytes)); mutate(data); const altered=new TextEncoder().encode(JSON.stringify(data));
    await assert.rejects(loadGpuVmPackage(altered,{sha256:pin(altered)}),{code});
  }
});
test('runtime VM seam rejects arbitrary requests and host rejects under-dispatch, cross-lane shape and accessor reentry before device access',async()=>{
  assert.throws(()=>consumeGpuVmRequest({},'init'),{code:'VM_AUTHORITY'});
  await assert.rejects(GpuRuntime.prototype.createVmResources.call({},{}),{code:'VM_AUTHORITY'});
  const {entry,bytes,sha256}=await fixture(), vmPackage=await loadGpuVmPackage(bytes,{sha256});
  const options={vmPackage,runtime:null,...structuredClone(entry.options)};
  options.launch.workgroups[0]=0; await assert.rejects(createGpuVmSession(options),{code:'VM_LAUNCH'});
  let touched=false; const safe={vmPackage,runtime:null,...structuredClone(entry.options)};
  Object.defineProperty(safe.launch,'fuel',{enumerable:true,get(){touched=true;return 1;}});
  await assert.rejects(createGpuVmSession(safe),/data property/); assert.equal(touched,false);
});
test('prototype clones with forged VM hooks cannot acquire host authority or fabricate completion',async()=>{
  const {entry,bytes,sha256}=await fixture(), vmPackage=await loadGpuVmPackage(bytes,{sha256});
  let hooks=0;
  const fake=Object.create(GpuRuntime.prototype);
  for (const name of ['createVmResources','submitVm','disposeVmResources','snapshot','destroy']) {
    Object.defineProperty(fake,name,{value(){hooks++; throw new Error('forged runtime hook invoked');}});
  }
  assert.equal(fake instanceof GpuRuntime,true);
  assert.throws(()=>gpuVmRuntimeOperations(fake),{code:'VM_RUNTIME_BRAND'});
  await assert.rejects(createGpuVmSession({vmPackage,runtime:fake,...structuredClone(entry.options)}),{code:'VM_RUNTIME_BRAND'});
  assert.equal(hooks,0);
});

// ---- P012-T04: device-free qualification checks (the GPU execution rows are produced by gpu-qualification-run.mjs) ------------------
const qualRoot=resolve(process.env.KHAN_GPU_VM_QUAL_CORPUS ?? 'khan/vm/target/gpu-vm-qual');
const qual=JSON.parse(await readFile(resolve(qualRoot,'gpu-qualification-corpus.json'),'utf8'));
const qualBytes=async name=>new Uint8Array(await readFile(resolve(qualRoot,name)));
const generated={switch:'khan/vm/generated/vm-switch.wgsl','select-chain':'khan/vm/generated/vm-select.wgsl'};
test('generated and emitted WGSL has no collective and no return/exit inside the uniform interpreter loop',async()=>{
  for (const [form,path] of Object.entries(generated)) {
    const result=checkVmWgsl(readFileSync(path,'utf8'));
    assert.deepEqual(result.findings,[],`${form} template`); assert.equal(result.facts.nestedLoops,0); assert.ok(result.facts.loopBodyBytes > 1000);
  }
  let packages=0;
  for (const c of [...manifest.cases,...qual.cases]) for (const info of c.packages) {
    const root_=manifest.cases.includes(c) ? root : qualRoot, text=JSON.parse(readFileSync(resolve(root_,info.artifact),'utf8')).code;
    assert.deepEqual(checkVmWgsl(text).findings,[],`${c.name}/${info.form}`); packages++;
  }
  assert.equal(packages,2*(manifest.cases.length+qual.cases.length));
});
test('static WGSL check flags every injected collective, early exit, data-dependent trip count and workgroup sharing',()=>{
  for (const [form,path] of Object.entries(generated)) {
    const source=readFileSync(path,'utf8'), mutations=staticCheckMutations(source);
    assert.ok(mutations.length >= 12);
    for (const mutation of mutations) {
      const result=checkVmWgsl(mutation.code);
      assert.equal(result.ok,false,`${form}/${mutation.id} accepted`); assert.ok(result.findings.some(f=>f.rule === mutation.rule),`${form}/${mutation.id}: ${JSON.stringify(result.findings)}`);
    }
  }
  assert.equal(checkVmWgsl('fn khan_vm() {}').ok,false);
});
test('qualification corpus pins both forms, independent oracles and the intended lockstep/divergent/fault shapes',()=>{
  assert.equal(qual.kind,'khan-gpu-vm-qualification-corpus');
  const by=family=>qual.cases.filter(c=>c.family === family);
  assert.deepEqual([by('same-pc').length,by('distinct-pc').length,by('continuation-fault').length],[8,8,5]);
  for (const c of qual.cases) {
    assert.deepEqual(c.packages.map(p=>p.form),FORMS); assert.deepEqual(c.reference,c.cpu.at(-1)); assert.equal(c.cpu.length,c.refills.length+1);
    assert.equal(c.options.launch.workgroups[0],c.options.launch.lanes);
  }
  for (const c of by('same-pc')) { assert.equal(c.distinctFinalPcs,1,c.name); assert.equal(c.distinctExecutedCounts,1,c.name); assert.equal(c.cpu.at(-1).status,'Complete'); }
  for (const c of by('distinct-pc')) { assert.ok(c.distinctFinalPcs > 1 || c.distinctExecutedCounts > 1,c.name); assert.equal(c.cpu.at(-1).status,'Complete'); }
  assert.equal(qual.cases.find(c=>c.name === 'distinct-pc-pairwise-64').distinctFinalPcs,64);
  assert.ok(qual.cases.filter(c=>c.name.startsWith('distinct-pc-countdown')).every(c=>c.distinctExecutedCounts === c.lanes));
  assert.ok(qual.cases.some(c=>c.cpu.some(o=>o.status === 'FuelExhausted')),'a FuelExhausted checkpoint is resumed');
  const codes=new Set(qual.cases.find(c=>c.name === 'fault-mixed-lanes-8').cpu.at(-1).lanes.map(l=>l.fault));
  assert.deepEqual([...codes].sort(),[0,1,2,3,4,7]);
  for (const c of by('continuation-fault').filter(c=>c.name.startsWith('fault-after-resume'))) {
    assert.ok(c.refills.length >= 1,`${c.name}: first fault must follow a resume`); assert.equal(c.cpu.at(-1).status,'Faulted'); assert.deepEqual(c.cpu.slice(0,-1).map(o=>o.status),Array(c.cpu.length-1).fill('Yielded'));
  }
});
test('production host refuses every under-dispatch and lane-collision launch shape before any device access, in both forms',async()=>{
  let refused=0;
  for (const name of ['same-pc-memory-64','distinct-pc-branch-64']) {
    const base=qual.cases.find(c=>c.name === name);
    for (const info of base.packages) {
      const vmPackage=await loadCasePackage(qualBytes,info);
      for (const shape of launchShapeCases(base.options)) {
        const row=await hostRefusalRow(shape,base,vmPackage,null);
        assert.equal(row.status,'passed',JSON.stringify(row)); assert.equal(row.detail.sessionCreated,false); refused++;
      }
    }
  }
  assert.equal(refused,74);
});
test('production readback predicate refuses missed, doubled, stale and mis-accounted lanes and accepts the exact CPU-oracle readback',async()=>{
  const base=qual.cases.find(c=>c.name === 'same-pc-memory-64');
  for (const info of base.packages) {
    const rows=readbackPredicateRows(base,await loadCasePackage(qualBytes,info),info.form);
    assert.ok(rows.length >= 10); for (const row of rows) assert.equal(row.status,'passed',JSON.stringify(row));
  }
});
test('committed GPU VM qualification receipts never claim qualification and cover both forms and all families per engine that ran',()=>{
  const dir='khan/evidence/web/vm-gpu';
  if (!existsSync(`${dir}/index.json`)) return;
  const index=JSON.parse(readFileSync(`${dir}/index.json`,'utf8'));
  assert.equal(index.qualification,'not-qualified'); assert.equal(index.publication_authorized,false);
  for (const entry of index.receipts) {
    const receipt=JSON.parse(readFileSync(`${dir}/${entry.file}`,'utf8'));
    assert.equal(receipt.qualification,'not-qualified'); assert.equal(receipt.publication_authorized,false);
    if (receipt.status === 'unmeasured' || receipt.status === 'adapter-unavailable') { assert.ok(receipt.reason); continue; }
    assert.ok(['hardware-or-driver-reported','sw-adapter'].includes(receipt.adapter_kind));
    for (const family of ['same-pc','distinct-pc','continuation-fault','under-dispatch','lane-collision','static-wgsl']) for (const form of FORMS) {
      const mine=receipt.rows.filter(row=>row.family === family && row.form === form);
      assert.ok(mine.length > 0,`${entry.file}: ${family}/${form} missing`);
      assert.equal(receipt.family_status[family][form],mine.some(row=>row.status === 'failed') ? 'failed' : 'observed-all-passed');
    }
  }
});
