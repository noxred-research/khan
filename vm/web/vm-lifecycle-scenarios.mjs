// Engine-neutral CPU VM authority / fuel / resume lifecycle scenarios (P012-T02). They run inside a real browser page
// (vm-lifecycle-page.mjs, driven by vm-lifecycle-run.mjs) against the shipped loader, the shipped module Worker and the
// pinned Wasm artifact, and compare every observation with the native CPU session recorded in target/wasm-corpus.json.
// A scenario reports what was observed; nothing is inferred and a failing scenario is retained, never retried away.
import { createSession } from './loader.mjs';
import { createWorkerSession } from './worker-host.mjs';
import { ABI, LIMITS, inspectModule } from './contract.mjs';

const canonical = value => JSON.stringify(value, (_, v) => (v && typeof v === 'object' && !Array.isArray(v) ? Object.fromEntries(Object.keys(v).sort().map(k => [k, v[k]])) : v));
const same = (a, b) => canonical(a) === canonical(b);
const hex = bytes => Array.from(bytes, b => b.toString(16).padStart(2, '0')).join('');
const message = error => String(error?.message ?? error);
const refusal = async action => { try { await action(); return 'accepted'; } catch (error) { return message(error); } };
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));

function sections(raw) {
  let at = 8;
  const leb = () => { let n = 0, shift = 0, b; do { b = raw[at++]; n += (b & 127) * 2 ** shift; shift += 7; } while (b & 128); return n; };
  const result = [];
  while (at < raw.length) { const start = at, id = raw[at++], size = leb(), body = at; at += size; result.push({ start, id, body, end: at }); }
  return result;
}

