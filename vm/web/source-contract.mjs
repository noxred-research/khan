import { bytes, digest, freeze, uint } from './contract.mjs';
export { bytes, digest, freeze, uint };
export const SOURCE_ABI = 'khan-source-common32-v1';
export const SOURCE_PROFILE = 'legacy-common32-source-v1';
export const SOURCE_LIMITS = Object.freeze({ sourceBytes: 65_536, transferBytes: 400_000,
  outputBytes: 1_048_576, moduleBytes: 67_108_864, memoryPages: 4096, deadlineMs: 30_000 });
export const signatures = Object.freeze({ bc_version: [0, 1], bc_identity_byte: [1, 1],
  bc_begin: [2, 1], bc_write: [3, 1], bc_commit: [1, 1], bc_result_len: [1, 1],
  bc_result_byte: [2, 1], bc_dispose: [0, 1] });
export function record(value, fields, name) {
  if (!value || ![Object.prototype, null].includes(Object.getPrototypeOf(value))) throw new TypeError(`${name}: plain record required`);
  const descriptors = Object.getOwnPropertyDescriptors(value);
  if (Reflect.ownKeys(descriptors).length !== fields.length) throw new TypeError(`${name}: exact fields required`);
  const owned = Object.create(null);
  for (const field of fields) {
    const d = descriptors[field];
    if (!d || !Object.hasOwn(d, 'value')) throw new TypeError(`${name}.${field}: data property required`);
    owned[field] = d.value;
  }
  return owned;
}
export function words(value, name) {
  if (!Array.isArray(value) || Object.getPrototypeOf(value) !== Array.prototype) throw new TypeError(`${name}: array required`);
  const length = Object.getOwnPropertyDescriptor(value, 'length').value;
  if (length > 64) throw new RangeError(`${name}: input ceiling`);
  const owned = [];
  for (let i = 0; i < length; i++) {
    const d = Object.getOwnPropertyDescriptor(value, String(i));
    if (!d || !Object.hasOwn(d, 'value')) throw new TypeError(`${name}: dense data elements required`);
    owned.push(uint(d.value, name));
  }
  return owned;
}
function utf8(value, max, name) {
  if (typeof value !== 'string' || value.length > max) throw new TypeError(`${name}: bounded string required`);
  for (let i = 0; i < value.length; i++) {
    const c = value.charCodeAt(i);
    if (c >= 0xd800 && c <= 0xdbff) {
      const next = value.charCodeAt(++i);
      if (!(next >= 0xdc00 && next <= 0xdfff)) throw new TypeError(`${name}: invalid UTF-16`);
    } else if (c >= 0xdc00 && c <= 0xdfff) throw new TypeError(`${name}: invalid UTF-16`);
  }
  if (new TextEncoder().encode(value).length > max) throw new RangeError(`${name}: UTF-8 byte ceiling`);
  return value;
}
export function captureSource(input) {
  const p = record(input, ['source', 'entry', 'profile'], 'source request');
  const source = utf8(p.source, SOURCE_LIMITS.sourceBytes, 'source');
  const entry = utf8(p.entry, 256, 'entry');
  if (!entry) throw new TypeError('entry required');
  if (p.profile !== SOURCE_PROFILE) throw new TypeError('unsupported browser source profile');
  return { source, entry, profile: SOURCE_PROFILE };
}
export function captureCompiler(options) {
  const p = record(options, ['moduleBytes', 'moduleSha256', 'producerSha256'], 'compiler');
  return { moduleBytes: bytes(p.moduleBytes, SOURCE_LIMITS.moduleBytes, 'compiler module'),
    moduleSha256: digest(p.moduleSha256, 'compiler pin'), producerSha256: digest(p.producerSha256, 'producer pin') };
}
export function captureWorker(options) {
  const p = record(options, ['compiler', 'vm'], 'source Worker');
  const vm = record(p.vm, ['moduleBytes', 'moduleSha256'], 'VM');
  return { compiler: captureCompiler(p.compiler), vm: {
    moduleBytes: bytes(vm.moduleBytes, 16_777_216, 'VM module'), moduleSha256: digest(vm.moduleSha256, 'VM pin') } };
}
export async function sha256(bytes) {
  return Array.from(new Uint8Array(await globalThis.crypto.subtle.digest('SHA-256', bytes)), b => b.toString(16).padStart(2, '0')).join('');
}

