/**
 * Approved host imports, default-deny authorities and explicit async state machines (ADR-K021, P009-T05).
 *
 * A host package is a core Wasm module plus the `authorities` section of its `khan.web.json` (world khan-web-host-v1). Every host function the module
 * imports must (1) exist in the fixed registry below, (2) be listed in the manifest's approved `imports`, and
 * (3) belong to an authority the manifest grants. Anything else is refused before instantiation, and the import
 * object handed to the engine contains only granted functions, so a refused function is also absent at link time.
 *
 * Asynchrony is an explicit state machine, not JSPI: the module's `khan_step()` returns 0 (done), 1 (waiting on a
 * pending host request) or 2 (more work). The host awaits pending requests only between steps, so no host
 * completion ever enters the module re-entrantly and no engine suspension feature is required.
 *
 * Adapter kind and coarse adapter information are authorities separate from `webgpu.compute`. No registry entry
 * can reach `GPUAdapterInfo.device` or `.description`, raw numeric self-test output, uncoarsened timers or
 * timestamp-query results; their names are a forbidden list and are refused even when a manifest approves them.
 * Components and WASI worlds are a separate route (component-adapter.mjs, a pinned jco transpile experiment); this
 * loader refuses them with C001/C002/C003.
 * This is a trusted-wrapper boundary: it constrains the Khan instance through its imports, not the surrounding
 * realm (a Worker keeps its ambient browser authority).
 */

import {validateWebManifest, verifyModule} from './web-manifest.mjs';

export const HOST_MODULE = 'khan_host';
export const HOST_PROFILE = 'khan-web-host-v1';

const I32 = 0x7f;
const I64 = 0x7e;

/** Import registry: the complete set of host functions any Khan module may be granted. */
export const IMPORT_REGISTRY = Object.freeze({
  console_write: {authority: 'console.write', params: [I32, I32], results: [I32]},
  dom_set_text: {authority: 'dom.text', params: [I32, I32, I32], results: [I32]},
  storage_get: {authority: 'storage.session', params: [I32, I32, I32, I32], results: [I32]},
  storage_set: {authority: 'storage.session', params: [I32, I32, I32, I32], results: [I32]},
  fetch_start: {authority: 'fetch.get', params: [I32, I32], results: [I32]},
  async_status: {authority: 'fetch.get', params: [I32], results: [I32]},
  async_result: {authority: 'fetch.get', params: [I32, I32, I32], results: [I32]},
  async_cancel: {authority: 'fetch.get', params: [I32], results: [I32]},
  async_release: {authority: 'fetch.get', params: [I32], results: [I32]},
  clock_coarse_ms: {authority: 'clock.coarse', params: [], results: [I64]},
  random_fill: {authority: 'random.fill', params: [I32, I32], results: [I32]},
  gpu_compute_granted: {authority: 'webgpu.compute', params: [], results: [I32]},
  gpu_adapter_kind: {authority: 'webgpu.adapter-kind', params: [], results: [I32]},
  gpu_coarse_vendor: {authority: 'webgpu.coarse-adapter-info', params: [I32, I32], results: [I32]},
  gpu_coarse_architecture: {authority: 'webgpu.coarse-adapter-info', params: [I32, I32], results: [I32]},
});

export const AUTHORITIES = Object.freeze([
  'console.write', 'dom.text', 'storage.session', 'fetch.get', 'clock.coarse', 'random.fill',
  'webgpu.compute', 'webgpu.adapter-kind', 'webgpu.coarse-adapter-info',
]);

/** Names no manifest can approve: device/description, raw self-test output, raw timers, ambient escape hatches. */
export const FORBIDDEN_IMPORTS = Object.freeze([
  'gpu_adapter_device', 'gpu_adapter_description', 'gpu_adapter_info', 'gpu_adapter_info_raw',
  'selftest_raw', 'selftest_output', 'numeric_selftest_output',
  'clock_raw', 'clock_ns', 'performance_now', 'timestamp_query', 'gpu_timestamp_query',
  'fetch_any', 'eval', 'dom_query_selector', 'dom_inner_html', 'storage_local', 'cookie_get',
]);

