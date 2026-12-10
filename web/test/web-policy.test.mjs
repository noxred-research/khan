import {test} from 'node:test';
import assert from 'node:assert/strict';
import {existsSync, readFileSync, readdirSync} from 'node:fs';
import {join} from 'node:path';
import {
  MAX_PAYLOAD_FILE_BYTES, NONCE_PLACEHOLDER, REPORT_URI_PLACEHOLDER, canonicalJson, checkPackagePolicy, compareHeaders, evaluateExpectations, fillPlaceholders, lintCodes, lintCspForWasmRealm, lintPolicy, matchExpected,
  newNonce, nonceValues, normalizeHeaders, packageCodes, parseCsp, payloadToken, policyFileSha256, policyFileText, policyHash, servedHashOverSets, sha256Hex, templateBack, weakensCodes, weakensRequired,
} from '../web-policy.mjs';
import {qualificationDists} from './support.mjs';

const STRICT = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";
const WORKER = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; object-src 'none'; base-uri 'none'";
const LANDING = "default-src 'none'; script-src 'self'; worker-src 'none'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";
const codes = (csp, role) => lintCodes(lintCspForWasmRealm(csp, {role}));

/** A mutant must be rejected with `code`; the control (the unmutated input) must pass, so the check is shown able to fail and able to pass. */
function mutant({control, mutated, role, code, what}) {
  assert.deepEqual(codes(control, role), [], `${what}: control must lint clean`);
  assert.ok(codes(mutated, role).includes(code), `${what}: mutant must raise ${code}, got ${JSON.stringify(codes(mutated, role))}`);
}

test('parseCsp keeps the first occurrence of a directive and reports duplicates', () => {
  const {directives, duplicates} = parseCsp("script-src 'self'; ;  SCRIPT-SRC 'none'; worker-src");
  assert.deepEqual(directives.get('script-src'), ["'self'"]);
  assert.deepEqual(directives.get('worker-src'), []);
  assert.deepEqual(duplicates, ['script-src']);
});

test('strict compute document, compute Worker and landing policies lint clean for their own role', () => {
  for (const [csp, role] of [[STRICT, 'compute-document'], [WORKER, 'compute-worker'], [LANDING, 'landing']]) {
    const result = lintCspForWasmRealm(csp, {role});
    assert.equal(result.ok, true, JSON.stringify(result));
    assert.deepEqual(result.recommendations, [], `${role} recommendations`);
  }
});

test('every compute-realm rule has a failing mutant and a passing control', () => {
  mutant({what: 'wasm-unsafe-eval removed from the document', role: 'compute-document', control: STRICT, mutated: STRICT.replace(" 'wasm-unsafe-eval'", ''), code: 'CSP_WASM_UNSAFE_EVAL_MISSING'});
  mutant({what: 'wasm-unsafe-eval removed from the Worker response', role: 'compute-worker', control: WORKER, mutated: WORKER.replace(" 'wasm-unsafe-eval'", ''), code: 'CSP_WASM_UNSAFE_EVAL_MISSING'});
  mutant({what: "'self' removed", role: 'compute-document', control: STRICT, mutated: STRICT.replace("script-src 'self' 'wasm-unsafe-eval'", "script-src 'wasm-unsafe-eval'"), code: 'CSP_SCRIPT_SRC_NO_SELF'});
  mutant({what: 'unsafe-eval added next to wasm-unsafe-eval', role: 'compute-document', control: STRICT, mutated: STRICT.replace("'self' 'wasm-unsafe-eval'", "'self' 'unsafe-eval' 'wasm-unsafe-eval'"), code: 'CSP_UNSAFE_EVAL'});
  mutant({what: 'unsafe-eval in the Worker policy', role: 'compute-worker', control: WORKER, mutated: WORKER.replace("'self' 'wasm", "'self' 'unsafe-eval' 'wasm"), code: 'CSP_UNSAFE_EVAL'});
  mutant({what: 'unsafe-eval smuggled in through default-src', role: 'compute-document', control: STRICT, mutated: STRICT.replace("default-src 'none'", "default-src 'unsafe-eval'"), code: 'CSP_UNSAFE_EVAL'});
  mutant({what: 'worker-src removed', role: 'compute-document', control: STRICT, mutated: STRICT.replace(" worker-src 'self';", ''), code: 'CSP_WORKER_SRC_MISSING'});
  mutant({what: 'worker-src wildcard', role: 'compute-document', control: STRICT, mutated: STRICT.replace("worker-src 'self'", 'worker-src *'), code: 'CSP_WORKER_SRC_OPEN'});
  mutant({what: 'worker-src blob: scheme', role: 'compute-document', control: STRICT, mutated: STRICT.replace("worker-src 'self'", "worker-src 'self' blob:"), code: 'CSP_WORKER_SRC_OPEN'});
  mutant({what: 'frame-ancestors removed', role: 'compute-document', control: STRICT, mutated: STRICT.replace('; frame-ancestors \'none\'', ''), code: 'CSP_FRAME_ANCESTORS_MISSING'});
  mutant({what: 'frame-ancestors wildcard', role: 'compute-document', control: STRICT, mutated: STRICT.replace("frame-ancestors 'none'", 'frame-ancestors *'), code: 'CSP_FRAME_ANCESTORS_OPEN'});
  mutant({what: 'frame-ancestors https: scheme', role: 'compute-document', control: STRICT, mutated: STRICT.replace("frame-ancestors 'none'", 'frame-ancestors https:'), code: 'CSP_FRAME_ANCESTORS_OPEN'});
  mutant({what: 'no script-src and no default-src', role: 'compute-document', control: STRICT, mutated: "worker-src 'self'; frame-ancestors 'none'", code: 'CSP_SCRIPT_SRC_MISSING'});
  mutant({what: 'no CSP at all', role: 'compute-document', control: STRICT, mutated: undefined, code: 'CSP_MISSING'});
  mutant({what: 'only a Report-Only header is not passed in as enforced', role: 'compute-document', control: STRICT, mutated: '', code: 'CSP_MISSING'});
});

test('landing realm omits wasm-unsafe-eval; the mutant that grants it is rejected', () => {
  mutant({what: 'landing grants wasm-unsafe-eval', role: 'landing', control: LANDING, mutated: LANDING.replace("script-src 'self'", "script-src 'self' 'wasm-unsafe-eval'"), code: 'CSP_LANDING_WASM_UNSAFE_EVAL'});
  // The same grant is correct for a compute realm: the rule is role-specific, not a blanket ban.
  assert.deepEqual(codes(LANDING.replace("script-src 'self'", "script-src 'self' 'wasm-unsafe-eval'"), 'compute-document'), []);
  // And the landing policy is not a valid compute realm.
  assert.ok(codes(LANDING, 'compute-document').includes('CSP_WASM_UNSAFE_EVAL_MISSING'));
  mutant({what: 'landing without worker-src', role: 'landing', control: LANDING, mutated: LANDING.replace(" worker-src 'none';", ''), code: 'CSP_WORKER_SRC_MISSING'});
});

