import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {GpuRuntime} from '../runtime.mjs';
import {createFakeGpu} from './fake-gpu.mjs';
import {loadTileMatmulPackage, loadSoftmaxPackage, tileMatmulPackageText, softmaxPackageText} from '../tile-packages.mjs';
import {generate, matmulReference, softmaxReference, bitsOf, MISSING} from '../qualification/tile-reference.mjs';

const sha = text => createHash('sha256').update(text).digest('hex');
const matmulPackage = (batch, m, k, n, relu) => {const text = tileMatmulPackageText(batch, m, k, n, relu); return loadTileMatmulPackage(new TextEncoder().encode(text), {sha256: sha(text)});};
const softmaxPackage = (rows, cols) => {const text = softmaxPackageText(rows, cols); return loadSoftmaxPackage(new TextEncoder().encode(text), {sha256: sha(text)});};
const f32 = view => new Float32Array(view.buffer.slice(view.byteOffset, view.byteOffset + view.byteLength));
const bytesOf = values => new Uint8Array(values.buffer.slice(values.byteOffset, values.byteOffset + values.byteLength));

/** Protocol models: the JavaScript CPU definition applied to what the runtime actually bound and dispatched. Not WGSL execution. */
function tileMatmulModel(shape) {
  return ({buffers, groups}) => {
    const [a, b, c, fault, params] = buffers, words = new Uint32Array(params.bytes.buffer, 0, 4);
    assert.deepEqual([...words], [shape.m, shape.k, shape.n, shape.relu ? 1 : 0]);
    assert.deepEqual(groups, [Math.ceil(shape.n / 8), Math.ceil(shape.m / 8), shape.batch]);
    const result = matmulReference(shape, f32((a?.bytes ?? new Uint8Array(0)).subarray(0, shape.batch * shape.m * shape.k * 4)), f32((b?.bytes ?? new Uint8Array(0)).subarray(0, shape.batch * shape.k * shape.n * 4)));
    new Uint8Array(c.bytes.buffer, 0, result.c.byteLength).set(bytesOf(result.c));
    new DataView(fault.bytes.buffer).setUint32(0, Math.min(result.fault, new DataView(fault.bytes.buffer).getUint32(0, true)), true);
  };
}
function softmaxModel(rows, cols) {
  return ({buffers, groups}) => {
    const [x, y, fault, params] = buffers;
    assert.deepEqual([...new Uint32Array(params.bytes.buffer, 0, 4)], [rows, cols, 0, 0]);
    assert.deepEqual(groups, [Math.min(rows, 65535), Math.ceil(rows / 65535), 1]);
    const result = softmaxReference(rows, cols, f32(x.bytes.subarray(0, rows * cols * 4)));
    new Uint8Array(y.bytes.buffer, 0, result.y.byteLength).set(bytesOf(result.y));
    new DataView(fault.bytes.buffer).setUint32(0, Math.min(result.fault, new DataView(fault.bytes.buffer).getUint32(0, true)), true);
  };
}
async function setupMatmul(batch, m, k, n, relu, edit = () => {}) {
  const shape = {batch, m, k, n, relu}, tileMatmulPackage = await matmulPackage(batch, m, k, n, relu);
  const fake = createFakeGpu({tileMatmulModel: tileMatmulModel(shape)});
  const runtime = await GpuRuntime.create({gpu: fake.gpu, tileMatmulPackage});
  const a = generate(batch * m * k, 11, 8), b = generate(batch * k * n, 13, 8);
  edit(a, b);
  const [ha, hb, hc] = await Promise.all([[batch * m * k], [batch * k * n], [batch * m * n]].map(([length]) => runtime.createTypedStorage({elementType: 'f32', length})));
  if (a.length) await runtime.writeTileInput({tileMatmulPackage, handle: ha, bytes: bytesOf(a)});
  if (b.length) await runtime.writeTileInput({tileMatmulPackage, handle: hb, bytes: bytesOf(b)});
  if (hc && batch * m * n) await runtime.write(hc, bytesOf(new Float32Array(batch * m * n).fill(7)));
  return {runtime, fake, shape, a, b, ha, hb, hc, tileMatmulPackage, args: {tileMatmulPackage, bindings: [ha, hb, hc]}};
}

