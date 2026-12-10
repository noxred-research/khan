/**
 * One execution plan for a validated web package (P011-T02, Proposed): the CPU/GPU decision and the CPU feature-set choice
 * come out of the same table. The backend is decided by `selectImplementation` (implementation-selection.mjs, its
 * `SELECTION_TABLE` and reason vocabulary, imported and never copied); when that table picks the CPU, the CPU side is then
 * chosen by `selectFeatureSet` (wasm-features.mjs) from the package's own feature entries and the host's probes. The record
 * therefore carries one decision: policy, backend, reason, table order, semantic equivalence, and for a CPU choice the
 * feature set with every rejected candidate and what it lacked.
 *
 * Inputs are closed: `manifest` (validated by web-manifest.mjs), `policy`, `probe` (minted only by the runtime's own
 * capability attempt), `kernel` (a shader entry of the manifest), `cpuEquivalence` (what the package declares about its CPU
 * entry; the manifest itself names a `fallback_entry` but no equivalence, so the default `none` never qualifies a fallback)
 * and `host` (injectable WebAssembly probes for tests). There is no adapter input at all: whether an adapter reports
 * `isFallbackAdapter` true, false or withholds it (adapter-kind.mjs) is recorded by the runtime's device report and cannot
 * change a plan. An unknown option is refused rather than ignored, so such a value cannot be smuggled in.
 */
import {SELECTION_TABLE, SelectionError, selectImplementation} from './implementation-selection.mjs';
import {featureView} from './web-manifest.mjs';
import {FEATURE_SETS, PREFERENCE, selectFeatureSet} from './wasm-features.mjs';

export class ExecutionPlanError extends Error {
  constructor(code, message) { super(`${code}: ${message}`); this.name = 'ExecutionPlanError'; this.code = code; }
}
const fail = (code, message) => { throw new ExecutionPlanError(code, message); };
/**
 * The feature-set rule of wasm-features.mjs over probes that were observed elsewhere (a browser page reporting its own
 * `probeHost` result). Same preference order and the same per-requirement test; `test/execution-plan.test.mjs` compares it
 * with `selectFeatureSet` over injected hosts so the two cannot drift.
 */
export function featureSetFromProbes(view, probes) {
  const rejected = [];
  let chosen = null;
  for (const name of PREFERENCE) {
    const entry = view.entries.find(candidate => candidate.feature_set === name);
    if (!entry) continue;
    const missing = entry.requires.filter(requirement => requirement === 'cross-origin-isolated' ? probes.crossOriginIsolated === false : probes.features[requirement] !== true);
    if (missing.length) rejected.push({feature_set: name, missing});
    else chosen ??= entry;
  }
  if (!chosen) fail('NO_FEATURE_SET', 'no feature set of the package is supported by the reported probes');
  if (!Object.hasOwn(FEATURE_SETS, chosen.feature_set)) fail('NO_FEATURE_SET', 'unknown feature set');
  return {feature_set: chosen.feature_set, probes, rejected};
}

const OPTIONS = new Set(['manifest', 'policy', 'probe', 'kernel', 'cpuEquivalence', 'host']);

export function planExecution(options = {}) {
  if (options === null || typeof options !== 'object') fail('INVALID_OPTIONS', 'options must be an object');
  const unknown = Object.keys(options).filter(name => !OPTIONS.has(name));
  if (unknown.length) fail('INVALID_OPTIONS', `unknown option ${unknown.join(', ')}: a plan reads only ${[...OPTIONS].join(', ')}`);
  const {manifest, policy, probe, kernel, cpuEquivalence = 'none', host = {}} = options;
  if (manifest === null || typeof manifest !== 'object' || !(manifest._modules instanceof Map)) fail('INVALID_MANIFEST', 'a manifest validated by validateWebManifest is required');
  const shaders = manifest.gpu?.shaders ?? [];
  const shader = kernel === undefined ? undefined : shaders.find(entry => entry.entry === kernel);
  if (kernel !== undefined && shader === undefined) fail('UNKNOWN_KERNEL', `the manifest declares no shader ${String(kernel)}`);
  if (shader === undefined && policy !== 'cpu-only') fail('NO_GPU_DECLARATION', 'a GPU or prefer-GPU plan needs a kernel declared by the manifest');
  // A package without the named kernel is its own CPU reference: the CPU implementation is the package itself.
  const declared = shader === undefined
    ? {gpu: {algorithm: 'not-declared'}, cpu: {algorithm: manifest.package.name, semantic_equivalence: 'bit-exact'}}
    : {gpu: {algorithm: shader.entry, semantic_equivalence: 'reference'},
       ...(shader.fallback_entry === null ? {} : {cpu: {algorithm: shader.fallback_entry, semantic_equivalence: cpuEquivalence}})};
  const selection = selectImplementation({policy, declared, probe});      // SelectionError propagates with its stable code
  const row = SELECTION_TABLE[selection.order - 1];
  if (!row || row.backend !== selection.backend) throw new SelectionError('UNKNOWN_FAILURE', 'the selector and its table disagree');
  let cpu = null;
  if (selection.backend === 'cpu') {
    const featured = host.probes === undefined ? selectFeatureSet(featureView(manifest), host) : featureSetFromProbes(featureView(manifest), host.probes);
    cpu = Object.freeze({feature_set: featured.feature_set, entry: declared.cpu.algorithm, probes: featured.probes, rejected: featured.rejected});
  }
  return Object.freeze({policy, backend: selection.backend, reason: selection.reason, table_order: selection.order, semantic_equivalence: selection.semantic_equivalence,
    algorithm: selection.algorithm, kernel: shader?.entry ?? null, cpu});
}
