import {GpuRuntime} from '/web/runtime.mjs';
import {loadTileMatmulPackage, loadSoftmaxPackage} from '/web/tile-packages.mjs';
import {TILE_MATMUL_F32_W64} from '/web/shaders/tile-matmul-f32-w64.mjs';
import {SOFTMAX_F32_W256} from '/web/shaders/softmax-f32-w256.mjs';
import {generate, matmulReference, softmaxReference, bitsOf, MISSING} from '/web/qualification/tile-reference.mjs';
import {MATMUL_SHAPES, MATMUL_KINDS, MATMUL_FAULTS, SOFTMAX_SHAPES, SOFTMAX_KINDS, SOFTMAX_SUBNORMAL, SOFTMAX_FAULTS, matmulId, softmaxId} from '/web/qualification/webgpu-tiles-scenarios.mjs';

// Runs inside a real browser page served by run-webgpu-tiles.mjs and posts one report. Every device result is compared
// bit for bit with the JavaScript CPU definition in tile-reference.mjs (itself pinned to the Rust definitions by
// tile-golden.json), never with the shader's algorithm. Nothing here qualifies an adapter.
const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
const rows = [], counts = {};
const record = (family, id, status, detail) => {
  rows.push({family, id, status, ...(detail ?? {})});
  counts[family] ??= {passed: 0, failed: 0};
  counts[family][status === 'passed' ? 'passed' : 'failed']++;
};
const bytesOf = values => new Uint8Array(values.buffer.slice(values.byteOffset, values.byteOffset + values.byteLength));
const f32 = bytes => new Float32Array(bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength));
const SPECIAL = {nan: NaN, inf: Infinity, '-inf': -Infinity};
const special = value => typeof value === 'string' ? SPECIAL[value] : value;
function firstDifference(got, want) {
  const a = bitsOf(got), b = bitsOf(want);
  if (a.length !== b.length) return {index: -1, got: a.length, want: b.length};
  let bad = 0, first = null, subnormalWant = 0, flushed = 0;
  for (let i = 0; i < a.length; i++) {
    if ((b[i] & 0x7fffffff) !== 0 && (b[i] & 0x7fffffff) < 0x00800000) subnormalWant++;
    if (a[i] !== b[i]) { bad++; first ??= {index: i, got: a[i], want: b[i]}; if (a[i] === 0 && (b[i] & 0x7fffffff) < 0x00800000) flushed++; }
  }
  return {bad, first, subnormalWant, flushed};
}

function matmulData(kind, count, seed) {
  const values = generate(count, seed, 8);
  if (kind === 'signed-zeros') for (let i = 0; i < count; i++) { if (i % 13 === 0) values[i] = 0; else if (i % 13 === 1) values[i] = -0; }
  return values;
}
function softmaxData(kind, rows, cols, seed) {
  const count = rows * cols, values = generate(count, seed, kind === 'wide' ? 200 : 30);
  if (kind === 'equal') values.fill(3.25);
  else if (kind === 'cutoff') for (let i = 0; i < count; i++) values[i] = -((i % Math.max(cols, 1)) * 80 / Math.max(cols, 2)) - 80 * ((i % 3) / 3);
  else if (kind === 'large') for (let i = 0; i < count; i++) values[i] = 1e30 + values[i] * 1e23;
  return values;
}

async function load(manifest, id, loader) {
  const entry = manifest.packages.find(p => p.id === id);
  if (!entry || entry.refused) throw new Error(`no package for ${id}: ${entry?.refused}`);
  const response = await fetch(`/pkg/${id}.json`);
  return loader(new Uint8Array(await response.arrayBuffer()), {sha256: entry.sha256});
}
async function adapterReport() {
  if (!navigator.gpu) return {available: false, reason: 'navigator.gpu is undefined'};
  let adapter;
  try { adapter = await navigator.gpu.requestAdapter({powerPreference: 'high-performance'}); } catch (error) { return {available: false, reason: `requestAdapter threw ${error?.name}: ${error?.message}`}; }
  if (!adapter) return {available: false, reason: 'requestAdapter resolved null'};
  const info = adapter.info ?? {};
  return {available: true, vendor: info.vendor, architecture: info.architecture, device: info.device, description: info.description, isFallbackAdapter: adapter.isFallbackAdapter, limits: {maxComputeInvocationsPerWorkgroup: adapter.limits.maxComputeInvocationsPerWorkgroup, maxComputeWorkgroupStorageSize: adapter.limits.maxComputeWorkgroupStorageSize, maxStorageBufferBindingSize: adapter.limits.maxStorageBufferBindingSize, maxComputeWorkgroupsPerDimension: adapter.limits.maxComputeWorkgroupsPerDimension}};
}

