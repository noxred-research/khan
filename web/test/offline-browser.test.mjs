import test from 'node:test';
import assert from 'node:assert/strict';
import {runOfflineBrowserQualification} from './offline-browser-driver.mjs';

// Explicit browser run. With KHAN_OFFLINE_BROWSER unset the test is skipped with that reason (the run is opt-in because it needs a
// display); with it set, a missing browser or display is a failure, never a skipped pass.
//   KHAN_OFFLINE_BROWSER=/usr/bin/google-chrome xvfb-run -a node --test --test-isolation=none khan/web/test/offline-browser.test.mjs
// KHAN_OFFLINE_HEADLESS=1 selects headless instead of a headed browser; KHAN_OFFLINE_EVIDENCE_DIR writes the JSON record.
test('actual Chrome keeps two tabs coherent and recovers from an interrupted update on the synthetic loopback fixture', {timeout: 240000, skip: process.env.KHAN_OFFLINE_BROWSER ? undefined : 'KHAN_OFFLINE_BROWSER is unset: set it to an installed absolute Chrome/Chromium path (and run under xvfb-run) to execute the real-browser offline test'}, async () => {
  const browser = process.env.KHAN_OFFLINE_BROWSER;
  assert.ok(browser, 'KHAN_OFFLINE_BROWSER must name an installed absolute Chrome/Chromium executable; missing browser is not a skipped pass');
  const evidence = await runOfflineBrowserQualification({browser, headed: process.env.KHAN_OFFLINE_HEADLESS !== '1', noSandbox: process.env.KHAN_OFFLINE_NO_SANDBOX === '1',
    evidenceDir: process.env.KHAN_OFFLINE_EVIDENCE_DIR, displayNote: process.env.KHAN_OFFLINE_DISPLAY_NOTE});
  assert.equal(evidence.result, 'passed');
  assert.deepEqual(evidence.steps.map(step => step.result), evidence.steps.map(() => 'passed'));
  assert.ok(evidence.steps.length >= 11);
  assert.match(evidence.browser.product, /^(Headless)?Chrome\//);
});
