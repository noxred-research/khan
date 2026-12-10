import {test} from 'node:test';
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {mkdtempSync, readFileSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {GpuRuntime} from '../runtime.mjs';
import {KernelPackageError, STRUCTURED_KERNEL_ABI, loadKernelPackage} from '../kernel-package.mjs';
import {createFakeGpu} from './fake-gpu.mjs';
import {compilerPath} from './support.mjs';

// Proposed `structured-workgroup-0` packages (ABI structured-workgroup-wgsl-0) built by the real compiler and consumed
// by the browser runtime. No GPU runs here: the fake device's model is an independent JS statement of the documented
// semantics and does not execute WGSL. Real-device execution is web/qualification/run-webgpu-structured.mjs.
const examples = name => fileURLToPath(new URL(`../../examples/gpu-structured/${name}`, import.meta.url));
const gpuPorts = name => fileURLToPath(new URL(`../../examples/gpu-ports/${name}`, import.meta.url));
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const compiler = compilerPath();
const work = mkdtempSync(join(tmpdir(), 'khan-gpu-structured-'));
process.on('exit', () => rmSync(work, {recursive: true, force: true}));
function run(program, args, {allowFailure = false} = {}) {
  const result = spawnSync(program, args, {encoding: 'utf8', timeout: 120000});
  if (!allowFailure) assert.equal(result.status, 0, `${program} ${args.join(' ')}: ${result.stderr}`);
  return result;
}
const SOURCES = ['tile-reverse', 'tile-sum', 'tile-scan', 'tile-phases', 'tile-phase-workgroup', 'tile-gather', 'secret-mix'];
const cache = new Map();
async function structured(label, wg) {
  const key = `${label}/${wg}`;
  if (cache.has(key)) return cache.get(key);
  const output = join(work, `${label}-wg${wg}.wgsl`);
  run(compiler, ['build', examples(`${label}-u32.kh`), '--target', 'webgpu-wgsl', '--workgroup-size', String(wg), '-o', output]);
  const code = new Uint8Array(readFileSync(output)), reflection = JSON.parse(readFileSync(join(work, `${label}-wg${wg}.reflect.json`), 'utf8'));
  const entry = {output, code, reflection, sha256: sha256(code), package: await loadKernelPackage(code, reflection, {sha256: sha256(code)})};
  cache.set(key, entry); return entry;
}
/** Rewrites both the sidecar and the embedded semantic record so only the schema rule under test can refuse the package. */
async function resign(code, mutated) {
  const text = new TextDecoder().decode(code).split('\n').map(line => line.startsWith('// khan.abi ') ? `// khan.abi ${JSON.stringify({schemaVersion: 1, kind: 'khan-wgsl-abi', reflection: mutated})}` : line).join('\n');
  const bytes = new TextEncoder().encode(text);
  return loadKernelPackage(bytes, mutated, {sha256: sha256(bytes)});
}
const clone = value => structuredClone(value);

test('structured packages: every example builds at several workgroup sizes, Naga accepts it and the strict loader binds ABI, limits and digest', async () => {
  for (const label of SOURCES) {
    for (const wg of [1, 3, 33, 64, 100, 256]) {
      const {output, reflection, package: handle, sha256: digest} = await structured(label, wg);
      assert.equal(handle.snapshot().abiVersion, STRUCTURED_KERNEL_ABI);
      assert.equal(handle.snapshot().sha256, digest);
      assert.match(reflection.buildId, /^private-sha256-[a-f0-9]{16}$/);
      assert.deepEqual(reflection.workgroupSize, [wg, 1, 1]);
      const s = reflection.structured;
      assert.equal(s.profile, 'structured-workgroup-0');
      assert.equal(s.workgroupBytes, s.workgroupMemory.reduce((sum, row) => sum + row.bytes, 0));
      for (const row of s.workgroupMemory) { assert.equal(row.count, wg); assert.equal(row.bytes, 4 * wg); }
      assert.equal(reflection.requiredLimits.maxComputeWorkgroupStorageSize, Math.max(4, s.workgroupBytes));
      assert.ok(s.barriers.perInvocation >= s.barriers.static && s.barriers.static >= 0);
      assert.equal(Object.hasOwn(reflection, 'atomics'), false);
      assert.ok(reflection.bindings.every(binding => !Object.hasOwn(binding, 'atomic')));
      const text = readFileSync(output, 'utf8');
      assert.equal((text.match(/^ *workgroupBarrier\(\);$/gm) ?? []).length, s.barriers.perInvocation, `${label}/${wg}: unrolled textual barriers equal the reflected per-invocation count`);
      if (wg === 64 || wg === 256) assert.match(run('naga', ['--capabilities', 'none', output]).stdout + run('naga', ['--capabilities', 'none', output]).stderr, /Validation successful/);
    }
  }
  const secret = (await structured('secret-mix', 64)).reflection.structured.secretRoles;
  assert.ok(secret.length > 0, 'a secret-role example carries its identifiers');
  const {reflection, code, sha256: digest} = await structured('tile-phases', 64);
  assert.equal(reflection.parameters.length, 1); assert.equal(reflection.parameters[0].type, 'bool');
  await assert.rejects(loadKernelPackage(code, reflection, {sha256: '1'.repeat(64)}), {code: 'KERNEL_DIGEST'});
  await assert.rejects(loadKernelPackage(code, reflection), {code: 'KERNEL_DIGEST'});
  const sidecar = clone(reflection); sidecar.buildId = 'private-sha256-0123456789abcdef';
  await assert.rejects(loadKernelPackage(code, sidecar, {sha256: digest}), {code: 'KERNEL_ABI'}, 'a sidecar that differs from the embedded semantic record is refused');
  const edited = new TextEncoder().encode(new TextDecoder().decode(code).replace('  workgroupBarrier();\n', ''));
  await assert.rejects(loadKernelPackage(edited, reflection, {sha256: digest}), {code: 'KERNEL_DIGEST'}, 'a shader edit under unchanged reflection and digest is refused');
  assert.equal((await loadKernelPackage(code, reflection, {sha256: digest})).snapshot().buildId, reflection.buildId);
});

test('structured package: the divergent-control sources the compiler rejects never produce a package', () => {
  for (const name of ['divergent-in-repeat', 'divergent-loaded-data', 'divergent-local-index', 'divergent-nested', 'divergent-select-chain', 'divergent-tail-mask', 'early-return']) {
    const result = run(compiler, ['build', examples(`rejected/${name}.kh`), '--target', 'webgpu-wgsl', '--workgroup-size', '64', '-o', join(work, `${name}.wgsl`)], {allowFailure: true});
    assert.notEqual(result.status, 0, `${name} must be refused by the compiler`);
  }
});

test('structured package: strict closed schema refuses every reflection mutant with KERNEL_SCHEMA', async () => {
  const {code, reflection, sha256: digest} = await structured('tile-gather', 64);
  assert.equal((await resign(code, clone(reflection))).snapshot().abiVersion, STRUCTURED_KERNEL_ABI, 'control: re-signing an unmodified reflection loads');
  const refused = async (label, edit) => {
    const mutated = clone(reflection); edit(mutated);
    await assert.rejects(resign(code, mutated), error => error instanceof KernelPackageError && error.code === 'KERNEL_SCHEMA', label);
  };
  // Every key of every closed object removed, and one extra key added to each.
  for (const key of Object.keys(reflection)) await refused(`top-level ${key} removed`, r => { delete r[key]; });
  await refused('top-level extra key', r => { r.extra = 1; });
  for (const key of Object.keys(reflection.structured)) await refused(`structured.${key} removed`, r => { delete r.structured[key]; });
  await refused('structured extra key', r => { r.structured.extra = 1; });
  for (const key of Object.keys(reflection.structured.workgroupMemory[0])) await refused(`workgroupMemory.${key} removed`, r => { delete r.structured.workgroupMemory[0][key]; });
  await refused('workgroupMemory row extra key', r => { r.structured.workgroupMemory[0].extra = 1; });
  for (const key of Object.keys(reflection.structured.barriers)) await refused(`barriers.${key} removed`, r => { delete r.structured.barriers[key]; });
  await refused('barriers extra key', r => { r.structured.barriers.extra = 1; });
  for (const key of Object.keys(reflection.requiredLimits)) await refused(`requiredLimits.${key} removed`, r => { delete r.requiredLimits[key]; });
  await refused('requiredLimits extra key', r => { r.requiredLimits.maxComputeWorkgroupStorageSizeX = 1; });
  // Wrong counts, bytes and limits.
  await refused('count differs from the workgroup size', r => { r.structured.workgroupMemory[0].count = 63; });
  await refused('count above the workgroup size', r => { r.structured.workgroupMemory[0].count = 65; });
  await refused('bytes differ from 4 * count', r => { r.structured.workgroupMemory[0].bytes = 255; });
  await refused('workgroupBytes below the row sum', r => { r.structured.workgroupBytes = 252; });
  await refused('workgroupBytes above the row sum', r => { r.structured.workgroupBytes = 260; });
  await refused('workgroupBytes as a string', r => { r.structured.workgroupBytes = '256'; });
  await refused('storage limit below the reflected bytes', r => { r.requiredLimits.maxComputeWorkgroupStorageSize = 252; });
  await refused('storage limit above the reflected bytes', r => { r.requiredLimits.maxComputeWorkgroupStorageSize = 260; });
  await refused('storage limit zero', r => { r.requiredLimits.maxComputeWorkgroupStorageSize = 0; });
  await refused('five arrays exceed the array budget', r => { r.structured.workgroupMemory = [...Array(5)].map((_, i) => ({...r.structured.workgroupMemory[0], name: `t${i}`})); r.structured.workgroupBytes = 1280; r.requiredLimits.maxComputeWorkgroupStorageSize = 1280; });
  await refused('duplicate array names', r => { r.structured.workgroupMemory.push({...r.structured.workgroupMemory[0]}); r.structured.workgroupBytes = 512; r.requiredLimits.maxComputeWorkgroupStorageSize = 512; });
  await refused('workgroup memory above 16384 bytes', r => { r.structured.workgroupMemory = [...Array(4)].map((_, i) => ({...r.structured.workgroupMemory[0], name: `t${i}`, count: 64, bytes: 4096})); r.structured.workgroupBytes = 16384 + 4; r.requiredLimits.maxComputeWorkgroupStorageSize = 16388; });
  await refused('f32 workgroup array', r => { r.structured.workgroupMemory[0].element = 'f32'; });
  await refused('bool workgroup array', r => { r.structured.workgroupMemory[0].element = 'bool'; });
  await refused('array initialization claim changed', r => { r.structured.workgroupMemory[0].initialization = 'zero-initialized'; });
  await refused('array name not an identifier', r => { r.structured.workgroupMemory[0].name = '1tile'; });
  await refused('workgroupMemory not an array', r => { r.structured.workgroupMemory = {}; });
  // Barrier counts and protocol.
  await refused('static barriers above per-invocation', r => { r.structured.barriers.static = 2; r.structured.barriers.perInvocation = 1; });
  await refused('negative static barriers', r => { r.structured.barriers.static = -1; });
  await refused('fractional barrier count', r => { r.structured.barriers.perInvocation = 1.5; });
  await refused('unsafe barrier count', r => { r.structured.barriers.perInvocation = 2 ** 53; });
  await refused('barrier count as string', r => { r.structured.barriers.static = '1'; });
  await refused('barrier scope changed', r => { r.structured.barriers.scope = 'storage'; });
  await refused('barrier control claim changed', r => { r.structured.barriers.control = 'any'; });
  await refused('tail invocations may skip', r => { r.structured.barriers.tailInvocations = 'skip'; });
  // Fixed protocol strings.
  for (const [field, value] of [['profile', 'structured-workgroup-1'], ['loops', 'unbounded'], ['globalAccess', 'any-index'], ['inactiveLoad', 'undefined'], ['workgroupBounds', 'unchecked'], ['faultKey', 'first-seen'], ['secretLint', 'constant-time']]) await refused(`structured.${field} changed`, r => { r.structured[field] = value; });
  await refused('secretRoles not an array', r => { r.structured.secretRoles = 'x'; });
  await refused('secret role not a declared name', r => { r.structured.secretRoles = ['nothing']; });
  await refused('secret role duplicated', r => { r.structured.secretRoles = ['x', 'x']; });
  await refused('secret role not an identifier', r => { r.structured.secretRoles = ['x y']; });
  await refused('secret role not a string', r => { r.structured.secretRoles = [1]; });
  // ABI string, build id shape, atomics and atomic flags.
  await refused('ABI string wrong version', r => { r.abiVersion = 'structured-workgroup-wgsl-1'; });
  await refused('elementwise ABI with a structured section', r => { r.abiVersion = 'elementwise-wgsl-0'; });
  await refused('atomic ABI with a structured section', r => { r.abiVersion = 'elementwise-atomic-wgsl-0'; });
  await refused('elementwise ABI name over the structured limits', r => { r.abiVersion = 'elementwise-wgsl-0'; delete r.structured; });
  for (const buildId of ['private-fnv64-0123456789abcdef', 'private-sha256-0123456789abcde', 'private-sha256-0123456789abcdeg', 'private-sha256-0123456789ABCDEF', 'sha256-0123456789abcdef', 7]) await refused(`build id ${buildId}`, r => { r.buildId = buildId; });
  await refused('atomics section present', r => { r.atomics = {bindings: [2], extent: 'binding-independent-of-logical-length', index: 'checked-u32-per-operation', faultKey: 'invocation-index', order: 'relaxed', resultValue: 'none'}; });
  await refused('atomic flag on the output binding', r => { r.bindings[2].atomic = true; });
  await refused('atomic flag false on an input binding', r => { r.bindings[0].atomic = false; });
  // Binding, parameter and elementwise rules stay in force.
  await refused('f32 data binding', r => { r.bindings[0].elementType = 'f32'; });
  await refused('bool data binding', r => { r.bindings[1].elementType = 'bool'; });
  await refused('binding access changed', r => { r.bindings[0].access = 'write'; });
  await refused('binding role changed', r => { r.bindings[0].role = 'uniform'; });
  await refused('binding usage changed', r => { r.bindings[2].usage = 132; });
  await refused('no writable binding', r => { r.bindings[2].access = 'read'; });
  await refused('binding count above the budget', r => { r.bindings.splice(2, 0, ...[...Array(5)].map((_, i) => ({...r.bindings[1], binding: 2 + i, name: `extra${i}`}))); });
  await refused('workgroup size above 256', r => { r.workgroupSize = [257, 1, 1]; });
  await refused('workgroup size Y not 1', r => { r.workgroupSize = [64, 2, 1]; });
  await refused('dispatch contract changed', r => { r.dispatchContract.workgroupsY = 2; });
  await refused('fault protocol changed', r => { r.faultProtocol.kind = 'bounds-any-lane-v0'; });
  await refused('numeric contract changed', r => { r.numericContract.integerMode = 'saturating'; });
  await refused('float domain required by a structured package', r => { r.numericContract.requiresFloatDomain = true; });
  await refused('required features present', r => { r.requiredFeatures = ['shader-f16']; });
  await refused('zero-length protocol changed', r => { r.zeroLength = 'dispatch-empty'; });
  await refused('more than 16 scalar parameters', r => {
    r.parameters = [...Array(17)].map((_, i) => ({name: `p${i}`, type: 'u32', wireType: 'u32', offset: 4 + 4 * i}));
    r.parameterBytes = 80; r.bindings[3].elementBytes = 80; r.requiredLimits.maxUniformBufferBindingSize = 80;
  });
  const flagged = await structured('tile-phases', 64);
  const withFloat = clone(flagged.reflection); withFloat.parameters[0].type = 'f32'; withFloat.parameters[0].wireType = 'f32'; withFloat.numericContract.requiresFloatDomain = true;
  await assert.rejects(resign(flagged.code, withFloat), {code: 'KERNEL_SCHEMA'}, 'an f32 scalar is not admitted by the structured profile');
  assert.equal((await loadKernelPackage(code, reflection, {sha256: digest})).snapshot().abiVersion, STRUCTURED_KERNEL_ABI);
});

test('elementwise and atomic ABIs keep their closed schemas next to the structured ABI', async () => {
  const output = join(work, 'vector-add.wgsl');
  run(compiler, ['build', gpuPorts('vector-add-u32.kh'), '--target', 'webgpu-wgsl', '-o', output]);
  const code = new Uint8Array(readFileSync(output)), reflection = JSON.parse(readFileSync(join(work, 'vector-add.reflect.json'), 'utf8'));
  assert.equal(reflection.abiVersion, 'elementwise-wgsl-0');
  assert.equal((await loadKernelPackage(code, reflection, {sha256: sha256(code)})).snapshot().abiVersion, 'elementwise-wgsl-0');
  for (const [label, edit] of [
    ['structured section on an elementwise package', r => { r.structured = {}; }],
    ['workgroup storage limit on an elementwise package', r => { r.requiredLimits.maxComputeWorkgroupStorageSize = 4; }],
    ['sha256 build id on an elementwise package', r => { r.buildId = 'private-sha256-0123456789abcdef'; }],
    ['atomic flag on an elementwise binding', r => { r.bindings[0].atomic = true; }],
  ]) {
    const mutated = clone(reflection); edit(mutated);
    await assert.rejects(resign(code, mutated), {code: 'KERNEL_SCHEMA'}, label);
  }
});

/* ---------- fake-device protocol (independent JS model of the documented semantics; it does not execute WGSL) ---------- */
function structuredModel({reflection, buffers}) {
  const name = Buffer.from(reflection.entryPoint.slice('khan_kernel_'.length), 'hex').toString();
  const count = reflection.bindings.length - 2, wg = reflection.workgroupSize[0];
  const length = new DataView(buffers[count].bytes.buffer).getUint32(0, true);
  const words = index => new Uint32Array(buffers[index].bytes.buffer, buffers[index].bytes.byteOffset, buffers[index].bytes.byteLength / 4);
  const names = reflection.bindings.slice(0, count).map(binding => binding.name);
  const x = words(names.indexOf('x')), y = words(names.indexOf('y')), fault = words(count + 1);
  let first = 0xffffffff;
  for (let w = 0; w * wg < length; w++) {
    const tile = Array.from({length: wg}, (_, l) => w * wg + l < length ? x[w * wg + l] : 0);
    for (let l = 0; l < wg && w * wg + l < length; l++) {
      const g = w * wg + l;
      if (name === 'tile_reverse') y[g] = tile[wg - 1 - l];
      else if (name === 'tile_gather') {
        const pick = words(names.indexOf('pick'))[g];
        if (pick >= wg) { first = Math.min(first, g); y[g] = 0; } else y[g] = tile[pick];
      } else throw new Error(`no model for ${name}`);
    }
  }
  fault[0] = first;
}
async function setup(label, wg, {length, x, pick, yExtra = 0, xExtra = 0, fakeOptions = {}}) {
  const kernel = await structured(label, wg), fake = createFakeGpu({kernelModel: structuredModel, ...fakeOptions});
  const runtime = await GpuRuntime.create({gpu: fake.gpu, kernelPackage: kernel.package, budgetBytes: 1 << 24});
  const make = async (elementType, count, values = []) => {
    const handle = await runtime.createTypedStorage({elementType, length: count});
    if (count) await runtime.write(handle, new Uint8Array(new Uint32Array(Array.from({length: count}, (_, i) => values[i] ?? 0xa5a5a5a5)).buffer));
    return handle;
  };
  const handles = {x: await make('u32', length + xExtra, x), y: await make('u32', length + yExtra, new Array(length + yExtra).fill(0x5eed5eec))};
  if (pick) handles.pick = await make('u32', length + xExtra, pick);
  const ordered = kernel.reflection.bindings.slice(0, -2).map(binding => handles[binding.name]);
  return {kernel, fake, runtime, handles, ordered, make};
}
const reverseOf = (x, wg, length) => { const out = []; for (let g = 0; g < length; g++) { const w = Math.floor(g / wg), l = g % wg; const at = w * wg + wg - 1 - l; out.push(at < length ? x[at] : 0); } return out; };

test('structured runtime: dispatch is ceil(length/workgroup), the device is asked for the workgroup-storage limit and every writable binding is read back over the logical extent', async () => {
  for (const wg of [64, 33, 1, 256]) {
    for (const length of [1, wg - 1, wg, wg + 1, 3 * wg + 5, 1025]) {
      if (length < 1) continue;
      const x = Array.from({length}, (_, i) => (Math.imul(i + 1, 0x9e3779b1) | 1) >>> 0);
      const {kernel, fake, runtime, ordered, handles} = await setup('tile-reverse', wg, {length, x, yExtra: 7, xExtra: 3});
      const result = await runtime.submitKernel({kernelPackage: kernel.package, bindings: ordered, parameters: [], length}).wait();
      const device = fake.calls.find(call => call.name === 'requestDevice').detail.requiredLimits;
      assert.equal(device.maxComputeWorkgroupStorageSize, Math.max(4, 4 * wg), 'the runtime requests the reflected workgroup-storage limit');
      assert.equal(device.maxComputeWorkgroupSizeX, wg); assert.equal(device.maxComputeInvocationsPerWorkgroup, wg);
      assert.deepEqual(fake.calls.filter(call => call.name === 'dispatchWorkgroups').map(call => call.detail), [{x: Math.ceil(length / wg), y: 1, z: 1}], `wg ${wg} length ${length}`);
      assert.equal(result.value.outputs.length, 1); assert.equal(result.value.outputs[0].name, 'y'); assert.equal(result.value.outputs[0].bytes.byteLength, length * 4, 'logical extent only, not the padded binding');
      assert.deepEqual([...new Uint32Array(result.value.outputs[0].bytes.buffer)], reverseOf(x, wg, length));
      assert.equal(fake.calls.filter(call => call.name === 'compilerKernelCpuModel').length, 1);
      assert.equal(runtime.inspect(handles.y).validity, 'valid');
      runtime.destroy();
    }
  }
});

test('structured runtime: zero length dispatches nothing and reports empty outputs for every writable binding', async () => {
  const {kernel, fake, runtime, ordered, handles} = await setup('tile-reverse', 64, {length: 0, yExtra: 4, xExtra: 4});
  const result = await runtime.submitKernel({kernelPackage: kernel.package, bindings: ordered, parameters: [], length: 0}).wait();
  assert.equal(fake.calls.some(call => call.name === 'dispatchWorkgroups'), false);
  assert.equal(result.value.outputs.length, 1); assert.equal(result.value.outputs[0].bytes.byteLength, 0);
  assert.deepEqual([...await runtime.readTyped(handles.y)], new Array(4).fill(0x5eed5eec), 'the destination is untouched');
  runtime.destroy();
});

test('structured runtime: the fault word is read back, the minimum failing invocation is reported and every output is invalid', async () => {
  const wg = 64, length = 130;
  const x = Array.from({length}, (_, i) => i + 1), pick = Array.from({length}, (_, i) => i % wg);
  pick[97] = 64; pick[2] = 70; pick[120] = 0xffffffff;   // 2 is the minimum failing invocation
  const {kernel, fake, runtime, ordered, handles} = await setup('tile-gather', wg, {length, x, pick});
  await assert.rejects(runtime.submitKernel({kernelPackage: kernel.package, bindings: ordered, parameters: [], length}).wait(), error => error.code === 'R005' && error.lane === 2 && error.hostResolved === undefined);
  assert.ok(fake.calls.some(call => call.name === 'copyBufferToBuffer' && call.detail.length === 4), 'the 4-byte fault word is copied for readback');
  assert.equal(runtime.inspect(handles.y).validity, 'invalid');
  await assert.rejects(runtime.readTyped(handles.y), {code: 'INVALID_RESULT'});
  assert.equal(fake.calls.filter(call => call.name === 'dispatchWorkgroups').length, 1, 'no replay');
  runtime.destroy();
  // In range everywhere: no fault, the gather result equals tile[pick].
  const ok = await setup('tile-gather', wg, {length, x, pick: Array.from({length}, (_, i) => (i * 7) % wg)});
  const result = await ok.runtime.submitKernel({kernelPackage: ok.kernel.package, bindings: ok.ordered, parameters: [], length}).wait();
  const got = new Uint32Array(result.value.outputs[0].bytes.buffer);
  for (let g = 0; g < length; g++) { const w = Math.floor(g / wg); const at = w * wg + (g * 7) % wg; assert.equal(got[g], at < length ? x[at] : 0, `lane ${g}`); }
  ok.runtime.destroy();
});

test('structured runtime: a forged fault word is a protocol violation; the fault word may name only an active invocation', async () => {
  const length = 10, x = Array.from({length}, (_, i) => i + 1);
  for (const [lane, code] of [[length - 1, 'R005'], [length, 'FAULT_PROTOCOL'], [99, 'FAULT_PROTOCOL'], [0, 'R005']]) {
    const {kernel, fake, runtime, ordered} = await setup('tile-reverse', 64, {length, x});
    fake.faultLane = lane;
    await assert.rejects(runtime.submitKernel({kernelPackage: kernel.package, bindings: ordered, parameters: [], length}).wait(), error => error.code === code && (code !== 'R005' || error.lane === lane), `fault word ${lane}`);
    runtime.destroy();
  }
});

test('structured runtime: bindings must cover the logical length, match the reflected element type, be distinct and complete', async () => {
  const wg = 64, length = 70, x = Array.from({length}, (_, i) => i + 1);
  const {kernel, runtime, handles, ordered, make} = await setup('tile-reverse', wg, {length, x});
  const call = bindings => runtime.submitKernel({kernelPackage: kernel.package, bindings, parameters: [], length});
  const short = await make('u32', length - 1, x), shortY = await make('u32', length - 1);
  assert.throws(() => call([short, handles.y]), {code: 'BOUNDS'}, 'under-sized input');
  assert.throws(() => call([handles.x, shortY]), {code: 'BOUNDS'}, 'under-sized output');
  assert.throws(() => call([handles.x, handles.x]), {code: 'ALIAS_CONFLICT'});
  assert.throws(() => call([handles.x]), {code: 'BINDING_COUNT'});
  assert.throws(() => call([handles.x, handles.y, handles.y]), {code: 'BINDING_COUNT'});
  const signed = await runtime.createTypedStorage({elementType: 'i32', length}); await runtime.write(signed, new Uint8Array(length * 4));
  assert.throws(() => call([handles.x, signed]), {code: 'TYPE_MISMATCH'});
  assert.throws(() => runtime.submitKernel({kernelPackage: kernel.package, bindings: ordered, parameters: [true], length}), {code: 'KERNEL_PARAMETERS'}, 'tile-reverse takes no scalar');
  const control = await call(ordered).wait();
  assert.equal(control.value.outputs[0].bytes.byteLength, length * 4, 'control: the same setup succeeds');
  runtime.destroy();
  // The bool scalar of tile-phases is packed as canonical u32 0/1 and must be a boolean.
  const phases = await structured('tile-phases', 64);
  const fake = createFakeGpu({kernelModel: ({buffers}) => { new DataView(buffers[2].bytes.buffer).getUint32(4, true); }});
  const pr = await GpuRuntime.create({gpu: fake.gpu, kernelPackage: phases.package, budgetBytes: 1 << 20});
  const px = await pr.createTypedStorage({elementType: 'u32', length: 4}); await pr.write(px, new Uint8Array(16));
  const py = await pr.createTypedStorage({elementType: 'u32', length: 4}); await pr.write(py, new Uint8Array(16));
  for (const bad of [[], [1], ['true'], [true, true]]) assert.throws(() => pr.submitKernel({kernelPackage: phases.package, bindings: [px, py], parameters: bad, length: 4}), {code: 'KERNEL_PARAMETERS'});
  await pr.submitKernel({kernelPackage: phases.package, bindings: [px, py], parameters: [true], length: 4}).wait();
  const params = fake.calls.filter(call => call.name === 'writeBuffer' && call.detail.size === 16);
  assert.ok(params.length > 0);
  pr.destroy();
});

test('structured runtime: a device that cannot grant the workgroup-storage limit is refused before any kernel runs', async () => {
  const kernel = await structured('tile-reverse', 64);
  const lowAdapter = createFakeGpu({limits: {maxComputeWorkgroupStorageSize: 128}, kernelModel: structuredModel});
  await assert.rejects(GpuRuntime.create({gpu: lowAdapter.gpu, kernelPackage: kernel.package}), {code: 'LIMIT_UNAVAILABLE'});
  const lowGrant = createFakeGpu({grantedLimits: {maxComputeWorkgroupStorageSize: 128}, kernelModel: structuredModel});
  await assert.rejects(GpuRuntime.create({gpu: lowGrant.gpu, kernelPackage: kernel.package}), {code: 'LIMIT_UNAVAILABLE'});
  assert.ok(lowGrant.calls.some(call => call.name === 'destroyDevice'), 'the under-granted device is destroyed');
  const exact = createFakeGpu({limits: {maxComputeWorkgroupStorageSize: 256}, grantedLimits: {maxComputeWorkgroupStorageSize: 256}, kernelModel: structuredModel});
  (await GpuRuntime.create({gpu: exact.gpu, kernelPackage: kernel.package})).destroy();
  const large = await structured('tile-reverse', 256);
  const tooSmall = createFakeGpu({limits: {maxComputeInvocationsPerWorkgroup: 128}, kernelModel: structuredModel});
  await assert.rejects(GpuRuntime.create({gpu: tooSmall.gpu, kernelPackage: large.package}), {code: 'LIMIT_UNAVAILABLE'}, 'a workgroup larger than the adapter allows is refused');
});
