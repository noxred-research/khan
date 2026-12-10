import {probeHost} from '../../wasm-features.mjs';

// Private scalar-fallback demo for the web-dist feature sets. It needs a web-dist written by
//   khan build prog.kh --target wasm32-web --wasm-feature-sets -o bundle
// served beside this page as ./bundle/ (see docs/spec/browser-cpu-handoff.md). The page imports the content-hashed
// loader through the manifest and gives it an explicit baseUrl. Selection comes only from executable probes of this
// engine. "Force scalar" is an explicit, labelled test mode that replaces the probes with a host that lacks every
// optional feature; it is not a user setting and is never persisted.
const FORCED_SCALAR_HOST = Object.freeze({
  webAssembly: Object.freeze({validate: () => false, Memory: class { constructor() { throw new TypeError('forced test mode'); } }}),
  crossOriginIsolated: false,
});
const base = new URL('./bundle/', import.meta.url);

const $ = id => document.getElementById(id);

async function run(host, label) {
  const manifest = await (await fetch(new URL('khan.web.json', base))).json();
  const {loadWebPackage} = await import(new URL(manifest.package.loader, base).href);
  const lines = [];
  const loaded = await loadWebPackage({baseUrl: base.href, host, output: text => lines.push(text)});
  const args = $('call').value.split(',').map(value => BigInt(value.trim()));
  const sum = loaded.instance.call('add', args);
  loaded.instance.dispose();
  $('result').textContent = JSON.stringify({
    mode: label, package: loaded.package.name, build_id: loaded.package.build_id.slice(0, 12), selected: loaded.selection.feature_set,
    rejected: loaded.selection.rejected, probes: loaded.selection.probes, add: String(sum),
  }, null, 2);
  $('banner').hidden = label !== 'forced-scalar-test-mode';
}

$('real').addEventListener('click', () => run({}, 'real-probes').catch(showError));
$('forced').addEventListener('click', () => run(FORCED_SCALAR_HOST, 'forced-scalar-test-mode').catch(showError));
function showError(error) {
  $('result').textContent = `refused: ${error.message}`;
}
$('probes').textContent = JSON.stringify(probeHost(), null, 2);
