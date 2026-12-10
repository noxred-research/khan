import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {instantiatePackage} from '../wasm-runtime.mjs';
import {createWorkerScheduler} from '../worker-runtime.mjs';
import {constructorFixtures} from './support.mjs';

const hash = bytes => createHash('sha256').update(bytes).digest('hex');
async function inputs() {
  constructorFixtures();
  const locator = JSON.parse(await readFile(new URL('../../target/wasm-constructor-tests/inputs.json', import.meta.url), 'utf8'));
  assert.equal(locator.schema_version, 1);
  assert.equal(hash(await readFile(locator.source)), locator.source_sha256);
  assert.equal(hash(await readFile(locator.compiler)), locator.compiler_sha256);
  const manifest = JSON.parse(await readFile(locator.manifest, 'utf8'));
  const bytes = new Uint8Array(await readFile(locator.module));
  assert.equal(hash(bytes), manifest.module.sha256);
  return {manifest, bytes};
}

test('actual constructor Wasm executes nested, ordered and distinct phantom instances with only scalar exports', async () => {
  const data = await inputs(); let output = '';
  const runtime = await instantiatePackage(data.manifest, data.bytes, {output: text => output += text});
  runtime.call('main'); assert.equal(output, '42\ntrue\n13\n');
  for (const [name, value] of [['answer',42n],['truth',true],['nested',13n],['pair_first',9n],['pair_second',true],['phantom',2n],['counted',5n]]) {
    assert.equal(runtime.call(name), value, name);
  }
  assert.equal(runtime.call('scalar', [71n]), 71n);
  const exports = WebAssembly.Module.exports(await WebAssembly.compile(data.bytes)).filter(x => x.kind === 'function').map(x => x.name).sort();
  assert.deepEqual(exports, Object.values(data.manifest.functions).map(x => x.export).sort());
  assert.equal(data.manifest.functions.aggregate, undefined);
  assert.throws(() => runtime.call('aggregate'), /unsupported/);
  assert.deepEqual(Object.keys(data.manifest.functions).sort(), ['answer','counted','main','nested','pair_first','pair_second','phantom','scalar','spin','truth']);
  const phantom = data.manifest.types.filter(x => x.identity?.declaration === 'Phantom');
  assert.equal(phantom.length, 2); assert.notEqual(phantom[0].id, phantom[1].id);
  assert.ok(phantom.every(x => x.fields.length === 0 && x.identity.arguments.length === 1));
  const pair = data.manifest.types.find(x => x.identity?.declaration === 'Pair');
  const names = new Map(data.manifest.types.filter(x => x.kind === 'primitive').map(x => [x.id, x.name]));
  assert.deepEqual(pair.identity.arguments.map(id => names.get(id)), ['i64', 'bool']);
  assert.deepEqual(pair.fields.map(f => names.get(f.type)), ['i64', 'bool']);
  assert.equal(runtime.instance, undefined); runtime.dispose();
});

test('actual constructor sidecar argument, head, layout and embedded-interface mutations reject before instance creation', async () => {
  const data = await inputs(); const original = WebAssembly.instantiate; let instances = 0;
  WebAssembly.instantiate = (...args) => { instances++; return original(...args); };
  try {
    for (const mutate of [
      m => m.types.find(x => x.identity?.declaration === 'Pair').identity.arguments.reverse(),
      m => {m.types.find(x => x.identity?.declaration === 'Box').id = '0'.repeat(64);},
      m => {m.types.find(x => x.identity?.declaration === 'Pair').identity.declaration = 'Box';},
      m => {m.types.find(x => x.identity?.declaration === 'Pair').fields.reverse();},
      m => {m.functions.answer.callable = false;},
      m => {m.functions.answer.outputs = ['bool'];},
    ]) {
      const manifest = structuredClone(data.manifest); mutate(manifest);
      await assert.rejects(instantiatePackage(manifest, data.bytes)); assert.equal(instances, 0);
    }
  } finally { WebAssembly.instantiate = original; }
});

test('actual constructor Workers copy scalar jobs and snapshot source-independent manifest and byte inputs', async t => {
  const scheduler = createWorkerScheduler({platform:'node', maxWorkers:2}); t.after(() => scheduler.dispose());
  const data = await inputs(); const answer = scheduler.submit({...data, name:'answer', output(){}});
  data.bytes.fill(0); data.manifest.types[0].id = 'f'.repeat(64); data.manifest.functions.answer.outputs = ['f64'];
  assert.equal((await answer.result).value, 42n);
  let output = ''; const main = scheduler.submit({...await inputs(), name:'main', output:text => output += text});
  const truth = scheduler.submit({...await inputs(), name:'truth', output(){}});
  assert.equal((await main.result).status, 'success'); assert.equal(output, '42\ntrue\n13\n');
  assert.equal((await truth.result).value, true);
  assert.equal((await scheduler.submit({...await inputs(), name:'counted', output(){}}).result).value, 5n);
  const hidden = await scheduler.submit({...await inputs(), name:'aggregate', output(){}}).result;
  assert.equal(hidden.status, 'failed'); assert.match(hidden.error.message, /unsupported/);
  assert.throws(() => scheduler.submit({...data, name:'scalar', args:[{value:1n}], output(){}}), /scalar Worker argument/);
  assert.equal(scheduler.snapshot().active, 0);
});

test('actual constructor-carried infinite Worker loop cancels and expires without blocking the parent', async t => {
  const scheduler = createWorkerScheduler({platform:'node', timeoutMs:10000}); t.after(() => scheduler.dispose());
  const data = await inputs(); const controller = new AbortController(); let started;
  const start = new Promise(resolve => started = resolve);
  const task = scheduler.submit({...data,name:'spin',signal:controller.signal,output:text => {assert.equal(text,'1\n'); started();}});
  await Promise.race([start, task.result.then(result => {throw Error(`loop ended before start: ${result.status}`);})]);
  let ticks = 0; const timer = setInterval(() => ticks++, 5);
  await new Promise(resolve => setTimeout(resolve, 30)); clearInterval(timer); assert.ok(ticks >= 2);
  controller.abort(); assert.equal((await task.result).status, 'cancelled'); assert.equal(scheduler.snapshot().active, 0);
  let observed = false;
  const timed = scheduler.submit({...data,name:'spin',timeoutMs:1000,output:() => {observed = true;}});
  assert.equal((await timed.result).status,'timed_out'); assert.equal(observed,true); assert.equal(scheduler.snapshot().active,0);
  assert.equal((await scheduler.submit({...data,name:'truth',output(){}}).result).value,true);
});
