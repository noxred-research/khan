import {FEATURE_SETS, PREFERENCE, REFUSED_FEATURE_SETS, assertFeatureSet, inspectModule} from './wasm-features.mjs';
import {loadKernelPackage} from './kernel-package.mjs';

/**
 * The web package manifest `khan.web.json` (ADR-K028, PLAN-P011-T01, PLAN-P014-T04): one versioned, strictly
 * validated description of a web-dist directory. Structure lives in `khan/schemas/v1/khan-web-manifest.schema.json`;
 * the cross-field, digest and module-content rules live here. Unknown fields are refused everywhere.
 *
 * `package.modules[].abi` embeds the per-module ABI record (the schema 1..7 `khan-web-package` sidecar objects the
 * existing loaders validate). They are one record format, embedded once, not a second manifest.
 */

export const WEB_MANIFEST_NAME = 'khan.web.json';
export const WEB_MANIFEST_KIND = 'khan-web-manifest';
export const WORLD_ENV_ABI = 'khan-env-abi-v1';
export const WORLD_HOST = 'khan-web-host-v1';
export const CUSTOM_SECTION_ALLOWLIST = Object.freeze(['khan.abi', 'name', 'target_features']);
export const ENVIRONMENT_PROFILE_DEFAULT = 'wasm32-web-default';
const MAX_FILE_BYTES = 64 * 1024 * 1024;
const MAX_FILES = 512;

/** Every role fixes the directory, the hashed-name pattern and the media type. */
export const ROLES = Object.freeze({
  wasm: {pattern: /^wasm\/[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*\.[a-f0-9]{12}\.wasm$/, media: 'application/wasm', hashed: true},
  loader: {pattern: /^js\/loader\.[a-f0-9]{12}\.mjs$/, media: 'text/javascript', hashed: true},
  module: {pattern: /^js\/[A-Za-z0-9_-]+\.[a-f0-9]{12}\.mjs$/, media: 'text/javascript', hashed: true},
  data: {pattern: /^js\/[A-Za-z0-9_-]+\.[a-f0-9]{12}\.json$/, media: 'application/json', hashed: true},
  worker: {pattern: /^workers\/[A-Za-z0-9_-]+\.[a-f0-9]{12}\.mjs$/, media: 'text/javascript', hashed: true},
  wgsl: {pattern: /^wgsl\/[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*\.[a-f0-9]{12}\.wgsl$/, media: 'text/wgsl', hashed: true},
  reflection: {pattern: /^reflection\/[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*\.[a-f0-9]{12}\.json$/, media: 'application/json', hashed: true},
  types: {pattern: /^types\/[A-Za-z0-9_.-]+\.d\.ts$/, media: 'text/plain', hashed: false},
});

/** Authorities of the env-ABI world are derived from the module's real imports. */
const ENV_AUTHORITIES = Object.freeze(['output.print', 'resource.host-buffers']);
const HOST_AUTHORITIES = Object.freeze(['console.write', 'dom.text', 'storage.session', 'fetch.get', 'clock.coarse', 'random.fill',
  'webgpu.compute', 'webgpu.adapter-kind', 'webgpu.coarse-adapter-info']);
export const ALL_AUTHORITIES = Object.freeze([...ENV_AUTHORITIES, ...HOST_AUTHORITIES]);
/** Scheduler modes and what each requires of the platform (ADR-K025). `main-realm` is the single-thread mode. */
export const SCHEDULER_MODES = Object.freeze({'main-realm': [], 'dedicated-worker': ['worker'], 'shared-memory-workers': ['worker', 'shared-memory']});
/**
 * Runtime-task kinds (ADR-K025 "structured task APIs"). Only an `equivalent` kind may appear in a fallback's `equivalent_for`:
 * `shared-map` promises live shared-memory results to the caller, which no other mode can provide, so it has no fallback.
 */
export const TASK_KINDS = Object.freeze({'parallel-map': {equivalent: true}, 'ordered-reduce': {equivalent: true}, 'shared-map': {equivalent: false}});
/** Why a mode could not start; each mode lists the reasons it may fall back on. worker-csp-denied is a subset of worker-create-failed. */
export const FALLBACK_REASONS = Object.freeze({
  'main-realm': [],
  'dedicated-worker': ['worker-create-failed', 'worker-csp-denied'],
  'shared-memory-workers': ['not-cross-origin-isolated', 'shared-memory-unavailable', 'worker-create-failed', 'worker-csp-denied'],
});

export class WebManifestError extends Error {
  constructor(code, message) {
    super(`${code}: ${message}`);
    this.name = 'WebManifestError';
    this.code = code;
  }
}
const refuse = (code, message) => { throw new WebManifestError(code, message); };
const ensure = (condition, code, message) => { if (!condition) refuse(code, message); };

function object(value, keys, what, optional = []) {
  ensure(value && typeof value === 'object' && !Array.isArray(value) && [Object.prototype, null].includes(Object.getPrototypeOf(value)), 'M001', `${what} must be an object`);
  for (const key of Object.keys(value)) ensure(keys.includes(key) || optional.includes(key), 'M002', `${what}: unknown field ${JSON.stringify(key)}`);
  for (const key of keys) ensure(Object.hasOwn(value, key), 'M001', `${what}: missing field ${key}`);
  return value;
}
const array = (value, maximum, what) => { ensure(Array.isArray(value) && value.length <= maximum, 'M001', `${what} must be a list of at most ${maximum}`); return value; };
const text = (value, pattern, what) => { ensure(typeof value === 'string' && pattern.test(value), 'M001', `${what} is malformed`); return value; };
const integer = (value, minimum, maximum, what) => { ensure(Number.isSafeInteger(value) && value >= minimum && value <= maximum, 'M001', `${what} must be an integer in [${minimum}, ${maximum}]`); return value; };
const NAME = /^[A-Za-z][A-Za-z0-9_-]{0,63}$/;
const HEX64 = /^[a-f0-9]{64}$/;
const sameList = (a, b) => Array.isArray(a) && Array.isArray(b) && a.length === b.length && a.every((value, i) => value === b[i]);

export async function sha256Hex(bytes) {
  return Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)), byte => byte.toString(16).padStart(2, '0')).join('');
}

