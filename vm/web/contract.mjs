// Private common32-wasm-v1. No caller-owned objects cross an await.
export const ABI = 'common32-wasm-v1';
export const LIMITS = Object.freeze({ moduleBytes: 16_777_216, imageBytes: 131_072,
  transferBytes: 1_048_576, outputBytes: 1_048_576, lanes: 64, guestWords: 16_384,
  memoryPages: 1024, queue: 8, deadlineMs: 30_000 });

export function uint(value, name) {
  if (!Number.isInteger(value) || value < 0 || value > 0xffff_ffff) throw new TypeError(`${name}: u32 required`);
  return value;
}
function record(value, keys, name) {
  if (!value || ![Object.prototype, null].includes(Object.getPrototypeOf(value))) throw new TypeError(`${name}: plain record required`);
  const descriptors = Object.getOwnPropertyDescriptors(value);
  if (Reflect.ownKeys(descriptors).length !== keys.length) throw new TypeError(`${name}: exact fields required`);
  const result = Object.create(null);
  for (const key of keys) {
    const d = descriptors[key];
    if (!d || !Object.hasOwn(d, 'value')) throw new TypeError(`${name}.${key}: data property required`);
    result[key] = d.value;
  }
  return result;
}
export function bytes(value, max, name) {
  if (Object.getPrototypeOf(value) !== Uint8Array.prototype) throw new TypeError(`${name}: Uint8Array required`);
  const brand = Reflect.apply(Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype), Symbol.toStringTag).get, value, []);
  if (brand !== 'Uint8Array') throw new TypeError(`${name}: Uint8Array brand required`);
  const buffer = Reflect.apply(Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype), 'buffer').get, value, []);
  try {Reflect.apply(Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, 'byteLength').get, buffer, []);}
  catch {throw new TypeError(`${name}: shared buffer forbidden`);}
  const length = Reflect.apply(Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype), 'byteLength').get, value, []);
  if (length > max) throw new RangeError(`${name}: byte ceiling`);
  const offset = Reflect.apply(Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype), 'byteOffset').get, value, []);
  // Avoid TypedArray.slice's caller-controlled constructor/Symbol.species access.
  const copy = new Uint8Array(length);
  copy.set(new Uint8Array(buffer, offset, length));
  return copy;
}
function array(value, max, name) {
  if (!Array.isArray(value) || Object.getPrototypeOf(value) !== Array.prototype) throw new TypeError(`${name}: array required`);
  const size = Object.getOwnPropertyDescriptor(value, 'length').value;
  if (size > max) throw new RangeError(`${name}: length ceiling`);
  const result = [];
  for (let i = 0; i < size; i++) {
    const d = Object.getOwnPropertyDescriptor(value, String(i));
    if (!d || !Object.hasOwn(d, 'value')) throw new TypeError(`${name}: dense data elements required`);
    result.push(d.value);
  }
  return result;
}
export function digest(value, name) {
  if (typeof value !== 'string' || !/^[a-f0-9]{64}$/.test(value)) throw new TypeError(`${name}: lowercase SHA-256 required`);
  return value;
}
export function capture(options) {
  const p = record(options, ['moduleBytes', 'moduleSha256', 'bytecode', 'trustedBytecodeSha256', 'launch', 'memory', 'initial'], 'options');
  const moduleBytes = bytes(p.moduleBytes, LIMITS.moduleBytes, 'module');
  const moduleSha256 = digest(p.moduleSha256, 'module pin');
  const image = bytes(p.bytecode, LIMITS.imageBytes, 'bytecode');
  const trust = digest(p.trustedBytecodeSha256, 'bytecode trust');
  const launch = record(p.launch, ['lanes', 'workgroup_size', 'workgroups', 'quantum', 'fuel', 'generation'], 'launch');
  const groups = array(launch.workgroups, 3, 'workgroups').map(v => uint(v, 'workgroup'));
  if (groups.length !== 3 || uint(launch.lanes, 'lanes') > LIMITS.lanes) throw new RangeError('launch bounds');
  const launchWords = [launch.lanes, launch.workgroup_size, ...groups, launch.quantum, launch.fuel, launch.generation].map(v => uint(v, 'launch'));
  const memory = record(p.memory, ['read_only', 'lane_partitioned', 'atomic'], 'memory');
  const buffers = ['read_only', 'lane_partitioned', 'atomic'].map(key => array(memory[key], LIMITS.guestWords, key).map(v => uint(v, key)));
  if (buffers.reduce((n, a) => n + a.length, 0) > LIMITS.guestWords) throw new RangeError('aggregate guest memory');
  const initial = p.initial === null ? [] : array(p.initial, LIMITS.lanes, 'initial').map(row => array(row, 64, 'register row').map(v => uint(v, 'register')));
  const cols = initial[0]?.length ?? 0;
  if (p.initial !== null && (initial.length !== launch.lanes || initial.some(row => row.length !== cols))) throw new RangeError('initial shape');
  const size = 88 + image.length + 4 * (buffers.reduce((n, a) => n + a.length, 0) + initial.length * cols);
  if (size > LIMITS.transferBytes) throw new RangeError('admission ceiling');
  const transfer = new Uint8Array(size);
  transfer.set(trust.match(/../g).map(v => Number.parseInt(v, 16)));
  const view = new DataView(transfer.buffer);
  const header = [image.length, ...launchWords, ...buffers.map(a => a.length), initial.length, cols];
  header.forEach((v, i) => view.setUint32(32 + i * 4, v, true));
  transfer.set(image, 88);
  let at = 88 + image.length;
  for (const words of [...buffers, ...initial]) for (const word of words) { view.setUint32(at, word, true); at += 4; }
  const safeOptions = { moduleBytes, moduleSha256, bytecode: image, trustedBytecodeSha256: trust,
    launch: { lanes: launchWords[0], workgroup_size: launchWords[1], workgroups: groups,
      quantum: launchWords[5], fuel: launchWords[6], generation: launchWords[7] },
    memory: { read_only: buffers[0], lane_partitioned: buffers[1], atomic: buffers[2] },
    initial: p.initial === null ? null : initial };
  return { moduleBytes, moduleSha256, transfer, safeOptions };
}
export function freeze(value) {
  if (value && typeof value === 'object') { for (const child of Object.values(value)) freeze(child); Object.freeze(value); }
  return value;
}

