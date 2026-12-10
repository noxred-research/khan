import {createHash, randomBytes} from 'node:crypto';

/**
 * Deployment policy rules for a Khan web-dist (ADR-K028-AC04), as pure functions with no I/O:
 *
 * - a CSP linter for the realm that compiles Wasm (document or dedicated Worker) and for a landing realm that does not,
 * - the stable hash of a served policy fixture,
 * - the package-policy checker: media types per role, approved authority grants, no unused compiler/VM payload,
 *   no file above the size ceiling, no unlisted or missing file,
 * - the comparison of an observed browser outcome against a fixture's expectations,
 * - the policy-variant rules (P011-T04): nonce / hash / 'strict-dynamic' script admission, Trusted Types, Report-Only (never enforced), and
 *   `weakensRequired`, which reports every enforced-CSP token a variant drops or loosens relative to a declared required policy.
 *
 * Nothing here decides what a browser does; the qualification runner (run-policy.mjs) measures that and these rules
 * are the guard the measurement is compared with.
 */

export const MAX_PAYLOAD_FILE_BYTES = 25 * 1024 * 1024;
export const CSP_ROLES = Object.freeze(['compute-document', 'compute-worker', 'landing']);

/* ---------- canonical JSON and hashes ---------- */

export function canonicalize(value) {
  if (Array.isArray(value)) return value.map(canonicalize);
  if (value && typeof value === 'object') return Object.fromEntries(Object.keys(value).sort().map(key => [key, canonicalize(value[key])]));
  return value;
}
export const canonicalJson = value => JSON.stringify(canonicalize(value));
export const sha256Hex = input => createHash('sha256').update(input).digest('hex');

/** What a fixture serves: scenario, serving rules (origins, media types) and every header set. Notes and expectations are not served. */
export const servedSet = policy => ({scenario: policy.scenario, serving: policy.serving, headers: policy.headers});
/** SHA-256 of the canonical JSON of the full served header set (document, Worker script response, asset responses). */
export const policyHash = policy => sha256Hex(canonicalJson(servedSet(policy)));
/** The committed bytes of a policy file: canonical key order, one-space indent, trailing newline. */
export const policyFileText = policy => `${JSON.stringify(canonicalize(policy), null, 1)}\n`;
export const policyFileSha256 = policy => sha256Hex(policyFileText(policy));

/* ---------- per-response placeholders ---------- */

/** A header value may carry `{{nonce}}` (a fresh 128-bit base64 value per response) and `{{report_uri}}` (the runner's report endpoint). The fixture hash is over the template. */
export const NONCE_PLACEHOLDER = '{{nonce}}';
export const REPORT_URI_PLACEHOLDER = '{{report_uri}}';
const NONCE_SOURCE_GLOBAL = /'nonce-[A-Za-z0-9+/_-]+={0,2}'/g;
/** 16 random bytes, base64: 128 bits of entropy, 22 significant characters plus padding. */
export const newNonce = () => randomBytes(16).toString('base64');
const mapHeaderValues = (headers, fn) => Object.fromEntries(Object.entries(headers ?? {}).map(([name, value]) => [name, Array.isArray(value) ? value.map(item => fn(String(item))) : fn(String(value))]));
/** Substitute the placeholders of a declared header set. A placeholder left unresolved is a programming error, not a served literal. */
export function fillPlaceholders(headers, {nonce, report_uri: reportUri} = {}) {
  return mapHeaderValues(headers, value => {
    const filled = value.replaceAll(NONCE_PLACEHOLDER, () => { if (nonce === undefined) throw new TypeError(`header value uses ${NONCE_PLACEHOLDER} but no nonce was supplied`); return nonce; })
      .replaceAll(REPORT_URI_PLACEHOLDER, () => { if (reportUri === undefined) throw new TypeError(`header value uses ${REPORT_URI_PLACEHOLDER} but no report endpoint was supplied`); return reportUri; });
    return filled;
  });
}
/** The inverse for an observed header set: every nonce source becomes `'nonce-{{nonce}}'` and the runner's report endpoint becomes `{{report_uri}}`, so it compares with the template. */
export function templateBack(headers, {report_uri: reportUri} = {}) {
  return mapHeaderValues(headers, value => { const text = value.replace(NONCE_SOURCE_GLOBAL, `'nonce-${NONCE_PLACEHOLDER}'`); return reportUri ? text.replaceAll(reportUri, REPORT_URI_PLACEHOLDER) : text; });
}
/** The nonce values (without the `'nonce-` wrapper) carried by one observed header set, in header-name then source order. */
export function nonceValues(headers) {
  return Object.keys(headers ?? {}).sort().flatMap(name => [...String(Array.isArray(headers[name]) ? headers[name].join(', ') : headers[name]).matchAll(NONCE_SOURCE_GLOBAL)].map(match => match[0].slice("'nonce-".length, -1)));
}
/** Hash over the served-set shape restricted to `sets`, with each set normalised as `compareHeaders` normalises it, so a declared and an observed set that compare equal hash equal. */
export function servedHashOverSets({scenario, serving}, headersBySet, sets) {
  return sha256Hex(canonicalJson({scenario, serving, headers: Object.fromEntries([...sets].sort().map(set => [set, normalizeHeaders(headersBySet[set])]))}));
}

