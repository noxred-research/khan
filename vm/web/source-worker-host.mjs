import { SOURCE_ABI, SOURCE_LIMITS, captureWorker, captureSource, freeze, record, words, uint } from './source-contract.mjs';
const WORKER_URL = new URL('./source-worker.mjs', import.meta.url);
let nextGeneration = 1;

// Returns immediately so disposal/cancellation also cover asynchronous startup.
export function createSourceWorker(options, deadlineMs = 10_000) {
  let owned = captureWorker(options);
  uint(deadlineMs, 'deadline');
  if (deadlineMs < 1 || deadlineMs > SOURCE_LIMITS.deadlineMs) throw new RangeError('source Worker deadline ceiling');
  if (nextGeneration >= 0xffff_ffff) throw new Error('source Worker generation exhaustion');
  const generation = nextGeneration++;
  let worker = null, closed = false, busy = false, sequence = 0, pending = null, current = null;
  const tickets = new WeakMap();
  function close(reason) {
    if (closed) return;
    closed = true; current = null;
    owned = null;
    if (pending) { clearTimeout(pending.timer); pending.reject(new Error(reason)); pending = null; }
    if (worker) {
      const stopped = worker.terminate();
      if (stopped?.catch) stopped.catch(error => { console.error('source Worker termination failed', error); });
      worker = null;
    }
  }
  function receive(message) {
    if (closed || message?.abi !== SOURCE_ABI || message.generation !== generation || !pending || message.id !== pending.id) return;
    const job = pending; pending = null; clearTimeout(job.timer);
    if (message.error) { job.reject(new Error(message.error)); return; }
    const continuation = message.resumable ? Object.freeze(Object.create(null)) : null;
    if (continuation) tickets.set(continuation, message.id);
    current = freeze({ ...message.value, continuation });
    job.resolve(current);
  }
  function request(op, fields = {}) {
    if (closed) return Promise.reject(new Error('source Worker disposed/cancelled'));
    if (pending) return Promise.reject(new Error('source Worker reentry'));
    if (sequence >= 0xffff_fffe) { close('source Worker request exhaustion'); return Promise.reject(new Error('source Worker request exhaustion')); }
    const id = ++sequence;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => close('source Worker deadline exceeded'), deadlineMs);
      pending = { id, resolve, reject, timer };
      try { worker.postMessage({ abi: SOURCE_ABI, generation, id, op, ...fields }); }
      catch (error) { close(`source Worker transfer failed: ${error.message}`); }
    });
  }
  const startupTimer = setTimeout(() => close('source Worker startup deadline exceeded'), deadlineMs);
  const ready = (async () => {
    const start = performance.now();
    let node = false;
    if (typeof globalThis.Worker === 'function') worker = new Worker(WORKER_URL, { type: 'module', name: SOURCE_ABI });
    else {
      const { Worker } = await import('node:worker_threads');
      if (closed) throw new Error('source Worker disposed/cancelled');
      node = true; worker = new Worker(WORKER_URL, { name: SOURCE_ABI });
    }
    if (closed) { worker.terminate(); worker = null; throw new Error('source Worker disposed/cancelled'); }
    if (node) {
      worker.on('message', receive);
      worker.on('error', error => close(`source Worker failed: ${error.message}`));
      worker.on('exit', () => { if (!closed) close('source Worker exited'); });
    } else {
      worker.addEventListener('message', event => receive(event.data));
      worker.addEventListener('error', () => close('source Worker failed'));
      worker.addEventListener('messageerror', () => close('source Worker message decoding failed'));
    }
    const initialized = request('init', { options: owned });
    // postMessage copies synchronously; the host must not retain a second compiler/VM payload for the session lifetime.
    owned = null;
    const result = await initialized;
    return freeze({ ...result, initializationMs: performance.now() - start });
  })().catch(error => { close('source Worker initialization failed'); throw error; }).finally(() => clearTimeout(startupTimer));
  // Keep startup rejection observed even when a caller disposes before reading ready.
  ready.catch(() => {});
  function locked(action) {
    if (closed) throw new Error('source Worker disposed/cancelled');
    if (busy) throw new Error('source Worker host reentry');
    busy = true;
    try { return action(); } finally { busy = false; }
  }
  function operation(op, capture) {
    return locked(() => {
      if (busyJob || (pending && sequence > 1)) throw new Error('source Worker reentry');
      const fields = capture();
      // Hold a logical job lock across the await, without exposing any caller-owned objects.
      busyJob = true;
      return ready.then(() => request(op, fields)).finally(() => { busyJob = false; });
    });
  }
  let busyJob = false;
  return Object.freeze({ ready,
    compile: input => operation('compile', () => ({ input: captureSource(input) })),
    run: input => operation('run', () => {
      const p = record(input, ['arguments', 'fuel', 'quantum'], 'run');
      return { input: { arguments: words(p.arguments, 'arguments'), fuel: uint(p.fuel, 'fuel'), quantum: uint(p.quantum, 'quantum') } };
    }),
    resume: (ticket, refill = 0) => {
      const job = operation('resume', () => {
        uint(refill, 'refill');
        if (!tickets.has(ticket) || ticket !== current?.continuation) throw new Error('source Worker wrong/replayed continuation');
        tickets.delete(ticket);
        return { refill };
      });
      return job.catch(error => {
        // A rejected refill preserves the Rust continuation; preserve its matching host ticket too.
        if (!closed && current?.continuation === ticket) tickets.set(ticket, 0);
        throw error;
      });
    },
    cancel: () => { if (busy) throw new Error('source Worker host reentry'); close('source Worker cancelled'); },
    dispose: () => { if (busy) throw new Error('source Worker host reentry'); close('source Worker disposed'); },
  });
}
