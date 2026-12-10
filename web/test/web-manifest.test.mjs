import {test, before, after} from 'node:test';
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {cpSync, existsSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath, pathToFileURL} from 'node:url';
import {
  CUSTOM_SECTION_ALLOWLIST, WebManifestError, computeBuildId, featureView, resolveAsset, sha256Hex, validateWebManifest, verifyWebAssets,
} from '../web-manifest.mjs';
import {hashedFile, refreshBuildId} from '../web-manifest-builder.mjs';
import {compilerPath} from './support.mjs';

// Builds real web-dists with the production CLI (KHAN_WASM_TEST_CLI selects a compiler outside target/debug), then
// validates them, loads them through their own emitted loader, and mutates copies to prove each refusal.
const cli = compilerPath();
const schema = JSON.parse(readFileSync(new URL('../../schemas/v1/khan-web-manifest.schema.json', import.meta.url), 'utf8'));
/** A fetch Response stand-in with the Content-Type a correct deployment serves (the loader refuses anything else). */
const mediaTypeOf = path => path.endsWith('.wasm') ? 'application/wasm' : path.endsWith('.json') ? 'application/json' : 'text/javascript';
const served = (path, buffer, type = mediaTypeOf(path)) => ({ok: true, status: 200, headers: new Headers(type ? {'content-type': type} : {}), arrayBuffer: async () => buffer});
let root;
let add;
let buffers;

before(() => {
  assert.ok(existsSync(cli), `compiler not built: ${cli}`);
  root = mkdtempSync(join(tmpdir(), 'khan-web-dist-'));
  const sources = {add: 'fn add(a i64, b i64) -> i64 { a b + } fn main() { 40 2 add println }', buffers: readFileSync(new URL('../../examples/buffers.kh', import.meta.url), 'utf8')};
  for (const [name, text] of Object.entries(sources)) {
    writeFileSync(join(root, `${name}.kh`), text);
    execFileSync(cli, ['build', join(root, `${name}.kh`), '--target', 'wasm32-web', '--wasm-feature-sets', '-o', join(root, `${name}-dist`)], {stdio: 'pipe'});
  }
  add = join(root, 'add-dist');
  buffers = join(root, 'buffers-dist');
});
after(() => { rmSync(root, {recursive: true, force: true}); });

const readJson = dir => JSON.parse(readFileSync(join(dir, 'khan.web.json'), 'utf8'));
const readBytes = dir => async path => new Uint8Array(readFileSync(join(dir, path)));
function listFiles(dir, at = '') {
  return readdirSync(join(dir, at), {withFileTypes: true}).flatMap(entry => (entry.isDirectory() ? listFiles(dir, `${at}${entry.name}/`) : [`${at}${entry.name}`]));
}
const clone = value => structuredClone(value);
const copyOf = name => { const dir = join(root, `copy-${name}-${Math.random().toString(16).slice(2)}`); cpSync(add, dir, {recursive: true}); return dir; };
const code = async fn => { try { await fn(); } catch (error) { return error.code ?? error.message; } return 'no error'; };
const verifyDir = async (dir, manifest = validateWebManifest(readJson(dir))) => verifyWebAssets(manifest, readBytes(dir), {listFiles: () => listFiles(dir)});

/** Edit a manifest copy, refresh build_id, and validate; returns the error code or 'no error'. */
async function mutate(edit, {verify = false, base = add} = {}) {
  const manifest = clone(readJson(base));
  edit(manifest);
  await refreshBuildId(manifest);
  return code(async () => {
    const validated = validateWebManifest(manifest);
    if (verify) await verifyWebAssets(validated, readBytes(base));
  });
}

// ---------- positive ----------
test('real compiler web-dists validate and every asset verifies (size, digest, features, ceiling, no unlisted file)', async () => {
  for (const dir of [add, buffers]) {
    const manifest = validateWebManifest(readJson(dir));
    const inspected = await verifyDir(dir, manifest);
    assert.equal(inspected.size, manifest.features.entries.length);
    assert.equal(manifest.build.build_id, await computeBuildId(manifest.files));
    assert.equal(manifest.authorities.target, 'cpu-only');
    assert.deepEqual(manifest.custom_sections.allowlist, [...CUSTOM_SECTION_ALLOWLIST]);
  }
  const manifest = validateWebManifest(readJson(add));
  assert.deepEqual(manifest.package.entry_points.map(entry => entry.name), ['add', 'main']);
  assert.deepEqual(manifest._granted, new Set(['output.print']));
  assert.deepEqual(featureView(manifest).entries.map(entry => entry.feature_set), ['mvp', 'simd128', 'threads']);
});