/* ---------- CSP parsing ---------- */

/** Parse one policy (no commas) into directives. The first occurrence of a directive wins, as in the CSP spec. */
export function parseCsp(text) {
  const directives = new Map();
  const duplicates = [];
  for (const part of String(text).split(';')) {
    const tokens = part.trim().split(/\s+/).filter(Boolean);
    if (!tokens.length) continue;
    const name = tokens[0].toLowerCase();
    if (directives.has(name)) { duplicates.push(name); continue; }
    directives.set(name, tokens.slice(1));
  }
  return {directives, duplicates};
}

/** One header value or several (one enforced policy each); a header may itself carry comma-separated policies. */
export function splitPolicies(csp) {
  const headers = csp === undefined || csp === null ? [] : Array.isArray(csp) ? csp : [csp];
  return headers.flatMap(header => String(header).split(',')).map(part => part.trim()).filter(Boolean).map(parseCsp);
}

/** Fetch-directive fallback chains (CSP Level 3). frame-ancestors and base-uri never fall back. */
const FALLBACK = Object.freeze({
  'script-src': ['script-src', 'default-src'],
  'script-src-elem': ['script-src-elem', 'script-src', 'default-src'],
  'worker-src': ['worker-src', 'child-src', 'script-src', 'default-src'],
  'connect-src': ['connect-src', 'default-src'],
  'object-src': ['object-src', 'default-src'],
  'frame-src': ['frame-src', 'child-src', 'default-src'],
});
export function effectiveDirective(policy, name) {
  for (const candidate of FALLBACK[name] ?? [name]) {
    if (policy.directives.has(candidate)) return {directive: candidate, sources: policy.directives.get(candidate)};
  }
  return undefined;
}
const has = (sources, keyword) => sources.some(source => source.toLowerCase() === keyword);
const NONCE_SOURCE = /^'nonce-(.+)'$/i;
const HASH_SOURCE = /^'sha(?:256|384|512)-.+'$/i;
const isNonceSource = source => NONCE_SOURCE.test(source);
const isHashSource = source => HASH_SOURCE.test(source);
/** 128 bits is 16 bytes, 22 base64 characters before padding. The `{{nonce}}` template stands for a runner-generated value of exactly that strength. */
const nonceIsStrong = source => { const value = NONCE_SOURCE.exec(source)[1]; return value === NONCE_PLACEHOLDER || (/^[A-Za-z0-9+/_-]+={0,2}$/.test(value) && value.replace(/=+$/, '').length >= 22); };
const isOpen = sources => sources.some(source => source === '*' || /^(?:https?|wss?|ftp|data|blob|filesystem):$/i.test(source));

/* ---------- CSP linter ---------- */

const RULES = Object.freeze({
  'compute-document': {wasm: 'required', workerSrc: true, frameAncestors: true, hygiene: true},
  'compute-worker': {wasm: 'required', workerSrc: false, frameAncestors: false, hygiene: false},
  landing: {wasm: 'forbidden', workerSrc: true, frameAncestors: true, hygiene: true},
});

