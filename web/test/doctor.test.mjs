import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, rm, writeFile, chmod} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {accountReport, loopback, options, runDoctor} from '../doctor.mjs';
import {doctorFixtureModes, probeWasm, startDoctorFixture} from '../doctor-fixture.mjs';
import {policyMatrix} from '../doctor-test/policy-matrix.mjs';

const args = ['--allow-loopback','--url','http://127.0.0.1:8123/','--browser','/missing/chromium'];
test('doctor denies remote, credentialed, non-HTTP and unapproved targets before browser launch',() => {
  for (const url of ['https://127.0.0.1/','http://localhost/','http://192.168.1.1/','http://example.com/','http://user:password@127.0.0.1/','http://127.0.0.1/#fragment']) {
    assert.throws(() => loopback(url),/WD_TARGET_DENIED/);
  }
  assert.equal(loopback('http://[::1]:9123/probe'),'http://[::1]:9123/probe');
  assert.throws(() => options(args.filter(arg => arg !== '--allow-loopback')),/WD_ARGUMENT/);
  assert.throws(() => options([...args,'--cross-origin-isolated','true']),/WD_ARGUMENT/);
  assert.throws(() => options([...args,'--browser','/another/browser']),/WD_ARGUMENT/);
  assert.throws(() => options([...args,'--worker-url','http://127.0.0.1:8124/worker.mjs']),/WD_TARGET_DENIED/);
  assert.throws(() => options([...args,'--cors-url','http://127.0.0.1:8123/cors']),/WD_ARGUMENT/);
});
test('synthetic Wasm probe executes independently with fixed expected output',async () => {
  const {instance} = await WebAssembly.instantiate(probeWasm);
  assert.equal(instance.exports.answer(),42);
});
test('absent browser is an explicit failure, never a successful diagnostic',async () => {
  await assert.rejects(runDoctor(options(args)),/WD_BROWSER_MISSING/);
});
test('fixture serves effective document and Worker policies without loosening denied Wasm policy',async t => {
  const fixture = await startDoctorFixture({mode:'worker-wasm-denied'}); t.after(fixture.close);
  const page = await fetch(fixture.url);
  const worker = await fetch(`${fixture.url}doctor-worker.mjs`);
  const wasm = await fetch(`${fixture.url}doctor-probe.wasm`);
  assert.match(page.headers.get('content-security-policy'),/'wasm-unsafe-eval'/);
  assert.doesNotMatch(worker.headers.get('content-security-policy'),/'wasm-unsafe-eval'|'unsafe-eval'/);
  assert.equal(wasm.headers.get('content-type'),'application/wasm');
  const {instance} = await WebAssembly.instantiateStreaming(wasm);
  assert.equal(instance.exports.answer(),42);
});

