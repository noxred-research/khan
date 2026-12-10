import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {mkdtempSync, readFileSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {buildHostWebManifest} from '../web-manifest-builder.mjs';

/**
 * Host-authority fixtures are clang-built C modules (not Khan compiler output) that drive the import contract of
 * `host-authorities.mjs`. Each entry names a FIXTURE_* macro plus extra defines.
 */
const source = fileURLToPath(new URL('../test/fixtures/host-authorities/host_fixtures.c', import.meta.url));

export const FIXTURES = Object.freeze({
  fetch: ['FIXTURE_FETCH'],
  dom: ['FIXTURE_DOM'],
  utility: ['FIXTURE_UTILITY'],
  'cpu-only': ['FIXTURE_CPU_ONLY'],
  'adapter-kind': ['FIXTURE_ADAPTER', 'USE_KIND'],
  'adapter-info': ['FIXTURE_ADAPTER', 'USE_KIND', 'USE_INFO'],
  'adapter-compute': ['FIXTURE_ADAPTER', 'USE_COMPUTE'],
  'adapter-compute-and-kind': ['FIXTURE_ADAPTER', 'USE_COMPUTE', 'USE_KIND'],
  'adapter-vendor-only': ['FIXTURE_ADAPTER', 'USE_INFO'],
  wasi: ['FIXTURE_WASI'],
  ambient: ['FIXTURE_AMBIENT'],
  'forbidden-device': ['FIXTURE_FORBIDDEN', 'FORBIDDEN_NAME="gpu_adapter_device"'],
  'forbidden-description': ['FIXTURE_FORBIDDEN', 'FORBIDDEN_NAME="gpu_adapter_description"'],
  'forbidden-selftest': ['FIXTURE_FORBIDDEN', 'FORBIDDEN_NAME="selftest_raw"'],
  'forbidden-timer': ['FIXTURE_FORBIDDEN', 'FORBIDDEN_NAME="clock_raw"'],
  'forbidden-timestamp-query': ['FIXTURE_FORBIDDEN', 'FORBIDDEN_NAME="timestamp_query"'],
  'unregistered': ['FIXTURE_FORBIDDEN', 'FORBIDDEN_NAME="not_in_registry"'],
});

export const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');

export function buildFixture(name, clang = 'clang') {
  const defines = FIXTURES[name];
  if (!defines) throw new Error(`unknown fixture ${name}`);
  const dir = mkdtempSync(join(tmpdir(), 'khan-host-fixture-'));
  try {
    const out = join(dir, `${name}.wasm`);
    const result = spawnSync(clang, ['--target=wasm32-unknown-unknown', '-mcpu=mvp', '-O1', '-nostdlib', '--no-wasm-opt',
      '-Wl,--no-entry', '-Wl,--strip-all', '-Wl,--export-memory', '-Wl,--allow-undefined', '-Wl,--initial-memory=262144', '-Wl,--max-memory=262144',
      ...defines.map(define => `-D${define}`), source, '-o', out], {encoding: 'utf8'});
    if (result.status !== 0) throw new Error(`fixture ${name} failed to build: ${result.stderr}`);
    return new Uint8Array(readFileSync(out));
  } finally {
    rmSync(dir, {recursive: true, force: true});
  }
}

/**
 * A unified web manifest (khan.web.json object) for fixture bytes. `grants` keeps the compact fixture vocabulary:
 * `authorities` (granted names), `imports` (`{module, name}` approvals), `target` and the per-authority sections.
 */
export async function manifestFor(name, bytes, grants = {}) {
  const {authorities = [], imports = [], target = 'cpu-only', hostLimits, ...sections} = grants;
  const {manifest} = await buildHostWebManifest({name, bytes, hostLimits, authorities: {target, granted: authorities, approved_imports: imports.map(item => item.name), ...sections}});
  return manifest;
}
