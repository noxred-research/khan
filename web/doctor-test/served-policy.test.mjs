import test from 'node:test';
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {mkdtemp, readFile, readdir, rm, writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {declaredPolicyHash, matchDeclared, normalizeServed, options, runDoctor, servedPolicyReport, trustedTypesRequirement} from '../doctor.mjs';
import {startDoctorFixture} from '../doctor-fixture.mjs';
import {canonicalJson, fillPlaceholders, lintCspForWasmRealm, newNonce, normalizeHeaders, policyHash, sha256Hex, templateBack} from '../web-policy.mjs';

// Served-policy identity of the Chromium diagnostic (P011-T04). A missing browser is a failure, never a skipped pass.
const browser = process.env.KHAN_DOCTOR_BROWSER;
const noSandbox = process.env.KHAN_DOCTOR_NO_SANDBOX === '1';
const doctorPath = fileURLToPath(new URL('../doctor.mjs', import.meta.url));
const policiesDirectory = new URL('../qualification/policies/', import.meta.url);
const CONFIG = {url: 'http://127.0.0.1:1/', workerUrl: 'http://127.0.0.1:1/doctor-worker.mjs', wasmUrl: 'http://127.0.0.1:1/doctor-probe.wasm'};
const response = (url, type, headers) => ({url, type, status: 200, allHeaders: headers});
const policy = {id: 'p', scenario: 'compute', serving: {dist_origin: 'same', media_types: {}}, headers: {
  document: {'content-security-policy': "script-src 'nonce-{{nonce}}' 'strict-dynamic'; report-uri {{report_uri}}", 'x-content-type-options': 'nosniff'},
  worker: {'content-security-policy': "script-src 'self'"}, assets: {'x-content-type-options': 'nosniff'}}};
const REPORT = 'http://127.0.0.1:4000/csp-report';
const served = (nonce = newNonce(), extra = {}) => [
  response(CONFIG.url, 'Document', {'Content-Security-Policy': `script-src 'nonce-${nonce}' 'strict-dynamic'; report-uri ${REPORT}`, 'X-Content-Type-Options': 'nosniff', 'Content-Type': 'text/html', Date: 'now', ...extra}),
  response(CONFIG.workerUrl, 'Other', {'content-security-policy': "script-src 'self'", 'content-type': 'text/javascript'}),
  response(CONFIG.wasmUrl, 'Fetch', {'x-content-type-options': 'nosniff', 'content-type': 'application/wasm'}),
];

test('the launcher helpers equal web-policy.mjs: hashing, normalisation, placeholders and Trusted Types derivation', async () => {
  // canonical hash over the committed fixtures, including the templated variants
  const names = (await readdir(policiesDirectory)).filter(name => name.endsWith('.policy.json'));
  assert.ok(names.length >= 50);
  let templated = 0;
  for (const name of names) {
    const fixture = JSON.parse(await readFile(new URL(name, policiesDirectory), 'utf8'));
    assert.equal(declaredPolicyHash(fixture), policyHash(fixture), name);
    if (JSON.stringify(fixture.headers).includes('{{')) templated++;
  }
  assert.ok(templated >= 3, 'the nonce and report-endpoint fixtures are covered');
  const raw = {'Content-Security-Policy': 'a', 'X-Frame-Options': ['x', 'y'], Date: 'now', 'Content-Length': '1', 'content-type': 'text/html'};
  assert.deepEqual(normalizeServed(raw), normalizeHeaders(raw));
  assert.deepEqual(normalizeServed({'content-security-policy': 'a\nb'}), {'content-security-policy': 'a, b'}, 'CDP joins repeated fields with a newline');
  // a value filled by web-policy.mjs matches its template; one that differs outside the placeholder does not
  const declared = "script-src 'nonce-{{nonce}}' 'strict-dynamic'; report-uri {{report_uri}}; x {{nonce}}";
  const nonce = newNonce();
  const filled = fillPlaceholders({h: declared}, {nonce, report_uri: REPORT}).h;
  assert.equal(matchDeclared(declared, filled).equal, true);
  assert.deepEqual(matchDeclared(declared, filled).captures.map(capture => capture.name), ['nonce', 'report_uri', 'nonce']);
  assert.deepEqual(templateBack({h: filled}, {report_uri: REPORT}), {h: declared.replace('x {{nonce}}', `x ${nonce}`)}, 'templateBack only rewrites nonce sources and the endpoint');
  assert.equal(matchDeclared(declared, filled.replace("'strict-dynamic'", '')).equal, false);
  assert.equal(matchDeclared(declared, filled.replace(`x ${nonce}`, `x ${newNonce()}`)).equal, false, 'one placeholder stands for one value');
  assert.equal(matchDeclared(declared, filled.replace(REPORT, 'https://example.com/r')).equal, false, 'the report endpoint must be loopback');
  assert.equal(matchDeclared('plain', 'plain').equal, true);
  assert.equal(matchDeclared('plain', 'other').equal, false);
  // Trusted Types requirement is read from the enforced header, as the linter reads it
  const requirement = csp => trustedTypesRequirement(csp);
  assert.deepEqual(requirement("default-src 'none'"), {required: false});
  assert.deepEqual(requirement(undefined), {required: false});
  assert.deepEqual(requirement("require-trusted-types-for 'script'"), {required: true, policyName: 'khan-doctor-probe'}, 'no trusted-types directive: any name may be created');
  assert.deepEqual(requirement("require-trusted-types-for 'script'; trusted-types khan-worker other"), {required: true, policyName: 'khan-worker'});
  assert.deepEqual(requirement("require-trusted-types-for 'script'; trusted-types 'none'"), {required: true, policyName: undefined});
  assert.deepEqual(requirement("require-trusted-types-for 'script'; trusted-types *"), {required: true, policyName: 'khan-doctor-probe'});
  assert.deepEqual(requirement("require-trusted-types-for 'script'; trusted-types a b\nrequire-trusted-types-for 'script'; trusted-types b c"), {required: true, policyName: 'b'}, 'two enforced policies intersect');
  assert.equal(lintCspForWasmRealm("default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; frame-ancestors 'none'; require-trusted-types-for 'script'; trusted-types *", {role: 'compute-document'}).violations[0].code, 'CSP_TRUSTED_TYPES_WILDCARD');
  assert.equal(sha256Hex(canonicalJson({a: 1})), sha256Hex('{"a":1}'));
});

test('--policy-file is accepted once, absolute-resolved, and never combined with a missing value', () => {
  const base = ['--allow-loopback', '--url', 'http://127.0.0.1:8123/', '--browser', '/missing/chromium'];
  assert.match(options([...base, '--policy-file', 'some/fixture.policy.json']).policyFile, /\/some\/fixture\.policy\.json$/);
  assert.equal(options(base).policyFile, undefined);
  assert.throws(() => options([...base, '--policy-file']), /WD_ARGUMENT/);
  assert.throws(() => options([...base, '--policy-file', 'a', '--policy-file', 'b']), /WD_ARGUMENT/);
});

test('served-policy comparison: equal sets pass, any other header blocks, a weak nonce blocks and a never-served set stays unmeasured', () => {
  const run = (responses, declared = policy) => servedPolicyReport(declared, 'f'.repeat(64), responses, CONFIG);
  const ok = run(served());
  assert.equal(ok.identity.status, 'passed', JSON.stringify(ok));
  assert.equal(ok.servedPolicy.equal, true);
  assert.equal(ok.servedPolicy.observedHash, ok.servedPolicy.declaredHashOfObservedSets);
  assert.equal(ok.servedPolicy.declaredPolicyHash, policyHash(policy));
  assert.deepEqual(ok.servedPolicy.observedSets, ['assets', 'document', 'worker']);
  assert.deepEqual(ok.servedPolicy.nonce, {responsesWithNonce: 1, minimumChars: 22, atLeast128Bits: true});
  assert.equal(JSON.stringify(ok).includes('nonce-'), false, 'no served nonce value is retained in the report');
  // two responses with different nonces are still one header set after templating
  assert.equal(run([...served(), ...served().slice(0, 1)]).identity.status, 'passed');
  // every kind of difference blocks
  const blocked = (responses, header) => {
    const result = run(responses);
    assert.equal(result.identity.status, 'blocked', JSON.stringify(result.servedPolicy.differences));
    assert.equal(result.identity.code, 'WD_POLICY_IDENTITY_DIFFERS');
    assert.equal(result.servedPolicy.equal, false);
    assert.ok(result.servedPolicy.differences.some(item => item.header === header), JSON.stringify(result.servedPolicy.differences));
  };
  blocked(served(newNonce(), {'X-Content-Type-Options': 'sniff'}), 'x-content-type-options');
  blocked(served(newNonce(), {'Cross-Origin-Opener-Policy': 'same-origin'}), 'cross-origin-opener-policy');
  blocked(served().map((item, index) => index === 0 ? {...item, allHeaders: {...item.allHeaders, 'Content-Security-Policy': "script-src 'self'; report-uri " + REPORT}} : item), 'content-security-policy');
  blocked(served().map((item, index) => index === 1 ? {...item, allHeaders: {'content-type': 'text/javascript'}} : item), 'content-security-policy');
  blocked(served().map((item, index) => index === 0 ? {...item, allHeaders: Object.fromEntries(Object.entries(item.allHeaders).filter(([name]) => name !== 'X-Content-Type-Options'))} : item), 'x-content-type-options');
  // a Report-Only header the policy does not declare is a difference, not tolerated
  blocked(served(newNonce(), {'Content-Security-Policy-Report-Only': "worker-src 'none'"}), 'content-security-policy-report-only');
  // a nonce shorter than 128 bits blocks even though it matches the template
  const weak = run(served('abc'));
  assert.equal(weak.identity.status, 'blocked');
  assert.equal(weak.identity.code, 'WD_POLICY_NONCE_WEAK');
  assert.deepEqual(weak.servedPolicy.nonce, {responsesWithNonce: 1, minimumChars: 3, atLeast128Bits: false});
  // a declared set no response served leaves the identity unmeasured, never passed
  const noWorker = run(served().filter(item => item.url !== CONFIG.workerUrl));
  assert.equal(noWorker.identity.status, 'unmeasured');
  assert.deepEqual(noWorker.servedPolicy.unobservedSets, ['worker']);
  assert.equal(run([]).identity.status, 'unmeasured');
  // a set the diagnostic cannot request is listed, not claimed
  const other = run(served(), {...policy, headers: {...policy.headers, other_origin_assets: {'x-a': 'b'}}});
  assert.equal(other.identity.status, 'passed');
  assert.deepEqual(other.servedPolicy.outOfScopeSets, ['other_origin_assets']);
});

async function withPolicyFile(declared, fn) {
  const directory = await mkdtemp(join(tmpdir(), 'khan-doctor-policy-'));
  try {
    const path = join(directory, 'fixture.policy.json');
    await writeFile(path, `${JSON.stringify(declared, null, 1)}\n`);
    return await fn(path);
  } finally { await rm(directory, {recursive: true, force: true}); }
}
const summarize = checks => Object.fromEntries(Object.entries(checks).map(([name, check]) => [name, `${check.status}:${check.code}`]));

test('actual Chromium binds the report to the policy headers it received', {timeout: 240000}, async t => {
  assert.ok(browser, 'KHAN_DOCTOR_BROWSER must name an installed absolute Chromium executable; missing browser is not a skipped pass');
  let executedChecks = 0;
  const diagnose = async (mode, mutate = declared => declared) => {
    const fixture = await startDoctorFixture({mode});
    try {
      const declared = mutate(fixture.declaredPolicy());
      return await withPolicyFile(declared, async path => {
        const report = await runDoctor({browser, noSandbox, url: fixture.url, embedUrl: fixture.embedUrl, corsUrl: fixture.corsUrl, policyFile: path});
        assert.equal(report.direct.status, 'measured', JSON.stringify(report.direct));
        assert.equal(report.accounting.vacuous, false);
        assert.ok(report.accounting.executed >= 16, JSON.stringify(report.accounting));
        executedChecks += report.accounting.executed;
        return {report, fixture: {reports: fixture.cspReports()}, declared, path};
      });
    } finally { await fixture.close(); }
  };
  for (const mode of ['isolated', 'nonce-strict-dynamic', 'trusted-types-policy', 'report-only-csp', 'report-only-endpoint']) {
    await t.test(`${mode}: observed header sets equal the declared set`, async () => {
      const {report, declared} = await diagnose(mode);
      assert.equal(report.policyIdentity.status, 'passed', JSON.stringify(report.policyIdentity) + JSON.stringify(report.servedPolicy.differences));
      assert.equal(report.policyIdentity.code, 'WD_POLICY_IDENTITY_MATCH');
      const served = report.servedPolicy;
      assert.equal(served.equal, true);
      assert.deepEqual(served.differences, []);
      assert.deepEqual(served.observedSets, ['assets', 'document', 'worker']);
      assert.deepEqual(served.unobservedSets, []);
      assert.equal(served.declaredPolicyHash, policyHash(declared), 'the declared hash is the fixture hash over the template');
      assert.match(served.policyFileSha256, /^[0-9a-f]{64}$/);
      assert.equal(served.observedHash, served.declaredHashOfObservedSets);
      assert.match(served.observedHash, /^[0-9a-f]{64}$/);
      // all three sets observed, so the observed hash is over the full served set and equals the fixture hash after templating
      assert.equal(served.observedHash, served.declaredPolicyHash);
      assert.equal(report.accounting.statuses.unmeasured >= 0, true);
      assert.ok(!report.accounting.skippedChecks.some(item => item.code === 'WD_POLICY_IDENTITY_UNMEASURED'), 'identity is no longer skipped when a policy file is supplied');
      assert.equal(served.documentCsp.enforced, true);
      assert.equal(served.documentCsp.reportOnly, mode === 'report-only-csp' || mode === 'report-only-endpoint', 'a Report-Only header is observed as such and never as enforced');
      assert.equal(JSON.stringify(served).includes("'nonce-"), false, 'the servedPolicy block retains no served nonce');
      if (mode === 'nonce-strict-dynamic') assert.deepEqual(served.nonce, {responsesWithNonce: 3, minimumChars: 22, atLeast128Bits: true});
      else assert.equal(served.nonce, null);
    });
  }
  await t.test('worker-denied: the refused Worker script is never served, so its header set is unmeasured, not passed', async () => {
    const {report} = await diagnose('worker-denied');
    assert.equal(report.direct.checks.worker.code, 'WD_WORKER_CSP');
    assert.equal(report.policyIdentity.status, 'unmeasured');
    assert.deepEqual(report.servedPolicy.unobservedSets, ['worker']);
    assert.deepEqual(report.servedPolicy.differences, [], 'what was served equals the declared document and asset sets');
    assert.equal(report.servedPolicy.equal, true);
  });
  await t.test('Trusted Types: required policy without a creatable name refuses the Worker; a named policy runs it', async () => {
    const none = (await diagnose('trusted-types-required')).report;
    for (const context of [none.direct, none.embedded]) {
      assert.deepEqual(context.trustedTypes, {supported: true, required: true, plainWorker: 'refused', policyName: null, policyCreated: null, plainWorkerError: 'TypeError', plainWorkerViolation: true, policyViolation: false});
      assert.equal(context.checks.worker.code, 'WD_WORKER_TRUSTED_TYPES');
      assert.equal(context.checks.trustedTypes.code, 'WD_TT_NO_POLICY_PATH');
      assert.equal(context.checks.wasm.status, 'passed', 'Wasm itself is unaffected by the Worker sink');
    }
    // the Worker script was never requested, so its header set is not attested: unmeasured, not passed
    assert.equal(none.policyIdentity.status, 'unmeasured');
    assert.equal(none.policyIdentity.code, 'WD_POLICY_IDENTITY_UNOBSERVED');
    assert.deepEqual(none.servedPolicy.unobservedSets, ['worker']);
    const named = (await diagnose('trusted-types-policy')).report;
    for (const context of [named.direct, named.embedded]) {
      assert.deepEqual(context.trustedTypes, {supported: true, required: true, plainWorker: 'refused', policyName: 'khan-doctor-probe', policyCreated: true, plainWorkerError: 'TypeError', plainWorkerViolation: true, policyViolation: false});
      assert.equal(context.checks.worker.code, 'WD_WORKER_EXECUTED');
      assert.equal(context.checks.trustedTypes.code, 'WD_TT_POLICY_WORKER_EXECUTED');
    }
    // a document without a Trusted Types requirement reports support only
    const plain = (await diagnose('isolated')).report;
    assert.deepEqual(plain.direct.trustedTypes, {supported: true, required: false});
    assert.equal(plain.direct.checks.trustedTypes, undefined);
  });
  await t.test('report-only: the Worker still runs, the event is a report and the endpoint receives it', async () => {
    const {report, fixture} = await diagnose('report-only-endpoint');
    assert.equal(report.direct.checks.worker.code, 'WD_WORKER_EXECUTED');
    assert.deepEqual(report.direct.violations.map(event => `${event.directive}:${event.disposition}`), ['worker-src:report']);
    assert.equal(report.direct.checks.csp.status, 'unmeasured', 'a report-only violation is never an enforced denial');
    assert.ok(fixture.reports.length >= 1, 'a report was actually delivered to the endpoint');
    assert.ok(fixture.reports.every(item => item.disposition === 'report' && item.directive === 'worker-src'), JSON.stringify(fixture.reports));
  });
  await t.test('nonce: each document response carries a fresh 128-bit nonce, stamped on the page script', async () => {
    const fixture = await startDoctorFixture({mode: 'nonce-strict-dynamic'});
    try {
      const nonces = [];
      for (let index = 0; index < 3; index++) {
        const result = await fetch(fixture.url);
        const header = /'nonce-([^']+)'/.exec(result.headers.get('content-security-policy'))[1];
        assert.equal(Buffer.from(header, 'base64').length, 16);
        assert.ok((await result.text()).includes(`<script nonce="${header}">`));
        nonces.push(header);
      }
      assert.equal(new Set(nonces).size, 3);
      assert.ok(!(await (await fetch(`${fixture.url}doctor-worker.mjs`)).headers.get('content-security-policy')).includes('nonce'), 'the Worker response keeps self');
    } finally { await fixture.close(); }
  });
  await t.test('a differing declared policy blocks, whatever the difference', async () => {
    const mutations = {
      'declared wasm-unsafe-eval dropped': declared => { declared.headers.document['content-security-policy'] = declared.headers.document['content-security-policy'].replace(" 'wasm-unsafe-eval'", ''); return declared; },
      'declared Worker header differs': declared => { declared.headers.worker['x-content-type-options'] = 'sniff'; return declared; },
      'declared extra header was never served': declared => { declared.headers.assets['x-extra'] = '1'; return declared; },
      'declared header was removed': declared => { delete declared.headers.document['cross-origin-embedder-policy']; return declared; },
    };
    for (const [label, mutate] of Object.entries(mutations)) {
      const {report} = await diagnose('isolated', mutate);
      assert.equal(report.policyIdentity.status, 'blocked', label);
      assert.equal(report.policyIdentity.code, 'WD_POLICY_IDENTITY_DIFFERS', label);
      assert.equal(report.servedPolicy.equal, false, label);
      assert.ok(report.servedPolicy.differences.length >= 1, label);
      assert.notEqual(report.servedPolicy.observedHash, report.servedPolicy.declaredHashOfObservedSets, label);
    }
    // a Report-Only policy served as the only CSP does not equal a declared enforced CSP
    const {report} = await diagnose('report-only-csp', declared => { delete declared.headers.document['content-security-policy-report-only']; return declared; });
    assert.equal(report.policyIdentity.status, 'blocked');
    assert.ok(report.servedPolicy.differences.some(item => item.header === 'content-security-policy-report-only' && item.declared === null));
  });
  await t.test('a committed qualification fixture is blocked against a fixture that serves other headers, with the differences listed', async () => {
    const strict = JSON.parse(await readFile(new URL('csp-strict-compute-document.policy.json', policiesDirectory), 'utf8'));
    const fixture = await startDoctorFixture({mode: 'isolated'});
    try {
      await withPolicyFile(strict, async path => {
        const report = await runDoctor({browser, noSandbox, url: fixture.url, embedUrl: fixture.embedUrl, corsUrl: fixture.corsUrl, policyFile: path});
        assert.equal(report.policyIdentity.status, 'blocked');
        assert.equal(report.servedPolicy.declaredPolicyHash, policyHash(strict), 'the declared hash is the committed fixture hash');
        assert.equal(report.servedPolicy.equal, false);
        assert.ok(report.servedPolicy.differences.length >= 3);
      });
    } finally { await fixture.close(); }
  });
  await t.test('the launcher exits 0 for a match, 2 for a differing policy and 1 for an unreadable or non-JSON policy file', async () => {
    const launch = (args) => new Promise((resolve, reject) => {
      const child = spawn(process.execPath, [doctorPath, '--allow-loopback', ...args, '--browser', browser, ...(noSandbox ? ['--no-sandbox'] : [])], {stdio: ['ignore', 'pipe', 'pipe']});
      const chunks = []; child.stdout.on('data', chunk => chunks.push(chunk)); child.stderr.resume();
      child.once('error', reject);
      child.once('close', status => resolve({status, report: JSON.parse(Buffer.concat(chunks).toString())}));
    });
    const fixture = await startDoctorFixture({mode: 'isolated'});
    try {
      const common = ['--url', fixture.url, '--embed-url', fixture.embedUrl, '--cors-url', fixture.corsUrl];
      const declared = fixture.declaredPolicy();
      const match = await withPolicyFile(declared, path => launch([...common, '--policy-file', path]));
      assert.equal(match.status, 0, JSON.stringify(match.report.policyIdentity));
      assert.equal(match.report.policyIdentity.status, 'passed');
      declared.headers.document['content-security-policy'] += '; img-src data:';
      const differing = await withPolicyFile(declared, path => launch([...common, '--policy-file', path]));
      assert.equal(differing.status, 2);
      assert.equal(differing.report.policyIdentity.status, 'blocked');
      const missing = await launch([...common, '--policy-file', '/nonexistent/fixture.policy.json']);
      assert.equal(missing.status, 1);
      assert.equal(missing.report.code, 'WD_POLICY_FILE');
      const bad = await withPolicyFile({}, async path => { await writeFile(path, 'not json'); return launch([...common, '--policy-file', path]); });
      assert.equal(bad.status, 1);
      assert.equal(bad.report.code, 'WD_POLICY_FILE');
    } finally { await fixture.close(); }
  });
  assert.ok(executedChecks > 0, 'the Chromium runs executed checks');
  console.log(`served-policy Chromium diagnostics executed ${executedChecks} checks`);
});
