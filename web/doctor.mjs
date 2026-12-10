import {probeBrowser} from './doctor-browser.mjs';
import {spawn} from 'node:child_process';
import {createHash} from 'node:crypto';
import {mkdtemp, readFile, rm} from 'node:fs/promises';
import {createServer} from 'node:http';
import {tmpdir} from 'node:os';
import {join, isAbsolute, resolve as resolvePath} from 'node:path';
import {pathToFileURL} from 'node:url';

const LIMIT = 1024 * 1024;
const result = (status, code, detail) => ({status, code, detail});
const EXECUTED = new Set(['passed','blocked','missing','measured']);
/**
 * Count what a doctor report actually observed. `unmeasured` is the only skipped status; every
 * other known status means the browser performed the measurement (a blocked or missing result is
 * still an executed observation). Unknown statuses fail closed so a new code path cannot silently
 * vanish from the totals. This is accounting over observations, never qualification of a browser.
 */
export function accountReport(report) {
  const tally = () => ({executed:0,skipped:0,passed:0,blocked:0,missing:0,measured:0,unmeasured:0});
  const contexts = {direct:tally(),embedded:tally(),report:tally()};
  const skippedChecks = [];
  const add = (context,name,item) => {
    const status = item?.status;
    if (!EXECUTED.has(status) && status !== 'unmeasured') throw new Error(`WD_ACCOUNTING: unknown status for ${context}.${name}`);
    const bucket = contexts[context];
    bucket[status]++; bucket[status === 'unmeasured' ? 'skipped' : 'executed']++;
    if (status === 'unmeasured') skippedChecks.push({context,name,code:item.code ?? null});
  };
  for (const context of ['direct','embedded']) {
    const value = report?.[context];
    if (!value || typeof value !== 'object') throw new Error(`WD_ACCOUNTING: missing ${context} context`);
    // A context that never produced a document has no checks; the context outcome is then the observation.
    if (value.checks && typeof value.checks === 'object') {
      for (const [name,check] of Object.entries(value.checks)) add(context,name,check);
    } else add(context,'context',value);
    if (value.workerPolicy) add(context,'workerPolicy',value.workerPolicy);
  }
  add('report','policyIdentity',report.policyIdentity);
  const total = {};
  for (const key of Object.keys(contexts.direct)) total[key] = Object.values(contexts).reduce((sum,bucket) => sum + bucket[key],0);
  return {executed:total.executed,skipped:total.skipped,total:total.executed + total.skipped,
    vacuous:contexts.direct.executed === 0,statuses:{passed:total.passed,blocked:total.blocked,missing:total.missing,measured:total.measured,unmeasured:total.unmeasured},
    byContext:contexts,skippedChecks};
}
export function loopback(value) {
  const url = new URL(value);
  if (url.protocol !== 'http:' || !['127.0.0.1', '[::1]'].includes(url.hostname) || url.username || url.password || url.hash) {
    throw new Error('WD_TARGET_DENIED: use credential-free HTTP on literal 127.0.0.1 or [::1], without a fragment');
  }
  return url.href;
}

/*
 * Served-policy identity (ADR-K028-AC04, P011-T04). These helpers duplicate khan/web/web-policy.mjs on purpose: the Rust launcher embeds only this file
 * and doctor-browser.mjs, so nothing here can import it. doctor-test/served-policy.test.mjs pins every one of them to web-policy.mjs.
 */
const canonicalize = value => Array.isArray(value) ? value.map(canonicalize)
  : value && typeof value === 'object' ? Object.fromEntries(Object.keys(value).sort().map(key => [key,canonicalize(value[key])])) : value;