for (const [batch, m, k, n, relu] of [[1, 9, 7, 10, false], [1, 33, 129, 31, true], [3, 17, 9, 10, true], [1, 1, 5, 1, false], [2, 5, 0, 6, true], [1, 0, 5, 5, false], [1, 130, 129, 131, false]]) {
  test(`tile matmul ${batch}x${m}x${k}x${n} relu=${relu}: runtime result equals the CPU definition and releases everything`, async () => {
    const {runtime, shape, a, b, hc, ha, hb, args} = await setupMatmul(batch, m, k, n, relu);
    const baseline = runtime.snapshot().allocatedBytes;
    const result = (await runtime.submitTileMatmul(args).wait()).value;
    const want = matmulReference(shape, a, b).c;
    assert.deepEqual(Array.from(bitsOf(f32(result.outputs[0].bytes))), Array.from(bitsOf(want)));
    if (batch * m * n) assert.deepEqual(Array.from(bitsOf(f32(await runtime.read(hc)))), Array.from(bitsOf(want)));
    assert.equal(runtime.snapshot().allocatedBytes, baseline);
    for (const handle of [ha, hb, hc]) assert.equal(runtime.inspect(handle).leases, 0);
    assert.equal(runtime.inspect(hc).knownFinite, true);
    runtime.destroy();
  });
}

test('tile matmul fault: first consuming output is reported, C is invalid and private resources are released', async () => {
  const {runtime, a, ha, hc, args} = await setupMatmul(1, 9, 7, 10, false, (a, b) => { a[3 * 7 + 2] = NaN; b[5 * 10 + 8] = Infinity; });
  const baseline = runtime.snapshot().allocatedBytes;
  await assert.rejects(runtime.submitTileMatmul(args).wait(), error => error.code === 'COLLECTIVE_FAULT' && error.logicalIndex === 8 && error.faultClass === 'NonFinite');
  assert.equal(runtime.inspect(hc).validity, 'invalid');
  assert.equal(runtime.snapshot().allocatedBytes, baseline);
  assert.equal(runtime.inspect(ha).leases, 0);
  await assert.rejects(() => runtime.read(hc), {code: 'INVALID_RESULT'});
  runtime.destroy();
});

test('tile matmul admission: closed family, exact extents and types, disjoint bindings, lease conflicts', async () => {
  const x = await setupMatmul(8, 8, 8, 8, false), y = await setupMatmul(8, 8, 8, 8, false);
  assert.throws(() => x.runtime.submitTileMatmul({...x.args, tileMatmulPackage: {...x.tileMatmulPackage}}), {code: 'TILE_PACKAGE'});
  assert.throws(() => x.runtime.submitTileMatmul({...x.args, bindings: [x.ha, x.hb]}), {code: 'BINDING_COUNT'});
  assert.throws(() => x.runtime.submitTileMatmul({...x.args, bindings: [x.ha, x.ha, x.hc]}), {code: 'ALIAS_CONFLICT'});
  assert.throws(() => x.runtime.submitTileMatmul({...x.args, bindings: [x.ha, x.hb, x.ha]}), {code: 'ALIAS_CONFLICT'});
  assert.throws(() => x.runtime.submitTileMatmul({...x.args, bindings: [y.ha, x.hb, x.hc]}), {code: 'FOREIGN_HANDLE'});
  const wrong = await x.runtime.createTypedStorage({elementType: 'u32', length: 8 * 8 * 8});
  await x.runtime.write(wrong, new Uint8Array(8 * 8 * 8 * 4));
  assert.throws(() => x.runtime.submitTileMatmul({...x.args, bindings: [wrong, x.hb, x.hc]}), {code: 'TYPE_MISMATCH'});
  const short = await x.runtime.createTypedStorage({elementType: 'f32', length: 8 * 8 * 8 - 1});
  await x.runtime.write(short, new Uint8Array((8 * 8 * 8 - 1) * 4));
  assert.throws(() => x.runtime.submitTileMatmul({...x.args, bindings: [short, x.hb, x.hc]}), {code: 'BOUNDS'});
  assert.throws(() => x.runtime.submitSoftmax({softmaxPackage: x.tileMatmulPackage, bindings: [x.ha, x.hc]}), {code: 'TILE_PACKAGE'});
  const first = x.runtime.submitTileMatmul(x.args);
  assert.throws(() => x.runtime.submitTileMatmul(x.args), {code: 'LEASE_CONFLICT'});
  await first.wait();
  await x.runtime.submitTileMatmul(x.args).wait();
  // Selecting two package families, or none that matches the entry point, is refused at construction.
  await assert.rejects(GpuRuntime.create({gpu: createFakeGpu().gpu, tileMatmulPackage: x.tileMatmulPackage, softmaxPackage: await softmaxPackage(2, 3)}), {code: 'INVALID_CONSTRUCTION'});
  x.runtime.destroy(); y.runtime.destroy();
});