/**
 * Lint the enforced CSP of one realm.
 * - compute-document / compute-worker: the realm compiles Wasm, so every enforced policy that restricts scripts must contain
 *   `'self'` and `'wasm-unsafe-eval'` in its effective script-src (script-src, else default-src), and none may contain `'unsafe-eval'`.
 * - landing: loads no Wasm, so `'wasm-unsafe-eval'` must be absent.
 * - documents: `worker-src` and `frame-ancestors` must be set explicitly (no fallback counts) and not wildcard-open.
 * - script admission is `'self'`, or `'strict-dynamic'` plus a nonce or hash source (`'self'` is ignored next to `'strict-dynamic'`, so it does not count there).
 *   `'strict-dynamic'` without any nonce or hash source admits nothing; a nonce below 128 bits is weak.
 * - `requireTrustedTypes`: the realm must enforce `require-trusted-types-for 'script'`; `trusted-types *` is a violation whenever Trusted Types is required
 *   (by this option or by the policy itself).
 * - recommended, reported separately: object-src 'none' (directly or through default-src), base-uri set, no `'unsafe-inline'` beside a nonce or hash,
 *   no `'allow-duplicates'`, no `trusted-types` without `require-trusted-types-for 'script'` (it has no effect).
 * `csp` is the enforced header value, or a list of header values (several enforced policies intersect). A
 * Content-Security-Policy-Report-Only header is not enforced and must not be passed.
 */
