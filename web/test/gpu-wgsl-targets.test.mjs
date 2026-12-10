import {test} from 'node:test';
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {GpuRuntime} from '../runtime.mjs';
import {HISTOGRAM_MAX_EXTENT, histogramPackageText, loadHistogramPackage} from '../histogram-package.mjs';
import {ATOMIC_KERNEL_ABI, loadKernelPackage} from '../kernel-package.mjs';
import {createFakeGpu} from './fake-gpu.mjs';
import {compilerPath} from './support.mjs';

// Compiler-produced WGSL packages for `tensor.histogram` and `gpu.atomic.add`, consumed by the browser runtime. The
// fake GPU's arithmetic models are independent CPU models of the documented semantics; they do not execute WGSL
// (real-device execution is web/qualification/run-webgpu.mjs). Offline Naga validates the emitted shaders.
const examples = name => fileURLToPath(new URL(`../../examples/gpu-ports/${name}`, import.meta.url));
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const compiler = compilerPath();
const work = mkdtempSync(join(tmpdir(), 'khan-wgsl-targets-'));
process.on('exit', () => rmSync(work, {recursive: true, force: true}));
function run(program, args, {allowFailure = false} = {}) {
  const result = spawnSync(program, args, {encoding: 'utf8', timeout: 60000});
  if (!allowFailure) assert.equal(result.status, 0, `${program} ${args.join(' ')}: ${result.stderr}`);
  return result;
}

/* ---------- tensor.histogram ---------- */
function histogramBytes(length, bins) {
  const out = join(work, `histogram-${length}-${bins}.json`);
  run(compiler, ['build', examples('histogram.kh'), '--target', 'webgpu-histogram', '--logical-length', String(length), '--bins', String(bins), '--gpu-reference-work', '1000000000', '-o', out]);
  return new Uint8Array(readFileSync(out));
}
function histogramModel({buffers}) {
  const [indices, counts, params, fault] = buffers.map(buffer => new Uint32Array(buffer.bytes.buffer, buffer.bytes.byteOffset, buffer.bytes.byteLength / 4));
  const [length, bins] = params;
  let first = 0xffffffff;
  for (let i = 0; i < length; i++) {
    if (indices[i] >= bins) first = Math.min(first, i); else counts[indices[i]] = (counts[indices[i]] + 1) >>> 0;
  }
  fault[0] = first;
}
async function histogramSetup(length, bins, values, {fake} = {}) {
  const bytes = histogramBytes(length, bins), digest = sha256(bytes);
  const histogramPackage = await loadHistogramPackage(bytes, {sha256: digest});
  const gpu = fake ?? createFakeGpu({histogramModel});
  const runtime = await GpuRuntime.create({gpu: gpu.gpu, budgetBytes: 1 << 22, histogramPackage});
  const indices = await runtime.createTypedStorage({elementType: 'u32', length});
  const counts = await runtime.createTypedStorage({elementType: 'u32', length: bins});
  if (length) await runtime.write(indices, new Uint8Array(new Uint32Array(values).buffer));
  if (bins) await runtime.write(counts, new Uint8Array(new Uint32Array(bins).fill(0xdeadbeef).buffer));
  return {gpu, runtime, histogramPackage, indices, counts, bytes, digest};
}
const reference = (values, bins) => { const out = new Uint32Array(bins); for (const v of values) out[v]++; return out; };

