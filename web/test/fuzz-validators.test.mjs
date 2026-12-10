import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {
  CORPUS_URL, FUZZ_ITERATIONS, FUZZ_SEED, FUZZ_WALL_MS, campaign, classify, loadSeeds, mutateBytes, mutateJson, replay, rng, sha256, targets,
} from './fuzz-validators.mjs';

const corpus = JSON.parse(readFileSync(CORPUS_URL, 'utf8'));
const seeds = await loadSeeds();
const STRICT = process.env.KHAN_FUZZ_STRICT === '1';
const TARGETS = ['web-manifest', 'authority-manifest', 'host-package-imports', 'wasm-import-reader', 'wasm-feature-inspector'];

test('the same seed reproduces the same campaign byte for byte and a different seed does not', () => {
  const first = campaign({seeds, iterations: 300});
  const second = campaign({seeds, iterations: 300});
  assert.equal(first.timedOut, false);
  assert.ok(first.executed > 1000, `executed ${first.executed}`);
  assert.equal(first.digest, second.digest);
  assert.notEqual(campaign({seed: FUZZ_SEED + 1, seeds, iterations: 300}).digest, first.digest);
  const a = rng(7), b = rng(7);
  assert.deepEqual(Array.from({length: 8}, () => a.next()), Array.from({length: 8}, () => b.next()));
});

test('the wall-clock bound stops a campaign instead of hanging it', () => {
  const stopped = campaign({seeds, iterations: 1_000_000, wallMs: 50});
  assert.equal(stopped.timedOut, true);
  assert.equal(stopped.digest, null);
  assert.ok(FUZZ_WALL_MS > 0 && FUZZ_WALL_MS <= 120000);
});

test('the full seeded campaign finds only registered defects and every other outcome is a typed refusal or acceptance', () => {
  const result = campaign({seeds, iterations: FUZZ_ITERATIONS});
  assert.equal(result.timedOut, false);
  assert.equal(result.executed + result.unparseable, TARGETS.length * FUZZ_ITERATIONS);
  const registered = new Set(corpus.entries.filter(entry => entry.kind === 'defect').map(entry => `${entry.target}|${entry.signature}`));
  const unregistered = [...new Set(result.defects.map(defect => `${defect.target}|${defect.signature}`))].filter(key => !registered.has(key));
  assert.deepEqual(unregistered, [], 'a new defect: minimize it, report a production fix and register it in the corpus');
  if (STRICT) assert.deepEqual(result.defects, [], 'KHAN_FUZZ_STRICT=1: every registered defect must be fixed in production');
  assert.equal(result.digest, campaign({seeds, iterations: FUZZ_ITERATIONS}).digest);
});

test('the retained corpus replays against the current entry points', () => {
  assert.equal(corpus.kind, 'khan-web-validator-fuzz-corpus');
  assert.equal(corpus.seed, FUZZ_SEED);
  assert.equal(corpus.iterations_per_target, FUZZ_ITERATIONS);
  for (const target of TARGETS) {
    const entries = corpus.entries.filter(entry => entry.target === target);
    assert.ok(entries.some(entry => entry.kind === 'accepted'), `${target}: an accepted input is retained`);
    assert.ok(entries.some(entry => entry.kind === 'refused'), `${target}: a refused input is retained`);
  }
  assert.ok(new Set(corpus.entries.filter(entry => entry.kind === 'refused').map(entry => entry.signature)).size >= 20);
  for (const entry of corpus.entries) {
    const stored = entry.input_kind === 'json' ? entry.input : Buffer.from(entry.input, 'base64');
    assert.equal(sha256(stored), entry.input_sha256, `${entry.target}: retained input bytes changed`);
    const observed = replay(entry, seeds);
    if (entry.kind === 'defect') {
      // An open defect must still reproduce exactly, or have been fixed into a typed refusal; anything else is a regression.
      assert.ok(observed === entry.signature || !observed.startsWith('defect:'), `${entry.target}: ${entry.signature} became ${observed}`);
      if (STRICT) assert.ok(!observed.startsWith('defect:'), `${entry.target}: ${entry.signature} is still open`);
    } else {
      assert.equal(observed, entry.signature, `${entry.target}: retained ${entry.kind} input changed outcome`);
    }
  }
});

test('no defect is registered in the corpus and none is reproduced by the full campaign or by any retained input', () => {
  assert.deepEqual(corpus.entries.filter(entry => entry.kind === 'defect'), [], 'every defect found by fuzzing is fixed in production, not registered');
  assert.deepEqual(campaign({seeds, iterations: FUZZ_ITERATIONS}).defects, []);
  for (const entry of corpus.entries) assert.ok(!replay(entry, seeds).startsWith('defect:'), `${entry.target}: ${entry.signature}`);
});

test('mutators reach many distinct validator outcomes (the campaign is not vacuous)', () => {
  const result = campaign({seeds, iterations: FUZZ_ITERATIONS});
  const distinct = Object.fromEntries(TARGETS.map(target => [target, [...result.signatures.keys()].filter(key => key.startsWith(`${target}|`)).length]));
  assert.ok(distinct['web-manifest'] >= 10 && distinct['authority-manifest'] >= 10 && distinct['wasm-feature-inspector'] >= 10, JSON.stringify(distinct));
  assert.ok(Object.values(distinct).every(count => count >= 2), JSON.stringify(distinct));
  const random = rng(1);
  assert.notDeepEqual(mutateBytes(random, seeds.wasm), seeds.wasm);
  assert.notEqual(mutateJson(random, seeds.manifest), JSON.stringify(seeds.manifest));
});

test('the classifier separates refusals from defects and bounds a slow validator', () => {
  assert.equal(classify(() => targets(seeds)['wasm-feature-inspector'].run(seeds.wasm)).signature, 'accepted');
  assert.equal(classify(() => { throw new TypeError('boom 12'); }).kind, 'defect');
  assert.equal(classify(() => { throw 'string'; }).kind, 'defect');
  const refusal = classify(() => { throw Object.assign(new Error('x'), {code: 'M001'}); });
  assert.deepEqual(refusal, {kind: 'refused', signature: 'Error:M001'});
  assert.equal(classify(() => { const end = performance.now() + 600; while (performance.now() < end); }).kind, 'defect');
});
