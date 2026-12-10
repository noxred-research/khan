import assert from 'node:assert/strict';
import test from 'node:test';
import {pilot, probeTimer, probeWebGpu, timeRegion} from './promotion-runner.mjs';

const counting = (values, phases = {execute_ns: 1}) => {
  let calls = 0;
  return {get calls() { return calls; }, async invoke() { const value = values[Math.min(calls++, values.length - 1)]; return value === 'fail' ? {failure: 'incomplete'} : {value, phases, work: {elements: 5}}; }};
};

test('a correct region records elapsed time, phase sums and completed work', async () => {
  const binding = counting([7]);
  const region = await timeRegion(binding, 7, {batch: 4});
  assert.equal(region.ok, true);
  assert.equal(binding.calls, 4);
  assert.equal(region.phases.execute_ns, 4);
  assert.equal(region.work.elements, 20);
  assert.ok(Number.isInteger(region.elapsed_ns) && region.elapsed_ns >= 0);
});

test('a wrong or incomplete result never becomes a timing', async () => {
  for (const values of [[7, 8], ['fail']]) {
    const region = await timeRegion(counting(values), 7, {batch: 3});
    assert.equal(region.ok, false);
    assert.ok(!('elapsed_ns' in region), 'failed regions expose no duration');
  }
});

test('the double control executes the production call twice and the delay control spins a measured time', async () => {
  const binding = counting([7]);
  const doubled = await timeRegion(binding, 7, {batch: 3, transform: 'double'});
  assert.equal(binding.calls, 6);
  assert.equal(doubled.work.elements, 30);
  const delayed = await timeRegion(counting([7]), 7, {batch: 1, transform: 'delay', delay_ns: 2_000_000});
  assert.ok(delayed.injected_delay_ns >= 2_000_000, 'actual delay is measured and not shorter than requested');
  assert.ok(delayed.elapsed_ns >= delayed.injected_delay_ns);
});

test('pilot doubles the batch until the region meets the minimum, retaining every attempt', async () => {
  const slow = {invoke: async () => { const end = performance.now() + 0.5; while (performance.now() < end); return {value: 1, phases: {}, work: {elements: 1}}; }};
  const result = await pilot(slow, 1, {minimum_region_ns: 3_000_000, maximum_batch: 64, pilots: 3, region_timeout_ns: 5e9});
  assert.equal(result.status, 'calibrated');
  assert.ok(result.batch >= 8, 'a 0.5 ms invocation needs at least 8 per 3 ms region');
  assert.deepEqual(result.attempts.map(a => a.batch), Array.from({length: result.attempts.length}, (_, i) => 2 ** i));
  assert.equal(result.attempts.at(-1).regions.length, 3);
});

test('a failed pilot attempt stops calibration and is not erased by a later batch', async () => {
  let calls = 0;
  const flaky = {invoke: async () => ({value: ++calls === 2 ? 99 : 1, phases: {}, work: {elements: 1}})};
  const result = await pilot(flaky, 1, {minimum_region_ns: 1e12, maximum_batch: 64, pilots: 3, region_timeout_ns: 5e9});
  assert.equal(result.status, 'failed');
  assert.equal(result.attempts.at(-1).regions.some(r => !r.ok), true);
});

test('pilot reports the batch ceiling instead of inventing a calibration', async () => {
  const result = await pilot(counting([1]), 1, {minimum_region_ns: 1e12, maximum_batch: 4, pilots: 3, region_timeout_ns: 5e9});
  assert.equal(result.status, 'batch_limit');
  assert.deepEqual(result.attempts.map(a => a.batch), [1, 2, 4]);
});

test('timer and WebGPU probes report measured facts, including absence', async () => {
  const timer = probeTimer();
  assert.ok(timer.effective_resolution_ns >= 1 && timer.positive_steps > 0);
  assert.deepEqual(await probeWebGpu(undefined), {available: false, reason: 'navigator.gpu is undefined in this engine'});
  assert.equal((await probeWebGpu({requestAdapter: async () => null})).available, false);
  const rejected = await probeWebGpu({requestAdapter: async () => { throw new Error('denied'); }});
  assert.equal(rejected.available, false);
  assert.match(rejected.reason, /denied/);
});
