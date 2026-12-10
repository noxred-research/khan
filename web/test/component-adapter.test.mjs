import {test as nodeTest, before, after} from 'node:test';
import assert from 'node:assert/strict';
import {existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
import {HostAuthorityError, readModuleImports, validateHostPackage} from '../host-authorities.mjs';
import {instantiateComponentPackage, isComponentBinary, readComponentInterface, validateComponentPackage} from '../component-adapter.mjs';
import {PACKAGES, buildComponentFixtures} from '../component/build.mjs';
import {loadPins, mustRun, runTool, verifyToolchain} from '../component/toolchain.mjs';
import {manifestFor} from '../qualification/host-fixtures.mjs';
import {compilerPath} from './support.mjs';

// Separate pinned WASI/component adapter experiment (ADR-K021, K021-AC02): the real Khan scalar artifact wrapped as a
// component with a declared world, run in wasmtime and through jco in Node, and refused with C001/C002/C003 on mismatch.
const pins = loadPins();
const absent = !existsSync(process.env.KHAN_COMPONENT_TOOLCHAIN ?? pins.install_root)
  && 'the pinned component toolchain is absent (install it per component/pins.json, or set KHAN_COMPONENT_TOOLCHAIN)';
const test = absent ? (name, ...rest) => nodeTest(name, {skip: absent}, () => {}) : nodeTest;
let tools;
let root;
let built;
const load = name => {
  const directory = join(root, name);
  const descriptor = JSON.parse(readFileSync(join(directory, 'khan.component.json'), 'utf8'));
  const componentBytes = new Uint8Array(readFileSync(join(directory, descriptor.component.path)));
  const files = new Map(descriptor.adapter.files.map(file => [file.path, new Uint8Array(readFileSync(join(directory, file.path)))]));
  return {directory, descriptor, componentBytes, files, importModule: path => import(pathToFileURL(join(directory, path)).href)};
};
const code = async fn => { try { await fn(); } catch (error) { return error.code ?? `unexpected ${error.name}: ${error.message}`; } return 'no error'; };
const message = async fn => { try { await fn(); } catch (error) { return error.message; } return ''; };
const clone = value => JSON.parse(JSON.stringify(value));

before(() => {
  if (absent) return;
  tools = verifyToolchain(pins);
  root = mkdtempSync(join(tmpdir(), 'khan-component-'));
  built = buildComponentFixtures({outDir: join(root, 'out'), khanCli: compilerPath()});
  root = join(root, 'out');
});
after(() => { if (!absent) rmSync(join(root, '..'), {recursive: true, force: true}); });

test('the toolchain is the pinned one: exact versions and digests recorded in component/pins.json', () => {
  assert.equal(tools.wasmtime.output, 'wasmtime 51.0.1 (af889753a 2026-12-04)');
  assert.equal(tools['wasm-tools'].output, 'wasm-tools 1.264.0 (9929c14cf 2026-12-02)');
  assert.equal(tools.jco.version, '1.43.0');
  for (const tool of ['wasmtime', 'wasm-tools']) assert.match(tools[tool].binary_sha256, /^[0-9a-f]{64}$/);
  assert.match(pins.tools.jco.tarball_sha256, /^[0-9a-f]{64}$/);
  assert.deepEqual(pins.tools.jco.preview2_shim.used_by_generated_output, false);
});

test('a Khan scalar artifact is embedded byte-for-byte and each conforming package matches its declared world', () => {
  assert.equal(built.artifact.sha256, 'a9f9b36007490d71641b89dd4a218082e9e642821dfae8d5b85e1db2f098abfb', 'the artifact is the compiler output for add(i64, i64) -> i64');
  for (const name of Object.keys(PACKAGES)) {
    const {componentBytes, descriptor} = load(name);
    assert.ok(isComponentBinary(componentBytes));
    assert.equal(descriptor.embedded_khan_artifacts[0].sha256, built.artifact.sha256);
  }
  for (const [name, world] of [['adder', 'adder'], ['metered-adder', 'metered-adder']]) {
    const {directory} = load(name);
    const targets = runTool(tools, 'wasm-tools', ['component', 'targets', '--world', world, join(resolve(import.meta.dirname, '../component/wit')), join(directory, 'component.wasm')]);
    assert.equal(targets.status, 0, targets.stderr);
  }
  // A component that adds a WASI import does not target the declared world: the pinned tool refuses it as well.
  const mismatch = runTool(tools, 'wasm-tools', ['component', 'targets', '--world', 'adder', join(resolve(import.meta.dirname, '../component/wit')), join(load('wasi-random').directory, 'component.wasm')]);
  assert.notEqual(mismatch.status, 0);
});

test('the pure-JS interface reader agrees with wasm-tools on every sample', () => {
  for (const name of Object.keys(PACKAGES)) {
    const {directory, componentBytes} = load(name);
    const wit = mustRun(tools, 'wasm-tools', ['component', 'wit', join(directory, 'component.wasm')]).stdout;
    const world = /world root \{([^}]*)\}/s.exec(wit)[1];
    const fromTool = kind => [...world.matchAll(new RegExp(`^\\s*${kind} ([^;]+);$`, 'gm'))].map(match => match[1]).sort();
    const found = readComponentInterface(componentBytes);
    assert.deepEqual(found.imports.map(item => item.name).sort(), fromTool('import'), `${name} imports`);
    assert.deepEqual(found.exports.map(item => item.name).sort(), fromTool('export'), `${name} exports`);
  }
});