export function lintCspForWasmRealm(csp, {role, requireTrustedTypes = false} = {}) {
  const rules = RULES[role];
  if (!rules) throw new TypeError(`unknown CSP realm role ${JSON.stringify(role)}; expected one of ${CSP_ROLES.join(', ')}`);
  const violations = [];
  const recommendations = [];
  const add = (list, code, directive, message) => list.push({code, directive, message});
  const policies = splitPolicies(csp);
  if (!policies.length) {
    add(violations, 'CSP_MISSING', undefined, 'no enforced Content-Security-Policy');
    return {ok: false, role, violations, recommendations};
  }
  for (const policy of policies) {
    for (const name of ['default-src', 'script-src', 'script-src-elem', 'worker-src', 'child-src']) {
      if (has(policy.directives.get(name) ?? [], "'unsafe-eval'")) add(violations, 'CSP_UNSAFE_EVAL', name, `${name} contains 'unsafe-eval'; Wasm needs only 'wasm-unsafe-eval'`);
    }
  }
  const scripting = policies.map(policy => effectiveDirective(policy, 'script-src')).filter(Boolean);
  if (!scripting.length) add(violations, 'CSP_SCRIPT_SRC_MISSING', 'script-src', 'no enforced policy sets script-src or default-src');
  for (const {directive, sources} of scripting) {
    const strictDynamic = has(sources, "'strict-dynamic'");
    const nonces = sources.filter(isNonceSource);
    const trusted = nonces.length > 0 || sources.some(isHashSource);
    if (strictDynamic && !trusted) add(violations, 'CSP_STRICT_DYNAMIC_NO_NONCE_OR_HASH', directive, `${directive} has 'strict-dynamic' without a nonce or hash source, so it admits no script`);
    for (const source of nonces) if (!nonceIsStrong(source)) add(violations, 'CSP_NONCE_WEAK', directive, `${directive} nonce is shorter than 128 bits (22 base64 characters) or not base64`);
    if (trusted && has(sources, "'unsafe-inline'")) add(recommendations, 'CSP_UNSAFE_INLINE_WITH_NONCE', directive, `${directive} lists 'unsafe-inline' beside a nonce or hash; CSP3 browsers ignore it, so drop it`);
    if (rules.wasm === 'required') {
      if (!has(sources, "'self'") && !strictDynamic) add(violations, 'CSP_SCRIPT_SRC_NO_SELF', directive, `${directive} lacks 'self' (and has no 'strict-dynamic' with a nonce or hash)`);
      if (!has(sources, "'wasm-unsafe-eval'")) add(violations, 'CSP_WASM_UNSAFE_EVAL_MISSING', directive, `${directive} lacks 'wasm-unsafe-eval' in a realm that compiles Wasm`);
    } else if (has(sources, "'wasm-unsafe-eval'")) {
      add(violations, 'CSP_LANDING_WASM_UNSAFE_EVAL', directive, `${directive} grants 'wasm-unsafe-eval' to a landing realm that loads no Wasm`);
    }
    if (isOpen(sources)) add(recommendations, 'CSP_SCRIPT_SRC_OPEN', directive, `${directive} allows any host or a whole scheme`);
  }
  for (const [flag, name, missing, open] of [[rules.workerSrc, 'worker-src', 'CSP_WORKER_SRC_MISSING', 'CSP_WORKER_SRC_OPEN'], [rules.frameAncestors, 'frame-ancestors', 'CSP_FRAME_ANCESTORS_MISSING', 'CSP_FRAME_ANCESTORS_OPEN']]) {
    if (!flag) continue;
    const explicit = policies.map(policy => policy.directives.get(name)).filter(Boolean);
    if (!explicit.length) add(violations, missing, name, `${name} is not set explicitly (a fallback is not an explicit grant)`);
    else if (explicit.every(isOpen)) add(violations, open, name, `${name} is wildcard-open`);
  }
  if (rules.hygiene) {
    if (!policies.some(policy => { const effective = effectiveDirective(policy, 'object-src'); return effective && effective.sources.length === 1 && has(effective.sources, "'none'"); })) add(recommendations, 'CSP_OBJECT_SRC_NOT_NONE', 'object-src', "object-src is not 'none'");
    if (!policies.some(policy => policy.directives.has('base-uri'))) add(recommendations, 'CSP_BASE_URI_MISSING', 'base-uri', 'base-uri is not set');
  }
  const requiresTrustedTypes = policy => (policy.directives.get('require-trusted-types-for') ?? []).some(token => token.toLowerCase() === "'script'");
  if (requireTrustedTypes && !policies.some(requiresTrustedTypes)) add(violations, 'CSP_TRUSTED_TYPES_REQUIRE_MISSING', 'require-trusted-types-for', "this realm must enforce require-trusted-types-for 'script'");
  for (const policy of policies) {
    const names = policy.directives.get('trusted-types');
    if (!names) continue;
    if (names.includes('*') && (requireTrustedTypes || requiresTrustedTypes(policy))) add(violations, 'CSP_TRUSTED_TYPES_WILDCARD', 'trusted-types', 'trusted-types * lets any policy name be created, so Trusted Types constrains nothing');
    if (names.some(name => name.toLowerCase() === "'allow-duplicates'")) add(recommendations, 'CSP_TRUSTED_TYPES_ALLOW_DUPLICATES', 'trusted-types', "'allow-duplicates' lets a policy name be created twice");
    if (!requiresTrustedTypes(policy)) add(recommendations, 'CSP_TRUSTED_TYPES_NO_EFFECT', 'trusted-types', "trusted-types has no effect without require-trusted-types-for 'script' in the same policy");
  }
  for (const policy of policies) for (const name of policy.duplicates) add(recommendations, 'CSP_DUPLICATE_DIRECTIVE', name, `${name} appears twice; the first occurrence wins`);
  return {ok: violations.length === 0, role, violations, recommendations};
}
export const lintCodes = result => [...new Set(result.violations.map(violation => violation.code))].sort();

/** Lint every header set of a fixture that declares a lint role. The enforced CSP is `content-security-policy` only; `content-security-policy-report-only` is never enforced and never judged as if it were. */
export function lintPolicy(policy) {
  const out = {};
  for (const [set, declared] of Object.entries(policy.lint ?? {})) {
    const headers = policy.headers[set] ?? {};
    const key = Object.keys(headers).find(name => name.toLowerCase() === 'content-security-policy');
    const result = lintCspForWasmRealm(key === undefined ? undefined : headers[key], {role: declared.role, requireTrustedTypes: declared.require_trusted_types === true});
    out[set] = {role: declared.role, ok: result.ok, codes: lintCodes(result), recommendation_codes: [...new Set(result.recommendations.map(item => item.code))].sort()};
  }
  return out;
}

/* ---------- variants must not weaken the required policy ---------- */