const sha256Hex = input => createHash('sha256').update(input).digest('hex');
const TRANSPORT_HEADERS = ['content-type','cache-control','date','connection','keep-alive','content-length','transfer-encoding'];
/** Lowercase names without transport framing; a repeated field arrives from CDP joined by newlines and compares as `Headers.get` joins it (", "). */
export const normalizeServed = headers => {
  const out = {};
  for (const [name,value] of Object.entries(headers ?? {})) {
    const key = name.toLowerCase();
    if (!TRANSPORT_HEADERS.includes(key)) out[key] = (Array.isArray(value) ? value : String(value).split('\n')).join(', ');
  }
  return Object.fromEntries(Object.keys(out).sort().map(key => [key,out[key]]));
};
const escapeRegex = text => text.replace(/[.*+?^${}()|[\]\\]/g,'\\$&');
const PLACEHOLDER_SOURCE = {nonce:String.raw`([A-Za-z0-9+/_-]+={0,2})`,report_uri:String.raw`(https?://(?:127\.0\.0\.1|\[::1\]):\d+/[^\s;,"']*)`};
/** A declared value may carry `{{nonce}}` (a per-response base64 value) and `{{report_uri}}` (a loopback endpoint URL). Returns whether `observed` is that template filled in. */
export function matchDeclared(declared,observed) {
  const pieces = declared.split(/(\{\{(?:nonce|report_uri)\}\})/);
  if (pieces.length === 1) return {equal:declared === observed,captures:[]};
  const names = [];
  const source = pieces.map(piece => {
    const name = /^\{\{(nonce|report_uri)\}\}$/.exec(piece)?.[1];
    if (!name) return escapeRegex(piece);
    names.push(name); return PLACEHOLDER_SOURCE[name];
  }).join('');
  const match = new RegExp(`^${source}$`).exec(observed);
  if (!match) return {equal:false,captures:[]};
  const captures = names.map((name,index) => ({name,value:match[index + 1]}));
  // One placeholder stands for one value everywhere it occurs in the header.
  const consistent = ['nonce','report_uri'].every(name => new Set(captures.filter(capture => capture.name === name).map(capture => capture.value)).size <= 1);
  return {equal:consistent,captures};
}
/** SHA-256 of the canonical JSON of the full declared served set: the fixture's `policyHash`. */
export const declaredPolicyHash = policy => sha256Hex(JSON.stringify(canonicalize({scenario:policy.scenario,serving:policy.serving,headers:policy.headers})));
const hashOverSets = (policy,headersBySet,names) => sha256Hex(JSON.stringify(canonicalize({scenario:policy.scenario,serving:policy.serving,
  headers:Object.fromEntries([...names].sort().map(name => [name,normalizeServed(headersBySet[name])]))})));
/**
 * Compare the header sets the browser ACTUALLY received (document, Worker script, Wasm asset responses captured over CDP) with a fixture's declared sets.
 * `servedResponses`: [{url,type,status,allHeaders}]. Returns {servedPolicy, identity}; `identity` is `passed` only when every declared set the diagnostic
 * requests was observed and equals the declared one (a per-response nonce and the report endpoint match their placeholders), `blocked` when any header differs
 * or a nonce is below 128 bits, and `unmeasured` when a declared set was never served to the diagnostic. Sets the diagnostic cannot request stay listed, not claimed.
 */