/** build_id is the digest of the sorted `path NUL sha256 LF` lines of every listed file. */
export async function computeBuildId(files) {
  const lines = [...files].sort((a, b) => (a.path < b.path ? -1 : 1)).map(file => `${file.path}\0${file.sha256}\n`).join('');
  return sha256Hex(new TextEncoder().encode(lines));
}

function validateFiles(files) {
  array(files, MAX_FILES, 'files');
  const byPath = new Map();
  for (const file of files) {
    const keys = ['path', 'sha256', 'size', 'media_type', 'role'];
    const optional = file?.role === 'loader' || file?.role === 'worker' ? ['abi_versions'] : file?.role === 'wgsl' || file?.role === 'reflection' ? ['entry'] : [];
    object(file, keys, 'file', optional);
    if (file.role === 'loader' || file.role === 'worker') ensure(Object.hasOwn(file, 'abi_versions'), 'M001', `file ${file.path}: ${file.role} files declare abi_versions`);
    if (file.role === 'wgsl' || file.role === 'reflection') ensure(Object.hasOwn(file, 'entry'), 'M001', `file ${file.path}: ${file.role} files name their shader entry`);
    ensure(Object.hasOwn(ROLES, file.role), 'M003', `file ${file.path}: unknown role ${JSON.stringify(file.role)}`);
    const role = ROLES[file.role];
    ensure(typeof file.path === 'string' && file.path.length <= 256 && role.pattern.test(file.path) && !file.path.includes('..'), 'M004',
      `file ${JSON.stringify(file.path)} does not follow the ${file.role} naming rule (content-hashed names are required for every runtime asset)`);
    text(file.sha256, HEX64, `file ${file.path} sha256`);
    integer(file.size, 0, MAX_FILE_BYTES, `file ${file.path} size`);
    ensure(file.media_type === role.media, 'M005', `file ${file.path}: media type must be ${role.media}`);
    if (role.hashed) {
      const embedded = file.path.match(/\.([a-f0-9]{12})\.[a-z]+$/)[1];
      ensure(file.sha256.startsWith(embedded), 'M006', `file ${file.path}: the name embeds ${embedded} but the content digest is ${file.sha256.slice(0, 12)}`);
    }
    if (file.abi_versions !== undefined) { array(file.abi_versions, 16, `file ${file.path} abi_versions`).forEach(version => text(version, /^[A-Za-z0-9._-]{1,64}$/, 'abi version')); }
    if (file.entry !== undefined) text(file.entry, NAME, `file ${file.path} entry`);
    ensure(!byPath.has(file.path), 'M007', `duplicate file ${file.path}`);
    ensure(file.path !== WEB_MANIFEST_NAME, 'M007', 'the manifest does not list itself');
    byPath.set(file.path, file);
  }
  const loaders = files.filter(file => file.role === 'loader');
  ensure(loaders.length === 1, 'M008', `exactly one loader is required (found ${loaders.length})`);
  return byPath;
}

function validateAuthorities(authorities, world) {
  object(authorities, ['target', 'granted', 'approved_imports'], 'authorities', ['fetch', 'dom', 'storage', 'clock', 'random']);
  ensure(authorities.target === 'cpu-only' || authorities.target === 'webgpu', 'M001', 'authorities.target must be cpu-only or webgpu');
  const granted = new Set();
  for (const name of array(authorities.granted, ALL_AUTHORITIES.length, 'authorities.granted')) {
    ensure(ALL_AUTHORITIES.includes(name), 'M009', `unknown authority ${JSON.stringify(name)}`);
    ensure(!granted.has(name), 'M009', `duplicate authority ${name}`);
    ensure(world === WORLD_HOST ? HOST_AUTHORITIES.includes(name) : ENV_AUTHORITIES.includes(name), 'M009', `authority ${name} does not belong to the ${world} world`);
    granted.add(name);
  }
  // Adapter kind, coarse adapter info and compute are three separate grants; cpu-only artifacts hold none.
  if (authorities.target === 'cpu-only') {
    const gpu = [...granted].filter(name => name.startsWith('webgpu.'));
    ensure(gpu.length === 0, 'M010', `a cpu-only manifest cannot hold ${gpu.join(', ')}`);
  }
  array(authorities.approved_imports, 64, 'authorities.approved_imports').forEach(name => text(name, /^[a-z][a-z0-9_]{0,63}$/, 'approved import'));
  ensure(world === WORLD_HOST || authorities.approved_imports.length === 0, 'M009', 'the env-ABI world approves no host_registry imports');
  return granted;
}

