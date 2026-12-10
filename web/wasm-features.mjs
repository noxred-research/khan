import table from './wasm-opcodes.json' with {type: 'json'};
import {instantiatePackage} from './wasm-runtime.mjs';

/**
 * Progressive CPU feature sets (ADR-K019, ADR-K025).
 *
 * A feature-set package holds one artifact per feature set: the scalar `mvp`
 * baseline plus optional `simd128` and `threads` artifacts. Each optional
 * feature has a minimal executable probe module (`WebAssembly.validate`).
 * `selectFeatureSet` picks the most capable entry whose requirements all
 * probe as present; the baseline requires nothing, so selection always has a
 * deterministic scalar fallback. `instantiateFeatureSet` additionally inspects
 * the actual module bytes, so a baseline that merely happens to run on an
 * engine with SIMD is still rejected. The instruction table is shared with the
 * Rust build-time inspector (khan/src/wasm_features.rs).
 */

export const FEATURE_SETS = Object.freeze({
  mvp: Object.freeze({allowed: [], required: [], requires: [], targetFeatures: []}),
  simd128: Object.freeze({allowed: ['simd128'], required: [], requires: ['simd128'], targetFeatures: ['simd128']}),
  threads: Object.freeze({
    allowed: ['atomics', 'bulk-memory', 'shared-memory'],
    required: ['shared-memory'],
    requires: ['atomics', 'bulk-memory', 'cross-origin-isolated', 'shared-memory'],
    targetFeatures: ['atomics', 'bulk-memory', 'bulk-memory-opt'],
  }),
});
// Most capable first. A deployment that is not cross-origin isolated falls
// through `threads` to `simd128`, then to the scalar baseline.
export const PREFERENCE = Object.freeze(['threads', 'simd128', 'mvp']);
// Feature sets with no emitter: a manifest naming one is refused, never ignored.
export const REFUSED_FEATURE_SETS = Object.freeze({
  memory64: 'memory64 needs a separate wasm64 data layout and ABI that are not specified; no memory64 artifact exists',
});
const CUSTOM_SECTIONS = new Set(['khan.abi', 'name', 'target_features']);
const MAX_MODULE_BYTES = 8 * 1024 * 1024;
const MAX_NAME_BYTES = 65536;

function ensure(condition, message) {
  if (!condition) throw new Error(message);
}

function expand(rows) {
  const opcodes = new Map();
  for (const row of rows) {
    const [low, high] = Array.isArray(row.op) ? row.op : [row.op, row.op];
    for (let op = low; op <= high; op++) {
      ensure(!opcodes.has(op), `duplicate opcode row ${op}`);
      opcodes.set(op, row);
    }
  }
  return opcodes;
}
const SINGLE = expand(table.single);
const PREFIXED = new Map([[0xfc, expand(table.fc)], [0xfd, expand(table.fd)], [0xfe, expand(table.fe)]]);
const CONSTANT_OPS = new Set([0x0b, 0x23, 0x41, 0x42, 0x43, 0x44, 0xd0, 0xd2]);
const EXTENDED_CONST_OPS = new Set([0x6a, 0x6b, 0x6c, 0x7c, 0x7d, 0x7e]);

class Bytes {
  constructor(bytes, at, end) {
    this.bytes = bytes;
    this.at = at;
    this.end = end;
  }
  u8() {
    ensure(this.at < this.end, 'F013: truncated Wasm module');
    return this.bytes[this.at++];
  }
  leb(maxBytes = 5) {
    let value = 0;
    let scale = 1;
    for (let i = 0; i < maxBytes; i++) {
      const byte = this.u8();
      value += (byte & 127) * scale;
      scale *= 128;
      if (!(byte & 128)) return value;
    }
    throw new Error('F013: oversized LEB128 integer in Wasm module');
  }
  skip(count) {
    ensure(count <= this.end - this.at, 'F013: truncated Wasm module');
    this.at += count;
  }
  count() {
    const count = this.leb();
    ensure(count <= this.end - this.at, 'F013: Wasm item count exceeds section size');
    return count;
  }
  name() {
    const length = this.leb();
    ensure(length <= MAX_NAME_BYTES && length <= this.end - this.at, 'F013: Wasm name budget exhausted');
    let text;
    try {
      text = new TextDecoder('utf-8', {fatal: true, ignoreBOM: true}).decode(this.bytes.subarray(this.at, this.at + length));
    } catch {
      throw new Error('F013: invalid UTF-8 name');
    }
    this.at += length;
    return text;
  }
}

