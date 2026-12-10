import { createSourceCompiler } from './source-loader.mjs';
import { createSession } from './loader.mjs';
import { inspectModule } from './contract.mjs';
import { SOURCE_ABI, SOURCE_PROFILE, captureWorker, captureSource, record, words, uint, sha256 } from './source-contract.mjs';

let port;
if (typeof globalThis.postMessage === 'function') {
  port = { send: message => globalThis.postMessage(message), listen: callback => globalThis.addEventListener('message', e => callback(e.data)) };
} else {
  const { parentPort } = await import('node:worker_threads');
  if (!parentPort) throw new Error('source Worker-only entry');
  port = { send: message => parentPort.postMessage(message), listen: callback => parentPort.on('message', callback) };
}
// All assets arrive as copied bytes. Guest code has no imports and never receives this realm's host objects.
const deniedNetwork = () => { throw new Error('source Worker network authority denied'); };
for (const name of ['fetch', 'XMLHttpRequest', 'WebSocket', 'EventSource', 'WebTransport', 'RTCPeerConnection', 'importScripts']) {
  Object.defineProperty(globalThis, name, { value: deniedNetwork, writable: false, configurable: false });
}
let compiler = null, options = null, compiled = null, session = null, continuation = null;
let generation = null, expected = 1, busy = false, dead = false;
function send(message, payload) { port.send({ abi: SOURCE_ABI, generation: message.generation, id: message.id, ...payload }); }
function identity() {
  return { compilerModuleSha256: options.compiler.moduleSha256, compilerProducerSha256: options.compiler.producerSha256,
    vmModuleSha256: options.vm.moduleSha256, sourceSha256: compiled.sourceSha256,
    imageSha256: compiled.imageSha256, schemaSha256: compiled.schemaSha256, profile: SOURCE_PROFILE,
    compilerRevision: compiled.revision, workerGeneration: generation };
}
port.listen(async message => {
  if (!message || message.abi !== SOURCE_ABI || dead) return;
  // A busy request cannot release the lock held by an earlier awaited instantiation.
  if (busy) { send(message, { error: 'source Worker reentry' }); return; }
  busy = true;
  try {
    if (message.op === 'init') {
      if (generation !== null || message.id !== 1 || !Number.isInteger(message.generation)
          || message.generation < 1 || message.generation >= 0xffff_ffff) throw new Error('source Worker initialization order');
      generation = message.generation; expected = 2;
      options = captureWorker(message.options);
      // Verify both independent artifact pins before accepting a source job.
      if (await sha256(options.vm.moduleBytes) !== options.vm.moduleSha256) throw new Error('VM module SHA-256 pin mismatch');
      inspectModule(options.vm.moduleBytes);
      if (!WebAssembly.validate(options.vm.moduleBytes)) throw new Error('VM module validation failed');
      compiler = await createSourceCompiler(options.compiler);
      options.compiler.moduleBytes = new Uint8Array(0);
      send(message, { value: { compiler: compiler.info(), vmModuleSha256: options.vm.moduleSha256,
        workerGeneration: generation } });
      return;
    }
    if (!compiler || message.generation !== generation || message.id !== expected || expected >= 0xffff_ffff) throw new Error('source Worker stale/replayed/out-of-order request');
    expected++;
    if (message.op === 'compile') {
      const request = captureSource(message.input);
      session?.dispose(); session = null; continuation = null; compiled = null;
      const start = performance.now();
      const result = compiler.compile(request);
      const compileMs = performance.now() - start;
      if (!result.ok) { send(message, { value: { ...result, compileMs } }); return; }
      compiled = result;
      const { bytecode, ...metadata } = result;
      send(message, { value: { ...metadata, identity: identity(), compileMs } });
    } else if (message.op === 'run') {
      if (!compiled || session) throw new Error('source Worker run order');
      const p = record(message.input, ['arguments', 'fuel', 'quantum'], 'run');
      const arguments_ = words(p.arguments, 'arguments');
      if (arguments_.length !== compiled.inputRegisters.length) throw new Error('source argument count');
      const row = Array(compiled.registerTypes.length).fill(0);
      compiled.inputRegisters.forEach((register, i) => { row[register] = arguments_[i]; });
      const fuel = uint(p.fuel, 'fuel'), quantum = uint(p.quantum, 'quantum');
      const start = performance.now();
      session = await createSession({ moduleBytes: options.vm.moduleBytes, moduleSha256: options.vm.moduleSha256,
        bytecode: compiled.bytecode, trustedBytecodeSha256: compiled.imageSha256,
        launch: { lanes: 1, workgroup_size: 1, workgroups: [1, 1, 1], quantum, fuel, generation },
        memory: { read_only: [], lane_partitioned: [], atomic: [] }, initial: [row] });
      const result = session.run(); continuation = result.continuation;
      send(message, { value: { observation: result.observation, identity: identity(), runMs: performance.now() - start }, resumable: continuation !== null });
    } else if (message.op === 'resume') {
      if (!session || !continuation) throw new Error('source Worker no continuation');
      const result = session.resume(continuation, uint(message.refill, 'refill'));
      continuation = result.continuation;
      send(message, { value: { observation: result.observation, identity: identity() }, resumable: continuation !== null });
    } else throw new Error('source Worker unknown operation');
  } catch (error) {
    send(message, { error: String(error.message ?? error).slice(0, 2048) });
  } finally { busy = false; }
});
