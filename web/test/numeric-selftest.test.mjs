import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import {fileURLToPath} from 'node:url';
import {encodeRun, inputColumns, khanLayout, toBase64, wgslFor} from '../qualification/numeric-selftest-lib.mjs';
import {buildKhanKernels, rawName, validateCorpus} from '../qualification/run-numeric-selftest.mjs';
import {receiptName, validateIndex} from '../qualification/run-numeric-wasm.mjs';

const corpus = JSON.parse(readFileSync(fileURLToPath(new URL('../../conformance/numeric-selftest-v1.json', import.meta.url)), 'utf8'));

test('the committed corpus passes its own validation and covers the eight ADR-K029 operations in f32 and f16', () => {
  validateCorpus(corpus);
  const ids = corpus.operations.map(spec => spec.id);
  for (const op of ['sin', 'cos', 'exp', 'log', 'inverseSqrt', 'sqrt', 'fma', 'atan2']) for (const format of ['f32', 'f16']) assert.ok(ids.includes(`${op}.${format}`), `${op}.${format}`);
  assert.equal(new Set(ids).size, ids.length);
});

test('generated WGSL reads runtime storage data, uses the named built-in once and gates f16 behind its enable directive', () => {
  for (const spec of corpus.operations) {
    const source = wgslFor(spec);
    assert.equal(source.startsWith('enable f16;'), spec.format === 'f16', spec.id);
    assert.equal((source.match(new RegExp(`\\b${spec.op}\\(`, 'g')) ?? []).length, 1, `${spec.id}: exactly one call`);
    assert.match(source, /array<u32>/);
    assert.doesNotMatch(source, /const |override /, 'no constant inputs that a compiler could fold');
    const loads = (source.match(/let [abc] = /g) ?? []).length;
    assert.equal(loads, spec.arity, spec.id);
  }
  const fma = corpus.operations.find(spec => spec.id === 'fma.f32');
  assert.match(wgslFor(fma), /fma\(a, b, c\)/);
  assert.match(wgslFor(corpus.operations.find(spec => spec.id === 'atan2.f16')), /atan2\(a, b\)/);
  assert.match(wgslFor(corpus.operations.find(spec => spec.id === 'sin.f16')), /f16\(unpack2x16float\(in0\[i\]\)\.x\)/);
});

test('unsupported operations and arity mismatches are refused, never defaulted', () => {
  assert.throws(() => wgslFor({id: 'tan.f32', op: 'tan', format: 'f32', arity: 1}), /unsupported/);
  assert.throws(() => wgslFor({...corpus.operations[0], arity: 2}), /unsupported/);
});

test('input packing keeps the corpus patterns exactly and refuses malformed rows', () => {
  const spec = corpus.operations.find(candidate => candidate.id === 'atan2.f32');
  const [y, x, unused] = inputColumns(spec);
  assert.equal(y.length, spec.input_bits.length);
  assert.equal(y[0], parseInt(spec.input_bits[0][0], 16));
  assert.equal(x[0], parseInt(spec.input_bits[0][1], 16));
  assert.ok(unused.every(word => word === 0));
  const f16 = inputColumns(corpus.operations.find(candidate => candidate.id === 'sin.f16'))[0];
  assert.ok(f16.every(word => word <= 0xffff));
  assert.throws(() => inputColumns({...spec, input_bits: [['3f800000']]}), /expected 2/);
  assert.throws(() => inputColumns({...spec, input_bits: [['3f80', '3f800000']]}), /malformed/);
});

test('run encoding stores sparse differences and a digest over operations sorted by id', async () => {
  const first = {'b.f32': new Uint32Array([1, 2, 3]), 'a.f32': new Uint32Array([9, 9])};
  const second = {'b.f32': new Uint32Array([1, 7, 3]), 'a.f32': new Uint32Array([9, 9])};
  const encoded = await encodeRun(first, second);
  assert.deepEqual(encoded.differences, {'b.f32': {1: 7}});
  const bytes = Buffer.concat(['a.f32', 'b.f32'].map(id => Buffer.from(second[id].buffer)));
  assert.equal(encoded.sha256, createHash('sha256').update(bytes).digest('hex'));
  assert.deepEqual(Array.from(Buffer.from(toBase64(new Uint32Array([0x01020304])), 'base64')), [4, 3, 2, 1]);
});

