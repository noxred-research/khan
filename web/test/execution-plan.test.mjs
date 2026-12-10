import {test, before, after} from 'node:test';
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {validateWebManifest} from '../web-manifest.mjs';
import {planExecution, ExecutionPlanError} from '../execution-plan.mjs';
import {CAPABILITY_REASONS, POLICIES, SELECTION_TABLE, SelectionError, mintProbe} from '../implementation-selection.mjs';
import {adapterKind} from '../adapter-kind.mjs';
import {compilerPath} from './support.mjs';

// One table for the CPU feature-set and GPU choices (P011-T02). The manifests are real production web-dists built by the compiler:
// one with two kernels (`atomic_histogram` with no CPU entry, `vector_add_u32` with CPU entry `add`) and one CPU-only package.
const cli = compilerPath();
const kernels = name => fileURLToPath(new URL(`../../examples/gpu-ports/${name}`, import.meta.url));
let root, gpuManifest, cpuManifest;
before(() => {
  root = mkdtempSync(join(tmpdir(), 'khan-plan-'));
  writeFileSync(join(root, 'add.kh'), 'fn add(a i64, b i64) -> i64 { a b + } fn main() { 40 2 add println }');
  execFileSync(cli, ['build', join(root, 'add.kh'), '--target', 'wasm32-web', '--wasm-feature-sets', '--gpu-kernel', kernels('atomic-histogram-u32.kh'), '--gpu-kernel', `${kernels('vector-add-u32.kh')}:add`, '-o', join(root, 'gpu')], {stdio: 'pipe'});
  execFileSync(cli, ['build', join(root, 'add.kh'), '--target', 'wasm32-web', '--wasm-feature-sets', '-o', join(root, 'cpu')], {stdio: 'pipe'});
  gpuManifest = validateWebManifest(JSON.parse(readFileSync(join(root, 'gpu/khan.web.json'), 'utf8')));
  cpuManifest = validateWebManifest(JSON.parse(readFileSync(join(root, 'cpu/khan.web.json'), 'utf8')));
});
after(() => { rmSync(root, {recursive: true, force: true}); });

const ready = () => mintProbe({ready: true});
const failed = code => mintProbe({ready: false, code});
const code = fn => { try { fn(); } catch (error) { return error.code; } return 'no error'; };
// A host with every probed capability, and one without SIMD or threads, so the CPU side has something to choose between.
const full = {crossOriginIsolated: true};
const noSimd = {webAssembly: {validate: () => false, Memory: globalThis.WebAssembly.Memory}, crossOriginIsolated: false};

test('the manifest declares what the plan relies on: a kernel with and without a CPU entry, and a CPU-only package', () => {
  assert.deepEqual(gpuManifest.gpu.shaders.map(shader => [shader.entry, shader.fallback_entry]), [['atomic_histogram', null], ['vector_add_u32', 'add']]);
  assert.equal(cpuManifest.gpu, null);
});

test('every policy x probe outcome x declared CPU entry decision is a row of SELECTION_TABLE, with the table order, backend and reason', () => {
  const outcomes = [['ready', ready()], ...CAPABILITY_REASONS.map(reason => [reason, failed(reason)]), ['NOT_A_CAPABILITY', failed('SOMETHING_ELSE')]];
  const cases = [['no CPU entry', {kernel: 'atomic_histogram'}], ['CPU entry, equivalence none', {kernel: 'vector_add_u32'}],
    ['CPU entry, bit-exact', {kernel: 'vector_add_u32', cpuEquivalence: 'bit-exact'}], ['CPU entry, tolerance-declared', {kernel: 'vector_add_u32', cpuEquivalence: 'tolerance-declared'}]];
  let planned = 0, refused = 0;
  for (const policy of POLICIES) for (const [outcomeName, probe] of outcomes) for (const [caseName, extra] of cases) {
    const label = `${policy} / ${outcomeName} / ${caseName}`;
    const equivalentCpu = Boolean(extra.cpuEquivalence) && extra.kernel === 'vector_add_u32';
    let plan, error;
    try { plan = planExecution({manifest: gpuManifest, policy, probe, host: full, ...extra}); } catch (caught) { error = caught; }
    // The expected row, derived from the table's own `when` order: cpu-only first, then success, then the failure rows.
    const row = policy === 'cpu-only' ? 1 : outcomeName === 'ready' ? 2 : outcomeName === 'NOT_A_CAPABILITY' ? 6 : policy === 'gpu-required' ? 5 : equivalentCpu ? 3 : 4;
    const table = SELECTION_TABLE[row - 1];
    if (policy === 'cpu-only' && !equivalentCpu) { assert.equal(error?.code, 'NO_EQUIVALENT_FALLBACK', label); refused += 1; continue; }
    if (table.error) {
      assert.ok(error instanceof SelectionError, label);
      assert.equal(error.code, table.error === 'UNKNOWN_FAILURE' && outcomeName === 'NOT_A_CAPABILITY' ? 'UNKNOWN_FAILURE' : table.error, label);
      refused += 1;
      continue;
    }
    assert.equal(error, undefined, label);
    assert.equal(plan.table_order, table.order, label);
    assert.equal(plan.backend, table.backend, label);
    assert.equal(plan.reason, row === 3 ? outcomeName : table.reason, label);
    assert.equal(plan.cpu === null, plan.backend === 'gpu', `${label}: a CPU feature set is chosen exactly when the table picks the CPU`);
    planned += 1;
  }
  assert.equal(planned + refused, POLICIES.length * outcomes.length * cases.length);
  assert.ok(planned > 20 && refused > 20, `${planned} plans and ${refused} typed refusals`);
});

