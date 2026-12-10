#!/usr/bin/env node
// Injected-defect corpus for the release-artifact scan (P009-T02): every real catalog artifact (one per implemented Wasm profile
// and feature set) is mutated once per defect class. Each mutant must be rejected with the class's code by the JavaScript scan
// (`scanReleaseArtifact`) and by the Rust scan (`wasm_features::release_scan`); every unmodified artifact must pass both.
//   node web/abi/release-mutants.mjs --khan <khan binary> --out <directory>     writes the corpus for tests/wasm_release_scan.rs
import {mkdirSync, readFileSync, writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {buildArtifacts, sharedArtifacts} from './artifacts.mjs';

const text = new TextEncoder();
function leb(value) {
  const out = [];
  do { let byte = value & 127; value >>>= 7; if (value) byte |= 128; out.push(byte); } while (value);
  return out;
}
const str = value => { const b = [...text.encode(value)]; return [...leb(b.length), ...b]; };
class Reader {
  constructor(bytes) { this.bytes = bytes; this.at = 0; }
  u32() { let r = 0, shift = 0, b; do { b = this.bytes[this.at++]; r |= (b & 127) << shift; shift += 7; } while (b & 128); return r >>> 0; }
  byte() { return this.bytes[this.at++]; }
  name() { const n = this.u32(); const s = new TextDecoder().decode(this.bytes.subarray(this.at, this.at + n)); this.at += n; return s; }
}

function parse(bytes) {
  const sections = [];
  const r = new Reader(bytes); r.at = 8;
  while (r.at < bytes.length) { const id = r.byte(), size = r.u32(); sections.push({id, payload: bytes.slice(r.at, r.at + size)}); r.at += size; }
  return sections;
}
function assemble(sections) {
  const chunks = [Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0)];
  for (const s of sections) chunks.push(Uint8Array.from([s.id, ...leb(s.payload.length)]), s.payload);
  const out = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
  let at = 0;
  for (const chunk of chunks) { out.set(chunk, at); at += chunk.length; }
  return out;
}
const limitsBytes = l => [...leb(l.flags), ...leb(l.min), ...(l.flags & 1 ? leb(l.max) : [])];
function readLimits(r) { const flags = r.u32(); const min = r.u32(); return {flags, min, max: flags & 1 ? r.u32() : undefined}; }
function readImports(payload) {
  const r = new Reader(payload); const n = r.u32(); const entries = [];
  for (let i = 0; i < n; i++) {
    const e = {module: r.name(), name: r.name(), kind: r.byte()};
    if (e.kind === 0) e.type = r.u32();
    else if (e.kind === 1) { e.reftype = r.byte(); e.limits = readLimits(r); }
    else if (e.kind === 2) e.limits = readLimits(r);
    else if (e.kind === 3) { e.valtype = r.byte(); e.mutable = r.byte(); }
    else throw new Error(`unsupported import kind ${e.kind}`);
    entries.push(e);
  }
  return entries;
}
function writeImports(entries) {
  const out = [...leb(entries.length)];
  for (const e of entries) {
    out.push(...str(e.module), ...str(e.name), e.kind);
    if (e.kind === 0) out.push(...leb(e.type));
    else if (e.kind === 1) out.push(e.reftype, ...limitsBytes(e.limits));
    else if (e.kind === 2) out.push(...limitsBytes(e.limits));
    else out.push(e.valtype, e.mutable);
  }
  return Uint8Array.from(out);
}
function readExports(payload) {
  const r = new Reader(payload); const n = r.u32(); const entries = [];
  for (let i = 0; i < n; i++) entries.push({name: r.name(), kind: r.byte(), index: r.u32()});
  return entries;
}
function writeExports(entries) {
  const out = [...leb(entries.length)];
  for (const e of entries) out.push(...str(e.name), e.kind, ...leb(e.index));
  return Uint8Array.from(out);
}
function readTypes(payload) {
  const r = new Reader(payload); const n = r.u32(); const types = [];
  for (let i = 0; i < n; i++) { r.byte(); const params = []; for (let k = r.u32(); k > 0; k--) params.push(r.byte()); const results = []; for (let k = r.u32(); k > 0; k--) results.push(r.byte()); types.push({params, results}); }
  return types;
}
const find = (sections, id) => sections.findIndex(s => s.id === id);
const clone = sections => sections.map(s => ({id: s.id, payload: s.payload.slice()}));
function insertBefore(sections, id, section) {
  const at = sections.findIndex(s => s.id > id && s.id !== 0);
  sections.splice(at < 0 ? sections.length : at, 0, section);
}
const custom = (name, payload = []) => ({id: 0, payload: Uint8Array.from([...str(name), ...payload])});
function editImports(sections, edit) {
  const at = find(sections, 2);
  const entries = at < 0 ? [] : readImports(sections[at].payload);
  edit(entries);
  const section = {id: 2, payload: writeImports(entries)};
  if (at < 0) insertBefore(sections, 2, section); else sections[at] = section;
}
function editExports(sections, edit) {
  const at = find(sections, 7);
  const entries = readExports(sections[at].payload);
  edit(entries);
  sections[at] = {id: 7, payload: writeExports(entries)};
}
/** Apply `edit` to the module's single linear memory limits, wherever it is declared (memory section or shared import). */
function editMemory(sections, edit) {
  const memorySection = find(sections, 5);
  if (memorySection >= 0) {
    const r = new Reader(sections[memorySection].payload); const n = r.u32(); const all = [];
    for (let i = 0; i < n; i++) all.push(readLimits(r));
    edit(all[0]);
    sections[memorySection] = {id: 5, payload: Uint8Array.from([...leb(all.length), ...all.flatMap(limitsBytes)])};
    return;
  }
  editImports(sections, entries => edit(entries.find(e => e.kind === 2).limits));
}