/** Strict configuration of the host-world authority sections (ADR-K021). Unknown fields are refused. */
function validateHostSections(authorities) {
  if (authorities.fetch !== undefined) {
    const config = object(authorities.fetch, ['origins', 'max_bytes', 'max_requests', 'timeout_ms'], 'authorities.fetch');
    ensure(Array.isArray(config.origins) && config.origins.length >= 1 && config.origins.length <= 16, 'M009', 'fetch.origins must list 1..16 origins');
    for (const origin of config.origins) {
      let parsed;
      try { parsed = new URL(origin); } catch { parsed = undefined; }
      ensure(parsed && ['http:', 'https:'].includes(parsed.protocol) && parsed.origin === origin && !parsed.username, 'M009', `fetch origin ${JSON.stringify(origin)} must be an exact http(s) origin`);
    }
    integer(config.max_bytes, 1, 8_388_608, 'fetch.max_bytes');
    integer(config.max_requests, 1, 1024, 'fetch.max_requests');
    integer(config.timeout_ms, 1, 120000, 'fetch.timeout_ms');
  }
  if (authorities.dom !== undefined) {
    const dom = object(authorities.dom, ['slots'], 'authorities.dom');
    ensure(Array.isArray(dom.slots) && dom.slots.length >= 1 && dom.slots.length <= 16 && dom.slots.every(id => typeof id === 'string' && /^[A-Za-z][A-Za-z0-9_-]{0,63}$/.test(id)), 'M009', 'dom.slots must list element ids (not selectors)');
  }
  if (authorities.storage !== undefined) {
    const storage = object(authorities.storage, ['max_bytes', 'max_keys'], 'authorities.storage');
    integer(storage.max_bytes, 1, 1_048_576, 'storage.max_bytes');
    integer(storage.max_keys, 1, 1024, 'storage.max_keys');
  }
  if (authorities.clock !== undefined) {
    const clock = object(authorities.clock, ['resolution_ms'], 'authorities.clock');
    integer(clock.resolution_ms, 100, 60000, 'clock.resolution_ms (the timer is never finer than 100 ms)');
  }
  if (authorities.random !== undefined) integer(object(authorities.random, ['max_bytes'], 'authorities.random').max_bytes, 1, 65536, 'random.max_bytes');
}

/**
 * The `scheduler` section (ADR-K025). Modes: `main-realm` (single thread), `dedicated-worker` (message passing) and
 * `shared-memory-workers`. A fallback `{from, to, reasons, equivalent_for}` says: when `from` cannot start for one of
 * `reasons`, run the listed task kinds in `to` instead. It is accepted only if `to` needs strictly less of the platform
 * than `from`, every reason is one `from` can report, no reason is claimed twice for one `from`, and every kind is one whose
 * semantics are identical in both modes. A kind that needs shared memory (`shared-map`) can never be listed.
 */