export function servedPolicyReport(policy,fileSha256,servedResponses,config) {
  const declaredSets = policy.headers ?? {};
  const scope = {document:response => response.url === config.url && response.type === 'Document',worker:response => response.url === config.workerUrl,assets:response => response.url === config.wasmUrl};
  const observedSets = {}; const counts = {}; const differences = []; const nonceChars = []; let ambiguous = false;
  for (const [set,belongs] of Object.entries(scope)) {
    if (!declaredSets[set]) continue;
    const mine = servedResponses.filter(belongs);
    counts[set] = mine.length;
    if (!mine.length) continue;
    const declared = normalizeServed(declaredSets[set]);
    const variants = new Map();
    for (const response of mine) {
      const observed = normalizeServed(response.allHeaders);
      const templated = {...observed};
      for (const name of new Set([...Object.keys(declared),...Object.keys(observed)])) {
        const want = declared[name]; const got = observed[name];
        if (want === undefined || got === undefined) { differences.push({set,header:name,declared:want ?? null,observed:got ?? null}); continue; }
        const {equal,captures} = matchDeclared(want,got);
        if (equal) {
          templated[name] = want;
          for (const capture of captures) if (capture.name === 'nonce') nonceChars.push(capture.value.replace(/=+$/,'').length);
        } else differences.push({set,header:name,declared:want,observed:got});
      }
      variants.set(JSON.stringify(templated),templated);
    }
    if (variants.size === 1) observedSets[set] = [...variants.values()][0]; else ambiguous = true;
  }
  const unique = [...new Map(differences.map(difference => [JSON.stringify(difference),difference])).values()];
  const names = Object.keys(observedSets).sort();
  const inScope = Object.keys(scope).filter(set => declaredSets[set]);
  const unobserved = inScope.filter(set => !counts[set]);
  const observedHash = !ambiguous && names.length ? hashOverSets(policy,observedSets,names) : null;
  const declaredHashOfObservedSets = hashOverSets(policy,declaredSets,names);
  const documentHeaders = normalizeServed(servedResponses.find(scope.document)?.allHeaders);
  const weakNonce = nonceChars.length > 0 && Math.min(...nonceChars) < 22;
  const equal = observedHash !== null && observedHash === declaredHashOfObservedSets && !unique.length;
  const identity = unique.length ? result('blocked','WD_POLICY_IDENTITY_DIFFERS',`The served ${[...new Set(unique.map(item => item.set))].join(', ')} header set differs from the declared policy in: ${[...new Set(unique.map(item => item.header))].join(', ')}.`)
    : weakNonce ? result('blocked','WD_POLICY_NONCE_WEAK','A served nonce is shorter than 128 bits (22 base64 characters).')
    : unobserved.length || !names.length ? result('unmeasured','WD_POLICY_IDENTITY_UNOBSERVED',`No ${unobserved.join(', ') || 'response'} for a declared header set reached the diagnostic, so equality to the declared policy is not attested.`)
    : result('passed','WD_POLICY_IDENTITY_MATCH',`Served ${names.join(', ')} header sets equal the declared policy ${policy.id ?? ''}.`.replace(' .','.'));
  return {identity,servedPolicy:{policyId:policy.id ?? null,policyFileSha256:fileSha256,declaredPolicyHash:declaredPolicyHash(policy),observedHash,declaredHashOfObservedSets,equal,
    observedSets:names,unobservedSets:unobserved,outOfScopeSets:Object.keys(declaredSets).filter(set => !scope[set]).sort(),responses:counts,differences:unique,
    nonce:nonceChars.length ? {responsesWithNonce:nonceChars.length,minimumChars:Math.min(...nonceChars),atLeast128Bits:!weakNonce} : null,
    documentCsp:{enforced:Boolean(documentHeaders['content-security-policy']),reportOnly:Boolean(documentHeaders['content-security-policy-report-only'])}}};
}
/** Read the policy fixture named by --policy-file before any browser starts; a bad file is a usage error, never a silent `unmeasured`. */
async function loadPolicyFile(path) {
  let bytes;
  try {bytes = await readFile(path);} catch (error) {throw new Error(`WD_POLICY_FILE: cannot read ${path}: ${error.code ?? error.message}`);}
  if (bytes.length > LIMIT) throw new Error('WD_POLICY_FILE: policy file exceeds the 1 MiB budget');
  let value;
  try {value = JSON.parse(bytes.toString('utf8'));} catch {throw new Error('WD_POLICY_FILE: policy file is not JSON');}
  if (!value || typeof value !== 'object' || typeof value.scenario !== 'string' || !value.headers || typeof value.headers !== 'object') {
    throw new Error('WD_POLICY_FILE: policy file needs a scenario and header sets');
  }
  return {value,sha256:sha256Hex(bytes)};
}
/** What the document's ENFORCED CSP requires of Trusted Types, read from the header the browser received (Report-Only is never read). */
export function trustedTypesRequirement(csp) {
  const policies = String(csp ?? '').split(/[\n,]/).map(text => text.trim()).filter(Boolean).map(text => {
    const directives = new Map();
    for (const part of text.split(';')) { const tokens = part.trim().split(/\s+/).filter(Boolean); if (tokens.length && !directives.has(tokens[0].toLowerCase())) directives.set(tokens[0].toLowerCase(),tokens.slice(1)); }
    return directives;
  });
  const required = policies.some(directives => (directives.get('require-trusted-types-for') ?? []).some(token => token.toLowerCase() === "'script'"));
  if (!required) return {required:false};
  const lists = policies.map(directives => directives.get('trusted-types')).filter(Boolean);
  const restrictive = lists.filter(list => !list.includes('*'));
  const names = list => list.filter(token => !token.startsWith("'") && token !== '*');
  const allowed = !restrictive.length ? ['khan-doctor-probe'] : names(restrictive[0]).filter(name => restrictive.every(list => list.includes(name)));
  return {required:true,policyName:allowed[0]};
}
export function options(args) {
  const values = {}; let allow = false; let noSandbox = false;
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (arg === '--allow-loopback') {allow = true; continue;}
    if (arg === '--no-sandbox') {noSandbox = true; continue;}
    if (!['--url', '--browser', '--worker-url', '--wasm-url', '--cors-url', '--embed-url', '--policy-file'].includes(arg) || !args[i + 1] || args[i + 1].startsWith('--') || values[arg]) {
      throw new Error(`WD_ARGUMENT: unknown, repeated, or incomplete option ${arg}`);
    }
    values[arg] = args[++i];
  }
  if (!allow || !values['--url'] || !values['--browser'] || !isAbsolute(values['--browser'])) {
    throw new Error('WD_ARGUMENT: require --allow-loopback --url <loopback-http-url> --browser <absolute-chromium-path>');
  }
  const url = loopback(values['--url']);
  const config = {url, browser:values['--browser'], noSandbox,
    wasmUrl:loopback(values['--wasm-url'] ?? new URL('doctor-probe.wasm', url).href),
    workerUrl:loopback(values['--worker-url'] ?? new URL('doctor-worker.mjs', url).href)};
  for (const [flag, key] of [['--cors-url','corsUrl'], ['--embed-url','embedUrl']]) if (values[flag]) config[key] = loopback(values[flag]);
  if (values['--policy-file']) config.policyFile = resolvePath(values['--policy-file']);
  if (new URL(config.workerUrl).origin !== new URL(url).origin || new URL(config.wasmUrl).origin !== new URL(url).origin) {
    throw new Error('WD_TARGET_DENIED: Worker and Wasm probes must share the diagnostic document origin');
  }
  if (config.corsUrl && new URL(config.corsUrl).origin === new URL(url).origin) throw new Error('WD_ARGUMENT: --cors-url must have a different loopback origin');
  return config;
}