function failCodePatch(bytes, sections) {
  const importsAt = find(sections, 2);
  if (importsAt < 0) return undefined;
  let failIndex = -1, functions = 0;
  for (const e of readImports(sections[importsAt].payload)) if (e.kind === 0) { if (e.module === 'env' && e.name === 'khan_fail') failIndex = functions; functions += 1; }
  if (failIndex < 0) return undefined;
  const code = find(sections, 10);
  const payload = sections[code].payload;
  for (let i = 0; i + 3 < payload.length; i++) {
    // wasm-ld leaves call targets as padded 5-byte LEB128 values, so decode the operand instead of comparing one byte.
    const operand = new Reader(payload); operand.at = i + 3;
    if (payload[i] === 0x41 && payload[i + 1] > 0 && payload[i + 1] < 64 && payload[i + 2] === 0x10 && operand.u32() === failIndex) {
      const patched = payload.slice(); patched[i + 1] = 99;
      const mutated = clone(sections); mutated[code] = {id: 10, payload: patched};
      return assemble(mutated);
    }
  }
  return undefined;
}

const appendCustom = (name, payload) => sections => { sections.push(custom(name, payload)); };
/**
 * Defects that need no manifest: `apply(sections)` mutates a parsed module. `hostPaths` are the exact build-host strings the scan
 * is given for that defect. Shared by the corpus below and by `injectDefect`, which the CLI tests use through a clang shim.
 */
