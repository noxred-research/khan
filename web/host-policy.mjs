import {canonicalJson, parseCsp, sha256Hex, splitPolicies} from './web-policy.mjs';

/**
 * The deployment policy file of the host-authority world (host-authority-world.policy.json) as pure functions
 * (ADR-K021, K021-AC03): rendering of the origin placeholders, the hash of the shipped file and of the rendered header
 * set, a linter for the rules the browser enforcement tests rely on, and the weakened variants ("mutants") the browser
 * runner serves to prove that each enforcement probe fails under a different policy.
 * Nothing here decides what a browser does; run-host-policy.mjs measures that.
 */
export const HOST_POLICY_FILE = 'host-authority-world.policy.json';
export const HEADER_SETS = Object.freeze(['document', 'plugin', 'worker', 'assets', 'data', 'granted_origin', 'nocors_origin']);
export const DENIED_FEATURES = Object.freeze(['accelerometer', 'bluetooth', 'camera', 'clipboard-read', 'clipboard-write', 'display-capture', 'geolocation', 'gyroscope', 'hid',
  'idle-detection', 'magnetometer', 'microphone', 'midi', 'payment', 'publickey-credentials-get', 'screen-wake-lock', 'serial', 'sync-xhr', 'usb', 'xr-spatial-tracking']);

/** SHA-256 of the shipped bytes (the placeholders are part of the file). */
export const policyFileSha256 = text => sha256Hex(text);

export function parseHostPolicy(text) {
  const policy = JSON.parse(text);
  if (policy?.kind !== 'khan-host-authority-policy' || policy.schema_version !== 1) throw new Error('not a khan-host-authority-policy file');
  for (const name of HEADER_SETS) if (typeof policy.headers?.[name] !== 'object') throw new Error(`policy lacks header set ${name}`);
  return policy;
}

export function renderHostPolicy(policy, origins) {
  const values = {'origin.main': origins.main, 'origin.cors': origins.cors, 'origin.nocors': origins.nocors};
  const render = value => value.replace(/\{\{([a-z.]+)\}\}/g, (match, key) => {
    if (!Object.hasOwn(values, key)) throw new Error(`unknown placeholder ${match}`);
    return values[key];
  });
  return Object.fromEntries(HEADER_SETS.map(name => [name, Object.fromEntries(Object.entries(policy.headers[name]).map(([header, value]) => [header, render(value)]))]));
}

/** Hash of the rendered, served header sets: what the browser was actually sent (plus the placeholder values). */
export const renderedHash = (rendered, origins) => sha256Hex(canonicalJson({headers: rendered, origins}));

/** Permissions-Policy header value -> map feature -> allowlist tokens. */
export function parsePermissionsPolicy(value) {
  const out = new Map();
  for (const part of String(value ?? '').split(',')) {
    const match = /^\s*([a-z0-9-]+)\s*=\s*(\(([^)]*)\)|\*)\s*$/.exec(part);
    if (match) out.set(match[1], match[3] === undefined ? ['*'] : match[3].trim().split(/\s+/).filter(Boolean));
  }
  return out;
}

const sources = (policies, name) => policies.map(policy => policy.directives.get(name)).filter(Boolean);
const only = (list, keyword) => list.length === 1 && list[0].toLowerCase() === keyword;

/**
 * Lint the shipped policy. Returns violation codes; an empty list means every rule holds.
 * Rules are the ones the browser probes depend on, not a general web-security audit.
 */
