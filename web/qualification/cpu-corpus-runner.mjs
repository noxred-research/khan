import {instantiatePackage} from '../wasm-runtime.mjs';
import {createWorkerScheduler} from '../worker-runtime.mjs';
import {instantiateFeatureSet, probeHost, selectFeatureSet} from '../wasm-features.mjs';
import {featureView, validateWebManifest} from '../web-manifest.mjs';

/**
 * Engine-neutral runner for the private browser CPU handoff (P009-T06).
 * It runs in any engine that provides WebAssembly and ES modules: a real browser page, or Node,
 * which is a V8 control and never a browser. It performs no GPU or adapter probe.
 *
 * `corpus` is the document written by build-corpus.mjs; `fetchBytes(relativePath)` returns the
 * artifact bytes so the runner never decides where artifacts come from.
 */

const SCALAR_ONLY_HOST = Object.freeze({
  webAssembly: Object.freeze({
    validate: () => false,
    Memory: class { constructor() { throw new TypeError('forced-missing: shared Memory'); } },
  }),
  crossOriginIsolated: false,
});

function codeOf(error) {
  return typeof error?.code === 'string' ? error.code : undefined;
}

function classify(expected, observed) {
  const mismatches = [];
  if (expected.exit === 'zero') {
    if (observed.error) mismatches.push(`unexpected failure ${observed.error.code ?? ''}: ${observed.error.message}`);
  } else if (!observed.error) {
    mismatches.push('expected a trap but the call succeeded');
  } else if (observed.error.code !== expected.diagnostic_codes[0]) {
    mismatches.push(`expected ${expected.diagnostic_codes[0]} observed ${observed.error.code ?? observed.error.message}`);
  }
  if (observed.stdout !== expected.stdout) mismatches.push(`stdout ${JSON.stringify(observed.stdout)} != ${JSON.stringify(expected.stdout)}`);
  return mismatches;
}

async function direct(entry, manifest, bytes) {
  let stdout = '';
  try {
    const runtime = await instantiatePackage(manifest, bytes, {output: text => { stdout += text; }});
    try {
      runtime.call('main', []);
    } finally {
      runtime.dispose();
    }
    return {stdout};
  } catch (error) {
    return {stdout, error: {code: codeOf(error), message: String(error?.message ?? error)}};
  }
}

async function viaWorker(scheduler, manifest, bytes) {
  let stdout = '';
  const task = scheduler.submit({manifest, bytes, name: 'main', output: text => { stdout += text; }, timeoutMs: 15000});
  const outcome = await task.result;
  if (outcome.status === 'success') return {stdout};
  return {stdout, error: {code: outcome.error?.code, message: outcome.error?.message ?? outcome.status, status: outcome.status}};
}

/** Run every lexical conformance case directly and in a dedicated Worker. */
export async function runLexicalCorpus(corpus, fetchBytes, {worker = true, platform = 'auto'} = {}) {
  const results = [];
  const scheduler = worker ? createWorkerScheduler({maxWorkers: 1, maxQueue: 4, timeoutMs: 15000, platform}) : undefined;
  try {
    for (const entry of corpus.lexical) {
      const bytes = await fetchBytes(entry.module);
      const manifest = JSON.parse(new TextDecoder().decode(await fetchBytes(entry.manifest)));
      const row = {id: entry.id, category: entry.category, module_sha256: entry.module_sha256, expected: entry.expected};
      for (const route of worker ? ['direct', 'worker'] : ['direct']) {
        const observed = route === 'direct' ? await direct(entry, manifest, bytes) : await viaWorker(scheduler, manifest, bytes);
        const mismatches = classify(entry.expected, observed);
        row[route] = {status: mismatches.length ? 'failed' : 'passed', observed, mismatches};
      }
      results.push(row);
    }
  } finally {
    await scheduler?.dispose();
  }
  return results;
}

async function trial(promise) {
  try {
    return {status: 'ok', value: await promise};
  } catch (error) {
    return {status: 'refused', code: codeOf(error), message: String(error?.message ?? error).slice(0, 300)};
  }
}

async function loadDist(bundle, fetchBytes) {
  const web = validateWebManifest(JSON.parse(new TextDecoder().decode(await fetchBytes(bundle.manifest))));
  const view = featureView(web);
  const loader = async name => fetchBytes(`${bundle.directory}/${web._modules.get(name).file.path}`);
  return {web, view, loader};
}