export const SIMPLE_DEFECTS = {
  'debug-info-section': {expect: 'F021', apply: appendCustom('.debug_info', [1, 2, 3])},
  'debug-line-section': {expect: 'F021', apply: appendCustom('.debug_line', [0])},
  'source-map-url': {expect: 'F021', apply: appendCustom('sourceMappingURL', str('https://example.invalid/app.wasm.map'))},
  'external-debug-info': {expect: 'F021', apply: appendCustom('external_debug_info', str('app.debug.wasm'))},
  'build-id-section': {expect: 'F021', apply: appendCustom('build_id', [1, 2, 3, 4])},
  'linking-section': {expect: 'F021', apply: appendCustom('linking', [2])},
  'relocation-section': {expect: 'F021', apply: appendCustom('reloc.CODE', [0])},
  'unlisted-custom-section': {expect: 'F025', apply: appendCustom('khan.unlisted', [0])},
  'host-path-in-custom-section': {expect: 'F022', apply: appendCustom('name', [...text.encode('/home/builder/khan/src/main.kh')])},
  'host-path-windows': {expect: 'F022', apply: appendCustom('name', [...text.encode('C:\\Users\\builder\\khan\\main.kh')])},
  'build-directory-in-artifact': {expect: 'F022', apply: appendCustom('name', [...text.encode('/srv/ci-7731/main.kh')]), hostPaths: ['/srv/ci-7731/']},
  'start-section': {expect: 'F026', apply: sections => insertBefore(sections, 8, {id: 8, payload: Uint8Array.from(leb(0))})},
  'memory-maximum-above-ceiling': {expect: 'F023', apply: sections => editMemory(sections, l => { l.max += 1; })},
  'memory-maximum-below-ceiling': {expect: 'F023', apply: sections => editMemory(sections, l => { l.max -= 1; })},
  'memory-maximum-absent': {expect: 'F023', apply: sections => editMemory(sections, l => { l.flags &= ~1; delete l.max; })},
  'memory-minimum-above-maximum': {expect: 'F023', apply: sections => editMemory(sections, l => { l.min = l.max + 1; })},
  'import-outside-env': {expect: 'F024', apply: sections => editImports(sections, entries => entries.push({module: 'wasi_snapshot_preview1', name: 'fd_write', kind: 0, type: 0}))},
  'import-unpinned-env-function': {expect: 'F024', apply: sections => editImports(sections, entries => entries.push({module: 'env', name: 'fetch', kind: 0, type: 0}))},
  'import-table': {expect: 'F024', apply: sections => editImports(sections, entries => entries.push({module: 'env', name: 'table', kind: 1, reftype: 0x70, limits: {flags: 0, min: 1}}))},
  'import-global': {expect: 'F024', apply: sections => editImports(sections, entries => entries.push({module: 'env', name: 'global', kind: 3, valtype: 0x7f, mutable: 0}))},
  'extra-function-export': {expect: 'F020', apply: sections => editExports(sections, entries => entries.push({name: 'khan_deadbeef', kind: 0, index: entries.find(e => e.kind === 0).index}))},
  'extra-global-export': {expect: 'F020', apply: sections => editExports(sections, entries => entries.push({name: '__secret_state', kind: 3, index: 0}))},
  'extra-memory-export': {expect: 'F020', apply: sections => editExports(sections, entries => entries.push({name: 'shadow_memory', kind: 2, index: 0}))},
  'undeclared-table-export': {expect: 'F020', apply: sections => editExports(sections, entries => entries.push({name: '__indirect_function_table', kind: 1, index: 0}))},
};

/** Apply one named simple defect to module bytes (used to defect a real build through a toolchain shim). */
export function injectDefect(bytes, defect) {
  const sections = parse(bytes);
  SIMPLE_DEFECTS[defect].apply(sections);
  return assemble(sections);
}

