/** Real compiler fixtures. These helpers never reproduce shader or reflection data. */
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {readFile} from 'node:fs/promises';
import {resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {createHash, webcrypto} from 'node:crypto';
import {loadCollectiveDagPackage} from '../collective-dag-package.mjs';

if (!globalThis.crypto) globalThis.crypto = webcrypto;
const execute = promisify(execFile), fixtures = new Map(), packages = new Map();
const root = fileURLToPath(new URL('../../', import.meta.url));
export function compilerFixture(operation, length) {
  const key = `${operation}:${length}`;
  if (!fixtures.has(key)) fixtures.set(key, (async () => {
    if (process.env.KHAN_COLLECTIVE_DAG_FIXTURES) {
      const directory = resolve(process.env.KHAN_COLLECTIVE_DAG_FIXTURES);
      const manifest = JSON.parse(await readFile(resolve(directory, 'manifest.json'), 'utf8'));
      const row = manifest.find(row => row.operation === operation && row.length === length);
      if (!row) throw new Error(`Missing actual compiler fixture ${key}`);
      return {bytes: new Uint8Array(await readFile(resolve(directory, row.file))), sha256: row.sha256};
    }
    const binary = process.env.KHAN_COLLECTIVE_DAG_EMITTER;
    // Explicit bounded stress admission exercises deep DAGs without changing host defaults.
    const args = [operation, String(length), '--reference-work', '1000000000'];
    const {stdout} = await execute(binary ?? 'cargo', binary ? args : ['run', '--quiet', '--example', 'collective_dag_fixture', '--', ...args], {cwd: root, encoding: 'buffer', maxBuffer: 2 * 1024 * 1024});
    const bytes = new Uint8Array(stdout);
    return {bytes, sha256: createHash('sha256').update(bytes).digest('hex')};
  })());
  return fixtures.get(key);
}
export function packageFor(operation, length) {
  const key = `${operation}:${length}`;
  if (!packages.has(key)) packages.set(key, compilerFixture(operation, length).then(({bytes, sha256}) => loadCollectiveDagPackage(bytes, {sha256})));
  return packages.get(key);
}
