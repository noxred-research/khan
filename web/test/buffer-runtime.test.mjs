import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile, mkdtemp, writeFile, rm} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {spawn} from 'node:child_process';
import {createBufferRuntime} from '../buffer-runtime.mjs';
import {instantiatePackage} from '../wasm-runtime.mjs';
import {createWorkerScheduler} from '../worker-runtime.mjs';
import {compilerPath, wasmFixtures} from './support.mjs';

function table(options = {}) {
  return createBufferRuntime({maxResourceBytes: 32, maxResourceHandles: 4, ...options});
}
const code = expected => error => {assert.equal(error.code, expected); return true;};

test('private buffer binding zero initializes and checks BigInt indexing before conversion', () => {
  const runtime = table(); const env = runtime.imports;
  const handle = env.khan_buffer_new(2n);
  assert.equal(typeof handle, 'bigint'); assert.ok(handle > 0n && handle < (1n << 63n));
  assert.equal(env.khan_buffer_len(handle), 2n); assert.equal(env.khan_buffer_get(handle, 0n), 0n);
  env.khan_buffer_set(handle, 1n, -9223372036854775808n);
  assert.equal(env.khan_buffer_get(handle, 1n), -9223372036854775808n);
  for (const value of [1, 9223372036854775808n, -9223372036854775809n]) {
    assert.throws(() => env.khan_buffer_set(handle, 1n, value), code('R106'));
  }
  assert.equal(env.khan_buffer_get(handle, 1n), -9223372036854775808n);
  for (const index of [-1n, 2n, 9007199254740993n, 9223372036854775807n, 0]) {
    assert.throws(() => env.khan_buffer_get(handle, index), code('R005'));
    assert.throws(() => env.khan_buffer_set(handle, index, 9n), code('R005'));
  }
  assert.deepEqual(runtime.snapshot(), {state: 'ready', liveBytes: 16, liveHandles: 1});
  assert.equal(runtime.buffers, undefined); assert.equal(runtime.handles, undefined);
  assert.ok(Object.isFrozen(runtime)); assert.ok(Object.isFrozen(env)); runtime.dispose();
});

test('buffer move rekeys ownership without allocating or retaining the previous token', () => {
  const runtime = table({maxResourceHandles: 1}); const env = runtime.imports;
  const first = env.khan_buffer_new(2n); env.khan_buffer_set(first, 0n, 17n);
  const second = env.khan_buffer_move(first); assert.notEqual(second, first);
  assert.equal(env.khan_buffer_get(second, 0n), 17n);
  for (const operation of [() => env.khan_buffer_len(first), () => env.khan_buffer_get(first, 0n),
    () => env.khan_buffer_set(first, 0n, 2n), () => env.khan_buffer_move(first), () => env.khan_buffer_drop(first, 0)]) {
    assert.throws(operation, code('R106'));
  }
  env.khan_buffer_drop(first, 1);
  assert.deepEqual(runtime.snapshot(), {state: 'ready', liveBytes: 16, liveHandles: 1});
  env.khan_buffer_drop(second, 0); env.khan_buffer_drop(second, 1);
  assert.deepEqual(runtime.snapshot(), {state: 'ready', liveBytes: 0, liveHandles: 0});
});

test('DropIfLive ignores only previously issued stale tokens from the owning table', () => {
  const left = table(); const right = table(); const first = left.imports.khan_buffer_new(0n);
  const foreign = right.imports.khan_buffer_new(0n); assert.notEqual(first, foreign);
  for (const token of [foreign, first + 1n, 0n, -1n, 1n << 63n, 1]) {
    assert.throws(() => left.imports.khan_buffer_drop(token, 1), code('R106'));
  }
  for (const conditional of [-1, 2, true, 1n]) {
    assert.throws(() => left.imports.khan_buffer_drop(first, conditional), code('R106'));
  }
  left.imports.khan_buffer_drop(first, 0);
  assert.throws(() => left.imports.khan_buffer_drop(first, 0), code('R106'));
  left.imports.khan_buffer_drop(first, 1); left.dispose(); right.dispose();
});

