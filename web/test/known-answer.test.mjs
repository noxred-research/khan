import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {KnownAnswerError, assertKnownAnswers, runKnownAnswers} from './known-answer.mjs';

// FIPS 180-4 / NIST CSRC SHA-256 example vectors (published constants, not computed here).
const text = value => new TextEncoder().encode(value);
const VECTORS = [
  {id: 'sha256-empty', input: text(''), expectedHex: 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855', source: 'FIPS 180-4 SHA-256 empty message'},
  {id: 'sha256-abc', input: text('abc'), expectedHex: 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad', source: 'FIPS 180-4 Appendix B.1'},
  {id: 'sha256-448-bit', input: text('abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq'), expectedHex: '248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1', source: 'FIPS 180-4 Appendix B.2'},
];
// The executor under test stands in for a kernel; node:crypto is the independent system implementation, not a test-local copy.
const reference = async bytes => new Uint8Array(createHash('sha256').update(bytes).digest());

test('a correct executor passes every published known answer with exact accounting', async () => {
  const run = await assertKnownAnswers({name: 'sha256', vectors: VECTORS, execute: reference});
  assert.deepEqual(run.counts, {discovered: 3, executed: 3, passed: 3, failed: 0, skipped: 0, vacuous: 0});
  assert.deepEqual(run.results.map(result => result.outcome), ['passed', 'passed', 'passed']);
});

test('a wrong, truncated, throwing or non-byte executor fails and is never admitted', async () => {
  const flipped = async bytes => { const out = await reference(bytes); out[0] ^= 1; return out; };
  const truncated = async bytes => (await reference(bytes)).subarray(0, 16);
  const throwing = async () => { throw new Error('device lost'); };
  const text = async () => 'not bytes';
  for (const execute of [flipped, truncated, throwing, text]) {
    const run = await runKnownAnswers({name: 'sha256', vectors: VECTORS, execute});
    assert.deepEqual(run.counts, {discovered: 3, executed: 3, passed: 0, failed: 3, skipped: 0, vacuous: 0});
    await assert.rejects(assertKnownAnswers({name: 'sha256', vectors: VECTORS, execute}), {code: 'KAT_FAILED'});
  }
});

test('a constant-output executor is vacuous even when it matches one vector', async () => {
  const constant = async () => new Uint8Array(Buffer.from(VECTORS[1].expectedHex, 'hex'));
  const run = await runKnownAnswers({name: 'sha256', vectors: VECTORS, execute: constant});
  assert.equal(run.counts.passed, 0);
  assert.equal(run.counts.failed, 2);
  assert.equal(run.counts.vacuous, 1);
  await assert.rejects(assertKnownAnswers({name: 'sha256', vectors: VECTORS, execute: constant}), {code: 'KAT_FAILED'});
});

test('zero vectors and malformed vectors are refused and a one-nibble change of a published answer fails', async () => {
  await assert.rejects(runKnownAnswers({name: 'sha256', vectors: [], execute: reference}), {code: 'KAT_EMPTY'});
  await assert.rejects(runKnownAnswers({name: 'sha256', vectors: undefined, execute: reference}), {code: 'KAT_EMPTY'});
  await assert.rejects(runKnownAnswers({name: '', vectors: VECTORS, execute: reference}), {code: 'KAT_INPUT'});
  for (const broken of [{...VECTORS[0], source: ''}, {...VECTORS[0], expectedHex: 'XYZ'}, {...VECTORS[0], input: 'abc'}, {...VECTORS[0], id: ''}]) {
    await assert.rejects(runKnownAnswers({name: 'sha256', vectors: [broken], execute: reference}), KnownAnswerError);
  }
  await assert.rejects(runKnownAnswers({name: 'sha256', vectors: [VECTORS[0], VECTORS[0]], execute: reference}), {code: 'KAT_VECTOR'});
  const altered = [{...VECTORS[1], expectedHex: `0${VECTORS[1].expectedHex.slice(1)}`}];
  assert.deepEqual((await runKnownAnswers({name: 'sha256', vectors: altered, execute: reference})).counts, {discovered: 1, executed: 1, passed: 0, failed: 1, skipped: 0, vacuous: 0});
});

test('the executor receives a private copy of each input', async () => {
  const input = text('abc');
  const vectors = [{...VECTORS[1], input}];
  await runKnownAnswers({name: 'sha256', vectors, execute: async bytes => { bytes.fill(0); return reference(bytes); }});
  assert.deepEqual([...input], [...text('abc')]);
});