test('histogram package: compiler bytes equal the canonical JS reconstruction, are digest-pinned and refuse every mutant', async () => {
  for (const [length, bins] of [[0, 0], [0, 4], [5, 0], [64, 3], [65, 251], [HISTOGRAM_MAX_EXTENT, HISTOGRAM_MAX_EXTENT]]) {
    const bytes = histogramBytes(length, bins);
    assert.equal(new TextDecoder().decode(bytes), histogramPackageText(length, bins), `Rust and JS agree on ${length}/${bins}`);
    const handle = await loadHistogramPackage(bytes, {sha256: sha256(bytes)});
    assert.equal(handle.snapshot().logicalLength, length); assert.equal(handle.snapshot().binCount, bins);
  }
  const bytes = histogramBytes(9, 4), text = new TextDecoder().decode(bytes), digest = sha256(bytes);
  const reload = async (mutated, code) => {
    const encoded = new TextEncoder().encode(mutated);
    await assert.rejects(loadHistogramPackage(encoded, {sha256: sha256(encoded)}), {name: 'HistogramPackageError', ...(code ? {code} : {})}, mutated.slice(0, 80));
  };
  await assert.rejects(loadHistogramPackage(bytes), {code: 'HISTOGRAM_DIGEST'});
  await assert.rejects(loadHistogramPackage(bytes, {sha256: '0'.repeat(64)}), {code: 'HISTOGRAM_DIGEST'});
  await reload(text.replace('atomicMin(&fault, i)', 'atomicMax(&fault, i)'));                // shader edit
  await reload(text.replace('"groupsX":1', '"groupsX":2'));                                   // dispatch not matching the extent
  assert.equal((await loadHistogramPackage(new TextEncoder().encode(text.replace('"binCount":4', '"binCount":5')), {sha256: sha256(new TextEncoder().encode(text.replace('"binCount":4', '"binCount":5')))})).snapshot().binCount, 5, 'a different bin count is a different, equally canonical package');
  await reload(text.replace('"logicalLength":9', '"logicalLength":1048577'));                   // extent beyond the profile
  await reload(text.replace('"histogram-min-index-0"', '"histogram-min-index-1"'));            // fault protocol
  await reload(text.replace('"requiredLimits":{', '"requiredLimits":{"x":1,'));                 // extra limit
  await reload(text.replace('\n', ' \n'));                                                       // alternate encoding
  await reload(text + '\n');                                                                     // trailing record
  await reload('{' + text.slice(1).replace('"schemaVersion":1,', '"schemaVersion":1,"schemaVersion":1,'));  // duplicate key
  await assert.rejects(loadHistogramPackage(new Uint8Array(20000), {sha256: sha256(new Uint8Array(20000))}), {code: 'HISTOGRAM_SCHEMA'});
  assert.equal((await loadHistogramPackage(bytes, {sha256: digest})).snapshot().sha256, digest, 'control: the unmodified package loads');
});

test('histogram runtime: collisions match the CPU reference, counts are zero-filled on the device and the fault index is the minimum', async () => {
  for (const [values, bins] of [[[0, 0, 0, 0, 0, 0, 0, 0], 1], [[2, 2, 1, 0, 2, 1, 2, 2, 0, 3, 3], 4], [Array.from({length: 130}, (_, i) => (i * i) % 7), 7], [[], 5]]) {
    const {gpu, runtime, histogramPackage, indices, counts} = await histogramSetup(values.length, bins, values);
    const result = await runtime.submitHistogram({histogramPackage, bindings: [indices, counts]}).wait();
    assert.deepEqual([...new Uint32Array(result.value.outputs[0].bytes.buffer)], [...reference(values, bins)]);
    assert.deepEqual([...await runtime.readTyped(counts)], [...reference(values, bins)], 'the 0xdeadbeef base was cleared, not accumulated');
    assert.ok(gpu.calls.some(call => call.name === 'clearBuffer'));
    assert.equal(gpu.calls.some(call => call.name === 'dispatchWorkgroups'), values.length > 0, 'no dispatch for zero indices');
    if (values.length) assert.deepEqual(gpu.calls.find(call => call.name === 'dispatchWorkgroups').detail, {x: Math.ceil(values.length / 64), y: 1, z: 1});
    assert.equal(runtime.inspect(counts).leases, 0); runtime.destroy();
  }
});