test('resource byte and handle budgets reject before allocation and recover after strict drop', () => {
  const runtime = table({maxResourceBytes: 16, maxResourceHandles: 2}); const env = runtime.imports;
  const first = env.khan_buffer_new(2n);
  env.khan_buffer_set(first, 0n, 43n);
  for (const length of [-1n, 3n, 9223372036854775807n, 1n << 63n, 1]) {
    assert.throws(() => env.khan_buffer_new(length), code('R105'));
  }
  const empty = env.khan_buffer_new(0n); assert.equal(env.khan_buffer_len(empty), 0n);
  assert.throws(() => env.khan_buffer_get(empty, 0n), code('R005'));
  assert.throws(() => env.khan_buffer_new(0n), code('R105'));
  assert.deepEqual(runtime.snapshot(), {state: 'ready', liveBytes: 16, liveHandles: 2});
  env.khan_buffer_drop(first, 0); env.khan_buffer_drop(empty, 0);
  const next = env.khan_buffer_new(2n); assert.notEqual(next, first);
  assert.equal(env.khan_buffer_get(next, 0n), 0n); runtime.dispose(); runtime.dispose();
  assert.deepEqual(runtime.snapshot(), {state: 'disposed', liveBytes: 0, liveHandles: 0});
  assert.throws(() => env.khan_buffer_len(next), code('R106'));
  assert.throws(() => env.khan_buffer_drop(next, 1), code('R106'));
  assert.throws(() => env.khan_buffer_new(1n), code('R106'));
});

test('binding rejects missing, invalid and excessive ceilings', () => {
  for (const maxResourceBytes of [undefined, 0, -1, 1.5, 16777217, Infinity]) {
    assert.throws(() => createBufferRuntime({maxResourceBytes, maxResourceHandles: 2}), /resource byte budget/);
  }
  for (const maxResourceHandles of [undefined, 0, -1, 1.5, 4097, Infinity]) {
    assert.throws(() => createBufferRuntime({maxResourceBytes: 8, maxResourceHandles}), /resource handle budget/);
  }
});

function u32Bytes(value) {const bytes = []; do {const next = value & 127; value >>>= 7; bytes.push(next | (value ? 128 : 0));} while (value); return bytes;}
const section = (id, payload) => [id, ...u32Bytes(payload.length), ...payload];
const stringBytes = text => {const bytes = [...new TextEncoder().encode(text)]; return [...u32Bytes(bytes.length), ...bytes];};
const moduleBytes = sections => new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, ...sections.flat()]);
function manifestFor(bytes, inputs = [], outputs = [], exportName = 'khan_6d61696e') {
  return {schema_version: 1, kind: 'khan-web-package', abi_version: 'resource-wasm-0', experimental: true,
    module: {path: 'negative.wasm', sha256: createHash('sha256').update(bytes).digest('hex')},
    feature_set: 'mvp', max_memory_bytes: 16777216, max_resource_bytes: 16777216, max_resource_handles: 4096,
    functions: {main: {export: exportName, inputs, outputs,
      callable: outputs.length <= 1 && ![...inputs, ...outputs].includes('Buffer<i64>')}}};
}
function identity(type = 0x7e) {
  return moduleBytes([section(1, [1, 0x60, 1, type, 1, type]), section(3, [1, 0]),
    section(7, [1, ...stringBytes('khan_6d61696e'), 0, 0]), section(10, [1, 4, 0, 0x20, 0, 0x0b])]);
}
function recordFor(manifest) {
  return {schema_version: 1, kind: 'khan-wasm-abi', abi_version: manifest.abi_version,
    feature_set: manifest.feature_set, max_memory_bytes: manifest.max_memory_bytes,
    ...(manifest.abi_version === 'resource-wasm-0' ? {max_resource_bytes: manifest.max_resource_bytes, max_resource_handles: manifest.max_resource_handles} : {}),
    functions: structuredClone(manifest.functions)};
}
function appendRecord(bytes, payload) {
  const encoded = typeof payload === 'string' ? new TextEncoder().encode(payload) : payload;
  const custom = section(0, [...stringBytes('khan.abi'), ...encoded]);
  const result = new Uint8Array(bytes.length + custom.length); result.set(bytes); result.set(custom, bytes.length); return result;
}
function rehash(manifest, bytes) {
  return {...manifest, module: {...manifest.module, sha256: createHash('sha256').update(bytes).digest('hex')}};
}
function boundFixture(bytes, manifest) {
  const bound = appendRecord(bytes, JSON.stringify(recordFor(manifest))); return {bytes: bound, manifest: rehash(manifest, bound)};
}
function withoutRecord(bytes) {
  let at = 8;
  const readU32 = () => {let value = 0; let shift = 0; for (;;) {const byte = bytes[at++]; value += (byte & 127) * 2 ** shift; if (!(byte & 128)) return value; shift += 7;}};
  const kept = [bytes.subarray(0, 8)];
  while (at < bytes.length) {
    const start = at; const id = bytes[at++]; const size = readU32(); const end = at + size;
    let reserved = false;
    if (id === 0) {const length = readU32(); reserved = new TextDecoder().decode(bytes.subarray(at, at + length)) === 'khan.abi';}
    if (!reserved) kept.push(bytes.subarray(start, end)); at = end;
  }
  const result = new Uint8Array(kept.reduce((size, part) => size + part.length, 0)); let offset = 0;
  for (const part of kept) {result.set(part, offset); offset += part.length;} return result;
}