export const ADAPTER_KINDS = Object.freeze(['hardware', 'fallback-software', 'unreported']);

/** Negative results of import calls. Non-negative values are successes, handles or lengths. */
export const ERR = Object.freeze({
  DENIED: -1, BOUNDS: -2, LIMIT: -3, UNSUPPORTED: -4, NETWORK: -10, HTTP: -11, TOO_LARGE: -12, TIMEOUT: -13, FAILED_STATE: -14,
});
export const ASYNC_STATE = Object.freeze({PENDING: 0, READY: 1, FAILED: 2, CANCELLED: 3});
export const STEP = Object.freeze({DONE: 0, WAITING: 1, MORE: 2});

export class HostAuthorityError extends Error {
  constructor(code, message) {
    super(`${code}: ${message}`);
    this.name = 'HostAuthorityError';
    this.code = code;
  }
}

const refuse = (code, message) => { throw new HostAuthorityError(code, message); };
const ensure = (condition, code, message) => { if (!condition) refuse(code, message); };

/** Minimal import/type reader; the engine remains the validator of everything else. */
export function readModuleImports(bytes) {
  ensure(bytes instanceof Uint8Array && bytes.length >= 8, 'H005', 'module bytes required');
  const header = [0, 0x61, 0x73, 0x6d];
  ensure(header.every((b, i) => bytes[i] === b), 'H005', 'not a WebAssembly binary');
  // Component-model binaries share the magic with a different version/layer word.
  if (bytes[4] === 0x0d && bytes[5] === 0x00 && bytes[6] === 0x01 && bytes[7] === 0x00) {
    refuse('C001', 'component-model binary: a version-pinned component adapter (jco/wasmtime route) is required and is not part of this loader; only core modules for the khan-web-host-v1 world load here. Components load only through the separate pinned adapter experiment (component-adapter.mjs, khan.component.json descriptor, component/pins.json)');
  }
  ensure(bytes[4] === 1 && bytes[5] === 0 && bytes[6] === 0 && bytes[7] === 0, 'H005', 'unsupported Wasm version');
  let at = 8;
  const u32 = () => {
    let value = 0;
    for (let i = 0; i < 5; i++) {
      ensure(at < bytes.length, 'H005', 'truncated module');
      const byte = bytes[at++];
      value += (byte & 0x7f) * 2 ** (7 * i);
      if (!(byte & 0x80)) return value;
    }
    return refuse('H005', 'oversized integer');
  };
  const name = () => {
    const length = u32();
    ensure(length <= 65536 && at + length <= bytes.length, 'H005', 'name budget');
    let text;
    try {
      text = new TextDecoder('utf-8', {fatal: true}).decode(bytes.subarray(at, at + length));
    } catch {
      return refuse('H005', 'invalid UTF-8 name');
    }
    at += length;
    return text;
  };
  const types = [];
  const imports = [];
  while (at < bytes.length) {
    const id = bytes[at++];
    const size = u32();
    const end = at + size;
    ensure(end <= bytes.length, 'H005', 'truncated section');
    if (id === 1) {
      for (let count = u32(), i = 0; i < count; i++) {
        ensure(bytes[at++] === 0x60, 'H005', 'non-function type');
        const read = () => { const n = u32(); const list = Array.from(bytes.subarray(at, at + n)); at += n; return list; };
        types.push({params: read(), results: read()});
      }
    } else if (id === 2) {
      for (let count = u32(), i = 0; i < count; i++) {
        const module = name();
        const field = name();
        const kind = bytes[at++];
        let type;
        if (kind === 0) type = types[u32()];
        else if (kind === 1) { at++; const flags = u32(); u32(); if (flags & 1) u32(); }
        else if (kind === 2) { const flags = u32(); u32(); if (flags & 1) u32(); }
        else if (kind === 3) { at += 2; }
        else if (kind === 4) { at++; u32(); }
        else refuse('H005', `unknown import kind ${kind}`);
        imports.push({module, name: field, kind, type});
      }
    }
    at = end;
  }
  return imports;
}

