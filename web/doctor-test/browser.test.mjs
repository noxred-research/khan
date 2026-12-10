import test from 'node:test';
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import {runDoctor} from '../doctor.mjs';
import {startDoctorFixture} from '../doctor-fixture.mjs';

const browser = process.env.KHAN_DOCTOR_BROWSER;
const noSandbox = process.env.KHAN_DOCTOR_NO_SANDBOX === '1';
const cli = process.env.KHAN_CLI ?? fileURLToPath(new URL('../../target/debug/khan',import.meta.url));
function invoke(args) {
  return new Promise((resolve,reject) => {
    const child = spawn(cli,args,{stdio:['ignore','pipe','pipe']});
    const chunks = []; let size = 0; let failure;
    const timer = setTimeout(() => {failure = new Error('doctor CLI deadline exceeded'); child.kill('SIGKILL');},50000);
    child.stdout.on('data',chunk => {size += chunk.length; if (size > 1024 * 1024) {failure = new Error('doctor CLI output exceeded budget'); child.kill('SIGKILL');} else chunks.push(chunk);});
    child.stderr.resume();
    child.once('error',error => {clearTimeout(timer); reject(error);});
    child.once('close',status => {clearTimeout(timer); if (failure) reject(failure); else resolve({status,report:JSON.parse(Buffer.concat(chunks).toString())});});
  });
}