export function validateScheduler(input, {hasWorkers, hasThreads}) {
  const scheduler = object(input, ['modes', 'default', 'fallbacks', 'isolation', 'shared_memory_scheduler'], 'scheduler');
  const modes = new Map();
  for (const mode of array(scheduler.modes, 4, 'scheduler.modes')) {
    object(mode, ['name', 'requires'], 'scheduler.modes[]');
    ensure(Object.hasOwn(SCHEDULER_MODES, mode.name) && !modes.has(mode.name) && sameList(mode.requires, SCHEDULER_MODES[mode.name]), 'M019', `scheduler mode ${mode.name} is unknown, duplicated or has other requirements`);
    modes.set(mode.name, mode);
  }
  ensure(modes.has('main-realm') && modes.has(scheduler.default), 'M019', 'the scheduler needs main-realm and a default that is one of its modes');
  ensure(modes.has('dedicated-worker') === hasWorkers, 'M019', 'the dedicated-worker mode requires a listed worker file, and vice versa');
  const shared = modes.has('shared-memory-workers');
  ensure(!shared || hasWorkers, 'M019', 'the shared-memory-workers mode requires a listed worker file');
  ensure(scheduler.shared_memory_scheduler === shared, 'M019', 'shared_memory_scheduler must be true exactly when the shared-memory-workers mode is declared');
  const claimed = new Set();
  for (const fallback of array(scheduler.fallbacks, 8, 'scheduler.fallbacks')) {
    object(fallback, ['from', 'to', 'reasons', 'equivalent_for'], 'scheduler.fallbacks[]');
    ensure(modes.has(fallback.from) && modes.has(fallback.to) && fallback.from !== 'main-realm', 'M019', `scheduler fallback ${fallback.from} -> ${fallback.to} must connect two declared modes and cannot leave main-realm`);
    const needs = SCHEDULER_MODES[fallback.from];
    const gets = SCHEDULER_MODES[fallback.to];
    ensure(gets.every(requirement => needs.includes(requirement)) && gets.length < needs.length, 'M019', `scheduler fallback ${fallback.from} -> ${fallback.to} must lower the platform requirements`);
    const reasons = array(fallback.reasons, 4, 'scheduler.fallbacks[].reasons');
    ensure(reasons.length >= 1 && new Set(reasons).size === reasons.length && reasons.every(reason => FALLBACK_REASONS[fallback.from].includes(reason)), 'M019', `scheduler fallback ${fallback.from} -> ${fallback.to} lists an unknown, duplicated or impossible reason`);
    for (const reason of reasons) {
      ensure(!claimed.has(`${fallback.from}\0${reason}`), 'M019', `scheduler fallback reason ${reason} of ${fallback.from} is claimed twice`);
      claimed.add(`${fallback.from}\0${reason}`);
    }
    const kinds = array(fallback.equivalent_for, 8, 'scheduler.fallbacks[].equivalent_for');
    ensure(kinds.length >= 1 && new Set(kinds).size === kinds.length, 'M019', 'a scheduler fallback is listed only for at least one task kind, each once');
    for (const kind of kinds) ensure(Object.hasOwn(TASK_KINDS, kind) && TASK_KINDS[kind].equivalent, 'M019', `task kind ${JSON.stringify(kind)} cannot be listed as fallback-equivalent (unknown, or it needs shared memory semantics)`);
  }
  if (hasThreads || shared) {
    ensure(scheduler.isolation !== null, 'M019', 'a threads module or the shared-memory-workers mode requires its COOP/COEP isolation headers to be declared');
    object(scheduler.isolation, ['coop', 'coep'], 'scheduler.isolation');
    ensure(scheduler.isolation.coop === 'same-origin' && scheduler.isolation.coep === 'require-corp', 'M019', 'shared memory requires COOP same-origin and COEP require-corp to be declared');
  } else {
    ensure(scheduler.isolation === null, 'M019', 'isolation headers are declared only for packages with a threads module or the shared-memory-workers mode');
  }
  return scheduler;
}