async function runMatmul(manifest, shape, relu, kind, seed) {
  const [batch, m, k, n] = shape, id = matmulId(shape, relu);
  const pkg = await load(manifest, id, loadTileMatmulPackage);
  const runtime = await GpuRuntime.create({tileMatmulPackage: pkg});
  try {
    const a = matmulData(kind, batch * m * k, seed), b = matmulData(kind, batch * k * n, seed + 1);
    const want = matmulReference({batch, m, k, n, relu}, a, b).c;
    const [ha, hb, hc] = await Promise.all([batch * m * k, batch * k * n, batch * m * n].map(length => runtime.createTypedStorage({elementType: 'f32', length})));
    if (a.length) await runtime.write(ha, bytesOf(a));
    if (b.length) await runtime.write(hb, bytesOf(b));
    if (want.length) await runtime.write(hc, bytesOf(new Float32Array(want.length).fill(7)));
    const baseline = runtime.snapshot().allocatedBytes;
    const started = performance.now();
    const result = (await runtime.submitTileMatmul({tileMatmulPackage: pkg, bindings: [ha, hb, hc]}).wait()).value;
    const ms = performance.now() - started;
    const diff = firstDifference(f32(result.outputs[0].bytes), want);
    const readback = want.length ? firstDifference(f32(await runtime.read(hc)), want) : {bad: 0};
    const released = runtime.snapshot().allocatedBytes === baseline;
    record('matmul', `${id}/${kind}`, diff.bad === 0 && readback.bad === 0 && released ? 'passed' : 'failed', {shape, relu, kind, elements: want.length, ms, ...(diff.bad ? {diff} : {}), released});
  } catch (error) { record('matmul', `${id}/${kind}`, 'failed', {shape, relu, kind, error: `${error?.code ?? ''} ${error?.message}`}); } finally { runtime.destroy(); }
}
async function runMatmulFault(manifest, fault) {
  const [batch, m, k, n] = fault.shape, id = matmulId(fault.shape, true);
  const pkg = await load(manifest, id, loadTileMatmulPackage);
  const runtime = await GpuRuntime.create({tileMatmulPackage: pkg});
  try {
    const a = matmulData('uniform', batch * m * k, 41), b = matmulData('uniform', batch * k * n, 42);
    for (const [which, index, value] of fault.edits) (which === 'a' ? a : b)[index] = special(value);
    const ref = matmulReference({batch, m, k, n, relu: true}, a, b);
    const [ha, hb, hc] = await Promise.all([batch * m * k, batch * k * n, batch * m * n].map(length => runtime.createTypedStorage({elementType: 'f32', length})));
    await runtime.writeTileInput({tileMatmulPackage: pkg, handle: ha, bytes: bytesOf(a)});
    await runtime.writeTileInput({tileMatmulPackage: pkg, handle: hb, bytes: bytesOf(b)});
    await runtime.write(hc, bytesOf(new Float32Array(batch * m * n).fill(3.5)));
    const baseline = runtime.snapshot().allocatedBytes;
    let error = null;
    try { await runtime.submitTileMatmul({tileMatmulPackage: pkg, bindings: [ha, hb, hc]}).wait(); } catch (caught) { error = caught; }
    const ok = ref.fault !== MISSING && error?.code === 'COLLECTIVE_FAULT' && error.logicalIndex === ref.fault && runtime.inspect(hc).validity === 'invalid' && runtime.snapshot().allocatedBytes === baseline;
    record('matmul-fault', fault.id, ok ? 'passed' : 'failed', {shape: fault.shape, expectedIndex: ref.fault, reportedIndex: error?.logicalIndex ?? null, code: error?.code ?? null, validity: runtime.inspect(hc).validity});
  } catch (error) { record('matmul-fault', fault.id, 'failed', {error: `${error?.code ?? ''} ${error?.message}`}); } finally { runtime.destroy(); }
}
async function runSoftmax(manifest, shape, kind, seed, valuesOverride) {
  const [rows_, cols] = shape, id = softmaxId(shape);
  const pkg = await load(manifest, id, loadSoftmaxPackage);
  const runtime = await GpuRuntime.create({softmaxPackage: pkg});
  try {
    const x = valuesOverride ?? softmaxData(kind, rows_, cols, seed);
    const want = softmaxReference(rows_, cols, x).y;
    const [hx, hy] = await Promise.all([0, 1].map(() => runtime.createTypedStorage({elementType: 'f32', length: rows_ * cols})));
    if (x.length) { await runtime.write(hx, bytesOf(x)); await runtime.write(hy, bytesOf(new Float32Array(x.length).fill(7))); }
    const baseline = runtime.snapshot().allocatedBytes;
    const started = performance.now();
    const result = (await runtime.submitSoftmax({softmaxPackage: pkg, bindings: [hx, hy]}).wait()).value;
    const ms = performance.now() - started;
    const diff = firstDifference(f32(result.outputs[0].bytes), want);
    const released = runtime.snapshot().allocatedBytes === baseline;
    record('softmax', `${id}/${kind}`, diff.bad === 0 && released ? 'passed' : 'failed', {shape, kind, elements: want.length, ms, subnormalExpected: diff.subnormalWant ?? 0, flushedToZero: diff.flushed ?? 0, ...(diff.bad ? {diff} : {}), released});
  } catch (error) { record('softmax', `${id}/${kind}`, 'failed', {shape, kind, error: `${error?.code ?? ''} ${error?.message}`}); } finally { runtime.destroy(); }
}
async function runSoftmaxFault(manifest, fault) {
  const [rows_, cols] = fault.shape, id = softmaxId(fault.shape);
  const pkg = await load(manifest, id, loadSoftmaxPackage);
  const runtime = await GpuRuntime.create({softmaxPackage: pkg});
  try {
    const x = softmaxData('uniform', rows_, cols, 3);
    for (const [index, value] of fault.edits) x[index] = special(value);
    const ref = softmaxReference(rows_, cols, x);
    const [hx, hy] = await Promise.all([0, 1].map(() => runtime.createTypedStorage({elementType: 'f32', length: rows_ * cols})));
    await runtime.writeTileInput({softmaxPackage: pkg, handle: hx, bytes: bytesOf(x)});
    await runtime.write(hy, bytesOf(new Float32Array(x.length).fill(9)));
    const baseline = runtime.snapshot().allocatedBytes;
    let error = null;
    try { await runtime.submitSoftmax({softmaxPackage: pkg, bindings: [hx, hy]}).wait(); } catch (caught) { error = caught; }
    const ok = ref.fault !== MISSING && error?.code === 'COLLECTIVE_FAULT' && error.logicalIndex === ref.fault && runtime.inspect(hy).validity === 'invalid' && runtime.snapshot().allocatedBytes === baseline;
    record('softmax-fault', fault.id, ok ? 'passed' : 'failed', {shape: fault.shape, expectedIndex: ref.fault, reportedIndex: error?.logicalIndex ?? null, code: error?.code ?? null});
  } catch (error) { record('softmax-fault', fault.id, 'failed', {error: `${error?.code ?? ''} ${error?.message}`}); } finally { runtime.destroy(); }
}

