#!/usr/bin/env node
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {mkdirSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {basename, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';

/**
 * Build the real web-dists the bundler, policy, offline and measurement runners consume, with the production CLI
 * (`khan build --target wasm32-web --wasm-feature-sets`). Three scalar add programs differ only in one literal, so they
 * share an ABI but have distinct `build_id`s (the update/rollback releases); `spin` is a CPU-bound program for the
 * responsiveness measurement.
 * Usage: build-dists.mjs --khan <khan binary> --out <directory>
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const PROGRAMS = [
  {name: 'a', source: 'programs/add-a.kh', expected_stdout: '42\n', call: {name: 'add', args: ['40', '2'], expected: '42'}},
  {name: 'b', source: 'programs/add-b.kh', expected_stdout: '43\n', call: {name: 'add', args: ['41', '2'], expected: '43'}},
  {name: 'c', source: 'programs/add-c.kh', expected_stdout: '44\n', call: {name: 'add', args: ['42', '2'], expected: '44'}},
  {name: 'spin', source: 'programs/spin.kh', expected_stdout: undefined, call: {name: 'spin', args: ['100000000'], expected: '1744606652'}},
  {name: 'tasks', source: 'programs/tasks.kh', expected_stdout: '25\n', call: {name: 'square', args: ['5'], expected: '25'}},
];

function argument(name) {
  const at = process.argv.indexOf(name);
  if (at < 0 || !process.argv[at + 1]) throw new Error(`missing ${name}`);
  return process.argv[at + 1];
}

const khan = resolve(argument('--khan'));
const out = resolve(argument('--out'));
rmSync(out, {recursive: true, force: true});
mkdirSync(out, {recursive: true});
const dists = [];
for (const program of PROGRAMS) {
  const source = join(here, program.source);
  const target = join(out, program.name);
  const built = spawnSync(khan, ['build', source, '--target', 'wasm32-web', '--wasm-feature-sets', '-o', target], {encoding: 'utf8', timeout: 120000});
  if (built.status !== 0) throw new Error(`web-dist ${program.name} failed to build: ${built.stderr}`);
  const manifestBytes = readFileSync(join(target, 'khan.web.json'));
  const manifest = JSON.parse(manifestBytes);
  dists.push({
    name: program.name, directory: program.name, source: program.source, source_sha256: sha256(readFileSync(source)),
    manifest_sha256: sha256(manifestBytes), build_id: manifest.build.build_id, files: manifest.files.length,
    feature_sets: manifest.package.modules.map(module => module.feature_set), loader: manifest.package.loader,
    expected_stdout: program.expected_stdout, call: program.call,
  });
}
const khanBytes = readFileSync(khan);
writeFileSync(join(out, 'dists.json'), `${JSON.stringify({schema_version: 1, kind: 'khan-web-qualification-dists', compiler: {binary: basename(khan), sha256: sha256(khanBytes)}, dists}, null, 1)}\n`);
console.log(JSON.stringify(dists.map(({name, build_id}) => ({name, build_id: build_id.slice(0, 12)}))));
