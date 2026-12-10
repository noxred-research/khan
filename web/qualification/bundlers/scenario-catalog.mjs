/**
 * Pure scenario definitions shared by the in-page app (bundled into every bundler output), the loopback server and the
 * Node-side checks. Nothing here touches the DOM, the file system or a network.
 */
export const RELOCATED_PATH = 'static/moved/v9';
export const VARIANTS = ['bundled', 'external'];
export const BUNDLERS = ['esbuild', 'webpack', 'vite'];

/** On-the-fly mutations the loopback server applies to the relocated dist; the files on disk are never edited. */
export const MUTATIONS = ['none', 'tampered-wasm', 'manifest-hash', 'tampered-js', 'extra-file', 'missing-file', 'missing-wasm', 'abi', 'debug', 'mime'];
export const EXTRA_FILE = 'js/injected-unlisted.mjs';

/**
 * Loader-path scenarios run once per variant (bundled loader and external loader). `refusal` scenarios name the exact
 * refusal code(s) expected: `loader` for loadWebPackage, `verify` for verifyWebAssets with a directory listing.
 */
export const VARIANT_SCENARIOS = [
  {id: 'load-from-relocated-base'},
  {id: 'forced-scalar-fetches-only-the-baseline'},
  {id: 'worker-run-from-relocated-dir'},
  {id: 'every-listed-asset-is-served-and-verifies'},
  {id: 'tampered-module-refused', mutation: 'tampered-wasm', loader: 'V004'},
  {id: 'manifest-hash-mismatch-refused', mutation: 'manifest-hash', loader: 'V004', verify: 'V010'},
  {id: 'tampered-listed-file-fails-verification', mutation: 'tampered-js', verify: 'V004'},
  {id: 'extra-unlisted-file-refused', mutation: 'extra-file', verify: 'V001'},
  {id: 'deleted-listed-file-refused', mutation: 'missing-file', verify: 'V002'},
  {id: 'deleted-selected-module-load-fails', mutation: 'missing-wasm', loader: 'V011'},
  {id: 'incompatible-loader-abi-refused', mutation: 'abi', loader: 'M015'},
  {id: 'debug-profile-refused-in-release-loader', mutation: 'debug', loader: 'M012'},
  {id: 'base-url-without-trailing-slash-refused', loader: 'V009'},
  {id: 'wrong-mime-on-wasm-refused', mutation: 'mime', loader: 'V013'},
];
/** Bundle-level scenarios, run once per bundler. */
export const BUNDLE_SCENARIOS = [
  {id: 'canary-import-meta-url-adjacency-fails-after-relocation'},
  {id: 'canary-control-adjacent-layout-resolves'},
];
export const REQUIRED_SCENARIO_IDS = [
  ...VARIANTS.flatMap(variant => VARIANT_SCENARIOS.map(scenario => `${variant}/${scenario.id}`)),
  ...BUNDLE_SCENARIOS.map(scenario => `bundle/${scenario.id}`),
];
export const scenarioKey = (variant, id) => `${variant}/${id}`;

/** The refusal code carried by a thrown error, or a description of what was thrown instead. */
export function refusalOf(error) {
  return error?.code ?? `${error?.name ?? 'Error'}: ${error?.message}`;
}

/** `/m/<mutation>` prefix for a mutated view of the relocated directory; `none` is the plain path. */
export const mutatedPath = (mutation, pathname) => (mutation === 'none' ? pathname : `/m/${mutation}${pathname}`);

/**
 * Split a request path into {mutation, bundler, rest}. Only `/b/<bundler>/<rest>` and `/m/<mutation>/b/<bundler>/<rest>`
 * are bundler paths; anything else returns undefined.
 */
export function parseBundlerPath(pathname) {
  const hit = /^(?:\/m\/([a-z-]+))?\/b\/([a-z]+)\/(.*)$/.exec(pathname);
  if (!hit) return undefined;
  const [, mutation = 'none', bundler, rest] = hit;
  if (!MUTATIONS.includes(mutation)) return undefined;
  return {mutation, bundler, rest};
}

