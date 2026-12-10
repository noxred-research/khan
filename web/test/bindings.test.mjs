import {afterEach, test} from 'node:test';
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath, pathToFileURL} from 'node:url';
import * as scalarApi from '../bindings/generated/scalar/scalar.mjs';
import * as unsafeApi from '../bindings/generated/scalar/scalar.unsafe.mjs';
import {wasmFixtures} from './support.mjs';

// P009-T03 / ADR-K020 K020-AC04, K020-AC05 for the scalar ABI: the committed generated binding is checked against the
// committed real compiler artifact; the same generator is run on a freshly emitted artifact; `tsc --strict --noEmit`
// (pinned TypeScript) compiles the declarations and rejects the negative consumers. Strings, resources and handles are not covered.
const web = fileURLToPath(new URL('../', import.meta.url));
const khan = join(web, '..');
const bindings = join(web, 'bindings');
const generated = join(bindings, 'generated/scalar');
const generator = join(khan, 'tools/generate_web_bindings.py');
const runtimeUrl = pathToFileURL(join(web, 'wasm-runtime.mjs')).href;
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const manifest = JSON.parse(readFileSync(join(bindings, 'fixtures/scalar.web.json'), 'utf8'));
const wasm = readFileSync(join(bindings, 'fixtures/scalar.wasm'));
const errorTable = JSON.parse(readFileSync(join(bindings, 'error-table.json'), 'utf8'));
const {init, liveHandleCount, KhanError, ERROR_TABLE, BINDING_INFO} = scalarApi;
const {unsafeAccess} = unsafeApi;
const row = code => ERROR_TABLE.find(entry => entry.code === code);

const opened = [];
async function open(config) { const module = await init(config); opened.push(module); return module; }
afterEach(() => { for (const module of opened.splice(0)) { try { module.dispose(); } catch { /* already reported by the test */ } } });

function generate(manifestPath, name, out) {
  const run = spawnSync('python3', [generator, '--manifest', manifestPath, '--name', name, '--out', out, '--runtime-import', runtimeUrl], {encoding: 'utf8'});
  assert.equal(run.status, 0, run.stderr);
}
async function expectKhan(thunk, code, message) {
  let failure;
  try { await thunk(); } catch (error) { failure = error; }
  assert.ok(failure instanceof KhanError, `expected KhanError ${code}, got ${failure}`);
  const entry = row(code);
  assert.equal(failure.code, code);
  assert.equal(failure.kind, entry.kind);
  assert.equal(failure.message, entry.message);
  assert.equal(failure.recoverable, entry.recoverable);
  assert.equal(failure.partial_effects, entry.partial_effects);
  assert.equal(failure.diagnostic, entry.diagnostic);
  assert.deepEqual(Object.keys(failure).sort(), ['code', 'detail', 'diagnostic', 'kind', 'partial_effects', 'recoverable']);
  if (message) assert.match(failure.detail, message);
  return failure;
}

// ---------- generator output and the committed fixture ----------
test('committed generated files equal the generator output and the fixture digest is the committed module', () => {
  const run = spawnSync('python3', [generator, '--manifest', join(bindings, 'fixtures/scalar.web.json'), '--name', 'scalar', '--out', generated, '--check'], {encoding: 'utf8'});
  assert.equal(run.status, 0, run.stderr);
  assert.equal(sha256(wasm), manifest.module.sha256);
  assert.equal(BINDING_INFO.module_sha256, manifest.module.sha256);
  assert.equal(BINDING_INFO.schema_sha256, sha256(readFileSync(join(bindings, 'abi-schema.json'))));
  assert.equal(BINDING_INFO.error_table_sha256, sha256(readFileSync(join(bindings, 'error-table.json'))));
});