test('wasmtime runs the declared-world sample; an unsatisfied declared import is not linked from ambient authority', () => {
  const adder = load('adder');
  for (const [call, expected] of [['add(40, 2)', '42'], ['add(-5, 3)', '-2'], ['add(0, 0)', '0']]) {
    const run = runTool(tools, 'wasmtime', ['run', '--invoke', call, join(adder.directory, 'component.wasm')]);
    assert.equal(run.status, 0, run.stderr);
    assert.equal(run.stdout.trim(), expected);
  }
  // The metered component imports khan:scalar/meter; the wasmtime CLI has no such host function, so linking fails.
  const metered = runTool(tools, 'wasmtime', ['run', '--invoke', 'add(1, 2)', join(load('metered-adder').directory, 'component.wasm')]);
  assert.notEqual(metered.status, 0);
  assert.match(metered.stderr, /khan:scalar\/meter@0\.1\.0/);
});

test('jco route in Node: the declared-world sample runs through the adapter with no ambient object passed', async () => {
  const sample = load('adder');
  const calls = {fetch: 0};
  const realFetch = globalThis.fetch;
  globalThis.fetch = (...args) => { calls.fetch++; return realFetch(...args); };
  try {
    const instance = await instantiateComponentPackage({...sample, hostImports: {}}, pins);
    assert.deepEqual(Object.keys(instance.exports), ['khan:scalar/ops@0.1.0']);
    assert.deepEqual(Object.keys(instance.exports['khan:scalar/ops@0.1.0']), ['add']);
    assert.equal(instance.exports['khan:scalar/ops@0.1.0'].add(40n, 2n), 42n);
    assert.equal(instance.exports['khan:scalar/ops@0.1.0'].add(-5n, 3n), -2n);
    assert.deepEqual(instance.imports, []);
  } finally {
    globalThis.fetch = realFetch;
  }
  assert.equal(calls.fetch, 0, 'the generated glue made no fetch call');
  const glue = new TextDecoder().decode(sample.files.get('js/adder.js'));
  assert.doesNotMatch(glue, /^import\s/m, 'the glue has no static import (no preview2-shim, no node: module)');
  assert.doesNotMatch(glue, /preview2-shim|wasi:/);
  assert.deepEqual([...glue.matchAll(/import\(("[^"]+")\)/g)].map(match => match[1]), [], 'the glue has no dynamic import at all (jco 1.43.0 no longer emits the dormant Node file loader that earlier versions kept behind nodejsCompat)');
});

test('a declared host import is reachable only through its declared interface', async () => {
  const sample = load('metered-adder');
  let ticks = 0;
  const instance = await instantiateComponentPackage({...sample, hostImports: {'khan:scalar/meter@0.1.0': {tick: count => { ticks += count; }}}}, pins);
  const {add} = instance.exports['khan:scalar/ops@0.1.0'];
  assert.equal(add(40n, 2n), 42n);
  assert.equal(add(1n, 1n), 2n);
  assert.equal(ticks, 2, 'one declared tick per call');
  assert.deepEqual(instance.imports, ['khan:scalar/meter@0.1.0']);
  // The host cannot pass more than the declared surface, nor omit the declared one.
  assert.equal(await code(() => instantiateComponentPackage({...sample, hostImports: {}}, pins)), 'H005');
  assert.equal(await code(() => instantiateComponentPackage({...sample, hostImports: {'khan:scalar/meter@0.1.0': {tick() {}, steal() {}}}}, pins)), 'H005');
  assert.equal(await code(() => instantiateComponentPackage({...sample, hostImports: {'khan:scalar/meter@0.1.0': {tick() {}}, 'wasi:cli/environment@0.2.12': {}}}, pins)), 'C002');
  const plain = load('adder');
  assert.equal(await code(() => instantiateComponentPackage({...plain, hostImports: {'khan:scalar/meter@0.1.0': {tick() {}}}}, pins)), 'C002', 'a world that declares no import accepts no host import');
});

test('mismatched worlds and imports fail with C001/C002/C003 before any glue runs', async () => {
  const run = async name => {
    const sample = load(name);
    sample.importModule = () => { throw new Error('glue must not be imported'); };
    return validateComponentPackage(sample.descriptor, sample.componentBytes, pins);
  };
  for (const [name, spec] of Object.entries(PACKAGES).filter(([, item]) => item.mismatch)) {
    assert.equal(await code(() => run(name)), spec.mismatch, name);
  }
  const wasi = await message(() => run('wasi-random'));
  assert.match(wasi, /wasi:random\/random@0\.2\.12 is outside the declared world khan:scalar\/adder@0\.1\.0: it needs a WASI interface/);
  assert.match(await message(() => run('wrong-version')), /differ from the declared world/);
  // A component valid for one pinned world is refused under the other.
  const metered = load('metered-adder');
  const asAdder = clone(metered.descriptor);
  asAdder.world.id = 'khan:scalar/adder@0.1.0';
  assert.equal(await code(() => validateComponentPackage(asAdder, metered.componentBytes, pins)), 'C002');
  // Worlds, WIT digests and adapter routes/versions are not trusted unless pinned.
  const adder = load('adder');
  for (const mutate of [d => { d.world.id = 'wasi:cli/command@0.2.12'; }, d => { d.world.id = 'khan:scalar/adder@0.1.1'; }, d => { d.world.wit_sha256 = '0'.repeat(64); },
    d => { d.adapter.jco = '1.41.0'; }, d => { d.adapter.route = 'componentize-js'; }, d => { d.adapter.options = [...d.adapter.options, '--wasi-shim']; }]) {
    const tampered = clone(adder.descriptor);
    mutate(tampered);
    assert.equal(await code(() => validateComponentPackage(tampered, adder.componentBytes, pins)), 'C003');
  }
  // The core-module loader keeps refusing components (C001) and WASI core modules (C002).
  assert.equal(await code(async () => readModuleImports(adder.componentBytes)), 'C001');
  const cpu = new Uint8Array(readFileSync(join(root, 'khan-artifact/add.wasm')));
  assert.equal(await code(async () => validateHostPackage(await manifestFor('c', cpu, {}), adder.componentBytes)), 'C001');
  const dir = mkdtempSync(join(tmpdir(), 'khan-wasi-core-'));
  try {
    writeFileSync(join(dir, 'w.wat'), '(module (import "wasi_snapshot_preview1" "fd_write" (func (param i32 i32 i32 i32) (result i32))) (memory (export "memory") 1))');
    mustRun(tools, 'wasm-tools', ['parse', join(dir, 'w.wat'), '-o', join(dir, 'w.wasm')]);
    const wasiCore = new Uint8Array(readFileSync(join(dir, 'w.wasm')));
    assert.equal(await code(async () => validateHostPackage(await manifestFor('w', wasiCore, {}), wasiCore)), 'C002');
  } finally {
    rmSync(dir, {recursive: true, force: true});
  }
  // A descriptor that names a core module as its component is refused.
  const core = clone(adder.descriptor);
  assert.equal(await code(() => validateComponentPackage(core, cpu, pins)), 'H005');
});

test('digests bind the component, the embedded Khan artifact and every adapter output file', async () => {
  const adder = load('adder');
  const flipped = Uint8Array.from(adder.componentBytes);
  flipped[flipped.length - 1] ^= 1;
  assert.equal(await code(() => validateComponentPackage(adder.descriptor, flipped, pins)), 'H007');
  const wrongArtifact = clone(adder.descriptor);
  wrongArtifact.embedded_khan_artifacts[0].sha256 = '1'.repeat(64);
  assert.equal(await code(() => validateComponentPackage(wrongArtifact, adder.componentBytes, pins)), 'H007');
  for (const file of adder.descriptor.adapter.files) {
    const files = new Map(adder.files);
    const bytes = Uint8Array.from(files.get(file.path));
    bytes[bytes.length >> 1] ^= 1;
    files.set(file.path, bytes);
    assert.equal(await code(() => instantiateComponentPackage({...adder, files, hostImports: {}}, pins)), 'H007', file.path);
  }
  const missing = new Map(adder.files);
  missing.delete('js/adder.core.wasm');
  assert.equal(await code(() => instantiateComponentPackage({...adder, files: missing, hostImports: {}}, pins)), 'H007');
});

test('the pure-JS reader is bounded: truncated, mutated and non-component input is refused, never read past', () => {
  const {componentBytes} = load('metered-adder');
  assert.equal(readComponentInterface(componentBytes).imports.length, 1);
  for (const length of [8, 9, 20, 100, 400, componentBytes.length - 1]) {
    let outcome;
    try { readComponentInterface(componentBytes.subarray(0, length)); outcome = 'parsed'; } catch (error) { outcome = error instanceof HostAuthorityError ? error.code : `unexpected ${error.name}`; }
    assert.ok(outcome === 'H005' || outcome === 'parsed', `prefix ${length}: ${outcome}`);
  }
  assert.throws(() => readComponentInterface(Uint8Array.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0])), error => error.code === 'H005');
  for (let at = 8; at < componentBytes.length; at += 17) {
    const mutated = Uint8Array.from(componentBytes);
    mutated[at] ^= 0xff;
    try { readComponentInterface(mutated); } catch (error) { assert.ok(error instanceof HostAuthorityError && error.code === 'H005', `mutation at ${at}: ${error.name} ${error.message}`); }
  }
});

test('the retained adapter receipt records the pins and results the adapter reproduces', async () => {
  const receipt = JSON.parse(readFileSync(resolve(import.meta.dirname, '../../evidence/web/component/adapter-receipt.json'), 'utf8'));
  assert.equal(receipt.qualification, 'not-qualified');
  assert.equal(receipt.publication_authorized, false);
  assert.equal(receipt.pins.wasmtime, pins.tools.wasmtime.output);
  assert.equal(receipt.pins.wasm_tools, pins.tools['wasm-tools'].output);
  assert.equal(receipt.pins.jco, pins.tools.jco.version);
  assert.equal(receipt.pins.wit_sha256, pins.wit.sha256);
  assert.deepEqual(receipt.pins.binary_sha256, {wasmtime: pins.tools.wasmtime.binary_sha256, 'wasm-tools': pins.tools['wasm-tools'].binary_sha256});
  assert.equal(receipt.khan.artifact.sha256, built.artifact.sha256, 'the receipt names the same compiler artifact this build produced');
  for (const [name, spec] of Object.entries(PACKAGES)) assert.equal(receipt.adapter[name].code, spec.mismatch ?? 'no error', name);
  assert.deepEqual(receipt.wasmtime.adder.map(run => run.stdout), ['42', '-2', '0']);
  assert.notEqual(receipt.wasmtime['metered-adder'][0].exit, 0);
  assert.equal(receipt.wasmtime['wasi-random'][0].exit, 0, 'wasmtime itself links the undeclared WASI import; the adapter does not');
  assert.deepEqual(receipt.jco.adder.results.map(run => run.value), ['42', '-2', '0']);
  assert.equal(receipt.jco['metered-adder'].ticks_observed, 1);
  assert.doesNotMatch(JSON.stringify(receipt), /\/tmp\//);
});
