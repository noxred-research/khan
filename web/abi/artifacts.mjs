// Build one real artifact per profile-catalog entry with the production `khan build --target wasm32-web`.
import {spawnSync} from 'node:child_process';
import {mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';

/** Returns [{entry, manifest, bytes}] in catalog order. The build directory is removed afterwards. */
export function buildArtifacts(khan, catalog) {
  const dir = mkdtempSync(join(tmpdir(), 'khan-artifacts-'));
  try {
    return catalog.entries.map(entry => {
      const source = join(dir, `${entry.id}.kh`), out = join(dir, `${entry.id}.wasm`);
      writeFileSync(source, entry.source);
      const built = spawnSync(khan, ['build', source, '--target', 'wasm32-web', ...entry.flags, '-o', out], {encoding: 'utf8'});
      if (built.status !== 0) throw new Error(`${entry.id}: khan build failed: ${built.stderr}${built.stdout}`);
      const manifest = JSON.parse(readFileSync(join(dir, `${entry.id}.web.json`), 'utf8'));
      if (manifest.abi_version !== entry.profile || manifest.feature_set !== entry.feature_set) throw new Error(`${entry.id}: built ${manifest.abi_version}/${manifest.feature_set}, catalog says ${entry.profile}/${entry.feature_set}`);
      return {entry, manifest, bytes: new Uint8Array(readFileSync(out))};
    });
  } finally { rmSync(dir, {recursive: true, force: true}); }
}

/** Real schema-8 shared artifacts (tools/test_shared_wasm_runtime.py --out <dir>): [{entry, manifest, bytes}]. */
export function sharedArtifacts(directory) {
  return ['local', 'local-pure', 'atomic', 'atomic-pure'].map(name => {
    const manifest = JSON.parse(readFileSync(join(directory, `${name}.web.json`), 'utf8'));
    return {entry: {id: `shared-${name}`, profile: manifest.abi_version, feature_set: manifest.feature_set}, manifest, bytes: new Uint8Array(readFileSync(join(directory, manifest.module.path)))};
  });
}