/** Source tokens that tighten a source list or only add reporting: adding one never loosens a directive. */
const NEVER_LOOSENS = token => token === "'none'" || token === "'strict-dynamic'" || token === "'report-sample'" || /^'nonce-\*'$/.test(token) || /^'sha(?:256|384|512)-\*'$/.test(token);
const tokenKey = token => {
  const lower = token.startsWith("'") ? token.toLowerCase() : token;
  if (isNonceSource(lower)) return "'nonce-*'";
  const hash = /^'(sha(?:256|384|512))-.+'$/.exec(lower);
  return hash ? `'${hash[1]}-*'` : lower;
};
const enforcedPolicies = headers => {
  const key = Object.keys(headers ?? {}).find(name => name.toLowerCase() === 'content-security-policy');
  return key === undefined ? [] : splitPolicies(headers[key]);
};

/** Differences between one required directive's source list and the list an observed policy applies to the same directive. */
function compareSources(directive, required, observed) {
  const want = new Set(required.map(tokenKey));
  const got = new Set(observed.map(tokenKey));
  // 'self' is ignored next to 'strict-dynamic'; a nonce or hash with 'strict-dynamic' admits scripts instead, so the swap is not a drop.
  const substituted = got.has("'strict-dynamic'") && [...got].some(token => token === "'nonce-*'" || /^'sha(?:256|384|512)-\*'$/.test(token));
  const findings = [];
  for (const token of got) if (!want.has(token) && !NEVER_LOOSENS(token)) findings.push({code: 'CSP_WEAKENS_TOKEN_ADDED', directive, token, loosens: true});
  for (const token of want) if (!got.has(token) && !(token === "'self'" && substituted)) findings.push({code: 'CSP_WEAKENS_TOKEN_DROPPED', directive, token, loosens: false});
  return findings;
}

/**
 * Report every enforced-CSP token a variant drops or loosens relative to a declared required policy. `required` and `observed` are header sets by name
 * ({document, worker, assets, ...}, as in a fixture's `headers`); only `content-security-policy` is read, so a Report-Only header never supplies, or
 * relaxes, an enforced token. Each enforced policy of the required set must be met by some enforced policy of the observed set (several enforced policies
 * intersect, so one tight policy is enough). Findings, per header set:
 * - CSP_WEAKENS_CSP_MISSING: the required set enforces a CSP and the observed set enforces none (loosens).
 * - CSP_WEAKENS_DIRECTIVE_DROPPED: a required directive is not set, and no fallback sets it, by any observed policy (loosens).
 * - CSP_WEAKENS_TOKEN_ADDED: a source the required policy does not grant (host, scheme, `*`, `'unsafe-eval'`, `'unsafe-inline'`, `'wasm-unsafe-eval'`, another Trusted Types name)
 *   appears in the observed directive (loosens). Nonce, hash, `'strict-dynamic'`, `'report-sample'` and `'none'` tighten and never count.
 * - CSP_WEAKENS_TOKEN_DROPPED: a required source is absent from the observed directive. This tightens the directive but breaks what the required policy
 *   grants (for example `'wasm-unsafe-eval'`), so the variant no longer meets it (`loosens: false`). `'self'` swapped for `'strict-dynamic'` plus a nonce/hash is not a drop.
 * Returns {ok, findings}; `ok` is true only when there is no finding of either kind.
 */
export function weakensRequired(required, observed) {
  const findings = [];
  for (const [set, requiredHeaders] of Object.entries(required ?? {})) {
    const requiredPolicies = enforcedPolicies(requiredHeaders);
    if (!requiredPolicies.length) continue;
    const observedPolicies = enforcedPolicies(observed?.[set]);
    if (!observedPolicies.length) { findings.push({set, code: 'CSP_WEAKENS_CSP_MISSING', directive: null, token: null, loosens: true}); continue; }
    for (const policy of requiredPolicies) {
      for (const [directive, sources] of policy.directives) {
        let best;
        for (const candidate of observedPolicies) {
          const effective = FALLBACK[directive] ? effectiveDirective(candidate, directive) : candidate.directives.has(directive) ? {directive, sources: candidate.directives.get(directive)} : undefined;
          const found = effective ? compareSources(directive, sources, effective.sources) : [{code: 'CSP_WEAKENS_DIRECTIVE_DROPPED', directive, token: null, loosens: true}];
          if (!best || found.length < best.length) best = found;
          if (!best.length) break;
        }
        for (const finding of best) if (!findings.some(item => item.set === set && item.code === finding.code && item.directive === finding.directive && item.token === finding.token)) findings.push({set, ...finding});
      }
    }
  }
  return {ok: findings.length === 0, findings};
}
export const weakensCodes = result => [...new Set(result.findings.map(finding => finding.code))].sort();