/** Raw WebGPU for the controls: compile a (mutated) shader and optionally run it. */
async function rawDevice() {
  const adapter = await navigator.gpu.requestAdapter({powerPreference: 'high-performance'});
  return adapter.requestDevice();
}
async function compileMessages(device, code) {
  const module = device.createShaderModule({code});
  const info = await module.getCompilationInfo();
  return info.messages.map(message => ({type: message.type, message: message.message}));
}
async function controls() {
  const device = await rawDevice();
  // Control 1: the browser's compiler enforces workgroup-barrier uniformity (naga does not); the divergent mutant must be refused.
  const mutant = SOFTMAX_F32_W256.replace('      if (other > scratch[lid]) {\n        scratch[lid] = other;\n      }\n    }\n    workgroupBarrier();', '      if (other > scratch[lid]) {\n        scratch[lid] = other;\n      }\n      workgroupBarrier();\n    }');
  const good = await compileMessages(device, SOFTMAX_F32_W256), bad = await compileMessages(device, mutant);
  record('control', 'compiler-accepts-the-shipped-shaders', good.every(m => m.type !== 'error') && (await compileMessages(device, TILE_MATMUL_F32_W64)).every(m => m.type !== 'error') ? 'passed' : 'failed', {messages: good});
  record('control', 'compiler-refuses-barrier-in-divergent-control-flow', mutant !== SOFTMAX_F32_W256 && bad.some(m => m.type === 'error' && /uniform/i.test(m.message)) ? 'passed' : 'failed', {mutantDiffers: mutant !== SOFTMAX_F32_W256, messages: bad.slice(0, 3)});
  // Control 2: without the integer guard (sep as the identity) the compiler may regroup or fuse; report how many outputs then differ.
  const unguarded = SOFTMAX_F32_W256.replace('fn sep(v: f32) -> f32 {\n  return bitcast<f32>(bitcast<u32>(v) | (params.guard >> 1u));\n}', 'fn sep(v: f32) -> f32 {\n  return v;\n}');
  record('control', 'guard-removed-mutant-is-a-different-shader', unguarded !== SOFTMAX_F32_W256 ? 'passed' : 'failed', {});
  const rowsN = 5, cols = 257, x = softmaxData('uniform', rowsN, cols, 99), want = softmaxReference(rowsN, cols, x).y;
  const run = async code => {
    const module = device.createShaderModule({code});
    const pipeline = await device.createComputePipelineAsync({layout: 'auto', compute: {module, entryPoint: 'khan_softmax'}});
    const make = (data, usage) => { const b = device.createBuffer({size: Math.max(16, data.byteLength), usage}); device.queue.writeBuffer(b, 0, data); return b; };
    const S = GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC | GPUBufferUsage.COPY_DST;
    const bx = make(bytesOf(x), S), by = make(new Uint8Array(x.byteLength), S), bf = make(new Uint32Array([0xffffffff]), S), bp = make(new Uint32Array([rowsN, cols, 0, 0]), GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST);
    const group = device.createBindGroup({layout: pipeline.getBindGroupLayout(0), entries: [bx, by, bf, bp].map((buffer, binding) => ({binding, resource: {buffer}}))});
    const encoder = device.createCommandEncoder(), pass = encoder.beginComputePass(); pass.setPipeline(pipeline); pass.setBindGroup(0, group); pass.dispatchWorkgroups(rowsN, 1, 1); pass.end();
    const out = device.createBuffer({size: x.byteLength, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST});
    encoder.copyBufferToBuffer(by, 0, out, 0, x.byteLength); device.queue.submit([encoder.finish()]);
    await out.mapAsync(GPUMapMode.READ); const result = new Float32Array(out.getMappedRange().slice(0)); out.unmap(); return result;
  };
  const guarded = firstDifference(await run(SOFTMAX_F32_W256), want), loose = firstDifference(await run(unguarded), want);
  record('control', 'guarded-shader-matches-the-definition-and-unguarded-variant-is-measured', guarded.bad === 0 ? 'passed' : 'failed', {guardedMismatches: guarded.bad, unguardedMismatches: loose.bad, note: 'the unguarded count is an observation about this compiler, not a pass criterion'});
}