test('resource metadata explicitly gates Buffer signatures and rejects forged callable flags', async () => {
  const raw = identity(); const {bytes, manifest} = boundFixture(raw, manifestFor(raw, ['Buffer<i64>'], ['Buffer<i64>']));
  const runtime = await instantiatePackage(manifest, bytes);
  assert.throws(() => runtime.call('main', [1n]), /unsupported/);
  assert.equal(runtime.snapshot().state, 'ready'); runtime.dispose();
  const forged = structuredClone(manifest); forged.functions.main.callable = true;
  await assert.rejects(instantiatePackage(forged, bytes), /callable|ABI/);
  const scalar = structuredClone(manifest); scalar.abi_version = 'scalar-wasm-0';
  delete scalar.max_resource_bytes; delete scalar.max_resource_handles;
  await assert.rejects(instantiatePackage(scalar, bytes), /signature|ABI/);
  for (const [inputs, outputs] of [[['Buffer<i64>'], ['i64']], [['i64'], ['Buffer<i64>']]]) {
    const {bytes: declaredBytes, manifest: declaration} = boundFixture(raw, manifestFor(raw, inputs, outputs));
    const internal = await instantiatePackage(declaration, declaredBytes);
    assert.throws(() => internal.call('main', [1n]), /unsupported/); internal.dispose();
    declaration.functions.main.callable = true;
    await assert.rejects(instantiatePackage(declaration, declaredBytes), /callable|ABI/);
  }
});

test('loader rejects missing or excessive resource ceilings and unknown resource ABI', async () => {
  const bytes = identity(); const base = manifestFor(bytes, ['i64'], ['i64']);
  for (const field of ['max_resource_bytes', 'max_resource_handles']) {
    const missing = {...base}; delete missing[field];
    await assert.rejects(instantiatePackage(missing, bytes), /resource/);
    for (const value of [0, -1, 1.5, field === 'max_resource_bytes' ? 16777217 : 4097]) {
      await assert.rejects(instantiatePackage({...base, [field]: value}, bytes), /resource/);
    }
  }
  await assert.rejects(instantiatePackage({...base, abi_version: 'resource-wasm-1'}, bytes), /schema|ABI/);
  await assert.rejects(instantiatePackage({...base, abi_version: 'scalar-wasm-0'}, bytes), /schema field|resource/);
});

test('noncallable Buffer exports still require exact physical Wasm signatures', async () => {
  const raw = identity(0x7f);
  assert.equal((await WebAssembly.instantiate(raw)).instance.exports.khan_6d61696e(3), 3);
  const {bytes, manifest} = boundFixture(raw, manifestFor(raw, ['Buffer<i64>'], ['Buffer<i64>']));
  await assert.rejects(instantiatePackage(manifest, bytes), /signature/);
});

test('resource host imports reject wrong physical inputs and outputs before instantiation', async () => {
  const expected = {
    khan_buffer_new: [[0x7e], [0x7e]], khan_buffer_move: [[0x7e], [0x7e]], khan_buffer_len: [[0x7e], [0x7e]],
    khan_buffer_get: [[0x7e, 0x7e], [0x7e]], khan_buffer_set: [[0x7e, 0x7e, 0x7e], []], khan_buffer_drop: [[0x7e, 0x7f], []],
  };
  for (const [name, [inputs, outputs]] of Object.entries(expected)) {
    for (const [wrongInputs, wrongOutputs] of [[[0x7f, ...inputs.slice(1)], outputs], [inputs, outputs.length ? [0x7f] : [0x7e]]]) {
      const bytes = moduleBytes([section(1, [1, 0x60, wrongInputs.length, ...wrongInputs, wrongOutputs.length, ...wrongOutputs]),
        section(2, [1, ...stringBytes('env'), ...stringBytes(name), 0, 0])]);
      assert.ok(await WebAssembly.compile(bytes));
      const manifest = manifestFor(bytes); manifest.functions = {};
      const bound = boundFixture(bytes, manifest);
      await assert.rejects(instantiatePackage(bound.manifest, bound.bytes), /host signature/);
    }
  }
});

