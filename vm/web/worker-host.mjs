import { ABI, LIMITS, capture, freeze, uint } from './contract.mjs';

const WORKER_URL = new URL('./worker.mjs', import.meta.url);
let nextGeneration = 1;

export function createWorkerSession(options, deadlineMs = 10_000) {
  const { safeOptions } = capture(options);
  uint(deadlineMs, 'deadline');
  if (deadlineMs < 1 || deadlineMs > LIMITS.deadlineMs) throw new RangeError('deadline ceiling');
  if (nextGeneration >= 0xffff_ffff) throw new Error('Worker generation exhaustion');
  const generation = nextGeneration++;
  return launch(safeOptions, deadlineMs, generation);
}

async function launch(options, deadlineMs, generation) {
  let worker, node = false;
  if (typeof globalThis.Worker === 'function') worker = new Worker(WORKER_URL, { type: 'module', name: ABI });
  else {
    const { Worker } = await import('node:worker_threads');
    node = true; worker = new Worker(WORKER_URL, { name: ABI });
  }
  let closed = false, busy = false, sequence = 0, current = null;
  const pending = new Map(), tickets = new WeakMap();
  function close(reason) {
    if (closed) return;
    closed = true; current = null;
    for (const job of pending.values()) { clearTimeout(job.timer); job.reject(new Error(reason)); }
    pending.clear();
    const stopped = worker.terminate();
    if (stopped?.catch) stopped.catch(() => {});
    worker = null;
  }
  function receive(message) {
    if (closed || message?.abi !== ABI || message.generation !== generation) return;
    const job = pending.get(message.id);
    if (!job) return; // stale replies cannot update current state or mint tickets.
    pending.delete(message.id); clearTimeout(job.timer);
    if (message.error) { job.reject(new Error(message.error)); return; }
    const continuation = message.resumable ? Object.freeze(Object.create(null)) : null;
    if (continuation) tickets.set(continuation, message.id);
    current = freeze({ abi: ABI, observation: message.observation, continuation });
    job.resolve(current);
  }
  if (node) {
    worker.on('message', receive);
    worker.on('error', error => close(`Worker failed: ${error.message}`));
    worker.on('exit', () => { if (!closed) close('Worker exited'); });
  } else {
    worker.addEventListener('message', event => receive(event.data));
    worker.addEventListener('error', () => close('Worker failed'));
    worker.addEventListener('messageerror', () => close('Worker message decoding failed'));
  }
  function request(op, fields = {}) {
    if (closed) return Promise.reject(new Error('Worker disposed/cancelled'));
    if (pending.size >= LIMITS.queue) return Promise.reject(new Error('Worker queue ceiling'));
    if (sequence >= 0xffff_fffe) { close('Worker request exhaustion'); return Promise.reject(new Error('Worker request exhaustion')); }
    const id = ++sequence;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => close('Worker deadline exceeded'), deadlineMs);
      pending.set(id, { resolve, reject, timer });
      try { worker.postMessage({ abi: ABI, generation, id, op, ...fields }); }
      catch (error) { close(`Worker transfer failed: ${error.message}`); }
    });
  }
  try { await request('init', { options }); }
  catch (error) { close('Worker initialization failed'); throw error; }
  function locked(action) {
    if (closed) throw new Error('Worker disposed/cancelled');
    if (busy) throw new Error('Worker host reentry');
    busy = true;
    try { return action(); } finally { busy = false; }
  }
  return Object.freeze({
    run: () => locked(() => request('run')),
    resume: (ticket, refill = 0) => locked(() => {
      uint(refill, 'refill');
      if (!tickets.has(ticket) || ticket !== current.continuation) throw new Error('wrong/replayed continuation');
      // Consume the host token before queuing. Worker still owns the Rust ticket.
      tickets.delete(ticket);
      return request('resume', { refill }).catch(error => {
        if (!closed && current.continuation === ticket) tickets.set(ticket, 0);
        throw error;
      });
    }),
    observation: () => locked(() => current.observation),
    cancel: () => { if (busy) throw new Error('Worker host reentry'); close('Worker cancelled'); },
    dispose: () => { if (busy) throw new Error('Worker host reentry'); close('Worker disposed'); },
  });
}
