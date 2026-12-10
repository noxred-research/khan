import {DEFAULT_LIMITS, exceedsDefaults, limitProfile} from '/web/device-limits.mjs';

// Runs in a real browser page. Every WGSL shader the compiler emitted (final bytes, embedded in scenarios.json) must compile
// under the browser's own compiler on a device that was requested with NO limits, i.e. exactly the specification defaults,
// when the artifact's reflected limits are within those defaults. Raised-profile artifacts are compiled too and the
// observation is recorded. Tint's compilation info and pipeline creation, under validation error scopes, are the oracle.
const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
const rows = [];
const counts = {};
const record = (family, id, status, detail) => {
  rows.push({family, id, status, ...(detail ?? {})});
  counts[family] ??= {passed: 0, failed: 0};
  counts[family][status === 'passed' ? 'passed' : 'failed']++;
};

async function main() {
  const scenarios = await (await fetch('/scenarios.json')).json();
  if (!navigator.gpu) return {ran: false, reason: 'navigator.gpu is undefined', rows, counts};
  const adapter = await navigator.gpu.requestAdapter({powerPreference: 'high-performance'});
  if (!adapter) return {ran: false, reason: 'requestAdapter resolved null', rows, counts};
  const info = adapter.info ?? {};
  const adapterReport = {isFallbackAdapter: adapter.isFallbackAdapter === true || info.isFallbackAdapter === true, vendor: info.vendor ?? '', architecture: info.architecture ?? ''};
  const device = await adapter.requestDevice();
  const granted = {};
  for (const name of Object.keys(DEFAULT_LIMITS)) granted[name] = device.limits[name];
  const defaultsExact = Object.keys(DEFAULT_LIMITS).filter(name => granted[name] !== DEFAULT_LIMITS[name]);
  record('device', 'requested-without-limits-has-exactly-the-default-limits', defaultsExact.length === 0 ? 'passed' : 'failed', {differing: defaultsExact.map(name => ({name, granted: granted[name], default: DEFAULT_LIMITS[name]}))});
  device.addEventListener('uncapturederror', event => rows.push({family: 'uncaptured', id: 'uncapturederror', status: 'failed', message: event.error?.message}));
  for (const item of scenarios.items) {
    const profile = limitProfile(item.requiredLimits);
    try {
      device.pushErrorScope('validation');
      const module = device.createShaderModule({code: item.wgsl});
      const compilation = await module.getCompilationInfo();
      const errors = compilation.messages.filter(m => m.type === 'error').map(m => `${m.lineNum}:${m.linePos} ${m.message}`);
      let pipelineError = null;
      if (errors.length === 0) {
        try { await device.createComputePipelineAsync({layout: 'auto', compute: {module, entryPoint: item.entryPoint}}); } catch (error) { pipelineError = String(error?.message ?? error); }
      }
      const scoped = await device.popErrorScope();
      const ok = errors.length === 0 && pipelineError === null && !scoped;
      const detail = {profile, exceeds: exceedsDefaults(item.requiredLimits), bytes: item.wgsl.length, ...(ok ? {} : {errors, pipelineError, scoped: scoped?.message})};
      // A default-profile artifact must compile on the default device; a raised one is an observation.
      record(profile === 'default' ? 'default-limits-pipelines' : 'raised-profile-observation', item.id, profile === 'default' ? (ok ? 'passed' : 'failed') : 'passed', {...detail, compiledOnDefaultLimits: ok});
    } catch (error) { record('default-limits-pipelines', item.id, 'failed', {error: String(error?.stack ?? error)}); }
  }
  // A mutant control: one byte changed in the final bytes must be refused by the browser compiler.
  const victim = scenarios.items[0];
  device.pushErrorScope('validation');
  const bad = device.createShaderModule({code: victim.wgsl.replace('@compute', '@compte')});
  const badInfo = await bad.getCompilationInfo();
  await device.popErrorScope();
  record('mutant-control', 'one-token-mutation-refused', badInfo.messages.some(m => m.type === 'error') ? 'passed' : 'failed', {first: badInfo.messages[0]?.message});
  device.destroy();
  return {ran: true, adapter: adapterReport, granted, rows, counts};
}

try {
  const report = await main();
  await post({ok: true, page: {userAgent: navigator.userAgent, secureContext: globalThis.isSecureContext}, report});
} catch (error) {
  await post({ok: false, error: String(error?.stack ?? error), partial: {rows, counts}});
}