test('default-src fallbacks are resolved as the browser resolves them', () => {
  // script-src absent: default-src applies, so the grants must be in default-src.
  assert.deepEqual(codes("default-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; frame-ancestors 'none'", 'compute-document'), []);
  assert.ok(codes("default-src 'self'; worker-src 'self'; frame-ancestors 'none'", 'compute-document').includes('CSP_WASM_UNSAFE_EVAL_MISSING'));
  // script-src present wins over default-src: a grant in default-src does not count.
  assert.ok(codes("default-src 'self' 'wasm-unsafe-eval'; script-src 'self'; worker-src 'self'; frame-ancestors 'none'", 'compute-document').includes('CSP_WASM_UNSAFE_EVAL_MISSING'));
  // landing: a default-src grant leaks to the landing realm when script-src is absent.
  assert.ok(codes("default-src 'self' 'wasm-unsafe-eval'; worker-src 'none'; frame-ancestors 'none'", 'landing').includes('CSP_LANDING_WASM_UNSAFE_EVAL'));
  // worker-src and frame-ancestors never count through a fallback.
  assert.ok(codes("default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; frame-ancestors 'none'", 'compute-document').includes('CSP_WORKER_SRC_MISSING'));
  assert.ok(codes("default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'", 'compute-document').includes('CSP_FRAME_ANCESTORS_MISSING'));
  // Directive names are case-insensitive; the first occurrence wins.
  assert.deepEqual(codes(STRICT.replace('script-src', 'SCRIPT-SRC'), 'compute-document'), []);
  const duplicate = lintCspForWasmRealm(`${STRICT}; script-src 'none'`, {role: 'compute-document'});
  assert.equal(duplicate.ok, true, 'a later duplicate is ignored by the browser, so it must be ignored by the linter');
  assert.ok(duplicate.recommendations.some(item => item.code === 'CSP_DUPLICATE_DIRECTIVE'));
});

test('several enforced policies intersect: one lacking wasm-unsafe-eval refuses the realm', () => {
  assert.deepEqual(codes([STRICT, STRICT], 'compute-document'), []);
  assert.ok(codes([STRICT, "script-src 'self'"], 'compute-document').includes('CSP_WASM_UNSAFE_EVAL_MISSING'));
  assert.ok(codes(`${STRICT}, script-src 'self'`, 'compute-document').includes('CSP_WASM_UNSAFE_EVAL_MISSING'), 'a comma-joined header carries several policies');
  assert.ok(codes([STRICT, "script-src 'self' 'unsafe-eval' 'wasm-unsafe-eval'"], 'compute-document').includes('CSP_UNSAFE_EVAL'));
});

test('recommendations are reported separately and never fail the lint', () => {
  const noHygiene = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; frame-ancestors 'none'";
  const loose = lintCspForWasmRealm(noHygiene.replace("default-src 'none'", 'default-src *'), {role: 'compute-document'});
  assert.equal(loose.ok, true);
  assert.deepEqual(loose.recommendations.map(item => item.code).sort(), ['CSP_BASE_URI_MISSING', 'CSP_OBJECT_SRC_NOT_NONE']);
  const control = lintCspForWasmRealm(STRICT, {role: 'compute-document'});
  assert.deepEqual(control.recommendations, [], 'control: the strict policy has no recommendation');
  // object-src 'none' through default-src satisfies the recommendation.
  assert.ok(!lintCspForWasmRealm(noHygiene, {role: 'compute-document'}).recommendations.some(item => item.code === 'CSP_OBJECT_SRC_NOT_NONE'));
  const open = lintCspForWasmRealm(STRICT.replace("script-src 'self'", "script-src 'self' https:"), {role: 'compute-document'});
  assert.equal(open.ok, true);
  assert.ok(open.recommendations.some(item => item.code === 'CSP_SCRIPT_SRC_OPEN'));
});

test('an unknown realm role is a programming error, not a pass', () => {
  assert.throws(() => lintCspForWasmRealm(STRICT, {role: 'compute'}), /unknown CSP realm role/);
  assert.throws(() => lintCspForWasmRealm(STRICT), /unknown CSP realm role/);
});

test('policyHash binds the full served header set and ignores notes and expectations', () => {
  const base = {scenario: 'compute', serving: {dist_origin: 'same', media_types: {}}, headers: {document: {'content-security-policy': STRICT}, worker: {'content-security-policy': WORKER}, assets: {}}, expect: {a: 1}, notes: 'x', description: 'd'};
  const hash = policyHash(base);
  assert.match(hash, /^[0-9a-f]{64}$/);
  assert.equal(policyHash({...base, expect: {a: 2}, notes: 'y', description: 'e', id: 'other'}), hash, 'expectations are not served');
  assert.equal(policyHash(JSON.parse(canonicalJson({...base, headers: {assets: {}, worker: base.headers.worker, document: base.headers.document}}))), hash, 'key order does not matter');
  const mutate = headers => policyHash({...base, headers});
  assert.notEqual(mutate({...base.headers, document: {'content-security-policy': STRICT.replace(" 'wasm-unsafe-eval'", '')}}), hash, 'document change');
  assert.notEqual(mutate({...base.headers, worker: {'content-security-policy': WORKER.replace(" 'wasm-unsafe-eval'", '')}}), hash, 'worker response change');
  assert.notEqual(mutate({...base.headers, assets: {'x-content-type-options': 'nosniff'}}), hash, 'asset response change');
  assert.notEqual(policyHash({...base, serving: {dist_origin: 'same', media_types: {wasm: 'text/plain'}}}), hash, 'media-type serving change');
});

test('header comparison normalises case and list values and ignores only transport framing', () => {
  assert.deepEqual(compareHeaders({'Content-Security-Policy': [STRICT, 'x']}, {'content-security-policy': `${STRICT}, x`, date: 'now', connection: 'keep-alive', 'content-type': 'text/html'}), []);
  assert.deepEqual(compareHeaders({'cross-origin-opener-policy': 'same-origin'}, {}), [{header: 'cross-origin-opener-policy', declared: 'same-origin', observed: null}]);
  assert.deepEqual(compareHeaders({}, {'cross-origin-embedder-policy': 'require-corp'}), [{header: 'cross-origin-embedder-policy', declared: null, observed: 'require-corp'}]);
  assert.equal(compareHeaders({'content-security-policy': STRICT}, {'content-security-policy': STRICT.replace(' worker-src', ' worker-src')}).length, 0);
  assert.equal(compareHeaders({'content-security-policy': STRICT}, {'content-security-policy': WORKER}).length, 1);
  assert.deepEqual(normalizeHeaders({B: '1', a: ['x', 'y']}), {a: 'x, y', b: '1'});
});

test('expectation matching supports exact, prefix, negation and alternatives, and fails closed on absence', () => {
  assert.equal(matchExpected('42', '42'), true);
  assert.equal(matchExpected('42', '43'), false, 'control');
  assert.equal(matchExpected('refused:*', 'refused:CompileError'), true);
  assert.equal(matchExpected('refused:*', 'ok'), false);
  assert.equal(matchExpected(['simd128', 'mvp'], 'mvp'), true);
  assert.equal(matchExpected(['simd128', 'mvp'], 'threads'), false);
  assert.equal(matchExpected('!ok', 'refused:x'), true);
  assert.equal(matchExpected('ok', undefined), false, 'an unreported key never matches');
  assert.equal(matchExpected('!ok', undefined), false, 'a negation does not match an absent key either');
  const pass = evaluateExpectations({a: 'ok'}, {a: 'ok'});
  assert.deepEqual(pass, {status: 'pass', divergences: []});
  const fail = evaluateExpectations({a: 'ok', b: '42'}, {a: 'refused:CompileError'});
  assert.equal(fail.status, 'observed-divergence');
  assert.deepEqual(fail.divergences, [{key: 'a', expected: 'ok', observed: 'refused:CompileError'}, {key: 'b', expected: '42', observed: 'absent'}]);
});

/* ---------- policy variants: nonce, hash, strict-dynamic, Trusted Types, Report-Only (P011-T04) ---------- */

const NONCE = 'Z3dpY3N0cmljdGR5bmFtaWM='; // 24 base64 characters: 16 bytes
const NONCED = STRICT.replace("script-src 'self' 'wasm-unsafe-eval'", `script-src 'nonce-${NONCE}' 'strict-dynamic' 'wasm-unsafe-eval'`);
const TT_REQUIRED = `${STRICT}; require-trusted-types-for 'script'; trusted-types khan-worker`;
const rec = (csp, role = 'compute-document', options = {}) => [...new Set(lintCspForWasmRealm(csp, {role, ...options}).recommendations.map(item => item.code))].sort();