test('a resource host import cannot be aliased as a scalar public function', async () => {
  const bytes = moduleBytes([section(1, [1, 0x60, 1, 0x7e, 1, 0x7e]),
    section(2, [1, ...stringBytes('env'), ...stringBytes('khan_buffer_new'), 0, 0]),
    section(7, [1, ...stringBytes('khan_6d61696e'), 0, 0])]);
  const bound = boundFixture(bytes, manifestFor(bytes, ['i64'], ['i64']));
  await assert.rejects(instantiatePackage(bound.manifest, bound.bytes), /host imports cannot be public/);
});

test('scalar profile cannot acquire resource imports even with a scalar public export', async () => {
  const bytes = moduleBytes([section(1, [1, 0x60, 1, 0x7e, 1, 0x7e]),
    section(2, [1, ...stringBytes('env'), ...stringBytes('khan_buffer_new'), 0, 0]),
    section(7, [1, ...stringBytes('khan_6d61696e'), 0, 0])]);
  const manifest = manifestFor(bytes, ['i64'], ['i64']); manifest.abi_version = 'scalar-wasm-0';
  delete manifest.max_resource_bytes; delete manifest.max_resource_handles;
  await assert.rejects(instantiatePackage(manifest, bytes), /host import/);
});

test('resource profile still rejects network, filesystem and foreign-module imports', async () => {
  for (const [module, name] of [['env', 'fetch'], ['wasi_snapshot_preview1', 'fd_write'], ['foreign', 'khan_buffer_new']]) {
    const bytes = moduleBytes([section(1, [1, 0x60, 1, 0x7e, 1, 0x7e]),
      section(2, [1, ...stringBytes(module), ...stringBytes(name), 0, 0])]);
    const manifest = manifestFor(bytes); manifest.functions = {};
    await assert.rejects(instantiatePackage(manifest, bytes), /host import/);
  }
});

test('resource start sections cannot allocate or output before loader validation', async () => {
  const body = [0, 0x42, 1, 0x10, 0, 0x1a, 0x42, 9, 0x41, 1, 0x10, 1, 0x0b];
  const bytes = moduleBytes([section(1, [3, 0x60, 1, 0x7e, 1, 0x7e, 0x60, 2, 0x7e, 0x7f, 0, 0x60, 0, 0]),
    section(2, [2, ...stringBytes('env'), ...stringBytes('khan_buffer_new'), 0, 0,
      ...stringBytes('env'), ...stringBytes('khan_print_i64'), 0, 1]),
    section(3, [1, 2]), section(7, [1, ...stringBytes('khan_6d61696e'), 0, 2]), section(8, [2]),
    section(10, [1, body.length, ...body])]);
  assert.ok(await WebAssembly.compile(bytes)); let output = '';
  await assert.rejects(instantiatePackage(manifestFor(bytes), bytes, {output: text => output += text}), /start sections/);
  assert.equal(output, '');
});

const fixtureRoot = new URL('../../target/wasm-tests/', import.meta.url);
async function compiledInputs() {
  wasmFixtures();
  return {manifest: JSON.parse(await readFile(new URL('resource.web.json', fixtureRoot), 'utf8')),
    bytes: new Uint8Array(await readFile(new URL('resource.wasm', fixtureRoot)))};
}

function compileTemporary(source, output, profile = 'legacy') {
  return new Promise((resolve, reject) => {
    const compiler = compilerPath();
    const child = spawn(compiler, ['build', source, '--language-profile', profile, '--target', 'wasm32-web', '-o', output], {stdio: ['ignore', 'pipe', 'pipe']});
    const stderr = []; const timer = setTimeout(() => {child.kill(); reject(new Error('Khan fixture compilation timed out'));}, 30000);
    child.stdout.resume(); child.stderr.on('data', bytes => stderr.push(bytes));
    child.on('error', error => {clearTimeout(timer); reject(error);});
    child.on('close', status => {clearTimeout(timer); status === 0 ? resolve() : reject(new Error(`Khan fixture compilation failed: ${Buffer.concat(stderr)}`));});
  });
}