test('empty tile matmul extents consume no bytes and submit no GPU work', async () => {
  const {runtime, fake, args} = await setupMatmul(1, 0, 5, 5, false);
  const start = fake.calls.length;
  await runtime.submitTileMatmul(args).wait();
  assert.equal(fake.calls.slice(start).some(call => ['createBuffer', 'createShaderModule', 'dispatchWorkgroups', 'writeBuffer', 'submit'].includes(call.name)), false);
  runtime.destroy();
});

for (const [rows, cols] of [[3, 5], [5, 257], [2, 1000], [1, 4099], [7, 1], [0, 5], [5, 0]]) {
  test(`softmax ${rows}x${cols}: runtime result equals the CPU definition`, async () => {
    const pkg = await softmaxPackage(rows, cols);
    const fake = createFakeGpu({softmaxModel: softmaxModel(rows, cols)});
    const runtime = await GpuRuntime.create({gpu: fake.gpu, softmaxPackage: pkg});
    const x = generate(rows * cols, 17, 30);
    const [hx, hy] = await Promise.all([0, 1].map(() => runtime.createTypedStorage({elementType: 'f32', length: rows * cols})));
    if (rows * cols) { await runtime.writeTileInput({softmaxPackage: pkg, handle: hx, bytes: bytesOf(x)}); await runtime.write(hy, bytesOf(new Float32Array(rows * cols).fill(7))); }
    const baseline = runtime.snapshot().allocatedBytes;
    const result = (await runtime.submitSoftmax({softmaxPackage: pkg, bindings: [hx, hy]}).wait()).value;
    assert.deepEqual(Array.from(bitsOf(f32(result.outputs[0].bytes))), Array.from(bitsOf(softmaxReference(rows, cols, x).y)));
    assert.equal(runtime.snapshot().allocatedBytes, baseline);
    runtime.destroy();
  });
}

test('softmax fault: minimum faulting element, invalid output, exact admission', async () => {
  const pkg = await softmaxPackage(3, 4), fake = createFakeGpu({softmaxModel: softmaxModel(3, 4)});
  const runtime = await GpuRuntime.create({gpu: fake.gpu, softmaxPackage: pkg});
  const x = new Float32Array(12).fill(0.5); x[9] = NaN; x[2] = Infinity;
  const [hx, hy] = await Promise.all([0, 1].map(() => runtime.createTypedStorage({elementType: 'f32', length: 12})));
  await runtime.writeTileInput({softmaxPackage: pkg, handle: hx, bytes: bytesOf(x)}); await runtime.write(hy, bytesOf(new Float32Array(12)));
  await assert.rejects(runtime.submitSoftmax({softmaxPackage: pkg, bindings: [hx, hy]}).wait(), error => error.code === 'COLLECTIVE_FAULT' && error.logicalIndex === 2);
  assert.equal(runtime.inspect(hy).validity, 'invalid');
  assert.throws(() => runtime.submitSoftmax({softmaxPackage: pkg, bindings: [hx, hx]}), {code: 'ALIAS_CONFLICT'});
  // Ordinary writes still refuse nonfinite f32; only the explicit tile bit upload carries them.
  await assert.rejects(() => runtime.write(hx, bytesOf(x)), {code: 'NUMERIC_DOMAIN'});
  await assert.rejects(() => runtime.writeTileInput({softmaxPackage: pkg, tileMatmulPackage: pkg, handle: hx, bytes: bytesOf(x)}), {code: 'INVALID_CONSTRUCTION'});
  runtime.destroy();
  assert.equal(MISSING, 4294967295);
});