// Parse the emitted sections before instantiation; neither a manifest nor linker flags prove memory limits.
export function inspectCompilerModule(raw, forbiddenPaths = []) {
  let at = 0;
  const byte = end => { if (at >= end) throw new Error('truncated compiler Wasm'); return raw[at++]; };
  function leb(end) {
    let n = 0;
    for (let i = 0; i < 5; i++) {
      const b = byte(end);
      if (i === 4 && b & 0xf0) throw new Error('compiler Wasm integer overflow');
      n += (b & 127) * 2 ** (7 * i);
      if (!(b & 128)) return n;
    }
    throw new Error('compiler Wasm integer overflow');
  }
  function list(end, element) {
    const n = leb(end);
    if (n > 1_000_000 || n > end - at) throw new Error('compiler Wasm vector ceiling');
    return Array.from({ length: n }, element);
  }
  function text(end) {
    const length = leb(end);
    if (length > 256 || length > end - at) throw new Error('compiler Wasm name extent');
    const text = new TextDecoder('utf-8', { fatal: true }).decode(raw.subarray(at, at + length));
    at += length;
    return text;
  }
  if (![0, 97, 115, 109, 1, 0, 0, 0].every(v => byte(raw.length) === v)) throw new Error('compiler Wasm magic/version');
  let types = [], functions = [], exports = [], memory = null;
  const customSections = [];
  while (at < raw.length) {
    const id = byte(raw.length), length = leb(raw.length), end = at + length;
    if (end > raw.length) throw new Error('compiler Wasm section extent');
    if (id === 0) {
      const name = text(end);
      if (!['producers', 'target_features', 'name'].includes(name)) throw new Error(`compiler custom section forbidden: ${name}`);
      customSections.push(name); at = end;
    } else if (id === 1) types = list(end, () => {
      if (byte(end) !== 0x60) throw new Error('compiler Wasm function type');
      return [list(end, () => byte(end)), list(end, () => byte(end))];
    });
    else if (id === 2) { if (leb(end)) throw new Error('compiler imports forbidden'); }
    else if (id === 3) functions = list(end, () => leb(end));
    else if (id === 5) {
      if (leb(end) !== 1 || leb(end) !== 1) throw new Error('one bounded nonshared compiler memory required');
      memory = [leb(end), leb(end)];
      if (memory[0] < 1 || memory[0] > SOURCE_LIMITS.memoryPages || memory[1] !== SOURCE_LIMITS.memoryPages) throw new Error('compiler linear memory ceiling');
    } else if (id === 7) exports = list(end, () => [text(end), byte(end), leb(end)]);
    else if (id === 8) throw new Error('compiler start forbidden');
    else at = end;
    if (at !== end) throw new Error('compiler section trailing bytes');
  }
  if (!memory) throw new Error('compiler memory missing');
  const seen = new Set();
  for (const [name, kind, index] of exports) {
    if (seen.has(name)) throw new Error('compiler duplicate export');
    seen.add(name);
    if (name === 'memory') { if (kind !== 2 || index !== 0) throw new Error('compiler memory export'); }
    else if (name === '__data_end' || name === '__heap_base') { if (kind !== 3) throw new Error('compiler linker global'); }
    else {
      const signature = signatures[name], type = types[functions[index]];
      if (!signature || kind !== 0 || !type || type[0].length !== signature[0] || type[1].length !== signature[1]
          || [...type[0], ...type[1]].some(t => t !== 0x7f)) throw new Error(`compiler unexpected export/signature: ${name}`);
    }
  }
  for (const name of ['memory', ...Object.keys(signatures)]) if (!seen.has(name)) throw new Error(`compiler missing export: ${name}`);
  for (const path of forbiddenPaths) {
    const needle = new TextEncoder().encode(path);
    if (needle.length && raw.some((_, i) => needle.every((v, j) => raw[i + j] === v))) throw new Error('compiler absolute build path');
  }
  return { exports: [...seen], memoryInitialPages: memory[0], memoryMaxPages: memory[1], customSections };
}