async function runBundle(bundle, fetchBytes, host) {
  const {view: manifest, loader} = await loadDist(bundle, fetchBytes);
  const probes = probeHost(host);
  const out = {name: bundle.name, entries: manifest.entries.map(entry => ({feature_set: entry.feature_set, requires: entry.requires, observed_features: entry.observed_features, module_sha256: entry.package.module.sha256}))};
  const exercise = async (label, hostOptions) => {
    const requested = [];
    let output = '';
    const outcome = await trial((async () => {
      const {instance, selection} = await instantiateFeatureSet(manifest, async name => { requested.push(name); return loader(name); }, {...hostOptions, output: text => { output += text; }});
      const result = bundle.call ? instance.call(bundle.call.name, bundle.call.args.map(BigInt)) : undefined;
      instance.call('main', []);
      instance.dispose();
      return {selected: selection.feature_set, rejected: selection.rejected, call: result === undefined ? undefined : String(result), stdout: output};
    })());
    const mismatches = [];
    if (outcome.status !== 'ok') mismatches.push(`instantiation refused: ${outcome.message}`);
    else {
      if (outcome.value.stdout !== bundle.expected_stdout) mismatches.push(`stdout ${JSON.stringify(outcome.value.stdout)}`);
      if (bundle.call && outcome.value.call !== bundle.call.expected) mismatches.push(`call result ${outcome.value.call}`);
      if (requested.length !== 1 || requested[0] !== outcome.value.selected) mismatches.push(`fetched ${requested.join(',')} for ${outcome.value.selected}`);
    }
    return {label, ...outcome, fetched: requested, status: mismatches.length ? 'failed' : 'passed', mismatches};
  };
  out.real_selection = await exercise('real-selection', host);
  out.forced_scalar = await exercise('forced-scalar', SCALAR_ONLY_HOST);
  if (out.forced_scalar.status === 'passed' && out.forced_scalar.value.selected !== 'mvp') {
    out.forced_scalar.status = 'failed';
    out.forced_scalar.mismatches.push(`forced scalar selected ${out.forced_scalar.value.selected}`);
  }
  // Engine truth: what this engine itself does with every artifact, independent of the probes' advice.
  out.engine_admission = {};
  for (const entry of manifest.entries) {
    const bytes = await loader(entry.feature_set);
    const validate = (() => { try { return WebAssembly.validate(bytes); } catch { return false; } })();
    out.engine_admission[entry.feature_set] = {
      validates: validate,
      instantiates: (await trial((async () => { const r = await instantiatePackage(entry.package, bytes, {output() {}}); r.dispose(); return true; })())).status === 'ok',
    };
  }
  out.selected_by_probes = selectFeatureSet(manifest, host).feature_set;
  out.probe_snapshot = probes;
  return out;
}

async function runMutants(corpus, fetchBytes) {
  const bundle = corpus.features.find(candidate => candidate.name === 'add');
  const {view, loader} = await loadDist(bundle, fetchBytes);
  const results = [];
  for (const mutant of corpus.mutants) {
    const bytes = await fetchBytes(mutant.path);
    const forged = structuredClone(view);
    const baseline = forged.entries.find(entry => entry.feature_set === 'mvp');
    const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
    baseline.package.module.sha256 = Array.from(hash, byte => byte.toString(16).padStart(2, '0')).join('');
    const engineAccepts = (() => { try { return WebAssembly.validate(bytes); } catch { return false; } })();
    const refusal = await trial(instantiateFeatureSet(forged, async name => name === 'mvp' ? bytes : loader(name), {...SCALAR_ONLY_HOST, output() {}}));
    const status = refusal.status === 'refused' && /F001/.test(refusal.message) ? 'passed' : 'failed';
    results.push({id: mutant.id, features: mutant.features, engine_validates_mutant: engineAccepts, loader: refusal.status, message: refusal.message, status});
  }
  return results;
}

/** The complete safe CPU corpus on the current engine. Returns a plain, JSON-serializable report. */
export async function runCpuCorpus(corpus, fetchBytes, {worker = true, platform = 'auto', host = {}} = {}) {
  const lexical = await runLexicalCorpus(corpus, fetchBytes, {worker, platform});
  const features = [];
  for (const bundle of corpus.features) features.push(await runBundle(bundle, fetchBytes, host));
  const mutants = await runMutants(corpus, fetchBytes);
  const cells = [
    ...lexical.flatMap(row => [row.direct, row.worker].filter(Boolean)),
    ...features.flatMap(bundle => [bundle.real_selection, bundle.forced_scalar]),
    ...mutants,
  ];
  return {
    probes: probeHost(host),
    lexical, features, mutants,
    counts: {
      passed: cells.filter(cell => cell.status === 'passed').length,
      failed: cells.filter(cell => cell.status === 'failed').length,
      cells: cells.length,
      lexical_cases: lexical.length,
      worker_cells: worker ? lexical.length : 0,
    },
  };
}
