/**
 * Separate, version-pinned WASI/component adapter experiment (ADR-K021, K021-AC02, P009-T05).
 *
 * This is NOT the `khan-web-host-v1` core-module loader (host-authorities.mjs), which still refuses every component
 * binary (C001). A Khan scalar artifact wrapped as a component is described by a `khan.component.json` descriptor
 * (kind `khan-component-package`) whose world must be one of the worlds pinned in `component/pins.json`:
 *
 *   - the declared world fixes the exact set of imports (host interfaces) and exports (interfaces) the component may
 *     carry; an import outside it is refused whatever its name (C002; a WASI interface is named as such), and an
 *     export set that differs, or a world that is not pinned, or an adapter route/version that is not the pinned one,
 *     is refused (C003) — a declared world, adapter name or version is not trusted without the pin;
 *   - the component digest, the digest of every embedded Khan artifact and of every adapter output file must equal the
 *     descriptor (H007) before any generated glue runs;
 *   - the browser/Node route is the pre-transpiled jco output (`--instantiation async --no-wasi-shim`): the host
 *     passes only the functions of the declared imports, never a WASI shim, `fetch` or any other ambient object, and
 *     the core Wasm is compiled from the bytes that were just verified.
 *
 * Limits, stated rather than hidden: the glue JavaScript is imported by URL after its bytes were verified (the
 * release package digest, CSP `script-src 'self'` and `Content-Security-Policy` are what bind that import to the
 * verified file); a component interface is checked by names, digests and the engine's own type checks, not by a
 * pure-JS re-implementation of component type validation; the glue contains dormant fetch/Node helpers that the
 * `instantiate` entry never reaches.
 */

import {HostAuthorityError} from './host-authorities.mjs';

const refuse = (code, message) => { throw new HostAuthorityError(code, message); };
const ensure = (condition, code, message) => { if (!condition) refuse(code, message); };

export const COMPONENT_KIND = 'khan-component-package';
const HEADER = [0x00, 0x61, 0x73, 0x6d, 0x0d, 0x00, 0x01, 0x00];

export const isComponentBinary = bytes => bytes instanceof Uint8Array && bytes.length >= 8 && HEADER.every((byte, i) => bytes[i] === byte);

export async function sha256Hex(bytes) {
  return Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)), byte => byte.toString(16).padStart(2, '0')).join('');
}

const textDecoder = new TextDecoder('utf-8', {fatal: true});

/**
 * Names of the top-level imports and exports of a component binary, and the byte range of each embedded core module.
 * Only the import, export and core-module sections are read; every other section is skipped by its size.
 */
export function readComponentInterface(bytes) {
  ensure(isComponentBinary(bytes), 'H005', 'not a component-model binary');
  let at = 8;
  const u32 = () => {
    let value = 0;
    for (let i = 0; i < 5; i++) {
      ensure(at < bytes.length, 'H005', 'truncated component');
      const byte = bytes[at++];
      value += (byte & 0x7f) * 2 ** (7 * i);
      if (!(byte & 0x80)) return value;
    }
    return refuse('H005', 'oversized integer');
  };
  const byte = () => { ensure(at < bytes.length, 'H005', 'truncated component'); return bytes[at++]; };
  const name = () => {
    ensure(byte() === 0x00, 'H005', 'unsupported (versioned or malformed) interface name encoding');
    const length = u32();
    ensure(length <= 4096 && at + length <= bytes.length, 'H005', 'interface name budget');
    let text;
    try { text = textDecoder.decode(bytes.subarray(at, at + length)); } catch { return refuse('H005', 'invalid UTF-8 interface name'); }
    at += length;
    return text;
  };
  const SORTS = ['', 'func', 'value', 'type', 'component', 'instance'];
  const externdesc = () => {
    const kind = byte();
    if (kind === 0x00) { ensure(byte() === 0x11, 'H005', 'unknown core extern descriptor'); u32(); return 'core-module'; }
    if (kind === 0x01 || kind === 0x04 || kind === 0x05) { u32(); return SORTS[kind]; }
    if (kind === 0x02) { ensure(byte() === 0x00, 'H005', 'value-typed extern descriptors are unsupported'); u32(); return 'value'; }
    if (kind === 0x03) { if (byte() === 0x00) u32(); return 'type'; }
    return refuse('H005', `unknown extern descriptor ${kind}`);
  };
  const imports = [];
  const exports = [];
  const coreModules = [];
  while (at < bytes.length) {
    const id = byte();
    const size = u32();
    const start = at;
    const end = start + size;
    ensure(end <= bytes.length, 'H005', 'truncated component section');
    if (id === 1) coreModules.push({offset: start, size});
    else if (id === 10) {
      for (let count = u32(), i = 0; i < count; i++) { const importName = name(); imports.push({name: importName, kind: externdesc()}); }
      ensure(at === end, 'H005', 'import section length mismatch');
    } else if (id === 11) {
      for (let count = u32(), i = 0; i < count; i++) {
        const exportName = name();
        let sort = byte();
        if (sort === 0x00) { byte(); sort = 0; }
        ensure(sort < SORTS.length, 'H005', 'unknown export sort');
        u32();
        const kind = sort === 0 ? 'core' : SORTS[sort];
        if (byte() === 0x01) externdesc();
        exports.push({name: exportName, kind});
      }
      ensure(at === end, 'H005', 'export section length mismatch');
    }
    at = end;
  }
  return {imports, exports, coreModules: coreModules.map(({offset, size}) => bytes.subarray(offset, offset + size))};
}

