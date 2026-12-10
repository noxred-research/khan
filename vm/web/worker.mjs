import { createSession } from './loader.mjs';
import { ABI } from './contract.mjs';

let port;
if (typeof globalThis.postMessage === 'function') {
  port = { send: message => globalThis.postMessage(message), listen: callback => globalThis.addEventListener('message', e => callback(e.data)) };
} else {
  const { parentPort } = await import('node:worker_threads');
  if (!parentPort) throw new Error('Worker-only entry');
  port = { send: message => parentPort.postMessage(message), listen: callback => parentPort.on('message', callback) };
}
let session = null, continuation = null, generation = null, expected = 1, initializing = false, busy = false, dead = false;
function fail(message, error) { port.send({ abi: ABI, generation: message.generation, id: message.id, error: String(error.message ?? error).slice(0, 1024) }); }
function reply(message, result) {
  continuation = result.continuation;
  // No capability object or Rust snapshot is serialized. Worker retains authority.
  port.send({ abi: ABI, generation, id: message.id, observation: result.observation, resumable: continuation !== null });
}
port.listen(async message => {
  if (!message || message.abi !== ABI || dead) return;
  try {
    if (message.op === 'init') {
      if (session || initializing || generation !== null || message.id !== 1 || !Number.isInteger(message.generation)) throw new Error('Worker initialization order');
      generation = message.generation; initializing = true; expected = 2;
      session = await createSession(message.options);
      initializing = false;
      port.send({ abi: ABI, generation, id: message.id, observation: session.observation(), resumable: false });
      return;
    }
    if (!session || initializing || busy || message.generation !== generation || message.id !== expected) throw new Error('Worker stale/replayed/out-of-order request');
    if (expected >= 0xffff_ffff) throw new Error('Worker request exhaustion');
    expected++; busy = true;
    if (message.op === 'run') reply(message, session.run());
    else if (message.op === 'resume') reply(message, session.resume(continuation, message.refill));
    else if (message.op === 'observation') port.send({ abi: ABI, generation, id: message.id, observation: session.observation(), resumable: continuation !== null });
    else if (message.op === 'dispose') { session.dispose(); session = null; continuation = null; dead = true; port.send({ abi: ABI, generation, id: message.id, disposed: true }); }
    else throw new Error('Worker unknown operation');
  } catch (error) { fail(message, error); }
  finally { busy = false; }
});
