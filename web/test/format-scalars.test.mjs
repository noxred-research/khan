import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, readFile, writeFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {spawn} from 'node:child_process';
import {instantiatePackage} from '../wasm-runtime.mjs';
import {createWorkerScheduler} from '../worker-runtime.mjs';
import {compilerPath} from './support.mjs';

const compiler = compilerPath();
function command(program, args, {input = ''} = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(program, args, {stdio: [input ? 'pipe' : 'ignore', 'pipe', 'pipe']}); const stdout = []; const stderr = [];
    let bytes = 0; let failure;
    const timer = setTimeout(() => {failure = new Error(`${program} timed out`); child.kill();}, 30000);
    child.on('error', error => {clearTimeout(timer); reject(error);});
    const collect = destination => chunk => {
      bytes += chunk.length;
      if (bytes > 64 * 1024 * 1024) {failure = new Error('subprocess output budget exhausted'); child.kill();}
      else destination.push(chunk);
    };
    child.stdout.on('data', collect(stdout)); child.stderr.on('data', collect(stderr));
    child.on('close', status => {
      clearTimeout(timer);
      if (failure) reject(failure);
      else if (status !== 0) reject(new Error(`${program} failed (${status}): ${Buffer.concat(stderr)}`));
      else resolve(Buffer.concat(stdout).toString('utf8'));
    });
    if (child.stdin) {child.stdin.on('error', error => {failure = error;}); child.stdin.end(input);}
  });
}
async function directory(t, prefix) {
  const path = await mkdtemp(join(tmpdir(), prefix)); t.after(() => rm(path, {recursive: true, force: true})); return path;
}

test('actual source float output agrees between reference, native and production Wasm', async t => {
  const dir = await directory(t, 'khan-float-source-'); const source = join(dir, 'format.kh');
  const literals = ['0.1f32', '-0.0f32', '1e-8f64', '1e21f64', '1e-45f32', '1.17549435e-38f32',
    '3.402823466e38f32', '5e-324f64', '1.7976931348623157e308f64', '-0.0f64', '16777216f32', '9007199254740992f64',
    '1048576.25f32', '1048576.75f32', '-1048576.25f32', '1000000000000000.25f64', '-1000000000000000.25f64'];
  await writeFile(source, `fn out32(x f32){x println} fn out64(x f64){x println} fn main(){${literals.map(value => `${value} println`).join(' ')}}`);
  const expected = await command(compiler, ['run', source]);
  assert.ok(expected.startsWith('0.1\n-0\n0.00000001\n1000000000000000000000\n'));
  const native = join(dir, 'format-native'); await command(compiler, ['build', source, '--experimental-llvm', '-o', native]);
  assert.equal(await command(native, []), expected);
  const wasm = join(dir, 'format.wasm'); await command(compiler, ['build', source, '--target', 'wasm32-web', '-o', wasm]);
  const manifest = JSON.parse(await readFile(join(dir, 'format.web.json'), 'utf8')); const bytes = new Uint8Array(await readFile(wasm));
  let output = ''; const runtime = await instantiatePackage(manifest, bytes, {output: text => output += text});
  runtime.call('main'); assert.equal(output, expected); assert.equal(runtime.snapshot().output_bytes, Buffer.byteLength(expected));
  output = ''; runtime.call('out32', [NaN]); runtime.call('out32', [Infinity]); runtime.call('out64', [-Infinity]);
  assert.equal(output, 'NaN\ninf\n-inf\n'); runtime.dispose();
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose()); let workerOutput = '';
  const worker = await scheduler.submit({manifest, bytes, name: 'main', output: text => workerOutput += text}).result;
  assert.equal(worker.status, 'success'); assert.equal(workerOutput, expected); assert.equal(worker.outputBytes, Buffer.byteLength(expected));
  const budgeted = await instantiatePackage(manifest, bytes, {maxOutputBytes: 4, output() {}});
  budgeted.call('out32', [0.1]); assert.throws(() => budgeted.call('out64', [-0]), error => error.code === 'R102');
  assert.equal(budgeted.snapshot().state, 'poisoned'); budgeted.dispose();
  let guarded;
  guarded = await instantiatePackage(manifest, bytes, {output() {
    assert.throws(() => guarded.call('out32', [0.1]), /executing/);
    assert.throws(() => guarded.dispose(), /executing/); throw new Error('float consumer failed');
  }});
  assert.throws(() => guarded.call('out32', [0.1]), error => error.code === 'R104');
  assert.equal(guarded.snapshot().state, 'poisoned'); guarded.dispose();
});

test('actual resource float prints preserve budget and callback-failure cleanup', async t => {
  const dir = await directory(t, 'khan-float-resource-'); const source = join(dir, 'live.kh'); const wasm = join(dir, 'live.wasm');
  await writeFile(source, 'fn main(){1 buffer.new let b 0.1f32 println b buffer.len drop}');
  await command(compiler, ['build', source, '--target', 'wasm32-web', '-o', wasm]);
  const manifest = JSON.parse(await readFile(join(dir, 'live.web.json'), 'utf8')); const bytes = new Uint8Array(await readFile(wasm));
  assert.equal(manifest.abi_version, 'resource-wasm-0');
  const limited = await instantiatePackage(manifest, bytes, {maxOutputBytes: 3, output() {assert.fail('budget rejected output');}});
  assert.throws(() => limited.call('main'), error => error.code === 'R102');
  assert.equal(limited.snapshot().output_bytes, 0); assert.equal(limited.snapshot().resource_bytes, 0);
  assert.equal(limited.snapshot().resource_handles, 0); limited.dispose();
  let failing;
  failing = await instantiatePackage(manifest, bytes, {output(text) {
    assert.equal(text, '0.1\n'); assert.equal(failing.snapshot().resource_bytes, 8);
    assert.throws(() => failing.call('main'), /executing/); assert.throws(() => failing.dispose(), /executing/);
    throw new Error('float callback failed with a live resource');
  }});
  assert.throws(() => failing.call('main'), error => error.code === 'R104');
  assert.equal(failing.snapshot().output_bytes, 4); assert.equal(failing.snapshot().resource_bytes, 0);
  assert.equal(failing.snapshot().resource_handles, 0); assert.equal(failing.snapshot().state, 'poisoned'); failing.dispose();
});

