import {spawn} from 'node:child_process';
import {appendFileSync, mkdtempSync, rmSync} from 'node:fs';
import {createServer} from 'node:net';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {launchArguments} from './engines.mjs';

/**
 * WebDriver BiDi transport for the hidden-tab drive (Firefox). Firefox is launched HEADED under xvfb with
 * `--remote-debugging-port=<free port>` (BiDi over a JSON WebSocket at /session); `browsingContext.create` of a second
 * `tab` brings it to the foreground, which hides the first tab. Commands used: session.new, browsingContext.create,
 * browsingContext.navigate, browsingContext.activate, script.evaluate.
 */
const freePort = () => new Promise((resolve, reject) => { const server = createServer(); server.once('error', reject); server.listen(0, '127.0.0.1', () => { const {port} = server.address(); server.close(() => resolve(port)); }); });

/**
 * `systemAccess` starts Firefox with `--remote-allow-system-access` and `MOZ_REMOTE_ALLOW_SYSTEM_ACCESS=1`, which lets WebDriver BiDi
 * address the browser's own chrome windows (`moz:scope: "chrome"`): `chromeScript` then runs a function body in the browser window,
 * where `gBrowser` and `Services` exist. That is how a tab is discarded and a memory-pressure notification delivered.
 */
export async function bidiTransport(engine, {prefs = {}, systemAccess = false} = {}) {
  const profile = mkdtempSync(join(tmpdir(), 'khan-hidden-'));
  const port = await freePort();
  const {flags, args} = launchArguments(engine, 'about:blank', profile, {headed: true, extra: [`--remote-debugging-port=${port}`, ...(systemAccess ? ['--remote-allow-system-access'] : [])]});
  // Extra about:config preferences (e.g. a storage quota cap) are appended to the profile's user.js before the browser starts.
  appendFileSync(join(profile, 'user.js'), '\n' + Object.entries(prefs).map(([name, value]) => `user_pref(${JSON.stringify(name)}, ${JSON.stringify(value)});`).join('\n') + '\n');
  const child = spawn('xvfb-run', ['-a', engine.path, ...flags, ...args], {stdio: ['ignore', 'pipe', 'pipe'], detached: true, env: systemAccess ? {...process.env, MOZ_REMOTE_ALLOW_SYSTEM_ACCESS: '1'} : process.env});
  let stderr = '';
  const collect = chunk => { stderr = (stderr + chunk).slice(-4000); };
  child.stderr.on('data', collect); child.stdout.on('data', collect);
  let exited;
  child.once('exit', (code, signal) => { exited = `exited ${code ?? signal}`; });
  let socket;
  const stop = () => { try { socket?.close(); } catch { /* closing */ } try { process.kill(-child.pid, 'SIGKILL'); } catch { /* already gone */ } rmSync(profile, {recursive: true, force: true}); };
  try {
    const deadline = Date.now() + 40000;
    for (;;) {
      if (exited) throw new Error(`Firefox ${exited} before BiDi opened; stderr tail: ${stderr.slice(-400)}`);
      if (Date.now() > deadline) throw new Error(`no BiDi WebSocket on 127.0.0.1:${port} within 40 s; stderr tail: ${stderr.slice(-400)}`);
      try {
        socket = new WebSocket(`ws://127.0.0.1:${port}/session`);
        await new Promise((resolve, reject) => { socket.addEventListener('open', resolve, {once: true}); socket.addEventListener('error', () => reject(new Error('refused')), {once: true}); });
        break;
      } catch { await new Promise(resolve => setTimeout(resolve, 500)); }
    }
    let nextId = 1; const pending = new Map();
    socket.addEventListener('message', ({data}) => {
      const message = JSON.parse(data);
      const entry = pending.get(message.id);
      if (!entry) return;
      pending.delete(message.id);
      if (message.type === 'error') entry.reject(new Error(`${entry.method}: ${message.error}: ${message.message}`)); else entry.resolve(message.result);
    });
    const send = (method, params = {}) => new Promise((resolve, reject) => {
      const id = nextId++;
      const timer = setTimeout(() => { pending.delete(id); reject(new Error(`${method} timed out after 90 s`)); }, 90000);
      pending.set(id, {method, resolve: value => { clearTimeout(timer); resolve(value); }, reject: error => { clearTimeout(timer); reject(error); }});
      socket.send(JSON.stringify({id, method, params}));
    });
    const session = await send('session.new', {capabilities: {}});
    let chromeContext;
    return {
      /** Chrome-privileged function body (only with `systemAccess`); `arguments` are JSON; the return value is JSON-serialised. */
      async chromeScript(source, args = []) {
        if (!systemAccess) throw new Error('chromeScript needs systemAccess');
        chromeContext ??= (await send('browsingContext.getTree', {'moz:scope': 'chrome'})).contexts[0].context;
        const result = await send('script.evaluate', {expression: `JSON.stringify((function () { ${source} }).apply(null, ${JSON.stringify(args)}))`, target: {context: chromeContext}, awaitPromise: false, 'moz:scope': 'chrome'});
        if (result.type === 'exception') throw new Error(`chrome script failed: ${result.exceptionDetails?.text}`);
        return JSON.parse(result.result.value);
      },
      family: 'bidi', product: `${session.capabilities?.browserName} ${session.capabilities?.browserVersion}`, flags,
      async open(url) {
        const {context} = await send('browsingContext.create', {type: 'tab', background: false});
        await send('browsingContext.navigate', {context, url, wait: 'complete'});
        return context;
      },
      activate: context => send('browsingContext.activate', {context}),
      send: (method, params) => send(method, params ?? {}),
      close: context => send('browsingContext.close', {context}),
      async evaluate(context, expression) {
        const result = await send('script.evaluate', {expression, target: {context}, awaitPromise: true, resultOwnership: 'none'});
        if (result.type === 'exception') throw new Error(`evaluate failed: ${result.exceptionDetails?.text}`);
        return result.result.value;
      },
      stop,
    };
  } catch (error) { stop(); throw error; }
}
