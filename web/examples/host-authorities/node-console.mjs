import {readFile} from 'node:fs/promises';
import {runInHostWorker} from '../../host-bridge.mjs';

// Console example: run the example module in a Worker and print its console authority output.
// Usage: node node-console.mjs <directory written by build-example.mjs> [text]
const [directory = '.', text = 'hello from the host example'] = process.argv.slice(2);
const manifest = JSON.parse(await readFile(`${directory}/manifest.json`, 'utf8'));
const bytes = new Uint8Array(await readFile(`${directory}/dom.wasm`));
await runInHostWorker({
  manifest, bytes, input: text, platform: 'node',
  hooks: {
    console: line => console.log(`[khan console] ${line}`),
    // Node has no DOM: dom.text writes arrive here, already restricted to the declared slots.
    dom: (slot, value) => console.log(`[khan dom ${slot}] ${value}`),
  },
});