/** Structural and cross-field validation of a parsed manifest. File contents are checked by verifyWebAssets. */
export function validateWebManifest(input, {profile = 'release'} = {}) {
  const manifest = JSON.parse(JSON.stringify(input));
  object(manifest, ['schema_version', 'kind', 'experimental', 'profile', 'build', 'files', 'package', 'features', 'fallbacks', 'scheduler', 'authorities', 'resources', 'custom_sections', 'gpu'], 'manifest');
  ensure(manifest.schema_version === 1 && manifest.kind === WEB_MANIFEST_KIND && manifest.experimental === true, 'M011', 'unknown web manifest contract');
  ensure(manifest.profile === 'release' || manifest.profile === 'debug', 'M001', 'profile must be release or debug');
  ensure(manifest.profile === profile, 'M012', `a ${manifest.profile} artifact is refused where ${profile} is required (profiles are mutually exclusive)`);

  const build = object(manifest.build, ['build_id', 'compiler', 'toolchain'], 'build');
  text(build.build_id, HEX64, 'build.build_id');
  object(build.compiler, ['name', 'version', 'target'], 'build.compiler');
  ensure(build.compiler.name === 'khan' && build.compiler.target === 'wasm32-web', 'M001', 'build.compiler must be the khan wasm32-web producer');
  text(build.compiler.version, /^[0-9A-Za-z][0-9A-Za-z.+-]{0,63}$/, 'build.compiler.version');
  object(build.toolchain, ['clang'], 'build.toolchain');
  ensure(typeof build.toolchain.clang === 'string' && build.toolchain.clang.length <= 256, 'M001', 'build.toolchain.clang must be a string');

  const files = validateFiles(manifest.files);

  const pkg = object(manifest.package, ['name', 'world', 'abi_version', 'abi_schema_version', 'entry_points', 'modules', 'loader', 'workers'], 'package');
  text(pkg.name, NAME, 'package.name');
  ensure(pkg.world === WORLD_ENV_ABI || pkg.world === WORLD_HOST, 'M013', `package.world must be ${WORLD_ENV_ABI} or ${WORLD_HOST}`);
  text(pkg.abi_version, /^[A-Za-z0-9._-]{1,64}$/, 'package.abi_version');
  integer(pkg.abi_schema_version, 1, 64, 'package.abi_schema_version');
  const loader = files.get(pkg.loader);
  ensure(loader?.role === 'loader', 'M014', 'package.loader must name the loader file');
  ensure(loader.abi_versions.includes(pkg.abi_version), 'M015', `the loader supports ABI ${loader.abi_versions.join(', ')}, not ${pkg.abi_version}: incompatible Wasm/loader combination`);
  const workers = new Map();
  for (const worker of array(pkg.workers, 8, 'package.workers')) {
    object(worker, ['name', 'file'], 'package.workers[]');
    text(worker.name, NAME, 'worker name');
    ensure(!workers.has(worker.name), 'M014', `duplicate worker ${worker.name}`);
    const file = files.get(worker.file);
    ensure(file?.role === 'worker', 'M014', `worker ${worker.name} must name a worker file`);
    ensure(file.abi_versions.includes(pkg.abi_version), 'M015', `worker ${worker.name} supports ABI ${file.abi_versions.join(', ')}, not ${pkg.abi_version}: incompatible Wasm/worker combination`);
    workers.set(worker.name, file);
  }

  const entries = new Map();
  for (const entry of array(pkg.entry_points, 4096, 'package.entry_points')) {
    object(entry, ['name', 'export', 'inputs', 'outputs', 'callable'], 'entry point');
    text(entry.name, /^[A-Za-z_][A-Za-z0-9_.]{0,255}$/, 'entry point name');
    text(entry.export, /^khan_[a-f0-9]+$/, 'entry point export');
    array(entry.inputs, 4096, 'entry inputs');
    array(entry.outputs, 65536, 'entry outputs');
    ensure(typeof entry.callable === 'boolean' && !entries.has(entry.name), 'M016', `entry point ${entry.name} is duplicated or malformed`);
    entries.set(entry.name, entry);
  }
  ensure(pkg.world === WORLD_ENV_ABI || entries.size === 0, 'M016', 'host-world modules use the fixed khan_step protocol and declare no entry points');

  const modules = new Map();
  for (const module of array(pkg.modules, PREFERENCE.length, 'package.modules')) {
    object(module, ['feature_set', 'file', 'abi'], 'package.modules[]');
    ensure(!Object.hasOwn(REFUSED_FEATURE_SETS, module.feature_set), 'F004', `feature set ${module.feature_set} is refused: ${REFUSED_FEATURE_SETS[module.feature_set]}`);
    ensure(Object.hasOwn(FEATURE_SETS, module.feature_set) && !modules.has(module.feature_set), 'F004', `unknown or duplicate feature set ${module.feature_set}`);
    const file = files.get(module.file);
    ensure(file?.role === 'wasm', 'M014', `module ${module.feature_set} must name a wasm file`);
    if (pkg.world === WORLD_ENV_ABI) {
      const abi = module.abi;
      ensure(abi && typeof abi === 'object' && abi.kind === 'khan-web-package', 'M017', `module ${module.feature_set} needs its embedded ABI record`);
      ensure(abi.module?.sha256 === file.sha256 && abi.module.path === file.path.slice(file.path.lastIndexOf('/') + 1), 'M017', `module ${module.feature_set}: the ABI record's module name or digest differs from the listed file`);
      ensure(abi.feature_set === module.feature_set && abi.abi_version === pkg.abi_version && abi.schema_version === pkg.abi_schema_version, 'M017', `module ${module.feature_set}: ABI record version or feature set differs from the package`);
      // The ABI record's function table is the entry-point table.
      const functions = Object.entries(abi.functions ?? {});
      ensure(functions.length === entries.size && functions.every(([name, fn]) => {
        const entry = entries.get(name);
        return entry && entry.export === fn.export && entry.callable === fn.callable && sameList(entry.inputs, fn.inputs) && sameList(entry.outputs, fn.outputs);
      }), 'M017', `module ${module.feature_set}: the ABI function table differs from package.entry_points`);
    } else {
      ensure(module.abi === null, 'M017', 'host-world modules carry no ABI record');
    }
    modules.set(module.feature_set, {file, abi: module.abi});
  }
  ensure(modules.has('mvp'), 'F003', 'a scalar mvp baseline module is required');
  const listedModules = new Set([...modules.values()].map(module => module.file.path));
  ensure(listedModules.size === modules.size, 'M014', 'two feature sets name the same module file');

  const features = object(manifest.features, ['baseline', 'entries'], 'features');
  ensure(features.baseline === 'mvp', 'F003', 'features.baseline must be mvp');
  const featureEntries = new Map();
  for (const entry of array(features.entries, PREFERENCE.length, 'features.entries')) {
    object(entry, ['feature_set', 'requires', 'observed_features', 'module'], 'features.entries[]');
    const set = FEATURE_SETS[entry.feature_set];
    ensure(set && modules.has(entry.feature_set) && !featureEntries.has(entry.feature_set), 'F004', `features entry ${entry.feature_set} has no module or is duplicated`);
    ensure(Array.isArray(entry.requires) && sameList(entry.requires, set.requires), 'F003', `${entry.feature_set} requirements differ from the feature-set table`);
    ensure(Array.isArray(entry.observed_features) && entry.observed_features.every(feature => set.allowed.includes(feature)), 'F001', `${entry.feature_set} declares features outside its set`);
    ensure(entry.module === modules.get(entry.feature_set).file.path, 'M017', `features entry ${entry.feature_set} names a different module than package.modules`);
    featureEntries.set(entry.feature_set, entry);
  }
  ensure(featureEntries.size === modules.size, 'M017', 'every module needs exactly one features entry');

  const fallbacks = object(manifest.fallbacks, ['terminal', 'preference', 'entries', 'implementations'], 'fallbacks');
  const preference = PREFERENCE.filter(name => modules.has(name));
  ensure(fallbacks.terminal === 'mvp' && Array.isArray(fallbacks.preference) && sameList(fallbacks.preference, preference), 'M018', `fallbacks.preference must be ${preference.join(' > ')} ending in the scalar baseline`);
  const expectedFallbacks = preference.slice(0, -1).map((from, i) => [from, preference[i + 1]]);
  ensure(Array.isArray(fallbacks.entries) && fallbacks.entries.length === expectedFallbacks.length, 'M018', 'fallbacks.entries must link each feature set to the next in preference order');
  fallbacks.entries.forEach((entry, i) => {
    object(entry, ['from', 'to', 'reason_code', 'semantic_equivalence'], 'fallbacks.entries[]');
    ensure(entry.from === expectedFallbacks[i][0] && entry.to === expectedFallbacks[i][1], 'M018', 'fallback chain order differs from the preference order');
    ensure(entry.reason_code === 'F-REQUIRES-MISSING' && entry.semantic_equivalence === 'identical-results', 'M018', 'a fallback is listed only when it is marked equivalent');
  });
  for (const implementation of array(fallbacks.implementations, 64, 'fallbacks.implementations')) {
    object(implementation, ['for', 'kind', 'entry', 'semantic_equivalence'], 'fallbacks.implementations[]');
    ensure(implementation.kind === 'wasm-entry' && entries.has(implementation.entry) && implementation.semantic_equivalence === 'identical-results', 'M018', 'a fallback implementation must name an existing entry point and be marked equivalent');
  }

  validateScheduler(manifest.scheduler, {hasWorkers: workers.size > 0, hasThreads: modules.has('threads')});

  const granted = validateAuthorities(manifest.authorities, pkg.world);
  if (pkg.world === WORLD_HOST) {
    for (const [section, authority] of [['fetch', 'fetch.get'], ['dom', 'dom.text'], ['storage', 'storage.session'], ['clock', 'clock.coarse'], ['random', 'random.fill']]) {
      ensure((manifest.authorities[section] !== undefined) === granted.has(authority), 'M009', `authority ${authority} and its ${section} configuration must appear together`);
    }
    validateHostSections(manifest.authorities);
  } else {
    ensure(['fetch', 'dom', 'storage', 'clock', 'random'].every(section => manifest.authorities[section] === undefined), 'M009', 'env-ABI packages carry no host authority configuration');
  }

  const resources = object(manifest.resources, ['memory', 'resource_ceilings', 'host_limits'], 'resources');
  object(resources.memory, ['profiles', 'default_profile'], 'resources.memory');
  const profileIds = new Set();
  for (const item of array(resources.memory.profiles, 8, 'resources.memory.profiles')) {
    object(item, ['id', 'max_memory_bytes'], 'memory profile');
    text(item.id, NAME, 'memory profile id');
    integer(item.max_memory_bytes, 65536, 4294967296, 'memory profile ceiling');
    ensure(item.max_memory_bytes % 65536 === 0 && !profileIds.has(item.id), 'M020', `memory profile ${item.id} must be a whole number of pages and unique`);
    profileIds.add(item.id);
  }
  ensure(profileIds.has(resources.memory.default_profile), 'M020', 'resources.memory.default_profile must name a profile');
  object(resources.resource_ceilings, ['max_resource_bytes', 'max_resource_handles', 'max_output_bytes'], 'resources.resource_ceilings');
  for (const [key, maximum] of [['max_resource_bytes', 16777216], ['max_resource_handles', 4096], ['max_output_bytes', 1048576]]) {
    const value = resources.resource_ceilings[key];
    ensure(value === null || (Number.isSafeInteger(value) && value >= 0 && value <= maximum), 'M020', `resources.resource_ceilings.${key} must be null or at most ${maximum}`);
  }
  if (pkg.world === WORLD_HOST) {
    object(resources.host_limits, ['max_steps', 'timeout_ms', 'max_pending'], 'resources.host_limits');
    integer(resources.host_limits.max_steps, 1, 10_000_000, 'host_limits.max_steps');
    integer(resources.host_limits.timeout_ms, 1, 600000, 'host_limits.timeout_ms');
    integer(resources.host_limits.max_pending, 1, 64, 'host_limits.max_pending');
  } else {
    ensure(resources.host_limits === null, 'M020', 'env-ABI packages carry no host_limits');
    for (const module of modules.values()) {
      const abi = module.abi;
      const ceilingFor = {max_resource_bytes: abi.max_resource_bytes ?? null, max_resource_handles: abi.max_resource_handles ?? null, max_output_bytes: abi.max_output_bytes ?? null};
      for (const [key, value] of Object.entries(ceilingFor)) ensure(resources.resource_ceilings[key] === value, 'M020', `resources.resource_ceilings.${key} differs from the ABI record`);
      const profile = resources.memory.profiles.find(item => item.id === resources.memory.default_profile);
      ensure(abi.max_memory_bytes === profile.max_memory_bytes, 'M020', `the ABI record memory ceiling ${abi.max_memory_bytes} differs from the default profile ceiling ${profile.max_memory_bytes}`);
    }
  }

  const customSections = object(manifest.custom_sections, ['allowlist'], 'custom_sections');
  array(customSections.allowlist, 16, 'custom_sections.allowlist').forEach(name => ensure(CUSTOM_SECTION_ALLOWLIST.includes(name), 'M021', `custom section ${JSON.stringify(name)} cannot be allowlisted (debug, source-map and name-mapping sections stay out of release artifacts)`));
  ensure(new Set(customSections.allowlist).size === customSections.allowlist.length, 'M021', 'duplicate custom-section allowlist entry');

  if (manifest.gpu !== null) {
    object(manifest.gpu, ['shaders'], 'gpu');
    const seen = new Set();
    for (const shader of array(manifest.gpu.shaders, 256, 'gpu.shaders')) {
      object(shader, ['entry', 'wgsl', 'reflection', 'workgroup_size', 'bindings', 'fallback_entry'], 'gpu.shaders[]');
      text(shader.entry, NAME, 'shader entry');
      ensure(!seen.has(shader.entry), 'M022', `duplicate shader entry ${shader.entry}`);
      seen.add(shader.entry);
      const wgsl = files.get(shader.wgsl);
      const reflection = files.get(shader.reflection);
      ensure(wgsl?.role === 'wgsl' && wgsl.entry === shader.entry, 'M022', `shader ${shader.entry}: wgsl must name a wgsl file for the same entry`);
      ensure(reflection?.role === 'reflection' && reflection.entry === shader.entry, 'M022', `shader ${shader.entry}: reflection must name a reflection file for the same entry (mixed reflection/shader assets are refused)`);
      ensure(Array.isArray(shader.workgroup_size) && shader.workgroup_size.length === 3 && shader.workgroup_size.every(value => Number.isSafeInteger(value) && value >= 1 && value <= 1024), 'M022', 'workgroup_size needs three positive integers');
      integer(shader.bindings, 0, 128, 'shader bindings');
      ensure(shader.fallback_entry === null || entries.has(shader.fallback_entry), 'M022', `shader ${shader.entry}: fallback_entry must name an existing entry point or be null`);
    }
    ensure(manifest.authorities.target === 'webgpu', 'M010', 'a manifest with shaders must declare target webgpu');
  }

  // Every listed file must be used by some section: a listed-but-unreferenced file is as wrong as an unlisted one.
  const referenced = new Set([pkg.loader, ...[...workers.values()].map(file => file.path), ...listedModules]);
  for (const shader of manifest.gpu?.shaders ?? []) { referenced.add(shader.wgsl); referenced.add(shader.reflection); }
  for (const file of files.values()) if (!['module', 'data', 'types'].includes(file.role)) ensure(referenced.has(file.path), 'M023', `file ${file.path} is listed but no section uses it`);
  return Object.freeze({...manifest, _files: files, _modules: modules, _granted: granted});
}