function cases() {
  const list = []; const view = new DataView(new ArrayBuffer(8));
  const add32 = bits => {view.setUint32(0, bits, true); list.push({type: 'f32', bits: BigInt(bits >>> 0), value: view.getFloat32(0, true)});};
  const add64 = bits => {view.setBigUint64(0, bits, true); list.push({type: 'f64', bits, value: view.getFloat64(0, true)});};
  for (const bits of [0, 0x80000000, 1, 0x80000001, 0x007fffff, 0x00800000, 0x00800001,
    0x7f7fffff, 0xff7fffff, 0x7f800000, 0xff800000, 0x7fc00000, 0xffc00001, 0x3dcccccd, 0x3f800000,
    0x49800002, 0x49800006, 0xc9800002]) add32(bits);
  for (const bits of [0n, 1n, 0x8000000000000000n, 0x8000000000000001n, 0x000fffffffffffffn,
    0x0010000000000000n, 0x0010000000000001n, 0x7fefffffffffffffn, 0xffefffffffffffffn,
    0x7ff0000000000000n, 0xfff0000000000000n, 0x7ff8000000000000n, 0xfff8000000000001n,
    0x430c6bf526340002n, 0xc30c6bf526340002n, 0x4303eb97353f140an, 0xc31d846ad60ae8c1n]) add64(bits);
  for (let power = -45; power <= 38; power++) {
    view.setFloat32(0, 10 ** power, true); const bits = view.getUint32(0, true);
    for (let offset = -2; offset <= 2; offset++) if (bits + offset > 0 && bits + offset < 0x7f800000) {
      add32(bits + offset); add32((bits + offset) | 0x80000000);
    }
  }
  for (let power = -323; power <= 308; power += 13) {
    view.setFloat64(0, 10 ** power, true); const bits = view.getBigUint64(0, true);
    for (let offset = -2n; offset <= 2n; offset++) if (bits + offset > 0n && bits + offset < 0x7ff0000000000000n) {
      add64(bits + offset); add64((bits + offset) | 0x8000000000000000n);
    }
  }
  let seed = 0x4b48414e;
  const random = () => {seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0; return seed;};
  for (let index = 0; index < 25000; index++) {add32(random()); add64((BigInt(random()) << 32n) | BigInt(random()));}
  return list;
}

test('formatters match actual Rust from_bits Display for fixed-seed float bits and edges', async t => {
  const {formatF32, formatF64} = await import('../format-scalars.mjs');
  const dir = await directory(t, 'khan-rust-float-oracle-'); const source = join(dir, 'oracle.rs'); const binary = join(dir, 'oracle');
  await writeFile(source, `use std::io::{self, Read, Write};
fn main() {
 let mut input = String::new(); io::stdin().read_to_string(&mut input).unwrap();
 let mut output = io::BufWriter::new(io::stdout().lock());
 for line in input.lines() {
  let mut parts = line.split_whitespace(); let kind = parts.next().unwrap();
  let bits = u64::from_str_radix(parts.next().unwrap(), 16).unwrap();
  match kind {
   "f32" => writeln!(output, "{}", f32::from_bits(bits as u32).to_string()).unwrap(),
   "f64" => writeln!(output, "{}", f64::from_bits(bits).to_string()).unwrap(),
   _ => panic!("unknown kind")
  }
 }
}`);
  await command('rustc', ['--edition=2024', source, '-O', '-o', binary]);
  const samples = cases(); const expected = (await command(binary, [], {input: samples.map(item => `${item.type} ${item.bits.toString(16)}`).join('\n') + '\n'})).trimEnd().split('\n');
  assert.equal(expected.length, samples.length);
  const differences = [];
  samples.forEach((sample, index) => {
    const actual = sample.type === 'f32' ? formatF32(sample.value) : formatF64(sample.value);
    if (actual !== expected[index]) differences.push({type: sample.type, bits: sample.bits.toString(16), actual, expected: expected[index]});
  });
  assert.equal(differences.length, 0, JSON.stringify(differences.slice(0, 20)));
  t.diagnostic(`Compared ${samples.length} fixed-seed and edge bit patterns against rustc's actual Display.`);
});

test('formatters preserve signed zero, nonfinite spelling and fixed decimal notation', async () => {
  const {formatF32, formatF64} = await import('../format-scalars.mjs');
  assert.equal(formatF32(0.1), '0.1'); assert.equal(formatF32(-0), '-0');
  assert.equal(formatF64(-0), '-0'); assert.equal(formatF64(1e-8), '0.00000001');
  assert.equal(formatF64(1e21), '1000000000000000000000');
  assert.equal(formatF32(1048576.25), '1048576.3'); assert.equal(formatF32(1048576.75), '1048576.8');
  assert.equal(formatF64(1000000000000000.25), '1000000000000000.3');
  assert.equal(formatF64(-1000000000000000.25), '-1000000000000000.3');
  for (const format of [formatF32, formatF64]) {
    assert.equal(format(NaN), 'NaN'); assert.equal(format(Infinity), 'inf'); assert.equal(format(-Infinity), '-inf');
    assert.throws(() => format('0.1'), /number/);
  }
});