test('a strict-dynamic compute realm satisfies script admission with a nonce or a hash instead of self', () => {
  for (const role of ['compute-document', 'compute-worker']) {
    const policy = role === 'compute-document' ? NONCED : WORKER.replace("script-src 'self' 'wasm-unsafe-eval'", `script-src 'nonce-${NONCE}' 'strict-dynamic' 'wasm-unsafe-eval'`);
    assert.deepEqual(codes(policy, role), [], `${role}: nonce + strict-dynamic without self lints clean`);
    assert.deepEqual(rec(policy, role), [], `${role} recommendations`);
  }
  assert.deepEqual(codes(STRICT.replace("'self' 'wasm-unsafe-eval'", "'sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=' 'strict-dynamic' 'wasm-unsafe-eval'"), 'compute-document'), [], 'a hash source also admits under strict-dynamic');
  assert.deepEqual(codes(STRICT.replace("'self' 'wasm-unsafe-eval'", `'self' 'nonce-${NONCE}' 'strict-dynamic' 'wasm-unsafe-eval'`), 'compute-document'), [], 'self may stay beside strict-dynamic and a nonce; it is ignored');
  assert.deepEqual(codes(NONCED.replace(NONCE, NONCE_PLACEHOLDER), 'compute-document'), [], 'the {{nonce}} template stands for a strong per-response nonce');
  // the realm still needs wasm-unsafe-eval and may never carry unsafe-eval
  mutant({what: 'nonce realm without wasm-unsafe-eval', role: 'compute-document', control: NONCED, mutated: NONCED.replace(" 'wasm-unsafe-eval'", ''), code: 'CSP_WASM_UNSAFE_EVAL_MISSING'});
  mutant({what: 'nonce realm with unsafe-eval', role: 'compute-document', control: NONCED, mutated: NONCED.replace("'strict-dynamic'", "'strict-dynamic' 'unsafe-eval'"), code: 'CSP_UNSAFE_EVAL'});
});

test("'strict-dynamic' without a nonce or hash, and a nonce without strict-dynamic or self, are violations", () => {
  mutant({what: 'strict-dynamic alone', role: 'compute-document', control: NONCED, mutated: NONCED.replace(` 'nonce-${NONCE}'`, ''), code: 'CSP_STRICT_DYNAMIC_NO_NONCE_OR_HASH'});
  mutant({what: 'strict-dynamic beside self but no nonce or hash', role: 'compute-document', control: STRICT, mutated: STRICT.replace("'self' 'wasm", "'self' 'strict-dynamic' 'wasm"), code: 'CSP_STRICT_DYNAMIC_NO_NONCE_OR_HASH'});
  assert.ok(codes("default-src 'none'; script-src 'strict-dynamic'; worker-src 'none'; frame-ancestors 'none'", 'landing').includes('CSP_STRICT_DYNAMIC_NO_NONCE_OR_HASH'), 'the rule holds for the landing role too');
  // nonce only: no self, no strict-dynamic: the scripts the nonce does not cover (an imported module) are refused, so the realm lacks script admission
  mutant({what: 'nonce without self or strict-dynamic', role: 'compute-document', control: NONCED, mutated: NONCED.replace(" 'strict-dynamic'", ''), code: 'CSP_SCRIPT_SRC_NO_SELF'});
  assert.deepEqual(codes(NONCED.replace(" 'strict-dynamic'", " 'self'"), 'compute-document'), [], 'nonce plus self is admitted, as before');
});

test('a nonce below 128 bits is weak; the boundary is 22 base64 characters before padding', () => {
  const withNonce = value => STRICT.replace("script-src 'self'", `script-src 'self' 'nonce-${value}' 'strict-dynamic'`);
  assert.deepEqual(codes(withNonce('A'.repeat(22)), 'compute-document'), [], '22 characters is exactly 128 bits');
  assert.deepEqual(codes(withNonce(`${'A'.repeat(22)}==`), 'compute-document'), [], 'padding does not count');
  assert.deepEqual(codes(withNonce('A'.repeat(21)), 'compute-document'), ['CSP_NONCE_WEAK'], '21 characters is 126 bits');
  assert.deepEqual(codes(withNonce('abc'), 'compute-document'), ['CSP_NONCE_WEAK']);
  assert.deepEqual(codes(withNonce(`${'A'.repeat(21)}==`), 'compute-document'), ['CSP_NONCE_WEAK'], 'padding cannot make a short nonce strong');
  assert.deepEqual(codes(withNonce(`${'A'.repeat(21)}!`), 'compute-document'), ['CSP_NONCE_WEAK'], 'not base64');
  assert.equal(newNonce().length, 24);
  assert.deepEqual(codes(withNonce(newNonce()), 'compute-document'), [], 'a generated nonce is strong');
  assert.notEqual(newNonce(), newNonce());
});

test("'unsafe-inline' beside a nonce or hash is a recommendation, and only then", () => {
  const inline = NONCED.replace("'strict-dynamic'", "'strict-dynamic' 'unsafe-inline'");
  assert.equal(lintCspForWasmRealm(inline, {role: 'compute-document'}).ok, true);
  assert.deepEqual(rec(inline), ['CSP_UNSAFE_INLINE_WITH_NONCE']);
  assert.deepEqual(rec(NONCED), [], 'control');
  assert.deepEqual(rec(STRICT.replace("'self' 'wasm", "'self' 'unsafe-inline' 'wasm")), [], "without a nonce 'unsafe-inline' is not this recommendation");
});

test('Trusted Types: required for the role, wildcard names, allow-duplicates and a no-effect trusted-types directive', () => {
  const required = {role: 'compute-document', requireTrustedTypes: true};
  const tt = csp => lintCodes(lintCspForWasmRealm(csp, required));
  assert.deepEqual(codes(TT_REQUIRED, 'compute-document'), []);
  assert.deepEqual(tt(TT_REQUIRED), [], 'control');
  assert.deepEqual(tt(STRICT), ['CSP_TRUSTED_TYPES_REQUIRE_MISSING'], 'the role requires TT but the policy does not enforce it');
  assert.deepEqual(tt(TT_REQUIRED.replace('trusted-types khan-worker', 'trusted-types *')), ['CSP_TRUSTED_TYPES_WILDCARD']);
  assert.deepEqual(tt(TT_REQUIRED.replace('trusted-types khan-worker', "trusted-types khan-worker 'none'")), [], "a 'none' keyword is not a wildcard");
  // the policy requiring TT makes a wildcard a violation even when the role does not declare it
  assert.deepEqual(codes(TT_REQUIRED.replace('trusted-types khan-worker', 'trusted-types *'), 'compute-document'), ['CSP_TRUSTED_TYPES_WILDCARD']);
  // a wildcard that does not accompany the requirement constrains nothing, but only matters when TT is required for the role
  assert.deepEqual(codes(`${STRICT}; trusted-types *`, 'compute-document'), []);
  assert.deepEqual(tt(`${STRICT}; trusted-types *`), ['CSP_TRUSTED_TYPES_REQUIRE_MISSING', 'CSP_TRUSTED_TYPES_WILDCARD']);
  assert.deepEqual(rec(TT_REQUIRED.replace('khan-worker', "khan-worker 'allow-duplicates'")), ['CSP_TRUSTED_TYPES_ALLOW_DUPLICATES']);
  assert.deepEqual(rec(TT_REQUIRED), [], 'control: no recommendation');
  assert.deepEqual(rec(`${STRICT}; trusted-types khan-worker`), ['CSP_TRUSTED_TYPES_NO_EFFECT'], 'trusted-types without require-trusted-types-for has no effect');
  assert.deepEqual(rec(`${STRICT}; require-trusted-types-for 'script'`), [], 'requiring TT with no trusted-types directive is not this recommendation');
  // several enforced policies: the requirement in one policy is enough, a wildcard in another is judged on its own policy
  assert.deepEqual(lintCodes(lintCspForWasmRealm([STRICT, "require-trusted-types-for 'script'; trusted-types khan-worker"], required)), []);
  assert.deepEqual(lintCodes(lintCspForWasmRealm([STRICT, "require-trusted-types-for 'script'; trusted-types *"], required)), ['CSP_TRUSTED_TYPES_WILDCARD']);
  // lintPolicy reads the declared role flag
  const fixture = {headers: {document: {'content-security-policy': STRICT}}, lint: {document: {role: 'compute-document', require_trusted_types: true}}};
  assert.deepEqual(lintPolicy(fixture).document.codes, ['CSP_TRUSTED_TYPES_REQUIRE_MISSING']);
  assert.deepEqual(lintPolicy({...fixture, lint: {document: {role: 'compute-document'}}}).document.codes, []);
});

