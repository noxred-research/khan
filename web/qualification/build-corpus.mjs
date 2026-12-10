#!/usr/bin/env node
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {copyFileSync, mkdirSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {basename, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {buildFixture} from './host-fixtures.mjs';

/**
 * Build the safe CPU corpus for the browser handoff with the production CLI:
 *   - every `lexical-wasm-v1` case whose Wasm cell is a runtime observation (built exactly as
 *     tools/conformance.py builds it); build-stage refusals are recorded as compile-time cases that
 *     no browser can observe;
 *   - the progressive feature-set bundles (`--wasm-feature-sets`) of a scalar and a resource program;
 *   - two mutated baselines (a SIMD opcode, a shared-memory flag) for forced negative selection.
 * Usage: build-corpus.mjs --khan <khan binary> --out <directory>
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const webRoot = resolve(here, '..');
const khanRoot = resolve(webRoot, '..');
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const CEILINGS = {heap_bytes: '--wasm-view-heap-bytes', owners: '--wasm-view-owners', controls: '--wasm-view-controls', work: '--wasm-view-work'};

function argument(name) {
  const at = process.argv.indexOf(name);
  if (at < 0 || !process.argv[at + 1]) throw new Error(`missing ${name}`);
  return process.argv[at + 1];
}

function run(khan, args) {
  const result = spawnSync(khan, args, {encoding: 'utf8', timeout: 60000});
  return {status: result.status, stdout: result.stdout, stderr: result.stderr};
}

function uleb(value) {
  const bytes = [];
  do {
    let byte = value & 0x7f;
    value >>>= 7;
    if (value) byte |= 0x80;
    bytes.push(byte);
  } while (value);
  return bytes;
}

function readUleb(bytes, at) {
  let value = 0;
  let shift = 0;
  for (;;) {
    const byte = bytes[at.i++];
    value |= (byte & 0x7f) << shift;
    if (!(byte & 0x80)) return value;
    shift += 7;
  }
}

function sections(bytes) {
  const found = [];
  const at = {i: 8};
  while (at.i < bytes.length) {
    const offset = at.i;
    const id = bytes[at.i++];
    const size = readUleb(bytes, at);
    found.push({id, offset, start: at.i, end: at.i + size});
    at.i += size;
  }
  return found;
}

/** Insert stack-neutral instructions before the final `end` of the first function body. */
function spliceCode(bytes, insert) {
  const code = sections(bytes).find(section => section.id === 10);
  const at = {i: code.start};
  const count = readUleb(bytes, at);
  const length = readUleb(bytes, at);
  const body = [...bytes.subarray(at.i, at.i + length - 1), ...insert, 0x0b];
  const payload = [...uleb(count), ...uleb(body.length), ...body, ...bytes.subarray(at.i + length, code.end)];
  return Uint8Array.from([...bytes.subarray(0, code.offset), 10, ...uleb(payload.length), ...payload, ...bytes.subarray(code.end)]);
}

function memoryFlags(bytes, flags) {
  const memory = sections(bytes).find(section => section.id === 5);
  const out = Uint8Array.from(bytes);
  out[memory.start + 1] = flags;
  return out;
}

function main() {
  const khan = resolve(argument('--khan'));
  const out = resolve(argument('--out'));
  rmSync(out, {recursive: true, force: true});
  const lexicalDirectory = join(out, 'lexical');
  const featureDirectory = join(out, 'features');
  const work = join(out, 'work');
  for (const directory of [lexicalDirectory, featureDirectory, work, join(out, 'mutants')]) mkdirSync(directory, {recursive: true});

  const corpusPath = join(khanRoot, 'conformance/lexical-wasm-v1.json');
  const corpusBytes = readFileSync(corpusPath);
  const source = JSON.parse(corpusBytes);
  const lexical = [];
  const compileTime = [];
  for (const entry of source.cases) {
    const cell = entry.environments.wasm;
    if (!cell || cell.support === 'not_applicable') continue;
    const sourcePath = join(work, `${entry.id}.kh`);
    writeFileSync(sourcePath, entry.source);
    const target = join(lexicalDirectory, `${entry.id}.wasm`);
    const args = ['build', sourcePath, '--target', 'wasm32-web', '--language-profile', entry.language_profile,
      '--wasm-contract', cell.wasm_contract];
    for (const [key, flag] of Object.entries(CEILINGS)) if (key in (cell.wasm_view_limits ?? {})) args.push(flag, String(cell.wasm_view_limits[key]));
    args.push('-o', target);
    const built = run(khan, args);
    if (cell.expected_stage === 'build') {
      const codes = [...(built.stderr + built.stdout).matchAll(/\b[A-Z]{1,2}\d{3}\b/g)].map(match => match[0]);
      compileTime.push({id: entry.id, expected_codes: cell.expected.diagnostic_codes, build_exit: built.status, observed_codes: [...new Set(codes)]});
      continue;
    }
    if (built.status !== 0) throw new Error(`corpus case ${entry.id} failed to build: ${built.stderr}`);
    const module = readFileSync(target);
    const manifest = readFileSync(target.replace(/\.wasm$/, '.web.json'));
    lexical.push({
      id: entry.id, category: entry.category, language_profile: entry.language_profile,
      module: `lexical/${entry.id}.wasm`, manifest: `lexical/${entry.id}.web.json`,
      module_sha256: sha256(module), manifest_sha256: sha256(manifest),
      expected: {exit: cell.expected.exit, stdout: cell.expected.stdout, diagnostic_codes: cell.expected.diagnostic_codes},
    });
  }

  const features = [];
  const addSource = join(work, 'add.kh');
  writeFileSync(addSource, 'fn add(a i64, b i64) -> i64 { a b + } fn main() { 40 2 add println }');
  const bufferSource = join(work, 'buffers.kh');
  copyFileSync(join(khanRoot, 'examples/buffers.kh'), bufferSource);
  for (const [name, input, stdout, call] of [
    ['add', addSource, '42\n', {name: 'add', args: ['40', '2'], expected: '42'}],
    ['buffers', bufferSource, '10\n4\n4\n', undefined],
  ]) {
    const built = run(khan, ['build', input, '--target', 'wasm32-web', '--wasm-feature-sets', '-o', join(featureDirectory, name)]);
    if (built.status !== 0) throw new Error(`web-dist ${name} failed to build: ${built.stderr}`);
    const manifest = readFileSync(join(featureDirectory, name, 'khan.web.json'));
    features.push({name, directory: `features/${name}`, manifest: `features/${name}/khan.web.json`, manifest_sha256: sha256(manifest), expected_stdout: stdout, ...(call ? {call} : {})});
  }

  const addManifest = JSON.parse(readFileSync(join(featureDirectory, 'add', 'khan.web.json'), 'utf8'));
  const baseline = new Uint8Array(readFileSync(join(featureDirectory, 'add', addManifest.package.modules.find(module => module.feature_set === 'mvp').file)));
  const mutants = [];
  const v128Drop = [0xfd, 0x0c, ...new Array(16).fill(0), 0x1a];
  for (const [id, bytes, found] of [
    ['simd-opcode', spliceCode(baseline, v128Drop), ['simd128']],
    ['atomic-opcode', spliceCode(baseline, [0x41, 0, 0xfe, 0x10, 2, 0, 0x1a]), ['atomics']],
    ['shared-memory-flag', memoryFlags(baseline, 3), ['shared-memory']],
  ]) {
    writeFileSync(join(out, 'mutants', `${id}.wasm`), bytes);
    mutants.push({id, path: `mutants/${id}.wasm`, features: found, sha256: sha256(bytes)});
  }

  // Host-authority fixtures (clang-built C modules, not Khan compiler output) for the authority suite.
  mkdirSync(join(out, 'host'), {recursive: true});
  const host = ['fetch', 'dom', 'adapter-info', 'adapter-compute-and-kind', 'cpu-only', 'forbidden-device', 'wasi'].map(name => {
    const module = buildFixture(name);
    writeFileSync(join(out, 'host', `${name}.wasm`), module);
    return {name, module: `host/${name}.wasm`, module_sha256: sha256(module)};
  });

  rmSync(work, {recursive: true, force: true});
  const khanBytes = readFileSync(khan);
  const document = {
    schema_version: 1, kind: 'khan-browser-cpu-corpus',
    source_corpus: {path: 'khan/conformance/lexical-wasm-v1.json', sha256: sha256(corpusBytes), corpus_version: source.corpus_version},
    compiler: {binary: basename(khan), sha256: sha256(khanBytes)},
    lexical, compile_time: compileTime, features, mutants, host,
  };
  writeFileSync(join(out, 'corpus.json'), `${JSON.stringify(document, null, 1)}\n`);
  console.log(JSON.stringify({lexical: lexical.length, compile_time: compileTime.length, features: features.length, mutants: mutants.length, host: host.length, out}));
}

main();