class Protocol {
  constructor(socket) {
    this.socket = socket; this.next = 1; this.pending = new Map(); this.listeners = new Set();
    socket.addEventListener('message', event => {
      if (typeof event.data !== 'string' || event.data.length > LIMIT) {this.fail(new Error('WD_OUTPUT_LIMIT: CDP message budget exceeded')); socket.close(); return;}
      const message = JSON.parse(event.data);
      if (message.id) {
        const pending = this.pending.get(message.id); if (!pending) return;
        this.pending.delete(message.id); clearTimeout(pending.timer);
        message.error ? pending.reject(new Error(message.error.message)) : pending.resolve(message.result);
      } else for (const listener of this.listeners) listener(message);
    });
    socket.addEventListener('close', () => this.fail(new Error('WD_BROWSER_CLOSED: browser connection ended')));
    socket.addEventListener('error', () => this.fail(new Error('WD_BROWSER_CLOSED: browser connection failed')));
  }
  fail(error) {for (const pending of this.pending.values()) {clearTimeout(pending.timer); pending.reject(error);} this.pending.clear();}
  send(method, params = {}, sessionId) {
    return new Promise((resolve,reject) => {
      const id = this.next++;
      const timer = setTimeout(() => {this.pending.delete(id); reject(new Error(`WD_CDP_TIMEOUT: ${method}`));},10000);
      this.pending.set(id,{resolve,reject,timer});
      this.socket.send(JSON.stringify({id,method,params,...(sessionId ? {sessionId} : {})}));
    });
  }
}

const policyHeaders = new Set(['content-type','content-security-policy','content-security-policy-report-only',
  'cross-origin-opener-policy','cross-origin-embedder-policy','cross-origin-resource-policy',
  'access-control-allow-origin','permissions-policy','x-frame-options']);