const checks = (...statuses) => Object.fromEntries(statuses.map((status, index) => [`c${index}`, {status, code: `WD_C${index}`, detail: ''}]));
const syntheticReport = (direct, embedded) => ({direct, embedded, policyIdentity: {status: 'unmeasured', code: 'WD_POLICY_IDENTITY_UNMEASURED', detail: ''}});
test('report accounting separates executed observations from skipped unmeasured ones', () => {
  const accounting = accountReport(syntheticReport(
    {status: 'measured', checks: checks('passed', 'blocked', 'missing', 'unmeasured'), workerPolicy: {status: 'measured', code: 'WD_WORKER_POLICY'}},
    {status: 'blocked', code: 'WD_EMBED_BLOCKED', checks: checks('unmeasured', 'unmeasured')}));
  assert.equal(accounting.executed, 4);
  assert.equal(accounting.skipped, 4);
  assert.equal(accounting.total, 8);
  assert.equal(accounting.vacuous, false);
  assert.deepEqual(accounting.statuses, {passed: 1, blocked: 1, missing: 1, measured: 1, unmeasured: 4});
  assert.deepEqual(accounting.byContext.direct, {executed: 4, skipped: 1, passed: 1, blocked: 1, missing: 1, measured: 1, unmeasured: 1});
  assert.deepEqual(accounting.skippedChecks.map(item => `${item.context}.${item.name}`), ['direct.c3', 'embedded.c0', 'embedded.c1', 'report.policyIdentity']);
});
test('a context without checks is accounted by its own outcome and a document-less diagnostic is vacuous', () => {
  const accounting = accountReport(syntheticReport({status: 'unmeasured', code: 'WD_X'}, {status: 'unmeasured', code: 'WD_EMBED_UNMEASURED'}));
  assert.equal(accounting.executed, 0);
  assert.equal(accounting.skipped, 3);
  assert.equal(accounting.vacuous, true);
  assert.equal(accountReport(syntheticReport({status: 'blocked', code: 'WD_NAVIGATION_BLOCKED'}, {status: 'unmeasured', code: 'WD_EMBED_UNMEASURED'})).executed, 1);
});
test('accounting fails closed on unknown statuses and absent contexts', () => {
  const good = {status: 'measured', checks: checks('passed')};
  assert.throws(() => accountReport(syntheticReport({status: 'measured', checks: checks('skipped')}, good)), /WD_ACCOUNTING: unknown status for direct\.c0/);
  assert.throws(() => accountReport(syntheticReport({status: 'measured', checks: {c0: {code: 'WD_NO_STATUS'}}}, good)), /WD_ACCOUNTING/);
  assert.throws(() => accountReport({direct: good, policyIdentity: {status: 'unmeasured'}}), /WD_ACCOUNTING: missing embedded context/);
  assert.throws(() => accountReport({direct: good, embedded: good}), /WD_ACCOUNTING/);
});
test('every synthetic fixture mode has an expected browser policy outcome and no outcome is orphaned', async () => {
  assert.deepEqual([...doctorFixtureModes].sort(), Object.keys(policyMatrix).sort());
  assert.equal(new Set(doctorFixtureModes).size, doctorFixtureModes.length);
  for (const [mode, expected] of Object.entries(policyMatrix)) {
    assert.ok(expected.executed > 0 && expected.skipped >= 1, `${mode} must account for the always-skipped policy identity`);
  }
  await assert.rejects(startDoctorFixture({mode: 'unknown'}), /invalid fixture mode/);
});
test('header-only fixture modes serve exactly the intended synthetic policy, no more', async t => {
  const served = async mode => {
    const fixture = await startDoctorFixture({mode}); t.after(fixture.close);
    const [page, worker, wasm] = await Promise.all([fetch(fixture.url), fetch(`${fixture.url}doctor-worker.mjs`), fetch(`${fixture.url}doctor-probe.wasm`)]);
    return {page, worker, wasm};
  };
  let {page} = await served('coep-credentialless');
  assert.equal(page.headers.get('cross-origin-embedder-policy'), 'credentialless');
  assert.equal(page.headers.get('cross-origin-opener-policy'), 'same-origin');
  ({page} = await served('coep-unsafe-none'));
  assert.equal(page.headers.get('cross-origin-embedder-policy'), 'unsafe-none');
  ({page} = await served('coop-popups'));
  assert.equal(page.headers.get('cross-origin-opener-policy'), 'same-origin-allow-popups');
  assert.equal(page.headers.get('cross-origin-embedder-policy'), 'require-corp');
  ({page} = await served('plain'));
  assert.equal(page.headers.get('cross-origin-opener-policy'), null);
  assert.equal(page.headers.get('cross-origin-embedder-policy'), null);
  let all = await served('report-only-csp');
  assert.equal(all.page.headers.get('content-security-policy-report-only'), "worker-src 'none'");
  assert.match(all.page.headers.get('content-security-policy'), /worker-src 'self'/);
  assert.equal(all.worker.headers.get('content-security-policy-report-only'), null);
  all = await served('worker-bad-mime');
  assert.equal(all.worker.headers.get('content-type'), 'text/plain');
  assert.equal(all.wasm.headers.get('content-type'), 'application/wasm');
  all = await served('wasm-missing');
  assert.equal(all.wasm.status, 404);
  assert.equal(all.worker.status, 200);
  all = await served('wasm-mime-params');
  assert.equal(all.wasm.headers.get('content-type'), 'application/wasm; charset=binary');
  assert.equal(all.wasm.status, 200);
  all = await served('isolated');
  assert.equal(all.wasm.headers.get('content-type'), 'application/wasm');
  for (const response of Object.values(all)) {
    assert.equal(response.headers.get('content-security-policy-report-only'), null);
    assert.doesNotMatch(response.headers.get('content-security-policy'), /'unsafe-eval'/);
  }
});
test('options reject malformed launcher arguments before any browser launch', () => {
  assert.throws(() => options(args.map(arg => arg === '/missing/chromium' ? 'chromium' : arg)), /WD_ARGUMENT/);
  assert.throws(() => options([...args, '--embed-url']), /WD_ARGUMENT/);
  assert.throws(() => options([...args, '--embed-url', '--no-sandbox']), /WD_ARGUMENT/);
  assert.throws(() => options([...args, '--embed-url', 'http://127.0.0.1:1/', '--embed-url', 'http://127.0.0.1:2/']), /WD_ARGUMENT/);
  assert.throws(() => options([...args, '--wasm-url', 'http://127.0.0.1:8124/probe.wasm']), /WD_TARGET_DENIED/);
  assert.throws(() => options([...args, '--embed-url', 'https://127.0.0.1/']), /WD_TARGET_DENIED/);
  assert.throws(() => options([...args, '--cors-url', 'http://localhost:9/']), /WD_TARGET_DENIED/);
  const config = options([...args, '--embed-url', 'http://127.0.0.1:8123/embed', '--cors-url', 'http://127.0.0.1:9124/', '--no-sandbox']);
  assert.equal(config.noSandbox, true);
  assert.equal(config.embedUrl, 'http://127.0.0.1:8123/embed');
  assert.equal(config.corsUrl, 'http://127.0.0.1:9124/');
  assert.equal(options(args).noSandbox, false);
});
test('browser launcher failures are explicit, never a passing or empty diagnostic', async t => {
  const directory = await mkdtemp(join(tmpdir(), 'khan-doctor-fake-browser-')); t.after(() => rm(directory, {recursive: true, force: true}));
  const script = async (name, body, mode = 0o755) => {
    const path = join(directory, name);
    await writeFile(path, `#!${process.execPath}\n${body}\n`); await chmod(path, mode);
    return path;
  };
  const run = browser => runDoctor({browser, url: 'http://127.0.0.1:8123/'});
  await assert.rejects(run(await script('exits-early', 'process.exit(0);')), /WD_BROWSER_START/);
  await assert.rejects(run(await script('not-executable', 'process.exit(0);', 0o644)), /WD_BROWSER_MISSING: EACCES/);
  await assert.rejects(run(await script('flood', "process.stderr.write(Buffer.alloc(2 * 1024 * 1024, 65)); setInterval(() => {}, 1000);")), /WD_OUTPUT_LIMIT/);
  await assert.rejects(run(await script('dead-endpoint', "process.stderr.write('DevTools listening on ws://127.0.0.1:9/devtools/browser/synthetic\\n'); setInterval(() => {}, 1000);")), /WD_BROWSER_CONNECT/);
});