/* ---------- headers ---------- */

/** Fixture mechanics and transport framing: neither is part of a policy's header set. Content-Type is compared separately per response class. */
export const TRANSPORT_HEADERS = Object.freeze(['content-type', 'cache-control', 'date', 'connection', 'keep-alive', 'content-length', 'transfer-encoding']);
/** Lowercase names; list values and comma-joined values compare equal, as `Headers.get` joins repeated fields with ", ". */
export function normalizeHeaders(headers, {keepMechanics = false} = {}) {
  const out = {};
  for (const [name, value] of Object.entries(headers ?? {})) {
    const key = name.toLowerCase();
    if (!keepMechanics && TRANSPORT_HEADERS.includes(key)) continue;
    out[key] = Array.isArray(value) ? value.join(', ') : String(value);
  }
  return Object.fromEntries(Object.keys(out).sort().map(key => [key, out[key]]));
}
/** Differences between a header set a fixture declares and one observed on the wire or in the page. */
export function compareHeaders(declared, observed) {
  const want = normalizeHeaders(declared);
  const got = normalizeHeaders(observed);
  const differences = [];
  for (const name of new Set([...Object.keys(want), ...Object.keys(got)])) {
    if (want[name] !== got[name]) differences.push({header: name, declared: want[name] ?? null, observed: got[name] ?? null});
  }
  return differences;
}

/* ---------- observed outcome vs expectation ---------- */

/** Expected value syntax: exact string, `prefix*`, `!negated`, or a list of alternatives. */
export function matchExpected(expected, observed) {
  if (Array.isArray(expected)) return expected.some(item => matchExpected(item, observed));
  if (observed === undefined) return false;
  const value = String(observed);
  if (typeof expected !== 'string') return value === String(expected);
  if (expected.startsWith('!')) return !matchExpected(expected.slice(1), observed);
  if (expected.endsWith('*')) return value.startsWith(expected.slice(0, -1));
  return value === expected;
}
export function evaluateExpectations(expect, observed) {
  const divergences = [];
  for (const [key, expected] of Object.entries(expect ?? {})) {
    if (!matchExpected(expected, observed?.[key])) divergences.push({key, expected, observed: observed?.[key] ?? 'absent'});
  }
  return {status: divergences.length ? 'observed-divergence' : 'pass', divergences};
}

/* ---------- package policy ---------- */

/** Media type each manifest role must be served as. */
export const ROLE_MEDIA_TYPES = Object.freeze({
  wasm: 'application/wasm', loader: 'text/javascript', module: 'text/javascript', worker: 'text/javascript',
  data: 'application/json', reflection: 'application/json', wgsl: 'text/wgsl', types: 'text/plain',
});
/** File extension -> the roles it may carry, so a `.wasm` cannot be listed as a script or a script as data. */
const EXTENSION_ROLES = Object.freeze({'.wasm': ['wasm'], '.mjs': ['loader', 'module', 'worker'], '.json': ['data', 'reflection'], '.wgsl': ['wgsl'], '.ts': ['types']});
/** Path/name tokens that denote compiler, LLVM/MLIR, QuickJS/VM or interpreter payload that a production web-dist must not ship. */
export const PAYLOAD_TOKENS = Object.freeze(['compiler', 'compile', 'llvm', 'mlir', 'clang', 'quickjs', 'qjs', 'interpreter', 'vm', 'khanc', 'jit']);
const TOKEN_SPLIT = /[\\/._-]+/;
export const payloadToken = path => String(path).toLowerCase().split(TOKEN_SPLIT).find(token => PAYLOAD_TOKENS.includes(token));

const extensionOf = path => { const match = /(\.[A-Za-z0-9]+)$/.exec(path); return match?.[1].toLowerCase(); };

/**
 * Check a parsed `khan.web.json` against the deployment policy.
 * `grantedPolicy`: {approved_authorities, approved_imports?, approved_fetch_origins?, max_file_bytes?}. `actualFiles`, when given, is the
 * list of dist-relative paths found on disk (excluding the manifest itself): anything not listed is `PKG_UNLISTED_FILE`.
 * Returns {ok, violations: [{code, path?, message}]}.
 */
