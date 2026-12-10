import { ABI, LIMITS, capture, freeze, inspectModule, uint } from './contract.mjs';

export function createSession(options) {
  // Capture runs synchronously, before compilation or hash promises.
  const owned = capture(options);
  return instantiateOwned(owned);
}

async function instantiateOwned(owned) {
  const hash = new Uint8Array(await globalThis.crypto.subtle.digest('SHA-256', owned.moduleBytes));
  const hex = Array.from(hash, b => b.toString(16).padStart(2, '0')).join('');
  if (hex !== owned.moduleSha256) throw new Error('module SHA-256 pin mismatch');
  const expected = inspectModule(owned.moduleBytes);
  const module = await WebAssembly.compile(owned.moduleBytes);
  if (WebAssembly.Module.imports(module).length) throw new Error('module imports forbidden');
  const actual = WebAssembly.Module.exports(module);
  if (actual.length !== expected.size || actual.some(e => !expected.has(e.name))) throw new Error('module export mismatch');
  let exports = (await WebAssembly.instantiate(module, {})).exports;
  if (exports.cm_version() !== 1) throw new Error('ABI version mismatch');
  let disposed = false, busy = false, current = null;
  const tickets = new WeakMap();
  function read(code) {
    const size = exports.cm_result_len();
    if (size > LIMITS.outputBytes) throw new Error('output ceiling');
    const bytes = new Uint8Array(size);
    for (let i = 0; i < size; i++) { const b = exports.cm_result_byte(i); if (b > 255) throw new Error('output extent'); bytes[i] = b; }
    const result = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes));
    if (code || result.error) throw new Error(`${result.error?.class ?? 'wasm_host'}: ${result.error?.message ?? 'command failed'}`);
    let continuation = null;
    if (result.resumable) {
      continuation = Object.freeze(Object.create(null));
      tickets.set(continuation, result.revision);
    }
    current = freeze({ abi: ABI, observation: result.observation, continuation });
    return current;
  }
  function locked(action) {
    if (disposed) throw new Error('session disposed');
    if (busy) throw new Error('session reentry');
    busy = true;
    try { return action(); } catch (error) {
      if (error instanceof WebAssembly.RuntimeError) { disposed = true; exports = null; }
      throw error;
    } finally { busy = false; }
  }
  const start = exports.cm_begin(owned.transfer.length);
  if (start) read(start);
  for (let i = 0; i < owned.transfer.length; i++) if (exports.cm_write(i, owned.transfer[i])) throw new Error('admission transfer refused');
  read(exports.cm_commit());
  owned.transfer.fill(0);
  return Object.freeze({
    run: () => locked(() => read(exports.cm_command(1, 0, 0))),
    resume: (ticket, refill = 0) => locked(() => {
      uint(refill, 'refill');
      const revision = tickets.get(ticket);
      if (revision === undefined || ticket !== current.continuation) throw new Error('wrong/replayed continuation');
      const result = read(exports.cm_command(2, revision, refill));
      tickets.delete(ticket);
      return result;
    }),
    observation: () => locked(() => current.observation),
    dispose: () => {
      if (busy) throw new Error('session reentry');
      if (!disposed) { exports.cm_dispose(); disposed = true; exports = null; current = null; }
    },
  });
}
