import {mkdirSync, writeFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {buildFixture, manifestFor} from '../../qualification/host-fixtures.mjs';

// Writes the example module and its approved-import manifest: node build-example.mjs <output directory>.
// The module is a clang-built C fixture that writes its input into the DOM slot `khan-output` and reports the
// results of two slot writes (one declared, one not) on the console authority. It imports nothing else.
const out = resolve(process.argv[2] ?? '.');
mkdirSync(out, {recursive: true});
const bytes = buildFixture('dom');
writeFileSync(join(out, 'dom.wasm'), bytes);
const manifest = manifestFor('dom', bytes, {
  authorities: ['console.write', 'dom.text'],
  imports: ['console_write', 'dom_set_text'].map(name => ({module: 'khan_host', name})),
  dom: {slots: ['khan-output']},
});
writeFileSync(join(out, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`);
console.log(`wrote ${join(out, 'dom.wasm')} and manifest.json`);