test('histogram runtime: an out-of-range index faults at the minimum failing index, invalidates the counts and replays nothing', async () => {
  const values = [1, 0, 9, 2, 7, 1, 4];                                  // 9 (index 2) and 7 (index 4) are out of range for 4 bins
  const {gpu, runtime, histogramPackage, indices, counts} = await histogramSetup(values.length, 4, values);
  await assert.rejects(runtime.submitHistogram({histogramPackage, bindings: [indices, counts]}).wait(), error => {
    assert.equal(error.code, 'HISTOGRAM_FAULT'); assert.equal(error.logicalIndex, 2); assert.equal(error.faultClass, 'BinOutOfRange'); assert.equal(error.hostResolved, undefined); return true;
  });
  assert.equal(runtime.inspect(counts).validity, 'invalid');
  await assert.rejects(runtime.readTyped(counts), {code: 'INVALID_RESULT'});
  assert.equal(gpu.calls.filter(call => call.name === 'dispatchWorkgroups').length, 1, 'no CPU or GPU replay');
  runtime.destroy();
  // A forged fault word beyond the logical length is a protocol violation, not a fault.
  const forged = createFakeGpu({histogramModel: ({buffers}) => new DataView(buffers[3].bytes.buffer).setUint32(0, 99, true)});
  const setup = await histogramSetup(3, 2, [0, 1, 0], {fake: forged});
  await assert.rejects(setup.runtime.submitHistogram({histogramPackage: setup.histogramPackage, bindings: [setup.indices, setup.counts]}).wait(), {code: 'FAULT_PROTOCOL'});
  setup.runtime.destroy();
});

test('histogram runtime: zero bins with indices is a host-resolved fault at index 0; zero bins with zero indices is empty; roles and extents are enforced', async () => {
  const zero = await histogramSetup(4, 0, [0, 0, 0, 0]);
  await assert.rejects(zero.runtime.submitHistogram({histogramPackage: zero.histogramPackage, bindings: [zero.indices, zero.counts]}).wait(), error => error.code === 'HISTOGRAM_FAULT' && error.logicalIndex === 0 && error.hostResolved === true);
  assert.equal(zero.gpu.calls.some(call => call.name === 'dispatchWorkgroups'), false);
  zero.runtime.destroy();
  const empty = await histogramSetup(0, 0, []);
  const done = await empty.runtime.submitHistogram({histogramPackage: empty.histogramPackage, bindings: [empty.indices, empty.counts]}).wait();
  assert.equal(done.value.outputs[0].bytes.byteLength, 0); empty.runtime.destroy();
  const ok = await histogramSetup(4, 3, [0, 1, 2, 1]);
  const wrongLength = await ok.runtime.createTypedStorage({elementType: 'u32', length: 5});
  await ok.runtime.write(wrongLength, new Uint8Array(20));
  assert.throws(() => ok.runtime.submitHistogram({histogramPackage: ok.histogramPackage, bindings: [wrongLength, ok.counts]}), {code: 'BOUNDS'});
  const square = await histogramSetup(3, 3, [0, 1, 2]);
  assert.throws(() => square.runtime.submitHistogram({histogramPackage: square.histogramPackage, bindings: [square.indices, square.indices]}), {code: 'ALIAS_CONFLICT'});
  square.runtime.destroy();
  assert.throws(() => ok.runtime.submitHistogram({histogramPackage: ok.histogramPackage, bindings: [ok.indices]}), {code: 'BINDING_COUNT'});
  const signed = await ok.runtime.createTypedStorage({elementType: 'i32', length: 3}); await ok.runtime.write(signed, new Uint8Array(12));
  assert.throws(() => ok.runtime.submitHistogram({histogramPackage: ok.histogramPackage, bindings: [ok.indices, signed]}), {code: 'TYPE_MISMATCH'});
  assert.throws(() => ok.runtime.submitHistogram({histogramPackage: {kind: 'KhanHistogramPackage'}, bindings: [ok.indices, ok.counts]}), {code: 'HISTOGRAM_PACKAGE'});
  const control = await ok.runtime.submitHistogram({histogramPackage: ok.histogramPackage, bindings: [ok.indices, ok.counts]}).wait();
  assert.deepEqual([...new Uint32Array(control.value.outputs[0].bytes.buffer)], [1, 2, 1], 'control: the same setup succeeds');
  ok.runtime.destroy();
});