test('the ERROR_TABLE is the shared table and every row has the documented shape', () => {
  assert.deepEqual(ERROR_TABLE.map(entry => ({...entry})), errorTable.errors);
  for (const entry of ERROR_TABLE) {
    assert.deepEqual(Object.keys(entry).sort(), ['code', 'diagnostic', 'kind', 'message', 'origin', 'partial_effects', 'recoverable']);
    assert.ok(Number.isInteger(entry.code) && entry.code > 0 && entry.code < 2 ** 32);
    assert.ok(errorTable.kinds.includes(entry.kind));
  }
  assert.ok(Object.isFrozen(ERROR_TABLE) && ERROR_TABLE.every(Object.isFrozen));
});

test('the public surface is exactly the generated API and exposes no memory, raw export or allocator', async () => {
  assert.deepEqual(Object.keys(scalarApi).sort(), ['BINDING_INFO', 'ERROR_TABLE', 'KhanError', 'init', 'liveHandleCount']);
  assert.deepEqual(Object.keys(unsafeApi).sort(), ['BINDING_INFO', 'ERROR_TABLE', 'KhanError', 'init', 'liveHandleCount', 'unsafeAccess']);
  const scalar = await open({bytes: wasm, output() {}});
  assert.deepEqual(Object.keys(scalar).sort(), ['both', 'disposed', 'dispose', 'either', 'fail', 'main', 'square', 'state'].sort());
  assert.equal(typeof scalar[Symbol.dispose], 'function');
  assert.ok(Object.isFrozen(scalar) && Object.getPrototypeOf(scalar) === null);
  for (const name of ['memory', 'exports', 'instance', 'raw', 'alloc', 'malloc', 'khan_737175617265']) assert.equal(name in scalar, false, name);
  assert.deepEqual(BINDING_INFO.omitted_functions, []);
  const compiled = await WebAssembly.compile(wasm);
  const exported = WebAssembly.Module.exports(compiled).filter(item => item.name.startsWith('khan_') && item.kind === 'function').map(item => item.name).sort();
  assert.deepEqual([...BINDING_INFO.exports], exported, 'schema export list equals the final khan_ Wasm export list');
});