function valueType(byte, found) {
  const key = `0x${byte.toString(16)}`;
  ensure(Object.hasOwn(table.valtypes, key), `F010: unrecognized Wasm value type ${key}`);
  if (table.valtypes[key]) found.add(table.valtypes[key]);
}

function blockType(r, found) {
  const first = r.u8();
  if (first === 0x40) return;
  if (Object.hasOwn(table.valtypes, `0x${first.toString(16)}`)) {
    valueType(first, found);
    return;
  }
  // A signed type index: a block with parameters or several results.
  found.add('multivalue');
  let byte = first;
  for (let i = 0; i < 4 && byte & 128; i++) byte = r.u8();
  ensure(!(byte & 128), 'F013: oversized block type');
}

// funcref is the one MVP table element type; every other reference type is a proposal.
function tableElementType(r, found) {
  const type = r.u8();
  if (type !== 0x70) valueType(type, found);
}

function memArg(r, found) {
  const alignment = r.leb();
  if (alignment & 0x40) {
    found.add('multi-memory');
    r.leb();
  }
  r.leb(10);
}

function scanInstructions(r, found, constant) {
  let depth = 0;
  for (;;) {
    const op = r.u8();
    let sub;
    let row;
    if (PREFIXED.has(op)) {
      sub = r.leb();
      row = PREFIXED.get(op).get(sub);
    } else {
      row = SINGLE.get(op);
    }
    ensure(row, `F010: unrecognized Wasm opcode 0x${op.toString(16)}${sub === undefined ? '' : ` sub-opcode ${sub}`}`);
    if (row.feature) found.add(row.feature);
    if (constant && !(op === 0xfd && sub === 12) && !CONSTANT_OPS.has(op)) {
      ensure(EXTENDED_CONST_OPS.has(op), 'F011: non-constant instruction in a Wasm initializer');
      found.add('extended-const');
    }
    switch (row.imm) {
      case 'none': break;
      case 'blocktype': blockType(r, found); break;
      case 'u32': r.leb(); break;
      case 'u32x2': r.leb(); r.leb(); break;
      case 'br_table': {
        const count = r.count();
        for (let i = 0; i <= count; i++) r.leb();
        break;
      }
      case 'select_t': {
        const count = r.count();
        for (let i = 0; i < count; i++) valueType(r.u8(), found);
        break;
      }
      case 'memarg': memArg(r, found); break;
      case 'memarg_lane': memArg(r, found); r.u8(); break;
      case 's32': case 'heaptype': r.leb(5); break;
      case 's64': r.leb(10); break;
      case 'f32': r.skip(4); break;
      case 'f64': r.skip(8); break;
      case 'v128': case 'shuffle': r.skip(16); break;
      case 'lane': case 'fence': r.u8(); break;
      default: throw new Error(`unknown immediate kind ${row.imm}`);
    }
    if (op === 0x0b || op === 0x18) {
      if (depth === 0) return;
      depth--;
    } else if (op === 0x02 || op === 0x03 || op === 0x04 || op === 0x06) {
      depth++;
    }
  }
}

function limits(r, found, kind) {
  const flags = r.leb();
  ensure(flags <= 7 && !(kind === 'table' && flags & 2), `F012: unsupported Wasm ${kind} limits flags ${flags}`);
  const shared = Boolean(flags & 2);
  const memory64 = Boolean(flags & 4);
  if (shared) found.add('shared-memory');
  if (memory64) found.add('memory64');
  const minimum = r.leb(10);
  const maximum = flags & 1 ? r.leb(10) : null;
  return {shared, memory64, minimum, maximum};
}

