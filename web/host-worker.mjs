import {instantiateHostPackage} from './host-authorities.mjs';

// Fixed entry point of the Worker-side host bridge: runs one validated host package and forwards only effects
// that need the main realm (DOM text, console) as messages. It receives adapter data only when the main realm
// decided the manifest grants it, so an ungranted authority never has data here to leak.
const node = typeof process !== 'undefined' && !!process.versions?.node;
let send;
let receive;
if (node) {
  const {parentPort} = await import('node:worker_threads');
  if (!parentPort) throw new Error('host-worker must run inside a Worker');
  send = message => parentPort.postMessage(message);
  receive = handler => parentPort.once('message', handler);
} else {
  send = message => globalThis.postMessage(message);
  receive = handler => globalThis.addEventListener('message', event => handler(event.data), {once: true});
}

receive(async request => {
  let host;
  try {
    if (request?.type !== 'run') throw new Error('invalid host Worker request');
    const hooks = {
      console: text => send({type: 'console', text}),
      dom: (id, text) => send({type: 'dom', id, text}),
      fetch: (url, init) => globalThis.fetch(url, init),
      now: () => Date.now(),
      random: bytes => globalThis.crypto.getRandomValues(bytes),
      baseUrl: request.baseUrl,
      gpu: request.gpu,
    };
    host = await instantiateHostPackage(request.manifest, request.bytes, hooks);
    const summary = await host.run(request.input);
    send({type: 'result', summary, imports: host.imports});
  } catch (error) {
    send({type: 'error', code: typeof error?.code === 'string' ? error.code : 'W002', message: String(error?.message ?? error)});
  } finally {
    host?.dispose();
  }
});