test('generated sources contain no any type and no optional-called ABI member', () => {
  for (const file of readdirSync(generated)) {
    const text = readFileSync(join(generated, file), 'utf8');
    if (file.endsWith('.d.mts')) assert.doesNotMatch(text.replace(/\/\*\*[\s\S]*?\*\//g, ''), /\bany\b/, file);
    if (file.endsWith('.mjs')) assert.doesNotMatch(text, /\?\.\(|\?\.\[/, file);
  }
});

// ---------- behavior of the committed binding against the real compiler artifact ----------
test('square, boolean logic and output work with checked BigInt and boolean conversion', async () => {
  let output = '';
  const scalar = await open({bytes: wasm, output: text => { output += text; }});
  assert.equal(scalar.square(7n), 49n);
  assert.equal(scalar.square(-3n), 9n);
  assert.equal(scalar.square((1n << 63n) - 1n), 1n);
  assert.equal(scalar.square(-(1n << 63n)), 0n);
  for (const a of [false, true]) for (const b of [false, true]) { assert.equal(scalar.both(a, b), a && b); assert.equal(scalar.either(a, b), a || b); }
  assert.equal(scalar.main(), undefined);
  assert.equal(output, '144\n');
});

test('arguments are validated by the generated codec before any Wasm entry', async () => {
  const scalar = await open({bytes: wasm, output() {}});
  for (const bad of [7, 7.5, '7', null, undefined, true, 1n << 63n, -(1n << 63n) - 1n, 1n << 200n, {valueOf: () => 7n}]) await expectKhan(() => scalar.square(bad), 4096, /square\[0\]/);
  for (const bad of [1, 0, 'true', null, undefined, {}]) await expectKhan(() => scalar.both(bad, true), 4096, /both\[0\]/);
  await expectKhan(() => scalar.square(), 4096, /expected 1 argument/);
  await expectKhan(() => scalar.square(1n, 2n), 4096, /received 2/);
  await expectKhan(() => scalar.main(1n), 4096, /expected 0 argument/);
  assert.equal(scalar.state, 'ready', 'rejected arguments leave the instance usable');
  assert.equal(scalar.square(5n), 25n);
});

test('N parallel init calls create one Wasm instance and one live handle; dispose is idempotent and reaches zero', async () => {
  const original = WebAssembly.instantiate;
  let instantiations = 0;
  WebAssembly.instantiate = function (...args) { instantiations += 1; return original.apply(this, args); };
  try {
    const config = {bytes: wasm, output() {}};
    const pending = Array.from({length: 32}, () => init(config));
    assert.ok(pending.every(promise => promise === pending[0]), 'a second call while pending returns the pending promise');
    const modules = await Promise.all(pending);
    opened.push(modules[0]);
    assert.ok(modules.every(module => module === modules[0]));
    assert.equal(await init({bytes: new Uint8Array(wasm), output: config.output}), modules[0], 'a later call with an equal configuration returns the live module');
    assert.equal(instantiations, 1);
    assert.equal(liveHandleCount(), 1);
    modules[0].dispose();
    assert.equal(liveHandleCount(), 0);
    assert.equal(modules[0].disposed, true);
    modules[0].dispose();
    modules[0][Symbol.dispose]();
    assert.equal(liveHandleCount(), 0, 'dispose never decrements twice');
    await expectKhan(() => modules[0].square(1n), 4097);
    const again = await open(config);
    assert.notEqual(again, modules[0]);
    assert.equal(instantiations, 2, 'a disposed instance is not resurrected; init creates a new one');
    assert.equal(liveHandleCount(), 1);
  } finally { WebAssembly.instantiate = original; }
});

test('a differing configuration rejects with the documented error while pending and while live', async () => {
  const output = () => {};
  const pending = init({bytes: wasm, output});
  await expectKhan(() => init({bytes: wasm, output: () => {}}), 4100);
  await expectKhan(() => init({bytes: wasm, output, maxOutputBytes: 10}), 4100);
  const other = new Uint8Array(wasm); other[other.length - 1] ^= 1;
  await expectKhan(() => init({bytes: other, output}), 4100);
  opened.push(await pending);
  await expectKhan(() => init({bytes: wasm}), 4100);
  assert.equal(liveHandleCount(), 1, 'rejections create nothing');
  assert.equal(await init({bytes: wasm, output}), await pending);
  for (const bad of [undefined, null, 1, {}, {bytes: 'x'}, {bytes: wasm, extra: 1}, {bytes: wasm, output: 1}, {bytes: wasm, maxOutputBytes: -1}, {bytes: wasm, maxOutputBytes: 1048577}, {bytes: wasm, maxOutputBytes: 1.5}]) await expectKhan(() => init(bad), 4096);
});

test('failed loads never leave an instance, the memo or a fallback, and do not execute the module', async () => {
  const original = WebAssembly.instantiate;
  let instantiations = 0;
  WebAssembly.instantiate = function (...args) { instantiations += 1; return original.apply(this, args); };
  try {
    let printed = '';
    const tampered = new Uint8Array(wasm); tampered[0] ^= 1;
    const failure = await expectKhan(() => init({bytes: tampered, output: text => { printed += text; }}), 4101);
    assert.ok(failure.cause instanceof Error);
    assert.equal(instantiations, 0);
    assert.equal(printed, '');
    await expectKhan(() => init({bytes: wasm}), 4101);
    assert.equal(liveHandleCount(), 0);
    const scalar = await open({bytes: wasm, output() {}});
    assert.equal(scalar.square(3n), 9n, 'a failed init does not poison the next one');
  } finally { WebAssembly.instantiate = original; }
});

test('traps, output failures and host callbacks translate to table errors and poison the instance', async () => {
  let output = '';
  const scalar = await open({bytes: wasm, output: text => { output += text; }});
  const failure = await expectKhan(() => scalar.fail(), 1);
  assert.equal(failure.kind, 'arithmetic-trap');
  assert.equal(failure.diagnostic, 'R001');
  assert.equal(failure.partial_effects, true);
  assert.equal(output, '7\n', 'effects before the trap are retained, not rolled back');
  assert.equal(scalar.state, 'poisoned');
  await expectKhan(() => scalar.square(2n), 4098);
  scalar.dispose();
  assert.equal(liveHandleCount(), 0);

  const small = await open({bytes: wasm, output() {}, maxOutputBytes: 2});
  await expectKhan(() => small.main(), 102);
  small.dispose();

  const cause = new Error('sink failed');
  const hostile = await open({bytes: wasm, output() { throw cause; }});
  const raised = await expectKhan(() => hostile.main(), 104);
  assert.equal(raised.cause.cause, cause);
  assert.equal(hostile.state, 'poisoned');
});

test('output callbacks cannot reenter a call or dispose the executing module', async () => {
  const seen = [];
  let scalar;
  const callback = () => {
    for (const attempt of [() => scalar.square(2n), () => scalar.main(), () => scalar.dispose(), () => scalar[Symbol.dispose](), () => unsafeAccess(scalar)]) {
      try { attempt(); seen.push('no error'); } catch (error) { seen.push(error instanceof KhanError ? error.code : String(error)); }
    }
  };
  scalar = await open({bytes: wasm, output: callback});
  scalar.main();
  assert.deepEqual(seen, [4099, 4099, 4099, 4099, 4099]);
  assert.equal(scalar.state, 'ready');
  assert.equal(row(4099).recoverable, true);
  assert.equal(scalar.square(4n), 16n);
});

test('using disposes the module and the leak counter reports undisposed modules', async () => {
  await (async () => {
    using scalar = await init({bytes: wasm, output() {}});
    assert.equal(liveHandleCount(), 1);
    assert.equal(scalar.square(2n), 4n);
  })();
  assert.equal(liveHandleCount(), 0);
  const leaked = await init({bytes: wasm, output() {}});
  assert.equal(liveHandleCount(), 1, 'a module dropped without dispose is reported live');
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(liveHandleCount(), 1, 'no finalizer releases it');
  leaked.dispose();
  assert.equal(liveHandleCount(), 0);
});

test('unsafeAccess is the only route to raw memory and exports, and only for a ready module', async () => {
  const scalar = await open({bytes: wasm, output() {}});
  const raw = unsafeAccess(scalar);
  assert.ok(raw.memory instanceof WebAssembly.Memory);
  assert.ok(typeof raw.exports.khan_737175617265 === 'function');
  assert.equal(raw.exports.khan_737175617265(6n), 36n);
  assert.throws(() => { raw.exports.extra = 1; }, TypeError);
  await expectKhan(() => unsafeAccess({}), 4096);
  scalar.dispose();
  await expectKhan(() => unsafeAccess(scalar), 4097);
  const poisoned = await open({bytes: wasm, output() {}});
  await expectKhan(() => poisoned.fail(), 1);
  await expectKhan(() => unsafeAccess(poisoned), 4098);
});

// ---------- scalar codecs and ABI drift on hand-assembled modules ----------
const section = (id, payload) => [id, payload.length, ...payload];
const name = text => { const b = [...new TextEncoder().encode(text)]; return [b.length, ...b]; };
const hex = text => 'khan_' + [...new TextEncoder().encode(text)].map(b => b.toString(16).padStart(2, '0')).join('');
function numericModule() {
  const body = [4, 0, 0x20, 0, 0x0b];
  return new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0,
    ...section(1, [3, 0x60, 1, 0x7f, 1, 0x7f, 0x60, 1, 0x7d, 1, 0x7d, 0x60, 1, 0x7c, 1, 0x7c]),
    ...section(3, [3, 0, 1, 2]),
    ...section(7, [3, ...name(hex('id32')), 0, 0, ...name(hex('idf32')), 0, 1, ...name(hex('idf64')), 0, 2]),
    ...section(10, [3, ...body, ...body, ...body])]);
}
function numericManifest(bytes, signatures) {
  const functions = {};
  for (const [fname, type] of Object.entries(signatures)) functions[fname] = {export: hex(fname), inputs: [type], outputs: [type], callable: true};
  return {schema_version: 1, kind: 'khan-web-package', experimental: true, module: {path: 'numeric.wasm', sha256: sha256(bytes)}, abi_version: 'scalar-wasm-0', feature_set: 'mvp', max_memory_bytes: 65536, functions};
}
function generateTemp(manifestObject, label) {
  const dir = mkdtempSync(join(tmpdir(), `khan-bindings-${label}-`));
  writeFileSync(join(dir, 'in.web.json'), JSON.stringify(manifestObject));
  generate(join(dir, 'in.web.json'), label, join(dir, 'out'));
  return {dir, url: pathToFileURL(join(dir, 'out', `${label}.mjs`)).href};
}

test('i32, f32 and f64 codecs reject out-of-range and wrongly typed values', async () => {
  const bytes = numericModule();
  const {dir, url} = generateTemp(numericManifest(bytes, {id32: 'i32', idf32: 'f32', idf64: 'f64'}), 'numeric');
  try {
    const api = await import(url);
    const module = await api.init({bytes});
    try {
      assert.equal(module.id32(2147483647), 2147483647);
      assert.equal(module.id32(-2147483648), -2147483648);
      for (const bad of [2147483648, -2147483649, 1.5, NaN, Infinity, 1n, '1', true, undefined]) assert.throws(() => module.id32(bad), error => error instanceof api.KhanError && error.code === 4096, String(bad));
      assert.equal(module.idf64(0.1), 0.1);
      assert.ok(Number.isNaN(module.idf64(NaN)));
      assert.equal(module.idf64(-Infinity), -Infinity);
      for (const bad of [1n, '1', null, true]) assert.throws(() => module.idf64(bad), error => error.code === 4096);
      assert.equal(module.idf32(0.1), Math.fround(0.1));
      assert.equal(module.idf32(3.4028234663852886e38), 3.4028234663852886e38);
      assert.equal(module.idf32(Infinity), Infinity);
      for (const bad of [3.5e38, -3.5e38, 1n, 'x']) assert.throws(() => module.idf32(bad), error => error.code === 4096, String(bad));
    } finally { module.dispose(); }
    assert.equal(api.liveHandleCount(), 0);
  } finally { rmSync(dir, {recursive: true, force: true}); }
});

test('a package whose declared signature differs from the Wasm binary is rejected at load, before execution', async () => {
  const bytes = numericModule();
  const {dir, url} = generateTemp(numericManifest(bytes, {id32: 'f64', idf32: 'f32', idf64: 'f64'}), 'drift');
  try {
    const api = await import(url);
    const original = WebAssembly.instantiate;
    let instantiations = 0;
    WebAssembly.instantiate = function (...args) { instantiations += 1; return original.apply(this, args); };
    try {
      await assert.rejects(api.init({bytes}), error => error instanceof api.KhanError && error.code === 4101 && error.kind === 'load-rejected');
    } finally { WebAssembly.instantiate = original; }
    assert.equal(instantiations, 0);
    assert.equal(api.liveHandleCount(), 0);
  } finally { rmSync(dir, {recursive: true, force: true}); }
});

// ---------- freshly emitted compiler artifact ----------
test('the generator and loader work on a freshly emitted scalar package (cargo test --test wasm artifact)', async () => {
  wasmFixtures();
  const fresh = join(khan, 'target/wasm-tests');
  const freshManifest = JSON.parse(readFileSync(join(fresh, 'scalar.web.json'), 'utf8'));
  const freshBytes = readFileSync(join(fresh, 'scalar.wasm'));
  const dir = mkdtempSync(join(tmpdir(), 'khan-bindings-fresh-'));
  try {
    generate(join(fresh, 'scalar.web.json'), 'scalar', join(dir, 'out'));
    const api = await import(pathToFileURL(join(dir, 'out/scalar.mjs')).href);
    assert.equal(api.BINDING_INFO.module_sha256, freshManifest.module.sha256);
    let output = '';
    const scalar = await api.init({bytes: freshBytes, output: text => { output += text; }});
    try {
      assert.equal(scalar.square(12n), 144n);
      assert.equal(scalar.both(true, true), true);
      scalar.main();
      assert.equal(output, '144\n');
      assert.throws(() => scalar.fail(), error => error.code === 1 && error.diagnostic === 'R001');
    } finally { scalar.dispose(); }
    assert.equal(api.liveHandleCount(), 0);
    const exported = WebAssembly.Module.exports(await WebAssembly.compile(freshBytes)).filter(item => item.name.startsWith('khan_') && item.kind === 'function').map(item => item.name).sort();
    assert.deepEqual([...api.BINDING_INFO.exports], exported);
  } finally { rmSync(dir, {recursive: true, force: true}); }
});

test('the package exports map admits only the public and unsafe subpaths', () => {
  const dir = mkdtempSync(join(tmpdir(), 'khan-bindings-exports-'));
  try {
    generate(join(bindings, 'fixtures/scalar.web.json'), 'scalar', join(dir, 'out'));
    writeFileSync(join(dir, 'out/check.mjs'), `
      import * as pub from 'khan-web-binding-scalar';
      import * as unsafe from 'khan-web-binding-scalar/unsafe';
      const refused = [];
      for (const specifier of ['khan-web-binding-scalar/scalar.internal.mjs', 'khan-web-binding-scalar/scalar.mjs']) {
        try { await import(specifier); refused.push('reachable ' + specifier); } catch (error) { refused.push(error.code); }
      }
      process.stdout.write(JSON.stringify({pub: 'unsafeAccess' in pub, unsafe: 'unsafeAccess' in unsafe, refused}));
    `);
    const run = spawnSync(process.execPath, [join(dir, 'out/check.mjs')], {encoding: 'utf8'});
    assert.equal(run.status, 0, run.stderr);
    assert.deepEqual(JSON.parse(run.stdout), {pub: false, unsafe: true, refused: ['ERR_PACKAGE_PATH_NOT_EXPORTED', 'ERR_PACKAGE_PATH_NOT_EXPORTED']});
  } finally { rmSync(dir, {recursive: true, force: true}); }
});

// ---------- strict TypeScript under the pinned compiler ----------
const pin = JSON.parse(readFileSync(join(bindings, 'typescript-pin.json'), 'utf8'));
const tsc = join(pin.install_root, 'node_modules/typescript/bin/tsc');
const toolchainAbsent = !existsSync(tsc) && `pinned TypeScript install root ${pin.install_root} is absent; install it per typescript-pin.json to run`;

test('the TypeScript pin records version, source, digests and lock integrity', () => {
  assert.equal(pin.kind, 'khan-web-typescript-pin');
  assert.match(pin.version, /^\d+\.\d+\.\d+$/);
  assert.equal(pin.source_url, 'https://registry.npmjs.org/');
  for (const field of ['tarball_sha256', 'package_lock_sha256', 'tsc_js_sha256']) assert.match(pin[field], /^[0-9a-f]{64}$/, field);
  assert.match(pin.integrity, /^sha512-/);
});

test('the installed TypeScript matches the pin (skipped when the out-of-repo install root is absent)', {skip: toolchainAbsent}, () => {
  const installed = JSON.parse(readFileSync(join(pin.install_root, 'node_modules/typescript/package.json'), 'utf8'));
  assert.equal(installed.version, pin.version);
  assert.equal(sha256(readFileSync(join(pin.install_root, 'node_modules/typescript/lib/tsc.js'))), pin.tsc_js_sha256);
  assert.equal(sha256(readFileSync(join(pin.install_root, pin.tarball))), pin.tarball_sha256);
  assert.equal(sha256(readFileSync(join(pin.install_root, 'package-lock.json'))), pin.package_lock_sha256);
  const member = spawnSync('tar', ['-xzOf', join(pin.install_root, pin.tarball), 'package/lib/tsc.js'], {maxBuffer: 64 * 1024 * 1024});
  assert.equal(member.status, 0);
  assert.equal(sha256(member.stdout), pin.tsc_js_sha256, 'installed tsc.js is the member of the pinned tarball');
  const lock = JSON.parse(readFileSync(join(pin.install_root, 'package-lock.json'), 'utf8'));
  assert.equal(lock.packages['node_modules/typescript'].integrity, pin.integrity);
  assert.equal(lock.packages['node_modules/typescript'].version, pin.version);
  const native = lock.packages[`node_modules/${pin.native_package.package}`];
  assert.deepEqual({version: native.version, integrity: native.integrity}, {version: pin.native_package.version, integrity: pin.native_package.integrity}, 'the native compiler package is locked at the pinned integrity');
});

function compile(files, label) {
  const dir = mkdtempSync(join(tmpdir(), `khan-tsc-${label}-`));
  try {
    const project = join(dir, 'tsconfig.json');
    writeFileSync(project, JSON.stringify({extends: join(bindings, 'consumer/tsconfig.json'), files}));
    return spawnSync(process.execPath, [tsc, '-p', project], {encoding: 'utf8'});
  } finally { rmSync(dir, {recursive: true, force: true}); }
}

test('tsc --strict --noEmit accepts the generated declarations and a typed consumer', {skip: toolchainAbsent}, () => {
  const run = compile([join(bindings, 'consumer/positive.ts')], 'positive');
  assert.equal(run.status, 0, run.stdout + run.stderr);
  const config = JSON.parse(readFileSync(join(bindings, 'consumer/tsconfig.json'), 'utf8')).compilerOptions;
  assert.equal(config.strict, true);
  assert.equal(config.noEmit, true);
  assert.equal(config.noImplicitAny, true);
});

test('tsc rejects each negative consumer with the expected diagnostic', {skip: toolchainAbsent}, () => {
  const dir = join(bindings, 'consumer/negative');
  const cases = readdirSync(dir).filter(file => file.endsWith('.ts'));
  assert.ok(cases.length >= 12);
  for (const file of cases) {
    const expected = /^\/\/ expect: (TS\d+)$/m.exec(readFileSync(join(dir, file), 'utf8'))?.[1];
    assert.ok(expected, file);
    const run = compile([join(dir, file)], 'negative');
    assert.notEqual(run.status, 0, `${file} must not compile`);
    const codes = [...new Set((run.stdout.match(/error (TS\d+)/g) ?? []).map(match => match.slice(6)))];
    assert.deepEqual(codes, [expected], `${file}: ${run.stdout}`);
  }
});

test('the type-stripped TypeScript consumer runs against the real artifact', {skip: toolchainAbsent}, () => {
  const script = `import {run} from ${JSON.stringify(pathToFileURL(join(bindings, 'consumer/positive.ts')).href)};
    import {readFileSync} from 'node:fs';
    const outcome = await run(readFileSync(${JSON.stringify(join(bindings, 'fixtures/scalar.wasm'))}));
    process.stdout.write(JSON.stringify({...outcome, squared: String(outcome.squared)}));`;
  const run = spawnSync(process.execPath, ['--input-type=module', '-e', script], {encoding: 'utf8'});
  assert.equal(run.status, 0, run.stderr);
  assert.deepEqual(JSON.parse(run.stdout), {squared: '49', both: false, output: '144\n7\n', trap: {code: 1, kind: 'arithmetic-trap', recoverable: false, partial_effects: true, diagnostic: 'R001'}, stateAfterTrap: 'poisoned', liveInside: 1});
});