/**
 * Verify every asset a loader might use against the manifest: size, digest, and for Wasm the byte-level feature
 * inspection, custom-section allowlist and memory ceiling. `readBytes(path)` returns the bytes; `listFiles()`
 * (optional) returns every path in the distribution so an unlisted file is refused.
 */
export async function verifyWebAssets(manifest, readBytes, {listFiles, only} = {}) {
  const files = manifest._files;
  if (listFiles) {
    const present = new Set(await listFiles());
    present.delete(WEB_MANIFEST_NAME);
    for (const path of present) ensure(files.has(path), 'V001', `unlisted file ${path} is present in the distribution`);
    for (const path of files.keys()) ensure(present.has(path), 'V002', `listed file ${path} is missing from the distribution`);
  }
  if (!only) ensure(await computeBuildId([...files.values()]) === manifest.build.build_id, 'V010', 'build_id does not match the listed files (a mixed or edited release)');
  const inspected = new Map();
  for (const file of files.values()) {
    if (only && !only.has(file.path)) continue;
    const bytes = await readBytes(file.path);
    await verifyAsset(file, bytes);
    if (file.role === 'wasm') inspected.set(file.path, verifyModule(manifest, file, bytes));
  }
  for (const shader of manifest.gpu?.shaders ?? []) {
    if (only && !(only.has(shader.wgsl) && only.has(shader.reflection))) continue;
    await verifyShader(manifest, shader, await readBytes(shader.wgsl), await readBytes(shader.reflection));
  }
  return inspected;
}