/**
 * Decode a module's declarations and every instruction, reporting the optional
 * proposals it actually uses. This is a feature detector, not a validator;
 * malformed input and any opcode, type or section outside the table throw.
 * Returns `{features, memories, customSections, targetFeatures, hasStart}`.
 */
export function inspectModule(input) {
  ensure(input instanceof Uint8Array && input.length >= 8 && input.length <= MAX_MODULE_BYTES, 'F013: invalid Wasm byte budget');
  ensure([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0].every((b, i) => input[i] === b), 'F013: invalid Wasm header');
  const found = new Set();
  const memories = [];
  const customSections = [];
  const targetFeatures = [];
  const globals = [];
  const imports = [];
  let hasStart = false;
  const module = new Bytes(input, 8, input.length);
  while (module.at < module.end) {
    const id = module.u8();
    const size = module.leb();
    ensure(size <= module.end - module.at, 'F013: truncated Wasm section');
    const r = new Bytes(input, module.at, module.at + size);
    module.at += size;
    switch (id) {
      case 0: {
        const name = r.name();
        customSections.push(name);
        if (name === 'target_features') {
          const count = r.count();
          for (let i = 0; i < count; i++) targetFeatures.push(`${String.fromCharCode(r.u8())}${r.name()}`);
        }
        r.at = r.end;
        break;
      }
      case 1: {
        const count = r.count();
        for (let i = 0; i < count; i++) {
          ensure(r.u8() === 0x60, 'F010: unrecognized Wasm type form');
          for (let part = 0; part < 2; part++) {
            const arity = r.count();
            if (part === 1 && arity > 1) found.add('multivalue');
            for (let j = 0; j < arity; j++) valueType(r.u8(), found);
          }
        }
        break;
      }
      case 2: {
        const count = r.count();
        for (let i = 0; i < count; i++) {
          const importModule = r.name();
          const importName = r.name();
          const kind = r.u8();
          imports.push({module: importModule, name: importName, kind});
          if (kind === 0) r.leb();
          else if (kind === 1) { tableElementType(r, found); limits(r, found, 'table'); }
          else if (kind === 2) memories.push({imported: true, ...limits(r, found, 'memory')});
          else if (kind === 3) {
            valueType(r.u8(), found);
            const mutable = r.u8();
            ensure(mutable <= 1, 'F012: invalid global mutability');
            if (mutable) found.add('mutable-globals');
            globals.push(mutable);
          } else if (kind === 4) { found.add('exception-handling'); r.u8(); r.leb(); }
          else throw new Error(`F010: unrecognized Wasm import kind ${kind}`);
        }
        break;
      }
      case 3: {
        const count = r.count();
        for (let i = 0; i < count; i++) r.leb();
        break;
      }
      case 4: {
        const count = r.count();
        if (count > 1) found.add('reference-types');
        for (let i = 0; i < count; i++) { tableElementType(r, found); limits(r, found, 'table'); }
        break;
      }
      case 5: {
        const count = r.count();
        if (count > 1) found.add('multi-memory');
        for (let i = 0; i < count; i++) memories.push({imported: false, ...limits(r, found, 'memory')});
        break;
      }
      case 6: {
        const count = r.count();
        for (let i = 0; i < count; i++) {
          valueType(r.u8(), found);
          globals.push(r.u8());
          scanInstructions(r, found, true);
        }
        break;
      }
      case 7: {
        const count = r.count();
        for (let i = 0; i < count; i++) {
          r.name();
          const kind = r.u8();
          const index = r.leb();
          if (kind === 3 && globals[index] === 1) found.add('mutable-globals');
          if (kind === 4) found.add('exception-handling');
        }
        break;
      }
      case 8: r.leb(); hasStart = true; break;
      case 9: {
        const count = r.count();
        for (let i = 0; i < count; i++) {
          const flags = r.leb();
          ensure(flags <= 7, `F012: unsupported element segment flags ${flags}`);
          if (flags & 3) found.add('bulk-memory');
          if (flags & 4) found.add('reference-types');
          if (flags & 2 && !(flags & 1)) r.leb(); // explicit table index
          if (!(flags & 1)) scanInstructions(r, found, true); // active offset
          if (flags & 3) { // element kind (funcref) or reference type
            if (flags & 4) valueType(r.u8(), found);
            else ensure(r.u8() === 0, 'F010: unrecognized element kind');
          }
          const items = r.count();
          for (let j = 0; j < items; j++) {
            if (flags & 4) scanInstructions(r, found, true);
            else r.leb();
          }
        }
        break;
      }
      case 10: {
        const count = r.count();
        for (let i = 0; i < count; i++) {
          const length = r.leb();
          ensure(length <= r.end - r.at, 'F013: truncated Wasm function body');
          const body = new Bytes(input, r.at, r.at + length);
          r.at += length;
          const groups = body.count();
          let locals = 0;
          for (let j = 0; j < groups; j++) {
            locals += body.leb();
            ensure(locals <= 50000, 'F013: Wasm local budget exhausted');
            valueType(body.u8(), found);
          }
          scanInstructions(body, found, false);
          ensure(body.at === body.end, 'F013: trailing Wasm function body bytes');
        }
        break;
      }
      case 11: {
        const count = r.count();
        for (let i = 0; i < count; i++) {
          const flags = r.leb();
          ensure(flags <= 2, `F012: unsupported data segment flags ${flags}`);
          if (flags === 1) found.add('bulk-memory');
          if (flags === 2) { found.add('multi-memory'); r.leb(); }
          if (flags !== 1) scanInstructions(r, found, true);
          r.skip(r.leb());
        }
        break;
      }
      case 12: r.leb(); found.add('bulk-memory'); break;
      case 13: {
        found.add('exception-handling');
        r.at = r.end;
        break;
      }
      default: throw new Error(`F010: unrecognized Wasm section ${id}`);
    }
    ensure(r.at === r.end, 'F013: trailing Wasm section bytes');
  }
  return Object.freeze({features: [...found].sort(), memories, customSections, targetFeatures, hasStart, imports});
}