test('the emitted loader loads from a relocated base URL through the manifest and fetches only what it uses', async () => {
  const manifest = readJson(add);
  const {loadWebPackage} = await import(pathToFileURL(join(add, manifest.package.loader)).href);
  for (const baseUrl of ['https://cdn.example.test/app/v7/', 'https://other.example.test/x/y/z/']) {
    const requested = [];
    const fetchImpl = async url => {
      const path = new URL(url).pathname.slice(new URL(baseUrl).pathname.length);
      requested.push(path);
      if (!existsSync(join(add, path))) return {ok: false, status: 404};
      const bytes = readFileSync(join(add, path));
      return served(path, bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.length));
    };
    let output = '';
    const loaded = await loadWebPackage({baseUrl, fetch: fetchImpl, output: text => { output += text; }});
    assert.equal(loaded.package.build_id, manifest.build.build_id);
    loaded.instance.call('main', []);
    assert.equal(output, '42\n');
    assert.equal(loaded.instance.call('add', [40n, 2n]), 42n);
    const selected = manifest.package.modules.find(module => module.feature_set === loaded.selection.feature_set).file;
    assert.deepEqual(requested, ['khan.web.json', selected], 'only the manifest and the selected module are fetched');
    // The Worker file is resolved through the manifest and baseUrl as well.
    assert.equal(loaded.workerUrl('scalar').href, `${baseUrl}${manifest.package.workers[0].file}`);
  }
  // A Worker run through the manifest-resolved Worker file (file URL base: Node cannot start http Workers).
  const base = pathToFileURL(`${add}/`).href;
  const fetchImpl = async url => {
    const bytes = readFileSync(fileURLToPath(url));
    return served(fileURLToPath(url), bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.length));
  };
  const loaded = await loadWebPackage({baseUrl: base, fetch: fetchImpl, output() {}});
  let workerOutput = '';
  const result = await loaded.runInWorker({name: 'main', output: text => { workerOutput += text; }, platform: 'node'});
  assert.equal(result.status, 'success');
  assert.equal(workerOutput, '42\n');
});

test('a gpu section with shader reflection and a fallback implementation validates; mixed or unhashed shader assets do not', async () => {
  const manifest = clone(readJson(add));
  const wgsl = await hashedFile('wgsl', 'saxpy', 'wgsl', 'wgsl', new TextEncoder().encode('@compute @workgroup_size(64) fn main() {}\n'), {entry: 'saxpy'});
  const reflection = await hashedFile('reflection', 'saxpy', 'json', 'reflection', new TextEncoder().encode('{"bindings":3}\n'), {entry: 'saxpy'});
  const withShader = async edit => {
    const next = clone(manifest);
    next.files.push(clone(wgsl), clone(reflection));
    next.authorities.target = 'webgpu';
    next.gpu = {shaders: [{entry: 'saxpy', wgsl: wgsl.path, reflection: reflection.path, workgroup_size: [64, 1, 1], bindings: 3, fallback_entry: 'add'}]};
    next.fallbacks.implementations = [{for: 'saxpy', kind: 'wasm-entry', entry: 'add', semantic_equivalence: 'identical-results'}];
    edit?.(next);
    await refreshBuildId(next);
    return code(async () => validateWebManifest(next));
  };
  assert.equal(await withShader(), 'no error');
  assert.equal(await withShader(next => { next.gpu.shaders[0].fallback_entry = 'missing'; }), 'M022');
  assert.equal(await withShader(next => { next.files.find(file => file.role === 'reflection').entry = 'other'; }), 'M022');
  assert.equal(await withShader(next => { next.authorities.target = 'cpu-only'; }), 'M010');
  assert.equal(await withShader(next => { next.files.find(file => file.role === 'wgsl').path = 'wgsl/saxpy.wgsl'; }), 'M004');
  assert.equal(await withShader(next => { next.fallbacks.implementations[0].entry = 'nope'; }), 'M018');
  assert.equal(await withShader(next => { next.gpu.shaders[0].workgroup_size = [64, 1]; }), 'M022');
});