test('actual Chromium deployment diagnostics preserve allowed and denied policies',{timeout:240000},async t => {
  assert.ok(browser,'KHAN_DOCTOR_BROWSER must name an installed absolute Chromium executable; missing browser is not a skipped pass');
  await t.test('CLI executes isolated direct and embedded Worker/Wasm and CORS probes',async () => {
    const fixture = await startDoctorFixture();
    try {
      const {status,report} = await invoke(['web','doctor','--allow-loopback','--url',fixture.url,'--browser',browser,
        '--embed-url',fixture.embedUrl,'--cors-url',fixture.corsUrl,...(noSandbox ? ['--no-sandbox'] : [])]);
      assert.equal(status,0,JSON.stringify(report));
      assert.equal(report.direct.crossOriginIsolated,true);
      assert.equal(report.embedded.crossOriginIsolated,true);
      assert.equal(report.embedded.embedded,true);
      for (const context of [report.direct,report.embedded]) {
        assert.equal(context.checks.wasm.code,'WD_WASM_EXECUTED');
        assert.equal(context.checks.worker.code,'WD_WORKER_EXECUTED');
        assert.equal(context.checks.cors.code,'WD_CORS_ALLOWED');
        assert.equal(context.checks.coop.status,'passed');
        assert.equal(context.checks.coep.status,'passed');
      }
      assert.match(report.browser.build,/(Chrome|Chromium)\//);
      assert.ok(report.browser.revision);
      assert.ok(report.browser.flags.includes('--headless=new'));
      assert.ok(report.browser.flags.some(flag => flag.startsWith('--user-data-dir=')));
      assert.equal(report.browser.qualification,'experimental');
      assert.equal(report.browser.flags.includes('--no-sandbox'),noSandbox);
      assert.ok(!report.browser.flags.some(flag => /disable-web-security|enable-unsafe-webgpu|isolate-origins/.test(flag)));
    } finally {await fixture.close();}
  });
  for (const mode of ['plain','worker-denied','wasm-denied','worker-wasm-denied','bad-mime','embed-denied','cors-denied','worker-network-denied']) {
    await t.test(mode,async () => {
      const fixture = await startDoctorFixture({mode});
      let trapBaseline = 0;
      try {
        if (mode === 'worker-network-denied') {
          const calibration = await fetch(fixture.networkTrapUrl);
          assert.equal(calibration.ok,true);
          trapBaseline = fixture.networkTrapRequests();
          assert.equal(trapBaseline,1,'Synthetic loopback trap must observe a real calibration request');
        }
        const report = await runDoctor({browser,noSandbox,url:fixture.url,embedUrl:fixture.embedUrl,corsUrl:fixture.corsUrl});
        assert.equal(report.direct.status,'measured',JSON.stringify(report));
        assert.equal(report.accounting.vacuous,false);
        assert.ok(report.accounting.executed >= 8 && report.accounting.skipped >= 1,JSON.stringify(report.accounting));
        const checks = report.direct.checks;
        if (mode === 'plain') {
          assert.equal(report.direct.crossOriginIsolated,false);
          assert.equal(report.embedded.crossOriginIsolated,false);
          assert.equal(checks.isolation.code,'WD_NOT_ISOLATED');
          assert.equal(checks.coop.status,'missing');
          assert.equal(checks.coep.status,'missing');
          assert.equal(checks.worker.code,'WD_WORKER_EXECUTED');
          assert.equal(checks.wasm.code,'WD_WASM_EXECUTED');
        } else if (mode === 'worker-denied') {
          assert.equal(checks.worker.status,'blocked');
          assert.equal(checks.worker.code,'WD_WORKER_CSP');
          assert.ok(report.direct.violations.some(event => event.directive === 'worker-src' && event.disposition === 'enforce'));
          assert.equal(checks.wasm.status,'passed');
        } else if (mode === 'wasm-denied') {
          assert.equal(checks.wasm.status,'blocked');
          assert.equal(checks.worker.code,'WD_WORKER_WASM');
          assert.equal(checks.csp.code,'WD_CSP_BLOCKED');
        } else if (mode === 'worker-wasm-denied') {
          assert.equal(checks.wasm.status,'passed');
          assert.equal(checks.worker.code,'WD_WORKER_WASM');
        } else if (mode === 'bad-mime') {
          assert.equal(checks.mime.status,'blocked');
          assert.equal(checks.wasm.code,'WD_WASM_MIME');
          assert.equal(checks.worker.code,'WD_WORKER_WASM');
        } else if (mode === 'embed-denied') {
          assert.equal(report.embedded.status,'blocked');
          assert.equal(report.embedded.code,'WD_EMBED_BLOCKED');
          assert.equal(checks.worker.status,'passed');
        } else if (mode === 'cors-denied') {
          assert.equal(checks.cors.code,'WD_CORS_BLOCKED');
          assert.equal(checks.worker.status,'passed');
        } else if (mode === 'worker-network-denied') {
          assert.equal(checks.worker.code,'WD_WORKER_EXECUTED');
          assert.equal(checks.wasm.code,'WD_WASM_EXECUTED');
          assert.equal(fixture.networkTrapRequests(),trapBaseline,'Worker bypassed rejecting proxy and reached synthetic 127.0.0.2 destination');
          assert.equal(report.networkBoundary.workers,'owned rejecting proxy');
          assert.ok(report.browser.flags.includes('--proxy-bypass-list=<-loopback>;127.0.0.1;[::1]'));
        }
      } finally {await fixture.close();}
    });
  }
  await t.test('sandboxed frame never claims isolated Worker execution',async () => {
    const fixture = await startDoctorFixture();
    try {
      const report = await runDoctor({browser,noSandbox,url:fixture.url,embedUrl:fixture.sandboxUrl});
      assert.equal(report.direct.checks.worker.status,'passed');
      if (report.embedded.status === 'measured') {
        assert.equal(report.embedded.crossOriginIsolated,false);
        assert.equal(report.embedded.checks.worker.status,'blocked');
      } else {
        assert.equal(report.embedded.status,'blocked',JSON.stringify(report.embedded));
        assert.equal(report.embedded.code,'WD_EMBED_BLOCKED');
        assert.equal(report.embedded.crossOriginIsolated,null);
        const sandboxEvidence = report.embedded.embeddingElements?.some(element => element.sandboxTokens
          && !element.sandboxTokens.includes('allow-same-origin'));
        const policyEvidence = report.embedded.issues?.some(issue => !issue.reportOnly
          && (issue.directive === 'frame-ancestors' || issue.reason));
        assert.ok(sandboxEvidence || policyEvidence,'Blocked frame requires observed sandbox or browser policy evidence');
      }
    } finally {await fixture.close();}
  });
  await t.test('absent iframe stays missing rather than being called a policy denial',async () => {
    const fixture = await startDoctorFixture();
    try {
      const report = await runDoctor({browser,noSandbox,url:fixture.url,embedUrl:`${fixture.url}empty-embed`});
      assert.equal(report.direct.checks.worker.status,'passed');
      assert.equal(report.embedded.status,'missing',JSON.stringify(report.embedded));
      assert.equal(report.embedded.code,'WD_EMBED_MISSING');
      assert.deepEqual(report.embedded.embeddingElements,[]);
      assert.equal(report.embedded.crossOriginIsolated,null);
      assert.equal(report.embedded.checks.isolation.status,'unmeasured');
      assert.equal(report.embedded.checks.worker.status,'unmeasured');
    } finally {await fixture.close();}
  });
  await t.test('CLI denial returns nonzero and retains actionable browser report',async () => {
    const fixture = await startDoctorFixture({mode:'worker-denied'});
    try {
      const {status,report} = await invoke(['web','doctor','--allow-loopback','--url',fixture.url,'--browser',browser,...(noSandbox ? ['--no-sandbox'] : [])]);
      assert.notEqual(status,0);
      assert.equal(report.direct.checks.worker.status,'blocked');
      assert.equal(report.embedded.code,'WD_EMBED_UNMEASURED');
      assert.equal(report.direct.checks.cors.code,'WD_CORS_UNMEASURED');
    } finally {await fixture.close();}
  });
});
