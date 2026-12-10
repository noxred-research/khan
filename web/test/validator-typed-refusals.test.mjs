// Regression tests for the five validator defects that seeded fuzzing registered in corpus-v1.json before
// 8831e6a: each hostile input must be refused with a typed, coded error and never escape as a TypeError.
import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';
import {validateWebManifest} from '../web-manifest.mjs';
import {inspectModule} from '../wasm-features.mjs';
import {readModuleImports, validateAuthorityManifest, validateHostPackage} from '../host-authorities.mjs';
import {loadSeeds, replay} from './fuzz-validators.mjs';

const fixed = JSON.parse(readFileSync(new URL('./fixtures/fuzz/fixed-defects-v1.json', import.meta.url), 'utf8'));
const seeds = await loadSeeds();
const entry = target => fixed.entries.find(candidate => candidate.target === target);
const input = e => (e.input_kind === 'json' ? JSON.parse(e.input) : new Uint8Array(Buffer.from(e.input, 'base64')));

function refusal(run) {
  try { run(); } catch (error) { return error; }
  return assert.fail('the hostile input was accepted');
}

function assertTyped(error, expected) {
  assert.ok(error instanceof Error, 'a thrown Error');
  for (const type of [TypeError, RangeError, ReferenceError, EvalError, URIError, SyntaxError]) assert.ok(!(error instanceof type), `${error.name} is a programming-fault class`);
  assert.equal(error.constructor.name, expected.error);
  if (expected.code) assert.equal(error.code, expected.code);
  if (expected.message_prefix) assert.ok(error.message.startsWith(expected.message_prefix), error.message);
}

test('the retained reproducers are the five registered defects and their bytes are unchanged', () => {
  assert.equal(fixed.kind, 'khan-web-validator-fixed-defects');
  assert.deepEqual(fixed.entries.map(e => e.target).sort(), ['authority-manifest', 'host-package-imports', 'wasm-feature-inspector', 'wasm-import-reader', 'web-manifest']);
  for (const e of fixed.entries) {
    const stored = e.input_kind === 'json' ? e.input : Buffer.from(e.input, 'base64');
    assert.equal(createHash('sha256').update(typeof stored === 'string' ? Buffer.from(stored) : stored).digest('hex'), e.input_sha256);
    assert.ok(e.former_signature.startsWith('defect:TypeError:'));
  }
});

test('web-manifest: a non-array scheduler list is refused with M019, not a TypeError (was a.every is not a function)', () => {
  const e = entry('web-manifest');
  assertTyped(refusal(() => validateWebManifest(input(e))), e.expected_refusal);
});

test('authority-manifest: a non-array scheduler list is refused with M019, not a TypeError (was a.every is not a function)', () => {
  const e = entry('authority-manifest');
  assertTyped(refusal(() => validateAuthorityManifest(input(e))), e.expected_refusal);
});

test('host-package-imports: an invalid UTF-8 import name is refused with H005, not a TypeError', () => {
  const e = entry('host-package-imports');
  assertTyped(refusal(() => validateHostPackage(seeds.manifest, input(e))), e.expected_refusal);
});

test('wasm-import-reader: an invalid UTF-8 import name is refused with H005, not a TypeError', () => {
  const e = entry('wasm-import-reader');
  assertTyped(refusal(() => readModuleImports(input(e))), e.expected_refusal);
});

test('wasm-feature-inspector: an invalid UTF-8 name is refused with F013, not a TypeError', () => {
  const e = entry('wasm-feature-inspector');
  assertTyped(refusal(() => inspectModule(input(e))), e.expected_refusal);
});

test('every former defect classifies as a refusal through the fuzz harness, never as a defect', () => {
  for (const e of fixed.entries) {
    const observed = replay({target: e.target, input_kind: e.input_kind, input: e.input}, seeds);
    assert.ok(!observed.startsWith('defect:'), `${e.target}: ${observed}`);
  }
});

test('other non-array and non-string shapes in the scheduler list are also typed refusals', () => {
  const base = input(entry('web-manifest'));
  const requires = base.scheduler?.modes?.[0]?.requires ?? base.scheduler?.requires;
  assert.ok(requires !== undefined || base.scheduler, 'the reproducer carries a scheduler section');
  for (const hostile of [null, 0, 'main-realm', {}, {length: 1}, true]) {
    const copy = structuredClone(base);
    const holder = copy.scheduler.modes ? copy.scheduler.modes[0] : copy.scheduler;
    holder.requires = hostile;
    const error = refusal(() => validateWebManifest(copy));
    assert.ok(error instanceof Error && !(error instanceof TypeError), `${JSON.stringify(hostile)}: ${error.name}`);
  }
});
