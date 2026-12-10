import {spawnSync} from 'node:child_process';
import {mkdtempSync, readFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {validateWebManifest} from '../web-manifest.mjs';
import {compilerPath} from './support.mjs';

/**
 * The structured-task fixture program (qualification/programs/tasks.kh) built into a real web-dist by the production
 * CLI, once per process. Returns the validated manifest, the mvp module's ABI record and bytes, and the dist directory.
 */
let built;
export function tasksDist() {
  if (built) return built;
  const out = join(mkdtempSync(join(tmpdir(), 'khan-tasks-dist-')), 'dist');
  const source = fileURLToPath(new URL('../qualification/programs/tasks.kh', import.meta.url));
  const result = spawnSync(compilerPath(), ['build', source, '--target', 'wasm32-web', '--wasm-feature-sets', '-o', out], {encoding: 'utf8', timeout: 300000});
  if (result.status !== 0) throw new Error(`building tasks.kh failed:\n${result.stdout}${result.stderr}`);
  const manifest = validateWebManifest(JSON.parse(readFileSync(join(out, 'khan.web.json'), 'utf8')));
  const mvp = manifest._modules.get('mvp');
  return built = {dir: out, manifest, abi: mvp.abi, bytes: new Uint8Array(readFileSync(join(out, mvp.file.path)))};
}