const sameSet = (a, b) => a.length === b.length && [...a].sort().every((value, i) => value === [...b].sort()[i]);
const pinnedWorld = (pins, id) => (typeof id === 'string' && Object.hasOwn(pins.worlds, id) ? pins.worlds[id] : undefined);

/**
 * Validate a component package against the pinned adapter route. Returns the world, the declared import and export
 * names and the verified digests. Throws HostAuthorityError with C002/C003/H005/H007.
 */
export async function validateComponentPackage(descriptor, componentBytes, pins) {
  ensure(descriptor !== null && typeof descriptor === 'object' && descriptor.schema_version === 1 && descriptor.kind === COMPONENT_KIND, 'H005', `a ${COMPONENT_KIND} descriptor (schema_version 1) is required`);
  const worldId = descriptor.world?.id;
  const world = pinnedWorld(pins, worldId);
  if (!world) {
    refuse('C003', `component world ${JSON.stringify(worldId)} is not pinned: this adapter implements only ${Object.keys(pins.worlds).join(', ')}; a declared WASI/component world, adapter name or version is not trusted without a pinned adapter`);
  }
  ensure(descriptor.world.wit_sha256 === pins.wit.sha256, 'C003', `world ${worldId} declares a WIT package digest that is not the pinned ${pins.wit.package} digest`);
  const adapter = descriptor.adapter;
  ensure(adapter?.route === 'jco-transpile' && adapter.jco === pins.tools.jco.version && adapter.jco_transpile === pins.tools.jco.transpile_engine.version
    && JSON.stringify(adapter.options) === JSON.stringify(pins.transpile_options), 'C003',
  `adapter route ${JSON.stringify(adapter?.route)} jco ${JSON.stringify(adapter?.jco)} is not the pinned jco-transpile route (jco ${pins.tools.jco.version}, jco-transpile ${pins.tools.jco.transpile_engine.version}, options ${pins.transpile_options.join(' ')})`);
  ensure(componentBytes instanceof Uint8Array, 'H005', 'component bytes required');
  if (!isComponentBinary(componentBytes)) {
    refuse('H005', componentBytes.length >= 8 && componentBytes[4] === 1 ? 'the descriptor names a core module, not a component: core modules load only through the khan-web-host-v1 loader' : 'not a component-model binary');
  }
  ensure(componentBytes.length === descriptor.component?.size && await sha256Hex(componentBytes) === descriptor.component.sha256, 'H007', 'component digest or size differs from the descriptor');
  const found = readComponentInterface(componentBytes);
  for (const item of found.imports) {
    const declared = world.imports.includes(item.name);
    if (!declared) {
      const wasi = item.name.startsWith('wasi:');
      refuse('C002', `component import ${item.name} is outside the declared world ${worldId}${wasi ? ': it needs a WASI interface, and this adapter links no WASI shim' : ''}; only ${world.imports.length ? world.imports.join(', ') : 'no imports'} may be imported, so the component is refused instead of being linked against a shim`);
    }
    ensure(item.kind === 'instance', 'C002', `component import ${item.name} is a ${item.kind}; only interface (instance) imports are declared`);
  }
  const exportNames = found.exports.map(item => item.name);
  ensure(sameSet(exportNames, world.exports) && found.exports.every(item => item.kind === 'instance'), 'C003',
    `component exports [${exportNames.join(', ')}] differ from the declared world ${worldId} exports [${world.exports.join(', ')}]`);
  const artifacts = Array.isArray(descriptor.embedded_khan_artifacts) ? descriptor.embedded_khan_artifacts : [];
  ensure(artifacts.length >= 1, 'H005', 'the descriptor lists no embedded Khan artifact');
  for (const artifact of artifacts) {
    const module = found.coreModules[artifact.module_index];
    ensure(module !== undefined && await sha256Hex(module) === artifact.sha256, 'H007', `embedded core module ${artifact.module_index} differs from the descriptor's Khan artifact digest`);
  }
  return Object.freeze({world: worldId, imports: Object.freeze([...world.imports]), exports: Object.freeze([...world.exports]), component_sha256: descriptor.component.sha256});
}

