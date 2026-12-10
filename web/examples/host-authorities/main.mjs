import {runInHostWorker} from '../../host-bridge.mjs';

// Serve khan/web with the directory written by build-example.mjs beside this page as ./bundle/.
const $ = id => document.getElementById(id);
$('run').addEventListener('click', async () => {
  $('khan-console').textContent = '';
  try {
    const manifest = await (await fetch('./bundle/manifest.json')).json();
    const bytes = new Uint8Array(await (await fetch('./bundle/dom.wasm')).arrayBuffer());
    await runInHostWorker({
      manifest, bytes, input: $('text').value, platform: 'browser',
      hooks: {
        console: line => { $('khan-console').textContent += `${line}\n`; },
        dom: (slot, value) => { $(slot).textContent = value; },
      },
    });
  } catch (error) {
    $('khan-console').textContent = `refused: ${error.message}`;
  }
});
