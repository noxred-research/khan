import {test, before, after} from 'node:test';
import assert from 'node:assert/strict';
import {execFileSync, spawnSync} from 'node:child_process';
import {cpSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath, pathToFileURL} from 'node:url';
import {validateWebManifest, verifyWebAssets} from '../web-manifest.mjs';
import {hashedFile, refreshBuildId} from '../web-manifest-builder.mjs';
import {kernelPackageData} from '../kernel-package.mjs';
import {compilerPath} from './support.mjs';

// The web-dist `gpu` section: `khan build ... --gpu-kernel` lists each WGSL kernel and its reflection as hashed assets,
// the loader verifies them strictly before a device sees them, and every mutant is refused with a stable code.
const cli = compilerPath();
const examples = name => fileURLToPath(new URL(`../../examples/gpu-ports/${name}`, import.meta.url));
let root, dist;
const mediaTypeOf = path => path.endsWith('.wasm') ? 'application/wasm' : path.endsWith('.wgsl') ? 'text/wgsl' : path.endsWith('.json') ? 'application/json' : 'text/javascript';
const code = async fn => { try { await fn(); } catch (error) { return error.code ?? error.message; } return 'no error'; };
const readManifest = directory => JSON.parse(readFileSync(join(directory, 'khan.web.json'), 'utf8'));
const readBytes = directory => async path => new Uint8Array(readFileSync(join(directory, path)));
function listFiles(directory, prefix = '') {
  return readdirSync(directory, {withFileTypes: true}).flatMap(entry => entry.isDirectory() ? listFiles(join(directory, entry.name), `${prefix}${entry.name}/`) : [`${prefix}${entry.name}`]);
}
const copy = name => { const target = join(root, name); cpSync(dist, target, {recursive: true}); return target; };
/** A fetch over a directory with per-path overrides (bytes and Content-Type). */
const serve = (directory, overrides = {}) => async url => {
  const path = new URL(url).pathname.slice('/dist/'.length);
  const bytes = overrides[path] ?? (existsSync(join(directory, path)) ? readFileSync(join(directory, path)) : undefined);
  if (!bytes) return {ok: false, status: 404};
  return {ok: true, status: 200, headers: new Headers({'content-type': overrides[`type:${path}`] ?? mediaTypeOf(path)}), arrayBuffer: async () => Uint8Array.from(bytes).buffer};
};
async function loaderFor(directory) {
  const manifest = readManifest(directory);
  return (await import(pathToFileURL(join(directory, manifest.package.loader)).href)).loadWebPackage;
}

before(() => {
  root = mkdtempSync(join(tmpdir(), 'khan-gpu-dist-'));
  writeFileSync(join(root, 'add.kh'), 'fn add(a i64, b i64) -> i64 { a b + } fn main() { 40 2 add println }');
  dist = join(root, 'dist');
  execFileSync(cli, ['build', join(root, 'add.kh'), '--target', 'wasm32-web', '--wasm-feature-sets',
    '--gpu-kernel', examples('atomic-histogram-u32.kh'), '--gpu-kernel', `${examples('vector-add-u32.kh')}:add`, '-o', dist], {stdio: 'pipe'});
});
after(() => { rmSync(root, {recursive: true, force: true}); });