const basename = path => path.slice(path.lastIndexOf('/') + 1);

/**
 * Run a validated component package through its pre-transpiled jco output.
 * `files` maps every descriptor adapter path to its bytes; `importModule(path)` imports the verified glue module (a
 * dynamic `import()` of the same file in the page or Node). `hostImports` maps a declared import interface name to an
 * object holding exactly its declared functions; nothing else is passed through.
 */
export async function instantiateComponentPackage({descriptor, componentBytes, files, importModule, hostImports = {}}, pins) {
  const validated = await validateComponentPackage(descriptor, componentBytes, pins);
  const world = pins.worlds[validated.world];
  for (const key of Object.keys(hostImports)) ensure(world.imports.includes(key), 'C002', `host import ${key} is outside the declared world ${validated.world}`);
  const imports = {};
  for (const iface of world.imports) {
    const provided = hostImports[iface];
    const names = world.host_functions[iface];
    ensure(provided && names.every(fn => typeof provided[fn] === 'function') && Object.keys(provided).length === names.length, 'H005', `declared import ${iface} needs exactly the functions ${names.join(', ')}`);
    // jco keys an imported interface by its unversioned name; the version is pinned by the world and the descriptor.
    imports[iface.replace(/@[^@/]*$/, '')] = Object.freeze(Object.fromEntries(names.map(fn => [fn, (...args) => provided[fn](...args)])));
  }
  const entries = descriptor.adapter.files;
  ensure(Array.isArray(entries) && entries.some(file => file.role === 'glue'), 'H005', 'the descriptor lists no adapter glue file');
  const cores = new Map();
  let glue;
  for (const file of entries) {
    const bytes = files.get(file.path);
    ensure(bytes instanceof Uint8Array && bytes.length === file.size && await sha256Hex(bytes) === file.sha256, 'H007', `adapter file ${file.path} differs from the descriptor`);
    if (file.role === 'core') cores.set(basename(file.path), bytes); else if (file.role === 'glue') glue = file;
    else refuse('H005', `unknown adapter file role ${file.role}`);
  }
  const module = await importModule(glue.path);
  ensure(typeof module?.instantiate === 'function', 'H005', 'adapter glue lacks instantiate()');
  const instance = await module.instantiate(async name => {
    const bytes = cores.get(name);
    if (!bytes) throw new HostAuthorityError('H007', `glue asked for unlisted core module ${name}`);
    return WebAssembly.compile(bytes);
  }, imports);
  const exported = {};
  for (const iface of world.exports) {
    const source = instance[iface];
    ensure(source && typeof source === 'object', 'C003', `instantiated component lacks export ${iface}`);
    exported[iface] = Object.freeze(Object.fromEntries(world.exported_functions[iface].map(fn => {
      ensure(typeof source[fn] === 'function', 'C003', `export ${iface}#${fn} is not a function`);
      return [fn, (...args) => source[fn](...args)];
    })));
  }
  return Object.freeze({world: validated.world, imports: validated.imports, exports: Object.freeze(exported)});
}