async function diagnosePage(cdp, config, embedded, browserContextId) {
  const {targetId} = await cdp.send('Target.createTarget',{url:'about:blank',browserContextId});
  const {sessionId} = await cdp.send('Target.attachToTarget',{targetId,flatten:true});
  const contexts = new Map(); const responses = []; const denied = []; const failures = []; const servedResponses = [];
  const issues = [];
  const sessions = new Map([[sessionId,'document']]);
  const setups = new Set();
  let interceptionError;
  const listener = message => {
    if (!sessions.has(message.sessionId)) return;
    const p = message.params;
    if (message.method === 'Target.detachedFromTarget') {
      sessions.delete(p.sessionId);
      for (const [frame,context] of contexts) if (context.session === p.sessionId) contexts.delete(frame);
    }
    if (message.method === 'Target.attachedToTarget') {
      sessions.set(p.sessionId,p.targetInfo.type === 'iframe' ? 'document' : 'worker');
      const setup = (async () => {
        await cdp.send('Network.enable',{},p.sessionId);
        // Worker targets expose Network but not Fetch. Their egress still goes
        // through the owned rejecting proxy; Fetch belongs to document targets.
        await cdp.send('Runtime.enable',{},p.sessionId);
        if (p.targetInfo.type === 'iframe') {
          await cdp.send('Fetch.enable',{patterns:[{urlPattern:'*',requestStage:'Request'}]},p.sessionId);
          await cdp.send('Page.enable',{},p.sessionId);
          await cdp.send('Audits.enable',{},p.sessionId);
          await cdp.send('Target.setAutoAttach',{autoAttach:true,waitForDebuggerOnStart:true,flatten:true},p.sessionId);
        }
        await cdp.send('Runtime.runIfWaitingForDebugger',{},p.sessionId);
      })().catch(error => {if (sessions.has(p.sessionId)) interceptionError = error;});
      setups.add(setup); setup.finally(() => setups.delete(setup));
    }
    if (message.method === 'Runtime.executionContextCreated' && p.context.auxData?.isDefault && p.context.auxData.frameId) {
      contexts.set(p.context.auxData.frameId,{id:p.context.id,session:message.sessionId});
    }
    if (message.method === 'Runtime.executionContextsCleared' || message.method === 'Runtime.executionContextDestroyed') {
      for (const [frame,context] of contexts) if (context.session === message.sessionId
        && (message.method === 'Runtime.executionContextsCleared' || context.id === p.executionContextId)) contexts.delete(frame);
    }
    if (message.method === 'Network.responseReceived' && responses.length < 48) {
      const headers = Object.fromEntries(Object.entries(p.response.headers).filter(([key]) => policyHeaders.has(key.toLowerCase())).map(([k,v]) => [k.toLowerCase(),v]));
      responses.push({url:p.response.url,status:p.response.status,type:p.type,frameId:p.frameId ?? null,realm:sessions.get(message.sessionId),headers});
      // Every received header, kept only for the three responses a --policy-file comparison reads.
      if (config.policyFile && servedResponses.length < 12 && [config.url,config.workerUrl,config.wasmUrl].includes(p.response.url)) servedResponses.push({url:p.response.url,type:p.type,status:p.response.status,allHeaders:p.response.headers});
    }
    if (message.method === 'Audits.issueAdded' && issues.length < 16) {
      const {code,details} = p.issue;
      const csp = details.contentSecurityPolicyIssueDetails;
      const blocked = details.blockedByResponseIssueDetails;
      if (csp || blocked) issues.push({code,blockedURL:csp?.blockedURL ?? blocked?.request?.url ?? null,
        directive:csp?.violatedDirective?.split(/\s/)[0] ?? null,reportOnly:csp?.isReportOnly ?? false,
        reason:blocked?.reason ?? null,frameId:blocked?.blockedFrame?.frameId ?? null});
    }
    if (message.method === 'Network.loadingFailed' && failures.length < 16) failures.push({type:p.type,blockedReason:p.blockedReason ?? null,error:p.errorText});
    if (message.method === 'Fetch.requestPaused') {
      let allowed = false;
      try {loopback(p.request.url); allowed = true;} catch {}
      if (!allowed && denied.length < 16) denied.push(p.request.url.slice(0,512));
      cdp.send(allowed ? 'Fetch.continueRequest' : 'Fetch.failRequest', allowed ? {requestId:p.requestId} : {requestId:p.requestId,errorReason:'BlockedByClient'},message.sessionId).catch(error => {interceptionError = error;});
    }
  };
  cdp.listeners.add(listener);
  try {
    await cdp.send('Page.enable',{},sessionId);
    await cdp.send('Runtime.enable',{},sessionId);
    await cdp.send('Network.enable',{},sessionId);
    await cdp.send('Fetch.enable',{patterns:[{urlPattern:'*',requestStage:'Request'}]},sessionId);
    await cdp.send('Audits.enable',{},sessionId);
    await cdp.send('Target.setAutoAttach',{autoAttach:true,waitForDebuggerOnStart:true,flatten:true},sessionId);
    const nav = await cdp.send('Page.navigate',{url:embedded ? config.embedUrl : config.url},sessionId);
    if (nav.errorText) return {status:'blocked',code:'WD_NAVIGATION_BLOCKED',detail:nav.errorText,responses,failures};
    let contextId; let frame; let rootFrameId;
    const visit = tree => {
      if (tree.frame.url === config.url) return tree.frame;
      for (const child of tree.childFrames ?? []) {const found = visit(child); if (found) return found;}
    };
    const until = Date.now() + 5000;
    while (Date.now() < until) {
      const {frameTree} = await cdp.send('Page.getFrameTree',{},sessionId);
      rootFrameId = frameTree.frame.id;
      frame = visit(frameTree);
      if (embedded && frame?.id === rootFrameId) frame = undefined;
      if (!frame && embedded) {
        for (const [childSession,realm] of sessions) {
          if (childSession === sessionId || realm !== 'document') continue;
          let childTree;
          try {childTree = await cdp.send('Page.getFrameTree',{},childSession);}
          catch (error) {if (sessions.has(childSession)) throw error; else continue;}
          frame = visit(childTree.frameTree);
          if (frame) break;
        }
      }
      contextId = frame && contexts.get(frame.id);
      if (contextId && (!embedded || frame.id !== frameTree.frame.id)) break;
      contextId = undefined;
      await new Promise(resolve => setTimeout(resolve,50));
    }
    if (interceptionError) throw interceptionError;
    if (!contextId) {
      const targetResponse = responses.find(response => response.url === config.url && response.type === 'Document'
        && (!embedded || response.frameId !== rootFrameId));
      let embeddingElements = null;
      const parentContext = embedded && contexts.get(rootFrameId);
      if (parentContext) {
        const observed = await cdp.send('Runtime.evaluate',{
          expression:`Array.from(document.querySelectorAll('iframe')).filter(element => element.src === ${JSON.stringify(config.url)}).slice(0,8).map(element => ({src:element.src,sandboxTokens:element.hasAttribute('sandbox') ? Array.from(element.sandbox,token => token.toLowerCase()) : null}))`,
          contextId:parentContext.id,returnByValue:true,allowUnsafeEvalBlockedByCSP:false},parentContext.session);
        if (!observed.exceptionDetails && Array.isArray(observed.result.value)) embeddingElements = observed.result.value;
      }
      const sandboxBlocked = embeddingElements?.some(element => element.sandboxTokens !== null
        && (!element.sandboxTokens.includes('allow-scripts') || !element.sandboxTokens.includes('allow-same-origin')));
      const policyBlocked = issues.some(issue => !issue.reportOnly
        && (issue.blockedURL === config.url || (targetResponse?.frameId && issue.frameId === targetResponse.frameId))
        && (issue.directive === 'frame-ancestors' || issue.reason));
      const blocked = !embedded || policyBlocked || sandboxBlocked
        || failures.some(failure => failure.type === 'Document' && (failure.blockedReason || /BLOCKED/.test(failure.error)));
      const observedTarget = frame || targetResponse || embeddingElements?.length;
      return {status:blocked ? 'blocked' : observedTarget || embeddingElements === null ? 'unmeasured' : 'missing',
        code:blocked ? (embedded ? 'WD_EMBED_BLOCKED' : 'WD_DOCUMENT_UNAVAILABLE')
          : observedTarget || embeddingElements === null ? 'WD_EMBED_CONTEXT_UNMEASURED' : 'WD_EMBED_MISSING',
        detail:'Target frame could not be probed. Observed sandbox restrictions describe Worker prerequisites, not a measured isolation value.',
        crossOriginIsolated:null,
        checks:{isolation:result('unmeasured','WD_EMBED_ISOLATION_UNMEASURED','No target main-world isolation measurement obtained.'),
          worker:sandboxBlocked ? result('blocked','WD_WORKER_FRAME_SANDBOX','Observed iframe sandbox omits allow-scripts or allow-same-origin; the same-origin Worker prerequisite is denied.')
            : result('unmeasured','WD_WORKER_UNMEASURED','No target main-world Worker execution obtained.')},
        embeddingElements,responses,failures,issues,denied};
    }
    const probedDocument = responses.find(response => response.url === config.url && response.type === 'Document' && (!embedded || response.frameId !== rootFrameId));
    const probeConfig = {...config,policyFile:undefined,trustedTypes:trustedTypesRequirement(probedDocument?.headers['content-security-policy'])};
    const evaluated = await cdp.send('Runtime.evaluate',{
      expression:`(${probeBrowser.toString()})(${JSON.stringify(probeConfig)})`,contextId:contextId.id,awaitPromise:true,returnByValue:true,allowUnsafeEvalBlockedByCSP:false},contextId.session);
    if (evaluated.exceptionDetails || !evaluated.result.value) return {status:'blocked',code:'WD_PROBE_FAILED',detail:'Document probe could not execute.',responses,failures};
    await Promise.all(setups);
    if (interceptionError) throw interceptionError;
    const documentResponse = responses.find(response => response.url === config.url && response.type === 'Document');
    const headers = documentResponse?.headers;
    for (const [name,header,expected] of [['coop','cross-origin-opener-policy','same-origin'],['coep','cross-origin-embedder-policy','require-corp']]) {
      const value = headers?.[header];
      evaluated.result.value.checks[name] = value
        ? result(value === expected || (name === 'coep' && value === 'credentialless') ? 'passed' : 'missing',`WD_${name.toUpperCase()}_HEADER`,`${header}: ${value}`)
        : result(headers ? 'missing' : 'unmeasured',`WD_${name.toUpperCase()}_HEADER`,`${header} not observed; actual isolation is reported separately.`);
    }
    const workerResponse = responses.find(response => response.url === config.workerUrl);
    evaluated.result.value.workerPolicy = workerResponse
      ? {status:'measured',code:'WD_WORKER_POLICY',headers:workerResponse.headers}
      : result('unmeasured','WD_WORKER_POLICY_UNMEASURED','Worker response headers were not observed; execution outcome is reported separately.');
    return {status:'measured',...evaluated.result.value,responses,failures,issues,denied,...(config.policyFile ? {servedResponses} : {})};
  } finally {
    cdp.listeners.delete(listener);
    await cdp.send('Target.closeTarget',{targetId}).catch(() => {});
  }
}

