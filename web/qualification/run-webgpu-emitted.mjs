#!/usr/bin/env node
import {spawnSync} from 'node:child_process';
import {mkdtempSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {argument, runEngine, sha256, webgpuEngines, writeReceipts, readFileSync} from './webgpu-harness.mjs';
import {buildEmittedCorpus} from './emitted-corpus.mjs';

/**
 * Real-browser compilation of the final emitted WGSL bytes on a device requested with no limits (P010-T02/T03). Naga also
 * validates each shader offline. Usage: run-webgpu-emitted.mjs --khan <khan binary> --out <receipt directory> [--only <id>]
 */
async function main() {
  const khan = resolve(argument('--khan')); const out = resolve(argument('--out')); const only = argument('--only');
  const work = mkdtempSync(join(tmpdir(), 'khan-emitted-'));
  try {
    const items = buildEmittedCorpus(khan, work);
    const naga = items.map(item => { writeFileSync(join(work, 'n.wgsl'), item.wgsl); const r = spawnSync('naga', [join(work, 'n.wgsl')], {encoding: 'utf8'}); return {id: item.id, status: r.status === 0 ? 'passed' : 'failed', ...(r.status === 0 ? {} : {error: (r.stderr || r.stdout).slice(0, 400)})}; });
    const nagaVersion = spawnSync('naga', ['--version'], {encoding: 'utf8'}).stdout.trim();
    const scenarios = `${JSON.stringify({items})}\n`;
    const inputs = {compiler_sha256: sha256(readFileSync(khan)), scenarios_sha256: sha256(scenarios), shader_count: items.length, shader_digests_sha256: sha256(JSON.stringify(items.map(i => [i.id, sha256(i.wgsl)]))), naga: nagaVersion};
    const receipts = [];
    for (const engine of webgpuEngines(only)) {
      const receipt = await runEngine(engine, {kind: 'khan-browser-webgpu-emitted-receipt', page: '/web/qualification/webgpu-emitted-page.mjs', scenarios, assets: work, inputs,
        scope: 'final emitted WGSL bytes of the checked-in GPU examples compiled by the browser compiler on a device requested without limits; Naga validation offline; experimental (command-line WebGPU flags); no performance or cross-adapter claim'});
      if (receipt.status !== 'unmeasured') {
        const page = receipt.page;
        receipt.adapter = page.adapter; receipt.adapter_kind = !page.ran ? 'unavailable' : page.adapter.isFallbackAdapter || engine.softwareRequested ? 'sw-adapter' : 'hardware-or-driver-reported';
        receipt.counts = {...page.counts, naga: {passed: naga.filter(n => n.status === 'passed').length, failed: naga.filter(n => n.status !== 'passed').length}};
        receipt.rows = page.rows; receipt.granted_default_limits = page.granted; receipt.naga_failures = naga.filter(n => n.status !== 'passed');
        receipt.failures = [...page.rows.filter(row => row.status !== 'passed'), ...receipt.naga_failures];
        receipt.status = !page.ran ? 'adapter-unavailable' : receipt.failures.length === 0 ? 'observed-all-passed' : 'observed-with-failures';
      }
      receipts.push(receipt);
      console.log(engine.id, receipt.status, Object.entries(receipt.counts ?? {}).map(([family, c]) => `${family}:${c.passed}/${c.passed + c.failed}`).join(' '));
    }
    writeReceipts(out, 'khan-browser-webgpu-emitted-index', receipts, inputs);
  } finally { rmSync(work, {recursive: true, force: true}); }
  process.exit(0);
}
if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