async function main() {
  const adapter = await adapterReport();
  if (!adapter.available) return {ran: false, adapter, rows, counts};
  const manifest = await (await fetch('/manifest.json')).json();
  await controls();
  for (const shape of MATMUL_SHAPES) for (const relu of [false, true]) for (const kind of MATMUL_KINDS) await runMatmul(manifest, shape, relu, kind, 1000 + shape.reduce((s, v) => s * 7 + v, 0) % 9973);
  for (const fault of MATMUL_FAULTS) await runMatmulFault(manifest, fault);
  for (const shape of SOFTMAX_SHAPES) for (const kind of SOFTMAX_KINDS) { if (shape[0] * shape[1] === 0 && kind !== 'uniform') continue; await runSoftmax(manifest, shape, kind, 2000 + shape[0] * 31 + shape[1] % 997); }
  {
    const [r, c] = SOFTMAX_SUBNORMAL.shape, x = new Float32Array(r * c);
    for (let i = 0; i < c; i++) x[i] = i < 600000 ? 0 : -75.5;
    await runSoftmax(manifest, SOFTMAX_SUBNORMAL.shape, 'subnormal-quotients', 0, x);
  }
  for (const fault of SOFTMAX_FAULTS) await runSoftmaxFault(manifest, fault);
  return {ran: true, adapter, rows, counts};
}
main().then(report => post({ok: true, report, page: {userAgent: navigator.userAgent}}), error => post({ok: false, error: String(error?.stack ?? error), partial: {rows: rows.slice(-5), counts}}));
