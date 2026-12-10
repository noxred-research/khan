// Scenarios for the generated scalar JS/TS binding (P009-T03) and the release-artifact scan (P009-T02). The same function runs
// inside a real browser page (bindings-page.mjs) and under Node (the control in test/bindings-browser.test.mjs), so a browser
// row can only differ from the Node control by an engine behavior, never by different scenario code.

async function row(rows, id, body) {
  try {
    const detail = await body();
    rows.push({id, status: 'passed', ...(detail === undefined ? {} : {detail})});
  } catch (error) {
    rows.push({id, status: 'failed', detail: String(error?.stack ?? error).slice(0, 600)});
  }
}
function check(condition, message) { if (!condition) throw new Error(message); }
function same(actual, expected, what) { check(JSON.stringify(actual) === JSON.stringify(expected), `${what}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`); }
async function codeOf(thunk) { try { await thunk(); return 'no error'; } catch (error) { return error?.code; } }

/**
 * `scalar`/`unsafe` are the generated module namespaces, `bytes` the module bytes. `scan` is {scanReleaseArtifact}; `corpus` is
 * {cases, bytes(file), manifest(file)} for the injected-defect corpus (release-mutants.mjs); both may be omitted.
 */
export async function runBindingScenarios({scalar, unsafe, bytes, scan, corpus}) {
  const rows = [];
  const {init, liveHandleCount, KhanError, ERROR_TABLE} = scalar;
  const opened = [];
  const open = async config => { const module = await init(config); opened.push(module); return module; };
  const cleanup = () => { for (const module of opened.splice(0)) { try { module.dispose(); } catch { /* reported by its row */ } } };
  const khan = async (thunk, code) => {
    let failure;
    try { await thunk(); } catch (error) { failure = error; }
    check(failure instanceof KhanError, `expected KhanError ${code}, got ${failure}`);
    check(failure.code === code, `expected code ${code}, got ${failure.code}`);
    const entry = ERROR_TABLE.find(item => item.code === code);
    check(failure.kind === entry.kind && failure.message === entry.message && failure.recoverable === entry.recoverable && failure.partial_effects === entry.partial_effects, `error ${code} differs from its table row`);
    return failure;
  };

  await row(rows, 'public-surface-exact', async () => {
    same(Object.keys(scalar).sort(), ['BINDING_INFO', 'ERROR_TABLE', 'KhanError', 'init', 'liveHandleCount'], 'public namespace');
    const module = await open({bytes, output() {}});
    same(Object.keys(module).sort(), ['both', 'disposed', 'dispose', 'either', 'fail', 'main', 'square', 'state'].sort(), 'module members');
    for (const name of ['memory', 'exports', 'instance', 'raw', 'alloc', 'malloc', 'khan_737175617265']) check(!(name in module), `${name} is reachable on the public module`);
    check(Object.isFrozen(module) && Object.getPrototypeOf(module) === null, 'module is not frozen and prototype-free');
    module.dispose();
  });
  cleanup();

  await row(rows, 'single-flight-init-one-instance', async () => {
    const original = WebAssembly.instantiate;
    let instantiations = 0;
    WebAssembly.instantiate = function (...args) { instantiations += 1; return original.apply(this, args); };
    try {
      const config = {bytes, output() {}};
      const pending = Array.from({length: 16}, () => init(config));
      check(pending.every(promise => promise === pending[0]), 'pending calls did not share one promise');
      const modules = await Promise.all(pending);
      opened.push(modules[0]);
      check(modules.every(module => module === modules[0]), 'calls resolved to different modules');
      check(instantiations === 1, `${instantiations} WebAssembly.instantiate calls`);
      check(liveHandleCount() === 1, `live handles ${liveHandleCount()}`);
      modules[0].dispose();
      return {instantiations, liveAfterDispose: liveHandleCount()};
    } finally { WebAssembly.instantiate = original; }
  });
  cleanup();

  await row(rows, 'configuration-mismatch-rejects', async () => {
    const output = () => {};
    const first = init({bytes, output});
    await khan(() => init({bytes, output: () => {}}), 4100);
    await khan(() => init({bytes, output, maxOutputBytes: 7}), 4100);
    opened.push(await first);
    await khan(() => init({bytes}), 4100);
    check(liveHandleCount() === 1, 'a rejected configuration created an instance');
  });
  cleanup();

  await row(rows, 'bigint-and-codec-checks', async () => {
    const module = await open({bytes, output() {}});
    check(module.square(7n) === 49n && module.square(-(1n << 63n)) === 0n && module.square((1n << 63n) - 1n) === 1n, 'square arithmetic');
    for (const bad of [7, 7.5, '7', null, undefined, true, 1n << 63n, -(1n << 63n) - 1n]) await khan(() => module.square(bad), 4096);
    for (const bad of [1, 0, 'true', null]) await khan(() => module.both(bad, true), 4096);
    await khan(() => module.square(), 4096);
    await khan(() => module.square(1n, 2n), 4096);
    check(module.both(true, false) === false && module.either(true, false) === true, 'boolean logic');
    module.dispose();
  });
  cleanup();

  await row(rows, 'output-authority-and-main', async () => {
    let output = '';
    const module = await open({bytes, output: text => { output += text; }});
    module.main();
    check(output === '144\n', `output ${JSON.stringify(output)}`);
    await khan(() => init({bytes}), 4100);
    module.dispose();
    await khan(() => init({bytes}), 4101);
    check(liveHandleCount() === 0, 'a rejected load left a live handle');
  });
  cleanup();

  await row(rows, 'trap-translated-and-poisons', async () => {
    let output = '';
    const module = await open({bytes, output: text => { output += text; }});
    const failure = await khan(() => module.fail(), 1);
    check(failure.kind === 'arithmetic-trap' && failure.diagnostic === 'R001' && failure.partial_effects === true, 'trap row');
    check(output === '7\n' && module.state === 'poisoned', `output ${JSON.stringify(output)} state ${module.state}`);
    await khan(() => module.square(2n), 4098);
    module.dispose();
    check(liveHandleCount() === 0, 'poisoned module did not dispose');
  });
  cleanup();

  await row(rows, 'reentrancy-rejected', async () => {
    const seen = [];
    let module;
    module = await open({bytes, output() {
      for (const attempt of [() => module.square(2n), () => module.main(), () => module.dispose(), () => unsafe.unsafeAccess(module)]) {
        try { attempt(); seen.push('no error'); } catch (error) { seen.push(error?.code); }
      }
    }});
    module.main();
    same(seen, [4099, 4099, 4099, 4099], 'reentrant attempts');
    check(module.state === 'ready' && module.square(3n) === 9n, 'module unusable after reentrancy rejection');
    module.dispose();
  });
  cleanup();

  await row(rows, 'disposal-idempotent-and-symbol-dispose', async () => {
    const module = await open({bytes, output() {}});
    module.dispose(); module.dispose();
    // An engine without Symbol.dispose cannot carry the symbol key; the binding then offers dispose() only and the row records that.
    const symbolSupported = typeof Symbol.dispose === 'symbol';
    if (symbolSupported) { check(typeof module[Symbol.dispose] === 'function', 'Symbol.dispose method missing'); module[Symbol.dispose](); }
    else check(Object.getOwnPropertySymbols(module).length === 0, 'a symbol key exists although the engine has no Symbol.dispose');
    check(liveHandleCount() === 0 && module.disposed === true, 'live count or disposed flag');
    await khan(() => module.square(1n), 4097);
    const leaked = await init({bytes, output() {}});
    check(liveHandleCount() === 1, 'undisposed module not reported live');
    await new Promise(resolve => setTimeout(resolve, 0));
    check(liveHandleCount() === 1, 'a finalizer released an undisposed module');
    leaked.dispose();
    check(liveHandleCount() === 0, 'dispose did not reach zero');
    return {symbolDispose: symbolSupported ? 'supported' : 'engine lacks Symbol.dispose; dispose() only'};
  });
  cleanup();

  await row(rows, 'unsafe-subpath-raw-access', async () => {
    const module = await open({bytes, output() {}});
    const raw = unsafe.unsafeAccess(module);
    check(raw.memory instanceof WebAssembly.Memory && raw.memory.buffer.byteLength >= 65536, 'raw memory');
    check(typeof raw.exports.khan_737175617265 === 'function' && raw.exports.khan_737175617265(6n) === 36n, 'raw export');
    module.dispose();
    await khan(() => unsafe.unsafeAccess(module), 4097);
  });
  cleanup();

  if (scan && corpus) {
    await row(rows, 'release-scan-injected-defect-corpus', async () => {
      const manifests = new Map();
      const mismatches = [];
      const classes = new Set();
      let accepted = 0, rejected = 0;
      for (const item of corpus.cases) {
        if (!item.engines.includes('js')) continue;
        if (!manifests.has(item.manifest)) manifests.set(item.manifest, await corpus.manifest(item.manifest));
        const result = await (async () => { try { scan.scanReleaseArtifact(await corpus.bytes(item.wasm), manifests.get(item.manifest), {release: item.release, hostPaths: item.host_paths}); return null; } catch (error) { return error?.code ?? `non-scan error: ${error?.message}`; } })();
        if (result === item.expect) { if (item.expect === null) accepted += 1; else { rejected += 1; classes.add(item.defect); } } else mismatches.push(`${item.id}: expected ${item.expect}, got ${result}`);
      }
      check(mismatches.length === 0, `${mismatches.length} mismatches: ${mismatches.slice(0, 5).join('; ')}`);
      return {accepted, rejected, defect_classes: classes.size};
    });
  }
  cleanup();
  const counts = {passed: rows.filter(r => r.status === 'passed').length, failed: rows.filter(r => r.status === 'failed').length};
  return {rows, counts};
}
