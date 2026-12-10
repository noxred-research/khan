import { SOURCE_ABI, SOURCE_PROFILE, SOURCE_LIMITS, captureCompiler, captureSource, freeze,
  inspectCompilerModule, sha256 } from './source-contract.mjs';

export function createSourceCompiler(options) {
  const owned = captureCompiler(options);
  return instantiate(owned);
}
async function instantiate(owned) {
  if (await sha256(owned.moduleBytes) !== owned.moduleSha256) throw new Error('compiler module SHA-256 pin mismatch');
  const inspected = inspectCompilerModule(owned.moduleBytes);
  const module = await WebAssembly.compile(owned.moduleBytes);
  if (WebAssembly.Module.imports(module).length) throw new Error('compiler imports forbidden');
  const actual = WebAssembly.Module.exports(module);
  if (actual.length !== inspected.exports.length || actual.some(e => !inspected.exports.includes(e.name))) throw new Error('compiler export mismatch');
  let exports = (await WebAssembly.instantiate(module, {})).exports;
  if (exports.bc_version() !== 1) throw new Error('compiler ABI version mismatch');
  const identity = Array.from({ length: 64 }, (_, i) => exports.bc_identity_byte(i));
  if (identity.some(b => b > 255) || exports.bc_identity_byte(64) !== 256
      || String.fromCharCode(...identity) !== owned.producerSha256) throw new Error('compiler producer identity mismatch');
  let disposed = false, busy = false, revision = 0, peakLinearMemoryBytes = exports.memory.buffer.byteLength;
  const artifact = freeze({ abi: SOURCE_ABI, profile: SOURCE_PROFILE, moduleSha256: owned.moduleSha256,
    producerSha256: owned.producerSha256, moduleBytes: owned.moduleBytes.length,
    memoryMaximumBytes: inspected.memoryMaxPages * 65_536,
    memoryMeasurement: 'linear-memory-high-water-not-process-heap', qualification: 'pending', fullLanguage: false });
  function locked(action) {
    if (disposed) throw new Error('compiler disposed');
    if (busy) throw new Error('compiler reentry');
    busy = true;
    try { return action(); }
    catch (error) {
      if (error instanceof WebAssembly.RuntimeError) { disposed = true; exports = null; }
      throw error;
    } finally {
      if (exports) peakLinearMemoryBytes = Math.max(peakLinearMemoryBytes, exports.memory.buffer.byteLength);
      busy = false;
    }
  }
  function compile(input) {
    return locked(() => {
      const request = captureSource(input);
      const transfer = new TextEncoder().encode(JSON.stringify(request));
      if (transfer.length > SOURCE_LIMITS.transferBytes) throw new RangeError('source transfer ceiling');
      if (revision >= 0xffff_fffe) throw new Error('compiler revision exhaustion');
      const current = ++revision;
      if (exports.bc_begin(current, transfer.length)) throw new Error('compiler transfer order/length');
      try {
        for (let i = 0; i < transfer.length; i++) if (exports.bc_write(current, i, transfer[i])) throw new Error('compiler transfer refused');
      } finally { transfer.fill(0); }
      const code = exports.bc_commit(current), length = exports.bc_result_len(current) >>> 0;
      peakLinearMemoryBytes = Math.max(peakLinearMemoryBytes, exports.memory.buffer.byteLength);
      if (length > SOURCE_LIMITS.outputBytes) throw new Error('compiler output ceiling/revision');
      const bytes = new Uint8Array(length);
      for (let i = 0; i < length; i++) {
        const b = exports.bc_result_byte(current, i);
        if (b > 255) throw new Error('compiler output extent');
        bytes[i] = b;
      }
      const result = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes));
      if (result.abi !== SOURCE_ABI || typeof result.ok !== 'boolean' || (code !== 0) === result.ok) throw new Error('compiler result status');
      if (!result.ok) return freeze({ ...result, artifact, revision: current, peakLinearMemoryBytes });
      if (result.profile !== SOURCE_PROFILE || result.producerSha256 !== artifact.producerSha256
          || typeof result.imageHex !== 'string' || result.imageHex.length < 256 || result.imageHex.length > 262_144
          || result.imageHex.length % 2 || !/^[a-f0-9]+$/.test(result.imageHex)
          || result.imageBytes !== result.imageHex.length / 2) throw new Error('compiler result identity/extent');
      const bytecode = new Uint8Array(result.imageBytes);
      for (let i = 0; i < bytecode.length; i++) bytecode[i] = Number.parseInt(result.imageHex.slice(i * 2, i * 2 + 2), 16);
      const { imageHex, ...metadata } = result;
      // Images are copied results. Only the verifier in the separate VM can admit execution authority.
      return Object.freeze({ ...freeze(metadata), artifact, revision: current, peakLinearMemoryBytes, bytecode });
    });
  }
  return Object.freeze({ compile, info: () => locked(() => freeze({ ...artifact, peakLinearMemoryBytes })),
    dispose: () => {
      if (busy) throw new Error('compiler reentry');
      if (!disposed) { exports.bc_dispose(); disposed = true; exports = null; }
    } });
}