// ---------- negative: manifest structure and cross-field rules ----------
const MANIFEST_MUTATIONS = [
  ['unknown top-level field', 'M002', m => { m.surprise = true; }],
  ['unknown package field', 'M002', m => { m.package.extra = 1; }],
  ['unknown build field', 'M002', m => { m.build.extra = 1; }],
  ['unknown file field', 'M002', m => { m.files[0].extra = 1; }],
  ['missing section', 'M001', m => { delete m.scheduler; }],
  ['wrong schema version', 'M011', m => { m.schema_version = 2; }],
  ['wrong kind', 'M011', m => { m.kind = 'khan-web-package'; }],
  ['debug artifact in a release dist', 'M012', m => { m.profile = 'debug'; }],
  ['unhashed wasm name', 'M004', m => { const f = m.files.find(x => x.role === 'wasm'); f.path = 'wasm/add.wasm'; }],
  ['path traversal', 'M004', m => { m.files.find(x => x.role === 'wasm').path = 'wasm/../add.aaaaaaaaaaaa.wasm'; }],
  ['name hash differs from content hash', 'M006', m => { const f = m.files.find(x => x.role === 'wasm'); f.path = f.path.replace(/\.[a-f0-9]{12}\./, '.000000000000.'); }],
  ['wrong media type', 'M005', m => { m.files.find(x => x.role === 'wasm').media_type = 'application/octet-stream'; }],
  ['duplicate file', 'M007', m => { m.files.push(clone(m.files[0])); }],
  ['manifest lists itself', 'M004', m => { m.files.push({path: 'khan.web.json', sha256: '0'.repeat(64), size: 1, media_type: 'application/json', role: 'data'}); }],
  ['unknown role', 'M003', m => { m.files[0].role = 'script'; }],
  ['two loaders', 'M008', m => { m.files.push({path: 'js/loader.aaaaaaaaaaaa.mjs', sha256: `aaaaaaaaaaaa${'0'.repeat(52)}`, size: 1, media_type: 'text/javascript', role: 'loader', abi_versions: ['scalar-wasm-0']}); }],
  ['loader that does not support the module ABI', 'M015', m => { m.files.find(x => x.role === 'loader').abi_versions = ['scalar-wasm-99']; }],
  ['worker that does not support the module ABI', 'M015', m => { m.files.find(x => x.role === 'worker').abi_versions = ['scalar-wasm-99']; }],
  ['unknown world', 'M013', m => { m.package.world = 'wasi:cli/command@0.2.6'; }],
  ['ABI record digest differs from the listed file', 'M017', m => { m.package.modules[0].abi.module.sha256 = '0'.repeat(64); }],
  ['ABI record feature set differs', 'M017', m => { m.package.modules[0].abi.feature_set = 'simd128'; }],
  ['ABI function table differs from entry points', 'M017', m => { m.package.entry_points[0].inputs = ['i32']; }],
  ['missing ABI record', 'M017', m => { m.package.modules[0].abi = null; }],
  ['weakened feature requirements', 'F003', m => { m.features.entries[2].requires = m.features.entries[2].requires.filter(r => r !== 'cross-origin-isolated'); }],
  ['feature entry declares a foreign feature', 'F001', m => { m.features.entries[0].observed_features = ['simd128']; }],
  ['memory64 feature set', 'F004', m => { m.package.modules[1].feature_set = 'memory64'; }],
  ['module without baseline', 'F003', m => { m.package.modules.shift(); m.features.entries.shift(); m.fallbacks.preference.pop(); m.fallbacks.entries.pop(); }],
  ['fallback order changed', 'M018', m => { m.fallbacks.preference = ['simd128', 'threads', 'mvp']; }],
  ['non-equivalent fallback', 'M018', m => { m.fallbacks.entries[0].semantic_equivalence = 'approximate'; }],
  ['fallback chain incomplete', 'M018', m => { m.fallbacks.entries.pop(); }],
  ['scheduler flag disagrees with its modes', 'M019', m => { m.scheduler.shared_memory_scheduler = !m.scheduler.shared_memory_scheduler; }],
  ['scheduler fallback marked equivalent for shared memory semantics', 'M019', m => { m.scheduler.fallbacks = [{from: 'dedicated-worker', to: 'main-realm', reasons: ['worker-create-failed'], equivalent_for: ['shared-map']}]; }],
  ['threads module without isolation headers', 'M019', m => { m.scheduler.isolation = null; }],
  ['unknown scheduler mode', 'M019', m => { m.scheduler.modes.push({name: 'shared-memory', requires: []}); }],
  ['cpu-only manifest holding adapter kind', 'M009', m => { m.authorities.granted.push('webgpu.adapter-kind'); }],
  ['cpu-only manifest holding coarse adapter info', 'M009', m => { m.authorities.target = 'cpu-only'; m.authorities.granted.push('webgpu.coarse-adapter-info'); }],
  ['unknown authority', 'M009', m => { m.authorities.granted.push('fs.read'); }],
  ['host authority in the env-ABI world', 'M009', m => { m.authorities.granted.push('fetch.get'); m.authorities.fetch = {origins: ['https://a.test'], max_bytes: 1, max_requests: 1, timeout_ms: 1}; }],
  ['approved imports in the env-ABI world', 'M009', m => { m.authorities.approved_imports = ['console_write']; }],
  ['resource ceiling differs from the ABI record', 'M020', m => { m.resources.resource_ceilings.max_resource_bytes = 1; }],
  ['memory ceiling differs from the ABI record', 'M020', m => { m.resources.memory.profiles[0].max_memory_bytes = 65536; }],
  ['host limits in the env-ABI world', 'M020', m => { m.resources.host_limits = {max_steps: 1, timeout_ms: 1, max_pending: 1}; }],
  ['debug section allowlisted', 'M021', m => { m.custom_sections.allowlist.push('.debug_info'); }],
  ['source-map section allowlisted', 'M021', m => { m.custom_sections.allowlist.push('sourceMappingURL'); }],
  ['listed file used by no section', 'M023', async m => {
    const extra = await hashedFile('wgsl', 'orphan', 'wgsl', 'wgsl', new TextEncoder().encode('x'), {entry: 'orphan'});
    m.files.push(extra);
  }],
];
for (const [name, expected, edit] of MANIFEST_MUTATIONS) {
  test(`mutated manifest is refused: ${name}`, async () => {
    const manifest = clone(readJson(add));
    await edit(manifest);
    await refreshBuildId(manifest);
    assert.equal(await code(async () => validateWebManifest(manifest)), expected);
  });
}