test('the producer lists every kernel and reflection as hashed assets of a webgpu manifest and the standalone emission is byte-identical', async () => {
  const manifest = validateWebManifest(readManifest(dist));
  assert.equal(manifest.authorities.target, 'webgpu');
  assert.deepEqual(manifest.gpu.shaders.map(shader => shader.entry), ['atomic_histogram', 'vector_add_u32']);
  assert.deepEqual(manifest.gpu.shaders.map(shader => shader.fallback_entry), [null, 'add']);
  for (const shader of manifest.gpu.shaders) {
    assert.match(shader.wgsl, /^wgsl\/[A-Za-z0-9_-]+\.[a-f0-9]{12}\.wgsl$/); assert.match(shader.reflection, /^reflection\/[A-Za-z0-9_-]+\.[a-f0-9]{12}\.json$/);
    assert.deepEqual(shader.workgroup_size, [64, 1, 1]);
    assert.equal(manifest._files.get(shader.wgsl).entry, shader.entry); assert.equal(manifest._files.get(shader.wgsl).media_type, 'text/wgsl');
    // Same bytes as `--target webgpu-wgsl` writes for the kernel.
    const standalone = join(root, `${shader.entry}.wgsl`);
    execFileSync(cli, ['build', examples(shader.entry === 'atomic_histogram' ? 'atomic-histogram-u32.kh' : 'vector-add-u32.kh'), '--target', 'webgpu-wgsl', '-o', standalone], {stdio: 'pipe'});
    assert.deepEqual(readFileSync(join(dist, shader.wgsl)), readFileSync(standalone));
    assert.deepEqual(readFileSync(join(dist, shader.reflection)), readFileSync(join(root, `${shader.entry}.reflect.json`)));
  }
  const inspected = await verifyWebAssets(manifest, readBytes(dist), {listFiles: async () => listFiles(dist)});
  assert.equal(inspected.size, 3, 'the three Wasm modules are still inspected');
  assert.ok(listFiles(dist).some(path => path.startsWith('js/kernel-package.')), 'the loader closure embeds the kernel-package validator');
  // A CPU-only dist keeps a null gpu section and the cpu-only target.
  const cpu = join(root, 'cpu-dist');
  execFileSync(cli, ['build', join(root, 'add.kh'), '--target', 'wasm32-web', '--wasm-feature-sets', '-o', cpu], {stdio: 'pipe'});
  assert.equal(readManifest(cpu).gpu, null); assert.equal(readManifest(cpu).authorities.target, 'cpu-only');
});

test('the dist loader verifies and returns a kernel package; the CPU fallback entry exists in the Wasm module', async () => {
  const manifest = readManifest(dist), loadWebPackage = await loaderFor(dist);
  const loaded = await loadWebPackage({baseUrl: 'https://cdn.example.test/dist/', fetch: serve(dist), output() {}});
  assert.deepEqual(loaded.gpu.shaders.map(shader => shader.entry), ['atomic_histogram', 'vector_add_u32']);
  assert.ok(loaded.package.entry_points.includes('add'));
  const kernel = await loaded.gpu.loadKernel('vector_add_u32');
  assert.equal(kernel.fallback_entry, 'add'); assert.equal(kernel.kernelPackage.snapshot().abiVersion, 'elementwise-wgsl-0');
  const atomic = await loaded.gpu.loadKernel('atomic_histogram');
  assert.equal(atomic.fallback_entry, null); assert.equal(atomic.kernelPackage.snapshot().abiVersion, 'elementwise-atomic-wgsl-0');
  // The verified inputs are returned as copies, so a runtime from another module graph can re-verify the same bytes.
  assert.equal(atomic.sha256, manifest.files.find(file => file.path === manifest.gpu.shaders[0].wgsl).sha256);
  assert.equal(atomic.reflection.abiVersion, 'elementwise-atomic-wgsl-0'); assert.ok(atomic.wgsl instanceof Uint8Array);
  const {loadKernelPackage} = await import('../kernel-package.mjs');
  assert.equal((await loadKernelPackage(atomic.wgsl, atomic.reflection, {sha256: atomic.sha256})).snapshot().sha256, atomic.sha256);
  assert.throws(() => kernelPackageData(atomic.kernelPackage), /unknown or unverified/, 'a handle from the dist module graph is not valid in another graph');
  assert.equal(await code(() => loaded.gpu.loadKernel('nope')), 'M022');
  assert.equal(manifest.gpu.shaders.length, 2);
  assert.equal(loaded.instance.call('add', [40n, 2n]), 42n, 'control: the CPU path of the same package runs');
});