test('a Report-Only header is never enforced: a report-only-only policy is CSP_MISSING and Report-Only cannot grant wasm-unsafe-eval', () => {
  const reportOnlyOnly = {headers: {document: {'content-security-policy-report-only': STRICT, 'x-content-type-options': 'nosniff'}}, lint: {document: {role: 'compute-document'}}};
  const alone = lintPolicy(reportOnlyOnly).document;
  assert.equal(alone.ok, false);
  assert.deepEqual(alone.codes, ['CSP_MISSING']);
  const control = lintPolicy({...reportOnlyOnly, headers: {document: {'content-security-policy': STRICT}}}).document;
  assert.deepEqual(control.codes, [], 'control: the same text as an enforced header lints clean');
  // enforced lacking wasm-unsafe-eval + a Report-Only that grants it: the grant is not counted
  const enforcedLacking = STRICT.replace(" 'wasm-unsafe-eval'", '');
  const mixed = lintPolicy({headers: {document: {'content-security-policy': enforcedLacking, 'content-security-policy-report-only': STRICT}}, lint: {document: {role: 'compute-document'}}}).document;
  assert.deepEqual(mixed.codes, ['CSP_WASM_UNSAFE_EVAL_MISSING']);
  // header-name case does not matter for the enforced header and never promotes Report-Only
  assert.deepEqual(lintPolicy({headers: {document: {'Content-Security-Policy': STRICT}}, lint: {document: {role: 'compute-document'}}}).document.codes, []);
  assert.deepEqual(lintPolicy({headers: {document: {'Content-Security-Policy-Report-Only': STRICT}}, lint: {document: {role: 'compute-document'}}}).document.codes, ['CSP_MISSING']);
  // and a weaker variant cannot borrow the Report-Only grant to satisfy a required policy
  const result = weakensRequired({document: {'content-security-policy': STRICT}}, {document: {'content-security-policy': enforcedLacking, 'content-security-policy-report-only': STRICT}});
  assert.deepEqual(weakensCodes(result), ['CSP_WEAKENS_TOKEN_DROPPED']);
  assert.deepEqual(weakensCodes(weakensRequired({document: {'content-security-policy': STRICT}}, {document: {'content-security-policy-report-only': STRICT}})), ['CSP_WEAKENS_CSP_MISSING']);
});

test('weakensRequired reports each enforced token a variant drops or loosens, per header set', () => {
  const required = {document: {'content-security-policy': STRICT, 'x-content-type-options': 'nosniff'}, worker: {'content-security-policy': WORKER}, assets: {'x-content-type-options': 'nosniff'}};
  const observed = (document = STRICT, worker = WORKER) => ({document: {'content-security-policy': document}, worker: {'content-security-policy': worker}, assets: {}});
  const findings = (document, worker) => weakensRequired(required, observed(document, worker));
  const key = result => result.findings.map(item => `${item.set}:${item.code}:${item.directive}:${item.token}`).sort();
  // negative cases: variants that add only tightening or reporting do not weaken
  assert.deepEqual(findings().findings, [], 'identical set');
  assert.equal(findings().ok, true);
  assert.deepEqual(findings(`${STRICT}; require-trusted-types-for 'script'; trusted-types khan-worker; report-uri /r`).findings, [], 'extra tightening and reporting directives');
  assert.deepEqual(findings(NONCED).findings, [], "'self' swapped for 'strict-dynamic' plus a nonce is not a drop");
  assert.deepEqual(findings(NONCED.replace(NONCE, NONCE_PLACEHOLDER)).findings, []);
  assert.deepEqual(findings(STRICT.replace("script-src 'self'", "script-src 'self' 'nonce-AAAAAAAAAAAAAAAAAAAAAA'")).findings, [], 'adding a nonce never loosens');
  assert.deepEqual(weakensRequired({document: {'content-security-policy': STRICT}}, {document: {'content-security-policy': [STRICT, "object-src 'none'"]}}).findings, [], 'a second enforced policy only tightens');
  assert.deepEqual(weakensRequired({}, observed()).findings, [], 'nothing required, nothing weakened');
  assert.deepEqual(weakensRequired({document: {}}, {document: {}}).findings, [], 'a required set without an enforced CSP requires none');
  // positive cases: each mutant reports its own finding
  assert.deepEqual(key(findings(STRICT.replace(" 'wasm-unsafe-eval'", ''))), ["document:CSP_WEAKENS_TOKEN_DROPPED:script-src:'wasm-unsafe-eval'"]);
  assert.equal(findings(STRICT.replace(" 'wasm-unsafe-eval'", '')).findings[0].loosens, false);
  assert.deepEqual(key(findings(STRICT, WORKER.replace(" 'wasm-unsafe-eval'", ''))), ["worker:CSP_WEAKENS_TOKEN_DROPPED:script-src:'wasm-unsafe-eval'"], 'the Worker response set is judged on its own');
  assert.deepEqual(key(findings(STRICT.replace(" 'wasm-unsafe-eval'", " 'unsafe-eval' 'wasm-unsafe-eval'"))), ["document:CSP_WEAKENS_TOKEN_ADDED:script-src:'unsafe-eval'"]);
  assert.deepEqual(key(findings(STRICT.replace("script-src 'self'", "script-src 'self' https://cdn.example"))), ['document:CSP_WEAKENS_TOKEN_ADDED:script-src:https://cdn.example']);
  assert.deepEqual(key(findings(STRICT.replace("script-src 'self'", "script-src 'self' 'unsafe-inline'"))), ["document:CSP_WEAKENS_TOKEN_ADDED:script-src:'unsafe-inline'"]);
  assert.deepEqual(key(findings(STRICT.replace("worker-src 'self'", "worker-src 'self' blob:"))), ['document:CSP_WEAKENS_TOKEN_ADDED:worker-src:blob:']);
  assert.deepEqual(key(findings(STRICT.replace("frame-ancestors 'none'", "frame-ancestors 'self'"))), ["document:CSP_WEAKENS_TOKEN_ADDED:frame-ancestors:'self'", "document:CSP_WEAKENS_TOKEN_DROPPED:frame-ancestors:'none'"]);
  assert.deepEqual(findings(STRICT.replace("; object-src 'none'", '')).findings, [], "object-src falls back to default-src 'none', which is as tight");
  assert.deepEqual(key(findings(STRICT.replace("; object-src 'none'", '').replace("default-src 'none'", "default-src 'self'"))), ["document:CSP_WEAKENS_TOKEN_ADDED:default-src:'self'", "document:CSP_WEAKENS_TOKEN_ADDED:object-src:'self'", "document:CSP_WEAKENS_TOKEN_DROPPED:default-src:'none'", "document:CSP_WEAKENS_TOKEN_DROPPED:object-src:'none'"], 'the fallback is judged as the browser resolves it');
  assert.deepEqual(key(findings(STRICT.replace("; frame-ancestors 'none'", ''))), ['document:CSP_WEAKENS_DIRECTIVE_DROPPED:frame-ancestors:null'], 'frame-ancestors has no fallback');
  assert.deepEqual(key(findings(STRICT.replace("default-src 'none'; ", ''))), ['document:CSP_WEAKENS_DIRECTIVE_DROPPED:default-src:null']);
  assert.deepEqual(key(findings(STRICT.replace("script-src 'self' 'wasm-unsafe-eval'", "script-src 'nonce-AAAAAAAAAAAAAAAAAAAAAA' 'wasm-unsafe-eval'"))), ["document:CSP_WEAKENS_TOKEN_DROPPED:script-src:'self'"], 'a nonce alone replaces nothing');
  // dropping the whole CSP of one set
  assert.deepEqual(weakensRequired(required, {document: {'content-security-policy': STRICT}, worker: {}}).findings.map(item => `${item.set}:${item.code}`), ['worker:CSP_WEAKENS_CSP_MISSING']);
  assert.deepEqual(weakensCodes(weakensRequired(required, {})), ['CSP_WEAKENS_CSP_MISSING']);
  // Trusted Types requirements are tokens too
  const ttRequired = {document: {'content-security-policy': TT_REQUIRED}};
  assert.deepEqual(weakensRequired(ttRequired, {document: {'content-security-policy': TT_REQUIRED}}).findings, []);
  assert.deepEqual(weakensRequired(ttRequired, {document: {'content-security-policy': STRICT}}).findings.map(item => `${item.code}:${item.directive}`).sort(), ['CSP_WEAKENS_DIRECTIVE_DROPPED:require-trusted-types-for', 'CSP_WEAKENS_DIRECTIVE_DROPPED:trusted-types']);
  assert.deepEqual(key(weakensRequired(ttRequired, {document: {'content-security-policy': TT_REQUIRED.replace('khan-worker', '*')}})), ['document:CSP_WEAKENS_TOKEN_ADDED:trusted-types:*', 'document:CSP_WEAKENS_TOKEN_DROPPED:trusted-types:khan-worker']);
  assert.deepEqual(key(weakensRequired(ttRequired, {document: {'content-security-policy': TT_REQUIRED.replace('khan-worker', 'khan-worker other')}})), ['document:CSP_WEAKENS_TOKEN_ADDED:trusted-types:other']);
  // several observed policies: one tight policy meets the requirement, an observed policy with the drop does not
  assert.deepEqual(weakensRequired({document: {'content-security-policy': STRICT}}, {document: {'content-security-policy': [STRICT.replace(" 'wasm-unsafe-eval'", ''), STRICT]}}).findings, []);
  assert.deepEqual(weakensRequired({document: {'content-security-policy': [STRICT, "script-src 'self'"]}}, {document: {'content-security-policy': STRICT}}).findings.map(item => item.code), ['CSP_WEAKENS_TOKEN_ADDED'], 'every required policy must be met');
});