export async function runVmLifecycle(env) {
  const { manifest, corpus, moduleBytes } = env;
  const named = name => { const c = corpus.cases.find(x => x.name === name); if (!c) throw new Error(`missing corpus case ${name}`); return c; };
  const options = (c = named('add')) => {
    const copy = structuredClone(c.options);
    return { moduleBytes: moduleBytes.slice(), moduleSha256: manifest.module_sha256, ...copy, bytecode: Uint8Array.from(copy.bytecode) };
  };
  const pin = async bytes => hex(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)));
  const repinned = async mutate => { const p = options(); p.moduleBytes = mutate(p.moduleBytes); p.moduleSha256 = await pin(p.moduleBytes); return p; };
  const results = [];
  const record = async (id, body) => {
    const started = env.now();
    let row;
    try { const { pass, detail } = await body(); row = { id, status: pass ? 'passed' : 'failed', detail }; }
    catch (error) { row = { id, status: 'failed', detail: `exception ${error?.name}: ${message(error)}` }; }
    row.ms = Math.round((env.now() - started) * 10) / 10;
    results.push(row);
    await env.progress?.(results);
  };
  const routes = [['direct', createSession], ['worker', createWorkerSession]];

  /** Drive one corpus case through run and its recorded refills; every replayed consumed ticket must be refused. */
  async function drive(create, c) {
    const session = await create(options(c));
    try {
      let result = await session.run();
      const seen = [result.observation], replayRefused = [];
      for (const refill of c.refills) {
        const previous = result.continuation;
        if (!previous) throw new Error('missing continuation');
        result = await session.resume(previous, refill);
        seen.push(result.observation);
        replayRefused.push(/continuation/.test(await refusal(() => session.resume(previous, 0))));
      }
      return { seen, replayRefused, last: result, frozen: Object.isFrozen(result) && Object.isFrozen(result.observation) };
    } finally { session.dispose(); }
  }

  // 1. Authority of the artifact: exactly the pinned bytes, no imports, exactly the declared exports, and the loader
  //    refuses a module that gains an import/export change/memory ceiling or whose bytes differ from the pin.
  await record('module-pin-no-imports-exports', async () => {
    const actualPin = await pin(moduleBytes);
    const compiled = await WebAssembly.compile(moduleBytes);
    const imports = WebAssembly.Module.imports(compiled);
    const exports = WebAssembly.Module.exports(compiled).map(e => e.name).sort();
    const required = manifest.required_exports, allowed = [...required, ...manifest.allowed_linker_globals];
    inspectModule(moduleBytes);
    const flipped = options(); flipped.moduleBytes[flipped.moduleBytes.length - 1] ^= 1;
    const renamed = await repinned(raw => { const needle = new TextEncoder().encode('cm_version'); const at = raw.findIndex((_, i) => needle.every((v, j) => raw[i + j] === v)); raw[at + needle.length - 1] = 88; return raw; });
    const imported = await repinned(raw => {
      const at = sections(raw).find(s => s.id === 1).end, section = Uint8Array.of(2, 7, 1, 1, 120, 1, 121, 0, 0);
      const out = new Uint8Array(raw.length + section.length); out.set(raw.subarray(0, at)); out.set(section, at); out.set(raw.subarray(at), at + section.length); return out;
    });
    const enlarged = await repinned(raw => { const memory = sections(raw).find(s => s.id === 5); raw[memory.end - 2] = 129; return raw; });
    const refused = { pin_mismatch: await refusal(() => createSession(flipped)), export_rename: await refusal(() => createSession(renamed)), import_added: await refusal(() => createSession(imported)), memory_ceiling: await refusal(() => createSession(enlarged)) };
    const pass = actualPin === manifest.module_sha256 && imports.length === 0 && required.every(name => exports.includes(name)) && exports.every(name => allowed.includes(name))
      && /pin mismatch/.test(refused.pin_mismatch) && /export/.test(refused.export_rename) && /imports forbidden/.test(refused.import_added) && /linear memory ceiling/.test(refused.memory_ceiling);
    return { pass, detail: { module_sha256: actualPin, module_bytes: moduleBytes.length, imports: imports.length, exports, refused } };
  });

  // 2. Every corpus case through both public routes equals the native CPU session, byte for byte, and consumed tickets stay dead.
  for (const [route, create] of routes) {
    await record(`corpus-${route}-equals-native-cpu`, async () => {
      const cases = [];
      let pass = true;
      for (const c of corpus.cases.filter(x => x.name !== 'loop')) {
        const run = await drive(create, c);
        const equal = run.seen.length === c.cpu.length && run.seen.every((o, i) => same(o, c.cpu[i]));
        const manual = Object.entries(c.manual).every(([key, value]) => same(key === 'faults' ? run.last.observation.lanes.map(l => l.fault) : run.last.observation[key], value));
        const ok = equal && manual && run.replayRefused.every(Boolean) && run.frozen;
        pass &&= ok;
        cases.push({ name: c.name, dispatches: run.seen.length, statuses: run.seen.map(o => o.status), equal_to_native: equal, manual_oracle: manual, replay_refused: run.replayRefused, frozen: run.frozen });
      }
      return { pass, detail: { cases: cases.length, failing: cases.filter(x => !x.equal_to_native || !x.manual_oracle || !x.replay_refused.every(Boolean) || !x.frozen), per_case: cases } };
    });
  }

  // 3. Bounded fuel. Executed + padding slots equal what the fuel/quantum rules predict, for every case and route.
  await record('fuel-accounting-matches-quantum-and-refill-rules', async () => {
    const rows = [];
    let pass = true;
    for (const c of corpus.cases.filter(x => x.name !== 'loop')) {
      let fuel = c.options.launch.fuel, slots = 0;
      for (const refill of [0, ...c.refills]) { fuel += refill; const step = Math.min(fuel, c.options.launch.quantum); slots += step * c.options.launch.lanes; fuel -= step; }
      const last = c.cpu.at(-1);
      const ok = last.executed + last.padding === slots && last.fuel === fuel;
      pass &&= ok;
      rows.push({ name: c.name, predicted_slots: slots, executed: last.executed, padding: last.padding, fuel_left: last.fuel, predicted_fuel_left: fuel, ok });
    }
    const live = await drive(createWorkerSession, named('fuel'));
    const totals = live.seen.map(o => o.executed + o.padding);
    return { pass: pass && totals.every((t, i) => t >= (totals[i - 1] ?? 0)), detail: { rows, worker_fuel_case_cumulative_slots: totals } };
  });
  await record('fuel-quantum-bounds-one-dispatch-and-parent-stays-responsive', async () => {
    const c = named('loop'), session = await createWorkerSession(options(c));
    let ticks = 0;
    const timer = setInterval(() => { ticks++; }, 1);
    const started = env.now();
    const first = await session.run();
    const ms = env.now() - started;
    clearInterval(timer);
    const lanes = c.options.launch.lanes, quantum = c.options.launch.quantum;
    session.dispose();
    return { pass: first.observation.status === 'Yielded' && first.observation.executed === lanes * quantum && first.observation.executed === c.cpu[0].executed && first.continuation !== null,
      detail: { fuel_declared: c.options.launch.fuel, lanes, quantum, executed: first.observation.executed, status: first.observation.status, dispatch_ms: Math.round(ms * 10) / 10, parent_timer_ticks_during_dispatch: ticks } };
  });

  // 4. Resume identity. A ticket is single use, session-bound, generation-bound and unforgeable; refusals do not consume it.
  for (const [route, create] of routes) {
    await record(`resume-identity-${route}`, async () => {
      const a = await create(options(named('fuel'))), b = await create(options(named('fuel')));
      const found = {};
      try {
        found.resume_before_run = await refusal(() => a.resume({}, 1));
        const first = await a.run(), other = await b.run();
        found.second_run = await refusal(() => a.run());
        found.cross_session = await refusal(() => b.resume(first.continuation, 5));
        found.structured_clone_forgery = await refusal(() => a.resume(structuredClone(first.continuation), 5));
        found.forged_empty_object = await refusal(() => a.resume(Object.freeze(Object.create(null)), 5));
        found.null_ticket = await refusal(() => a.resume(null, 5));
        const second = await a.resume(first.continuation, 5);
        found.replay_consumed = await refusal(() => a.resume(first.continuation, 0));
        found.refill_overflow = await refusal(() => a.resume(second.continuation, 0xffff_ffff));
        found.bad_refills = {};
        for (const bad of [-1, 1.5, NaN, 2 ** 32, '3', null, { valueOf: () => 0 }]) found.bad_refills[String(typeof bad === 'object' && bad ? 'object' : bad)] = await refusal(() => a.resume(second.continuation, bad));
        const third = await a.resume(second.continuation, 0);
        found.after_refusals_resumes = third.observation.status;
        found.ticket_after_complete = third.continuation === null;
        found.resume_after_complete = await refusal(() => a.resume(second.continuation, 0));
        await b.resume(other.continuation, 5);
        const outputs = third.observation.outputs;
        a.dispose(); b.dispose(); a.dispose();
        found.after_dispose = await refusal(() => a.run());
        found.observation_after_dispose = await refusal(() => a.observation());
        const pass = /continuation/.test(found.resume_before_run) && found.second_run !== 'accepted' && /continuation/.test(found.cross_session) && /continuation/.test(found.structured_clone_forgery)
          && /continuation/.test(found.forged_empty_object) && /continuation/.test(found.null_ticket) && /continuation/.test(found.replay_consumed) && /overflow/.test(found.refill_overflow)
          && Object.values(found.bad_refills).every(m => /u32/.test(m)) && found.after_refusals_resumes === 'Complete' && same(outputs, [5]) && found.ticket_after_complete
          && /continuation/.test(found.resume_after_complete) && /disposed|cancelled/.test(found.after_dispose) && /disposed|cancelled/.test(found.observation_after_dispose);
        return { pass, detail: found };
      } finally { a.dispose(); b.dispose(); }
    });
  }

  // 5. The Worker protocol itself (no host wrapper): stale generation, out-of-order id, replay, bad ABI and re-init are
  //    refused by the Worker, none changes its state, and the next legitimate request still succeeds.
  await record('worker-protocol-refuses-stale-replayed-out-of-order-requests', async () => {
    const worker = new Worker(new URL('./worker.mjs', import.meta.url), { type: 'module', name: ABI });
    const replies = new Map(), waiters = new Map(), stray = [];
    worker.addEventListener('message', e => { const m = e.data, resolve = waiters.get(m.id); if (resolve) { waiters.delete(m.id); resolve(m); } else replies.set(m.id, m); stray.push(m.id); });
    const get = id => replies.has(id) ? Promise.resolve(replies.get(id)) : new Promise((resolve, reject) => {
      const timer = setTimeout(() => { waiters.delete(id); reject(new Error(`no Worker reply for id ${id}`)); }, 10_000);
      waiters.set(id, m => { clearTimeout(timer); resolve(m); });
    });
    const send = m => worker.postMessage({ abi: ABI, ...m });
    const found = {};
    try {
      send({ op: 'init', generation: 10, id: 1, options: options(named('fuel')) });
      found.init_status = (await get(1)).observation.status;
      send({ op: 'init', generation: 10, id: 1, options: options(named('fuel')) }); // second init on the same Worker
      send({ op: 'run', generation: 11, id: 2 }); found.stale_generation = (await get(2)).error; replies.delete(2);
      send({ op: 'resume', generation: 10, id: 3, refill: 5 }); found.out_of_order = (await get(3)).error; replies.delete(3);
      worker.postMessage({ abi: 'other-abi', op: 'run', generation: 10, id: 2 }); // ignored silently
      send({ op: 'run', generation: 10, id: 2 }); const run = await get(2); found.run_status = run.observation.status; found.run_resumable = run.resumable; replies.delete(2);
      send({ op: 'run', generation: 10, id: 2 }); found.replayed_id = (await get(2)).error; replies.delete(2);
      send({ op: 'frobnicate', generation: 10, id: 3 }); found.unknown_op = (await get(3)).error; replies.delete(3);
      send({ op: 'resume', generation: 10, id: 4, refill: 5 }); const resumed = await get(4); found.resume_status = resumed.observation.status; replies.delete(4);
      send({ op: 'dispose', generation: 10, id: 5 }); found.disposed = (await get(5)).disposed;
      send({ op: 'run', generation: 10, id: 6 }); await sleep(150); found.reply_after_dispose = replies.has(6);
    } finally { worker.terminate(); }
    const pass = found.init_status === 'Ready' && /stale/.test(found.stale_generation) && /out-of-order/.test(found.out_of_order) && found.run_status === 'FuelExhausted' && found.run_resumable === true
      && /replayed/.test(found.replayed_id) && /unknown operation/.test(found.unknown_op) && found.resume_status === 'Yielded' && found.disposed === true && found.reply_after_dispose === false;
    return { pass, detail: found };
  });

  // 6. Deterministic faults: every fault case repeats identically, equals the native session, leaves no outputs and no ticket.
  await record('fault-outcomes-deterministic-and-equal-native', async () => {
    const rows = [];
    let pass = true;
    for (const name of ['div_zero', 'div_overflow', 'shift_fault', 'bounds']) {
      const c = named(name), observed = [];
      for (let i = 0; i < 5; i++) { const run = await drive(createWorkerSession, c); observed.push({ observation: run.seen[0], ticket: run.last.continuation }); }
      const identical = observed.every(o => same(o.observation, observed[0].observation));
      const equal = same(observed[0].observation, c.cpu[0]);
      const faults = observed[0].observation.lanes.map(l => l.fault), expected = c.manual.faults;
      const ok = identical && equal && same(faults, expected) && observed[0].observation.outputs === null && observed.every(o => o.ticket === null) && observed[0].observation.status === 'Faulted';
      pass &&= ok;
      rows.push({ name, repeats: observed.length, identical, equal_to_native: equal, faults, expected_faults: expected, outputs: observed[0].observation.outputs, no_ticket: observed.every(o => o.ticket === null), ok });
    }
    return { pass, detail: { rows } };
  });

  // 7. Worker lifecycle: cancellation mid-dispatch, deadline, queue ceiling, churn and concurrent isolates.
  await record('worker-cancel-deadline-queue-and-teardown', async () => {
    const found = {};
    const s = await createWorkerSession(options(named('loop')));
    const first = await s.run();
    const pending = s.resume(first.continuation, 0);
    let ticks = 0;
    const timer = setInterval(() => { ticks++; }, 1);
    const rejected = pending.then(() => 'resolved', error => message(error));
    await sleep(5); s.cancel();
    found.pending_after_cancel = await rejected; clearInterval(timer);
    found.parent_ticks_while_worker_dispatches = ticks;
    found.resume_after_cancel = await refusal(() => s.resume(first.continuation, 0));
    found.run_after_cancel = await refusal(() => s.run());
    s.dispose();
    const q = await createWorkerSession(options(named('loop')));
    const requests = Array.from({ length: LIMITS.queue + 1 }, () => q.run());
    const settled = Promise.allSettled(requests);
    q.dispose();
    const outcomes = await settled;
    found.queue_ceiling = outcomes.at(-1).reason?.message;
    found.queued_all_rejected_on_dispose = outcomes.slice(0, -1).every(r => r.status === 'rejected');
    found.deadline_1ms = await refusal(() => createWorkerSession(options(), 1));
    found.deadline_over_ceiling = await refusal(() => createWorkerSession(options(), LIMITS.deadlineMs + 1));
    const pass = /cancelled/.test(found.pending_after_cancel) && /cancelled/.test(found.resume_after_cancel) && /cancelled/.test(found.run_after_cancel) && found.parent_ticks_while_worker_dispatches > 0
      && /queue ceiling/.test(found.queue_ceiling ?? '') && found.queued_all_rejected_on_dispose && /deadline/.test(found.deadline_1ms) && /ceiling/.test(found.deadline_over_ceiling);
    return { pass, detail: found };
  });
  await record('worker-churn-and-concurrent-isolates', async () => {
    const add = named('add');
    const churn = [];
    for (let i = 0; i < 25; i++) { const run = await drive(createWorkerSession, add); churn.push(same(run.seen[0], add.cpu[0])); }
    const names = ['add', 'fuel', 'memory_lanes', 'div_zero', 'control', 'bounds', 'initial', 'wrap'];
    const concurrent = await Promise.all(names.map(async name => { const c = named(name); const run = await drive(createWorkerSession, c); return run.seen.every((o, i) => same(o, c.cpu[i])); }));
    return { pass: churn.every(Boolean) && concurrent.every(Boolean), detail: { sequential_sessions: churn.length, sequential_all_equal: churn.every(Boolean), concurrent_sessions: names.length, concurrent_all_equal: concurrent.every(Boolean) } };
  });

  // 8. Copy-before-await and hostile option objects: later caller mutation or reentrant getters cannot reach the session.
  await record('inputs-copied-before-await-and-getters-refused', async () => {
    const found = {};
    for (const [route, create] of routes) {
      const c = named('initial'), p = options(c), pending = create(p);
      p.moduleBytes.fill(0); p.bytecode.fill(0); p.initial[0][0] = 999; p.launch.fuel = 0;
      const s = await pending;
      const run = await s.run();
      found[`${route}_outputs_after_caller_mutation`] = run.observation.outputs;
      found[`${route}_surface`] = Object.keys(s).sort();
      s.dispose();
      let called = false;
      const getters = options(); Object.defineProperty(getters.launch, 'fuel', { enumerable: true, get() { called = true; return 8; } });
      found[`${route}_getter`] = await refusal(() => create(getters)); found[`${route}_getter_called`] = called;
    }
    const pass = ['direct', 'worker'].every(r => same(found[`${r}_outputs_after_caller_mutation`], [11, 22]) && !found[`${r}_getter_called`] && /data property/.test(found[`${r}_getter`]) && !found[`${r}_surface`].some(k => /memory|instance/.test(k)));
    return { pass, detail: found };
  });

  // 9. No ambient authority while executing. Sessions exist before the window opens; inside it only run/resume/dispose
  //    happen. The loopback origin records every request the engine makes, and the orchestrator requires none inside the window.
  await record('no-network-requests-while-vm-executes', async () => {
    const live = [];
    for (const name of ['fuel', 'memory_lanes', 'div_zero', 'bounds']) { const c = named(name); live.push([c, await createWorkerSession(options(c)), await createSession(options(c))]); }
    await env.mark('exec-begin');
    const checks = [];
    for (const [c, worker, direct] of live) {
      for (const session of [worker, direct]) {
        let result = await session.run();
        const seen = [result.observation];
        for (const refill of c.refills) { result = await session.resume(result.continuation, refill); seen.push(result.observation); }
        checks.push(seen.every((o, i) => same(o, c.cpu[i])));
        session.dispose();
      }
    }
    await env.mark('exec-end');
    return { pass: checks.every(Boolean), detail: { sessions: checks.length, all_equal_native: checks.every(Boolean), window: 'orchestrator compares loopback request log between exec-begin and exec-end' } };
  });

  // 10. The same VM Worker runs under a response CSP that has no network and no eval; a probe Worker under the same
  //     policy shows the engine really enforces it for Workers (otherwise this scenario proves nothing and says so).
  await record('vm-worker-under-restrictive-csp-and-probe-shows-enforcement', async () => {
    const probe = await new Promise((resolve, reject) => {
      const w = new Worker(env.probeUrl, { type: 'module' });
      const timer = setTimeout(() => { w.terminate(); reject(new Error('probe Worker silent')); }, 15_000);
      w.addEventListener('message', e => { clearTimeout(timer); w.terminate(); resolve(e.data); });
      w.addEventListener('error', () => { clearTimeout(timer); w.terminate(); reject(new Error('probe Worker error')); });
    });
    const run = await drive(createWorkerSession, named('memory_lanes'));
    const c = named('memory_lanes');
    const vmOk = run.seen.every((o, i) => same(o, c.cpu[i]));
    const enforced = /^blocked/.test(probe.fetch) && /^blocked/.test(probe.eval) && /^blocked/.test(probe.function);
    return { pass: vmOk && enforced && probe.wasm === 'compiled', detail: { probe, csp_enforced_for_workers_by_this_engine: enforced, vm_worker_equals_native_under_csp: vmOk } };
  });

  return { counts: { passed: results.filter(r => r.status === 'passed').length, failed: results.filter(r => r.status === 'failed').length }, rows: results };
}
