import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {loadTileMatmulPackage, loadSoftmaxPackage, tileMatmulPackageText, softmaxPackageText, tileMatmulReflection, softmaxReflection, tileMatmulPackageData, softmaxPackageData, TilePackageError} from '../tile-packages.mjs';
import {TILE_MATMUL_F32_W64} from '../shaders/tile-matmul-f32-w64.mjs';
import {SOFTMAX_F32_W256} from '../shaders/softmax-f32-w256.mjs';
import {generate, matmulReference, softmaxReference, digestOf, expNegApprox0, MISSING} from '../qualification/tile-reference.mjs';

const golden = JSON.parse(readFileSync(new URL('./fixtures/tile-golden.json', import.meta.url), 'utf8'));
const sha = text => createHash('sha256').update(text).digest('hex');
const utf8 = text => new TextEncoder().encode(text);

test('canonical package bytes equal the Rust emitter for every golden case', () => {
  for (const {args: [batch, m, k, n, relu], packageSha256} of golden.matmul) assert.equal(sha(tileMatmulPackageText(batch, m, k, n, relu)), packageSha256, `matmul ${batch}x${m}x${k}x${n}`);
  for (const {args: [rows, cols], packageSha256} of golden.softmax) assert.equal(sha(softmaxPackageText(rows, cols)), packageSha256, `softmax ${rows}x${cols}`);
  assert.equal(sha(TILE_MATMUL_F32_W64), golden.shaderSha256['tile-matmul']);
  assert.equal(sha(SOFTMAX_F32_W256), golden.shaderSha256.softmax);
});

test('the JavaScript references equal the Rust CPU definitions bit for bit', async () => {
  for (const {args: [batch, m, k, n, relu], outputSha256} of golden.matmul) {
    const a = generate(batch * m * k, 11, 8), b = generate(batch * k * n, 13, 8);
    const {c, fault} = matmulReference({batch, m, k, n, relu}, a, b);
    assert.equal(fault, MISSING);
    assert.equal(await digestOf(c), outputSha256, `matmul ${batch}x${m}x${k}x${n} relu=${relu}`);
  }
  for (const {args: [rows, cols], outputSha256} of golden.softmax) {
    const x = generate(rows * cols, 17, rows === 4 ? 190 : 30);
    const {y, fault} = softmaxReference(rows, cols, x);
    assert.equal(fault, MISSING);
    assert.equal(await digestOf(y), outputSha256, `softmax ${rows}x${cols}`);
  }
});

test('reference fault rules: first consuming output, nonfinite difference, empty extents', () => {
  const a = generate(9 * 7, 1, 4), b = generate(7 * 10, 2, 4), only = generate(9 * 7, 1, 4), hostileB = generate(7 * 10, 2, 4);
  a[3 * 7 + 2] = NaN;
  assert.equal(matmulReference({batch: 1, m: 9, k: 7, n: 10, relu: false}, a, b).fault, 3 * 10, 'an A element faults the first column of its row');
  hostileB[5 * 10 + 4] = Infinity;
  assert.equal(matmulReference({batch: 1, m: 9, k: 7, n: 10, relu: true}, only, hostileB).fault, 4, 'a B element faults the first row of its column');
  assert.equal(matmulReference({batch: 1, m: 9, k: 7, n: 10, relu: true}, a, hostileB).fault, 4, 'the minimum of both');
  const big = generate(2 * 4, 3, 2), ones = generate(4 * 3, 4, 2); big[0] = 3e38; ones[0] = 3e38;
  assert.equal(matmulReference({batch: 1, m: 2, k: 4, n: 3, relu: false}, big, ones).fault, 0, 'an overflowing product faults its own output');
  assert.equal(matmulReference({batch: 1, m: 0, k: 4, n: 3, relu: false}, new Float32Array(0), new Float32Array(12)).fault, MISSING);
  const x = new Float32Array(12).fill(0.5); x[9] = NaN; x[2] = Infinity;
  assert.equal(softmaxReference(3, 4, x).fault, 2);
  const wide = new Float32Array([3e38, -3e38]);
  assert.equal(softmaxReference(1, 2, wide).fault, 1, 'x - max overflows for the small element');
  assert.equal(softmaxReference(0, 5, new Float32Array(0)).fault, MISSING);
  assert.equal(expNegApprox0(-80.0001), 0);
  assert.equal(expNegApprox0(0), 1);
});

