import {instantiatePackage} from './wasm-runtime.mjs';
import {columnConstructor, fromColumn, runTaskChunk, toColumn} from './worker-runtime.mjs';

// This module is a fixed entry point, not an arbitrary JavaScript job runner. It answers exactly these requests:
//   execute      one scalar call on a fresh instance (createWorkerScheduler)
//   hello        handshake; with a SharedArrayBuffer it proves the memory is really shared by writing into it
//   load         keep one module's ABI record and bytes for later chunks
//   chunk        one structured-task chunk on a fresh private instance (copied messages)
//   shared-run   claim chunks of a structured task from shared columns until none remain (SharedArrayBuffer + Atomics)
const node = typeof process !== 'undefined' && !!process.versions?.node;
let send; let receive;
if (node) {
  const {parentPort} = await import('node:worker_threads');
  if (!parentPort) throw new Error('scalar-worker must run inside a Worker');
  send = message => parentPort.postMessage(message);
  receive = handler => parentPort.on('message', handler);
} else {
  send = message => globalThis.postMessage(message);
  receive = handler => globalThis.addEventListener('message', event => handler(event.data));
}

const HANDSHAKE_MAGIC = 0x4b48414e;
let loaded;
const errorFields = error => ({name: error?.name, message: error?.message, code: typeof error?.code === 'string' ? error.code : undefined});

async function execute(request) {
  let runtime;
  try {
    if (request?.type !== 'execute') throw new Error('invalid scalar Worker request');
    const options = {maxOutputBytes: request.maxOutputBytes};
    if (request.outputEnabled) options.output = text => send({type: 'output', text});
    runtime = await instantiatePackage(request.manifest, request.bytes, options);
    const value = runtime.call(request.name, request.args);
    send({type: 'result', status: 'success', value, outputBytes: runtime.snapshot().output_bytes});
  } catch (error) {
    send({type: 'result', status: 'failed', error: errorFields(error)});
  } finally {
    runtime?.dispose();
  }
}

function hello(request) {
  let sharedMemory = false;
  if (request.sab !== undefined) {
    try {
      const cell = new Int32Array(request.sab);
      Atomics.store(cell, 0, HANDSHAKE_MAGIC);
      Atomics.add(cell, 1, 1);
      sharedMemory = Atomics.load(cell, 0) === HANDSHAKE_MAGIC;
    } catch { sharedMemory = false; }
  }
  send({id: request.id, type: 'hello', ok: true, sharedMemory});
}

async function sharedRun(request) {
  if (!loaded) throw new Error('shared-run before load');
  const control = new Int32Array(request.control);
  const status = new Int32Array(request.status, request.statusOffset, request.chunks);
  const columns = request.inputs.map(input => new (columnConstructor(input.type))(input.buffer));
  const output = new (columnConstructor(request.output.type))(request.output.buffer, request.output.byteOffset, request.output.length);
  for (;;) {
    const chunk = Atomics.add(control, 0, 1);
    if (chunk >= request.chunks) break;
    // A lower chunk has already failed: later chunks cannot change the outcome (the lowest failing item decides).
    if (chunk > Atomics.load(control, 1)) continue;
    const first = chunk * request.grain; const last = Math.min(request.count, first + request.grain);
    const items = [];
    for (let index = first; index < last; index++) {
      items.push(request.op === 'map' ? request.inputs.map((input, position) => fromColumn(input.type, columns[position][index]))
        : fromColumn(request.inputs[0].type, columns[0][index]));
    }
    const done = await runTaskChunk(loaded.manifest, loaded.bytes, {name: request.name, op: request.op, items, init: request.init,
      firstIndex: first, maxOutputBytes: request.maxOutputBytes, outputEnabled: request.outputEnabled});
    if (done.output) send({id: request.id, event: true, kind: 'chunk-output', chunk, text: done.output});
    if (!done.ok) {
      for (;;) {
        const current = Atomics.load(control, 1);
        if (chunk >= current || Atomics.compareExchange(control, 1, current, chunk) === current) break;
      }
      Atomics.store(status, chunk, 2);
      send({id: request.id, event: true, kind: 'chunk-failed', chunk, failedAt: done.failedAt, error: done.error});
      continue;
    }
    if (request.op === 'map') done.values.forEach((value, offset) => { output[first + offset] = toColumn(request.output.type, value); });
    else output[chunk] = toColumn(request.output.type, done.value);
    // The atomic store publishes the plain column writes above to the reader that observes status === 1.
    Atomics.store(status, chunk, 1);
  }
  send({id: request.id, type: 'shared-done', ok: true});
}

// Requests run strictly in arrival order: each handler may await instantiation.
let chain = Promise.resolve();
receive(request => {
  chain = chain.then(async () => {
    try {
      if (request?.type === 'execute') await execute(request);
      else if (request?.type === 'hello') hello(request);
      else if (request?.type === 'load') { loaded = {manifest: request.manifest, bytes: request.bytes}; send({id: request.id, type: 'loaded', ok: true}); }
      else if (request?.type === 'chunk') {
        if (!loaded) throw new Error('chunk before load');
        send({id: request.id, type: 'chunk', ...await runTaskChunk(loaded.manifest, loaded.bytes, request)});
      } else if (request?.type === 'shared-run') await sharedRun(request);
      else throw new Error('invalid scalar Worker request');
    } catch (error) {
      send({id: request?.id, type: 'error', ok: false, failedAt: request?.firstIndex ?? 0, error: errorFields(error), output: ''});
    }
  });
});