/**
 * Validate the host-world view of a web manifest. The unified validator (web-manifest.mjs) owns structure, section
 * configuration, digests and cross-field rules; this adds the host registry rules: approved imports must exist in the
 * registry (H001), may not be on the forbidden list (H001), and need a granted authority (H003).
 */
export function validateAuthorityManifest(input) {
  const world = input?.package?.world;
  if (world !== HOST_PROFILE) {
    refuse('C003', `host profile ${JSON.stringify(world)} is unsupported: this loader implements only ${HOST_PROFILE}; WASI/component worlds need a separately pinned adapter (component-adapter.mjs loads only the worlds pinned in component/pins.json; declared worlds, adapter names and versions are not trusted without a pin)`);
  }
  const manifest = validateWebManifest(input);
  const authorities = manifest.authorities;
  const granted = new Set(authorities.granted);
  const approved = new Set();
  for (const name of authorities.approved_imports) {
    ensure(!FORBIDDEN_IMPORTS.includes(name), 'H001', `import ${name} is forbidden: no manifest can approve device/description, raw self-test output, raw timers or timestamp queries`);
    ensure(Object.hasOwn(IMPORT_REGISTRY, name), 'H001', `import ${name} is not in the host registry`);
    ensure(!approved.has(name), 'H005', `duplicate approved import ${name}`);
    approved.add(name);
    const authority = IMPORT_REGISTRY[name].authority;
    ensure(granted.has(authority), 'H003', `approved import ${name} needs authority ${authority}, which the manifest does not grant`);
  }
  const module = manifest._modules.get('mvp').file;
  return {
    target: authorities.target, granted, approved, module: {path: module.path, sha256: module.sha256},
    web: manifest, limits: {...manifest.resources.host_limits}, fetch: authorities.fetch, dom: authorities.dom, storage: authorities.storage,
    clock: authorities.clock, random: authorities.random,
  };
}

const sameList = (a, b) => a.length === b.length && a.every((v, i) => v === b[i]);

/** Check the module's actual imports against registry, approvals and grants. Returns the normalized manifest. */
export function validateHostPackage(manifestInput, bytes) {
  const manifest = validateAuthorityManifest(manifestInput);
  const imports = readModuleImports(bytes);
  for (const item of imports) {
    if (item.module.startsWith('wasi:') || item.module.startsWith('wasi_')) {
      refuse('C002', `import ${item.module}.${item.name} needs a WASI interface; the khan-web-host-v1 world provides none and no pinned WASI adapter is installed in this loader (the separate component adapter links no WASI shim either), so the module is refused instead of linked against a shim`);
    }
    ensure(item.module === HOST_MODULE, 'H001', `import ${item.module}.${item.name} is outside the ${HOST_MODULE} registry (ambient imports are denied)`);
    ensure(item.kind === 0, 'H001', `import ${item.name} must be a function; imported memory, tables and globals are denied`);
    ensure(!FORBIDDEN_IMPORTS.includes(item.name), 'H001', `import ${item.name} is forbidden: it would expose device/description, raw self-test output, an uncoarsened timer or timestamp-query data`);
    const entry = IMPORT_REGISTRY[item.name];
    ensure(Object.hasOwn(IMPORT_REGISTRY, item.name), 'H001', `import ${item.name} is not in the host registry`);
    ensure(manifest.approved.has(item.name), 'H002', `import ${item.name} (authority ${entry.authority}) is not in the manifest's approved imports (default-deny)`);
    ensure(manifest.granted.has(entry.authority), 'H003', `import ${item.name} needs authority ${entry.authority}, which the manifest does not grant`);
    ensure(item.type && sameList(item.type.params, entry.params) && sameList(item.type.results, entry.results), 'H001', `import ${item.name} has a signature different from the registry`);
    if (manifest.target === 'cpu-only') ensure(!entry.authority.startsWith('webgpu.'), 'H004', `cpu-only artifact imports ${item.name}`);
  }
  return manifest;
}