// ---------- negative: asset bytes against the manifest ----------
async function replaceModule(dir, featureSet, bytes) {
  const manifest = readJson(dir);
  const module = manifest.package.modules.find(item => item.feature_set === featureSet);
  const old = manifest.files.find(file => file.path === module.file);
  const next = await hashedFile('wasm', old.path.split('/').pop().replace(/\.[a-f0-9]{12}\.wasm$/, ''), 'wasm', 'wasm', bytes);
  renameSync(join(dir, old.path), join(dir, next.path));
  writeFileSync(join(dir, next.path), bytes);
  manifest.files[manifest.files.indexOf(old)] = next;
  module.file = next.path;
  module.abi.module = {path: next.path.split('/').pop(), sha256: next.sha256};
  manifest.features.entries.find(item => item.feature_set === featureSet).module = next.path;
  await refreshBuildId(manifest);
  writeFileSync(join(dir, 'khan.web.json'), JSON.stringify(manifest, null, 2));
  return manifest;
}

test('asset tampering is refused before any use: flipped byte, truncation, deletion, extra file', async () => {
  const dir = copyOf('tamper');
  const manifest = readJson(dir);
  const wasm = manifest.files.find(file => file.role === 'wasm');
  const original = readFileSync(join(dir, wasm.path));
  const flipped = Buffer.from(original);
  flipped[flipped.length - 1] ^= 1;
  writeFileSync(join(dir, wasm.path), flipped);
  assert.equal(await code(() => verifyDir(dir)), 'V004');
  writeFileSync(join(dir, wasm.path), original.subarray(0, original.length - 1));
  assert.equal(await code(() => verifyDir(dir)), 'V003');
  writeFileSync(join(dir, wasm.path), original);
  assert.equal(await code(() => verifyDir(dir)), 'no error');
  writeFileSync(join(dir, 'js', 'unlisted.js'), 'export {}');
  assert.equal(await code(() => verifyDir(dir)), 'V001');
  rmSync(join(dir, 'js', 'unlisted.js'));
  rmSync(join(dir, wasm.path));
  assert.equal(await code(() => verifyDir(dir)), 'V002');
});