export function checkPackagePolicy(manifest, {grantedPolicy, actualFiles} = {}) {
  if (!grantedPolicy || !Array.isArray(grantedPolicy.approved_authorities)) throw new TypeError('checkPackagePolicy requires grantedPolicy.approved_authorities');
  const ceiling = grantedPolicy.max_file_bytes ?? MAX_PAYLOAD_FILE_BYTES;
  const violations = [];
  const add = (code, path, message) => violations.push(path === undefined ? {code, message} : {code, path, message});
  const files = Array.isArray(manifest?.files) ? manifest.files : [];
  if (!Array.isArray(manifest?.files)) add('PKG_MALFORMED', undefined, 'manifest has no files list');
  const listed = new Set();
  for (const file of files) {
    const path = file?.path;
    if (typeof path !== 'string') { add('PKG_MALFORMED', undefined, 'a listed file has no path'); continue; }
    listed.add(path);
    const media = ROLE_MEDIA_TYPES[file.role];
    if (!media) add('PKG_ROLE_UNKNOWN', path, `unknown role ${JSON.stringify(file.role)}`);
    else if (file.media_type !== media) add('PKG_MEDIA_TYPE', path, `role ${file.role} must be served as ${media}, manifest lists ${JSON.stringify(file.media_type)}`);
    const allowed = EXTENSION_ROLES[extensionOf(path)];
    if (!allowed || !allowed.includes(file.role)) add('PKG_EXTENSION_ROLE', path, `extension ${extensionOf(path) ?? '(none)'} cannot carry role ${JSON.stringify(file.role)}`);
    const token = payloadToken(path);
    if (token) add('PKG_PAYLOAD_EXCLUDED', path, `path names ${token}; a production web-dist ships no compiler/VM/interpreter payload`);
    if (!Number.isSafeInteger(file.size) || file.size < 0) add('PKG_MALFORMED', path, 'size is not a non-negative integer');
    else if (file.size > ceiling) add('PKG_FILE_TOO_LARGE', path, `${file.size} bytes exceeds the ${ceiling}-byte ceiling`);
  }
  for (const reference of [manifest?.package?.loader, ...(manifest?.package?.workers ?? []).map(worker => worker?.file), ...(manifest?.features?.entries ?? []).map(entry => entry?.module)]) {
    if (typeof reference === 'string' && !listed.has(reference)) add('PKG_UNLISTED_REFERENCE', reference, 'referenced by the manifest but not in files');
  }
  const authorities = manifest?.authorities;
  const approved = new Set(grantedPolicy.approved_authorities);
  for (const name of authorities?.granted ?? []) if (!approved.has(name)) add('PKG_AUTHORITY_UNAPPROVED', undefined, `authority ${name} is granted by the manifest but is not in the approved list`);
  const approvedImports = new Set(grantedPolicy.approved_imports ?? []);
  for (const name of authorities?.approved_imports ?? []) if (!approvedImports.has(name)) add('PKG_IMPORT_UNAPPROVED', undefined, `host import ${name} is approved by the manifest but not by the deployment`);
  const origins = new Set(grantedPolicy.approved_fetch_origins ?? []);
  for (const origin of authorities?.fetch?.origins ?? []) if (!origins.has(origin)) add('PKG_FETCH_ORIGIN_UNAPPROVED', undefined, `fetch origin ${origin} is not approved by the deployment`);
  if (actualFiles) {
    const actual = new Set(actualFiles);
    for (const path of actual) if (!listed.has(path)) add('PKG_UNLISTED_FILE', path, 'present in the dist but not listed in the manifest');
    for (const path of listed) if (!actual.has(path)) add('PKG_MISSING_FILE', path, 'listed in the manifest but absent from the dist');
    for (const path of actual) { const token = payloadToken(path); if (token && !listed.has(path)) add('PKG_PAYLOAD_EXCLUDED', path, `unlisted path names ${token}`); }
  }
  return {ok: violations.length === 0, violations};
}
export const packageCodes = result => [...new Set(result.violations.map(violation => violation.code))].sort();
