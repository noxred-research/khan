#!/usr/bin/env node
import {cpSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo, launchEngine} from '../engines.mjs';
import {buildOne, describeOutput, probeDefaults} from './build-bundles.mjs';
import {UNMEASURED_GATES, receiptStatus, sha256, summarizePass} from './receipts.mjs';
import {BUNDLERS, RELOCATED_PATH, VARIANT_SCENARIOS, checkObservation, scenarioKey, summarizeObservation} from './scenario-catalog.mjs';
import {createFixtureServer, groupObservations} from './server.mjs';
import {requireToolchain} from './toolchain.mjs';

/**
 * K028-AC01 bundler clause: build one fixture app with esbuild, webpack 5 and Vite, relocate a real web-dist into
 * <output>/static/moved/v9/, and run the loader (bundled into the app, and imported at run time) against it in every
 * locally installed browser engine, in a plain and a COOP/COEP-isolated pass.
 * Usage: run-bundlers.mjs --dists <web-dists directory (build-dists.mjs output)> --out <receipt directory> [--dist a] [--only <profile-id>] [--pins <file under qualification/, default bundler-pins.json>]
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const argument = (name, fallback) => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : fallback; };
const distsRoot = argument('--dists') && resolve(argument('--dists'));
const outDirectory = argument('--out') && resolve(argument('--out'));
if (!distsRoot || !outDirectory) throw new Error('usage: run-bundlers.mjs --dists <directory> --out <directory> [--dist a] [--only <profile-id>]');
const only = argument('--only');
const distName = argument('--dist', 'a');
const PER_BUNDLER_MS = 90000;

const pinsFile = argument('--pins', 'bundler-pins.json');
if (!/^bundler-pins[A-Za-z0-9.-]*\.json$/.test(pinsFile)) throw new Error(`--pins must name a bundler-pins*.json file, not ${pinsFile}`);
const pins = JSON.parse(readFileSync(join(here, '..', pinsFile), 'utf8'));
const installed = requireToolchain(pins);
const dists = JSON.parse(readFileSync(join(distsRoot, 'dists.json'), 'utf8'));
const distRecord = dists.dists.find(entry => entry.name === distName);
if (!distRecord) throw new Error(`dists.json lists no dist ${distName}`);
const original = join(distsRoot, distRecord.directory);
const manifest = JSON.parse(readFileSync(join(original, 'khan.web.json'), 'utf8'));
if (sha256(readFileSync(join(original, 'khan.web.json'))) !== distRecord.manifest_sha256) throw new Error('khan.web.json differs from dists.json manifest_sha256');

const work = mkdtempSync(join(tmpdir(), 'khan-bundlers-'));
process.on('exit', () => rmSync(work, {recursive: true, force: true}));
cpSync(original, join(work, 'original'), {recursive: true});
const builds = {};
const probes = {};
for (const name of BUNDLERS) {
  const built = buildOne(name, {work, root: pins.install_root, original: join(work, 'original')});
  builds[name] = {built, record: await describeOutput(built, {original: join(work, 'original'), loaderPath: manifest.package.loader})};
  probes[name] = probeDefaults(name, {work, root: pins.install_root});
  console.log(`built ${name}: ${builds[name].record.entry}`);
}

const files = {
  listed: new Set(manifest.files.map(entry => entry.path)), loader: manifest.package.loader, worker: manifest.package.workers[0].file,
  modules: manifest.package.modules.map(module => module.file), baseline: manifest.package.modules.find(module => module.feature_set === 'mvp').file,
};
const moduleFile = featureSet => manifest.package.modules.find(module => module.feature_set === featureSet)?.file;
const call = distRecord.call;

async function runPass(engine, isolated) {
  const outputs = Object.fromEntries(BUNDLERS.map(name => [name, builds[name].built.out]));
  const config = {
    bundlers: BUNDLERS.map(name => ({name, index: `/b/${name}/index.html`, base: `/b/${name}/${RELOCATED_PATH}/`})), perBundlerMs: PER_BUNDLER_MS,
    expect: {build_id: manifest.build.build_id, sum: call.expected, stdout: distRecord.expected_stdout},
  };
  const fixture = await createFixtureServer({outputs, isolated, config});
  const launched = launchEngine(engine, `http://127.0.0.1:${fixture.port}/`);
  const outcome = await Promise.race([
    fixture.report.then(body => ({body})),
    launched.exited.then(info => ({launchFailure: info})),
    new Promise(resolve => setTimeout(() => resolve({timeout: true}), PER_BUNDLER_MS * BUNDLERS.length + 30000)),
  ]);
  const stderr = launched.stderr();
  launched.stop();
  fixture.close();
  const flags = engine.family === 'webkit' ? [] : launched.flags.map(flag => flag.replaceAll(launched.profile, '<profile>'));
  if (!outcome.body?.ok) {
    return {status: 'unmeasured', flags, reason: outcome.timeout ? 'no report within the deadline' : outcome.body ? `page error: ${outcome.body.error}` : `launch failure: ${JSON.stringify(outcome.launchFailure)}`, stderr_tail: stderr};
  }
  const groups = groupObservations(fixture.log, BUNDLERS);
  const unexpected = fixture.log.filter(entry => !/^\/(?:$|__driver\.mjs$|__config$|__mark$|__listing$|report$|favicon\.ico$|b\/|m\/)/.test(entry.path)).map(entry => `${entry.method} ${entry.path}`);
  const observations = {};
  for (const name of BUNDLERS) {
    observations[name] = {};
    const report = outcome.body.reports[name];
    if (!report?.ok) continue;
    const selected = report.results.find(result => result.id === 'load-from-relocated-base' && result.variant === 'bundled')?.detail?.selected;
    for (const result of report.results) {
      const key = scenarioKey(result.variant, result.id);
      const group = groups.get(`${name}|${key}`);
      if (result.variant === 'bundle') { observations[name][key] = {requests: summarizeObservation(group?.dist ?? []), problems: [], pass: undefined}; continue; }
      const facts = {...files, selected: moduleFile(selected)};
      const verdict = selected ? checkObservation({variant: result.variant, id: result.id, observed: group?.dist ?? [], facts}) : {pass: false, problems: ['no selected feature set reported']};
      observations[name][key] = {requests: summarizeObservation(group?.dist ?? []), problems: verdict.problems, pass: verdict.pass};
    }
    // The canary must really have 404'd on the loopback server, not merely have been judged so by the page.
    const entryKey = 'bundle/canary-import-meta-url-adjacency-fails-after-relocation';
    const asset = (groups.get(`${name}|${entryKey}`)?.other ?? []).find(entry => /khan\.web\.json$/.test(entry.path));
    observations[name][entryKey] = {requests: {dist_request_count: 0, dist_files: [], adjacent_request: asset ?? null}, problems: asset?.status === 404 ? [] : [`the adjacent khan.web.json request was ${JSON.stringify(asset ?? 'never sent')}, expected a 404 on the loopback server`], pass: asset?.status === 404};
  }
  return {flags, ...summarizePass({reports: outcome.body.reports, observations, bundlers: BUNDLERS, page: outcome.body.page, flags, unexpectedRequests: unexpected, isolated}), user_agent: outcome.body.page.userAgent};
}

mkdirSync(outDirectory, {recursive: true});
const bundlerRecords = Object.fromEntries(BUNDLERS.map(name => [name, {
  version: installed[name === 'vite' ? 'vite' : name], tarball_sha256: pins.tools[name].tarball_sha256, config_files: name === 'esbuild' ? ['bundlers/configs/esbuild.mjs'] : [`bundlers/configs/${name}.config.mjs`],
  build: {...builds[name].record, tool_output: builds[name].record.tool_output}, default_config_probe: probes[name],
}]));
for (const engine of engines().filter(candidate => !only || candidate.id === only)) {
  const receipt = {
    schema_version: 1, kind: 'khan-browser-web-bundler-receipt', profile_id: engine.id,
    qualification: 'not-qualified', publication_authorized: false,
    scope: 'K028-AC01 bundler clause: the same fixture app built with esbuild, webpack 5 and Vite, with the web-dist relocated to a separate output subdirectory and loaded through an explicit baseUrl, once with the dist loader bundled into the app and once imported at run time; mutated served views must be refused with the loader/verifier codes; on one local engine; no CDN, dev server, GPU or performance measurement',
    measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine),
    toolchain: {pins_file: `qualification/${pinsFile}`, package_lock_sha256: pins.package_lock_sha256, source_url: pins.source_url, node: pins.node, installed},
    inputs: {compiler_sha256: dists.compiler.sha256, dist: {name: distRecord.name, manifest_sha256: distRecord.manifest_sha256, build_id: manifest.build.build_id, files: distRecord.files, source: distRecord.source}, relocated_path: `${RELOCATED_PATH}/`,
      variants: ['bundled', 'external'], scenarios_per_bundler: 2 * VARIANT_SCENARIOS.length + 2},
    bundlers: bundlerRecords, passes: {},
  };
  try {
    for (const [name, isolated] of [['plain', false], ['isolated', true]]) receipt.passes[name] = await runPass(engine, isolated);
    receipt.engine.user_agent = Object.values(receipt.passes).find(pass => pass.user_agent)?.user_agent;
    for (const pass of Object.values(receipt.passes)) delete pass.user_agent;
  } catch (error) {
    receipt.passes = {}; receipt.reason = `runner error: ${error.stack}`;
  }
  receipt.status = Object.keys(receipt.passes).length ? receiptStatus(receipt.passes) : 'unmeasured';
  writeFileSync(join(outDirectory, `${engine.id}.json`), `${JSON.stringify(receipt, null, 1)}\n`);
  console.log(engine.id, receipt.status, Object.entries(receipt.passes).map(([name, pass]) => `${name}:${pass.status}${pass.counts ? ` ${pass.counts.passed}/${pass.counts.cells}` : ''}`).join(' '));
}

const receipts = readdirSync(outDirectory).filter(name => name.endsWith('.json') && name !== 'index.json').sort().map(file => {
  const receipt = JSON.parse(readFileSync(join(outDirectory, file), 'utf8'));
  return {file, profile_id: receipt.profile_id, status: receipt.status, engine: receipt.engine.version_output ?? receipt.engine.user_agent ?? receipt.engine.source, receipt};
});
const blocked = receipts.filter(entry => entry.status === 'unmeasured').map(entry => ({id: entry.profile_id, reason: entry.receipt.reason ?? Object.values(entry.receipt.passes)[0]?.reason ?? 'not launched', missing_shared_libraries: entry.receipt.engine.missing_shared_libraries, kind: 'installed-but-not-runnable'}));
const index = {
  schema_version: 1, kind: 'khan-browser-web-bundler-index', qualification: 'not-qualified', publication_authorized: false,
  note: 'Local observations of bundler relocation fixtures on one headless Linux host. No environment here is a support-ledger qualified state.',
  compiler_sha256: dists.compiler.sha256, bundlers: Object.fromEntries(BUNDLERS.map(name => [name, bundlerRecords[name].version])), package_lock_sha256: pins.package_lock_sha256,
  receipts: receipts.map(({receipt, ...entry}) => entry),
  unmeasured_gates: [...blocked, ...UNMEASURED_GATES],
};
writeFileSync(join(outDirectory, 'index.json'), `${JSON.stringify(index, null, 1)}\n`);
process.exit(0);