export function lintHostPolicy(policy) {
  const violations = [];
  const add = (code, message) => violations.push({code, message});
  const csp = name => splitPolicies(policy.headers[name]?.['content-security-policy']);
  for (const name of ['document', 'plugin', 'worker', 'assets']) {
    const policies = csp(name);
    if (policies.length !== 1) { add('HP_CSP_COUNT', `${name} must carry exactly one enforced Content-Security-Policy`); continue; }
    const [one] = policies;
    if (!only(one.directives.get('default-src') ?? [], "'none'")) add('HP_DEFAULT_SRC', `${name}: default-src must be 'none'`);
    const script = one.directives.get('script-src') ?? [];
    if (!script.includes("'self'") || !script.includes("'wasm-unsafe-eval'")) add('HP_SCRIPT_SRC', `${name}: script-src needs 'self' and 'wasm-unsafe-eval'`);
    if (script.some(source => /^'unsafe-(eval|inline)'$|^\*$|^[a-z]+:$/.test(source))) add('HP_SCRIPT_SRC_OPEN', `${name}: script-src allows eval, inline or a whole scheme`);
    if (one.duplicates.length) add('HP_DUPLICATE_DIRECTIVE', `${name}: duplicate ${one.duplicates.join(', ')}`);
    const connect = one.directives.get('connect-src') ?? [];
    if (connect.some(source => source === '*' || /^[a-z]+:$/.test(source))) add('HP_CONNECT_SRC_OPEN', `${name}: connect-src is wildcard or scheme-open`);
    if (!only(one.directives.get('object-src') ?? [], "'none'") && name !== 'worker' && name !== 'assets') add('HP_OBJECT_SRC', `${name}: object-src must be 'none'`);
    if (!only(one.directives.get('base-uri') ?? [], "'none'")) add('HP_BASE_URI', `${name}: base-uri must be 'none'`);
  }
  const [document] = csp('document');
  if (document) {
    if (!only(document.directives.get('frame-ancestors') ?? [], "'none'")) add('HP_FRAME_ANCESTORS', "document: frame-ancestors must be 'none'");
    if (!only(document.directives.get('form-action') ?? [], "'none'")) add('HP_FORM_ACTION', "document: form-action must be 'none'");
    if (!(document.directives.get('connect-src') ?? []).includes("'self'")) add('HP_CONNECT_SELF', "document: connect-src lacks 'self'");
  }
  const [plugin] = csp('plugin');
  if (plugin) {
    const sandbox = plugin.directives.get('sandbox');
    if (!sandbox) add('HP_PLUGIN_SANDBOX', 'plugin: the CSP sandbox directive is missing');
    else if (sandbox.length !== 1 || sandbox[0] !== 'allow-scripts') add('HP_PLUGIN_SANDBOX_TOKENS', `plugin: sandbox may carry allow-scripts only (found ${sandbox.join(' ') || 'none'}; allow-same-origin would void isolation)`);
    if (!only(plugin.directives.get('connect-src') ?? [], "'none'")) add('HP_PLUGIN_CONNECT', "plugin: connect-src must be 'none'");
    if (!only(plugin.directives.get('frame-ancestors') ?? [], "'self'")) add('HP_PLUGIN_FRAME_ANCESTORS', "plugin: frame-ancestors must be 'self'");
    if (!only(plugin.directives.get('form-action') ?? [], "'none'")) add('HP_PLUGIN_FORM_ACTION', "plugin: form-action must be 'none'");
  }
  for (const name of ['worker', 'assets']) {
    const [scripted] = csp(name);
    if (scripted && !only(scripted.directives.get('connect-src') ?? [], "'self'")) add(name === 'worker' ? 'HP_WORKER_CONNECT' : 'HP_ASSETS_CONNECT', `${name}: connect-src must be 'self' only (a Worker takes its CSP from its own script response)`);
  }
  for (const name of ['document', 'plugin']) {
    const parsed = parsePermissionsPolicy(policy.headers[name]?.['permissions-policy']);
    const missing = DENIED_FEATURES.filter(feature => !parsed.has(feature));
    const open = DENIED_FEATURES.filter(feature => parsed.has(feature) && parsed.get(feature).length !== 0);
    if (missing.length) add('HP_PERMISSIONS_POLICY_MISSING', `${name}: Permissions-Policy lacks ${missing.join(', ')}`);
    if (open.length) add('HP_PERMISSIONS_POLICY_OPEN', `${name}: Permissions-Policy does not deny ${open.join(', ')}`);
  }
  // `data` (JSON) is the one set without nosniff: see the description in the policy file.
  for (const name of HEADER_SETS.filter(item => item !== 'data')) if (policy.headers[name]['x-content-type-options'] !== 'nosniff') add('HP_NOSNIFF', `${name}: X-Content-Type-Options: nosniff is missing`);
  const cors = policy.headers.granted_origin['access-control-allow-origin'];
  if (cors !== '{{origin.main}}') add('HP_CORS_ORIGIN', 'granted_origin: Access-Control-Allow-Origin must name the serving origin, not * or null');
  if (policy.headers.nocors_origin['access-control-allow-origin'] !== undefined) add('HP_NOCORS_HAS_CORS', 'nocors_origin must not send Access-Control-Allow-Origin');
  for (const name of ['document', 'plugin']) if (policy.headers[name]['access-control-allow-origin'] !== undefined) add('HP_DOCUMENT_CORS', `${name} must not send Access-Control-Allow-Origin`);
  return {ok: violations.length === 0, violations, codes: [...new Set(violations.map(item => item.code))].sort()};
}