test('a mixed release is refused: a loader module swapped for another release, or an edited manifest', async () => {
  const dir = copyOf('mixed');
  const manifest = readJson(dir);
  const loader = manifest.files.find(file => file.role === 'loader');
  writeFileSync(join(dir, loader.path), `${readFileSync(join(dir, loader.path), 'utf8')}// from another release\n`);
  assert.equal(await code(() => verifyDir(dir)), 'V003', 'same name, different bytes');
  // A build_id from another release is refused even when every listed file verifies.
  const edited = clone(readJson(add));
  edited.build.build_id = await sha256Hex(new TextEncoder().encode('another release'));
  assert.equal(await code(async () => verifyWebAssets(validateWebManifest(edited), readBytes(add))), 'V010');
});

test('a baseline slot that holds optional-feature bytes is refused even with a consistent digest', async () => {
  const simd = readFileSync(join(add, readJson(add).package.modules.find(item => item.feature_set === 'simd128').file));
  const threads = readFileSync(join(add, readJson(add).package.modules.find(item => item.feature_set === 'threads').file));
  for (const [bytes, pattern] of [[simd, /F002/], [threads, /F001/]]) {
    const dir = copyOf('slot');
    await replaceModule(dir, 'mvp', new Uint8Array(bytes));
    const manifest = validateWebManifest(readJson(dir));
    await assert.rejects(verifyDir(dir, manifest), pattern);
  }
});

test('custom sections, memory ceilings and authorities are checked against the module bytes', async () => {
  // Allowlist narrower than the module's sections.
  const dir = copyOf('sections');
  const manifest = readJson(dir);
  manifest.custom_sections.allowlist = ['khan.abi'];
  await refreshBuildId(manifest);
  writeFileSync(join(dir, 'khan.web.json'), JSON.stringify(manifest));
  assert.equal(await code(() => verifyDir(dir)), 'V007');
  // Profile ceiling differs from the module's declared maximum (kept consistent with the ABI record, so only the bytes disagree).
  const ceiling = copyOf('ceiling');
  const edited = readJson(ceiling);
  edited.resources.memory.profiles[0].max_memory_bytes = 8388608;
  for (const module of edited.package.modules) module.abi.max_memory_bytes = 8388608;
  await refreshBuildId(edited);
  writeFileSync(join(ceiling, 'khan.web.json'), JSON.stringify(edited));
  assert.equal(await code(() => verifyDir(ceiling)), 'V008');
  // Over-grant and under-grant against the real imports (the add program prints).
  assert.equal(await mutate(m => { m.authorities.granted.push('resource.host-buffers'); }, {verify: true}), 'V012');
  assert.equal(await mutate(m => { m.authorities.granted = []; }, {verify: true}), 'V012');
  // The resource program needs both authorities.
  const resource = clone(readJson(buffers));
  resource.authorities.granted = ['output.print'];
  await refreshBuildId(resource);
  assert.equal(await code(async () => verifyWebAssets(validateWebManifest(resource), readBytes(buffers))), 'V012');
});

