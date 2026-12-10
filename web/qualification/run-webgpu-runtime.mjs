#!/usr/bin/env node
import {spawnSync} from 'node:child_process';
import {mkdtempSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {argument, khanRoot, readFileSync, runEngine, sha256, webgpuEngines, writeReceipts} from './webgpu-harness.mjs';
import {SAXPY_REFLECTION} from '../shaders/saxpy.mjs';

/**
 * The production `GpuRuntime` on real WebGPU devices (P010-T03, T04, T06): device/limit negotiation, lifecycle stress and
 * implementation selection, each family compared with an independent host oracle. The families run are chosen with
 * `--families t03,t04,t06` (default all that exist). Usage: run-webgpu-runtime.mjs --khan <khan binary> --out <dir> [--only <id>]
 */
const ALL = ['t03', 't04', 't06'];
async function main() {
  const khan = resolve(argument('--khan')); const out = resolve(argument('--out')); const only = argument('--only');
  const families = (argument('--families') ?? ALL.join(',')).split(',');
  const work = mkdtempSync(join(tmpdir(), 'khan-runtime-'));
  try {
    const source = join(khanRoot, 'web/qualification/programs/copy-u32.kh');
    const build = spawnSync(khan, ['build', source, '--target', 'webgpu-wgsl', '--workgroup-size', '64', '-o', join(work, 'copy.wgsl')], {encoding: 'utf8'});
    if (build.status !== 0) throw new Error(build.stderr);
    const wgsl = readFileSync(join(work, 'copy.wgsl'), 'utf8');
    const scatterBuild = spawnSync(khan, ['build', join(khanRoot, 'examples/gpu-ports/atomic-scatter-add-u32.kh'), '--target', 'webgpu-wgsl', '--workgroup-size', '64', '-o', join(work, 'scatter.wgsl')], {encoding: 'utf8'});
    if (scatterBuild.status !== 0) throw new Error(scatterBuild.stderr);
    writeFileSync(join(work, 'transpose.kh'), 'kernel transpose_source(in x Buffer<f32>, inout y Buffer<f32>) { x y tensor.transpose }\n');
    const rows = 6, columns = 5;
    const transposeBuild = spawnSync(khan, ['build', join(work, 'transpose.kh'), '--target', 'webgpu-transpose', '--rows', String(rows), '--columns', String(columns), '-o', join(work, 'transpose.json'), '--gpu-reference-work', '1000000000'], {encoding: 'utf8'});
    if (transposeBuild.status !== 0) throw new Error(transposeBuild.stderr);
    const transposeText = readFileSync(join(work, 'transpose.json'), 'utf8');
    const scenarios = `${JSON.stringify({families, saxpyAlgorithm: SAXPY_REFLECTION.algorithm, copyKernel: {wgsl, reflection: JSON.parse(readFileSync(join(work, 'copy.reflect.json'), 'utf8')), sha256: sha256(readFileSync(join(work, 'copy.wgsl')))}, scatterKernel: {wgsl: readFileSync(join(work, 'scatter.wgsl'), 'utf8'), reflection: JSON.parse(readFileSync(join(work, 'scatter.reflect.json'), 'utf8')), sha256: sha256(readFileSync(join(work, 'scatter.wgsl')))}, brokenKernel: (() => { const text = `${readFileSync(join(work, 'scatter.wgsl'), 'utf8')}\nfn khan_broken_after_digest() { let x = ; }\n`; return {wgsl: text, reflection: JSON.parse(readFileSync(join(work, 'scatter.reflect.json'), 'utf8')), sha256: sha256(Buffer.from(text))}; })(), transposePackage: {text: transposeText, sha256: sha256(transposeText), rows, columns}})}\n`;
    const inputs = {compiler_sha256: sha256(readFileSync(khan)), scenarios_sha256: sha256(scenarios), runtime_sha256: sha256(readFileSync(join(khanRoot, 'web/runtime.mjs'))), families};
    const receipts = [];
    for (const engine of webgpuEngines(only)) {
      const receipt = await runEngine(engine, {kind: 'khan-browser-webgpu-runtime-receipt', page: '/web/qualification/webgpu-runtime-page.mjs', scenarios, assets: work, inputs,
        scope: `the production GpuRuntime on the engine's real WebGPU device, families ${families.join(', ')}: limit negotiation, adapter kind, zero-limit refusal, lost observer, hooked allocator, exfiltration non-claim, lifecycle stress and implementation selection as listed in the rows; experimental (command-line WebGPU flags); no performance or cross-adapter claim`});
      if (receipt.status !== 'unmeasured') {
        const page = receipt.page;
        receipt.adapter = page.adapter; receipt.adapter_kind = !page.ran ? 'unavailable' : page.adapter.isFallbackAdapter || engine.softwareRequested ? 'sw-adapter' : 'hardware-or-driver-reported';
        receipt.counts = page.counts; receipt.rows = page.rows; receipt.failures = page.rows.filter(row => row.status !== 'passed');
        receipt.status = !page.ran ? 'adapter-unavailable' : receipt.failures.length === 0 ? 'observed-all-passed' : 'observed-with-failures';
      }
      receipts.push(receipt);
      console.log(engine.id, receipt.status, Object.entries(receipt.counts ?? {}).map(([family, c]) => `${family}:${c.passed}/${c.passed + c.failed}`).join(' '));
    }
    writeReceipts(out, 'khan-browser-webgpu-runtime-index', receipts, inputs);
  } finally { rmSync(work, {recursive: true, force: true}); }
  process.exit(0);
}
if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