async function rejectingProxy() {
  const sockets = new Set();
  const server = createServer((_request,response) => {
    response.writeHead(403,{'Content-Type':'text/plain','Connection':'close'});
    response.end('Non-loopback diagnostic traffic denied');
  });
  server.maxConnections = 32;
  server.on('connection',socket => {
    sockets.add(socket); socket.setTimeout(3000,() => socket.destroy());
    socket.once('close',() => sockets.delete(socket));
  });
  const denyTunnel = (_request,socket) => {
    socket.end('HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n',() => socket.destroy());
  };
  server.on('connect',denyTunnel);
  server.on('upgrade',denyTunnel);
  await new Promise((resolve,reject) => {
    server.once('error',reject);
    server.listen(0,'127.0.0.1',resolve);
  });
  return {
    url:`http://127.0.0.1:${server.address().port}`,
    close:() => new Promise(resolve => {
      server.close(resolve);
      for (const socket of sockets) socket.destroy();
    }),
  };
}

export async function runDoctor(config) {
  if (Number(process.versions.node.split('.')[0]) < 24) throw new Error('WD_NODE_VERSION: Node 24 or newer is required');
  // Validate programmatic callers exactly as CLI callers. No caller can assert isolation or flags.
  config = options(['--allow-loopback','--url',config.url,'--browser',config.browser,
    ...['wasmUrl','workerUrl','corsUrl','embedUrl','policyFile'].flatMap(key => config[key] ? [`--${key.replace(/[A-Z]/g,c => `-${c.toLowerCase()}`)}`,config[key]] : []),
    ...(config.noSandbox ? ['--no-sandbox'] : [])]);
  const policyFile = config.policyFile ? await loadPolicyFile(config.policyFile) : undefined;
  const profile = await mkdtemp(join(tmpdir(),'khan-web-doctor-'));
  let proxy;
  const flags = ['--headless=new','--disable-background-networking','--disable-component-update',
    '--disable-sync','--no-first-run','--no-default-browser-check','--disable-extensions',
    '--metrics-recording-only','--remote-debugging-port=0','--remote-debugging-address=127.0.0.1',
    // Never grant web-security or isolation exceptions. Proxy blocks non-loopback network in all realms.
    '--proxy-bypass-list=<-loopback>;127.0.0.1;[::1]',
    `--user-data-dir=${profile}`,'--incognito',...(config.noSandbox ? ['--no-sandbox'] : []),'about:blank'];
  let browser; let cdp; let expired = false; let outputExceeded = false; let bytes = 0; let closed;
  const timer = setTimeout(() => {expired = true; cdp?.socket.close(); browser?.kill('SIGKILL');},30000);
  try {
    proxy = await rejectingProxy();
    flags.splice(flags.length - 1,0,`--proxy-server=${proxy.url}`);
    browser = spawn(config.browser,flags,{stdio:['ignore','pipe','pipe']});
    closed = new Promise(resolve => {browser.once('close',resolve); browser.once('error',resolve);});
    const endpoint = await new Promise((resolve,reject) => {
      let stderr = '';
      const collect = chunk => {
        bytes += chunk.length;
        if (bytes > LIMIT) {outputExceeded = true; browser.kill('SIGKILL'); reject(new Error('WD_OUTPUT_LIMIT: browser output budget exceeded')); return;}
      };
      browser.stdout.on('data',collect);
      browser.stderr.on('data',chunk => {
        collect(chunk); if (stderr.length > 8192) stderr = stderr.slice(-4096);
        stderr += chunk.toString(); const match = stderr.match(/DevTools listening on (ws:\/\/127\.0\.0\.1:\d+\/devtools\/browser\/[\w-]+)/);
        if (match) resolve(match[1]);
      });
      browser.once('error',error => reject(new Error(`WD_BROWSER_MISSING: ${error.code ?? 'spawn failed'}`)));
      browser.once('close',() => reject(new Error('WD_BROWSER_START: Chromium exited before opening DevTools; inspect executable and sandbox prerequisites.')));
    });
    const socket = new WebSocket(endpoint);
    await new Promise((resolve,reject) => {socket.addEventListener('open',resolve,{once:true}); socket.addEventListener('error',() => reject(new Error('WD_BROWSER_CONNECT: DevTools unavailable')),{once:true});});
    cdp = new Protocol(socket);
    const version = await cdp.send('Browser.getVersion');
    const {browserContextId} = await cdp.send('Target.createBrowserContext',{disposeOnDetach:true});
    const direct = await diagnosePage(cdp,config,false,browserContextId);
    const embedded = config.embedUrl ? await diagnosePage(cdp,config,true,browserContextId)
      : result('unmeasured','WD_EMBED_UNMEASURED','Supply --embed-url containing an iframe targeting --url.');
    if (expired) throw new Error('WD_TIMEOUT: 30 second browser deadline exceeded');
    if (outputExceeded) throw new Error('WD_OUTPUT_LIMIT: browser output budget exceeded');
    const served = policyFile ? servedPolicyReport(policyFile.value,policyFile.sha256,direct.servedResponses ?? [],config) : undefined;
    delete direct.servedResponses; delete embedded.servedResponses;
    const report = {schema:'khan-web-doctor-v1',browser:{executable:config.browser,build:version.product,revision:version.revision,
      protocolVersion:version.protocolVersion,jsVersion:version.jsVersion,flags,qualification:'experimental'},
      target:config.url,direct,embedded,
      networkBoundary:{documents:'CDP Fetch interception and owned rejecting proxy',workers:'owned rejecting proxy',proxy:proxy.url},
      ...(served ? {servedPolicy:served.servedPolicy} : {}),
      policyIdentity:served ? served.identity : result('unmeasured','WD_POLICY_IDENTITY_UNMEASURED','Observed response headers only; equality to a shipped policy file was not supplied or attested.'),
      privacy:'Fresh private profile; no service worker registration, asset cache or telemetry collection by this tool.'};
    report.accounting = accountReport(report);
    return report;
  } catch (error) {
    if (expired) throw new Error('WD_TIMEOUT: 30 second browser deadline exceeded');
    if (outputExceeded) throw new Error('WD_OUTPUT_LIMIT: browser output budget exceeded');
    throw error;
  } finally {
    clearTimeout(timer);
    cdp?.socket.close();
    if (browser && browser.exitCode === null && browser.signalCode === null) browser.kill('SIGKILL');
    if (closed) await closed;
    if (proxy) await proxy.close();
    await rm(profile,{recursive:true,force:true,maxRetries:3});
  }
}

if (process.argv[1] === '-' || (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)) {
  try {
    const report = await runDoctor(options(process.argv.slice(2)));
    const text = JSON.stringify(report,null,2);
    if (Buffer.byteLength(text) > LIMIT) throw new Error('WD_OUTPUT_LIMIT: report budget exceeded');
    process.stdout.write(`${text}\n`);
    const blocked = report.direct.status !== 'measured' || Object.values(report.direct.checks ?? {}).some(check => check.status === 'blocked') || report.policyIdentity.status === 'blocked'
      || ['blocked','missing'].includes(report.embedded.status) || report.embedded.code === 'WD_EMBED_CONTEXT_UNMEASURED'
      || Object.values(report.embedded.checks ?? {}).some(check => check.status === 'blocked')
      // A diagnostic that executed nothing cannot be a passing one.
      || report.accounting.vacuous;
    process.exitCode = blocked ? 2 : 0;
  } catch (error) {
    process.stdout.write(`${JSON.stringify({schema:'khan-web-doctor-v1',status:'unmeasured',code:error.message.split(':')[0],detail:error.message})}\n`);
    process.exitCode = 1;
  }
}