/**
 * Strict check of one listed shader against its manifest row: both assets' size and digest, the reflection against the
 * semantic record embedded in the WGSL bytes (the kernel package ABI, including the atomic-binding protocol), and the
 * row's workgroup size and binding count against the reflection. Returns the verified kernel package handle together
 * with the exact verified inputs (copies), so a runtime loaded from another module graph can re-verify the same bytes
 * with its own `loadKernelPackage`: package handles never cross module instances.
 */
export async function verifyShader(manifest, shader, wgslBytes, reflectionBytes) {
  const wgslFile = manifest._files.get(shader.wgsl);
  const reflectionFile = manifest._files.get(shader.reflection);
  ensure(wgslFile && reflectionFile, 'V014', `shader ${shader.entry}: its files are not listed`);
  await verifyAsset(wgslFile, wgslBytes);
  await verifyAsset(reflectionFile, reflectionBytes);
  let reflection;
  try { reflection = JSON.parse(new TextDecoder('utf-8', {fatal: true}).decode(reflectionBytes)); } catch (cause) { refuse('V014', `shader ${shader.entry}: reflection is not valid UTF-8 JSON (${cause.message})`); }
  let kernelPackage;
  try { kernelPackage = await loadKernelPackage(wgslBytes, reflection, {sha256: wgslFile.sha256}); } catch (cause) { refuse('V014', `shader ${shader.entry}: ${cause.code ?? cause.name}: ${cause.message}`); }
  ensure(sameList(reflection.workgroupSize, shader.workgroup_size), 'V014', `shader ${shader.entry}: workgroup_size differs from the reflection`);
  ensure(reflection.bindings.length === shader.bindings, 'V014', `shader ${shader.entry}: binding count differs from the reflection`);
  return Object.freeze({kernelPackage, wgsl: new Uint8Array(wgslBytes), reflection: structuredClone(reflection), sha256: wgslFile.sha256});
}

