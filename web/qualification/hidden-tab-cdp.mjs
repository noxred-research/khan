import {spawn} from 'node:child_process';
import {mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {launchArguments} from './engines.mjs';

/**
 * Chrome DevTools Protocol transport for the hidden-tab drive (Chromium family: Chrome, Edge, Playwright Chromium).
 * The engine is launched HEADED under xvfb so tab visibility is real, with its own remote-debugging port on 127.0.0.1;
 * the DevTools WebSocket URL is read from the browser's own `DevTools listening on` stderr line. A second target is
 * opened and activated (`Target.activateTarget`), which makes the first tab report `document.visibilityState === 'hidden'`.
 */
export async function cdpTransport(engine, {extra = []} = {}) {
  const profile = mkdtempSync(join(tmpdir(), 'khan-hidden-'));
  const {flags, args} = launchArguments(engine, 'about:blank', profile, {headed: true, extra: ['--remote-debugging-port=0', '--remote-debugging-address=127.0.0.1', ...extra]});
  const child = spawn('xvfb-run', ['-a', engine.path, ...flags, ...args], {stdio: ['ignore', 'pipe', 'pipe'], detached: true});
  let stderr = '';
  let socket;
  const stop = () => { try { socket?.close(); } catch { /* closing */ } try { process.kill(-child.pid, 'SIGKILL'); } catch { /* already gone */ } rmSync(profile, {recursive: true, force: true}); };
  try {
    const endpoint = await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`no DevTools endpoint within 30 s; stderr tail: ${stderr.slice(-300)}`)), 30000);
      // xvfb-run merges the browser's stderr into its stdout, so both pipes are read.
      const collect = chunk => { stderr = (stderr + chunk).slice(-4000); const match = /DevTools listening on (ws:\/\/127\.0\.0\.1:\d+\/devtools\/browser\/[\w-]+)/.exec(stderr); if (match) { clearTimeout(timer); resolve(match[1]); } };
      child.stderr.on('data', collect); child.stdout.on('data', collect);
      child.once('exit', (code, signal) => { clearTimeout(timer); reject(new Error(`browser exited before DevTools opened (${code ?? signal}); stderr tail: ${stderr.slice(-300)}`)); });
      child.once('error', error => { clearTimeout(timer); reject(error); });
    });
    socket = new WebSocket(endpoint);
    await new Promise((resolve, reject) => { socket.addEventListener('open', resolve, {once: true}); socket.addEventListener('error', () => reject(new Error('DevTools WebSocket failed to open')), {once: true}); });
    let nextId = 1; const pending = new Map();
    socket.addEventListener('message', ({data}) => {
      const message = JSON.parse(data);
      const entry = pending.get(message.id);
      if (entry) { pending.delete(message.id); if (message.error) entry.reject(new Error(`${entry.method}: ${message.error.message}`)); else entry.resolve(message.result); }
    });
    const send = (method, params = {}, sessionId) => new Promise((resolve, reject) => {
      const id = nextId++;
      const timer = setTimeout(() => { pending.delete(id); reject(new Error(`${method} timed out after 90 s`)); }, 90000);
      pending.set(id, {method, resolve: value => { clearTimeout(timer); resolve(value); }, reject: error => { clearTimeout(timer); reject(error); }});
      socket.send(JSON.stringify({id, method, params, ...(sessionId ? {sessionId} : {})}));
    });
    const version = await send('Browser.getVersion');
    const sessions = new Map();
    return {
      family: 'cdp', product: version.product, flags,
      async open(url) {
        const {targetId} = await send('Target.createTarget', {url, background: false});
        const {sessionId} = await send('Target.attachToTarget', {targetId, flatten: true});
        sessions.set(targetId, sessionId);
        return targetId;
      },
      /** Attach to a page target that already exists (for example a tab the browser reloaded after a discard). */
      async adopt(targetId) {
        if (!sessions.has(targetId)) sessions.set(targetId, (await send('Target.attachToTarget', {targetId, flatten: true})).sessionId);
        return targetId;
      },
      activate: targetId => send('Target.activateTarget', {targetId}),
      /** Raw protocol command: at browser level, or in the session of `targetId` (Page.*, Memory.*, Performance.*). */
      send: (method, params, targetId) => send(method, params ?? {}, targetId === undefined ? undefined : sessions.get(targetId)),
      async close(targetId) { await send('Target.closeTarget', {targetId}); sessions.delete(targetId); },
      async evaluate(targetId, expression) {
        const result = await send('Runtime.evaluate', {expression, awaitPromise: true, returnByValue: true}, sessions.get(targetId));
        if (result.exceptionDetails) throw new Error(`evaluate failed: ${result.exceptionDetails.exception?.description ?? result.exceptionDetails.text}`);
        return result.result.value;
      },
      stop,
    };
  } catch (error) { stop(); throw error; }
}