test('actual compiler resource signatures cannot be relabeled to expose a raw handle', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'khan-abi-relabel-')); t.after(() => rm(dir, {recursive: true, force: true}));
  const source = join(dir, 'owners.kh'); const wasm = join(dir, 'owners.wasm');
  await writeFile(source, 'fn make()->Buffer<i64>{1 buffer.new} fn size(in b Buffer<i64>)->i64{b buffer.len} fn main(){}');
  await compileTemporary(source, wasm);
  const manifest = JSON.parse(await readFile(join(dir, 'owners.web.json'), 'utf8')); const bytes = new Uint8Array(await readFile(wasm));
  manifest.functions.make.outputs = ['i64']; manifest.functions.make.callable = true;
  manifest.functions.size.inputs = ['i64']; manifest.functions.size.callable = true;
  await assert.rejects(async () => {
    const runtime = await instantiatePackage(manifest, bytes, {output() {}});
    try {
      const handle = runtime.call('make'); assert.equal(typeof handle, 'bigint'); assert.ok(handle > 0n);
      assert.equal(runtime.call('size', [handle]), 1n);
      t.diagnostic('Metadata-only relabel exposed a real compiler-produced owner token and accepted it as i64.');
    } finally {runtime.dispose();}
  }, /embedded ABI|ABI record/);
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose());
  const outcome = await scheduler.submit({manifest, bytes, name: 'make', output() {}}).result;
  assert.equal(outcome.status, 'failed'); assert.match(outcome.error.message, /embedded ABI|ABI record/);
});

test('embedded resource profile cannot be downgraded even when no resource imports remain', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'khan-abi-profile-')); t.after(() => rm(dir, {recursive: true, force: true}));
  const source = join(dir, 'borrow.kh'); const wasm = join(dir, 'borrow.wasm');
  await writeFile(source, 'fn ignore(in b Buffer<i64>){} fn main(){}'); await compileTemporary(source, wasm);
  const manifest = JSON.parse(await readFile(join(dir, 'borrow.web.json'), 'utf8')); const bytes = new Uint8Array(await readFile(wasm));
  assert.equal(manifest.abi_version, 'resource-wasm-0');
  assert.ok(WebAssembly.Module.imports(await WebAssembly.compile(bytes)).every(item => !item.name.startsWith('khan_buffer_')));
  manifest.abi_version = 'scalar-wasm-0'; delete manifest.max_resource_bytes; delete manifest.max_resource_handles;
  manifest.functions.ignore.inputs = ['i64']; manifest.functions.ignore.callable = true;
  await assert.rejects(instantiatePackage(manifest, bytes), /embedded ABI record profile/);
});

test('reserved embedded ABI record is unique, bounded and requires valid UTF-8 JSON', async () => {
  const {manifest, bytes} = await compiledInputs();
  const raw = withoutRecord(bytes);
  await assert.rejects(instantiatePackage(rehash(manifest, raw), raw, {output() {}}), /requires embedded ABI record/);
  const duplicate = appendRecord(bytes, JSON.stringify(recordFor(manifest)));
  await assert.rejects(instantiatePackage(rehash(manifest, duplicate), duplicate, {output() {}}), /duplicate embedded ABI/);
  for (const payload of ['', '{', new Uint8Array([255]), 'null', '[]', 'false']) {
    const changed = appendRecord(raw, payload);
    await assert.rejects(instantiatePackage(rehash(manifest, changed), changed, {output() {}}), /embedded ABI record/);
  }
  const oversized = appendRecord(raw, new Uint8Array(1048577).fill(32));
  await assert.rejects(instantiatePackage(rehash(manifest, oversized), oversized, {output() {}}), /payload budget/);
});