/** [{id, defect, expect, engines, bytes, release, hostPaths}] for one real artifact. `expect: null` means the scan must accept. */
export function casesFor({entry, manifest, bytes}) {
  const base = parse(bytes);
  const threads = manifest.feature_set === 'threads';
  const cases = [];
  const add = (defect, expect, mutate, extra = {}) => {
    const sections = clone(base);
    const result = mutate(sections);
    const out = result instanceof Uint8Array ? result : assemble(sections);
    cases.push({id: `${entry.id}:${defect}`, profile: entry.profile, featureSet: entry.feature_set, defect, expect, engines: ['js', 'rust'], bytes: out, release: false, hostPaths: [], ...extra});
  };
  // An artifact whose profile already carries a start section (the shared Atomic TLS initializer) has no start-section defect to inject.
  for (const [defect, {expect, apply, hostPaths = []}] of Object.entries(SIMPLE_DEFECTS)) if (defect !== 'start-section' || find(base, 8) < 0) add(defect, expect, apply, {hostPaths});
  add('clean-release', null, () => {}, {release: true});
  add('clean-loader', null, () => {});
  add('build-directory-control', null, appendCustom('name', [...text.encode('/srv/ci-7731/main.kh')]));
  if (threads) add('second-memory-import', 'F023', sections => editImports(sections, entries => entries.push({module: 'env', name: 'heap', kind: 2, limits: {flags: 3, min: 1, max: 256}})));
  else add('imported-memory-in-private-memory-profile', 'F023', sections => editImports(sections, entries => entries.push({module: 'env', name: 'memory', kind: 2, limits: {flags: 1, min: 1, max: 256}})));
  const types = readTypes(base[find(base, 1)].payload);
  const imports = find(base, 2) >= 0 ? readImports(base[find(base, 2)].payload) : [];
  const firstFunction = imports.find(e => e.kind === 0);
  const otherType = firstFunction ? types.findIndex((t, i) => i !== firstFunction.type && (t.params.join() !== types[firstFunction.type].params.join() || t.results.join() !== types[firstFunction.type].results.join())) : -1;
  if (firstFunction && otherType >= 0) add('import-signature-differs-from-pin', 'F024', sections => editImports(sections, entries => { entries.find(e => e.kind === 0).type = otherType; }));

  const declared = new Set(Object.values(manifest.functions).map(f => f.export));
  add('declared-export-removed', 'F020', sections => editExports(sections, entries => { entries.splice(entries.findIndex(e => declared.has(e.name)), 1); }));
  add('declared-export-wrong-kind', 'F020', sections => editExports(sections, entries => { entries.find(e => declared.has(e.name)).kind = 2; }));
  add('declared-export-renamed', 'F020', sections => editExports(sections, entries => { const e = entries.find(x => declared.has(x.name)); e.name = `${e.name}0`; }));
  add('duplicate-export', 'F020', sections => editExports(sections, entries => entries.push({...entries[0]})));
  if (!threads) {
    add('fixed-export-missing-release', 'F020', sections => editExports(sections, entries => { entries.splice(entries.findIndex(e => e.name === 'memory'), 1); }), {release: true});
    // The shared profile's own validator always requires its private memory export, so the loader-mode scan rejects it there too.
    add('fixed-export-missing-loader', manifest.schema_version === 8 ? 'F020' : null, sections => editExports(sections, entries => { entries.splice(entries.findIndex(e => e.name === 'memory'), 1); }));
  }
  const patched = failCodePatch(bytes, base);
  if (patched) cases.push({id: `${entry.id}:khan-fail-code-outside-table`, profile: entry.profile, featureSet: entry.feature_set, defect: 'khan-fail-code-outside-table', expect: 'F027', engines: ['rust'], bytes: patched, release: false, hostPaths: []});
  return cases;
}

export function corpus(artifacts) { return artifacts.flatMap(casesFor); }

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  const khan = args[args.indexOf('--khan') + 1] ?? process.env.KHAN_WASM_TEST_CLI;
  const out = args[args.indexOf('--out') + 1];
  if (!khan || !out) { console.error('usage: release-mutants.mjs --khan <khan binary> --out <directory> [--shared <schema-8 fixture directory>]'); process.exit(2); }
  const abi = fileURLToPath(new URL('.', import.meta.url));
  const shared = args.includes('--shared') ? args[args.indexOf('--shared') + 1] : process.env.KHAN_SHARED_FIXTURES;
  const artifacts = [...buildArtifacts(khan, JSON.parse(readFileSync(join(abi, 'profile-catalog.json'), 'utf8'))), ...(shared ? sharedArtifacts(shared) : [])];
  mkdirSync(out, {recursive: true});
  const index = [];
  for (const artifact of artifacts) {
    writeFileSync(join(out, `${artifact.entry.id}.web.json`), JSON.stringify(artifact.manifest));
    for (const c of casesFor(artifact)) {
      const file = `${c.id.replace(':', '--')}.wasm`;
      writeFileSync(join(out, file), c.bytes);
      index.push({id: c.id, profile: c.profile, feature_set: c.featureSet, defect: c.defect, expect: c.expect, engines: c.engines, release: c.release, host_paths: c.hostPaths, wasm: file, manifest: `${artifact.entry.id}.web.json`});
    }
  }
  writeFileSync(join(out, 'index.json'), `${JSON.stringify({schema_version: 1, kind: 'khan-wasm-release-mutants', cases: index}, null, 1)}\n`);
}
