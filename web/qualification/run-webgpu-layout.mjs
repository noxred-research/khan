#!/usr/bin/env node
import {argument, mkdtempSync, mkdirSync, resolve, join, rmSync, runEngine, sha256, tmpdir, webgpuEngines, writeFileSync, writeReceipts, readFileSync, khanRoot} from './webgpu-harness.mjs';
import {fileURLToPath} from 'node:url';

/**
 * Real-browser check of `khan-layout-v1` (P010-T02): Tint compiles every generated probe shader and the GPU reads each
 * scalar leaf of the host-packed buffer at the offset the reflection table states. The corpus is fixed here, before any
 * collection: seeds 1..120 in both address spaces (every third storage seed ends in a runtime array).
 * Usage: run-webgpu-layout.mjs --out <receipt directory> [--only <profile-id>]
 */
export function scenarioSpecs() {
  const cases = [];
  for (const space of ['storage', 'uniform']) for (let seed = 1; seed <= 120; seed++) cases.push({space, seed, runtime: space === 'storage' && seed % 3 === 0, runtimeCount: (seed % 5) + 1});
  return {schema: 'khan-layout-v1', cases};
}

async function main() {
  const out = resolve(argument('--out')); const only = argument('--only');
  const scenarios = `${JSON.stringify(scenarioSpecs())}\n`;
  const inputs = {scenarios_sha256: sha256(scenarios), layout_schema_sha256: sha256(readFileSync(join(khanRoot, 'web/layout-schema.mjs')))};
  const receipts = [];
  for (const engine of webgpuEngines(only)) {
    const receipt = await runEngine(engine, {kind: 'khan-browser-webgpu-layout-receipt', page: '/web/qualification/webgpu-layout-page.mjs', scenarios, assets: tmpdir(), inputs,
      scope: 'khan-layout-v1 nested host-shareable layouts: Tint compiles each generated probe shader and the GPU reads every scalar leaf of the host-packed buffer at the table offset (storage and uniform), plus zero-length runtime-array and negative-control fixtures; experimental (command-line WebGPU flags); no performance or cross-adapter claim'});
    if (receipt.status !== 'unmeasured') {
      const page = receipt.page;
      receipt.adapter = page.adapter; receipt.adapter_kind = !page.ran ? 'unavailable' : page.adapter.isFallbackAdapter || engine.softwareRequested ? 'sw-adapter' : 'hardware-or-driver-reported';
      receipt.counts = page.counts; receipt.rows = page.rows; receipt.wgsl_language_features = page.wgslLanguageFeatures;
      receipt.failures = page.rows.filter(row => row.status !== 'passed');
      receipt.status = !page.ran ? 'adapter-unavailable' : receipt.failures.length === 0 ? 'observed-all-passed' : 'observed-with-failures';
      receipt.layout_digests_sha256 = sha256(JSON.stringify(page.digests ?? []));
    }
    receipts.push(receipt);
    console.log(engine.id, receipt.status, Object.entries(receipt.counts ?? {}).map(([family, c]) => `${family}:${c.passed}/${c.passed + c.failed}`).join(' '));
  }
  writeReceipts(out, 'khan-browser-webgpu-layout-index', receipts, inputs);
  process.exit(0);
}
if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