test('placeholders: nonce and report endpoint are filled per response and templated back for comparison and hashing', () => {
  const declared = {'content-security-policy': `script-src 'nonce-${NONCE_PLACEHOLDER}' 'strict-dynamic'; report-uri ${REPORT_URI_PLACEHOLDER}`, 'reporting-endpoints': [`csp="${REPORT_URI_PLACEHOLDER}"`], 'x-content-type-options': 'nosniff'};
  const nonceA = newNonce();
  const nonceB = newNonce();
  const reportUri = 'http://127.0.0.1:4242/v/id/csp-report';
  const servedA = fillPlaceholders(declared, {nonce: nonceA, report_uri: reportUri});
  const servedB = fillPlaceholders(declared, {nonce: nonceB, report_uri: reportUri});
  assert.ok(servedA['content-security-policy'].includes(`'nonce-${nonceA}'`) && servedA['content-security-policy'].includes(reportUri));
  assert.notDeepEqual(servedA, servedB, 'two responses carry different nonces');
  assert.deepEqual(nonceValues(servedA), [nonceA]);
  assert.deepEqual(nonceValues({'x-a': 'none'}), []);
  for (const served of [servedA, servedB]) assert.deepEqual(compareHeaders(declared, templateBack(served, {report_uri: reportUri})), [], 'a served set equals the template after normalisation');
  assert.ok(compareHeaders(declared, servedA).length > 0, 'control: without normalising the served set differs from the template');
  // a served set that changed anything other than the nonce and endpoint still differs
  const tampered = {...servedA, 'content-security-policy': servedA['content-security-policy'].replace("'strict-dynamic'", '')};
  assert.ok(compareHeaders(declared, templateBack(tampered, {report_uri: reportUri})).length > 0);
  assert.throws(() => fillPlaceholders(declared, {report_uri: reportUri}), /no nonce was supplied/);
  assert.throws(() => fillPlaceholders(declared, {nonce: nonceA}), /no report endpoint was supplied/);
  assert.deepEqual(fillPlaceholders({a: 'plain'}, {}), {a: 'plain'});
  // the hash is over the template; the same normalisation of two nonced responses hashes equal
  const base = {scenario: 'compute', serving: {dist_origin: 'same', media_types: {}}};
  const sets = ['document'];
  const hashA = servedHashOverSets(base, {document: templateBack(servedA, {report_uri: reportUri})}, sets);
  assert.equal(hashA, servedHashOverSets(base, {document: templateBack(servedB, {report_uri: reportUri})}, sets));
  assert.equal(hashA, servedHashOverSets(base, {document: declared}, sets));
  assert.notEqual(hashA, servedHashOverSets(base, {document: tampered}, sets));
  assert.equal(policyHash({...base, headers: {document: declared}}), policyHash({...base, headers: {document: declared}, expect: {x: 1}}));
});

/* ---------- package policy ---------- */

const GRANTED = {approved_authorities: ['output.print']};
const realDist = (name = 'a') => {
  const distsRoot = qualificationDists();
  const manifestPath = join(distsRoot, name, 'khan.web.json');
  assert.ok(existsSync(manifestPath), `real web-dist ${manifestPath} is absent`);
  const root = join(distsRoot, name);
  const walk = (directory, prefix = '') => readdirSync(directory, {withFileTypes: true}).flatMap(entry => entry.isDirectory() ? walk(join(directory, entry.name), `${prefix}${entry.name}/`) : [`${prefix}${entry.name}`]);
  return {manifest: JSON.parse(readFileSync(manifestPath, 'utf8')), files: walk(root).filter(path => path !== 'khan.web.json')};
};
const clone = value => JSON.parse(JSON.stringify(value));

