import {test} from 'node:test';
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {existsSync, mkdtempSync, readFileSync, readdirSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {runCpuCorpus} from '../qualification/cpu-corpus-runner.mjs';
import {compilerPath} from './support.mjs';

// Builds the browser CPU corpus with the production CLI and runs it in Node (a V8 control, not a browser),
// then validates the retained per-engine receipts. KHAN_WASM_TEST_CLI selects a compiler outside target/debug.
const web = new URL('../', import.meta.url);
const cli = compilerPath();
const receipts = new URL('../../evidence/web/cpu-handoff/', import.meta.url);

test('Node control runs every lexical case directly and in a Worker, feature bundles and mutants', async () => {
  assert.ok(existsSync(cli), `compiler not built: ${cli}`);
  const out = mkdtempSync(join(tmpdir(), 'khan-cpu-corpus-'));
  try {
    execFileSync('node', [fileURLToPath(new URL('qualification/build-corpus.mjs', web)), '--khan', cli, '--out', out], {stdio: 'pipe'});
    const corpus = JSON.parse(readFileSync(join(out, 'corpus.json'), 'utf8'));
    assert.equal(corpus.lexical.length, 24);
    assert.deepEqual(corpus.compile_time.map(entry => [entry.id, entry.observed_codes]), [['record-containing-sum-native-refusal', ['NV003']]]);
    const report = await runCpuCorpus(corpus, async path => new Uint8Array(readFileSync(join(out, path))), {platform: 'node'});
    assert.equal(report.counts.failed, 0, JSON.stringify(report.counts));
    assert.equal(report.counts.worker_cells, 24);
    for (const row of report.lexical) assert.equal(row.direct.status, 'passed', row.id);
    for (const bundle of report.features) {
      assert.equal(bundle.forced_scalar.value.selected, 'mvp');
      assert.deepEqual(bundle.forced_scalar.fetched, ['mvp'], 'forced scalar fetches only the baseline');
    }
    assert.deepEqual(report.mutants.map(mutant => [mutant.id, mutant.engine_validates_mutant, mutant.loader]), [
      ['simd-opcode', true, 'refused'], ['atomic-opcode', true, 'refused'], ['shared-memory-flag', true, 'refused'],
    ]);
  } finally {
    rmSync(out, {recursive: true, force: true});
  }
});

test('forced-wrong expectation is reported as a failure, not a pass', async () => {
  const out = mkdtempSync(join(tmpdir(), 'khan-cpu-corpus-'));
  try {
    execFileSync('node', [fileURLToPath(new URL('qualification/build-corpus.mjs', web)), '--khan', cli, '--out', out], {stdio: 'pipe'});
    const corpus = JSON.parse(readFileSync(join(out, 'corpus.json'), 'utf8'));
    corpus.lexical = corpus.lexical.slice(0, 1);
    corpus.lexical[0].expected = {...corpus.lexical[0].expected, stdout: 'not the output\n'};
    const report = await runCpuCorpus(corpus, async path => new Uint8Array(readFileSync(join(out, path))), {platform: 'node', worker: false});
    assert.equal(report.lexical[0].direct.status, 'failed');
    assert.ok(report.counts.failed >= 1);
  } finally {
    rmSync(out, {recursive: true, force: true});
  }
});

test('retained engine receipts are internally consistent and never claim qualification', () => {
  const index = JSON.parse(readFileSync(new URL('index.json', receipts), 'utf8'));
  assert.equal(index.kind, 'khan-browser-cpu-handoff-index');
  assert.equal(index.qualification, 'not-qualified');
  assert.equal(index.publication_authorized, false);
  const files = readdirSync(receipts).filter(name => name.endsWith('.json') && name !== 'index.json').sort();
  assert.deepEqual(index.receipts.map(entry => entry.file).sort(), files);
  for (const entry of index.receipts) {
    const receipt = JSON.parse(readFileSync(new URL(entry.file, receipts), 'utf8'));
    assert.equal(receipt.kind, 'khan-browser-cpu-handoff-receipt');
    assert.equal(receipt.qualification, 'not-qualified');
    assert.equal(receipt.publication_authorized, false);
    assert.match(receipt.scope, /no GPU/);
    assert.equal(receipt.status, entry.status);
    assert.equal(receipt.corpus.compiler.sha256, index.compiler_sha256);
    assert.equal(receipt.corpus.source_corpus.sha256, index.source_corpus_sha256);
    if (receipt.status === 'unmeasured') {
      assert.ok(receipt.reason || Object.values(receipt.passes).every(pass => pass.reason), `${entry.file} needs a reason`);
      continue;
    }
    assert.ok(receipt.engine.user_agent && receipt.engine.executable);
    for (const [name, pass] of Object.entries(receipt.passes)) {
      if (pass.status === 'unmeasured') { assert.ok(pass.reason); continue; }
      assert.deepEqual(pass.unexpected_loopback_requests, [], `${entry.file}/${name} made unexpected requests`);
      assert.equal(pass.counts.passed + pass.counts.failed, pass.counts.cells);
      assert.equal(pass.counts.failed, pass.failures.length, `${entry.file}/${name}`);
      assert.equal(pass.status, pass.counts.failed ? 'observed-with-failures' : 'observed-all-passed');
      assert.equal(pass.cases.length, receipt.corpus.lexical_cases);
      assert.equal(pass.cross_origin_isolated, name === 'isolated');
      // Selection must follow the probes of that engine and pass, never the browser brand.
      const {features} = pass.probes;
      const threads = pass.cross_origin_isolated && features.atomics && features['bulk-memory'] && features['shared-memory'];
      const expected = threads ? 'threads' : features.simd128 ? 'simd128' : 'mvp';
      if (pass.counts.failed === 0) assert.equal(pass.selection.add.real_selection, expected, `${entry.file}/${name}`);
      if (name === 'plain') assert.notEqual(pass.selection.add.real_selection, 'threads', 'a non-isolated origin never selects threads');
      assert.equal(pass.selection.add.forced_scalar, 'mvp');
    }
  }
  assert.ok(index.unmeasured_gates.length >= 4);
  for (const gate of index.unmeasured_gates) assert.ok(gate.id && gate.reason, 'gate needs id and reason');
});
