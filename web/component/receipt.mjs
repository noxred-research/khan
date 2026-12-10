#!/usr/bin/env node
import {mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
import {instantiateComponentPackage, validateComponentPackage} from '../component-adapter.mjs';
import {PACKAGES, buildComponentFixtures} from './build.mjs';
import {loadPins, runTool, verifyToolchain} from './toolchain.mjs';

/**
 * Writes the retained receipt of the component adapter experiment (K021-AC02): the exact pins, the digests of the Khan
 * artifact and of every component, what wasmtime did with each sample, what the adapter did through jco in Node, and the
 * codes of every mismatch. Nothing is inferred: a result is recorded as the tool printed it.
 * Usage: receipt.mjs --compiler <khan CLI> --out <receipt.json>
 */
const argument = name => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : undefined; };
const compiler = resolve(argument('--compiler') ?? process.env.KHAN_WASM_TEST_CLI ?? (() => { throw new Error('missing --compiler'); })());
const out = resolve(argument('--out') ?? (() => { throw new Error('missing --out'); })());
const pins = loadPins();
const root = mkdtempSync(join(tmpdir(), 'khan-component-receipt-'));
try {
  const build = buildComponentFixtures({outDir: join(root, 'out'), khanCli: compiler});
  const tools = verifyToolchain(pins);
  const scrub = text => String(text).replace(/\/tmp\/khan-component-receipt-[A-Za-z0-9]+/g, '<temp>');
  const code = async fn => { try { await fn(); return 'no error'; } catch (error) { return error.code ?? `unexpected ${error.name}`; } };
  const load = name => {
    const directory = join(root, 'out', name);
    const descriptor = JSON.parse(readFileSync(join(directory, 'khan.component.json'), 'utf8'));
    return {directory, descriptor, componentBytes: new Uint8Array(readFileSync(join(directory, descriptor.component.path))),
      files: new Map(descriptor.adapter.files.map(file => [file.path, new Uint8Array(readFileSync(join(directory, file.path)))])), importModule: path => import(pathToFileURL(join(directory, path)).href)};
  };
  const wasmtime = {};
  const invoke = (name, call) => {
    const run = runTool(tools, 'wasmtime', ['run', '--invoke', call, join(root, 'out', name, 'component.wasm')]);
    return {call, exit: run.status, stdout: run.stdout.trim(), stderr_tail: scrub(run.stderr.trim().split('\n').filter(Boolean).join(' | ')).slice(0, 400)};
  };
  wasmtime.adder = ['add(40, 2)', 'add(-5, 3)', 'add(0, 0)'].map(call => invoke('adder', call));
  wasmtime['metered-adder'] = [invoke('metered-adder', 'add(1, 2)')];
  wasmtime['wasi-random'] = [invoke('wasi-random', 'add(40, 2)')];
  const conformance = {};
  for (const [name, world] of [['adder', 'adder'], ['metered-adder', 'metered-adder'], ['wasi-random', 'adder'], ['wrong-version', 'adder'], ['extra-export', 'adder'], ['undeclared-host', 'adder']]) {
    const result = runTool(tools, 'wasm-tools', ['component', 'targets', '--world', world, join(resolve(import.meta.dirname, 'wit')), join(root, 'out', name, 'component.wasm')]);
    conformance[name] = {world, exit: result.status, stderr_tail: scrub(String(result.stderr).trim().split('\n')[0] ?? '').slice(0, 240)};
  }
  const jco = {};
  {
    const sample = load('adder');
    const instance = await instantiateComponentPackage({...sample, hostImports: {}}, pins);
    jco.adder = {imports: instance.imports, results: [[40n, 2n], [-5n, 3n], [0n, 0n]].map(args => ({call: `add(${args.join(', ')})`, value: String(instance.exports['khan:scalar/ops@0.1.0'].add(...args))}))};
    let ticks = 0;
    const metered = await instantiateComponentPackage({...load('metered-adder'), hostImports: {'khan:scalar/meter@0.1.0': {tick: count => { ticks += count; }}}}, pins);
    jco['metered-adder'] = {imports: metered.imports, call: 'add(40, 2)', value: String(metered.exports['khan:scalar/ops@0.1.0'].add(40n, 2n)), ticks_observed: ticks};
  }
  const adapter = {};
  for (const [name, spec] of Object.entries(PACKAGES)) {
    const sample = load(name);
    adapter[name] = {declared_world: spec.world, code: await code(() => validateComponentPackage(sample.descriptor, sample.componentBytes, pins)), expected: spec.mismatch ?? 'no error'};
  }
  const metered = load('metered-adder');
  const asAdder = JSON.parse(JSON.stringify(metered.descriptor));
  asAdder.world.id = 'khan:scalar/adder@0.1.0';
  adapter['metered-adder-declared-as-adder'] = {declared_world: asAdder.world.id, code: await code(() => validateComponentPackage(asAdder, metered.componentBytes, pins)), expected: 'C002'};
  const receipt = {
    schema_version: 1, kind: 'khan-component-adapter-receipt', qualification: 'not-qualified', publication_authorized: false,
    scope: 'K021-AC02: one Khan scalar artifact wrapped as a component with a declared world, run in wasmtime and through the pinned jco transpile route in Node; mismatches refused. One Linux host; the browser runs of the same route are in khan/evidence/web/host-world/.',
    measured_at_utc: new Date().toISOString(), node: process.version,
    pins: {install_root: pins.install_root, wasmtime: pins.tools.wasmtime.output, wasm_tools: pins.tools['wasm-tools'].output, jco: pins.tools.jco.version, jco_transpile: pins.tools.jco.transpile_engine.version,
      binary_sha256: {wasmtime: tools.wasmtime.binary_sha256, 'wasm-tools': tools['wasm-tools'].binary_sha256}, jco_tarball_sha256: pins.tools.jco.tarball_sha256, jco_package_lock_sha256: pins.tools.jco.package_lock_sha256,
      wit_sha256: pins.wit.sha256, wasi_version_used_by_mismatch_fixture: pins.wasi.version, transpile_options: pins.transpile_options},
    khan: {source: 'fn add(a i64, b i64) -> i64 { a b + }', compiler_sha256: build.khan_compile.cli_sha256, artifact: build.artifact},
    components: Object.fromEntries(Object.entries(build.packages).map(([name, item]) => [name, {world: item.world, component_sha256: item.component_sha256, targets_declared_world: item.conforms, adapter_files: item.files}])),
    wasm_tools_component_targets: conformance,
    wasmtime, jco, adapter,
    notes: [
      'wasmtime ran with default flags and no --dir/--env/-S inherit options.',
      'The wasi-random sample is deliberately outside its declared world: the adapter refuses it (C002) although wasmtime links its WASI import from its own default WASI implementation; this is why the declared world is checked before any engine links the component.',
      'wasm-tools component targets accepts the extra-export sample (a component may export more than a world requires); the adapter is stricter by design and requires the exact declared export set (C003).',
      'jco output was generated with --no-wasi-shim, so @bytecodealliance/preview2-shim is not part of any generated file.',
    ],
  };
  mkdirSync(resolve(out, '..'), {recursive: true});
  writeFileSync(out, `${JSON.stringify(receipt, (key, value) => (typeof value === 'bigint' ? String(value) : value), 1)}\n`);
  console.log(`wrote ${out}`);
} finally {
  rmSync(root, {recursive: true, force: true});
}