test('when the table picks the CPU the feature set comes from the same record, with every rejected candidate and what it lacked', () => {
  const rich = planExecution({manifest: gpuManifest, policy: 'prefer-gpu', probe: failed('GPU_UNAVAILABLE'), kernel: 'vector_add_u32', cpuEquivalence: 'bit-exact', host: full});
  assert.deepEqual({backend: rich.backend, reason: rich.reason, order: rich.table_order, entry: rich.cpu.entry, kernel: rich.kernel}, {backend: 'cpu', reason: 'GPU_UNAVAILABLE', order: 3, entry: 'add', kernel: 'vector_add_u32'});
  assert.ok(['threads', 'simd128', 'mvp'].includes(rich.cpu.feature_set));
  const poor = planExecution({manifest: gpuManifest, policy: 'prefer-gpu', probe: failed('GPU_UNAVAILABLE'), kernel: 'vector_add_u32', cpuEquivalence: 'bit-exact', host: noSimd});
  assert.equal(poor.cpu.feature_set, 'mvp');
  assert.deepEqual(poor.cpu.rejected.map(entry => entry.feature_set).sort(), ['simd128', 'threads']);
  assert.ok(poor.cpu.rejected.every(entry => entry.missing.length > 0));
  const gpu = planExecution({manifest: gpuManifest, policy: 'prefer-gpu', probe: ready(), kernel: 'vector_add_u32', cpuEquivalence: 'bit-exact', host: noSimd});
  assert.deepEqual({backend: gpu.backend, reason: gpu.reason, cpu: gpu.cpu}, {backend: 'gpu', reason: 'GPU_SELECTED', cpu: null});
});

test('equal-capability adapters that are software, withheld or hardware yield the identical plan; the kind is not an input', () => {
  const adapters = {
    software: {isFallbackAdapter: true, info: {vendor: 'google', architecture: 'swiftshader'}},
    withheld: {info: {vendor: '', architecture: ''}},
    hardware: {isFallbackAdapter: false, info: {vendor: 'nvidia', architecture: 'blackwell'}},
  };
  assert.deepEqual(Object.values(adapters).map(adapter => adapterKind(adapter).kind), ['fallback', 'withheld', 'non-fallback']);
  for (const policy of POLICIES) for (const outcome of [{ready: true}, {ready: false, code: 'FEATURE_UNAVAILABLE'}]) {
    const plans = Object.values(adapters).map(() => {
      try { return JSON.stringify(planExecution({manifest: gpuManifest, policy, probe: mintProbe(outcome), kernel: 'vector_add_u32', cpuEquivalence: 'bit-exact', host: full})); } catch (error) { return `${error.name}:${error.code}`; }
    });
    assert.equal(new Set(plans).size, 1, `${policy} ${JSON.stringify(outcome)}`);
  }
  // The only way a kind could enter is an option, and unknown options are refused.
  for (const smuggled of [{adapter: adapters.software}, {adapterKind: 'fallback'}, {isFallbackAdapter: true}, {url: 'https://example.invalid/?gpu=off'}, {userAgent: 'x'}]) {
    assert.equal(code(() => planExecution({manifest: gpuManifest, policy: 'prefer-gpu', probe: ready(), kernel: 'vector_add_u32', ...smuggled})), 'INVALID_OPTIONS', Object.keys(smuggled)[0]);
  }
});

test('the plan reads no ambient state: URL, storage, globals and user agent cannot change it', () => {
  const baseline = JSON.stringify(planExecution({manifest: gpuManifest, policy: 'prefer-gpu', probe: failed('GPU_UNAVAILABLE'), kernel: 'vector_add_u32', cpuEquivalence: 'bit-exact', host: full}));
  const saved = {location: globalThis.location, localStorage: globalThis.localStorage, flag: globalThis.__KHAN_FORCE_CPU__};
  try {
    globalThis.location = {search: '?gpu=off&backend=cpu', href: 'https://example.invalid/?gpu=off'};
    globalThis.localStorage = {getItem: () => 'cpu'};
    globalThis.__KHAN_FORCE_CPU__ = true;
    assert.equal(JSON.stringify(planExecution({manifest: gpuManifest, policy: 'prefer-gpu', probe: failed('GPU_UNAVAILABLE'), kernel: 'vector_add_u32', cpuEquivalence: 'bit-exact', host: full})), baseline);
  } finally { globalThis.location = saved.location; globalThis.localStorage = saved.localStorage; globalThis.__KHAN_FORCE_CPU__ = saved.flag; }
});

