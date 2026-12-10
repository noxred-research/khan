// Node environment for the P012-T06 promotion protocol. Node 24 exposes no WebGPU, which the probe records.
import {readFile, writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {createWriteStream} from 'node:fs';
import {loadCorpus, runProtocol} from './promotion-runner.mjs';

const [artifacts, protocolPath, output] = process.argv.slice(2);
if (!artifacts || !protocolPath || !output) throw new Error('usage: promotion-node.mjs <artifact-dir> <protocol.json> <new-raw.jsonl>');
const protocol = JSON.parse(await readFile(protocolPath, 'utf8'));
const corpus = await loadCorpus(async name => new Uint8Array(await readFile(join(artifacts, name))));
const stream = createWriteStream(output, {flags: 'wx'});
let rows = 0;
await runProtocol(corpus, protocol.environments['node'], {
  gpu: globalThis.navigator?.gpu,
  emit: row => { stream.write(JSON.stringify({sequence: rows++, ...row}) + '\n'); },
});
await new Promise(resolve => stream.end(resolve));
console.log(JSON.stringify({rows}));