/** The only adapter data a host may hand to an instance: three coarse fields. Reads nothing else. */
export function coarsenAdapterInfo(info) {
  if (info === null || info === undefined) return Object.freeze({kind: 'unreported', vendor: '', architecture: ''});
  const clean = value => (typeof value === 'string' && /^[a-z0-9][a-z0-9._-]{0,31}$/.test(value) ? value : '');
  const fallback = info.isFallbackAdapter;
  return Object.freeze({
    kind: fallback === true ? 'fallback-software' : fallback === false ? 'hardware' : 'unreported',
    vendor: clean(info.vendor),
    architecture: clean(info.architecture),
  });
}

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder('utf-8', {fatal: true});

function view(memory, ptr, length, maximum) {
  if (!Number.isInteger(ptr) || !Number.isInteger(length) || ptr < 0 || length < 0) return ERR.BOUNDS;
  if (length > maximum) return ERR.LIMIT;
  if (ptr + length > memory.buffer.byteLength) return ERR.BOUNDS;
  return new Uint8Array(memory.buffer, ptr, length);
}

/**
 * Build the import object for a validated manifest. Functions of ungranted authorities are not created.
 * `hooks` carries host effects: `console(text)`, `dom(slotId, text)`, `fetch`, `now()`, `random(bytes)`, `gpu`.
 */
function buildImports(manifest, hooks, state) {
  const env = {};
  const {granted, approved} = manifest;
  const memory = () => state.memory;
  const make = {
    console_write: (ptr, len) => {
      const bytes = view(memory(), ptr, len, 4096);
      if (typeof bytes === 'number') return bytes;
      if (state.consoleBytes + len > 65536) return ERR.LIMIT;
      state.consoleBytes += len;
      try { hooks.console(textDecoder.decode(bytes)); } catch { return ERR.FAILED_STATE; }
      return 0;
    },
    dom_set_text: (slot, ptr, len) => {
      if (!Number.isInteger(slot) || slot < 0 || slot >= manifest.dom.slots.length) return ERR.DENIED;
      const bytes = view(memory(), ptr, len, 4096);
      if (typeof bytes === 'number') return bytes;
      if (++state.domWrites > 256) return ERR.LIMIT;
      try { hooks.dom(manifest.dom.slots[slot], textDecoder.decode(bytes)); } catch { return ERR.FAILED_STATE; }
      return 0;
    },
    storage_set: (kptr, klen, vptr, vlen) => {
      const key = view(memory(), kptr, klen, 256);
      if (typeof key === 'number') return key;
      const value = view(memory(), vptr, vlen, 65536);
      if (typeof value === 'number') return value;
      const name = textDecoder.decode(key);
      const previous = state.storage.get(name)?.length ?? 0;
      const bytes = [...state.storage.values()].reduce((n, v) => n + v.length, 0) - previous + value.length;
      if ((!state.storage.has(name) && state.storage.size >= manifest.storage.max_keys) || bytes > manifest.storage.max_bytes) return ERR.LIMIT;
      state.storage.set(name, Uint8Array.from(value));
      return 0;
    },
    storage_get: (kptr, klen, dst, cap) => {
      const key = view(memory(), kptr, klen, 256);
      if (typeof key === 'number') return key;
      const value = state.storage.get(textDecoder.decode(key));
      if (!value) return ERR.UNSUPPORTED;
      const out = view(memory(), dst, cap, 65536);
      if (typeof out === 'number') return out;
      if (value.length > cap) return ERR.LIMIT;
      out.set(value);
      return value.length;
    },
    fetch_start: (ptr, len) => {
      const bytes = view(memory(), ptr, len, 2048);
      if (typeof bytes === 'number') return bytes;
      return state.fetches.start(textDecoder.decode(bytes));
    },
    async_status: handle => state.fetches.status(handle),
    async_result: (handle, dst, cap) => {
      const out = view(memory(), dst, cap, 8_388_608);
      if (typeof out === 'number') return out;
      return state.fetches.result(handle, out);
    },
    async_cancel: handle => state.fetches.cancel(handle),
    async_release: handle => state.fetches.release(handle),
    clock_coarse_ms: () => {
      const resolution = manifest.clock.resolution_ms;
      return BigInt(Math.floor(hooks.now() / resolution) * resolution);
    },
    random_fill: (ptr, len) => {
      const bytes = view(memory(), ptr, len, manifest.random.max_bytes);
      if (typeof bytes === 'number') return bytes;
      hooks.random(bytes);
      return len;
    },
    gpu_compute_granted: () => (hooks.gpu?.compute === true ? 1 : 0),
    gpu_adapter_kind: () => ADAPTER_KINDS.indexOf(hooks.gpu?.adapter?.kind ?? 'unreported'),
    gpu_coarse_vendor: (dst, cap) => writeText(memory(), dst, cap, hooks.gpu?.adapter?.vendor ?? ''),
    gpu_coarse_architecture: (dst, cap) => writeText(memory(), dst, cap, hooks.gpu?.adapter?.architecture ?? ''),
  };
  for (const name of Object.keys(IMPORT_REGISTRY)) {
    if (approved.has(name) && granted.has(IMPORT_REGISTRY[name].authority)) env[name] = make[name];
  }
  return env;
}