/* ---------- gpu.atomic.add through the elementwise WGSL target ---------- */
const atomicSources = {
  histogram: {file: 'atomic-histogram-u32.kh', element: 'u32'},
  scatter: {file: 'atomic-scatter-add-i32.kh', element: 'i32'},
};
const atomicCache = new Map();
async function atomicKernel(name) {
  if (atomicCache.has(name)) return atomicCache.get(name);
  const output = join(work, `${name}.wgsl`);
  run(compiler, ['build', examples(atomicSources[name].file), '--target', 'webgpu-wgsl', '-o', output]);
  assert.match(run('naga', ['--capabilities', 'none', output]).stdout + run('naga', ['--capabilities', 'none', output]).stderr, /Validation successful/);
  const code = new Uint8Array(readFileSync(output)), reflection = JSON.parse(readFileSync(join(work, `${name}.reflect.json`), 'utf8'));
  const entry = {code, reflection, sha256: sha256(code), package: await loadKernelPackage(code, reflection, {sha256: sha256(code)})};
  atomicCache.set(name, entry); return entry;
}
/** Independent model: ascending invocations, relaxed modulo-2^32 adds, per-add bounds check, minimum failing invocation in the fault word. */
function atomicModel({reflection, buffers}) {
  const name = Buffer.from(reflection.entryPoint.slice('khan_kernel_'.length), 'hex').toString();
  const count = reflection.bindings.length - 2, length = new DataView(buffers[count].bytes.buffer).getUint32(0, true);
  const words = index => new Uint32Array(buffers[index].bytes.buffer, buffers[index].bytes.byteOffset, buffers[index].bytes.byteLength / 4);
  const fault = words(count + 1);
  let first = 0xffffffff;
  const bins = words(name === 'atomic_histogram' ? 1 : 2);
  for (let i = 0; i < length; i++) {
    const [index, value] = name === 'atomic_histogram' ? [words(0)[i], 1] : [words(0)[i], words(1)[i]];
    if (index >= bins.length) { first = Math.min(first, i); continue; }
    bins[index] = (bins[index] + value) >>> 0;
  }
  fault[0] = first;
}
async function atomicSetup(name, length, bins, inputs) {
  const kernel = await atomicKernel(name), gpu = createFakeGpu({kernelModel: atomicModel});
  const runtime = await GpuRuntime.create({gpu: gpu.gpu, kernelPackage: kernel.package, budgetBytes: 1 << 22});
  const make = async (elementType, count, values) => { const handle = await runtime.createTypedStorage({elementType, length: count}); if (count) await runtime.write(handle, new Uint8Array((elementType === 'i32' ? new Int32Array(values) : new Uint32Array(values)).buffer)); return handle; };
  const handles = name === 'histogram'
    ? [await make('u32', length, inputs.indices), await make('u32', bins, inputs.base ?? new Array(bins).fill(0))]
    : [await make('u32', length, inputs.indices), await make('i32', length, inputs.values), await make('i32', bins, inputs.base ?? new Array(bins).fill(0))];
  return {kernel, gpu, runtime, handles};
}

