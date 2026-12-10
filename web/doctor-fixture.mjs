import {createServer} from 'node:http';
import {randomBytes} from 'node:crypto';
import {readFile} from 'node:fs/promises';
import {pathToFileURL} from 'node:url';

// Actual executable module: (module (func (export "answer") (result i32) i32.const 42)).
export const probeWasm = Uint8Array.from([
  0,97,115,109,1,0,0,0,1,5,1,96,0,1,127,3,2,1,0,7,10,1,6,
  97,110,115,119,101,114,0,0,10,6,1,4,0,65,42,11,
]);
export const doctorFixtureModes = Object.freeze(['isolated','plain','worker-denied','wasm-denied','worker-wasm-denied','bad-mime','embed-denied','cors-denied','worker-network-denied',
  'coep-credentialless','coep-unsafe-none','coop-popups','report-only-csp','worker-bad-mime','wasm-missing','wasm-mime-params',
  'nonce-strict-dynamic','trusted-types-required','trusted-types-policy','report-only-endpoint']);
const modes = doctorFixtureModes;
/** `{{nonce}}` and `{{report_uri}}` in a declared header value are filled per response; see khan/web/web-policy.mjs for the same placeholders. */
const newNonce = () => randomBytes(16).toString('base64');
export async function startDoctorFixture({mode = 'isolated',port = 0} = {}) {
  if (!modes.includes(mode) || !Number.isInteger(port) || port < 0 || port > 65535) throw new Error('invalid fixture mode or port');
  const worker = await readFile(new URL('./doctor-worker.mjs',import.meta.url));
  const scriptSource = workerRealm => mode === 'nonce-strict-dynamic' && !workerRealm ? "'nonce-{{nonce}}' 'strict-dynamic' 'wasm-unsafe-eval'"
    : `'self'${mode === 'wasm-denied' || (workerRealm && mode === 'worker-wasm-denied') ? '' : " 'wasm-unsafe-eval'"}`;
  const trustedTypes = mode === 'trusted-types-required' ? "; require-trusted-types-for 'script'; trusted-types 'none'"
    : mode === 'trusted-types-policy' ? "; require-trusted-types-for 'script'; trusted-types khan-doctor-probe" : '';
  const policy = workerRealm => `default-src 'none'; script-src ${scriptSource(workerRealm)}; worker-src ${mode === 'worker-denied' ? "'none'" : "'self'"}; connect-src http://127.0.0.1:*${mode === 'worker-network-denied' ? ' http://127.0.0.2:*' : ''}; frame-src 'self'; frame-ancestors ${mode === 'embed-denied' ? "'none'" : "'self'"}${workerRealm ? '' : trustedTypes}`;
  // Header-only modes: the diagnostic must report actual browser isolation separately from these headers.
  const coop = mode === 'plain' ? null : mode === 'coop-popups' ? 'same-origin-allow-popups' : 'same-origin';
  const coep = mode === 'plain' ? null : mode === 'coep-credentialless' ? 'credentialless' : mode === 'coep-unsafe-none' ? 'unsafe-none' : 'require-corp';
  const common = {'x-content-type-options':'nosniff','cross-origin-resource-policy':'cross-origin','permissions-policy':'cross-origin-isolated=(self)',
    ...(coop ? {'cross-origin-opener-policy':coop} : {}),...(coep ? {'cross-origin-embedder-policy':coep} : {})};
  // A Report-Only policy is observable but never enforced; it must not be counted as a denial.
  const rootExtras = mode === 'report-only-csp' ? {'content-security-policy-report-only':"worker-src 'none'"}
    : mode === 'report-only-endpoint' ? {'content-security-policy-report-only':"worker-src 'none'; report-uri {{report_uri}}"} : {};
  /** The policy this fixture serves, as the header sets a fixture file declares (templates, not served values): document (`/`), Worker script and Wasm asset responses. */
  const declaredPolicy = () => ({id:`doctor-fixture-${mode}`,scenario:'compute',serving:{dist_origin:'same',media_types:{}},headers:{
    document:{...common,'content-security-policy':policy(false),...rootExtras},worker:{...common,'content-security-policy':policy(true)},assets:{...common,'content-security-policy':policy(false)}}});
  const fill = (headers,substitutions) => Object.fromEntries(Object.entries(headers).map(([name,value]) => [name,value.replaceAll('{{nonce}}',substitutions.nonce).replaceAll('{{report_uri}}',substitutions.reportUri)]));
  const cspReports = [];
  let trapRequests = 0;
  const trap = createServer((_request,response) => {
    trapRequests++;
    response.setHeader('Cross-Origin-Resource-Policy','cross-origin');
    response.setHeader('Cache-Control','no-store');
    response.end('network boundary escaped');
  });
  const server = createServer((request,response) => {
    const pathname = new URL(request.url,'http://127.0.0.1').pathname;
    if (pathname === '/csp-report') {
      const chunks = []; request.on('data',chunk => chunks.length < 32 && chunks.push(chunk));
      request.on('end',() => {
        let body; try {body = JSON.parse(Buffer.concat(chunks).toString('utf8'))?.['csp-report'];} catch {body = undefined;}
        cspReports.push({disposition:String(body?.disposition ?? ''),directive:String(body?.['effective-directive'] ?? body?.['violated-directive'] ?? '').split(' ')[0]});
        response.statusCode = 204; response.end();
      });
      return;
    }
    const substitutions = {nonce:newNonce(),reportUri:`${url}csp-report`};
    response.setHeader('Cache-Control','no-store');
    const declared = declaredPolicy().headers;
    const kind = pathname === '/doctor-worker.mjs' ? 'worker' : pathname === '/doctor-probe.wasm' ? 'assets' : 'document';
    const set = kind === 'document' && pathname !== '/' ? {'content-security-policy':declared.document['content-security-policy'],...common} : declared[kind];
    for (const [name,value] of Object.entries(fill(set,substitutions))) response.setHeader(name,value);
    if (pathname === '/') {
      response.setHeader('Content-Type','text/html');
      response.end(`<!doctype html><title>Khan synthetic deployment probe</title>${mode === 'nonce-strict-dynamic' ? `<script nonce="${substitutions.nonce}">document.documentElement.dataset.nonced = 'ran';</script>` : ''}`);
    } else if (pathname === '/doctor-probe.wasm' && mode === 'wasm-missing') {
      response.statusCode = 404; response.end('synthetic missing Wasm');
    } else if (pathname === '/doctor-probe.wasm') {
      response.setHeader('Content-Type',mode === 'bad-mime' ? 'application/octet-stream' : mode === 'wasm-mime-params' ? 'application/wasm; charset=binary' : 'application/wasm'); response.end(probeWasm);
    } else if (pathname === '/doctor-worker.mjs') {
      response.setHeader('Content-Type',mode === 'worker-bad-mime' ? 'text/plain' : 'text/javascript');
      if (mode === 'worker-network-denied') {
        // CSP permits this synthetic destination. Only the launcher's network
        // boundary can prevent the request reaching the loopback trap server.
        const target = `http://127.0.0.2:${trap.address().port}/worker-egress-trap`;
        // Install the message handler synchronously. Top-level await would let
        // an early host message arrive before the probe protocol is ready.
        response.end(`${worker}\nconst executeProbe = self.onmessage;\nself.onmessage = async event => {\n  try { await fetch(${JSON.stringify(target)}, {mode:'no-cors',credentials:'omit',signal:AbortSignal.timeout(750)}); }\n  catch (error) { if (!(error instanceof TypeError) && error.name !== 'TimeoutError') throw error; }\n  await executeProbe(event);\n};\n`);
      } else response.end(worker);
    } else if (pathname === '/embed' || pathname === '/sandbox') {
      response.setHeader('Content-Type','text/html');
      response.end(`<!doctype html><title>Doctor embedding fixture</title><iframe ${pathname === '/sandbox' ? 'sandbox="allow-scripts"' : ''} src="/"></iframe>`);
    } else if (pathname === '/empty-embed') {
      response.setHeader('Content-Type','text/html'); response.end('<!doctype html><title>Khan synthetic deployment probe</title>');
    } else {response.statusCode = 404; response.end('not found');}
  });
  const cors = createServer((_request,response) => {
    response.setHeader('Cache-Control','no-store');
    response.setHeader('Cross-Origin-Resource-Policy','cross-origin');
    if (mode !== 'cors-denied') response.setHeader('Access-Control-Allow-Origin','*');
    response.setHeader('Content-Type','text/plain'); response.end('synthetic CORS probe');
  });
  const listen = (server,port,host = '127.0.0.1') => new Promise((resolve,reject) => {server.once('error',reject); server.listen(port,host,resolve);});
  const close = server => new Promise(resolve => {server.close(resolve); server.closeAllConnections();});
  try {
    await listen(server,port); await listen(cors,0);
    if (mode === 'worker-network-denied') await listen(trap,0,'127.0.0.2');
  } catch (error) {await Promise.all([close(server),close(cors),close(trap)]); throw error;}
  const url = `http://127.0.0.1:${server.address().port}/`;
  return {url,embedUrl:`${url}embed`,sandboxUrl:`${url}sandbox`,corsUrl:`http://127.0.0.1:${cors.address().port}/`,declaredPolicy,
    cspReports:() => cspReports.slice(),
    networkTrapRequests:() => trapRequests,
    networkTrapUrl:mode === 'worker-network-denied' ? `http://127.0.0.2:${trap.address().port}/worker-egress-trap` : null,
    close:() => Promise.all([close(server),close(cors),close(trap)])};
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2); const config = {};
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--mode' && args[i + 1]) config.mode = args[++i];
    else if (args[i] === '--port' && args[i + 1]) config.port = Number(args[++i]);
    else throw new Error(`usage: node khan/web/doctor-fixture.mjs [--mode ${modes.join('|')}] [--port 0..65535]`);
  }
  const fixture = await startDoctorFixture(config);
  const {close,...urls} = fixture;
  process.stdout.write(`${JSON.stringify({mode:config.mode ?? 'isolated',...urls})}\n`);
  for (const signal of ['SIGINT','SIGTERM']) process.once(signal,() => {void close();});
}