test('the real web-dist passes the package policy and the check rejects each mutant of it', () => {
  const {manifest, files} = realDist('a');
  assert.ok(manifest.files.length >= 20, 'a real dist lists its module graph');
  const control = checkPackagePolicy(manifest, {grantedPolicy: GRANTED, actualFiles: files});
  assert.deepEqual(control.violations, []);
  assert.equal(control.ok, true);
  const expectViolation = (mutated, code, options = {}) => {
    const result = checkPackagePolicy(mutated, {grantedPolicy: GRANTED, ...options});
    assert.ok(packageCodes(result).includes(code), `expected ${code}, got ${JSON.stringify(result.violations)}`);
    assert.equal(result.ok, false);
  };
  const wasm = manifest.files.findIndex(file => file.role === 'wasm');
  const loader = manifest.files.findIndex(file => file.role === 'loader');
  const worker = manifest.files.findIndex(file => file.role === 'worker');
  const mutate = fn => { const copy = clone(manifest); fn(copy); return copy; };
  // MIME per role
  for (const [index, wrong] of [[wasm, 'application/octet-stream'], [wasm, 'text/plain'], [loader, 'text/plain'], [worker, 'application/javascript'], [worker, 'text/html']]) {
    expectViolation(mutate(copy => { copy.files[index].media_type = wrong; }), 'PKG_MEDIA_TYPE');
  }
  // extension / role confusion
  expectViolation(mutate(copy => { copy.files[wasm].role = 'module'; copy.files[wasm].media_type = 'text/javascript'; }), 'PKG_EXTENSION_ROLE');
  expectViolation(mutate(copy => { copy.files[loader].role = 'bogus'; }), 'PKG_ROLE_UNKNOWN');
  // authority grants
  expectViolation(mutate(copy => { copy.authorities.granted = ['output.print', 'resource.host-buffers']; }), 'PKG_AUTHORITY_UNAPPROVED');
  expectViolation(mutate(copy => { copy.authorities.granted = ['fetch.get']; }), 'PKG_AUTHORITY_UNAPPROVED');
  expectViolation(mutate(copy => { copy.authorities.approved_imports = ['host_fs_read']; }), 'PKG_IMPORT_UNAPPROVED');
  expectViolation(mutate(copy => { copy.authorities.fetch = {origins: ['https://example.com']}; }), 'PKG_FETCH_ORIGIN_UNAPPROVED');
  // file-size ceiling: exactly at the ceiling passes, one byte over fails
  const sized = size => mutate(copy => { copy.files[wasm].size = size; });
  assert.equal(checkPackagePolicy(sized(MAX_PAYLOAD_FILE_BYTES), {grantedPolicy: GRANTED}).ok, true, 'control: exactly 25 MiB is allowed');
  expectViolation(sized(MAX_PAYLOAD_FILE_BYTES + 1), 'PKG_FILE_TOO_LARGE');
  expectViolation(sized(-1), 'PKG_MALFORMED');
  assert.equal(MAX_PAYLOAD_FILE_BYTES, 25 * 1024 * 1024);
  // compiler / VM payload by path or name
  for (const name of ['js/khan-compiler.0123456789ab.mjs', 'wasm/llvm.0123456789ab.wasm', 'wasm/mlir-opt.0123456789ab.wasm', 'js/quickjs.0123456789ab.mjs', 'wasm/khan-vm.0123456789ab.wasm', 'js/interpreter.0123456789ab.mjs', 'wasm/clang.0123456789ab.wasm']) {
    const extension = name.endsWith('.wasm') ? 'wasm' : 'mjs';
    expectViolation(mutate(copy => copy.files.push({path: name, role: extension === 'wasm' ? 'wasm' : 'module', media_type: extension === 'wasm' ? 'application/wasm' : 'text/javascript', size: 10, sha256: 'a'.repeat(64)})), 'PKG_PAYLOAD_EXCLUDED');
  }
  // unlisted and missing files
  expectViolation(manifest, 'PKG_UNLISTED_FILE', {actualFiles: [...files, 'js/extra.0123456789ab.mjs']});
  expectViolation(manifest, 'PKG_UNLISTED_FILE', {actualFiles: [...files, 'wasm/llvm-backend.0123456789ab.wasm']});
  expectViolation(manifest, 'PKG_MISSING_FILE', {actualFiles: files.slice(1)});
  expectViolation(mutate(copy => { copy.package.loader = 'js/loader.ffffffffffff.mjs'; }), 'PKG_UNLISTED_REFERENCE');
  expectViolation({}, 'PKG_MALFORMED');
});

test('payload tokens match whole path words only', () => {
  assert.equal(payloadToken('js/khan-compiler.0123456789ab.mjs'), 'compiler');
  assert.equal(payloadToken('wasm/add-a.mvp.de55bd2cc308.wasm'), undefined, 'control: a normal wasm name');
  assert.equal(payloadToken('wasm/add-a.simd128.5c092fe0dc5b.wasm'), undefined);
  assert.equal(payloadToken('js/loader.5390542de7c8.mjs'), undefined);
  assert.equal(payloadToken('js/vmware-note.0123456789ab.mjs'), undefined, 'vmware is not the vm token');
  assert.equal(payloadToken('wasm/khan.vm.0123456789ab.wasm'), 'vm');
  assert.throws(() => checkPackagePolicy({files: []}, {}), /grantedPolicy/);
});

test('every real dist in the qualification set passes the package policy', () => {
  const distsRoot = qualificationDists();
  const dists = JSON.parse(readFileSync(join(distsRoot, 'dists.json'), 'utf8'));
  assert.ok(dists.dists.length >= 4);
  for (const entry of dists.dists) {
    const {manifest, files} = realDist(entry.directory);
    assert.equal(sha256Hex(readFileSync(join(distsRoot, entry.directory, 'khan.web.json'))), entry.manifest_sha256);
    assert.deepEqual(checkPackagePolicy(manifest, {grantedPolicy: GRANTED, actualFiles: files}).violations, [], entry.name);
  }
});

/* ---------- committed policy files ---------- */

const policiesDirectory = new URL('../qualification/policies/', import.meta.url);
const policyFiles = readdirSync(policiesDirectory).filter(name => name.endsWith('.policy.json')).sort();
const policies = new Map(policyFiles.map(file => [file, JSON.parse(readFileSync(new URL(file, policiesDirectory), 'utf8'))]));

test('committed policy files are canonical, hashed in policies.sha256 and lint as they declare', () => {
  const sums = new Map(readFileSync(new URL('policies.sha256', policiesDirectory), 'utf8').trim().split('\n').map(line => { const [sum, name] = line.split(/\s+/); return [name, sum]; }));
  assert.deepEqual([...sums.keys()].sort(), policyFiles);
  assert.ok(policyFiles.length >= 30);
  for (const [file, policy] of policies) {
    assert.equal(`${policy.id}.policy.json`, file);
    assert.equal(sha256Hex(readFileSync(new URL(file, policiesDirectory))), sums.get(file), `${file} hash`);
    assert.equal(policyFileText(policy), readFileSync(new URL(file, policiesDirectory), 'utf8'), `${file} is canonical`);
    assert.equal(policyFileSha256(policy), sums.get(file));
    assert.ok(['compute', 'landing', 'embed'].includes(policy.scenario), file);
    assert.ok(policy.description && policy.expect && policy.headers.document, file);
    for (const [set, declared] of Object.entries(policy.lint ?? {})) {
      const result = lintPolicy(policy)[set];
      assert.equal(result.ok, declared.expect_ok, `${file}/${set} lint verdict`);
      assert.deepEqual(result.codes, declared.expect_codes, `${file}/${set} lint codes`);
    }
    // only the enforced header is judged: a Report-Only header is never linted as enforced
    assert.ok(!Object.keys(policy.headers.document).some(name => /^content-security-policy$/i.test(name) && /report-only/i.test(name)));
  }
});

test('policy fixtures cover the K028-AC04 matrix and the linter agrees with the ADR rules', () => {
  const ids = new Set(policies.values().map(policy => policy.id));
  for (const id of ['csp-strict-compute-document', 'csp-document-lacks-wasm-unsafe-eval', 'csp-unsafe-eval-with-wasm-unsafe-eval', 'csp-landing-document-worker-compiles', 'csp-document-compiles-worker-lacks', 'csp-worker-src-none',
    'mime-wasm-octet-stream', 'mime-wasm-text-plain', 'mime-wasm-missing', 'mime-loader-text-plain', 'mime-worker-text-plain', 'landing-no-wasm', 'embed-frame-ancestors-none-other-origin-parent', 'embed-frame-ancestors-self-same-origin-parent', 'embed-frame-ancestors-missing-other-origin-parent',
    'isolation-none', 'isolation-coop-same-origin-only', 'isolation-coep-require-corp-only', 'isolation-coop-coep-require-corp', 'isolation-coop-coep-credentialless', 'isolation-permissions-policy-cross-origin-isolated-none', 'xo-cors-ok', 'xo-no-cors', 'xo-coep-no-cors-no-corp']) assert.ok(ids.has(id), `missing fixture ${id}`);
  const strict = policies.get('csp-strict-compute-document.policy.json');
  assert.equal(strict.headers.document['content-security-policy'], STRICT);
  assert.equal(strict.headers.worker['content-security-policy'], WORKER);
  // the linter, not the engine, is the guard for unsafe-eval
  assert.equal(lintPolicy(policies.get('csp-unsafe-eval-with-wasm-unsafe-eval.policy.json')).document.ok, false);
  assert.equal(lintPolicy(policies.get('landing-with-wasm-unsafe-eval.policy.json')).document.ok, false);
  assert.equal(lintPolicy(policies.get('landing-no-wasm.policy.json')).document.ok, true);
  // distinct fixtures serve distinct header sets; `isolation-none` is by design the explicit no-COOP/COEP row of the matrix and serves the same set as the strict baseline
  const groups = new Map();
  for (const policy of policies.values()) groups.set(policyHash(policy), [...(groups.get(policyHash(policy)) ?? []), policy.id]);
  assert.deepEqual([...groups.values()].filter(group => group.length > 1).map(group => group.sort()), [['csp-strict-compute-document', 'isolation-none']]);
});

