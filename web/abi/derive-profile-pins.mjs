#!/usr/bin/env node
// Derive web/abi/wasm-profile-pins.json (and the generated block in web/wasm-binary.mjs) from real `khan build` artifacts
// of every catalog entry (profile-catalog.json). `--check` fails when either file differs from a fresh derivation, so a
// compiler change that alters an emitted export, import, memory or section list shows up as a reviewed pin change.
//   node web/abi/derive-profile-pins.mjs --khan <khan binary> [--write|--check]
import {createHash} from 'node:crypto';
import {mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {IMPORT_TYPES, describeModule, importSignaturesFor} from '../wasm-binary.mjs';
import {buildArtifacts} from './artifacts.mjs';
import {SHARED_LIFECYCLE} from '../wasm-shared-contract.mjs';
import * as HOST from '../host-authorities.mjs';

const abi = fileURLToPath(new URL('.', import.meta.url));
const pinsPath = join(abi, 'wasm-profile-pins.json');
const binaryPath = join(abi, '../wasm-binary.mjs');
const errorTablePath = join(abi, '../bindings/error-table.json');
const bootstrapPinsPath = join(abi, '../../bootstrap/pins.json');
const TYPE = {0x7f: 'i32', 0x7e: 'i64', 0x7d: 'f32', 0x7c: 'f64'};
const BEGIN = '// BEGIN GENERATED PROFILE PINS\n';
const END = '// END GENERATED PROFILE PINS\n';

export const RELEASE_RULES = Object.freeze({
  debug_section_names: ['build_id', 'dylink.0', 'external_debug_info', 'linking', 'sourceMappingURL'],
  debug_section_prefixes: ['.debug_', 'reloc.'],
  host_path_prefixes: ['/home/', '/Users/', '/tmp/', '/var/', '/root/', '/workspace', '/mnt/', '/opt/', '/usr/', '/rustc/', '/nix/', 'C:\\', 'C:/', '\\\\?\\', 'file://'],
  custom_sections: {all: ['khan.abi', 'name'], simd128: ['target_features'], threads: ['target_features']},
});
const LIFECYCLE = Object.freeze({
  states: ['ready', 'executing', 'poisoned', 'disposed'],
  initial: 'ready',
  entry: 'non-reentrant',
  poison_on: ['wasm-trap', 'khan-defined-failure', 'output-failure'],
  dispose: 'idempotent; rejected while executing',
  error_table: 'web/bindings/error-table.json',
});

function sha256(bytes) { return createHash('sha256').update(bytes).digest('hex'); }
function importTable(schemaVersion) {
  const table = {};
  for (const [name, inputs] of Object.entries(IMPORT_TYPES)) table[name] = {params: inputs.map(t => TYPE[t]), results: []};
  if (schemaVersion > 1 || schemaVersion === 'resource') {
    for (const [name, sig] of Object.entries(importSignaturesFor({schema_version: schemaVersion === 'resource' ? 1 : schemaVersion}))) table[name] = {params: sig.inputs.map(t => TYPE[t]), results: sig.outputs.map(t => TYPE[t])};
  }
  return Object.fromEntries(Object.entries(table).sort(([a], [b]) => (a < b ? -1 : 1)));
}

/** The LLVM pin the artifacts are compiled with, taken from the committed bootstrap pin file (lock: that file; drift check: the pin-drift test). */
function toolchain() {
  const pin = JSON.parse(readFileSync(bootstrapPinsPath, 'utf8'));
  return {
    llvm_tag: pin.upstream.tag,
    llvm_commit: pin.upstream.commit,
    llvm_source_archive_sha256: pin.upstream.source_archive_sha256,
    pin_file: 'khan/bootstrap/pins.json',
    lock: 'pin file committed in this repository; its digests are the lock',
    exception_lowering: 'none: no exception-handling proposal construct is admitted (feature scan F001) and failures cross the ABI through env.khan_fail',
    memory_ceiling: 'per profile below; every artifact declares maximum == manifest.max_memory_bytes / 65536',
  };
}

const byName = (a, b) => (a.name < b.name ? -1 : 1);
const sortedKeys = object => Object.keys(object).sort();
const SHARED_ENTRY = {params: ['i32', 'i32', 'i32'], results: ['i32']};
const SHARED_LIMITS = {max_steps: 10000000, max_call_depth: 16, max_resource_bytes: 16777216, max_resource_handles: 4096, max_output_bytes: 1048576};

/** Profiles of the schema-8 shared ownership Wasm (src/wasm_shared.rs), from artifacts built by tools/test_shared_wasm_runtime.py. */
export function sharedProfiles(directory) {
  const profiles = {};
  for (const name of ['local', 'local-pure', 'atomic', 'atomic-pure']) {
    const manifest = JSON.parse(readFileSync(join(directory, `${name}.web.json`), 'utf8'));
    const bytes = new Uint8Array(readFileSync(join(directory, manifest.module.path)));
    const module = describeModule(bytes);
    const declared = new Set(Object.values(manifest.functions).map(f => f.export));
    const fixed = module.exports.filter(e => !declared.has(e.name)).map(({name: n, kind}) => ({name: n, kind})).sort(byName);
    const atomic = manifest.memory.shared;
    const profile = profiles[manifest.abi_version] ??= {
      kind: 'shared',
      manifest: {schema_version: manifest.schema_version, abi_version: manifest.abi_version, package_kind: manifest.kind, language_profile: manifest.language_profile, resource_mode: manifest.resource_mode},
      memory_ceiling_bytes: manifest.memory.maximum_pages * 65536,
      memory_contract: {initial_pages: manifest.memory.initial_pages, maximum_pages: manifest.memory.maximum_pages, shared: manifest.memory.shared, stack_bytes: manifest.memory.stack_bytes},
      runtime_limit_maxima: SHARED_LIMITS,
      start_section: module.hasStart ? 'tls-initializer' : 'forbidden',
      custom_sections: [],
      imports: {khan_wasm_output_v1: {params: ['i32', 'i32'], results: ['i32']}},
      entry_signature: SHARED_ENTRY,
      lifecycle_exports: Object.fromEntries(Object.entries(SHARED_LIFECYCLE).map(([n, [params, results]]) => [n, {params: params.map(t => TYPE[t]), results: results.map(t => TYPE[t])}])),
      feature_sets: {},
    };
    for (const section of module.customSections) if (!profile.custom_sections.includes(section.name)) profile.custom_sections.push(section.name);
    profile.custom_sections.sort();
    const memory = module.memories[0] ?? module.imports.find(i => i.kind === 'memory')?.limits;
    if (memory.minimum !== manifest.memory.initial_pages || memory.maximum !== manifest.memory.maximum_pages || memory.shared !== atomic) throw new Error(`${name}: module memory differs from its manifest`);
    if ((module.hasStart ? 'tls-initializer' : 'forbidden') !== profile.start_section) throw new Error(`${name}: start section differs between artifacts of one profile`);
    for (const item of module.imports) {
      if (item.kind === 'memory') continue;
      const sig = module.types[item.type];
      const pinned = profile.imports[item.name];
      if (item.module !== 'env' || !pinned || pinned.params.join() !== sig.params.join() || pinned.results.join() !== sig.results.join()) throw new Error(`${name}: observed import ${item.module}.${item.name} is outside the shared contract`);
    }
    const previous = profile.feature_sets[manifest.feature_set];
    if (previous && JSON.stringify(previous.exports) !== JSON.stringify(fixed)) throw new Error(`${name}: fixed exports differ between artifacts of one profile`);
    profile.feature_sets[manifest.feature_set] = {
      memory: atomic ? 'imported-shared' : 'declared',
      minimum_pages: memory.minimum,
      maximum_pages: memory.maximum,
      exports: fixed,
      required_exports: fixed.filter(e => e.kind === 'memory'),
    };
  }
  return profiles;
}

/** The `khan.web.json` contract of web-dists (src/web_dist.rs) and the fixed host-authority registry (web/host-authorities.mjs). */
function webDistPins(khan) {
  const dir = mkdtempSync(join(tmpdir(), 'khan-dist-pins-'));
  try {
    writeFileSync(join(dir, 'add.kh'), 'fn add(a i64, b i64) -> i64 { a b + } fn main() { 40 2 add println }');
    const kernel = join(abi, '../../examples/gpu-ports/vector-add-u32.kh');
    const manifests = [];
    for (const [label, extra] of [['cpu', []], ['gpu', ['--gpu-kernel', `${kernel}:add`]]]) {
      const built = spawnSync(khan, ['build', join(dir, 'add.kh'), '--target', 'wasm32-web', '--wasm-feature-sets', ...extra, '-o', join(dir, label)], {encoding: 'utf8'});
      if (built.status !== 0) throw new Error(`web-dist ${label} build failed: ${built.stderr}`);
      manifests.push(JSON.parse(readFileSync(join(dir, label, 'khan.web.json'), 'utf8')));
    }
    const [cpu, gpu] = manifests;
    const same = (pick, what) => { const a = JSON.stringify(pick(cpu)), b = JSON.stringify(pick(gpu)); if (a !== b) throw new Error(`${what} differs between the cpu-only and gpu web-dists`); return pick(cpu); };
    const shader = gpu.gpu.shaders[0];
    const roles = {};
    for (const file of [...cpu.files, ...gpu.files]) roles[`${file.role}`] = file.media_type;
    return {
      manifest: {
        schema_version: cpu.schema_version, kind: cpu.kind, profile: cpu.profile, world: cpu.package.world,
        top_level_keys: same(m => sortedKeys(m), 'top-level keys'),
        build_keys: sortedKeys(cpu.build), package_keys: sortedKeys(cpu.package), features_keys: sortedKeys(cpu.features),
        fallbacks_keys: sortedKeys(cpu.fallbacks), scheduler_keys: sortedKeys(cpu.scheduler), resources_keys: sortedKeys(cpu.resources),
        file_roles: Object.fromEntries(Object.entries(roles).sort(([a], [b]) => (a < b ? -1 : 1))),
      },
      authorities: {
        keys: sortedKeys(cpu.authorities), targets: [cpu.authorities.target, gpu.authorities.target].sort(),
        granted_vocabulary: ['output.print', 'resource.host-buffers'],
        observed_granted: cpu.authorities.granted, approved_imports: 'empty: only a host package (khan-web-host-v1) approves imports',
      },
      gpu: {keys: sortedKeys(gpu.gpu), shader_keys: sortedKeys(shader), asset_roles: {wgsl: 'text/wgsl', reflection: 'application/json'}, max_asset_bytes: 1048576, requires_target: 'webgpu', cpu_only_value: cpu.gpu},
      custom_sections: {allowlist: same(m => m.custom_sections.allowlist, 'custom-section allowlist')},
      host_registry: {
        profile: HOST.HOST_PROFILE, module: HOST.HOST_MODULE, authorities: [...HOST.AUTHORITIES], forbidden: [...HOST.FORBIDDEN_IMPORTS],
        imports: Object.fromEntries(Object.entries(HOST.IMPORT_REGISTRY).map(([n, e]) => [n, {authority: e.authority, params: e.params.map(t => TYPE[t]), results: e.results.map(t => TYPE[t])}])),
      },
    };
  } finally { rmSync(dir, {recursive: true, force: true}); }
}

/** `shared`: directory of schema-8 artifacts (local, local-pure, atomic, atomic-pure); without it the committed shared records are kept. */
export function build(khan, catalog, {shared, previous} = {}) {
  const profiles = {};
  for (const {entry, manifest, bytes} of buildArtifacts(khan, catalog)) {
    const module = describeModule(bytes);
    const declared = new Set(Object.values(manifest.functions).map(f => f.export));
    const fixed = module.exports.filter(e => !declared.has(e.name)).map(({name, kind}) => ({name, kind})).sort(byName);
    const resource = manifest.abi_version === 'resource-wasm-0';
    const imports = importTable(resource ? 'resource' : manifest.schema_version);
    for (const item of module.imports) {
      if (item.kind === 'memory') continue;
      const sig = module.types[item.type];
      const pinned = imports[item.name];
      if (item.module !== 'env' || !pinned || pinned.params.join() !== sig.params.join() || pinned.results.join() !== sig.results.join()) throw new Error(`${entry.id}: observed import ${item.module}.${item.name} is outside the runtime table`);
    }
    const profile = profiles[manifest.abi_version] ??= {
      kind: 'package',
      manifest: {schema_version: manifest.schema_version, abi_version: manifest.abi_version},
      memory_ceiling_bytes: manifest.max_memory_bytes,
      imports,
      feature_sets: {},
    };
    if (profile.memory_ceiling_bytes !== manifest.max_memory_bytes) throw new Error(`${entry.id}: memory ceiling differs between feature sets`);
    const memory = module.memories[0] ?? module.imports.find(i => i.kind === 'memory')?.limits;
    profile.feature_sets[manifest.feature_set] = {
      memory: module.memories.length ? 'declared' : 'imported-shared',
      observed_manifest: {language_profile: manifest.language_profile ?? null, resource_mode: manifest.resource_mode ?? null},
      minimum_pages: memory.minimum,
      maximum_pages: memory.maximum,
      exports: fixed,
      required_exports: fixed.filter(e => e.kind === 'memory'),
    };
  }
  const sharedRecords = shared ? sharedProfiles(shared) : Object.fromEntries(Object.entries(previous?.profiles ?? {}).filter(([, profile]) => profile.kind === 'shared'));
  Object.assign(profiles, sharedRecords);
  return {
    schema_version: 1,
    kind: 'khan-wasm-profile-pins',
    note: 'Derived by web/abi/derive-profile-pins.mjs from artifacts of the production `khan build --target wasm32-web` (profile-catalog.json), from the schema-8 shared artifacts of tools/test_shared_wasm_runtime.py and from real web-dists. Per profile: the exact host-import set with signatures, the memory ceiling and, per feature set, the fixed exports besides the manifest functions. Scalar and resource artifacts still export wasm-ld linker symbols (__data_end, __dso_handle, ...); they are pinned as emitted, not endorsed.',
    page_bytes: 65536,
    toolchain: toolchain(),
    error_table_sha256: sha256(readFileSync(errorTablePath)),
    lifecycle: LIFECYCLE,
    release_scan: RELEASE_RULES,
    profiles: Object.fromEntries(Object.entries(profiles).sort(([a], [b]) => (a < b ? -1 : 1))),
    web_dist: webDistPins(khan),
  };
}

export function embed(source, pins) {
  const start = source.indexOf(BEGIN), end = source.indexOf(END);
  if (start < 0 || end < start) throw new Error('wasm-binary.mjs lacks the generated pin block markers');
  return `${source.slice(0, start + BEGIN.length)}export const PROFILE_PINS=${JSON.stringify(pins)};\n${source.slice(end)}`;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  const khan = args[args.indexOf('--khan') + 1] ?? process.env.KHAN_WASM_TEST_CLI;
  if (!khan) { console.error('usage: derive-profile-pins.mjs --khan <khan binary> --write|--check'); process.exit(2); }
  const shared = args.includes('--shared') ? args[args.indexOf('--shared') + 1] : process.env.KHAN_SHARED_FIXTURES;
  const pins = build(khan, JSON.parse(readFileSync(join(abi, 'profile-catalog.json'), 'utf8')), {shared, previous: JSON.parse(readFileSync(pinsPath, 'utf8'))});
  const json = `${JSON.stringify(pins, null, 1)}\n`;
  const embedded = embed(readFileSync(binaryPath, 'utf8'), pins);
  if (args.includes('--write')) {
    writeFileSync(pinsPath, json);
    writeFileSync(binaryPath, embedded);
  } else {
    const problems = [];
    if (readFileSync(pinsPath, 'utf8') !== json) problems.push('wasm-profile-pins.json');
    if (readFileSync(binaryPath, 'utf8') !== embedded) problems.push('the generated block in wasm-binary.mjs');
    if (problems.length) { console.error(`pins differ from the compiler's artifacts: ${problems.join(', ')}`); process.exit(1); }
  }
}