function writeText(memory, dst, cap, text) {
  const bytes = textEncoder.encode(text);
  const out = view(memory, dst, cap, 64);
  if (typeof out === 'number') return out;
  if (bytes.length > cap) return ERR.LIMIT;
  out.set(bytes);
  return bytes.length;
}

/** Bounded table of asynchronous fetches, driven only by the host between module steps. */
function createFetchTable(manifest, hooks) {
  const config = manifest.fetch;
  const entries = new Map();
  let next = 1;
  let started = 0;
  const open = () => [...entries.values()].filter(entry => entry.state === ASYNC_STATE.PENDING).length;
  return {
    start(text) {
      if (started >= config.max_requests || entries.size >= manifest.limits.max_pending * 4 || open() >= manifest.limits.max_pending) return ERR.LIMIT;
      let url;
      try { url = new URL(text, hooks.baseUrl); } catch { return ERR.DENIED; }
      // Exact-origin allowlist, http(s) only, no credentials: everything else is denied before any network access.
      if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password || !config.origins.includes(url.origin)) return ERR.DENIED;
      started++;
      const entry = {state: ASYNC_STATE.PENDING, bytes: undefined, error: ERR.NETWORK, controller: new AbortController()};
      const timer = setTimeout(() => { entry.error = ERR.TIMEOUT; entry.controller.abort(); }, config.timeout_ms);
      entry.promise = (async () => {
        try {
          const response = await hooks.fetch(url.href, {method: 'GET', credentials: 'omit', redirect: 'error', cache: 'no-store', referrerPolicy: 'no-referrer', mode: 'cors', signal: entry.controller.signal});
          if (!response.ok) { entry.error = ERR.HTTP; entry.state = ASYNC_STATE.FAILED; return; }
          const chunks = [];
          let total = 0;
          const reader = response.body.getReader();
          for (;;) {
            const {done, value} = await reader.read();
            if (done) break;
            total += value.length;
            if (total > config.max_bytes) { entry.controller.abort(); entry.error = ERR.TOO_LARGE; entry.state = ASYNC_STATE.FAILED; return; }
            chunks.push(value);
          }
          const bytes = new Uint8Array(total);
          let offset = 0;
          for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.length; }
          if (entry.state === ASYNC_STATE.PENDING) { entry.bytes = bytes; entry.state = ASYNC_STATE.READY; }
        } catch {
          if (entry.state === ASYNC_STATE.PENDING) entry.state = entry.cancelled ? ASYNC_STATE.CANCELLED : ASYNC_STATE.FAILED;
        } finally {
          clearTimeout(timer);
        }
      })();
      const handle = next++;
      entries.set(handle, entry);
      return handle;
    },
    status: handle => entries.get(handle)?.state ?? ERR.DENIED,
    result(handle, out) {
      const entry = entries.get(handle);
      if (!entry) return ERR.DENIED;
      if (entry.state === ASYNC_STATE.PENDING) return ERR.UNSUPPORTED;
      if (entry.state !== ASYNC_STATE.READY) return entry.state === ASYNC_STATE.FAILED ? entry.error : ERR.FAILED_STATE;
      if (entry.bytes.length > out.length) return ERR.LIMIT;
      out.set(entry.bytes);
      return entry.bytes.length;
    },
    cancel(handle) {
      const entry = entries.get(handle);
      if (!entry) return ERR.DENIED;
      if (entry.state === ASYNC_STATE.PENDING) { entry.cancelled = true; entry.state = ASYNC_STATE.CANCELLED; entry.controller.abort(); }
      return 0;
    },
    release(handle) { return entries.delete(handle) ? 0 : ERR.DENIED; },
    pending: () => [...entries.values()].filter(entry => entry.state === ASYNC_STATE.PENDING).map(entry => entry.promise),
    abortAll() { for (const entry of entries.values()) if (entry.state === ASYNC_STATE.PENDING) { entry.cancelled = true; entry.state = ASYNC_STATE.CANCELLED; entry.controller.abort(); } },
    counters: () => ({started, open: open()}),
  };
}