/* ---------- policy variant fixtures (P011-T04) ---------- */

const VARIANT_IDS = ['csp-nonce-strict-dynamic', 'csp-nonce-without-strict-dynamic', 'csp-report-only-worker-src-none', 'csp-report-only-worker-src-none-report-uri', 'csp-report-only-grants-wasm-enforced-lacks', 'csp-report-only-only-no-enforced',
  'csp-enforced-report-uri', 'csp-enforced-report-to', 'tt-required-no-policy', 'tt-policy-khan-worker', 'tt-policy-name-forbidden', 'tt-wildcard-policy-names'];
const variantPolicies = VARIANT_IDS.map(id => { const policy = policies.get(`${id}.policy.json`); assert.ok(policy, `missing variant fixture ${id}`); return policy; });

test('every variant fixture names the required policy it must not weaken and declares exactly the weakening the linter finds', () => {
  assert.equal(variantPolicies.length, 12);
  for (const policy of variantPolicies) {
    const required = policies.get(`${policy.required}.policy.json`);
    assert.ok(required, `${policy.id} requires ${policy.required}`);
    assert.notEqual(required.id, policy.id);
    const found = weakensRequired(required.headers, policy.headers);
    const codesBySet = {};
    for (const finding of found.findings) (codesBySet[finding.set] ??= new Set()).add(finding.code);
    const actual = Object.fromEntries(Object.entries(codesBySet).map(([set, list]) => [set, [...list].sort()]));
    assert.deepEqual(actual, policy.expect_weakens, `${policy.id} declared weakening against ${policy.required}`);
    assert.equal(found.ok, Object.keys(policy.expect_weakens).length === 0);
  }
  // the variants that must not weaken anything do not: nonce + strict-dynamic, Report-Only additions, report endpoints, Trusted Types requirements
  for (const id of ['csp-nonce-strict-dynamic', 'csp-report-only-worker-src-none', 'csp-report-only-worker-src-none-report-uri', 'csp-enforced-report-uri', 'csp-enforced-report-to', 'tt-required-no-policy', 'tt-policy-khan-worker']) {
    assert.deepEqual(policies.get(`${id}.policy.json`).expect_weakens, {}, id);
  }
  // the variants that do drop or loosen say so, with the codes the unit rules define
  assert.deepEqual(policies.get('csp-report-only-only-no-enforced.policy.json').expect_weakens, {document: ['CSP_WEAKENS_CSP_MISSING'], worker: ['CSP_WEAKENS_CSP_MISSING']});
  assert.deepEqual(policies.get('csp-report-only-grants-wasm-enforced-lacks.policy.json').expect_weakens, {document: ['CSP_WEAKENS_TOKEN_DROPPED'], worker: ['CSP_WEAKENS_TOKEN_DROPPED']});
  assert.deepEqual(policies.get('csp-nonce-without-strict-dynamic.policy.json').expect_weakens, {document: ['CSP_WEAKENS_TOKEN_DROPPED']});
  assert.deepEqual(policies.get('tt-wildcard-policy-names.policy.json').expect_weakens, {document: ['CSP_WEAKENS_TOKEN_ADDED', 'CSP_WEAKENS_TOKEN_DROPPED']});
});

test('variant fixtures serve placeholders, hash over the template, and lint as declared with their new codes', () => {
  const nonced = policies.get('csp-nonce-strict-dynamic.policy.json');
  assert.ok(nonced.headers.document['content-security-policy'].includes(`'nonce-${NONCE_PLACEHOLDER}'`));
  assert.deepEqual(lintPolicy(nonced).document.codes, [], 'the nonce template stands for a strong nonce');
  assert.ok(!JSON.stringify(nonced).includes(NONCE), 'no literal nonce is committed');
  assert.equal(policyHash(nonced), policyHash({...nonced, expect: {}, description: 'x', required: 'other', client: {trusted_types: {policy: 'y'}}, expect_weakens: {z: []}}), 'the hash is over the served template only');
  assert.deepEqual(lintPolicy(policies.get('csp-nonce-without-strict-dynamic.policy.json')).document.codes, ['CSP_SCRIPT_SRC_NO_SELF']);
  assert.deepEqual(lintPolicy(policies.get('csp-report-only-only-no-enforced.policy.json')).document.codes, ['CSP_MISSING']);
  assert.deepEqual(lintPolicy(policies.get('csp-report-only-grants-wasm-enforced-lacks.policy.json')).document.codes, ['CSP_WASM_UNSAFE_EVAL_MISSING']);
  assert.deepEqual(lintPolicy(policies.get('tt-wildcard-policy-names.policy.json')).document.codes, ['CSP_TRUSTED_TYPES_WILDCARD']);
  for (const id of ['tt-required-no-policy', 'tt-policy-khan-worker', 'tt-policy-name-forbidden']) assert.equal(lintPolicy(policies.get(`${id}.policy.json`)).document.ok, true, id);
  for (const id of ['tt-required-no-policy', 'tt-policy-khan-worker', 'tt-policy-name-forbidden', 'tt-wildcard-policy-names']) {
    const policy = policies.get(`${id}.policy.json`);
    assert.equal(policy.lint.document.require_trusted_types, true, `${id} declares that Trusted Types is required`);
    assert.ok(policy.client.trusted_types, `${id} measures Trusted Types in the page`);
    assert.match(policy.headers.document['content-security-policy'], /require-trusted-types-for 'script'/);
  }
  assert.equal(policies.get('tt-required-no-policy.policy.json').client.trusted_types.policy, null, 'no policy is offered to the scheduler');
  assert.equal(policies.get('tt-policy-khan-worker.policy.json').client.trusted_types.policy, 'khan-worker');
  assert.match(policies.get('tt-policy-name-forbidden.policy.json').headers.document['content-security-policy'], /trusted-types other(;|$)/);
  // report endpoint placeholders: report-uri (enforced and Report-Only) and report-to + Reporting-Endpoints
  assert.ok(policies.get('csp-enforced-report-uri.policy.json').headers.document['content-security-policy'].endsWith(`; report-uri ${REPORT_URI_PLACEHOLDER}`));
  assert.ok(policies.get('csp-report-only-worker-src-none-report-uri.policy.json').headers.document['content-security-policy-report-only'].endsWith(`; report-uri ${REPORT_URI_PLACEHOLDER}`));
  const reportTo = policies.get('csp-enforced-report-to.policy.json').headers.document;
  assert.match(reportTo['content-security-policy'], /report-to csp-endpoint/);
  assert.equal(reportTo['reporting-endpoints'], `csp-endpoint="${REPORT_URI_PLACEHOLDER}"`);
  assert.ok(!/report-uri/.test(reportTo['content-security-policy']), 'report-to is measured on its own');
  // no header set repeats a header name in another case, so a Report-Only header can never shadow an enforced one
  for (const policy of variantPolicies) for (const set of Object.values(policy.headers)) {
    const names = Object.keys(set).map(name => name.toLowerCase());
    assert.equal(names.length, new Set(names).size);
  }
  const expectKeys = new Set(variantPolicies.flatMap(policy => Object.keys(policy.expect)));
  for (const key of ['nonce.script_matches_navigation_header', 'nonce.distinct_per_response', 'report.delivered', 'report.format', 'report.dispositions', 'tt.supported', 'tt.policy_created', 'tt.plain_worker']) assert.ok(expectKeys.has(key), `an expectation reads ${key}`);
});