test('embedded ABI schema and every function field match independently of object order', async () => {
  const {manifest, bytes} = await compiledInputs(); const raw = withoutRecord(bytes);
  const original = recordFor(manifest);
  const mutations = [
    record => {record.schema_version = 2;}, record => {record.kind = 'khan-web-package';},
    record => {record.unknown = 1;}, record => {delete record.max_resource_handles;},
    record => {record.max_resource_bytes = 0;}, record => {record.max_resource_handles = 4097;},
    record => {record.feature_set = 'simd';}, record => {record.functions.main.unknown = true;},
    record => {delete record.functions.main.callable;}, record => {delete record.functions.main;},
    record => {record.functions.extra = record.functions.main;}, record => {record.functions.ownership.outputs = ['f64'];},
    record => {record.functions.ownership.inputs = ['i64'];}, record => {record.functions.ownership.callable = false;},
    record => {record.functions.main.export = record.functions.ownership.export;},
  ];
  for (const mutate of mutations) {
    const record = structuredClone(original); mutate(record); const changed = appendRecord(raw, JSON.stringify(record));
    await assert.rejects(instantiatePackage(rehash(manifest, changed), changed, {output() {}}), /embedded ABI record/);
  }
  const reordered = structuredClone(manifest); reordered.module.path = 'renamed-resource.wasm';
  reordered.functions = Object.fromEntries(Object.entries(manifest.functions).reverse().map(([name, entry]) =>
    [name, {callable: entry.callable, outputs: entry.outputs, inputs: entry.inputs, export: entry.export}]));
  const runtime = await instantiatePackage(reordered, bytes, {output() {}}); assert.equal(runtime.call('ownership'), 42n); runtime.dispose();
});

test('sidecar ceilings may narrow embedded grants but cannot expand them', async () => {
  const {manifest, bytes} = await compiledInputs(); let output = '';
  const narrow = await instantiatePackage({...manifest, max_resource_bytes: 32, max_resource_handles: 1}, bytes,
    {output: text => output += text});
  narrow.call('main'); assert.equal(output, '10\n4\n4\n'); narrow.dispose();
  const raw = withoutRecord(bytes);
  for (const [field, value] of [['max_resource_bytes', 16], ['max_resource_handles', 1], ['max_memory_bytes', 65536]]) {
    const record = recordFor(manifest); record[field] = value; const changed = appendRecord(raw, JSON.stringify(record));
    await assert.rejects(instantiatePackage(rehash(manifest, changed), changed, {output() {}}), /expands embedded ABI record grant/);
  }
  const legacy = identity(); const scalar = manifestFor(legacy, ['i64'], ['i64']); scalar.abi_version = 'scalar-wasm-0';
  delete scalar.max_resource_bytes; delete scalar.max_resource_handles;
  const bound = boundFixture(legacy, scalar);
  const narrowMemory = await instantiatePackage({...bound.manifest, max_memory_bytes: 65536}, bound.bytes);
  assert.equal(narrowMemory.call('main', [17n]), 17n); narrowMemory.dispose();
});

test('legacy scalar modules remain accepted while present scalar records always bind metadata', async () => {
  const bytes = identity(); const manifest = manifestFor(bytes, ['i64'], ['i64']); manifest.abi_version = 'scalar-wasm-0';
  delete manifest.max_resource_bytes; delete manifest.max_resource_handles;
  const legacy = await instantiatePackage(manifest, bytes); assert.equal(legacy.call('main', [8n]), 8n); legacy.dispose();
  const bound = boundFixture(bytes, manifest);
  const changed = structuredClone(bound.manifest); changed.functions.main.inputs = ['f64']; changed.functions.main.outputs = ['f64'];
  await assert.rejects(instantiatePackage(changed, bound.bytes), /embedded ABI record signature/);
  const promoted = {...bound.manifest, abi_version: 'resource-wasm-0', max_resource_bytes: 8, max_resource_handles: 1};
  await assert.rejects(instantiatePackage(promoted, bound.bytes), /embedded ABI record profile/);
});

