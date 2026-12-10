import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {existsSync, readFileSync, readdirSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {createBridge, createPluginChannel} from '../host-bridge.mjs';
import {DENIED_FEATURES, HEADER_SETS, HOST_POLICY_FILE, MUTANTS, lintHostPolicy, parseHostPolicy, parsePermissionsPolicy, policyFileSha256, renderHostPolicy} from '../host-policy.mjs';
import {SHIPPED_EXPECT} from '../qualification/run-host-policy.mjs';

// K021-AC03 (policy file + recorded hash) and K021-AC04 (plugin-isolation channel) checks that need no browser.
const webRoot = fileURLToPath(new URL('..', import.meta.url));
const evidenceRoot = fileURLToPath(new URL('../../evidence/web/host-world', import.meta.url));
const shippedText = readFileSync(join(webRoot, HOST_POLICY_FILE), 'utf8');
const shipped = parseHostPolicy(shippedText);
const code = fn => { try { fn(); } catch (error) { return error.code ?? error.message; } return 'no error'; };

test('the shipped policy file lints clean and names the rules the browser probes rely on', () => {
  const lint = lintHostPolicy(shipped);
  assert.deepEqual(lint.codes, [], JSON.stringify(lint.violations));
  assert.deepEqual(Object.keys(shipped.headers).sort(), [...HEADER_SETS].sort());
  const sandbox = /(?:^|; )sandbox ([^;]*)/.exec(shipped.headers.plugin['content-security-policy'])[1];
  assert.equal(sandbox, 'allow-scripts', 'allow-same-origin would void the plugin isolation');
  assert.match(shipped.headers.document['content-security-policy'], /frame-ancestors 'none'/);
  const denied = parsePermissionsPolicy(shipped.headers.document['permissions-policy']);
  for (const feature of DENIED_FEATURES) assert.deepEqual(denied.get(feature), [], feature);
});

test('rendering replaces only the declared placeholders and the shipped bytes are what the hash identifies', () => {
  const origins = {main: 'http://127.0.0.1:1', cors: 'http://127.0.0.1:2', nocors: 'http://127.0.0.1:3'};
  const rendered = renderHostPolicy(shipped, origins);
  assert.match(rendered.document['content-security-policy'], /connect-src 'self' http:\/\/127\.0\.0\.1:2 http:\/\/127\.0\.0\.1:3;/);
  assert.equal(rendered.granted_origin['access-control-allow-origin'], origins.main);
  assert.doesNotMatch(JSON.stringify(rendered), /\{\{/);
  const withUnknown = JSON.parse(shippedText);
  withUnknown.headers.document['x-extra'] = '{{origin.other}}';
  assert.throws(() => renderHostPolicy(withUnknown, origins), /unknown placeholder/);
  assert.equal(policyFileSha256(shippedText), createHash('sha256').update(readFileSync(join(webRoot, HOST_POLICY_FILE))).digest('hex'));
  assert.deepEqual(shipped.placeholders, ['origin.cors', 'origin.main', 'origin.nocors']);
  assert.ok(shippedText.endsWith('\n') && JSON.stringify(JSON.parse(shippedText), null, 1) + '\n' === shippedText, 'the file is in canonical one-space form');
});

test('every weakened variant is flagged by the lint rule that guards it, so a fixture cannot pass under a different policy unnoticed', () => {
  assert.equal(MUTANTS.length, 9);
  for (const mutant of MUTANTS) {
    const weakened = mutant.apply(shipped);
    assert.notDeepEqual(weakened, shipped, mutant.id);
    assert.ok(lintHostPolicy(weakened).codes.includes(mutant.lint), `${mutant.id} must trip ${mutant.lint}`);
  }
  // Single-field mutations of the shipped policy: each must be caught by some lint rule.
  const flips = [
    p => { p.headers.document['content-security-policy'] = p.headers.document['content-security-policy'].replace("default-src 'none'", "default-src 'self'"); },
    p => { p.headers.document['content-security-policy'] += "; script-src 'self' 'unsafe-eval'"; },
    p => { p.headers.plugin['content-security-policy'] = p.headers.plugin['content-security-policy'].replace("connect-src 'none'", "connect-src 'self'"); },
    p => { p.headers.document['permissions-policy'] = p.headers.document['permissions-policy'].replace('camera=()', 'camera=*'); },
    p => { p.headers.granted_origin['access-control-allow-origin'] = '*'; },
    p => { p.headers.assets['x-content-type-options'] = 'sniff'; },
    p => { p.headers.document['access-control-allow-origin'] = '*'; },
  ];
  for (const flip of flips) {
    const copy = JSON.parse(JSON.stringify(shipped));
    flip(copy);
    assert.equal(lintHostPolicy(copy).ok, false, flip.toString());
  }
});

test('the plugin channel accepts only declared effects from its own frame and counts everything else', () => {
  const manifest = {dom: {slots: ['khan-output']}};
  const events = [];
  const target = {listeners: [], addEventListener(type, listener) { this.listeners.push(listener); }, removeEventListener() { this.listeners.length = 0; }};
  const frameWindow = {};
  const channel = createPluginChannel({frame: {contentWindow: frameWindow}, manifest, hooks: {console: text => events.push(['console', text]), dom: (id, text) => events.push(['dom', id, text])}, target});
  const send = (source, data) => target.listeners[0]({source, data});
  send(frameWindow, {type: 'console', text: 'hello'});
  send(frameWindow, {type: 'dom', id: 'khan-output', text: '<img src=x onerror=alert(1)>'});
  send(frameWindow, {type: 'dom', id: 'khan-secret', text: 'x'});
  send(frameWindow, {type: 'dom', id: 'khan-output', text: 'y'.repeat(5000)});
  send(frameWindow, {type: 'grant', authority: 'fetch.get'});
  send(frameWindow, null);
  send(frameWindow, 'string');
  send({}, {type: 'dom', id: 'khan-output', text: 'from another window'});
  send(undefined, {type: 'console', text: 'no source'});
  assert.deepEqual(events, [['console', 'hello'], ['dom', 'khan-output', '<img src=x onerror=alert(1)>']], 'the markup is handed over as text; nothing else reached a hook');
  assert.deepEqual(channel.stats, {accepted: 2, rejected: 5, foreign: 2, rejection_codes: ['H013', 'H013', 'H013', 'H013', 'H013']});
  channel.close();
  assert.equal(target.listeners.length, 0);
});

test('the shared bridge enforces the DOM and console budgets and ends a run on a result or error message', () => {
  const dom = [];
  const bridge = createBridge({dom: {slots: ['a']}}, {dom: (id, text) => dom.push([id, text]), console() {}});
  for (let i = 0; i < 256; i++) bridge.handle({type: 'dom', id: 'a', text: 't'});
  assert.equal(code(() => bridge.handle({type: 'dom', id: 'a', text: 't'})), 'H013', 'the 257th DOM write exceeds the per-run budget');
  assert.equal(dom.length, 256);
  assert.equal(code(() => bridge.handle({type: 'dom', id: 'b', text: 't'})), 'H013');
  const consoleBridge = createBridge({dom: {slots: []}}, {console() {}});
  for (let i = 0; i < 1024; i++) consoleBridge.handle({type: 'console', text: 'c'});
  assert.equal(code(() => consoleBridge.handle({type: 'console', text: 'c'})), 'H013');
  assert.equal(code(() => bridge.handle({type: 'eval', source: '1'})), 'H013');
  const done = bridge.handle({type: 'result', summary: {steps: 1}, imports: ['x']});
  assert.deepEqual({...done.result}, {summary: {steps: 1}, imports: ['x']});
  const failed = bridge.handle({type: 'error', code: 'H011', message: 'H011: deadline'});
  assert.equal(failed.error.code, 'H011');
  assert.equal(failed.error.message, 'H011: deadline');
});

test('retained host-world receipts bind the policy hash to the shipped file, claim nothing and keep failures visible', () => {
  if (!existsSync(evidenceRoot)) { assert.fail(`no receipts under ${evidenceRoot}: run qualification/run-host-policy.mjs`); }
  const index = JSON.parse(readFileSync(join(evidenceRoot, 'index.json'), 'utf8'));
  const shippedSha = policyFileSha256(shippedText);
  assert.equal(index.qualification, 'not-qualified');
  assert.equal(index.publication_authorized, false);
  assert.equal(index.policy.shipped_sha256, shippedSha, 'the recorded policy hash equals the file in the repository (a different policy is a failure)');
  assert.equal(index.policy.packaged_sha256, shippedSha, 'and the file inside the release package');
  assert.equal(index.policy.shipped_equals_packaged, true);
  assert.equal(index.policy.sha256sums_entry, `${shippedSha}  ${HOST_POLICY_FILE}`);
  const files = readdirSync(evidenceRoot).filter(name => name.endsWith('.json') && name !== 'index.json').sort();
  assert.deepEqual(index.receipts.map(row => row.file), files);
  for (const row of index.receipts) {
    const receipt = JSON.parse(readFileSync(join(evidenceRoot, row.file), 'utf8'));
    assert.equal(receipt.qualification, 'not-qualified');
    assert.equal(receipt.publication_authorized, false);
    assert.equal(receipt.inputs.policy.shipped_sha256, shippedSha, row.file);
    assert.equal(row.status, receipt.status);
    if (receipt.status === 'unmeasured') { assert.deepEqual(receipt.variants, []); assert.ok(receipt.reason, row.file); continue; }
    const [shippedRun, ...mutants] = receipt.variants;
    assert.equal(shippedRun.id, 'shipped');
    assert.deepEqual(mutants.map(item => item.id), MUTANTS.map(item => item.id));
    assert.deepEqual(Object.keys(shippedRun.expected).sort(), Object.keys(SHIPPED_EXPECT).sort(), 'the receipt carries the expectations the runner holds');
    assert.deepEqual(shippedRun.expected, JSON.parse(JSON.stringify(SHIPPED_EXPECT)));
    for (const variant of receipt.variants) {
      if (variant.status === 'no-report') continue;
      assert.equal(variant.served_headers_match_policy, variant.served_header_mismatches.length === 0, `${row.file} ${variant.id}`);
    }
    // The status field is derived from the variants, never from a claim.
    const derivedOk = shippedRun.status === 'pass' && mutants.every(item => item.status === 'mutant-detected' || item.status === 'mutant-unobservable');
    if (receipt.status === 'observed-all-passed') assert.ok(derivedOk, row.file);
    if (shippedRun.status === 'pass') assert.equal(shippedRun.divergences.length, 0, row.file);
    // Zero requests to the never-granted origin from any shipped-policy probe, by the server's own counter.
    if (shippedRun.status === 'pass') assert.equal(shippedRun.observed['server.denied_origin_requests'], '0', row.file);
  }
});
