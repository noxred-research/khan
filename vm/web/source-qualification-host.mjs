// Node-side harness library for the browser-local source compiler offline matrix (P012-T03): artifact plan, loopback server with a
// network witness that replaces it after the verified preload, /proc process-tree memory observation and a minimal engine launcher.
// It qualifies nothing: it only observes and reports what the real engines did, and records every unavailable observation.
import { createHash } from 'node:crypto';
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, readdirSync, readlinkSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import { arch, cpus, homedir, loadavg, release, tmpdir, totalmem } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';

export const khanRoot = resolve(fileURLToPath(new URL('../../', import.meta.url)));
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
export const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const TYPES = { '.mjs': 'text/javascript', '.html': 'text/html', '.json': 'application/json', '.wasm': 'application/wasm' };

/** Artifacts and pins, read from the shipped manifests and re-hashed here; a manifest that disagrees with the bytes is refused. */
export function buildPlan({ delivery = 'identity', rounds = 20, idleMs = 3000, settleMs = 3000, preSealSettleMs = 4000, nonce = createHash('sha256').update(String(Math.random())).digest('hex').slice(0, 16) } = {}) {
  if (!['identity', 'gzip'].includes(delivery)) throw new Error('delivery must be identity or gzip');
  const compilerRoot = join(khanRoot, 'browser-compiler'), vmRoot = join(khanRoot, 'vm');
  const compilerManifest = JSON.parse(readFileSync(join(compilerRoot, 'target/khan-source-common32-v1.json')));
  const vmManifest = JSON.parse(readFileSync(join(vmRoot, 'target/common32-wasm-v1.json')));
  const compilerBytes = readFileSync(join(compilerRoot, compilerManifest.artifact)), vmBytes = readFileSync(join(vmRoot, vmManifest.artifact));
  if (sha256(compilerBytes) !== compilerManifest.module_sha256) throw new Error('compiler artifact does not match its manifest');
  if (sha256(vmBytes) !== vmManifest.module_sha256) throw new Error('VM artifact does not match its manifest');
  const compilerGzip = readFileSync(join(compilerRoot, compilerManifest.gzip_artifact));
  if (sha256(compilerGzip) !== compilerManifest.gzip_sha256) throw new Error('compiler gzip artifact does not match its manifest');
  const vmGzip = gzipSync(vmBytes, { level: 9 });
  const compilerUrl = `/browser-compiler/${compilerManifest.artifact}`, vmUrl = `/vm/${vmManifest.artifact}`, corpusUrl = '/vm/web/source-qualification-corpus.json';
  const corpusBytes = readFileSync(join(vmRoot, 'web/source-qualification-corpus.json'));
  return {
    nonce, delivery, rounds, idleMs, settleMs, preSealSettleMs,
    compiler: { url: compilerUrl, sha256: compilerManifest.module_sha256, producerSha256: compilerManifest.producer_sha256, rawBytes: compilerBytes.length, gzipBytes: compilerGzip.length, gzipSha256: sha256(compilerGzip),
      memoryMaximumBytes: compilerManifest.memory_max_pages * 65_536 },
    vm: { url: vmUrl, sha256: vmManifest.module_sha256, rawBytes: vmBytes.length, gzipBytes: vmGzip.length, gzipSha256: sha256(vmGzip) },
    corpus: { url: corpusUrl, sha256: sha256(corpusBytes), bytes: corpusBytes.length },
    // Delivered bodies: gzip delivery sends the pinned compressed artifact with Content-Encoding, so the page still verifies decoded bytes.
    files: new Map([
      [compilerUrl, { body: delivery === 'gzip' ? compilerGzip : compilerBytes, type: TYPES['.wasm'], encoding: delivery === 'gzip' ? 'gzip' : null }],
      [vmUrl, { body: delivery === 'gzip' ? vmGzip : vmBytes, type: TYPES['.wasm'], encoding: delivery === 'gzip' ? 'gzip' : null }],
      [corpusUrl, { body: corpusBytes, type: TYPES['.json'], encoding: null }],
    ]),
  };
}
export const publicPlan = plan => { const { files, ...rest } = plan; return rest; };