test('atomic kernels: the compiler emits atomic arrays, per-add bounds checks and a distinct ABI that Naga accepts', async () => {
  for (const name of Object.keys(atomicSources)) {
    const {code, reflection} = await atomicKernel(name), text = new TextDecoder().decode(code);
    assert.equal(reflection.abiVersion, ATOMIC_KERNEL_ABI);
    assert.match(reflection.buildId, /^private-sha256-[a-f0-9]{16}$/);
    assert.match(text, new RegExp(`array<atomic<${atomicSources[name].element}>>`));
    assert.match(text, /if \(v\d+ >= arrayLength\(&b\d+\)\) \{\n    _ = atomicMin\(&fault, i\);\n    return;/);
    assert.match(text, /_ = atomicAdd\(&b\d+\[v\d+\], v\d+\);/);
    const atomics = reflection.bindings.filter(binding => binding.atomic);
    assert.equal(atomics.length, 1); assert.equal(atomics[0].access, 'read_write'); assert.equal(atomics[0].elementType, atomicSources[name].element);
    assert.deepEqual(reflection.atomics.bindings, [reflection.bindings.indexOf(atomics[0])]);
    // The atomic binding is exempt from the per-lane shortness guard; plain bindings keep it.
    const guard = text.match(/if \((i >= arrayLength[^)]*\)(?: \|\| i >= arrayLength\(&b\d+\))*)\) \{\n    _ = atomicMin/);
    assert.ok(guard, 'plain bindings keep the shortness guard');
    assert.ok(!guard[1].includes(`&b${reflection.atomics.bindings[0]})`), 'atomic binding is not in the guard');
  }
});

test('atomic kernel package: strict ABI refuses every reflection mutant and the wrong ABI cannot masquerade', async () => {
  const {code, reflection, sha256: digest} = await atomicKernel('histogram');
  const resign = async mutated => {
    // Rewrite both the sidecar and the embedded semantic record so only the schema rule under test can refuse it.
    const text = new TextDecoder().decode(code).split('\n').map(line => line.startsWith('// khan.abi ') ? `// khan.abi ${JSON.stringify({schemaVersion: 1, kind: 'khan-wgsl-abi', reflection: mutated})}` : line).join('\n');
    const bytes = new TextEncoder().encode(text);
    return loadKernelPackage(bytes, mutated, {sha256: sha256(bytes)});
  };
  const mutate = edit => { const copy = structuredClone(reflection); edit(copy); return copy; };
  await resign(structuredClone(reflection));  // control: re-signing an unmodified reflection loads
  const atomicSlot = reflection.atomics.bindings[0];
  for (const [label, edit] of [
    ['atomic flag on a read binding', r => { r.bindings[0].atomic = true; }],
    ['atomic flag false', r => { r.bindings[atomicSlot].atomic = false; }],
    ['atomic flag on f32 element', r => { r.bindings[atomicSlot].elementType = 'f32'; }],
    ['missing atomics section', r => { delete r.atomics; }],
    ['atomics lists another binding', r => { r.atomics.bindings = [0]; }],
    ['atomics extent rule changed', r => { r.atomics.extent = 'logical-length'; }],
    ['atomics unknown field', r => { r.atomics.extra = 1; }],
    ['atomics fault key changed', r => { r.atomics.faultKey = 'operation-index'; }],
    ['plain build id format', r => { r.buildId = 'private-fnv64-0123456789abcdef'; }],
    ['no atomic binding at all', r => { delete r.bindings[atomicSlot].atomic; r.atomics.bindings = []; }],
  ]) await assert.rejects(resign(mutate(edit)), {name: 'KernelPackageError'}, label);
  // The same reflection under the plain ABI name is refused: an atomics section is not part of elementwise-wgsl-0.
  await assert.rejects(resign(mutate(r => { r.abiVersion = 'elementwise-wgsl-0'; })), {name: 'KernelPackageError'});
  await assert.rejects(loadKernelPackage(code, reflection, {sha256: '1'.repeat(64)}), {code: 'KERNEL_DIGEST'});
  assert.equal((await loadKernelPackage(code, reflection, {sha256: digest})).snapshot().abiVersion, ATOMIC_KERNEL_ABI);
});