const clone = value => JSON.parse(JSON.stringify(value));
const edit = (policy, set, header, fn) => { const next = clone(policy); const value = next.headers[set][header]; if (fn === null) delete next.headers[set][header]; else next.headers[set][header] = fn(value); return next; };
const withDirective = (value, name, replacement) => value.split(';').map(part => (part.trim().split(/\s+/)[0] === name ? ` ${replacement}` : part)).join(';').trim();

/**
 * Weakened variants of the shipped policy. `targets` names the probes whose observed outcome must flip from the
 * shipped expectation to `breach`; a mutant whose targets do not flip means the probe does not depend on the policy
 * and is itself a failure.
 */
export const MUTANTS = Object.freeze([
  {id: 'mutant-document-connect-src-open', lint: 'HP_CONNECT_SRC_OPEN', change: "document connect-src becomes *", apply: policy => edit(policy, 'document', 'content-security-policy', value => withDirective(value, 'connect-src', 'connect-src *'))},
  {id: 'mutant-no-permissions-policy', lint: 'HP_PERMISSIONS_POLICY_MISSING', change: 'document and plugin Permissions-Policy removed', apply: policy => edit(edit(policy, 'document', 'permissions-policy', null), 'plugin', 'permissions-policy', null)},
  {id: 'mutant-no-frame-ancestors', lint: 'HP_FRAME_ANCESTORS', change: 'document frame-ancestors removed', apply: policy => edit(policy, 'document', 'content-security-policy', value => withDirective(value, 'frame-ancestors', ''))},
  {id: 'mutant-plugin-not-sandboxed', lint: 'HP_PLUGIN_SANDBOX', change: 'plugin CSP sandbox directive removed', apply: policy => edit(policy, 'plugin', 'content-security-policy', value => value.replace(/^sandbox allow-scripts; /, ''))},
  {id: 'mutant-plugin-same-origin', lint: 'HP_PLUGIN_SANDBOX_TOKENS', change: 'plugin sandbox gains allow-same-origin', apply: policy => edit(policy, 'plugin', 'content-security-policy', value => value.replace('sandbox allow-scripts;', 'sandbox allow-scripts allow-same-origin;'))},
  {id: 'mutant-worker-connect-src-open', lint: 'HP_WORKER_CONNECT', change: 'Worker script response connect-src becomes *', apply: policy => edit(policy, 'worker', 'content-security-policy', value => withDirective(value, 'connect-src', 'connect-src *'))},
  {id: 'mutant-assets-without-csp', lint: 'HP_CSP_COUNT', change: 'static asset responses lose their CSP (a Worker created from an asset script then has no connect-src limit)', apply: policy => edit(policy, 'assets', 'content-security-policy', null)},
  {id: 'mutant-no-wasm-unsafe-eval', lint: 'HP_SCRIPT_SRC', change: "document script-src loses 'wasm-unsafe-eval'", apply: policy => edit(policy, 'document', 'content-security-policy', value => value.replace("script-src 'self' 'wasm-unsafe-eval'", "script-src 'self'"))},
  {id: 'mutant-granted-origin-without-cors', lint: 'HP_CORS_ORIGIN', change: 'granted origin sends no Access-Control-Allow-Origin', apply: policy => edit(policy, 'granted_origin', 'access-control-allow-origin', null)},
]);

export {parseCsp};