test('loader refuses incompatible, missing, corrupt and escaping assets before execution', async () => {
  const manifest = readJson(add);
  const {loadWebPackage} = await import(pathToFileURL(join(add, manifest.package.loader)).href);
  const baseUrl = 'https://cdn.example.test/dist/';
  const serve = (overrides = {}) => async url => {
    const path = new URL(url).pathname.slice('/dist/'.length);
    const bytes = overrides[path] ?? (existsSync(join(add, path)) ? readFileSync(join(add, path)) : undefined);
    if (!bytes) return {ok: false, status: 404};
    return served(path, Uint8Array.from(bytes).buffer, overrides[`type:${path}`]);
  };
  const selected = manifest.package.modules.map(module => module.file);
  // Corrupt every module the loader might choose: the loader must refuse whichever it picks.
  const corrupt = Object.fromEntries(selected.map(path => { const bytes = Buffer.from(readFileSync(join(add, path))); bytes[bytes.length - 1] ^= 1; return [path, bytes]; }));
  assert.equal(await code(() => loadWebPackage({baseUrl, fetch: serve(corrupt), output() {}})), 'V004');
  assert.equal(await code(() => loadWebPackage({baseUrl, fetch: async () => ({ok: false, status: 404}), output() {}})), 'V011');
  const debug = clone(manifest);
  debug.profile = 'debug';
  assert.equal(await code(() => loadWebPackage({baseUrl, fetch: serve({'khan.web.json': Buffer.from(JSON.stringify(debug))}), output() {}})), 'M012');
  assert.equal(await code(() => loadWebPackage({baseUrl, fetch: serve({'khan.web.json': Buffer.from('not json')}), output() {}})), 'M001');
  assert.equal(await code(() => loadWebPackage({baseUrl: 'https://cdn.example.test/dist', fetch: serve(), output() {}})), 'V009');
  assert.equal(await code(() => loadWebPackage({fetch: serve(), output() {}})), 'V009');
  assert.equal(await code(async () => resolveAsset(baseUrl, '../etc/passwd')), 'V009');
  assert.equal(await code(async () => resolveAsset(baseUrl, '/absolute.wasm')), 'V009');
  assert.equal(await code(async () => resolveAsset('https://cdn.example.test/dist/', 'https://evil.test/x.wasm')), 'V009');
  // A deployment that serves an asset with another Content-Type is refused before the bytes are used (V013).
  const wrongWasm = Object.fromEntries(selected.map(path => [`type:${path}`, 'application/octet-stream']));
  assert.equal(await code(() => loadWebPackage({baseUrl, fetch: serve(wrongWasm), output() {}})), 'V013');
  assert.equal(await code(() => loadWebPackage({baseUrl, fetch: serve({'type:khan.web.json': 'text/plain'}), output() {}})), 'V013');
  assert.equal(await code(() => loadWebPackage({baseUrl, fetch: serve({'type:khan.web.json': ''}), output() {}})), 'V013');
  const rightWithParameters = Object.fromEntries(selected.map(path => [`type:${path}`, 'application/wasm; charset=binary']));
  assert.equal((await loadWebPackage({baseUrl, fetch: serve(rightWithParameters), output() {}})).package.name, manifest.package.name);
});

// ---------- schema ----------
function check(node, value, path = '$') {
  const fail = message => { throw new Error(`${path}: ${message}`); };
  if (node.anyOf) {
    if (!node.anyOf.some(option => { try { check(option, value, path); return true; } catch { return false; } })) fail('no allowed shape');
    return;
  }
  if ('const' in node && value !== node.const) fail('unexpected constant');
  if (node.enum && !node.enum.includes(value)) fail('unknown value');
  const type = node.type;
  if (type === 'null' && value !== null) fail('expected null');
  if (type === 'string' && typeof value !== 'string') fail('expected string');
  if (type === 'boolean' && typeof value !== 'boolean') fail('expected boolean');
  if (type === 'integer' && !Number.isSafeInteger(value)) fail('expected integer');
  if (type === 'array' && !Array.isArray(value)) fail('expected array');
  if (type === 'object' && (typeof value !== 'object' || value === null || Array.isArray(value))) fail('expected object');
  if (type === 'string') {
    if (node.pattern && !new RegExp(node.pattern).test(value)) fail('pattern');
    if (node.maxLength && value.length > node.maxLength) fail('too long');
  }
  if (type === 'integer' && (value < node.minimum || value > node.maximum)) fail('range');
  if (type === 'array') {
    if (value.length < (node.minItems ?? 0) || value.length > node.maxItems) fail('item count');
    value.forEach((item, i) => check(node.items, item, `${path}[${i}]`));
  }
  if (type === 'object') {
    for (const key of node.required ?? []) if (!Object.hasOwn(value, key)) fail(`missing ${key}`);
    for (const [key, item] of Object.entries(value)) {
      if (node.properties?.[key]) check(node.properties[key], item, `${path}.${key}`);
      else if (node.additionalProperties === false) fail(`unknown field ${key}`);
    }
  }
}

