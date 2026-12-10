// Standalone browser diagnostics for explicitly approved synthetic loopback fixtures only.
// Runs in the document's actual main world. CDP evaluation does not test script-tag admission;
// Worker construction, Wasm compilation, fetch and securitypolicyviolation retain browser policy.
export async function probeBrowser(config) {
  for (const value of [location.href, config.wasmUrl, config.workerUrl, config.corsUrl].filter(Boolean)) {
    const url = new URL(value);
    if (url.protocol !== 'http:' || !['127.0.0.1','[::1]'].includes(url.hostname) || url.username || url.password || url.hash) {
      throw new Error('WD_TARGET_DENIED: browser diagnostics require credential-free synthetic loopback HTTP fixtures');
    }
  }
  const check = (status, code, detail) => ({status, code, detail});
  const violations = [];
  const policy = event => {if (violations.length < 16) violations.push({directive:event.effectiveDirective, disposition:event.disposition});};
  document.addEventListener('securitypolicyviolation', policy);
  const report = {crossOriginIsolated:globalThis.crossOriginIsolated === true, secureContext:isSecureContext,
    embedded:top !== self, checks:{}, violations};
  report.checks.isolation = globalThis.crossOriginIsolated
    ? check('passed','WD_ISOLATED','Shared memory isolation observed; this is not scheduler qualification.')
    : check('missing','WD_NOT_ISOLATED','Use declared message-passing fallback; inspect COOP, COEP and embedding permissions.');
  const fetchProbe = async url => {
    const response = await fetch(url, {mode:'cors', credentials:'omit', cache:'no-store', redirect:'error', signal:AbortSignal.timeout(3000)});
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    return response;
  };
  try {
    const response = await fetchProbe(config.wasmUrl);
    const header = response.headers.get('content-type')?.trim().toLowerCase();
    const mime = header?.split(';')[0].trim();
    const parameterized = mime === 'application/wasm' && header !== 'application/wasm';
    report.checks.mime = header === 'application/wasm' ? check('passed','WD_WASM_MIME','application/wasm observed')
      : parameterized ? check('missing','WD_WASM_MIME_PARAMETERS','Content-Type carries parameters; the browser streaming-compilation outcome is reported under wasm. Serve exactly application/wasm.')
      : check('blocked','WD_WASM_MIME','Serve the Wasm probe as application/wasm; streaming compilation does not use a byte-buffer fallback.');
    if (mime === 'application/wasm') {
      const instance = await WebAssembly.instantiateStreaming(response, {});
      if (instance.instance.exports.answer() !== 42) throw new Error('probe export did not return 42');
      report.checks.wasm = check('passed','WD_WASM_EXECUTED','Document instantiated and executed answer() = 42.');
    } else report.checks.wasm = check('blocked','WD_WASM_MIME','Streaming Wasm execution blocked by MIME.');
  } catch (error) {
    report.checks.mime ??= check('unmeasured','WD_WASM_FETCH','Wasm response unavailable; inspect network and connect-src.');
    report.checks.wasm = check('blocked', report.checks.mime.code === 'WD_WASM_MIME_PARAMETERS' ? 'WD_WASM_MIME_PARAMETERS' : error.name === 'CompileError' ? 'WD_WASM_CSP_OR_COMPILE' : 'WD_WASM_FAILED',
      'Wasm execution failed; inspect effective script-src wasm-unsafe-eval, response bytes, exact Content-Type and network.');
  }
  // Trusted Types: `typeof trustedTypes` is always observed. When the document's enforced CSP requires it for scripts (`config.trustedTypes.required`, derived by
  // the launcher from the response header, never asserted by the caller) the probe also tries a plain-URL Worker and, if `trusted-types` allows a name, a TrustedScriptURL path.
  const trusted = config.trustedTypes;
  const ttSupported = typeof trustedTypes !== 'undefined' && typeof trustedTypes?.createPolicy === 'function';
  report.trustedTypes = {supported:ttSupported, required:trusted?.required === true};
  let workerScriptUrl = config.workerUrl;
  if (trusted?.required) {
    const tt = report.trustedTypes;
    Object.assign(tt, {plainWorker:'unmeasured', policyName:trusted.policyName ?? null, policyCreated:null});
    if (ttSupported) {
      try {const plain = new Worker(config.workerUrl, {type:'module', name:'khan-web-doctor-plain'}); plain.terminate(); tt.plainWorker = 'allowed';}
      catch (error) {tt.plainWorker = 'refused'; tt.plainWorkerError = error.name;}
      if (tt.policyName) {
        try {
          const policy = trustedTypes.createPolicy(tt.policyName, {createScriptURL:value => {
            if (new URL(value, location.href).origin !== location.origin) throw new TypeError('cross-origin Worker script URL denied');
            return value;
          }});
          tt.policyCreated = true;
          workerScriptUrl = policy.createScriptURL(config.workerUrl);
        } catch (error) {tt.policyCreated = false; tt.policyError = error.name;}
      }
    }
  }
  report.checks.worker = await new Promise(resolve => {
    let worker; let settled = false;
    const finish = value => {if (settled) return; settled = true; clearTimeout(timer); worker?.terminate(); resolve(value);};
    const timer = setTimeout(() => finish(check('blocked','WD_WORKER_TIMEOUT','Worker did not execute and reply within 3 seconds.')),3000);
    try {
      worker = new Worker(workerScriptUrl, {type:'module', name:'khan-web-doctor'});
      worker.onerror = event => {event.preventDefault(); finish(check('blocked','WD_WORKER_LOAD','Inspect worker-src, module MIME, Worker response CSP and network.'));};
      worker.onmessage = event => {
        if (event.data?.nonce !== 'khan-doctor-v1') return;
        finish(event.data.answer === 42 ? check('passed','WD_WORKER_EXECUTED','Module Worker instantiated and executed Wasm answer() = 42.')
          : check('blocked','WD_WORKER_WASM','Worker ran but Wasm failed; inspect Worker response CSP and Wasm MIME.'));
      };
      worker.postMessage({nonce:'khan-doctor-v1', wasmUrl:config.wasmUrl});
    } catch {
      finish(check('blocked','WD_WORKER_DENIED','Worker constructor denied; inspect worker-src and frame sandbox allow-scripts/allow-same-origin.'));
    }
  });
  if (config.corsUrl) {
    try {await fetchProbe(config.corsUrl); report.checks.cors = check('passed','WD_CORS_ALLOWED','Credential-free cross-origin fetch succeeded.');}
    catch {report.checks.cors = check('blocked','WD_CORS_BLOCKED','Inspect connect-src, Access-Control-Allow-Origin, COEP/CORP and response status; no policy was changed.');}
  } else report.checks.cors = check('unmeasured','WD_CORS_UNMEASURED','Supply --cors-url on a second loopback origin.');
  // Allow policy events queued by failed operations to reach the document.
  await new Promise(resolve => setTimeout(resolve, 30));
  document.removeEventListener('securitypolicyviolation', policy);
  report.checks.csp = violations.some(v => v.disposition === 'enforce')
    ? check('blocked','WD_CSP_BLOCKED','Enforced CSP violation observed; inspect violations and the actual response policy.')
    : check('unmeasured','WD_CSP_NO_VIOLATION','No enforced violation observed; absence is not proof of a restrictive policy.');
  if (report.checks.wasm.status === 'blocked' && violations.some(v => v.disposition === 'enforce' && v.directive.startsWith('script-src'))) {
    report.checks.wasm = check('blocked','WD_WASM_CSP','Effective document CSP denied Wasm compilation; allow wasm-unsafe-eval only in the intended compute realm.');
  }
  if (report.checks.worker.status === 'blocked' && violations.some(v => v.disposition === 'enforce' && v.directive === 'worker-src')) {
    report.checks.worker = check('blocked','WD_WORKER_CSP','Effective worker-src denied the module Worker; preserve policy and review the declared scheduler fallback.');
  }
  if (trusted?.required) {
    const tt = report.trustedTypes;
    tt.plainWorkerViolation = violations.some(v => v.disposition === 'enforce' && v.directive === 'require-trusted-types-for');
    tt.policyViolation = violations.some(v => v.disposition === 'enforce' && v.directive === 'trusted-types');
    if (report.checks.worker.status === 'blocked' && tt.plainWorkerViolation && !tt.policyCreated) {
      report.checks.worker = check('blocked','WD_WORKER_TRUSTED_TYPES',"Worker construction was refused by require-trusted-types-for 'script'; give the scheduler a Trusted Types policy (scriptUrlPolicy) that trusted-types allows.");
    }
    report.checks.trustedTypes = !ttSupported
      ? check('unmeasured','WD_TT_UNSUPPORTED','This engine has no Trusted Types, so require-trusted-types-for is not enforced and says nothing about Worker creation.')
      : tt.plainWorker === 'allowed' ? check('missing','WD_TT_NOT_ENFORCED',"require-trusted-types-for 'script' is served but a plain-URL Worker was constructed; inspect the CSP the browser applied.")
      : tt.policyCreated === true && report.checks.worker.status === 'passed'
        ? check('passed','WD_TT_POLICY_WORKER_EXECUTED','Plain-URL Worker refused; a TrustedScriptURL from a page-created policy ran the Worker.')
        : check('blocked','WD_TT_NO_POLICY_PATH', tt.policyName ? 'The policy named by trusted-types could not be created, or its Worker did not run.' : 'trusted-types allows no creatable policy name; Worker creation has no TrustedScriptURL path.');
  }
  return report;
}
