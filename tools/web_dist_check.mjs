#!/usr/bin/env node
// Validate one real web-dist directory with the producer's own checks (khan/web/web-manifest.mjs):
// manifest structure and cross-field rules, then every listed file's size and digest, then every Wasm module's bytes
// against its declared feature set, authorities and memory ceiling. Prints one JSON record; any failure exits 1.
// Usage: web_dist_check.mjs DIR
import {readFileSync, readdirSync, lstatSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {join, relative, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';

const web = join(fileURLToPath(new URL('../web/', import.meta.url)), 'web-manifest.mjs');
const {validateWebManifest, verifyAsset, verifyModule, WEB_MANIFEST_NAME} = await import(web);
const directory = resolve(process.argv[2] ?? '');
if (process.argv.length !== 3) { console.error('usage: web_dist_check.mjs DIR'); process.exit(2); }
try {
  const manifestBytes = readFileSync(join(directory, WEB_MANIFEST_NAME));
  const manifest = validateWebManifest(JSON.parse(manifestBytes.toString('utf8')), {profile: 'release'});
  const listed = new Set([WEB_MANIFEST_NAME]);
  const modulePaths = new Set(manifest.package.modules.map(module => module.file));
  for (const file of manifest.files) {
    const bytes = readFileSync(join(directory, file.path));
    await verifyAsset(file, new Uint8Array(bytes));
    if (modulePaths.has(file.path)) verifyModule(manifest, file, new Uint8Array(bytes));
    listed.add(file.path);
  }
  const present = [];
  const walk = folder => {
    for (const name of readdirSync(folder)) {
      const path = join(folder, name), stat = lstatSync(path);
      if (stat.isSymbolicLink() || !(stat.isFile() || stat.isDirectory())) throw new Error(`non-regular entry ${relative(directory, path)}`);
      if (stat.isDirectory()) walk(path); else present.push(relative(directory, path).split('\\').join('/'));
    }
  };
  walk(directory);
  const extra = present.filter(path => !listed.has(path));
  if (extra.length) throw new Error(`files not listed in the manifest: ${extra.join(', ')}`);
  console.log(JSON.stringify({
    web_package_manifest_digest: createHash('sha256').update(manifestBytes).digest('hex'), build_id: manifest.build.build_id,
    package_name: manifest.package.name, abi_version: manifest.package.abi_version,
    feature_sets: manifest.package.modules.map(module => module.feature_set), files: manifest.files.length, compiler_version: manifest.build.compiler.version,
  }));
} catch (error) {
  console.error(`web-dist refused: ${error.code ?? error.name}: ${error.message}`);
  process.exit(1);
}