test('the JSON schema accepts the real manifests and rejects structural mutations', () => {
  assert.equal(schema.$id, 'https://khanlang.com/schemas/v1/khan-web-manifest.json');
  for (const dir of [add, buffers]) check(schema, readJson(dir));
  const refuse = edit => { const manifest = clone(readJson(add)); edit(manifest); assert.throws(() => check(schema, manifest)); };
  refuse(m => { m.surprise = 1; });
  refuse(m => { m.package.extra = 1; });
  refuse(m => { m.files[0].extra = 1; });
  refuse(m => { m.files.find(f => f.role === 'wasm').path = 'wasm/add.wasm'; });
  refuse(m => { m.files.find(f => f.role === 'wasm').media_type = 'text/plain'; });
  refuse(m => { m.files[0].sha256 = 'XYZ'; });
  refuse(m => { m.scheduler.shared_memory_scheduler = 'yes'; });
  refuse(m => { m.scheduler.fallbacks = [{from: 'main-realm', to: 'dedicated-worker', reasons: ['worker-create-failed'], equivalent_for: ['parallel-map']}]; });
  refuse(m => { m.scheduler.fallbacks = [{from: 'dedicated-worker', to: 'main-realm', reasons: ['worker-create-failed'], equivalent_for: ['shared-map']}]; });
  refuse(m => { m.scheduler.fallbacks = [{from: 'dedicated-worker', to: 'main-realm', reasons: ['worker-create-failed'], equivalent_for: ['parallel-map'], extra: 1}]; });
  refuse(m => { m.authorities.granted.push('fs.read'); });
  refuse(m => { m.custom_sections.allowlist.push('.debug_info'); });
  refuse(m => { m.schema_version = 2; });
  refuse(m => { delete m.gpu; });
  // The schema and the validator agree on the checked-in fixtures: both accept; the validator adds digests and cross-field rules.
  validateWebManifest(readJson(add));
});

test('digest helpers are stable', async () => {
  assert.equal(await sha256Hex(new Uint8Array(0)), 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855');
  assert.equal(new WebManifestError('M001', 'x').message, 'M001: x');
});

test('retained web-dist engine receipts are consistent and claim nothing', () => {
  const directory = new URL('../../evidence/web/web-dist/', import.meta.url);
  const index = JSON.parse(readFileSync(new URL('index.json', directory), 'utf8'));
  assert.equal(index.kind, 'khan-browser-web-dist-index');
  assert.equal(index.qualification, 'not-qualified');
  assert.equal(index.publication_authorized, false);
  const files = readdirSync(directory).filter(name => name.endsWith('.json') && name !== 'index.json').sort();
  assert.deepEqual(index.receipts.map(entry => entry.file).sort(), files);
  const required = ['load-from-plain-base', 'load-from-relocated-base', 'forced-scalar-fetches-only-the-baseline', 'worker-file-resolved-through-the-manifest',
    'every-listed-asset-is-served-and-verifies', 'tampered-module-refused-before-use', 'incompatible-loader-abi-refused', 'debug-profile-refused-in-release-loader', 'base-url-without-trailing-slash-refused'];
  let measured = 0;
  for (const entry of index.receipts) {
    const receipt = JSON.parse(readFileSync(new URL(entry.file, directory), 'utf8'));
    assert.equal(receipt.kind, 'khan-browser-web-dist-receipt');
    assert.equal(receipt.qualification, 'not-qualified');
    assert.equal(receipt.status, entry.status);
    if (receipt.status === 'unmeasured') { assert.ok(receipt.reason || Object.values(receipt.passes).every(pass => pass.reason)); continue; }
    measured++;
    for (const [name, pass] of Object.entries(receipt.passes)) {
      assert.equal(pass.counts.passed + pass.counts.failed, pass.counts.cells);
      assert.equal(pass.counts.failed, pass.failures.length, `${entry.file}/${name}`);
      for (const id of required) assert.ok(pass.scenarios.some(scenario => scenario.id === id), `${entry.file}/${name} lacks ${id}`);
      assert.equal(pass.cross_origin_isolated, name === 'isolated');
    }
  }
  assert.ok(measured >= 2);
  assert.ok(index.unmeasured_gates.some(gate => gate.id === 'bundler-flows-vite-webpack-esbuild'));
});