/* ---------- retained receipts ---------- */

test('retained web-policy engine receipts are consistent and claim nothing', () => {
  const directory = new URL('../../evidence/web/policy/', import.meta.url);
  const index = JSON.parse(readFileSync(new URL('index.json', directory), 'utf8'));
  assert.equal(index.kind, 'khan-browser-web-policy-index');
  assert.equal(index.qualification, 'not-qualified');
  assert.equal(index.publication_authorized, false);
  const files = readdirSync(directory).filter(name => name.endsWith('.json') && name !== 'index.json').sort();
  assert.deepEqual(index.receipts.map(entry => entry.file).sort(), files);
  assert.deepEqual(index.policies.map(entry => entry.id), [...policies.values()].map(policy => policy.id), 'the index lists the policies in policy-file name order');
  const sumsFile = sha256Hex(readFileSync(new URL('policies.sha256', policiesDirectory)));
  assert.equal(index.policies_sha256_file_sha256, sumsFile, 'the receipts were produced from the committed policy set');
  for (const entry of index.policies) {
    const policy = policies.get(`${entry.id}.policy.json`);
    assert.equal(entry.policy_hash, policyHash(policy));
    assert.equal(entry.file_sha256, policyFileSha256(policy));
  }
  const compilerSha = index.compiler_sha256;
  assert.match(compilerSha, /^[0-9a-f]{64}$/);
  let measured = 0;
  let variantRows = 0;
  let unmeasured = 0;
  const diverging = [];
  for (const entry of index.receipts) {
    const receipt = JSON.parse(readFileSync(new URL(entry.file, directory), 'utf8'));
    assert.equal(receipt.kind, 'khan-browser-web-policy-receipt');
    assert.equal(receipt.qualification, 'not-qualified');
    assert.equal(receipt.publication_authorized, false);
    assert.equal(receipt.status, entry.status);
    assert.equal(receipt.profile_id, entry.profile_id);
    assert.equal(receipt.inputs.compiler_sha256, compilerSha);
    assert.equal(receipt.inputs.dist.manifest_sha256, index.dist.manifest_sha256);
    assert.equal(receipt.inputs.dist.build_id, index.dist.build_id);
    assert.equal(receipt.inputs.policies_sha256_file_sha256, sumsFile);
    assert.ok(!JSON.stringify(receipt).includes('/tmp/'), `${entry.file} leaks a /tmp path`);
    if (receipt.status === 'unmeasured') {
      unmeasured++;
      assert.ok(receipt.reason, `${entry.file} unmeasured without a reason`);
      assert.deepEqual(receipt.variants, []);
      assert.equal(receipt.counts, undefined, 'no counts, hence no pass, for an unmeasured engine');
      assert.ok(index.unmeasured_gates.some(gate => gate.id === receipt.profile_id && gate.kind === 'installed-but-not-runnable'), `${entry.file} is listed as an unmeasured gate`);
      continue;
    }
    measured++;
    assert.ok(receipt.engine.user_agent, `${entry.file} records the user agent`);
    assert.equal(receipt.variants.length, policies.size);
    const counts = {variants: policies.size, pass: 0, 'observed-divergence': 0, 'no-report': 0};
    for (const result of receipt.variants) {
      const policy = policies.get(`${result.id}.policy.json`);
      assert.ok(policy, `${entry.file}/${result.id}`);
      counts[result.status] = (counts[result.status] ?? 0) + 1;
      assert.equal(result.policy_hash, policyHash(policy));
      assert.equal(result.policy_file_sha256, policyFileSha256(policy));
      assert.deepEqual(result.lint, lintPolicy(policy));
      if (result.status === 'no-report') { assert.ok(result.reason); assert.equal(result.observed, undefined); continue; }
      assert.deepEqual(result.expected, policy.expect, `${entry.file}/${result.id} expectation is the fixture's`);
      const recomputed = evaluateExpectations(policy.expect, result.observed);
      assert.deepEqual(result.divergences, recomputed.divergences, `${entry.file}/${result.id} divergences recomputed from the observed values`);
      // headers: every response class the server sent equals the fixture's declared set; a mismatch can never be a pass
      for (const [cls, served] of Object.entries(result.headers_served)) {
        if (served.equals_policy === 'no-declared-set') continue;
        assert.equal(typeof served.equals_policy, 'boolean');
        if (cls === 'document') assert.deepEqual(compareHeaders(policy.headers.document, served.headers), [], `${entry.file}/${result.id} served document headers`);
        if (cls === 'worker') assert.deepEqual(compareHeaders(policy.headers.worker, served.headers), [], `${entry.file}/${result.id} served worker headers`);
      }
      assert.equal(result.served_headers_match_policy, result.served_header_mismatches.length === 0);
      for (const mismatch of result.served_header_mismatches) assert.ok(mismatch.differences.length || mismatch.distinct_header_sets > 1);
      const bound = result.served_policy;
      assert.ok(bound, `${entry.file}/${result.id} binds the served policy`);
      assert.equal(bound.policy_hash, policyHash(policy));
      assert.equal(bound.equal, bound.observed_hash !== null && bound.observed_hash === bound.declared_hash_of_observed_sets, 'the binding is hash equality over the observed sets');
      assert.ok(bound.observed_sets.includes('document'), 'the document response is always observed');
      assert.deepEqual([...bound.observed_sets, ...bound.unobserved_sets].sort(), Object.keys(policy.headers).sort(), 'every declared set is either observed or listed unobserved');
      if (bound.equal) assert.equal(result.served_headers_match_policy, true);
      const wantedStatus = result.served_header_mismatches.length || !bound.equal || recomputed.divergences.length ? 'observed-divergence' : 'pass';
      assert.equal(result.status, wantedStatus, `${entry.file}/${result.id} status follows from the evidence`);
      if (policy.required) {
        variantRows++;
        assert.ok(result.weakens, `${entry.file}/${result.id} reports weakening against ${policy.required}`);
        assert.deepEqual(result.weakens.declared.findings.length === 0, Object.keys(policy.expect_weakens).length === 0);
      }
      if (result.scenario === 'compute') {
        assert.ok(result.headers_served.document, 'the document response was served');
        for (const key of ['isolation.cross_origin_isolated', 'doc.raw_compile']) assert.ok(key in result.observed, `${entry.file}/${result.id} observed ${key}`);
      }
      assert.ok(Array.isArray(result.violations));
      if (result.status === 'observed-divergence') diverging.push(`${entry.file}/${result.id}`);
    }
    assert.deepEqual(receipt.counts, counts, `${entry.file} counts`);
    assert.equal(counts.pass + counts['observed-divergence'] + counts['no-report'], counts.variants);
    const wanted = counts['no-report'] === counts.variants ? 'unmeasured' : counts['no-report'] ? 'partially-measured' : counts['observed-divergence'] ? 'observed-with-divergences' : 'observed-all-passed';
    assert.equal(receipt.status, wanted);
    assert.deepEqual(entry.counts, receipt.counts);
  }
  assert.ok(measured >= 4, `at least four engines measured, got ${measured}`);
  assert.ok(unmeasured >= 1, 'the Playwright WebKit bundle is recorded unmeasured');
  assert.equal(measured + unmeasured, index.receipts.length);
  assert.equal(variantRows, 12 * measured, 'every measured engine has a row for each of the 12 policy variants');
  for (const id of ['production-cdn-and-cloudflare-headers', 'safari-macos', 'safari-ios-and-other-ios-browsers', 'chrome-android', 'windows-hosts', 'reporting-endpoints-https-and-production-collector', 'trusted-types-default-policy-and-other-sinks', 'csp-hash-source-and-unsafe-hashes-variants', 'third-party-embedding-adversary']) {
    assert.ok(index.unmeasured_gates.some(gate => gate.id === id), `unmeasured gate ${id}`);
  }
  assert.ok(Array.isArray(diverging));
});
