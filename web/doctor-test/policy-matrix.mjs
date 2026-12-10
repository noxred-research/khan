// Expected deployment-policy outcomes per synthetic fixture mode. Every entry is checked against an
// actual Chromium run by policy.test.mjs; doctor.test.mjs only checks that no fixture mode is untested.
// `executed`/`skipped` are hand-counted independently of accountReport: executed counts every check
// that observed passed/blocked/missing/measured, skipped counts every `unmeasured` observation
// across the direct context, the embedded context, Worker policy headers and policy identity.
const baseline = {
  isolation: 'passed:WD_ISOLATED', mime: 'passed:WD_WASM_MIME', wasm: 'passed:WD_WASM_EXECUTED',
  worker: 'passed:WD_WORKER_EXECUTED', cors: 'passed:WD_CORS_ALLOWED', csp: 'unmeasured:WD_CSP_NO_VIOLATION',
  coop: 'passed:WD_COOP_HEADER', coep: 'passed:WD_COEP_HEADER',
};
const entry = (direct = {}, extra = {}) => ({
  isolated: true, direct: {...baseline, ...direct}, embedded: 'measured', executed: 16, skipped: 3, violations: [], ...extra,
});
const unisolated = {isolation: 'missing:WD_NOT_ISOLATED'};

export const policyMatrix = Object.freeze({
  isolated: entry(),
  plain: entry({...unisolated, coop: 'missing:WD_COOP_HEADER', coep: 'missing:WD_COEP_HEADER'}, {isolated: false}),
  'worker-denied': entry({worker: 'blocked:WD_WORKER_CSP', csp: 'blocked:WD_CSP_BLOCKED'}, {violations: ['worker-src:enforce']}),
  'wasm-denied': entry({wasm: 'blocked:WD_WASM_CSP', worker: 'blocked:WD_WORKER_WASM', csp: 'blocked:WD_CSP_BLOCKED'}, {executed: 18, skipped: 1, violations: ['script-src:enforce']}),
  'worker-wasm-denied': entry({worker: 'blocked:WD_WORKER_WASM'}),
  'bad-mime': entry({mime: 'blocked:WD_WASM_MIME', wasm: 'blocked:WD_WASM_MIME', worker: 'blocked:WD_WORKER_WASM'}),
  'embed-denied': entry({}, {embedded: 'blocked', executed: 8, skipped: 4}),
  'cors-denied': entry({cors: 'blocked:WD_CORS_BLOCKED'}),
  'worker-network-denied': entry(),
  'coep-credentialless': entry(),
  'coep-unsafe-none': entry({...unisolated, coep: 'missing:WD_COEP_HEADER'}, {isolated: false}),
  'coop-popups': entry({...unisolated, coop: 'missing:WD_COOP_HEADER'}, {isolated: false}),
  // Report-Only violations are observed but never an enforced denial; the check stays unmeasured.
  'report-only-csp': entry({}, {violations: ['worker-src:report']}),
  'worker-bad-mime': entry({worker: 'blocked:WD_WORKER_LOAD'}),
  // A 404 Wasm response leaves the MIME check unmeasured: there was no response MIME to observe.
  'wasm-missing': entry({mime: 'unmeasured:WD_WASM_FETCH', wasm: 'blocked:WD_WASM_FAILED', worker: 'blocked:WD_WORKER_WASM'}, {executed: 14, skipped: 5}),
  // Chromium rejects a parameterized Wasm Content-Type at streaming compilation.
  'wasm-mime-params': entry({mime: 'missing:WD_WASM_MIME_PARAMETERS', wasm: 'blocked:WD_WASM_MIME_PARAMETERS', worker: 'blocked:WD_WORKER_WASM'}),
  // P011-T04 variants. A per-response nonce with 'strict-dynamic' replaces 'self' in the document policy; the Worker response keeps 'self'.
  'nonce-strict-dynamic': entry(),
  // require-trusted-types-for 'script' with trusted-types 'none': no policy can be created, so Worker construction has no TrustedScriptURL path. The extra trustedTypes check is one more
  // executed observation per context (2 in all); the Worker response never reaches the server, so the Worker header set stays unobserved. Both Worker constructions are refused.
  'trusted-types-required': entry({worker: 'blocked:WD_WORKER_TRUSTED_TYPES', csp: 'blocked:WD_CSP_BLOCKED', trustedTypes: 'blocked:WD_TT_NO_POLICY_PATH'}, {executed: 18, skipped: 3, violations: ['require-trusted-types-for:enforce', 'require-trusted-types-for:enforce']}),
  // trusted-types khan-doctor-probe: the plain-URL Worker is refused, a page-created policy of that name yields a TrustedScriptURL and the Worker runs. csp is blocked by the refused plain Worker's
  // enforced violation, so one fewer unmeasured observation than the baseline per context (2) and one more executed trustedTypes check per context (2).
  'trusted-types-policy': entry({csp: 'blocked:WD_CSP_BLOCKED', trustedTypes: 'passed:WD_TT_POLICY_WORKER_EXECUTED'}, {executed: 20, skipped: 1, violations: ['require-trusted-types-for:enforce']}),
  // Enforced strict policy + Report-Only worker-src 'none' with report-uri to this fixture: the Worker still runs, the event has disposition report and reports are delivered to the endpoint.
  'report-only-endpoint': entry({}, {violations: ['worker-src:report']}),
});
