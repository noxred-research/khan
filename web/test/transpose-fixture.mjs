/** Actual source-compiler artifacts; no reflection or shader reproduction. */
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {readFile, mkdtemp, writeFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {resolve, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {createHash, webcrypto} from 'node:crypto';
import {loadTransposePackage} from '../transpose-package.mjs';
if (!globalThis.crypto) globalThis.crypto = webcrypto;
const execute = promisify(execFile), fixtures = new Map(), packages = new Map();
const root = fileURLToPath(new URL('../../', import.meta.url));
export function compilerFixture(rows, columns) {
  const key = `${rows}:${columns}`;
  if (!fixtures.has(key)) fixtures.set(key, (async () => {
    if (process.env.KHAN_TRANSPOSE_FIXTURES) {
      const directory = resolve(process.env.KHAN_TRANSPOSE_FIXTURES);
      const manifest = JSON.parse(await readFile(resolve(directory, 'manifest.json'), 'utf8'));
      const row = manifest.find(row => row.rows === rows && row.columns === columns);
      if (!row) throw new Error(`Missing actual compiler transpose fixture ${key}`);
      return {bytes: new Uint8Array(await readFile(resolve(directory, row.file))), sha256: row.sha256};
    }
    const directory = await mkdtemp(join(tmpdir(), 'khan-transpose-'));
    try {
      const source = join(directory, 'transpose.kh'), output = join(directory, 'transpose.package.json');
      await writeFile(source, 'kernel transpose_source(in x Buffer<f32>, inout y Buffer<f32>) { x y tensor.transpose }\n');
      const args = ['build', source, '--target', 'webgpu-transpose', '--rows', String(rows), '--columns', String(columns), '-o', output, '--gpu-reference-work', '1000000000'];
      const binary = process.env.KHAN_TRANSPOSE_COMPILER;
      await execute(binary ?? 'cargo', binary ? args : ['run', '--quiet', '--manifest-path', resolve(root, 'Cargo.toml'), '--bin', 'khan', '--', ...args], {cwd: root, maxBuffer: 1024 * 1024});
      const bytes = new Uint8Array(await readFile(output));
      return {bytes, sha256: createHash('sha256').update(bytes).digest('hex')};
    } finally {await rm(directory, {recursive: true, force: true});}
  })());
  return fixtures.get(key);
}
export function packageFor(rows, columns) {
  const key = `${rows}:${columns}`;
  if (!packages.has(key)) packages.set(key, compilerFixture(rows, columns).then(({bytes, sha256}) => loadTransposePackage(bytes, {sha256})));
  return packages.get(key);
}
