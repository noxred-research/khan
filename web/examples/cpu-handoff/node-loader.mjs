import {readFile, readdir} from 'node:fs/promises';
import {join} from 'node:path';
import {instantiateFeatureSet} from '../../wasm-features.mjs';
import {featureView, validateWebManifest, verifyWebAssets} from '../../web-manifest.mjs';
import {createWorkerScheduler} from '../../worker-runtime.mjs';

// Private Node example of the web-dist surface: validate `khan.web.json`, verify every asset (size, digest, byte-level
// feature inspection, memory ceiling, no unlisted file), select one module by executable probes, call it directly, then
// run the baseline in a Worker. Usage: node node-loader.mjs <web-dist directory>
// Build one with: khan build prog.kh --target wasm32-web --wasm-feature-sets -o <web-dist directory>
// Node is a V8 control, not a browser; it has no cross-origin isolation concept (reported as null).
const [directory] = process.argv.slice(2);
if (!directory) throw new Error('usage: node-loader.mjs <web-dist directory>');

const manifest = validateWebManifest(JSON.parse(await readFile(join(directory, 'khan.web.json'), 'utf8')));
const read = async path => new Uint8Array(await readFile(join(directory, path)));
const listFiles = async (at = '') => (await Promise.all((await readdir(join(directory, at), {withFileTypes: true}))
  .map(entry => (entry.isDirectory() ? listFiles(`${at}${entry.name}/`) : [`${at}${entry.name}`])))).flat();
await verifyWebAssets(manifest, read, {listFiles});

let output = '';
const {instance, selection} = await instantiateFeatureSet(featureView(manifest), async set => read(manifest._modules.get(set).file.path), {output: text => { output += text; }});
instance.call('main', []);
instance.dispose();
console.log(JSON.stringify({package: manifest.package.name, build_id: manifest.build.build_id.slice(0, 12), selected: selection.feature_set, rejected: selection.rejected, output}));

// The scalar baseline always runs in the Worker scheduler: the Worker protocol copies bytes and shares no memory.
// A web-dist loader resolves the Worker file through the manifest (loadWebPackage does this); here it is explicit.
const baseline = manifest._modules.get('mvp');
const worker = manifest.package.workers[0];
const scheduler = createWorkerScheduler({maxWorkers: 1, timeoutMs: 10000, workerUrl: new URL(`file://${join(directory, worker.file)}`)});
let workerOutput = '';
const task = scheduler.submit({manifest: baseline.abi, bytes: await read(baseline.file.path), name: 'main', output: text => { workerOutput += text; }});
console.log(JSON.stringify({worker: (await task.result).status, output: workerOutput}));
await scheduler.dispose();