/** Size and digest of one asset, before any use. */
export async function verifyAsset(file, bytes) {
  ensure(bytes instanceof Uint8Array, 'V003', `asset ${file.path} was not delivered as bytes`);
  ensure(bytes.length === file.size, 'V003', `asset ${file.path} is ${bytes.length} bytes, the manifest lists ${file.size}`);
  ensure(await sha256Hex(bytes) === file.sha256, 'V004', `asset ${file.path} does not match its manifest digest`);
}

export function verifyModule(manifest, file, bytes) {
  const entry = [...manifest._modules.entries()].find(([, module]) => module.file.path === file.path);
  ensure(entry, 'V005', `wasm ${file.path} belongs to no package module`);
  const [featureSet] = entry;
  const inspection = inspectModule(bytes);
  assertFeatureSet(inspection, featureSet);
  const declared = manifest.features.entries.find(item => item.feature_set === featureSet);
  ensure(sameList(inspection.features, declared.observed_features), 'V006', `${featureSet}: the manifest's observed features differ from the module bytes`);
  const unlisted = inspection.customSections.filter(name => !manifest.custom_sections.allowlist.includes(name));
  ensure(unlisted.length === 0, 'V007', `${featureSet}: custom sections outside the manifest allowlist: ${unlisted.join(', ')}`);
  if (manifest.package.world === WORLD_ENV_ABI) {
    // Default-deny at package level: the authorities granted must equal what the module's real imports need.
    const required = new Set();
    for (const item of inspection.imports) {
      const sharedMemory = item.kind === 2 && item.module === 'env' && item.name === 'memory' && featureSet === 'threads';
      ensure(sharedMemory || (item.module === 'env' && item.kind === 0), 'V012', `${featureSet}: import ${item.module}.${item.name} is outside the ${WORLD_ENV_ABI} world`);
      if (sharedMemory || item.name === 'khan_fail') continue;
      required.add(item.name.startsWith('khan_print_') ? 'output.print' : 'resource.host-buffers');
    }
    ensure(sameList([...required].sort(), [...manifest._granted].sort()), 'V012', `${featureSet}: the module's imports need authorities [${[...required].sort()}] but the manifest grants [${[...manifest._granted].sort()}]`);
  }
  const memories = inspection.memories;
  ensure(memories.length === 1 && !memories[0].memory64, 'V008', `${featureSet}: exactly one 32-bit memory is required`);
  const profile = manifest.resources.memory.profiles.find(item => item.id === manifest.resources.memory.default_profile);
  ensure(memories[0].maximum !== null && memories[0].maximum * 65536 === profile.max_memory_bytes, 'V008', `${featureSet}: the declared memory maximum ${memories[0].maximum === null ? 'none' : memories[0].maximum * 65536} differs from the profile ceiling ${profile.max_memory_bytes}`);
  ensure(memories[0].minimum <= memories[0].maximum, 'V008', `${featureSet}: memory minimum exceeds maximum`);
  return inspection;
}

/** Resolve a manifest path against an explicit baseUrl (never import.meta.url). */
export function resolveAsset(baseUrl, path) {
  ensure(typeof baseUrl === 'string' || baseUrl instanceof URL, 'V009', 'an explicit baseUrl is required');
  const base = new URL(baseUrl);
  ensure(base.pathname.endsWith('/'), 'V009', 'baseUrl must end with /');
  const url = new URL(path, base);
  ensure(url.origin === base.origin && url.pathname.startsWith(base.pathname) && !path.startsWith('/'), 'V009', `asset ${path} escapes the baseUrl`);
  return url;
}

/** The neutral selection view consumed by wasm-features.mjs: one entry per module, with its ABI record. */
export function featureView(manifest) {
  return {entries: manifest.features.entries.map(entry => ({
    feature_set: entry.feature_set, requires: entry.requires, observed_features: entry.observed_features,
    package: manifest._modules.get(entry.feature_set).abi, file: entry.module,
  }))};
}
