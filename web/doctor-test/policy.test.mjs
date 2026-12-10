import test from 'node:test';
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {readFile, writeFile} from 'node:fs/promises';
import {runDoctor} from '../doctor.mjs';
import {doctorFixtureModes, startDoctorFixture} from '../doctor-fixture.mjs';
import {policyMatrix} from './policy-matrix.mjs';

// Direct runDoctor() policy matrix: no Rust CLI. A missing browser is a failure, never a skipped pass.
const browser = process.env.KHAN_DOCTOR_BROWSER;
const noSandbox = process.env.KHAN_DOCTOR_NO_SANDBOX === '1';
const evidencePath = process.env.KHAN_DOCTOR_EVIDENCE;
const summarize = checks => Object.fromEntries(Object.entries(checks).map(([name, check]) => [name, `${check.status}:${check.code}`]));

test('actual Chromium policy matrix reports expected outcomes and execution accounting for every fixture mode', {timeout: 480000}, async t => {
  assert.ok(browser, 'KHAN_DOCTOR_BROWSER must name an installed absolute Chromium executable; missing browser is not a skipped pass');
  const evidence = {schema: 'khan-web-doctor-policy-run-v1', qualification: 'experimental-local-synthetic-fixtures', browser: null, modes: {}, totals: {modes: 0, executed: 0, skipped: 0}};
  for (const mode of doctorFixtureModes) {
    await t.test(mode, async () => {
      const expected = policyMatrix[mode];
      assert.ok(expected, `fixture mode ${mode} has no expected policy outcome`);
      const fixture = await startDoctorFixture({mode});
      let trapBaseline = 0;
      try {
        if (mode === 'worker-network-denied') {
          assert.equal((await fetch(fixture.networkTrapUrl)).ok, true);
          trapBaseline = fixture.networkTrapRequests();
        }
        const report = await runDoctor({browser, noSandbox, url: fixture.url, embedUrl: fixture.embedUrl, corsUrl: fixture.corsUrl});
        evidence.browser = {build: report.browser.build, revision: report.browser.revision, flags: report.browser.flags};
        assert.equal(report.direct.status, 'measured', JSON.stringify(report.direct));
        assert.deepEqual(summarize(report.direct.checks), Object.fromEntries(Object.entries(expected.direct)));
        assert.equal(report.direct.crossOriginIsolated, expected.isolated);
        assert.deepEqual(report.direct.violations.map(event => `${event.directive}:${event.disposition}`), expected.violations);
        if (expected.embedded === 'measured') {
          assert.equal(report.embedded.status, 'measured', JSON.stringify(report.embedded));
          assert.deepEqual(summarize(report.embedded.checks), expected.direct);
          assert.equal(report.embedded.crossOriginIsolated, expected.isolated);
        } else {
          assert.equal(report.embedded.status, 'blocked');
          assert.equal(report.embedded.code, 'WD_EMBED_BLOCKED');
          assert.equal(report.embedded.crossOriginIsolated, null);
          assert.deepEqual(summarize(report.embedded.checks), {isolation: 'unmeasured:WD_EMBED_ISOLATION_UNMEASURED', worker: 'unmeasured:WD_WORKER_UNMEASURED'});
        }
        const {accounting} = report;
        assert.equal(accounting.executed, expected.executed, JSON.stringify(accounting));
        assert.equal(accounting.skipped, expected.skipped, JSON.stringify(accounting));
        assert.equal(accounting.total, expected.executed + expected.skipped);
        assert.equal(accounting.vacuous, false);
        assert.ok(accounting.skippedChecks.some(item => item.code === 'WD_POLICY_IDENTITY_UNMEASURED'), 'shipped-policy identity must remain explicitly skipped');
        if (mode === 'worker-network-denied') assert.equal(fixture.networkTrapRequests(), trapBaseline, 'Worker bypassed rejecting proxy');
        evidence.modes[mode] = {direct: summarize(report.direct.checks), embedded: report.embedded.checks ? summarize(report.embedded.checks) : report.embedded.code,
          crossOriginIsolated: report.direct.crossOriginIsolated, executed: accounting.executed, skipped: accounting.skipped,
          skippedChecks: accounting.skippedChecks.map(item => `${item.context}.${item.name}:${item.code}`)};
        evidence.totals.modes++; evidence.totals.executed += accounting.executed; evidence.totals.skipped += accounting.skipped;
      } finally { await fixture.close(); }
    });
  }
  t.after(async () => {
    if (evidencePath && evidence.totals.modes === doctorFixtureModes.length) await writeFile(evidencePath, JSON.stringify(evidence, null, 2) + '\n');
  });
});

// The Rust CLI sends doctor-browser.mjs + doctor.mjs (first import stripped) to `node --input-type=module -`.
// Reproduce that exact program shape so a duplicate top-level name or lost export cannot hide until a CLI rebuild.
async function embeddedLauncher(args) {
  const prefix = "import {probeBrowser} from './doctor-browser.mjs';\n";
  const launcher = await readFile(new URL('../doctor.mjs', import.meta.url), 'utf8');
  assert.ok(launcher.startsWith(prefix), 'doctor.mjs must keep the first-line import the CLI strips');
  const program = (await readFile(new URL('../doctor-browser.mjs', import.meta.url), 'utf8')) + launcher.slice(prefix.length);
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, ['--input-type=module', '-', ...args], {stdio: ['pipe', 'pipe', 'pipe']});
    const chunks = []; let stderr = '';
    const timer = setTimeout(() => child.kill('SIGKILL'), 50000);
    child.stdout.on('data', chunk => chunks.push(chunk));
    child.stderr.on('data', chunk => { stderr += chunk; });
    child.once('error', reject);
    child.once('close', status => { clearTimeout(timer); resolve({status, stderr, report: JSON.parse(Buffer.concat(chunks).toString())}); });
    child.stdin.end(program);
  });
}
test('CLI-shaped embedded launcher reports accounting and exits 0 or 2 from the same program text', {timeout: 120000}, async t => {
  assert.ok(browser, 'KHAN_DOCTOR_BROWSER must name an installed absolute Chromium executable');
  for (const [mode, status, executed, skipped] of [['isolated', 0, 16, 3], ['worker-denied', 2, 16, 3]]) {
    await t.test(mode, async () => {
      const fixture = await startDoctorFixture({mode});
      try {
        const run = await embeddedLauncher(['--allow-loopback', '--url', fixture.url, '--browser', browser, '--embed-url', fixture.embedUrl, '--cors-url', fixture.corsUrl, ...(noSandbox ? ['--no-sandbox'] : [])]);
        assert.equal(run.status, status, run.stderr + JSON.stringify(run.report.accounting));
        assert.deepEqual([run.report.accounting.executed, run.report.accounting.skipped, run.report.accounting.vacuous], [executed, skipped, false]);
      } finally { await fixture.close(); }
    });
  }
});