test('compiler-produced resource Wasm executes borrowed calls, moves and returned owners', async () => {
  const {manifest, bytes} = await compiledInputs(); let output = '';
  assert.equal(manifest.abi_version, 'resource-wasm-0');
  assert.equal(manifest.functions.transfer.callable, false);
  assert.deepEqual(manifest.functions.transfer.inputs, ['Buffer<i64>']);
  assert.deepEqual(manifest.functions.transfer.outputs, ['Buffer<i64>']);
  const runtime = await instantiatePackage(manifest, bytes, {output: text => output += text});
  for (const name of ['fill', 'sum', 'transfer']) {
    assert.throws(() => runtime.call(name, [1n]), /unsupported/);
  }
  assert.equal(runtime.call('ownership'), 42n); runtime.call('main');
  assert.equal(output, '10\n4\n4\n');
  assert.equal(runtime.snapshot().resource_bytes, 0); assert.equal(runtime.snapshot().resource_handles, 0);
  assert.equal(runtime.snapshot().state, 'ready');
  assert.equal(runtime.buffers, undefined); assert.equal(runtime.imports, undefined);
  assert.equal(runtime.instance, undefined); runtime.dispose();
});

test('compiler-produced lexical and loop cleanup recover resource budgets across calls', async () => {
  const {manifest, bytes} = await compiledInputs(); let output = '';
  manifest.max_resource_handles = 1;
  const runtime = await instantiatePackage(manifest, bytes, {output: text => output += text});
  for (let iteration = 0; iteration < 8; iteration++) {
    runtime.call('main'); assert.equal(runtime.snapshot().resource_handles, 0);
    assert.equal(runtime.snapshot().resource_bytes, 0);
  }
  output = ''; runtime.call('loop_cleanup'); assert.equal(output, '2097152\n');
  assert.equal(runtime.snapshot().resource_bytes, 0); assert.equal(runtime.snapshot().resource_handles, 0);
  runtime.dispose();
});

test('compiler-produced bounds and length traps poison entry and clear retained resources', async () => {
  const data = await compiledInputs();
  for (const [name, expected, prefix] of [['bounds', 'R005', ''], ['negative_length', 'R105', ''],
    ['overflow_length', 'R105', ''], ['trap_with_live', 'R005', '7\n']]) {
    let output = ''; const runtime = await instantiatePackage(data.manifest, data.bytes, {output: text => output += text});
    assert.throws(() => runtime.call(name), code(expected)); assert.equal(output, prefix);
    assert.equal(runtime.snapshot().state, 'poisoned');
    assert.equal(runtime.snapshot().resource_bytes, 0); assert.equal(runtime.snapshot().resource_handles, 0);
    assert.throws(() => runtime.call('ownership'), /poisoned/); runtime.dispose();
  }
});

test('compiler-produced resource allocation enforces the manifest ceiling and immutable copy', async () => {
  const {manifest, bytes} = await compiledInputs();
  const limited = await instantiatePackage({...manifest, max_resource_bytes: 16}, bytes, {output() {}});
  assert.throws(() => limited.call('main'), code('R105'));
  assert.equal(limited.snapshot().resource_bytes, 0); limited.dispose();
  let output = ''; const copied = await instantiatePackage(manifest, bytes, {output: text => output += text});
  manifest.max_resource_bytes = 0; manifest.max_resource_handles = 0;
  copied.call('main'); assert.equal(output, '10\n4\n4\n'); copied.dispose();
});

test('compiler-produced live-resource callback guards retain ownership and release it on failure', async () => {
  const {manifest, bytes} = await compiledInputs(); let runtime; let output = '';
  runtime = await instantiatePackage(manifest, bytes, {output(text) {
    output += text; assert.equal(runtime.snapshot().state, 'executing');
    assert.ok(runtime.snapshot().resource_bytes > 0); assert.ok(runtime.snapshot().resource_handles > 0);
    assert.throws(() => runtime.call('ownership'), /executing/);
    assert.throws(() => runtime.dispose(), /executing/);
    throw new Error('consumer failed with a live buffer');
  }});
  assert.throws(() => runtime.call('main'), code('R104')); assert.equal(output, '10\n');
  assert.equal(runtime.snapshot().state, 'poisoned'); assert.equal(runtime.snapshot().resource_bytes, 0);
  assert.equal(runtime.snapshot().resource_handles, 0); runtime.dispose();
});

test('actual Node workers load the same compiler-produced private resource binding', async t => {
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose());
  const data = await compiledInputs(); let output = '';
  const main = await scheduler.submit({...data, name: 'main', output: text => output += text}).result;
  assert.equal(main.status, 'success'); assert.equal(output, '10\n4\n4\n');
  const ownership = await scheduler.submit({...data, name: 'ownership', output() {}}).result;
  assert.equal(ownership.status, 'success'); assert.equal(ownership.value, 42n);
  const failed = await scheduler.submit({...data, name: 'bounds', output() {}}).result;
  assert.equal(failed.status, 'failed'); assert.equal(failed.error.code, 'R005');
  const internal = await scheduler.submit({...data, name: 'transfer', args: [1n], output() {}}).result;
  assert.equal(internal.status, 'failed'); assert.match(internal.error.message, /unsupported/);
});

