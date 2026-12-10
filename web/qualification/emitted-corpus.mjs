import {spawnSync} from 'node:child_process';
import {mkdirSync, readFileSync, readdirSync, writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {khanRoot} from './webgpu-harness.mjs';

/**
 * Every WGSL shader the compiler emits for the checked-in GPU examples, as final bytes: elementwise and atomic kernels at
 * several workgroup sizes, structured kernels, and the histogram and transpose packages. The corpus is built with the real
 * `khan` binary, so a compiler change changes the bytes the browser compiles.
 */
export function buildEmittedCorpus(khan, work) {
  const run = args => { const r = spawnSync(khan, args, {encoding: 'utf8', timeout: 120000}); if (r.status !== 0) throw new Error(`khan ${args.join(' ')}: ${r.stderr}`); };
  const out = join(work, 'emitted'); mkdirSync(out, {recursive: true});
  const items = [];
  const ports = join(khanRoot, 'examples/gpu-ports'), structured = join(khanRoot, 'examples/gpu-structured');
  const kernel = (family, dir, name, workgroup) => {
    const id = `${family}/${name.replace(/\.kh$/, '')}-w${workgroup}`;
    const file = join(out, `${id.replace('/', '-')}.wgsl`);
    run(['build', join(dir, name), '--target', 'webgpu-wgsl', '--workgroup-size', String(workgroup), '-o', file]);
    const reflection = JSON.parse(readFileSync(file.replace(/\.wgsl$/, '.reflect.json'), 'utf8'));
    items.push({id, family, wgsl: readFileSync(file, 'utf8'), entryPoint: reflection.entryPoint, requiredLimits: reflection.requiredLimits ?? {}});
  };
  for (const name of readdirSync(ports).filter(n => n.endsWith('.kh') && !['histogram.kh', 'tile-matmul.kh', 'tile-matmul-relu.kh'].includes(n)).sort()) for (const w of [1, 64, 256]) kernel(name.startsWith('atomic') ? 'atomic' : 'elementwise', ports, name, w);
  for (const name of readdirSync(structured).filter(n => n.endsWith('.kh')).sort()) for (const w of [1, 64]) kernel('structured', structured, name, w);
  const pack = (family, id, args) => {
    const file = join(out, `${id.replace('/', '-')}.json`);
    run(['build', ...args, '-o', file, '--gpu-reference-work', '1000000000']);
    const data = JSON.parse(readFileSync(file, 'utf8'));
    items.push({id, family, wgsl: data.wgsl, entryPoint: data.reflection.entryPoint, requiredLimits: data.reflection.requiredLimits ?? {}});
  };
  for (const [length, bins] of [[0, 1], [1, 1], [1000, 64], [65537, 251]]) pack('histogram-package', `histogram-package/n${length}-b${bins}`, [join(ports, 'histogram.kh'), '--target', 'webgpu-histogram', '--logical-length', String(length), '--bins', String(bins)]);
  writeFileSync(join(work, 'transpose.kh'), 'kernel transpose_source(in x Buffer<f32>, inout y Buffer<f32>) { x y tensor.transpose }\n');
  for (const [rows, columns] of [[1, 1], [5, 7], [64, 64], [1000, 3]]) pack('transpose-package', `transpose-package/${rows}x${columns}`, [join(work, 'transpose.kh'), '--target', 'webgpu-transpose', '--rows', String(rows), '--columns', String(columns)]);
  return items;
}