test('a corpus that does not fix N before collection or has inconsistent rows is refused', () => {
  assert.throws(() => validateCorpus({...corpus, stability: {runs_per_session: 1, sessions: 3}}), /fix runs_per_session/);
  assert.throws(() => validateCorpus({...corpus, stability: undefined}), /fix runs_per_session/);
  assert.throws(() => validateCorpus({...corpus, operations: []}), /not a numeric-selftest corpus/);
  const broken = structuredClone(corpus); broken.operations[0].expected_bits.pop();
  assert.throws(() => validateCorpus(broken), /inconsistent/);
});

test('file names are path-safe and adapter modes are closed', () => {
  assert.equal(rawName('system-chrome', 'hardware'), 'system-chrome.numeric-hardware.raw.json');
  assert.throws(() => rawName('../x', 'hardware'), /unsafe/);
  assert.throws(() => rawName('a', 'gpu'), /adapter-mode/);
  assert.equal(receiptName('system-chrome'), 'system-chrome.wasm-browser.raw.json');
  assert.throws(() => receiptName('a/b'), /unsafe/);
});

test('the Wasm replay index must be dense and name existing files', () => {
  const index = {programs: [{index: 0, module: 'p0000.wasm', manifest: 'p0000.web.json'}, {index: 1, module: 'p0001.wasm', manifest: 'p0001.web.json'}]};
  assert.equal(validateIndex(index, () => true), index);
  assert.throws(() => validateIndex({programs: []}, () => true), /no programs/);
  assert.throws(() => validateIndex({programs: [{...index.programs[0], index: 3}]}, () => true), /dense/);
  assert.throws(() => validateIndex(index, name => name !== 'p0001.web.json'), /missing manifest/);
  assert.throws(() => validateIndex({programs: [{index: 0, module: '../x.wasm', manifest: 'm'}]}, () => true), /missing module/);
});

const khanCorpus = JSON.parse(readFileSync(fileURLToPath(new URL('../../conformance/numeric-selftest-khan-wgsl-v1.json', import.meta.url)), 'utf8'));

const EMITTED = `struct Params {
  @align(16) length: u32,
}
@group(0) @binding(0) var<storage, read> b0: array<f32>;
@group(0) @binding(1) var<storage, read> b1: array<f32>;
@group(0) @binding(2) var<storage, read_write> b2: array<f32>;
@group(0) @binding(3) var<uniform> params: Params;
@group(0) @binding(4) var<storage, read_write> fault: atomic<u32>;
@compute @workgroup_size(64, 1, 1)
fn khan_kernel_6b5f78(@builtin(global_invocation_id) id: vec3<u32>) { }
`;

test('the Khan corpus validates and every operation carries its own kernel source', () => {
  validateCorpus(khanCorpus);
  assert.deepEqual(khanCorpus.operations.map(spec => spec.id), ['khan.add.f32', 'khan.sub.f32', 'khan.mul.f32', 'khan.muladd.f32']);
  for (const spec of khanCorpus.operations) { assert.equal(spec.source, 'khan-emitted'); assert.match(spec.khan_kernel, /^kernel k_/); inputColumns(spec); }
});

test('the emitted-kernel layout is read from the WGSL text and anything unexpected is refused', () => {
  assert.deepEqual(khanLayout(EMITTED, 2), {entry: 'khan_kernel_6b5f78', buffers: [{binding: 0, access: 'read', index: 0}, {binding: 1, access: 'read', index: 1}, {binding: 2, access: 'read_write', index: 2}], uniform: 3, fault: 4});
  assert.throws(() => khanLayout(EMITTED, 3), /unexpected Khan WGSL layout/);
  assert.throws(() => khanLayout(EMITTED.replace('var<storage, read> b1', 'var<storage, read_write> b1'), 2), /access/);
  assert.throws(() => khanLayout(EMITTED.replace('@binding(1)', '@binding(7)'), 2), /dense/);
  assert.throws(() => khanLayout(EMITTED.replace(/@group\(0\) @binding\(4\)[^\n]*\n/, ''), 2), /unexpected Khan WGSL layout/);
});

test('a Khan-emitted corpus cannot be collected without a CLI to build the kernels', () => {
  assert.throws(() => buildKhanKernels(khanCorpus, undefined), /--khan/);
  assert.deepEqual(buildKhanKernels(corpus, undefined), {kernels: {}, identity: null});
});
