import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {COMPONENT_KIND, readComponentInterface} from '../component-adapter.mjs';
import {COMPONENT_DIR, loadPins, mustRun, verifyToolchain} from './toolchain.mjs';

/**
 * Builds the component samples of the pinned adapter experiment into a new directory:
 *   - the real Khan scalar artifact (`khan build --target wasm32-web` of `add(i64, i64) -> i64`) is embedded
 *     byte-for-byte as the first core module of each component (text -> `wasm-tools parse`, then the module bytes are
 *     replaced by the compiler's own bytes, so the artifact digest in the component equals the compiler output);
 *   - `adder` and `metered-adder` conform to the two pinned worlds (checked with `wasm-tools component targets`) and are
 *     transpiled by the pinned jco with the pinned options;
 *   - `wasi-random`, `undeclared-host`, `wrong-version` and `extra-export` are deliberate world/import mismatches.
 * Every package gets a `khan.component.json` descriptor (the component digest, embedded artifact digest and adapter
 * output digests) that the adapter checks before running anything.
 */
export const KHAN_SOURCE = 'fn add(a i64, b i64) -> i64 { a b + }\n';
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');

export const PACKAGES = Object.freeze({
  adder: {world: 'khan:scalar/adder@0.1.0', template: 'adder', transpile: true},
  'metered-adder': {world: 'khan:scalar/metered-adder@0.1.0', template: 'metered-adder', transpile: true},
  'wasi-random': {world: 'khan:scalar/adder@0.1.0', template: 'wasi-random', mismatch: 'C002'},
  'undeclared-host': {world: 'khan:scalar/adder@0.1.0', template: 'undeclared-host', mismatch: 'C002'},
  'wrong-version': {world: 'khan:scalar/adder@0.1.0', template: 'wrong-version', mismatch: 'C003'},
  'extra-export': {world: 'khan:scalar/adder@0.1.0', template: 'extra-export', mismatch: 'C003'},
});

function leb(value) {
  const out = [];
  do { let byte = value & 0x7f; value >>>= 7; if (value) byte |= 0x80; out.push(byte); } while (value);
  return out;
}

/** Replace the payload of the `index`th top-level core-module section of a component with `replacement`. */
export function spliceCoreModule(component, index, replacement) {
  const parts = [component.subarray(0, 8)];
  let at = 8;
  let seen = 0;
  while (at < component.length) {
    const sectionStart = at;
    const id = component[at++];
    let size = 0;
    for (let shift = 0; ; shift += 7) { const byte = component[at++]; size += (byte & 0x7f) * 2 ** shift; if (!(byte & 0x80)) break; }
    const payloadEnd = at + size;
    if (id === 1 && seen++ === index) parts.push(Uint8Array.from([1, ...leb(replacement.length)]), replacement);
    else parts.push(component.subarray(sectionStart, payloadEnd));
    at = payloadEnd;
  }
  const out = new Uint8Array(parts.reduce((n, part) => n + part.length, 0));
  let offset = 0;
  for (const part of parts) { out.set(part, offset); offset += part.length; }
  return out;
}