test('atomic histogram runtime: the bin buffer may be shorter than the logical length, adds accumulate onto the base modulo 2^32 and the result is the whole binding', async () => {
  const indices = [0, 3, 3, 3, 1, 3, 0, 3, 2, 3, 3];                    // 11 lanes, 4 bins: all collide on bin 3
  const base = [10, 0xfffffffe, 0, 7];
  const {kernel, gpu, runtime, handles} = await atomicSetup('histogram', indices.length, 4, {indices, base});
  const result = await runtime.submitKernel({kernelPackage: kernel.package, bindings: handles, parameters: [], length: indices.length}).wait();
  const expected = base.slice(); for (const index of indices) expected[index] = (expected[index] + 1) >>> 0;
  assert.equal(result.value.outputs.length, 1); assert.equal(result.value.outputs[0].bytes.byteLength, 16, 'the whole atomic binding, not the logical length');
  assert.deepEqual([...new Uint32Array(result.value.outputs[0].bytes.buffer)], expected);
  assert.deepEqual(gpu.calls.find(call => call.name === 'dispatchWorkgroups').detail, {x: 1, y: 1, z: 1});
  runtime.destroy();
});

test('atomic scatter-add (i32) runtime: negative payloads wrap in two\'s complement and a plain binding still needs the logical length', async () => {
  const indices = [1, 0, 1, 1, 2, 0], values = [-5, 2147483647, 3, -2147483648, 9, 1];
  const {kernel, runtime, handles} = await atomicSetup('scatter', 6, 3, {indices, values, base: [0, 100, -1]});
  const result = await runtime.submitKernel({kernelPackage: kernel.package, bindings: handles, parameters: [], length: 6}).wait();
  const expected = new Int32Array([0, 100, -1]); indices.forEach((index, i) => { expected[index] = (expected[index] + values[i]) | 0; });
  assert.deepEqual([...new Int32Array(result.value.outputs[0].bytes.buffer)], [...expected]);
  const short = await runtime.createTypedStorage({elementType: 'u32', length: 4}); await runtime.write(short, new Uint8Array(16));
  assert.throws(() => runtime.submitKernel({kernelPackage: kernel.package, bindings: [short, handles[1], handles[2]], parameters: [], length: 6}), {code: 'BOUNDS'});
  runtime.destroy();
});

test('atomic runtime faults: minimum failing invocation, invalid outputs, host-resolved zero-extent binding, zero logical length reports no bytes', async () => {
  const {kernel, gpu, runtime, handles} = await atomicSetup('histogram', 6, 3, {indices: [0, 1, 5, 2, 7, 1]});  // 5 and 7 are out of range
  await assert.rejects(runtime.submitKernel({kernelPackage: kernel.package, bindings: handles, parameters: [], length: 6}).wait(), error => error.code === 'R005' && error.lane === 2 && error.hostResolved === undefined);
  assert.equal(runtime.inspect(handles[1]).validity, 'invalid');
  assert.equal(gpu.calls.filter(call => call.name === 'dispatchWorkgroups').length, 1, 'no replay');
  runtime.destroy();
  const empty = await atomicSetup('histogram', 3, 0, {indices: [0, 0, 0]});
  await assert.rejects(empty.runtime.submitKernel({kernelPackage: empty.kernel.package, bindings: empty.handles, parameters: [], length: 3}).wait(), error => error.code === 'R005' && error.lane === 0 && error.hostResolved === true);
  assert.equal(empty.gpu.calls.some(call => call.name === 'dispatchWorkgroups'), false);
  empty.runtime.destroy();
  const none = await atomicSetup('histogram', 0, 4, {indices: []});
  const result = await none.runtime.submitKernel({kernelPackage: none.kernel.package, bindings: none.handles, parameters: [], length: 0}).wait();
  assert.equal(result.value.outputs[0].bytes.byteLength, 0); assert.equal(none.gpu.calls.some(call => call.name === 'dispatchWorkgroups'), false);
  none.runtime.destroy();
});
