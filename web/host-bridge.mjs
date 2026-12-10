import {HostAuthorityError, validateHostPackage} from './host-authorities.mjs';

/**
 * The main-realm validation shared by every channel that carries effects out of an untrusted realm (a dedicated Worker
 * or a sandboxed plugin frame). Each message is checked against the manifest before any hook runs:
 *   - `dom` messages must name a declared slot id and carry at most 4096 characters, at most 256 per run;
 *   - `console` messages are bounded in size (4096 characters) and count (1024);
 *   - `result` and `error` messages end the run; anything else is refused.
 * `handle(message)` returns `{result}` for a result message, `{error}` for an error message, otherwise undefined,
 * and throws HostAuthorityError H013 for a violation. DOM text is handed to the hook as text, never parsed as HTML.
 */
export function createBridge(manifest, hooks = {}) {
  let domWrites = 0;
  let consoleWrites = 0;
  return Object.freeze({
    handle(message) {
      if (message === null || typeof message !== 'object') throw new HostAuthorityError('H013', 'invalid bridge message');
      if (message.type === 'console') {
        if (++consoleWrites > 1024 || typeof message.text !== 'string' || message.text.length > 4096) throw new HostAuthorityError('H013', 'console message violates the bridge budget');
        hooks.console?.(message.text);
      } else if (message.type === 'dom') {
        if (!manifest.dom?.slots.includes(message.id)) throw new HostAuthorityError('H013', `DOM write to undeclared slot ${JSON.stringify(message.id)}`);
        if (++domWrites > 256 || typeof message.text !== 'string' || message.text.length > 4096) throw new HostAuthorityError('H013', 'DOM message violates the bridge budget');
        hooks.dom?.(message.id, message.text);
      } else if (message.type === 'result') {
        return {result: Object.freeze({summary: message.summary, imports: message.imports})};
      } else if (message.type === 'error') {
        return {error: new HostAuthorityError(typeof message.code === 'string' ? message.code : 'W002', String(message.message).replace(/^[A-Z]\d{3}: /, ''))};
      } else {
        throw new HostAuthorityError('H013', 'invalid Worker message');
      }
      return undefined;
    },
  });
}

/**
 * Channel for an untrusted plugin frame (K021-AC04). The frame is expected to be sandboxed (CSP `sandbox allow-scripts`
 * on its document, no `allow-same-origin`), so its origin is opaque and `event.origin` cannot identify it: the only
 * identity check is `event.source === frame.contentWindow`. Messages from any other window are counted and ignored;
 * messages from the frame go through createBridge, and a violation is counted and recorded without ending the channel.
 * The channel never acts on a message beyond the bridge's declared effects, so a plugin cannot grant itself an authority,
 * write outside a declared slot or inject markup.
 */
export function createPluginChannel({frame, manifest, hooks = {}, target = globalThis}) {
  const bridge = createBridge(manifest, hooks);
  const stats = {accepted: 0, rejected: 0, foreign: 0, rejection_codes: []};
  let settled;
  const done = new Promise(resolve => { settled = resolve; });
  const listener = event => {
    if (!frame.contentWindow || event.source !== frame.contentWindow) { stats.foreign++; return; }
    try {
      const outcome = bridge.handle(event.data);
      stats.accepted++;
      if (outcome) settled(outcome);
    } catch (error) {
      stats.rejected++;
      stats.rejection_codes.push(typeof error?.code === 'string' ? error.code : 'W002');
    }
  };
  target.addEventListener('message', listener);
  return Object.freeze({stats, done, close() { target.removeEventListener('message', listener); }});
}

/**
 * Main-realm side of the Worker host bridge (P009-T05). The module runs in a dedicated Worker; effects that
 * need the main realm arrive as messages and are re-validated here against the manifest before use:
 *   - `dom` messages must name a declared slot id and carry at most 4096 characters, at most 256 per run;
 *   - `console` messages are bounded in size and count.
 * Placement in a Worker does not remove that Worker's ambient fetch/storage authority; the restriction is the
 * approved import set, enforced inside the Worker by host-authorities.mjs and validated here before spawning.
 *
 * `hooks.gpu.adapter` is forwarded only when the manifest grants `webgpu.adapter-kind` or
 * `webgpu.coarse-adapter-info`, and `hooks.gpu.compute` only with `webgpu.compute`.
 */
export function runInHostWorker({manifest: manifestInput, bytes, input = new Uint8Array(0), baseUrl, hooks = {}, platform = 'auto', timeoutMs = 20000}) {
  // Default-deny happens before any Worker exists.
  const manifest = validateHostPackage(manifestInput, bytes);
  const node = platform === 'node' || (platform === 'auto' && typeof process !== 'undefined' && !!process.versions?.node);
  const gpu = {};
  if (manifest.granted.has('webgpu.adapter-kind') || manifest.granted.has('webgpu.coarse-adapter-info')) gpu.adapter = hooks.gpu?.adapter;
  if (manifest.granted.has('webgpu.compute')) gpu.compute = hooks.gpu?.compute === true;
  const payload = {
    type: 'run', manifest: JSON.parse(JSON.stringify(manifestInput)), bytes: new Uint8Array(bytes),
    input: input instanceof Uint8Array ? new Uint8Array(input) : String(input), baseUrl, gpu,
  };
  return new Promise((resolve, reject) => {
    let worker;
    let settled = false;
    const bridge = createBridge(manifest, hooks);
    const finish = (error, value) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      Promise.resolve(worker?.terminate?.()).catch(() => {});
      if (error) reject(error); else resolve(value);
    };
    const timer = setTimeout(() => finish(new HostAuthorityError('H011', `Worker deadline ${timeoutMs} ms exhausted`)), timeoutMs);
    const onMessage = message => {
      try {
        const outcome = bridge.handle(message);
        if (outcome?.result) finish(undefined, outcome.result);
        else if (outcome?.error) finish(outcome.error);
      } catch (error) {
        finish(error);
      }
    };
    (async () => {
      try {
        if (node) {
          const {Worker} = await import('node:worker_threads');
          worker = new Worker(new URL('./host-worker.mjs', import.meta.url), {type: 'module', execArgv: []});
          worker.on('message', onMessage);
          worker.on('error', error => finish(new HostAuthorityError('W002', String(error?.message ?? error))));
          worker.on('exit', code => finish(new HostAuthorityError('W002', `host Worker exited before its result (${code})`)));
        } else {
          worker = new globalThis.Worker(new URL('./host-worker.mjs', import.meta.url), {type: 'module', name: 'khan-host'});
          worker.addEventListener('message', event => onMessage(event.data));
          worker.addEventListener('error', event => { event.preventDefault?.(); finish(new HostAuthorityError('W002', event.message || 'host Worker failed to load')); });
        }
        worker.postMessage(payload);
      } catch (error) {
        finish(new HostAuthorityError('W001', String(error?.message ?? error)));
      }
    })();
  });
}