test('packages load only with the trusted digest and exact canonical bytes', async () => {
  const text = tileMatmulPackageText(2, 9, 7, 10, true), bytes = utf8(text);
  const handle = await loadTileMatmulPackage(bytes, {sha256: sha(text)});
  assert.equal(handle.snapshot().relu, true);
  assert.deepEqual(tileMatmulPackageData(handle).reflection, tileMatmulReflection(2, 9, 7, 10, true));
  await assert.rejects(loadTileMatmulPackage(bytes), {code: 'TILE_DIGEST'});
  await assert.rejects(loadTileMatmulPackage(bytes, {sha256: '0'.repeat(64)}), {code: 'TILE_DIGEST'});
  // Every tamper that keeps a self-consistent digest is rejected by the canonical-bytes check.
  const tamper = replace => {const changed = text.replace(...replace); assert.notEqual(changed, text); return changed;};
  for (const changed of [tamper(['workgroup_size(64, 1, 1)', 'workgroup_size(32, 1, 1)']), tamper(['"sharedBytes":512', '"sharedBytes":4096']), tamper(['"maxComputeWorkgroupSizeX":64', '"maxComputeWorkgroupSizeX":1']), tamper(['sep(acc + product)', 'acc + product']), tamper(['"relu":true', '"relu":false'])]) {
    await assert.rejects(loadTileMatmulPackage(utf8(changed), {sha256: sha(changed)}), {code: 'TILE_SCHEMA'});
  }
  for (const changed of [text + ' ', ' ' + text, text.replace('"schemaVersion":1,', '"schemaVersion":1,"schemaVersion":1,'), '\ufeff' + text]) await assert.rejects(loadTileMatmulPackage(utf8(changed), {sha256: sha(changed)}), {code: 'TILE_SCHEMA'});
  // Extents beyond the profile are refused before any reflection is trusted.
  for (const [batch, m, k, n] of [[0, 1, 1, 1], [65536, 1, 1, 1], [1, 524281, 1, 1], [1, 1025, 1025, 1], [1, 1, 1048577, 1]]) {
    const hostile = JSON.stringify({schemaVersion: 1, kind: 'khan-tile-matmul-package', reflection: {relu: false, shape: {batch, m, k, n}}, wgsl: ''}) + '\n';
    await assert.rejects(loadTileMatmulPackage(utf8(hostile), {sha256: sha(hostile)}), {code: 'TILE_SCHEMA'});
  }
  const soft = softmaxPackageText(5, 257);
  const loaded = await loadSoftmaxPackage(utf8(soft), {sha256: sha(soft)});
  assert.deepEqual(softmaxPackageData(loaded).reflection, softmaxReflection(5, 257));
  assert.throws(() => softmaxPackageData(handleLookalike(loaded)), {code: 'TILE_PACKAGE'});
  assert.throws(() => tileMatmulPackageData(loaded), {code: 'TILE_PACKAGE'}, 'families do not mix');
  const hostile = JSON.stringify({schemaVersion: 1, kind: 'khan-softmax-package', reflection: {shape: {rows: 1025, cols: 1025}}, wgsl: ''}) + '\n';
  await assert.rejects(loadSoftmaxPackage(utf8(hostile), {sha256: sha(hostile)}), {code: 'TILE_SCHEMA'});
  assert.ok(new TilePackageError('X', 'y') instanceof Error);
});
const handleLookalike = handle => ({kind: handle.kind, snapshot: handle.snapshot});

test('reflection limits and dispatch follow the extents', () => {
  assert.deepEqual(tileMatmulReflection(3, 17, 9, 10, false).dispatch, [2, 3, 3]);
  assert.deepEqual(tileMatmulReflection(1, 0, 9, 10, false).dispatch, [0, 0, 0]);
  assert.deepEqual(tileMatmulReflection(2, 5, 0, 6, true).dispatch, [1, 1, 2], 'K = 0 still dispatches and writes zeros');
  assert.equal(tileMatmulReflection(1, 524280, 1, 2, false).requiredLimits.maxComputeWorkgroupsPerDimension, 65535);
  assert.deepEqual(softmaxReflection(1048573, 1).dispatch, [65535, 17, 1]);
  assert.deepEqual(softmaxReflection(7, 1).dispatch, [7, 1, 1]);
  assert.equal(softmaxReflection(0, 5).privateResources, 0);
});

test('shader hygiene: no fused or approximate operations, integer division, guarded barriers', () => {
  for (const [text, barriers] of [[TILE_MATMUL_F32_W64, 2], [SOFTMAX_F32_W256, 5]]) {
    assert.equal(text.split('workgroupBarrier();').length - 1, barriers);
    for (const banned of ['fma(', 'sqrt(', 'exp(', 'exp2(', 'pow(', 'fast']) assert.ok(!text.includes(banned), banned);
    assert.ok(text.includes('fn sep('));
  }
  assert.ok(SOFTMAX_F32_W256.includes('fn div_rn(') && !SOFTMAX_F32_W256.includes('/ total'));
});
