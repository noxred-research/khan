import assert from 'node:assert/strict';
import test from 'node:test';
import {
  ADAPTER_MODES, BUILTIN_GROUPS, DEFAULT_QUERIES, PINNED_CTS, SOFTWARE_WEBGPU_FLAGS, addCounts, adapterLabel, countRows, countsConsistent, firstFailures,
  parseQueriesFile, receiptName, validateAdapterMode, validateMaxCases, validateQueries, verdict,
} from '../qualification/run-cts.mjs';
import {WEBGPU_FLAGS} from '../qualification/run-webgpu.mjs';

const row = (status, query = 'webgpu:a,b:f32:*') => ({query, name: `${query}x`, status, timems: 1, logs: []});
const group = (query, discovered, executed, pass, fail = 0, warn = 0, skip = 0) => ({query, discovered, executed, pass, fail, warn, skip, other: 0});

test('the default query list is exactly the eight builtin groups in f32 then f16', () => {
  assert.deepEqual(BUILTIN_GROUPS, ['sin', 'cos', 'exp', 'log', 'inversesqrt', 'sqrt', 'fma', 'atan2']);
  assert.equal(DEFAULT_QUERIES.length, 16);
  for (const [index, name] of BUILTIN_GROUPS.entries()) {
    assert.equal(DEFAULT_QUERIES[index], `webgpu:shader,execution,expression,call,builtin,${name}:f32:*`);
    assert.equal(DEFAULT_QUERIES[index + 8], `webgpu:shader,execution,expression,call,builtin,${name}:f16:*`);
  }
  assert.deepEqual(validateQueries([...DEFAULT_QUERIES]), DEFAULT_QUERIES);
  assert.match(PINNED_CTS.commit, /^[0-9a-f]{40}$/);
  assert.match(PINNED_CTS.source_tarball_sha256, /^[0-9a-f]{64}$/);
});

test('query validation rejects empty, non-string, duplicate, non-webgpu and whitespace queries', () => {
  for (const bad of [[], undefined, 'webgpu:a:b:*', [''], [7], ['unittests:a:b:*'], ['webgpu:a,b:c:* x'], ['webgpu:a\n'], ['webgpu:'], ['webgpu:a:b:*', 'webgpu:a:b:*']]) assert.throws(() => validateQueries(bad), /query|array/, JSON.stringify(bad));
  assert.deepEqual(validateQueries(['webgpu:a,b:f32:inputSource="const";vectorize=2']), ['webgpu:a,b:f32:inputSource="const";vectorize=2']);
});

test('a queries file is an array or an object with a queries array, and nothing else', () => {
  assert.deepEqual(parseQueriesFile('["webgpu:a:b:*"]'), ['webgpu:a:b:*']);
  assert.deepEqual(parseQueriesFile('{"queries":["webgpu:a:b:*"]}'), ['webgpu:a:b:*']);
  assert.throws(() => parseQueriesFile('{"queries":[]}'), /non-empty/);
  assert.throws(() => parseQueriesFile('{"q":["webgpu:a:b:*"]}'), /non-empty/);
  assert.throws(() => parseQueriesFile('not json'));
});

test('adapter mode and max-cases options are validated', () => {
  assert.deepEqual(ADAPTER_MODES, ['hardware', 'fallback-software']);
  assert.equal(validateAdapterMode('hardware'), 'hardware');
  assert.throws(() => validateAdapterMode('software'), /adapter-mode/);
  assert.equal(validateMaxCases(undefined), undefined);
  assert.equal(validateMaxCases('12'), 12);
  for (const bad of ['0', '-1', '1.5', 'x', '']) assert.throws(() => validateMaxCases(bad), /max-cases/, bad);
});

test('receipt names are path-safe and carry the requested mode', () => {
  assert.equal(receiptName('system-chrome', 'hardware'), 'system-chrome.cts-hardware.json');
  assert.equal(receiptName('playwright-1234', 'fallback-software'), 'playwright-1234.cts-fallback-software.json');
  for (const bad of ['', '../x', 'a/b', 'a..b', '.hidden', 'a b', undefined]) assert.throws(() => receiptName(bad, 'hardware'), /unsafe engine id/, String(bad));
  assert.throws(() => receiptName('system-chrome', 'gpu'), /adapter-mode/);
});