export function buildComponentFixtures({outDir, khanCli}) {
  const pins = loadPins();
  const tools = verifyToolchain(pins);
  if (existsSync(outDir) && readdirSync(outDir).length) throw new Error(`${outDir} is not empty`);
  mkdirSync(outDir, {recursive: true});
  const artifactDir = join(outDir, 'khan-artifact');
  mkdirSync(artifactDir);
  writeFileSync(join(artifactDir, 'add.kh'), KHAN_SOURCE);
  const khanPath = join(artifactDir, 'add.wasm');
  const compile = spawnSync(khanCli, ['build', join(artifactDir, 'add.kh'), '--target', 'wasm32-web', '-o', khanPath], {encoding: 'utf8'});
  if (compile.status !== 0) throw new Error(`khan build failed: ${compile.stderr}`);
  const compiled = {cli: khanCli, cli_sha256: sha256(readFileSync(khanCli)), stdout: compile.stdout.trim()};
  const artifact = new Uint8Array(readFileSync(khanPath));
  const artifactSha = sha256(artifact);
  const printed = mustRun(tools, 'wasm-tools', ['print', khanPath]).stdout.trim();
  const coreText = printed.replace(/^\(module(?: \$[^\s)]+)?/, '(core module $khan');
  if (coreText === printed) throw new Error('unexpected wasm-tools print output');
  const exportName = /export\\22:\\22(khan_[0-9a-f]+)\\22/.exec(printed)?.[1];
  if (!exportName) throw new Error('the artifact ABI record names no Khan export');
  const witPath = join(COMPONENT_DIR, pins.wit.path);
  const result = {khan_compile: compiled, artifact: {path: 'khan-artifact/add.wasm', sha256: artifactSha, size: artifact.length, export: exportName}, packages: {}, tools: {}};
  for (const [name, spec] of Object.entries(PACKAGES)) {
    const directory = join(outDir, name);
    mkdirSync(directory);
    const template = readFileSync(join(COMPONENT_DIR, 'fixtures', `${spec.template}.wat.in`), 'utf8').replace('@KHAN_CORE@', () => coreText).replaceAll('@KHAN_EXPORT@', exportName);
    writeFileSync(join(directory, 'component.wat'), template);
    mustRun(tools, 'wasm-tools', ['parse', join(directory, 'component.wat'), '-o', join(directory, 'component.text.wasm')]);
    const spliced = spliceCoreModule(new Uint8Array(readFileSync(join(directory, 'component.text.wasm'))), 0, artifact);
    rmSync(join(directory, 'component.text.wasm'));
    const componentPath = join(directory, 'component.wasm');
    writeFileSync(componentPath, spliced);
    mustRun(tools, 'wasm-tools', ['validate', componentPath]);
    const iface = readComponentInterface(spliced);
    if (sha256(iface.coreModules[0]) !== artifactSha) throw new Error(`${name}: embedded Khan artifact differs from the compiler output`);
    const world = pins.worlds[spec.world];
    let conforms = null;
    if (!spec.mismatch) {
      mustRun(tools, 'wasm-tools', ['component', 'targets', '--world', world.wit_world, join(COMPONENT_DIR, 'wit'), componentPath]);
      conforms = `wasm-tools component targets --world ${world.wit_world}: conforms`;
    }
    const files = [];
    if (spec.transpile) {
      const js = join(directory, 'js');
      mustRun(tools, 'jco', ['transpile', componentPath, '-o', js, '--name', name, ...pins.transpile_options]);
      // The generated type declarations are not part of the runnable package; the descriptor lists only what runs.
      rmSync(join(js, 'interfaces'), {recursive: true, force: true});
      for (const file of readdirSync(js)) if (file.endsWith('.d.ts')) rmSync(join(js, file));
      for (const file of readdirSync(js).sort()) {
        if (!/\.(js|wasm)$/.test(file)) continue;
        const bytes = readFileSync(join(js, file));
        files.push({path: `js/${file}`, role: file.endsWith('.wasm') ? 'core' : 'glue', size: bytes.length, sha256: sha256(bytes)});
      }
    }
    const descriptor = {
      schema_version: 1, kind: COMPONENT_KIND, name,
      world: {id: spec.world, wit_sha256: pins.wit.sha256},
      component: {path: 'component.wasm', size: spliced.length, sha256: sha256(spliced)},
      embedded_khan_artifacts: [{module_index: 0, sha256: artifactSha, abi_version: 'scalar-wasm-0', export: exportName, function: 'add', source: 'khan-artifact/add.kh'}],
      adapter: {route: 'jco-transpile', jco: pins.tools.jco.version, jco_transpile: pins.tools.jco.transpile_engine.version, options: pins.transpile_options, files},
    };
    writeFileSync(join(directory, 'khan.component.json'), `${JSON.stringify(descriptor, null, 1)}\n`);
    result.packages[name] = {directory: name, world: spec.world, mismatch: spec.mismatch ?? null, conforms, component_sha256: descriptor.component.sha256, files};
  }
  copyFileSync(witPath, join(outDir, 'khan-scalar.wit'));
  result.tools = tools;
  result.wit_sha256 = pins.wit.sha256;
  return result;
}
