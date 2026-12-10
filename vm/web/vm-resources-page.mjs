import { createWorkerSession } from './worker-host.mjs';

// Runs inside a real browser page served by vm-resources-run.mjs (P012-T02, P013-T05). Sixty module-Worker sessions of the pinned
// CPU VM are created, run through every recorded refill and disposed; the origin samples the browser's process group at each stage
// marker. The page only drives and reports counts; every verdict comes from the declared budgets file in the runner.
const post = (path, body) => fetch(path, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
const stage = name => fetch(`/__stage/${name}`);
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const canonical = value => JSON.stringify(value, (_, v) => (v && typeof v === 'object' && !Array.isArray(v) ? Object.fromEntries(Object.keys(v).sort().map(k => [k, v[k]])) : v));

// A spy on the real Worker constructor counts live Workers.
const live = new Set();
const leaked = [];   // the seeded leak of `leak-positive`: kept reachable on purpose
const NativeWorker = globalThis.Worker;
globalThis.Worker = class extends NativeWorker {
  constructor(...args) { super(...args); live.add(this); }
  terminate() { live.delete(this); return super.terminate(); }
};

// `?mode=` selects the variant (P012-T02 attribution of the system Firefox 160 PSS miss):
//   sessions      the budgeted run: 60 sessions (default)
//   leak-positive the 60 sessions, each also retaining a touched 4 MiB buffer in the page: a seeded leak the attributed row must catch
//   scaling       `&sessions=N` sessions, to tell a per-session leak (grows with N and is not returned) from lazily collected memory
//   null-worker   `&sessions=N` Workers that run no Khan code and no Wasm: the browser's own Worker cost
//   warm-only     the warm-up session only; none: no Worker at all (both sleep the same wall time as the 60 sessions)
// `&idle=ms` lengthens the idle stage of `scaling` and `null-worker` runs (an `idle-early` marker is taken after 3 s) to see whether memory the
// browser keeps lazily is later returned.
const query = new URLSearchParams(location.search);
const mode = query.get('mode') ?? 'sessions';
const target = mode === 'scaling' || mode === 'null-worker' ? Number(query.get('sessions')) : 60;
const idleMs = query.has('idle') ? Number(query.get('idle')) : 3000;

try {
  if (!['sessions', 'leak-positive', 'scaling', 'null-worker', 'warm-only', 'none'].includes(mode)) throw new Error(`unknown mode ${mode}`);
  if (!Number.isInteger(idleMs) || idleMs < 3000 || idleMs > 120000) throw new Error(`idle ${idleMs} ms is not an integer in 3000..120000`);
  if (!Number.isInteger(target) || target < 1 || target > 5000) throw new Error(`session count ${target} is not an integer in 1..5000`);
  const [manifest, corpus] = await Promise.all(['/vm/target/common32-wasm-v1.json', '/vm/target/wasm-corpus.json'].map(async url => (await fetch(url)).json()));
  const moduleBytes = new Uint8Array(await (await fetch(`/vm/${manifest.artifact}`)).arrayBuffer());
  const options = c => { const copy = structuredClone(c.options); return { moduleBytes: moduleBytes.slice(), moduleSha256: manifest.module_sha256, ...copy, bytecode: Uint8Array.from(copy.bytecode) }; };
  async function session(c) {
    const worker = await createWorkerSession(options(c));
    try {
      let result = await worker.run();
      const seen = [result.observation];
      for (const refill of c.refills) { result = await worker.resume(result.continuation, refill); seen.push(result.observation); }
      return seen.length === c.cpu.length && seen.every((o, i) => canonical(o) === canonical(c.cpu[i]));
    } finally { worker.dispose(); if (mode === 'leak-positive') leaked.push(new Uint8Array(4 * 1024 * 1024).fill(1)); }
  }
  await stage('baseline');
  const warm = mode === 'none' ? null : await session(corpus.cases[0]);   // not counted in the cycle stage
  await sleep(500);
  await stage('warm-done');
  await stage('cycles-begin');
  const started = performance.now();
  let matching = 0, total = 0;
  const runsSessions = mode === 'sessions' || mode === 'leak-positive' || mode === 'scaling';
  async function nullWorker() {
    const worker = new Worker('/vm/web/vm-resources-null-worker.mjs', { type: 'module' });
    try { await new Promise((resolve, reject) => { worker.addEventListener('message', resolve, { once: true }); worker.addEventListener('error', reject, { once: true }); }); } finally { worker.terminate(); }
    return true;
  }
  while (mode === 'null-worker' && total < target) { if (await nullWorker()) matching += 1; total += 1; }
  while (runsSessions && total < target) { for (const c of corpus.cases) { if (total >= target) break; if (await session(c)) matching += 1; total += 1; } }
  if (!runsSessions && mode !== 'null-worker') await sleep(650);   // the wall time the sixty sessions take in Firefox 160, kept so the control spans the same interval
  const cyclesMs = performance.now() - started;
  const aliveAtEnd = live.size;
  await stage('cycles-end');
  await sleep(3000);
  if (idleMs > 3000) { await stage('idle-early'); await sleep(idleMs - 3000); }
  await stage('idle-end');
  await post('/report', { ok: true, mode, page: { userAgent: navigator.userAgent }, warm_matches_native: warm, sessions: total, matching_native: matching, cycles_wall_ms: Math.round(cyclesMs), workers_alive_after_cycles: aliveAtEnd, workers_alive_after_idle: live.size });
} catch (error) {
  await post('/report', { ok: false, error: String(error?.stack ?? error) });
}