test('counts are recomputed from rows; unknown statuses are never pass', () => {
  const counts = countRows([row('pass'), row('pass'), row('fail'), row('warn'), row('skip'), row('running')], 9);
  assert.deepEqual(counts, {discovered: 9, executed: 6, pass: 2, fail: 1, warn: 1, skip: 1, other: 1});
  assert.ok(countsConsistent(counts));
  assert.ok(!countsConsistent({...counts, pass: 3}));
  const total = addCounts(counts, countRows([row('pass')], 1));
  assert.deepEqual(total, {discovered: 10, executed: 7, pass: 3, fail: 1, warn: 1, skip: 1, other: 1});
  assert.deepEqual(addCounts(), {discovered: 0, executed: 0, pass: 0, fail: 0, warn: 0, skip: 0, other: 0});
});

test('zero discovered cases is a failed run, never a pass', () => {
  assert.equal(verdict(countRows([], 0), []), 'failed-zero-discovered');
  assert.equal(verdict(countRows([], 0), [group('q', 0, 0, 0)]), 'failed-zero-discovered');
  // One empty query poisons an otherwise passing run.
  const rows = [row('pass', 'q1')];
  assert.equal(verdict(countRows(rows, 1), [group('q1', 1, 1, 1), group('q2', 0, 0, 0)]), 'failed-zero-discovered');
});

test('only a fully executed all-pass run is observed-all-passed; skip, warn, caps and failures are not', () => {
  const g = [group('q', 4, 4, 4)];
  assert.equal(verdict({discovered: 4, executed: 4, pass: 4, fail: 0, warn: 0, skip: 0, other: 0}, g), 'observed-all-passed');
  assert.equal(verdict({discovered: 4, executed: 4, pass: 3, fail: 1, warn: 0, skip: 0, other: 0}, g), 'observed-with-failures');
  assert.equal(verdict({discovered: 4, executed: 4, pass: 3, fail: 0, warn: 0, skip: 1, other: 0}, g), 'observed-with-warnings-or-skips');
  assert.equal(verdict({discovered: 4, executed: 4, pass: 3, fail: 0, warn: 1, skip: 0, other: 0}, g), 'observed-with-warnings-or-skips');
  assert.equal(verdict({discovered: 4, executed: 4, pass: 3, fail: 0, warn: 0, skip: 0, other: 1}, g), 'observed-with-failures');
  assert.equal(verdict({discovered: 4, executed: 2, pass: 2, fail: 0, warn: 0, skip: 0, other: 0}, g), 'observed-partial-capped');
  assert.equal(verdict({discovered: 4, executed: 4, pass: 4, fail: 1, warn: 0, skip: 0, other: 0}, g), 'failed-inconsistent-counts');
  assert.equal(verdict({discovered: 4, executed: 4, pass: 4, fail: 0, warn: 0, skip: 0, other: 0}, [group('q', 4, 4, 4)]), 'observed-all-passed');
});

test('a fallback or software adapter is labelled fallback-software even when hardware was requested', () => {
  const adapter = (over = {}) => ({available: true, isFallbackAdapter: false, vendor: 'nvidia', architecture: 'blackwell', device: '', description: '', ...over});
  assert.equal(adapterLabel(adapter(), 'hardware'), 'hardware');
  assert.equal(adapterLabel(adapter({isFallbackAdapter: true}), 'hardware'), 'fallback-software');
  assert.equal(adapterLabel(adapter({vendor: 'google', architecture: 'swiftshader'}), 'hardware'), 'fallback-software');
  assert.equal(adapterLabel(adapter(), 'fallback-software'), 'fallback-software');
  assert.equal(adapterLabel({available: false, reason: 'x'}, 'hardware'), 'unavailable');
  assert.equal(adapterLabel(undefined, 'hardware'), 'unavailable');
});

test('first failures list only fail and unknown rows, in order, up to the limit', () => {
  const rows = [row('pass'), row('warn'), row('skip'), {...row('fail'), name: 'f1', logs: ['m1']}, row('running'), row('fail'), row('fail')];
  assert.deepEqual(firstFailures(rows, 2).map(failure => failure.status), ['fail', 'running']);
  assert.deepEqual(firstFailures(rows, 2)[0].logs, ['m1']);
  assert.equal(firstFailures(rows).length, 4);
});

test('flag sets: hardware flags come from run-webgpu and never name the software adapter', () => {
  assert.ok(WEBGPU_FLAGS.includes('--enable-unsafe-webgpu'));
  assert.ok(!WEBGPU_FLAGS.some(flag => /swiftshader/.test(flag)));
  assert.ok(SOFTWARE_WEBGPU_FLAGS.includes('--use-webgpu-adapter=swiftshader'));
});