/** Throw unless the inspected module uses exactly what its feature set permits. */
export function assertFeatureSet(inspection, name) {
  ensure(Object.hasOwn(FEATURE_SETS, name), `F004: unknown feature set ${name}`);
  const set = FEATURE_SETS[name];
  const extra = inspection.features.filter(feature => !set.allowed.includes(feature));
  ensure(extra.length === 0, `F001: ${name} module uses optional features outside its feature set: ${extra.join(', ')}`);
  const missing = set.required.filter(feature => !inspection.features.includes(feature));
  ensure(missing.length === 0, `F001: ${name} module lacks required features: ${missing.join(', ')}`);
  ensure(!inspection.hasStart, 'F005: feature-set modules may not contain start sections');
  const unlisted = inspection.customSections.filter(section => !CUSTOM_SECTIONS.has(section));
  ensure(unlisted.length === 0, `F002: custom sections outside the allowlist: ${unlisted.join(', ')}`);
  ensure(name !== 'mvp' || !inspection.customSections.includes('target_features'), 'F002: the mvp baseline carries no target_features section');
  const claimed = inspection.targetFeatures.filter(entry => entry[0] !== '+' || !set.targetFeatures.includes(entry.slice(1)));
  ensure(claimed.length === 0, `F002: target_features outside ${name}: ${claimed.join(', ')}`);
}

function hexBytes(text) {
  return Uint8Array.from(text.match(/../g), byte => parseInt(byte, 16));
}

/** Executable capability probes. `webAssembly` and `crossOriginIsolated` are injectable for tests. */
export function probeHost({
  webAssembly = globalThis.WebAssembly,
  crossOriginIsolated = globalThis.crossOriginIsolated,
  sharedArrayBuffer = globalThis.SharedArrayBuffer,
} = {}) {
  const validates = bytes => {
    try { return webAssembly.validate(bytes) === true; } catch { return false; }
  };
  const features = {};
  for (const [feature, hex] of Object.entries(table.probes)) features[feature] = validates(hexBytes(hex));
  // A validating shared memory declaration is not enough: construct one.
  let constructible = false;
  try {
    const memory = new webAssembly.Memory({initial: 1, maximum: 1, shared: true});
    constructible = typeof sharedArrayBuffer === 'function' && memory.buffer instanceof sharedArrayBuffer;
  } catch { /* absent or forbidden */ }
  features['shared-memory'] = features['shared-memory'] && constructible;
  // null: the host has no browser isolation concept (for example Node).
  const isolated = typeof crossOriginIsolated === 'boolean' ? crossOriginIsolated : null;
  return Object.freeze({features: Object.freeze(features), crossOriginIsolated: isolated});
}