test('terminal disposal releases reverse current ownership order and exposes only bounded byte sizes', () => {
  const runtime = table({maxResourceBytes: 128}); const env = runtime.imports;
  const first = env.khan_buffer_new(1n);
  const second = env.khan_buffer_new(2n);
  const third = env.khan_buffer_new(3n);
  const moved = env.khan_buffer_move(first);
  env.khan_buffer_set(moved, 0n, 987654321n);
  const released = runtime.dispose();
  assert.deepEqual(released, [8, 24, 16]);
  assert.ok(Object.isFrozen(released));
  assert.ok(released.every(bytes => Number.isSafeInteger(bytes) && bytes >= 0 && bytes <= 128));
  assert.deepEqual(runtime.snapshot(), {state: 'disposed', liveBytes: 0, liveHandles: 0});
  for (const token of [first, second, third, moved]) assert.throws(() => env.khan_buffer_len(token), code('R106'));
  assert.deepEqual(runtime.dispose(), []);
});

test('terminal disposal bounds its observation by live handle count including empty allocations', () => {
  const runtime = table({maxResourceHandles: 4096});
  for (let i = 0; i < 4096; i++) runtime.imports.khan_buffer_new(0n);
  assert.throws(() => runtime.imports.khan_buffer_new(0n), code('R105'));
  const released = runtime.dispose();
  assert.equal(released.length, 4096); assert.ok(released.every(bytes => bytes === 0));
  assert.equal(runtime.snapshot().liveHandles, 0);
  assert.deepEqual(runtime.dispose(), []);
});

test('real compiler nested trap releases callee then terminal caller owners through production bindings', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'khan-trap-owners-'));
  t.after(() => rm(dir, {recursive: true, force: true}));
  const source = join(dir, 'trap.kh'); const wasm = join(dir, 'trap.wasm');
  await writeFile(source, 'fn child(in b Buffer<i64>) effects [allocation trap host-io]{3 buffer.new let c b buffer.len drop 17 println trap} fn main() effects [allocation trap host-io]{1 buffer.new let a 2 buffer.new let b a child}');
  await compileTemporary(source, wasm, 'row-effects-experiment-0');
  const bytes = new Uint8Array(await readFile(wasm));
  const manifest = JSON.parse(await readFile(join(dir, 'trap.web.json'), 'utf8'));
  const runtime = table({maxResourceBytes: 128}); const base = runtime.imports;
  const releases = []; let output = '';
  const env = {...base,
    khan_buffer_drop(token, conditional) {
      const before = runtime.snapshot(); base.khan_buffer_drop(token, conditional);
      const after = runtime.snapshot();
      if (before.liveHandles > after.liveHandles) releases.push(before.liveBytes - after.liveBytes);
    },
    khan_print_i64(value, newline) {output += String(value) + (newline ? '\n' : '');},
    khan_fail(value) {
      releases.push(...runtime.dispose());
      throw Object.assign(new Error('defined guest trap'), {code: `R${String(value).padStart(3, '0')}`});
    },
  };
  const {instance} = await WebAssembly.instantiate(bytes, {env});
  assert.throws(() => instance.exports[manifest.functions.main.export](), code('R012'));
  assert.deepEqual(releases, [24, 16, 8]);
  assert.equal(output, '17\n');
  assert.deepEqual(runtime.snapshot(), {state: 'disposed', liveBytes: 0, liveHandles: 0});
  assert.deepEqual(runtime.dispose(), []);

  let publicOutput = '';
  const packaged = await instantiatePackage(manifest, bytes, {output: text => publicOutput += text});
  assert.throws(() => packaged.call('main'), code('R012'));
  assert.equal(publicOutput, '17\n');
  assert.equal(packaged.snapshot().state, 'poisoned');
  assert.equal(packaged.snapshot().resource_handles, 0);
  assert.equal(packaged.snapshot().resource_bytes, 0);
  assert.equal(packaged.dispose(), undefined); // Internal observations do not escape the loader.
});