test('forged probes, unknown policies and kernels, missing declarations and unvalidated manifests are typed refusals', () => {
  const base = {manifest: gpuManifest, policy: 'prefer-gpu', kernel: 'vector_add_u32', cpuEquivalence: 'bit-exact', host: full};
  assert.equal(code(() => planExecution({...base, probe: Object.freeze({status: 'ready'})})), 'FORGED_PROBE');
  assert.equal(code(() => planExecution({...base, policy: 'sometimes-gpu', probe: ready()})), 'INVALID_POLICY');
  assert.equal(code(() => planExecution({...base, kernel: 'not_a_kernel', probe: ready()})), 'UNKNOWN_KERNEL');
  assert.equal(code(() => planExecution({...base, kernel: undefined, probe: ready()})), 'NO_GPU_DECLARATION');
  assert.equal(code(() => planExecution({...base, probe: ready(), manifest: JSON.parse(JSON.stringify(gpuManifest))})), 'INVALID_MANIFEST');
  assert.equal(code(() => planExecution(null)), 'INVALID_OPTIONS');
  assert.equal(code(() => planExecution({...base, kernel: 'atomic_histogram', policy: 'prefer-gpu', probe: failed('GPU_UNAVAILABLE')})), 'NO_EQUIVALENT_FALLBACK');
  assert.equal(code(() => planExecution({...base, policy: 'gpu-required', probe: failed('GPU_UNAVAILABLE')})), 'GPU_REQUIRED');
  assert.ok(new ExecutionPlanError('X', 'y') instanceof Error);
});

test('a CPU-only package plans only under cpu-only, and then reports the same table row and a CPU feature set', () => {
  const plan = planExecution({manifest: cpuManifest, policy: 'cpu-only', probe: failed('NOT_ATTEMPTED'), host: noSimd});
  assert.deepEqual({backend: plan.backend, reason: plan.reason, order: plan.table_order, kernel: plan.kernel, feature_set: plan.cpu.feature_set}, {backend: 'cpu', reason: 'CPU_ONLY_POLICY', order: 1, kernel: null, feature_set: 'mvp'});
  for (const policy of ['prefer-gpu', 'gpu-required']) assert.equal(code(() => planExecution({manifest: cpuManifest, policy, probe: ready()})), 'NO_GPU_DECLARATION');
});

test('at the runtime: software, withheld and hardware adapters of equal capability select identically through runSaxpy, for every policy and with and without a failing device', async () => {
  const {runSaxpy} = await import('../runtime.mjs');
  const {createFakeGpu} = await import('./fake-gpu.mjs');
  const args = {x: Float32Array.of(1, 2, 3), y: Float32Array.of(4, 5, 6), a: 2};
  const cpuFallback = {algorithm: (await import('../shaders/saxpy.mjs')).SAXPY_REFLECTION.algorithm, semanticEquivalence: 'bit-exact', run: ({x, y, a}) => Float32Array.from(x, (value, i) => Math.fround(Math.fround(a * value) + y[i]))};
  const kinds = {
    software: {isFallbackAdapter: true, adapterInfo: {vendor: 'google', architecture: 'swiftshader'}},
    withheld: {adapterInfo: {vendor: '', architecture: ''}},
    hardware: {isFallbackAdapter: false, adapterInfo: {vendor: 'nvidia', architecture: 'blackwell'}},
  };
  const outcomeOf = async (options, policy) => {
    try { const result = await runSaxpy({gpu: createFakeGpu(options).gpu, ...args, policy, cpuFallback}); return {backend: result.backend, reason: result.reason, order: result.selection_order, equivalence: result.semantic_equivalence, values: [...result.values]}; }
    catch (error) { return {error: error.code}; }
  };
  for (const policy of POLICIES) for (const [label, extra] of [['working device', {}], ['no adapter', {noAdapter: true}]]) {
    const results = [];
    for (const kind of Object.values(kinds)) results.push(JSON.stringify(await outcomeOf({...kind, ...extra}, policy)));
    assert.equal(new Set(results).size, 1, `${policy} / ${label}: ${results.join(' | ')}`);
  }
  assert.deepEqual(await outcomeOf(kinds.software, 'prefer-gpu'), {backend: 'webgpu', reason: 'GPU_SELECTED', order: 2, equivalence: 'reference', values: [6, 9, 12]});
});
