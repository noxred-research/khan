import {test} from 'node:test';
import assert from 'node:assert/strict';
import {cpSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
import {buildOne, describeOutput, walk} from '../qualification/bundlers/build-bundles.mjs';
import {UNMEASURED_GATES, passCounts, receiptProblems, receiptStatus} from '../qualification/bundlers/receipts.mjs';
import {
  BUNDLERS, EXTRA_FILE, MUTATIONS, RELOCATED_PATH, REQUIRED_SCENARIO_IDS, VARIANT_SCENARIOS, checkObservation, mutatedPath, parseBundlerPath, refusalOf, relocatedRelative,
} from '../qualification/bundlers/scenario-catalog.mjs';
import {mutateFile, mutatedListing} from '../qualification/bundlers/server-mutations.mjs';
import {checkToolchain} from '../qualification/bundlers/toolchain.mjs';
import {qualificationDists} from './support.mjs';

// Fast, browser-free checks for K028-AC01's bundler clause: the pin file against the installed toolchain, the pure scenario
// and mutation logic (each adversarial case beside a control that proves the check can fail), and the retained receipts.
const qualification = new URL('../qualification/', import.meta.url);
const pins = JSON.parse(readFileSync(new URL('bundler-pins.json', qualification), 'utf8'));
const evidence = new URL('../../evidence/web/bundlers/', import.meta.url);

// ---------- pins and toolchain ----------
test('the pin file records every tool with version, source, tarball digest and lock integrity', () => {
  assert.equal(pins.kind, 'khan-web-bundler-pins');
  assert.equal(pins.source_url, 'https://registry.npmjs.org/');
  assert.match(pins.package_lock_sha256, /^[0-9a-f]{64}$/);
  for (const name of ['vite', 'webpack', 'webpack-cli', 'esbuild', '@esbuild/linux-x64']) {
    const tool = pins.tools[name];
    assert.match(tool.version, /^\d+\.\d+\.\d+$/, name);
    assert.match(tool.tarball_sha256, /^[0-9a-f]{64}$/, name);
    assert.match(tool.integrity, /^sha512-/, name);
  }
  assert.deepEqual(BUNDLERS, ['esbuild', 'webpack', 'vite']);
  assert.equal(pins.tools.vite.bundler_core.package, 'rolldown');
});

test('the installed toolchain matches the pin file (skipped when the out-of-repo install root is absent)', {skip: !existsSync(pins.install_root) && `install root ${pins.install_root} is absent on this host`}, () => {
  const {problems, installed} = checkToolchain(pins);
  assert.deepEqual(problems, []);
  assert.equal(installed.vite, pins.tools.vite.version);
});

test('a pin that disagrees with the installed toolchain is reported (mutants beside the control)', {skip: !existsSync(pins.install_root) && 'install root absent'}, () => {
  const mutate = edit => { const copy = structuredClone(pins); edit(copy); return checkToolchain(copy).problems; };
  assert.deepEqual(mutate(() => {}), [], 'control: the unmodified pins agree');
  assert.match(mutate(copy => { copy.tools.vite.version = '8.4.3'; }).join('\n'), /vite installed version 8\.4\.2 differs from the pinned 8\.4\.3/);
  assert.match(mutate(copy => { copy.package_lock_sha256 = '0'.repeat(64); }).join('\n'), /package-lock\.json sha256/);
  assert.match(mutate(copy => { copy.tools.webpack.tarball_sha256 = '1'.repeat(64); }).join('\n'), /webpack tarball .* sha256 differs/);
  assert.match(mutate(copy => { copy.tools.esbuild.integrity = 'sha512-wrong'; }).join('\n'), /esbuild lock entry/);
  assert.match(mutate(copy => { copy.tools.vite.bundler_core.version = '1.0.0'; }).join('\n'), /rolldown installed version/);
  assert.match(mutate(copy => { copy.node = 'v1.0.0'; }).join('\n'), /node is/);
  assert.match(checkToolchain(pins, {root: join(tmpdir(), 'khan-no-such-root')}).join('\n'), /does not exist/);
});

// ---------- pure scenario logic ----------
test('request paths split into mutation, bundler and relocated-dist path; anything else is refused', () => {
  assert.deepEqual(parseBundlerPath('/b/vite/index.html'), {mutation: 'none', bundler: 'vite', rest: 'index.html'});
  assert.deepEqual(parseBundlerPath(`/m/extra-file/b/webpack/${RELOCATED_PATH}/khan.web.json`), {mutation: 'extra-file', bundler: 'webpack', rest: `${RELOCATED_PATH}/khan.web.json`});
  assert.equal(parseBundlerPath('/m/not-a-mutation/b/vite/x'), undefined);
  assert.equal(parseBundlerPath('/dist/khan.web.json'), undefined);
  assert.equal(relocatedRelative(`${RELOCATED_PATH}/wasm/a.wasm`), 'wasm/a.wasm');
  assert.equal(relocatedRelative('assets/app.js'), undefined, 'the bundle is outside the relocated dist');
  assert.equal(mutatedPath('none', '/b/x/'), '/b/x/');
  assert.equal(mutatedPath('mime', '/b/x/'), '/m/mime/b/x/');
  assert.equal(refusalOf({code: 'V004'}), 'V004');
  assert.match(refusalOf(new TypeError('boom')), /^TypeError: boom$/);
  assert.equal(new Set(REQUIRED_SCENARIO_IDS).size, REQUIRED_SCENARIO_IDS.length);
  assert.equal(REQUIRED_SCENARIO_IDS.length, 2 * VARIANT_SCENARIOS.length + 2);
  for (const scenario of VARIANT_SCENARIOS.filter(item => item.mutation)) assert.ok(MUTATIONS.includes(scenario.mutation), scenario.id);
});

const sha = seed => seed.repeat(64).slice(0, 64);
const synthetic = () => ({
  profile: 'release', files: [
    {path: 'js/loader.aaaaaaaaaaaa.mjs', role: 'loader', sha256: sha('a'), size: 3, media_type: 'text/javascript'},
    {path: 'js/web-manifest.bbbbbbbbbbbb.mjs', role: 'module', sha256: sha('b'), size: 3, media_type: 'text/javascript'},
    {path: 'wasm/add.mvp.cccccccccccc.wasm', role: 'wasm', sha256: sha('c'), size: 3, media_type: 'application/wasm'},
    {path: 'workers/scalar-worker.dddddddddddd.mjs', role: 'worker', sha256: sha('d'), size: 3, media_type: 'text/javascript'},
  ],
  package: {loader: 'js/loader.aaaaaaaaaaaa.mjs', modules: [{feature_set: 'mvp', file: 'wasm/add.mvp.cccccccccccc.wasm', abi: {module: {sha256: sha('c'), path: 'add.mvp.cccccccccccc.wasm'}}}]},
});
const bytes = Buffer.from([1, 2, 3]);

test('server mutations change exactly the intended thing and leave the input untouched (control: none)', () => {
  const manifest = synthetic();
  const frozen = JSON.stringify(manifest);
  const wasm = 'wasm/add.mvp.cccccccccccc.wasm';
  const worker = 'workers/scalar-worker.dddddddddddd.mjs';
  const view = (mutation, path, content = bytes) => mutateFile(mutation, path, content, manifest);
  assert.deepEqual(view('none', wasm).body, bytes, 'control: an unmutated view serves the bytes as they are');
  assert.notDeepEqual(view('tampered-wasm', wasm).body, bytes);
  assert.deepEqual(view('tampered-wasm', worker).body, bytes, 'tampered-wasm leaves other roles alone');
  assert.equal(view('tampered-wasm', wasm).body.length, bytes.length, 'a flipped byte keeps the size');
  assert.notDeepEqual(view('tampered-js', worker).body, bytes);
  assert.equal(view('missing-file', worker).status, 404);
  assert.equal(view('missing-wasm', wasm).status, 404);
  assert.equal(view('mime', wasm).type, 'application/octet-stream');
  assert.equal(view('none', wasm).type, undefined);
  assert.equal(view('extra-file', EXTRA_FILE, undefined).status, 200);
  assert.equal(view('none', EXTRA_FILE, undefined).status, 404, 'the extra file exists only in the extra-file view');
  const hashed = JSON.parse(view('manifest-hash', 'khan.web.json', Buffer.from(frozen)).body);
  const entry = hashed.files.find(file => file.role === 'wasm');
  assert.equal(entry.sha256.slice(0, -1), sha('c').slice(0, -1), 'only the last digit moves');
  assert.notEqual(entry.sha256, sha('c'));
  assert.equal(hashed.package.modules[0].abi.module.sha256, entry.sha256, 'the ABI record moves with the listing');
  assert.equal(hashed.files.find(file => file.role === 'worker').sha256, sha('d'));
  assert.deepEqual(JSON.parse(view('abi', 'khan.web.json', Buffer.from(frozen)).body).files[0].abi_versions, ['scalar-wasm-99']);
  assert.equal(JSON.parse(view('debug', 'khan.web.json', Buffer.from(frozen)).body).profile, 'debug');
  assert.equal(JSON.stringify(manifest), frozen, 'the parsed manifest is never edited in place');
  const onDisk = ['khan.web.json', worker, wasm, 'js/loader.aaaaaaaaaaaa.mjs'];
  assert.deepEqual(mutatedListing('none', onDisk, manifest), [...onDisk].sort());
  assert.ok(mutatedListing('extra-file', onDisk, manifest).includes(EXTRA_FILE));
  assert.ok(!mutatedListing('missing-file', onDisk, manifest).includes(worker));
  assert.ok(!mutatedListing('missing-wasm', onDisk, manifest).includes(wasm));
});

const facts = {
  listed: new Set(['js/loader.aaaaaaaaaaaa.mjs', 'js/x.mjs', 'wasm/add.simd.mjs', 'wasm/add.mvp.mjs', 'workers/w.mjs']),
  loader: 'js/loader.aaaaaaaaaaaa.mjs', worker: 'workers/w.mjs', selected: 'wasm/add.simd.mjs', baseline: 'wasm/add.mvp.mjs', modules: ['wasm/add.simd.mjs', 'wasm/add.mvp.mjs'],
};
const judge = (variant, id, observed) => checkObservation({variant, id, observed, facts});

test('server-side request judgement accepts the right traffic and rejects each deviation', () => {
  assert.equal(judge('bundled', 'load-from-relocated-base', ['khan.web.json', 'khan.web.json', facts.selected]).pass, true, 'control: bundled load');
  assert.equal(judge('external', 'load-from-relocated-base', ['khan.web.json', facts.loader, 'js/x.mjs', 'khan.web.json', facts.selected]).pass, true, 'control: external load');
  assert.equal(judge('bundled', 'forced-scalar-fetches-only-the-baseline', ['khan.web.json', 'khan.web.json', facts.baseline]).pass, true, 'control: forced scalar');
  assert.equal(judge('bundled', 'worker-run-from-relocated-dir', ['khan.web.json', facts.selected, facts.worker, 'js/x.mjs']).pass, true, 'control: worker run');
  assert.match(judge('bundled', 'load-from-relocated-base', ['khan.web.json', facts.selected, facts.baseline]).problems.join(), /wasm requests/);
  assert.match(judge('bundled', 'load-from-relocated-base', ['khan.web.json', facts.loader, facts.selected]).problems.join(), /loader from the relocated dir/);
  assert.match(judge('bundled', 'load-from-relocated-base', ['khan.web.json', 'js/x.mjs', facts.selected]).problems.join(), /requested js\/x\.mjs/);
  assert.match(judge('external', 'load-from-relocated-base', ['khan.web.json', facts.selected]).problems.join(), /loader 0 times/);
  assert.match(judge('bundled', 'forced-scalar-fetches-only-the-baseline', ['khan.web.json', facts.selected]).problems.join(), /expected only wasm\/add\.mvp/);
  assert.match(judge('bundled', 'load-from-relocated-base', ['khan.web.json', 'notes.txt', facts.selected]).problems.join(), /does not list/);
  assert.match(judge('bundled', 'extra-unlisted-file-refused', ['khan.web.json', EXTRA_FILE]).problems.join(), /unlisted file/);
  assert.match(judge('bundled', 'worker-run-from-relocated-dir', ['khan.web.json', facts.selected]).problems.join(), /requested 0 times/);
  assert.match(judge('bundled', 'every-listed-asset-is-served-and-verifies', ['khan.web.json', facts.loader]).problems.join(), /never fetched/);
  assert.match(judge('bundled', 'tampered-module-refused', ['khan.web.json']).problems.join(), /never requested/);
});

// ---------- receipts ----------
const receiptFiles = () => readdirSync(evidence).filter(name => name.endsWith('.json') && name !== 'index.json').sort();
const loadReceipt = file => JSON.parse(readFileSync(new URL(file, evidence), 'utf8'));
const index = JSON.parse(readFileSync(new URL('index.json', evidence), 'utf8'));

test('retained bundler receipts are consistent and claim nothing', () => {
  assert.equal(index.kind, 'khan-browser-web-bundler-index');
  assert.equal(index.qualification, 'not-qualified');
  assert.equal(index.publication_authorized, false);
  assert.deepEqual(index.receipts.map(entry => entry.file), receiptFiles());
  assert.equal(index.package_lock_sha256, pins.package_lock_sha256);
  for (const name of BUNDLERS) assert.equal(index.bundlers[name], pins.tools[name].version);
  let measured = 0;
  const unmeasuredIds = new Set(index.unmeasured_gates.filter(gate => gate.kind === 'installed-but-not-runnable').map(gate => gate.id));
  for (const entry of index.receipts) {
    const receipt = loadReceipt(entry.file);
    assert.deepEqual(receiptProblems(receipt, entry), [], entry.file);
    assert.equal(receipt.toolchain.package_lock_sha256, pins.package_lock_sha256);
    assert.equal(receipt.inputs.compiler_sha256, index.compiler_sha256);
    for (const name of BUNDLERS) {
      assert.equal(receipt.bundlers[name].version, pins.tools[name].version);
      assert.equal(receipt.bundlers[name].tarball_sha256, pins.tools[name].tarball_sha256);
      assert.equal(receipt.bundlers[name].build.relocated_dist.identical_to_original, true);
      assert.ok(receipt.bundlers[name].build.output_files.every(file => /^[0-9a-f]{64}$/.test(file.sha256) && file.size > 0));
      assert.ok(receipt.bundlers[name].build.entry_contains_loader_code, `${name}: the bundle holds the dist loader`);
    }
    if (receipt.status === 'unmeasured') { assert.ok(unmeasuredIds.has(receipt.profile_id), `${receipt.profile_id} is not listed as an unmeasured gate`); continue; }
    assert.ok(!unmeasuredIds.has(receipt.profile_id));
    measured++;
  }
  assert.ok(measured >= 2);
  const gateIds = index.unmeasured_gates.map(gate => gate.id);
  for (const gate of UNMEASURED_GATES) assert.ok(gateIds.includes(gate.id), gate.id);
  for (const id of ['safari-macos', 'safari-ios-and-other-ios-browsers', 'chrome-android', 'windows-hosts', 'production-cdn-and-deployment', 'bundler-ecosystem-breadth', 'bundler-dev-server-and-hmr', 'browser-hash-or-sri-of-the-es-module-graph']) assert.ok(gateIds.includes(id), id);
});

test('receipt validation fails on every over-claim or inconsistency (control: the retained receipt passes)', () => {
  const entry = index.receipts.find(item => item.status === 'observed-all-passed');
  const clean = loadReceipt(entry.file);
  assert.deepEqual(receiptProblems(clean, entry), []);
  const problems = edit => { const copy = structuredClone(clean); edit(copy); return receiptProblems(copy, entry).join('\n'); };
  assert.match(problems(copy => { copy.qualification = 'qualified'; }), /not-qualified/);
  assert.match(problems(copy => { copy.publication_authorized = true; }), /publication_authorized/);
  assert.match(problems(copy => { copy.passes.plain.counts.passed -= 1; }), /counts/);
  assert.match(problems(copy => { copy.passes.plain.bundlers.vite.counts.failed = 1; }), /counts disagree|failures list|status vs counts/);
  assert.match(problems(copy => { copy.passes.plain.bundlers.vite.scenarios.pop(); }), /lacks bundle\/canary-control-adjacent-layout-resolves/);
  assert.match(problems(copy => { copy.passes.plain.bundlers.vite.scenarios[0].status = 'failed'; }), /counts disagree/);
  assert.match(problems(copy => { copy.passes.isolated.cross_origin_isolated = false; }), /cross_origin_isolated/);
  assert.match(problems(copy => { copy.status = 'unmeasured'; }), /status differs from the index|unmeasured receipt/);
  assert.match(problems(copy => { copy.passes.plain.bundlers.vite.scenarios[1].id = copy.passes.plain.bundlers.vite.scenarios[0].id; }), /repeats a scenario|lacks/);
  // A pass counted for an engine that never launched.
  const blocked = index.receipts.find(item => item.status === 'unmeasured');
  const unmeasured = loadReceipt(blocked.file);
  assert.deepEqual(receiptProblems(unmeasured, blocked), []);
  unmeasured.passes.plain.counts = {passed: 90, failed: 0, cells: 90};
  assert.match(receiptProblems(unmeasured, blocked).join(), /must not carry counts/);
  assert.deepEqual(passCounts([{status: 'passed'}, {status: 'failed'}]), {passed: 1, failed: 1, cells: 2});
  assert.equal(receiptStatus({a: {status: 'observed-all-passed'}, b: {status: 'unmeasured'}}), 'partially-measured');
});

// ---------- optional Node-side run against real bundler output ----------
// KHAN_WEB_DISTS=<build-dists.mjs output directory> builds the fixture with all three bundlers and replays the
// refusal matrix in Node against each relocated output, with the same mutations the browser runner serves.
// The only skip: the pinned third-party bundlers live outside the repository (khan-private-toolchains) and are absent.
const nodeRun = existsSync(pins.install_root) ? undefined : `pinned bundler install root ${pins.install_root} is absent; install it per bundler-pins.json to run`;
const distsRoot = nodeRun ? undefined : resolve(qualificationDists());

test('Node-side replay: each bundler output holds an intact relocated dist and every refusal code matches', {skip: nodeRun, timeout: 120000}, async () => {
  const work = mkdtempSync(join(tmpdir(), 'khan-bundlers-test-'));
  try {
    const original = join(work, 'original');
    cpSync(join(distsRoot, 'a'), original, {recursive: true});
    const manifestPath = join(original, 'khan.web.json');
    const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
    for (const name of BUNDLERS) {
      const built = buildOne(name, {work, root: pins.install_root, original});
      const record = await describeOutput(built, {original, loaderPath: manifest.package.loader});
      assert.equal(record.relocated_dist.identical_to_original, true, name);
      assert.ok(record.entry_contains_loader_code, name);
      const relocated = join(built.out, RELOCATED_PATH);
      assert.notEqual(record.entry.split('/')[0], RELOCATED_PATH.split('/')[0], 'the bundle is not inside the relocated dir');
      const {loadWebPackage} = await import(pathToFileURL(join(relocated, manifest.package.loader)).href);
      const {validateWebManifest, verifyWebAssets} = await import(pathToFileURL(join(relocated, manifest.files.find(file => /web-manifest\./.test(file.path)).path)).href);
      const onDisk = walk(relocated);
      const typeOf = path => (path.endsWith('.wasm') ? 'application/wasm' : path.endsWith('.json') ? 'application/json' : 'text/javascript');
      for (const scenario of VARIANT_SCENARIOS.filter(item => item.loader || item.verify)) {
        const mutation = scenario.mutation ?? 'none';
        const view = path => mutateFile(mutation, path, existsSync(join(relocated, path)) ? readFileSync(join(relocated, path)) : undefined, manifest);
        const fetchView = async url => {
          const path = new URL(url).pathname.replace('/relocated/', '');
          const served = view(path);
          return {ok: served.status === 200, status: served.status, headers: new Headers({'content-type': served.type ?? typeOf(path)}), arrayBuffer: async () => served.body};
        };
        const code = async fn => { try { await fn(); return 'no error'; } catch (error) { return refusalOf(error); } };
        if (scenario.loader) {
          const baseUrl = scenario.id === 'base-url-without-trailing-slash-refused' ? 'http://127.0.0.1/relocated' : 'http://127.0.0.1/relocated/';
          assert.equal(await code(() => loadWebPackage({baseUrl, fetch: fetchView, output() {}})), scenario.loader, `${name} ${scenario.id} loader`);
        }
        if (scenario.verify) {
          const served = JSON.parse(view('khan.web.json').body);
          assert.equal(await code(async () => verifyWebAssets(validateWebManifest(served), async path => new Uint8Array(view(path).body), {listFiles: async () => mutatedListing(mutation, onDisk, manifest)})), scenario.verify, `${name} ${scenario.id} verify`);
        }
      }
      // Control: the unmutated relocated dist loads and calls.
      const loaded = await loadWebPackage({baseUrl: 'http://127.0.0.1/relocated/', fetch: async url => { const path = new URL(url).pathname.replace('/relocated/', ''); return {ok: true, status: 200, headers: new Headers({'content-type': typeOf(path)}), arrayBuffer: async () => readFileSync(join(relocated, path))}; }, output() {}});
      assert.equal(loaded.instance.call('add', [40n, 2n]), 42n, name);
    }
  } finally { rmSync(work, {recursive: true, force: true}); }
});