const REQUIRED_EXPORTS = ['memory', 'khan_input_ptr', 'khan_begin', 'khan_step'];

/**
 * Validate, instantiate and return a runner. `hooks` supplies host effects for the granted authorities only; a
 * missing hook for a granted authority is refused, and hooks for ungranted authorities are never reachable.
 */
export async function instantiateHostPackage(manifestInput, bytes, hooks = {}) {
  const owned = new Uint8Array(bytes);
  const manifest = validateHostPackage(manifestInput, owned);
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', owned));
  ensure(Array.from(digest, byte => byte.toString(16).padStart(2, '0')).join('') === manifest.module.sha256, 'H007', 'module digest mismatch');
  ensure(owned.length === manifest.web._modules.get('mvp').file.size, 'H007', 'module size differs from the manifest');
  verifyModule(manifest.web, manifest.web._modules.get('mvp').file, owned);
  const need = (authority, hook) => ensure(!manifest.granted.has(authority) || typeof hooks[hook] === 'function', 'H005', `authority ${authority} is granted but the host supplies no ${hook} hook`);
  need('console.write', 'console'); need('dom.text', 'dom'); need('fetch.get', 'fetch'); need('clock.coarse', 'now'); need('random.fill', 'random');
  if (manifest.granted.has('webgpu.adapter-kind') || manifest.granted.has('webgpu.coarse-adapter-info')) {
    const adapter = hooks.gpu?.adapter;
    ensure(adapter && Object.keys(adapter).sort().join() === 'architecture,kind,vendor' && ADAPTER_KINDS.includes(adapter.kind)
      && typeof adapter.vendor === 'string' && typeof adapter.architecture === 'string', 'H006', 'adapter data must be exactly {kind, vendor, architecture} from coarsenAdapterInfo');
  }
  const state = {memory: undefined, consoleBytes: 0, domWrites: 0, storage: new Map(), fetches: undefined};
  state.fetches = manifest.fetch ? createFetchTable(manifest, {fetch: hooks.fetch, baseUrl: hooks.baseUrl ?? 'http://invalid.invalid/'}) : undefined;
  const effective = {...hooks, gpu: {compute: manifest.granted.has('webgpu.compute') && hooks.gpu?.compute === true,
    adapter: hooks.gpu?.adapter}};
  const imports = buildImports(manifest, effective, state);
  const module = await WebAssembly.compile(owned);
  // The engine's own import list must equal the validated list: nothing is linked that validation did not see.
  const engineImports = WebAssembly.Module.imports(module);
  ensure(engineImports.every(item => item.module === HOST_MODULE && item.kind === 'function' && Object.hasOwn(imports, item.name)), 'H002', 'engine import list differs from the approved imports');
  const instance = await WebAssembly.instantiate(module, {[HOST_MODULE]: imports});
  for (const name of REQUIRED_EXPORTS) ensure(Object.hasOwn(instance.exports, name), 'H008', `module lacks required export ${name}`);
  ensure(instance.exports.memory instanceof WebAssembly.Memory && !(typeof SharedArrayBuffer === 'function' && instance.exports.memory.buffer instanceof SharedArrayBuffer), 'H008', 'module must export a private memory');
  state.memory = instance.exports.memory;
  let running = false;
  let disposed = false;
  return Object.freeze({
    manifest: Object.freeze({target: manifest.target, authorities: [...manifest.granted], imports: [...manifest.approved]}),
    imports: Object.freeze(Object.keys(imports)),
    /** Drive the state machine to completion. Pending requests are awaited only between steps. */
    async run(input = new Uint8Array(0), {signal} = {}) {
      ensure(!running && !disposed, 'H009', 'host instance is busy or disposed');
      running = true;
      const bytesIn = input instanceof Uint8Array ? input : textEncoder.encode(String(input));
      const started = Date.now();
      let steps = 0;
      let waits = 0;
      try {
        ensure(bytesIn.length <= 4096, 'H005', 'input exceeds 4096 bytes');
        const pointer = instance.exports.khan_input_ptr();
        ensure(Number.isInteger(pointer) && pointer >= 0 && pointer + bytesIn.length <= state.memory.buffer.byteLength, 'H008', 'module input buffer is out of bounds');
        new Uint8Array(state.memory.buffer, pointer, bytesIn.length).set(bytesIn);
        const begun = instance.exports.khan_begin(bytesIn.length);
        ensure(begun === 0, 'H010', `khan_begin refused the input (${begun})`);
        for (;;) {
          ensure(!signal?.aborted, 'H011', 'run aborted');
          ensure(++steps <= manifest.limits.max_steps, 'H011', `step budget ${manifest.limits.max_steps} exhausted`);
          ensure(Date.now() - started <= manifest.limits.timeout_ms, 'H011', `deadline ${manifest.limits.timeout_ms} ms exhausted`);
          const result = instance.exports.khan_step();
          if (result === STEP.DONE) break;
          ensure(result === STEP.WAITING || result === STEP.MORE, 'H010', `module step failed (${result})`);
          if (result === STEP.WAITING) {
            const pending = state.fetches?.pending() ?? [];
            ensure(pending.length > 0, 'H012', 'module waits with no pending host request (deadlock)');
            waits++;
            let timer;
            const deadline = new Promise((_, reject) => {
              timer = setTimeout(() => reject(new HostAuthorityError('H011', `deadline ${manifest.limits.timeout_ms} ms exhausted while waiting`)), Math.max(1, manifest.limits.timeout_ms - (Date.now() - started)));
            });
            try { await Promise.race([...pending, deadline]); } finally { clearTimeout(timer); }
          } else {
            // Yield to the event loop so a long MORE chain cannot starve the realm.
            await new Promise(resolve => setTimeout(resolve, 0));
          }
        }
        return Object.freeze({steps, waits, fetch: state.fetches?.counters(), storage_keys: state.storage.size});
      } finally {
        running = false;
        state.fetches?.abortAll();
      }
    },
    dispose() { disposed = true; state.fetches?.abortAll(); },
  });
}