function satisfied(requirement, probes) {
  if (requirement === 'cross-origin-isolated') return probes.crossOriginIsolated !== false;
  return probes.features[requirement] === true;
}

const sameList = (a, b) => Array.isArray(a) && a.length === b.length && a.every((value, i) => value === b[i]);

/**
 * Selection works on a neutral view `{entries: [{feature_set, requires, observed_features, package}]}` that
 * web-manifest.mjs derives from a validated `khan.web.json` (`featureView`). The caller has already validated
 * the manifest; the view is re-checked only for what selection itself relies on.
 */
function checkedView(view) {
  ensure(view && Array.isArray(view.entries) && view.entries.length >= 1 && view.entries.length <= PREFERENCE.length, 'invalid feature-set view');
  const seen = new Set();
  for (const entry of view.entries) {
    ensure(Object.hasOwn(FEATURE_SETS, entry.feature_set) && !seen.has(entry.feature_set), `F004: unknown or duplicate feature set ${entry.feature_set}`);
    seen.add(entry.feature_set);
    ensure(sameList(entry.requires, FEATURE_SETS[entry.feature_set].requires), `F003: ${entry.feature_set} requirements differ from the feature-set table`);
  }
  ensure(seen.has('mvp'), 'F003: a scalar mvp baseline entry is required');
  return view;
}

function plan(manifest, probes) {
  const rejected = [];
  const eligible = [];
  for (const name of PREFERENCE) {
    const entry = manifest.entries.find(candidate => candidate.feature_set === name);
    if (!entry) continue;
    const missing = entry.requires.filter(requirement => !satisfied(requirement, probes));
    if (missing.length) rejected.push({feature_set: name, missing});
    else eligible.push(entry);
  }
  return {eligible, rejected};
}

/** Pure selection: the most capable entry whose requirements all probe present. */
export function selectFeatureSet(manifestInput, host = {}) {
  const manifest = checkedView(manifestInput);
  const probes = probeHost(host);
  const {eligible, rejected} = plan(manifest, probes);
  return Object.freeze({feature_set: eligible[0].feature_set, probes, rejected});
}

/**
 * Select, inspect and instantiate. `loadBytes(featureSet)` supplies bytes only
 * for candidates that probe as supported. Inspection failure of any candidate,
 * including the baseline, is a hard error and never a silent fallback; a
 * module that the engine itself refuses after passing its probes falls back.
 */
export async function instantiateFeatureSet(manifestInput, loadBytes, {output, maxOutputBytes, ...host} = {}) {
  const manifest = checkedView(manifestInput);
  const webAssembly = host.webAssembly ?? globalThis.WebAssembly;
  const probes = probeHost(host);
  const {eligible, rejected} = plan(manifest, probes);
  for (const entry of eligible) {
    const supplied = await loadBytes(entry.feature_set);
    ensure(supplied instanceof Uint8Array || supplied instanceof ArrayBuffer, 'loadBytes must return bytes');
    const bytes = new Uint8Array(supplied);
    const inspection = inspectModule(bytes);
    assertFeatureSet(inspection, entry.feature_set);
    ensure(sameList(inspection.features, entry.observed_features), `F001: ${entry.feature_set} observed-feature declaration differs from the module`);
    if (entry.feature_set !== 'mvp' && !webAssembly.validate(bytes)) {
      rejected.push({feature_set: entry.feature_set, missing: ['engine-validation']});
      continue;
    }
    const instance = await instantiatePackage(entry.package, bytes, {output, ...(maxOutputBytes === undefined ? {} : {maxOutputBytes})});
    return Object.freeze({instance, selection: Object.freeze({feature_set: entry.feature_set, probes, rejected})});
  }
  throw new Error('F003: no feature set could be instantiated');
}