const lineOf = text => text.split('\r\n', 1)[0].slice(0, 200);

/**
 * Loopback origin. Before `seal()` it serves the page, ES modules next to it (`/vm/web/*.mjs`) and the planned artifacts.
 * `seal()` closes the listener and every connection, then rebinds the same port to a witness that refuses everything and
 * records each connection attempt, except the page's final report POST. A browser cannot reach anything after that.
 */
export async function startOrigin(plan, { isolated = true, onReady } = {}) {
  const log = [], witness = { control: [], other: [], bare: [], reports: 0 };
  let report, resolveReport; const reported = new Promise(resolve => { resolveReport = resolve; });
  let sealed = false, port = 0, witnessServer = null;
  const headers = extra => ({ 'cache-control': 'no-store', ...(isolated ? { 'cross-origin-opener-policy': 'same-origin', 'cross-origin-embedder-policy': 'require-corp' } : {}), ...extra });
  const server = http.createServer(async (request, response) => {
    const url = new URL(request.url, 'http://127.0.0.1');
    const entry = { t: Date.now(), method: request.method, path: url.pathname, bytes: 0 };
    log.push(entry);
    const send = (status, body, extra = {}) => { const buffer = Buffer.from(body); entry.bytes = buffer.length; entry.status = status; response.writeHead(status, headers({ 'content-length': buffer.length, ...extra })); response.end(buffer); };
    if (request.method === 'POST') {
      const chunks = []; for await (const chunk of request) chunks.push(chunk);
      const body = Buffer.concat(chunks);
      if (url.pathname === '/__report') { response.writeHead(204, headers()); response.end(); report = JSON.parse(body); resolveReport(report); return; }
      if (url.pathname === '/__ready') {
        response.writeHead(204, headers()); response.end(() => { onReady?.(JSON.parse(body)); });
        return;
      }
      send(404, 'not found'); return;
    }
    if (url.pathname === '/__plan.json') { send(200, JSON.stringify(publicPlan(plan)), { 'content-type': TYPES['.json'] }); return; }
    if (url.pathname.startsWith('/__control/')) { send(200, 'network still present', { 'content-type': 'text/plain' }); return; }
    if (url.pathname === '/vm/web/source-qualification-page.html' || /^\/vm\/web\/[A-Za-z0-9_.-]+\.mjs$/.test(url.pathname)) {
      const file = join(khanRoot, url.pathname.slice(1));
      if (existsSync(file)) { send(200, readFileSync(file), { 'content-type': TYPES[url.pathname.slice(url.pathname.lastIndexOf('.'))] }); return; }
    }
    // The measured pages may import only the loader/contract modules that sit next to them.
    const planned = plan.files.get(url.pathname);
    if (planned) { send(200, planned.body, { 'content-type': planned.type, ...(planned.encoding ? { 'content-encoding': planned.encoding } : {}) }); return; }
    send(404, 'not found');
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  port = server.address().port;

  function witnessConnection(socket) {
    const opened = Date.now(); let received = '', handled = false, bodyChunks = [], need = null, headerEnd = -1;
    const finish = () => { if (!handled) { handled = true; witness.bare.push({ t: opened }); } };
    socket.on('error', () => {});
    socket.on('close', () => { if (!handled && !received) finish(); });
    socket.on('data', chunk => {
      if (handled && need === null) return;
      if (need === null) {
        received += chunk.toString('latin1');
        headerEnd = received.indexOf('\r\n\r\n');
        if (headerEnd < 0 && received.length < 8192) return;
        handled = true;
        const line = lineOf(received), entry = { t: Date.now(), line };
        if (/^POST \/__report /.test(line)) {
          need = Number(/content-length: *(\d+)/i.exec(received)?.[1] ?? 0);
          bodyChunks = [Buffer.from(received.slice(headerEnd + 4), 'latin1')];
        } else {
          (/ \/__control\//.test(line) ? witness.control : witness.other).push(entry);
          socket.destroy(); return;
        }
      } else bodyChunks.push(chunk);
      if (need !== null && Buffer.concat(bodyChunks).length >= need) {
        witness.reports++;
        socket.end('HTTP/1.1 204 No Content\r\nConnection: close\r\ncache-control: no-store\r\n\r\n');
        try { report = JSON.parse(Buffer.concat(bodyChunks).toString('utf8')); resolveReport(report); } catch (error) { resolveReport({ error: `report decode: ${error.message}` }); }
        need = null;
      }
    });
  }
  return {
    port, url: `http://127.0.0.1:${port}/vm/web/source-qualification-page.html`, log, witness, reported,
    get sealed() { return sealed; },
    async seal() {
      if (sealed) return;
      sealed = true;
      server.closeAllConnections();
      await new Promise(resolve => server.close(resolve));
      // Rebind the same port to the witness; retry because the kernel may need a moment to release the listener.
      for (let attempt = 0; ; attempt++) {
        witnessServer = net.createServer(witnessConnection);
        try { await new Promise((resolve, reject) => { witnessServer.once('error', reject); witnessServer.listen(port, '127.0.0.1', resolve); }); break; }
        catch (error) { if (attempt >= 50) throw error; await sleep(20); }
      }
    },
    async close() {
      if (!sealed) { server.closeAllConnections(); server.close(); }
      if (witnessServer) { await new Promise(resolve => witnessServer.close(resolve)); }
    },
  };
}

// ---- /proc process-tree memory observation ------------------------------------------------------------------------------

function parseStat(pid) {
  try {
    const text = readFileSync(`/proc/${pid}/stat`, 'latin1');
    const open = text.indexOf('('), close = text.lastIndexOf(')');
    const rest = text.slice(close + 2).split(' ');
    return { pid, comm: text.slice(open + 1, close), ppid: Number(rest[1]), pgrp: Number(rest[2]) };
  } catch { return null; }
}
// Chromium rewrites its argv with spaces for child processes, Gecko keeps NULs; both separators are accepted.
function cmdlineOf(pid) { try { return readFileSync(`/proc/${pid}/cmdline`, 'latin1').split(/[\0 ]+/).filter(Boolean); } catch { return []; } }
const kb = (text, key) => { const m = new RegExp(`^${key}:\\s+(\\d+) kB`, 'm').exec(text); return m ? Number(m[1]) : null; };
/** Memory of one process, kB, or `{error}`. RSS counts shared pages in every process mapping them; PSS divides them fairly. */
export function readProcessMemory(pid) {
  let status, rollup = null, rollupError = null;
  try { status = readFileSync(`/proc/${pid}/status`, 'latin1'); } catch (error) { return { error: `status: ${error.code ?? error.message}` }; }
  try { rollup = readFileSync(`/proc/${pid}/smaps_rollup`, 'latin1'); } catch (error) { rollupError = `smaps_rollup: ${error.code ?? error.message}`; }
  return { rssKb: kb(status, 'VmRSS'), hwmKb: kb(status, 'VmHWM'), rssAnonKb: kb(status, 'RssAnon'), rssFileKb: kb(status, 'RssFile'), rssShmemKb: kb(status, 'RssShmem'),
    pssKb: rollup ? kb(rollup, 'Pss') : null, pssAnonKb: rollup ? kb(rollup, 'Pss_Anon') : null, privateDirtyKb: rollup ? kb(rollup, 'Private_Dirty') : null, swapPssKb: rollup ? kb(rollup, 'SwapPss') : null, ...(rollupError ? { pssUnavailable: rollupError } : {}) };
}
/** Role label from the command line: Chromium `--type=`, Gecko `-contentproc ... <type>`, otherwise the executable name. */
export function roleOf(stat, args) {
  const type = args.find(a => a.startsWith('--type='));
  if (type) return type.slice(7);
  if (args.includes('-contentproc')) return `gecko-${args.at(-1)}`;
  if (/^WebKit/.test(stat.comm)) return stat.comm;
  return args.length ? 'main' : stat.comm;
}
export function scanProcesses() {
  const all = new Map();
  for (const name of readdirSync('/proc')) { if (!/^\d+$/.test(name)) continue; const stat = parseStat(Number(name)); if (stat) all.set(stat.pid, stat); }
  return all;
}
export function descendants(all, root) {
  const children = new Map();
  for (const stat of all.values()) { if (!children.has(stat.ppid)) children.set(stat.ppid, []); children.get(stat.ppid).push(stat.pid); }
  const out = [], stack = [root];
  while (stack.length) { const pid = stack.pop(); if (all.has(pid)) out.push(pid); stack.push(...(children.get(pid) ?? [])); }
  return out;
}
/** The pid of the engine itself inside a wrapper (xvfb-run): first descendant whose executable is the engine binary. */
export function findEngineRoot(rootPid, executable) {
  const all = scanProcesses(), real = (() => { try { return realpathSync(executable); } catch { return executable; } })();
  for (const pid of descendants(all, rootPid)) {
    let exe = ''; try { exe = readlinkSync(`/proc/${pid}/exe`); } catch { /* exited or protected */ }
    const args = cmdlineOf(pid);
    if (exe === real || exe === executable || args[0] === executable || args[0] === real) return pid;
  }
  return null;
}

export class MemorySampler {
  constructor(getRoot, intervalMs = 100) { this.getRoot = getRoot; this.intervalMs = intervalMs; this.samples = []; this.errors = new Set(); this.running = false; this.tree = []; this.treeAt = 0; }
  snapshot() {
    const now = Date.now(), root = this.getRoot();
    if (!root) return null;
    if (now - this.treeAt > 400 || !this.tree.length) {
      const all = scanProcesses();
      this.tree = descendants(all, root).map(pid => { const stat = all.get(pid); return { pid, role: roleOf(stat, cmdlineOf(pid)) }; });
      this.treeAt = now;
    }
    const procs = [];
    for (const { pid, role } of this.tree) {
      const m = readProcessMemory(pid);
      if (m.error) { if (!/ENOENT|ESRCH$/.test(m.error)) this.errors.add(m.error); continue; } // ENOENT/ESRCH: the process exited between scan and read
      if (m.pssUnavailable) this.errors.add(m.pssUnavailable);
      procs.push({ pid, role, ...m });
    }
    const sum = key => procs.every(p => p[key] !== null && p[key] !== undefined) && procs.length ? procs.reduce((n, p) => n + p[key], 0) : null;
    return { t: now, rssKb: sum('rssKb'), pssKb: sum('pssKb'), procs };
  }
  start() { this.running = true; this.loop = (async () => { while (this.running) { const s = this.snapshot(); if (s) this.samples.push(s); await sleep(this.intervalMs); } })(); }
  async stop() { this.running = false; await this.loop; }
}

const median = values => { const v = values.filter(x => x !== null && x !== undefined).sort((a, b) => a - b); return v.length ? v[Math.floor((v.length - 1) / 2)] : null; };
const bounds = values => { const v = values.filter(x => x !== null && x !== undefined); return v.length ? { min: Math.min(...v), max: Math.max(...v) } : null; };
const within = (samples, a, b) => samples.filter(s => s.t >= a && s.t <= b);
const nearest = (samples, t) => samples.reduce((best, s) => (best === null || Math.abs(s.t - t) < Math.abs(best.t - t) ? s : best), null);
const byRole = sample => { const roles = {}; for (const p of sample.procs) { const r = roles[p.role] ??= { processes: 0, rssKb: 0, pssKb: 0, hwmKb: 0 }; r.processes++; r.rssKb += p.rssKb ?? 0; r.pssKb += p.pssKb ?? 0; r.hwmKb = Math.max(r.hwmKb, p.hwmKb ?? 0); } return roles; };

/**
 * Align the harness's samples with the page's epoch phases. All numbers are kB from /proc and are totals over the engine's process
 * tree (never the Xvfb server). `idle` is a sealed no-work control; the window is the offline compile+run corpus; only a window
 * excess clearly above the idle spread is attributable to the workload.
 */
export function analyzeMemory(samples, errors, phases, marks) {
  if (!samples.length) return { status: 'unavailable', reason: errors.size ? [...errors].join('; ') : 'no engine process found to sample' };
  const at = (label, t) => { const s = nearest(samples, t); return s ? { label, atEpochMs: t, sampleEpochMs: s.t, rssKb: s.rssKb, pssKb: s.pssKb, processes: s.procs.length, byRole: byRole(s) } : null; };
  const idle = within(samples, phases.idleStartEpochMs, phases.idleEndEpochMs), win = within(samples, phases.windowStartEpochMs, phases.windowEndEpochMs);
  const negatives = within(samples, phases.negativesStartEpochMs, phases.negativesEndEpochMs), settled = within(samples, phases.settledEpochMs - 1000, phases.settledEpochMs);
  const idleRss = median(idle.map(s => s.rssKb)), idlePss = median(idle.map(s => s.pssKb));
  const peak = (list, key) => list.reduce((best, s) => (s[key] !== null && (best === null || s[key] > best) ? s[key] : best), null);
  const processIds = new Set(samples.flatMap(s => s.procs.map(p => p.pid)));
  const perProcess = [...processIds].map(pid => {
    const row = list => list.flatMap(s => s.procs.filter(p => p.pid === pid));
    const w = row(win), i = row(idle), role = (w[0] ?? i[0] ?? samples.flatMap(s => s.procs).find(p => p.pid === pid)).role;
    const idleMedian = median(i.map(p => p.pssKb)), windowPeak = w.reduce((m, p) => (p.pssKb !== null && p.pssKb > m ? p.pssKb : m), -1);
    const idleBounds = bounds(i.map(p => p.pssKb)), idleSpread = idleBounds ? idleBounds.max - idleBounds.min : null;
    const excess = windowPeak >= 0 && idleMedian !== null ? windowPeak - idleMedian : null;
    return { pid, role, idlePssMedianKb: idleMedian, idlePssSpreadKb: idleSpread, windowPeakPssKb: windowPeak >= 0 ? windowPeak : null, windowPeakExcessPssKb: excess,
      // Attributable only when the excess clears the process's own sealed-idle movement by a factor of two; otherwise it is noise or GC drift.
      excessExceedsTwiceIdleSpread: excess !== null && idleSpread !== null ? excess > 2 * idleSpread && excess > 0 : null,
      hwmAtIdleEndKb: i.at(-1)?.hwmKb ?? null, hwmAtWindowEndKb: w.at(-1)?.hwmKb ?? null };
  }).filter(p => p.windowPeakPssKb !== null).sort((a, b) => (b.windowPeakExcessPssKb ?? -1e9) - (a.windowPeakExcessPssKb ?? -1e9));
  return {
    status: 'observed', method: '/proc/<pid>/status VmRSS+VmHWM and /proc/<pid>/smaps_rollup Pss, summed over the engine process tree, sampled every 100 ms by the harness',
    intervalMs: 100, sampleCount: samples.length, firstSampleEpochMs: samples[0].t, lastSampleEpochMs: samples.at(-1).t, unavailable: [...errors],
    atPageStart: at('page-start', marks.pageStartEpochMs), atWorkerReady: at('worker-ready', phases.preloadedEpochMs), atPreloaded: at('preloaded', marks.readyPostEpochMs), atSealed: at('sealed', phases.sealedEpochMs), atIdleStart: at('idle-start', phases.idleStartEpochMs), atIdleEnd: at('idle-end', phases.idleEndEpochMs),
    atWindowEnd: at('window-end', phases.windowEndEpochMs), atNegativesEnd: at('negatives-end', phases.negativesEndEpochMs), atSettled: at('settled', phases.settledEpochMs),
    idle: { samples: idle.length, rssKb: { median: idleRss, ...bounds(idle.map(s => s.rssKb)) }, pssKb: { median: idlePss, ...bounds(idle.map(s => s.pssKb)) } },
    window: { samples: win.length, peakRssKb: peak(win, 'rssKb'), peakPssKb: peak(win, 'pssKb'), peakRssExcessOverIdleMedianKb: idleRss !== null && peak(win, 'rssKb') !== null ? peak(win, 'rssKb') - idleRss : null,
      peakPssExcessOverIdleMedianKb: idlePss !== null && peak(win, 'pssKb') !== null ? peak(win, 'pssKb') - idlePss : null },
    loaderNegatives: { samples: negatives.length, peakRssKb: peak(negatives, 'rssKb'), peakPssKb: peak(negatives, 'pssKb') },
    afterDisposeSettledPssKb: median(settled.map(s => s.pssKb)), afterDisposeSettledRssKb: median(settled.map(s => s.rssKb)),
    perProcessWindow: perProcess.slice(0, 6),
    totalSeries: samples.map(s => [s.t, s.rssKb, s.pssKb]),
  };
}

// ---- engines ---------------------------------------------------------------------------------------------------------------

const playwright = join(homedir(), '.cache/ms-playwright');
const latest = prefix => { try { return readdirSync(playwright).filter(n => n.startsWith(`${prefix}-`)).sort((a, b) => Number(a.split('-')[1]) - Number(b.split('-')[1])).at(-1); } catch { return undefined; } };
export function engines() {
  const chromium = latest('chromium'), firefox = latest('firefox'), webkit = latest('webkit');
  return [
    { id: 'system-chrome', family: 'chromium', source: 'system package', path: '/usr/bin/google-chrome' },
    { id: 'system-edge', family: 'chromium', source: 'system package (Microsoft Edge for Linux)', path: '/usr/bin/microsoft-edge' },
    ...(chromium ? [{ id: `playwright-${chromium}`, family: 'chromium', source: `Playwright cache ${chromium}`, path: join(playwright, chromium, 'chrome-linux64/chrome') }] : []),
    { id: 'system-firefox', family: 'gecko', source: 'system package', path: '/usr/bin/firefox' },
    ...(firefox ? [{ id: `playwright-${firefox}`, family: 'gecko', source: `Playwright cache ${firefox}`, path: join(playwright, firefox, 'firefox/firefox') }] : []),
    { id: 'system-epiphany', family: 'webkit', source: 'system package (GNOME Web on the system WebKitGTK), headed under xvfb', path: '/usr/bin/epiphany', args: ['--private-instance'] },
    ...(webkit ? [{ id: `playwright-${webkit}`, family: 'webkit', source: `Playwright cache ${webkit} (WebKitGTK MiniBrowser), headed under xvfb`, path: join(playwright, webkit, 'minibrowser-gtk/MiniBrowser') }] : []),
  ];
}
export function missingLibraries(engine) {
  if (engine.family !== 'webkit' || engine.args || !existsSync(engine.path)) return [];
  const root = join(engine.path, '..');
  const result = spawnSync('ldd', [join(root, 'bin/MiniBrowser')], { encoding: 'utf8', env: { ...process.env, LD_LIBRARY_PATH: `${root}/lib:${root}/sys/lib` } });
  return [...new Set(result.stdout.split('\n').filter(l => l.includes('not found')).map(l => l.trim().split(' ')[0]))].sort();
}
export function versionOf(engine) {
  if (engine.family === 'webkit' && !engine.args) return null;
  const r = spawnSync(engine.path, ['--version'], { encoding: 'utf8', timeout: 20000 });
  return (r.stdout || r.stderr || '').trim() || null;
}

/** `exited` always resolves (exit, signal or spawn error); `stop()` kills the whole process group and removes the private profile. */
export function launchEngine(engine, url, { reportMode }) {
  const profile = mkdtempSync(join(tmpdir(), 'khan-srcq-'));
  let flags, args = [url], headed = engine.family === 'webkit';
  if (engine.family === 'chromium') {
    flags = ['--headless=new', '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--disable-extensions', '--disable-sync', '--disable-background-networking', '--disable-component-update',
      '--proxy-server=http://127.0.0.1:9', '--proxy-bypass-list=<-loopback>;127.0.0.1', `--user-data-dir=${profile}`, '--remote-debugging-port=0', '--remote-debugging-address=127.0.0.1'];
    args = ['about:blank'];
  } else if (engine.family === 'gecko') {
    writeFileSync(join(profile, 'user.js'), ['user_pref("browser.shell.checkDefaultBrowser", false);', 'user_pref("datareporting.policy.dataSubmissionEnabled", false);', 'user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);',
      'user_pref("app.update.enabled", false);', 'user_pref("app.update.auto", false);', 'user_pref("browser.aboutwelcome.enabled", false);', 'user_pref("network.captive-portal-service.enabled", false);',
      'user_pref("extensions.autoDisableScopes", 15);', 'user_pref("network.proxy.type", 1);', 'user_pref("network.proxy.http", "127.0.0.1");', 'user_pref("network.proxy.http_port", 9);',
      'user_pref("network.proxy.ssl", "127.0.0.1");', 'user_pref("network.proxy.ssl_port", 9);', 'user_pref("network.proxy.no_proxies_on", "127.0.0.1, localhost");'].join('\n'));
    flags = ['--headless', '--no-remote', '--profile', profile];
  } else flags = engine.args ?? [];
  const command = headed ? 'xvfb-run' : engine.path, commandArgs = headed ? ['-a', engine.path, ...flags, ...args] : [...flags, ...args];
  const child = spawn(command, commandArgs, { stdio: ['ignore', 'ignore', 'pipe'], detached: true });
  let stderr = '';
  child.stderr.on('data', chunk => { stderr = (stderr + chunk).slice(-16384); });
  const exited = new Promise(resolve => { child.once('exit', (code, signal) => resolve({ exit: code, signal })); child.once('error', error => resolve({ spawnError: error.message })); });
  return { child, profile, exited, flags: headed ? flags : flags.map(f => f.replace(profile, '<profile>')), headed, reportMode, stderr: () => stderr,
    stop() { try { process.kill(-child.pid, 'SIGKILL'); } catch { /* already gone */ } rmSync(profile, { recursive: true, force: true }); } };
}

/** Minimal CDP client over Node's WebSocket; used only for Chromium engines, where results are read back with Runtime.evaluate. */
export async function connectCdp(wsUrl) {
  const socket = new WebSocket(wsUrl);
  await new Promise((ok, fail) => { socket.addEventListener('open', ok, { once: true }); socket.addEventListener('error', () => fail(new Error('DevTools unavailable')), { once: true }); });
  let next = 1; const pending = new Map(), handlers = []; let closed = false;
  socket.addEventListener('close', () => { closed = true; for (const p of pending.values()) p.reject(new Error(`${p.method}: DevTools connection closed`)); pending.clear(); });
  socket.addEventListener('message', event => {
    const message = JSON.parse(event.data);
    if (message.id && pending.has(message.id)) { const p = pending.get(message.id); pending.delete(message.id); message.error ? p.reject(new Error(`${p.method}: ${message.error.message}`)) : p.resolve(message.result); }
    else if (message.method) for (const h of handlers) h(message);
  });
  return {
    send: (method, params = {}, sessionId) => new Promise((ok, fail) => { if (closed) { fail(new Error(`${method}: closed`)); return; } const id = next++; pending.set(id, { resolve: ok, reject: fail, method }); socket.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) })); }),
    on: handler => handlers.push(handler), close: () => socket.close(), get closed() { return closed; },
  };
}

export function hostInfo() {
  const meminfo = (() => { try { return readFileSync('/proc/meminfo', 'utf8'); } catch { return ''; } })();
  const model = cpus()[0]?.model ?? null;
  return { os: (readFileSync('/etc/os-release', 'utf8').match(/^PRETTY_NAME="?(.*?)"?$/m) ?? [])[1] ?? 'Linux', kernel: release(), arch: arch(), cpuModel: model, logicalCpus: cpus().length,
    loadAverage: loadavg().map(v => Number(v.toFixed(2))), memTotalKb: kb(meminfo, 'MemTotal'), memAvailableKb: kb(meminfo, 'MemAvailable'), totalMemBytes: totalmem() };
}