const signatures = Object.freeze({ cm_version: [0, 1], cm_begin: [1, 1], cm_write: [2, 1],
  cm_commit: [0, 1], cm_command: [3, 1], cm_result_len: [0, 1], cm_result_byte: [1, 1], cm_dispose: [0, 0] });

// Inspect the bytes, not a caller-authored manifest. Engine validation follows.
export function inspectModule(raw) {
  let at = 0;
  function byte(end = raw.length) { if (at >= end) throw new Error('truncated Wasm'); return raw[at++]; }
  function leb(end) {
    let n = 0;
    for (let i = 0; i < 5; i++) { const b = byte(end); if (i === 4 && (b & 0xf0)) throw new Error('Wasm integer overflow'); n += (b & 127) * 2 ** (7 * i); if (!(b & 128)) return n; }
    throw new Error('Wasm integer overflow');
  }
  function list(end, element) { const count = leb(end); if (count > 1_000_000) throw new Error('Wasm vector ceiling'); return Array.from({ length: count }, () => element()); }
  const magic = [0, 97, 115, 109, 1, 0, 0, 0];
  if (!magic.every(v => byte() === v)) throw new Error('Wasm magic/version');
  let types = [], functions = [], exports = [], memory = null;
  while (at < raw.length) {
    const id = byte(), length = leb(raw.length), end = at + length;
    if (end > raw.length) throw new Error('Wasm section extent');
    if (id === 1) types = list(end, () => { if (byte(end) !== 0x60) throw new Error('Wasm function type'); return [list(end, () => byte(end)), list(end, () => byte(end))]; });
    else if (id === 2) { if (leb(end) !== 0) throw new Error('module imports forbidden'); }
    else if (id === 3) functions = list(end, () => leb(end));
    else if (id === 5) {
      if (leb(end) !== 1 || leb(end) !== 1) throw new Error('one bounded nonshared memory required');
      memory = [leb(end), leb(end)];
      if (memory[0] < 1 || memory[0] > LIMITS.memoryPages || memory[1] !== LIMITS.memoryPages) throw new Error('linear memory ceiling');
    } else if (id === 7) exports = list(end, () => {
      const length = leb(end); if (length > 128 || at + length > end) throw new Error('export name extent');
      const name = new TextDecoder('utf-8', { fatal: true }).decode(raw.subarray(at, at + length)); at += length;
      return [name, byte(end), leb(end)];
    });
    else if (id === 8) throw new Error('module start forbidden');
    else { at = end; }
    if (at !== end) throw new Error('Wasm section trailing bytes');
  }
  if (!memory) throw new Error('missing memory');
  const seen = new Set();
  for (const [name, kind, index] of exports) {
    if (seen.has(name)) throw new Error('duplicate export'); seen.add(name);
    if (name === 'memory') { if (kind !== 2 || index !== 0) throw new Error('memory export'); }
    else if (name === '__data_end' || name === '__heap_base') { if (kind !== 3) throw new Error('linker global export'); }
    else {
      const signature = signatures[name], type = types[functions[index]];
      if (!signature || kind !== 0 || !type || type[0].length !== signature[0] || type[1].length !== signature[1] || [...type[0], ...type[1]].some(v => v !== 0x7f)) throw new Error(`unexpected export/signature: ${name}`);
    }
  }
  for (const name of ['memory', ...Object.keys(signatures)]) if (!seen.has(name)) throw new Error(`missing export: ${name}`);
  return seen;
}