/** The path inside the relocated dist (`khan.web.json`, `wasm/x.wasm`, ...) or undefined when the request is outside it. */
export function relocatedRelative(rest) {
  return rest.startsWith(`${RELOCATED_PATH}/`) ? rest.slice(RELOCATED_PATH.length + 1) : undefined;
}

/**
 * Judge what the loopback server saw for one scenario. `observed` = relative paths requested inside the relocated dist
 * (in order); `facts` = {listed: Set of manifest-listed paths, selected: path of the selected module, baseline: path of
 * the mvp module, loader: path, worker: path, modules: [all wasm paths]}. The page report cannot vouch for itself:
 * these are the requests the engine really sent.
 */
export function checkObservation({variant, id, observed, facts}) {
  const problems = [];
  const unlistedAllowed = new Set(['khan.web.json']);
  for (const path of observed) {
    if (path === EXTRA_FILE) problems.push(`the unlisted file ${EXTRA_FILE} was requested`);
    else if (!facts.listed.has(path) && !unlistedAllowed.has(path)) problems.push(`requested ${path}, which the manifest does not list`);
  }
  const wasm = observed.filter(path => facts.modules.includes(path));
  const count = path => observed.filter(entry => entry === path).length;
  // The page itself reads khan.web.json once for its expectations, so the manifest is not part of the comparison here
  // (the page asserts the loader's own request list exactly).
  const apart = list => list.filter(path => path !== 'khan.web.json');
  const loaderRequested = count(facts.loader);
  const loadOnly = ['load-from-relocated-base', 'forced-scalar-fetches-only-the-baseline', 'worker-run-from-relocated-dir'].includes(id);
  // Where the dist's loader is merely run (not verified byte by byte), the bundled variant must never import it from the relocated dir.
  if (variant === 'bundled' && loadOnly && loaderRequested) problems.push('bundled variant imported the loader from the relocated dir');
  if (variant === 'bundled' && ['load-from-relocated-base', 'forced-scalar-fetches-only-the-baseline'].includes(id) && observed.some(path => path.startsWith('js/'))) {
    problems.push(`bundled variant requested ${observed.filter(path => path.startsWith('js/')).join(', ')} from the relocated dir`);
  }
  // An ES module is cached by URL, so only the first scenario on a base sees the external loader requested.
  if (variant === 'external' && id === 'load-from-relocated-base' && loaderRequested !== 1) problems.push(`external variant requested the loader ${loaderRequested} times, expected 1`);
  if (id === 'load-from-relocated-base') {
    if (wasm.length !== 1 || wasm[0] !== facts.selected) problems.push(`wasm requests ${JSON.stringify(wasm)}, expected only ${facts.selected}`);
    if (variant === 'bundled' && JSON.stringify(apart(observed)) !== JSON.stringify([facts.selected])) problems.push(`bundled load requested ${JSON.stringify(observed)}`);
  }
  if (id === 'forced-scalar-fetches-only-the-baseline') {
    if (wasm.length !== 1 || wasm[0] !== facts.baseline) problems.push(`wasm requests ${JSON.stringify(wasm)}, expected only ${facts.baseline}`);
    if (variant === 'bundled' && JSON.stringify(apart(observed)) !== JSON.stringify([facts.baseline])) problems.push(`bundled forced-scalar load requested ${JSON.stringify(observed)}`);
  }
  if (id === 'worker-run-from-relocated-dir' && count(facts.worker) !== 1) problems.push(`the Worker file ${facts.worker} was requested ${count(facts.worker)} times, expected 1`);
  if (id === 'every-listed-asset-is-served-and-verifies') {
    for (const path of facts.listed) if (!observed.includes(path)) problems.push(`listed file ${path} was never fetched for verification`);
  }
  if (['tampered-module-refused', 'manifest-hash-mismatch-refused', 'wrong-mime-on-wasm-refused'].includes(id) && wasm.length < 1) problems.push('the module was never requested before being refused');
  return {pass: problems.length === 0, problems};
}

/** Receipt-sized view of an observation list. */
export function summarizeObservation(observed) {
  const unique = [...new Set(observed)].sort();
  return {dist_request_count: observed.length, dist_files: unique.length <= 8 ? unique : `${unique.length} files`};
}