test('shader mutants are refused with stable codes before any device use', async () => {
  const base = readManifest(dist), [first, second] = base.gpu.shaders;
  const baseUrl = 'https://cdn.example.test/dist/';
  const load = async (directory, entry = first.entry, overrides = {}) => (await (await loaderFor(directory))({baseUrl, fetch: serve(directory, overrides), output() {}})).gpu.loadKernel(entry);
  assert.equal((await load(dist)).entry, first.entry, 'control: the unmodified dist loads');
  // 1. A flipped byte in the WGSL.
  const flipped = Buffer.from(readFileSync(join(dist, first.wgsl))); flipped[40] ^= 1;
  assert.equal(await code(() => load(dist, first.entry, {[first.wgsl]: flipped})), 'V004');
  // 2. Truncated reflection.
  assert.equal(await code(() => load(dist, first.entry, {[first.reflection]: readFileSync(join(dist, first.reflection)).subarray(0, 100)})), 'V003');
  // 3. Wrong Content-Type on the shader.
  assert.equal(await code(() => load(dist, first.entry, {[`type:${first.wgsl}`]: 'text/plain'})), 'V013');
  // 4. Reflection of another shader under a consistent digest: mixed reflection/shader assets (the semantic record disagrees).
  const swapped = copy('swapped'); const manifest = readManifest(swapped);
  const foreign = readFileSync(join(swapped, second.reflection));
  const row = await hashedFile('reflection', first.entry, 'json', 'reflection', new Uint8Array(foreign), {entry: first.entry});
  manifest.files = manifest.files.filter(file => file.path !== first.reflection).concat(row);
  manifest.gpu.shaders[0].reflection = row.path; rmSync(join(swapped, first.reflection)); writeFileSync(join(swapped, row.path), foreign);
  await refreshBuildId(manifest); writeFileSync(join(swapped, 'khan.web.json'), JSON.stringify(manifest));
  assert.equal(await code(() => load(swapped)), 'V014');
  assert.equal(await code(async () => verifyWebAssets(validateWebManifest(readManifest(swapped)), readBytes(swapped))), 'V014');
  // 5. Row facts that disagree with the reflection.
  for (const [label, edit] of [['workgroup_size', m => { m.gpu.shaders[0].workgroup_size = [32, 1, 1]; }], ['bindings', m => { m.gpu.shaders[0].bindings = 9; }]]) {
    const edited = copy(`row-${label}`); const mutated = readManifest(edited); edit(mutated); await refreshBuildId(mutated); writeFileSync(join(edited, 'khan.web.json'), JSON.stringify(mutated));
    assert.equal(await code(() => load(edited)), 'V014', label);
  }
  // 6. A fallback entry that is not a Wasm entry point, and a shader row without an existing file.
  const fallback = copy('fallback'); const bad = readManifest(fallback); bad.gpu.shaders[0].fallback_entry = 'missing'; await refreshBuildId(bad);
  assert.equal(await code(async () => validateWebManifest(bad)), 'M022');
  const target = copy('target'); const cpuTarget = readManifest(target); cpuTarget.authorities.target = 'cpu-only'; await refreshBuildId(cpuTarget);
  assert.equal(await code(async () => validateWebManifest(cpuTarget)), 'M010');
  // 7. Whole-dist verification: an unlisted shader file and a missing listed one.
  const extra = copy('extra'); writeFileSync(join(extra, 'wgsl/stray.0123456789ab.wgsl'), 'x');
  assert.equal(await code(async () => verifyWebAssets(validateWebManifest(readManifest(extra)), readBytes(extra), {listFiles: async () => listFiles(extra)})), 'V001');
  const missing = copy('missing'); rmSync(join(missing, second.wgsl));
  assert.equal(await code(async () => verifyWebAssets(validateWebManifest(readManifest(missing)), readBytes(missing), {listFiles: async () => listFiles(missing)})), 'V002');
});

test('the producer refuses unusable GPU kernel requests without writing a dist', () => {
  const attempt = (...flags) => spawnSync(cli, ['build', join(root, 'add.kh'), '--target', 'wasm32-web', ...flags, '-o', join(root, `refused-${Math.random().toString(16).slice(2)}`)], {encoding: 'utf8'});
  const plain = join(root, 'plain-kernel.kh');
  writeFileSync(plain, 'kernel scale(inout y Buffer<u32>){y gpu.index 1u32 gpu.store}');
  for (const [label, result, message] of [
    ['unknown fallback entry', attempt('--wasm-feature-sets', '--gpu-kernel', `${plain}:nope`), /WD012/],
    ['without feature sets', attempt('--gpu-kernel', plain), /WD013/],
    ['not a kernel', attempt('--wasm-feature-sets', '--gpu-kernel', join(root, 'add.kh')), /./],
    ['duplicate entry', attempt('--wasm-feature-sets', '--gpu-kernel', plain, '--gpu-kernel', plain), /WD011/],
    ['missing file', attempt('--wasm-feature-sets', '--gpu-kernel', join(root, 'absent.kh')), /cannot read GPU kernel/],
  ]) { assert.notEqual(result.status, 0, label); assert.match(result.stderr, message, label); }
  const control = spawnSync(cli, ['build', join(root, 'add.kh'), '--target', 'wasm32-web', '--wasm-feature-sets', '--gpu-kernel', `${plain}:add`, '-o', join(root, 'control-dist')], {encoding: 'utf8'});
  assert.equal(control.status, 0, control.stderr);
  assert.equal(readManifest(join(root, 'control-dist')).gpu.shaders[0].fallback_entry, 'add');
});
