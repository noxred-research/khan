// Browser-safe corpus runner for the browser-local source compiler qualification (P012-T03). The same module runs in the
// Node reference engine (source-test.mjs) and inside every real browser engine (source-qualification-page.mjs); it holds
// no Node-only import. Expected results come from the independent JavaScript oracles below, never from the compiler.
import { SOURCE_PROFILE } from './source-contract.mjs';

export const CORPUS_SCHEMA = 'khan-source-qualification-corpus-v1';
// Fault numbers are the common32 VM contract (khan/vm/schema/instructions.json): 1 divide by zero, 2 divide overflow, 3 shift count.
export const FAULT = Object.freeze({ divideByZero: 1, divideOverflow: 2, shiftCount: 3 });
const MIN = -2147483648;
const s32 = bits => bits | 0;
const u32 = value => value >>> 0;
const done = value => ({ outputs: [u32(value)] });
const trap = code => ({ fault: code });
const divide = (a, b, remainder) => {
  if (b === 0) return trap(FAULT.divideByZero);
  if (a === MIN && b === -1) return trap(FAULT.divideOverflow);
  return done(remainder ? a % b : Math.trunc(a / b));
};
const shift = (a, b, apply) => (u32(b) >= 32 ? trap(FAULT.shiftCount) : done(apply(a, b)));
const flag = value => done(value ? 1 : 0);
// Each oracle receives signed i32 arguments (booleans are 0/1) and returns exact output words or a fault class.
export const ORACLES = Object.freeze({
  affine: ([x]) => done(Math.imul(x, 3) + 7),
  subtract: ([a, b]) => done(a - b),
  divide: ([a, b]) => divide(a, b, false),
  remainder: ([a, b]) => divide(a, b, true),
  bitand: ([a, b]) => done(a & b),
  bitor: ([a, b]) => done(a | b),
  bitxor: ([a, b]) => done(a ^ b),
  shiftLeft: ([a, b]) => shift(a, b, (x, n) => x << n),
  shiftRight: ([a, b]) => shift(a, b, (x, n) => x >> n),
  less: ([a, b]) => flag(a < b), lessEqual: ([a, b]) => flag(a <= b), equal: ([a, b]) => flag(a === b),
  notEqual: ([a, b]) => flag(a !== b), greater: ([a, b]) => flag(a > b), greaterEqual: ([a, b]) => flag(a >= b),
  boolAnd: ([a, b]) => flag(a && b), boolOr: ([a, b]) => flag(a || b), boolNotEqual: ([a, b]) => flag(a !== b),
  boolNot: ([a]) => flag(!a),
  absoluteOrKeep: ([a]) => done(a < 0 ? 0 - a : a),
  minimum: ([a, b]) => done(a < b ? a : b),
  countTo: ([n]) => done(Math.max(n, 0)),
  reverseSubtract: ([a, b]) => done(b - a),
  square: ([a]) => done(Math.imul(a, a)),
  overSum: ([a, b]) => done(2 * a + b),
  dropTop: ([a]) => done(a),
  constant: (_, { value }) => done(value),
  flagSelect: ([flagBit]) => done(flagBit ? 19 : -4),
});

const concat = parts => parts.join('');
/** Expand a corpus entry into its exact source text. Generated sources keep the corpus file small and reviewable. */
export function expandSource(entry) {
  if (typeof entry.source === 'string') return entry.source;
  const b = entry.build;
  switch (b?.kind) {
    case 'chain-add': return `fn main()->i32{1i32${' 1i32 +'.repeat(b.n)}}`;
    case 'nest-if': return `fn main()->i32{${'true if {'.repeat(b.depth)}1i32${'}else{1i32}'.repeat(b.depth)}}`;
    case 'pad-to': {
      const base = b.base;
      if (base.length > b.bytes) throw new RangeError('pad-to base exceeds target');
      return base + ' '.repeat(b.bytes - base.length);
    }
    case 'spaces': return ' '.repeat(b.bytes);
    case 'lone-surrogate': return '\ud800';
    default: throw new TypeError(`unknown build ${b?.kind}`);
  }
}
const utf8Length = text => new TextEncoder().encode(text).length;

export function validateCorpus(corpus) {
  if (corpus?.schema !== CORPUS_SCHEMA || corpus.profile !== SOURCE_PROFILE) throw new Error('corpus schema/profile');
  const ids = new Set();
  for (const entry of [...corpus.runs, ...corpus.rejections]) {
    if (ids.has(entry.id)) throw new Error(`duplicate corpus id ${entry.id}`);
    ids.add(entry.id);
  }
  for (const run of corpus.runs) {
    if (!ORACLES[run.oracle]) throw new Error(`unknown oracle ${run.oracle}`);
    if (!Array.isArray(run.cases) || !run.cases.length) throw new Error(`${run.id}: cases required`);
  }
  for (const r of corpus.rejections) if (!['diagnostic', 'refused'].includes(r.expect?.kind)) throw new Error(`${r.id}: expectation kind`);
  return { runs: corpus.runs.length, cases: corpus.runs.reduce((n, r) => n + r.cases.length, 0), rejections: corpus.rejections.length };
}

const sameWords = (a, b) => Array.isArray(a) && Array.isArray(b) && a.length === b.length && a.every((v, i) => v === b[i]);
async function driveToEnd(worker, firstRun, refill) {
  let result = await firstRun, resumes = 0;
  while (result.continuation) { result = await worker.resume(result.continuation, refill); resumes++; if (resumes > 100_000) throw new Error('resume runaway'); }
  return { result, resumes };
}

/**
 * One pass over the corpus through a real source Worker. Returns one row per observation. A row is `passed` only when the
 * independent oracle (runs) or the pinned rejection (rejections) is matched exactly; `now` is the engine's clock.
 */
export async function runCorpusRound(worker, corpus, { now = () => performance.now() } = {}) {
  const rows = [];
  for (const entry of corpus.runs) {
    const source = expandSource(entry), oracle = ORACLES[entry.oracle], request = { source, entry: entry.entry ?? 'main', profile: SOURCE_PROFILE };
    const sourceBytes = utf8Length(source);
    // A compiled image is one-shot (a second run is refused), so every case compiles its own image.
    for (const [index, testCase] of entry.cases.entries()) {
      const args = testCase.args, want = oracle(args, entry.oracleParameters ?? {}), fuel = entry.fuel ?? 4096, quantum = entry.quantum ?? 256, refill = entry.refill ?? 4096;
      const row = { id: `${entry.id}#${index}`, kind: 'run', args, status: 'failed', sourceBytes };
      const t0 = now();
      let compiled;
      try { compiled = await worker.compile(request); } catch (error) { row.reason = `compile threw ${error.message}`; rows.push(row); continue; }
      row.compileWallMs = now() - t0;
      if (!compiled.ok) { row.reason = `compile rejected ${compiled.diagnostic.code}: ${compiled.diagnostic.message.slice(0, 120)}`; rows.push(row); continue; }
      Object.assign(row, { imageBytes: compiled.imageBytes, compileMs: compiled.compileMs, peakLinearMemoryBytes: compiled.peakLinearMemoryBytes });
      const t1 = now();
      try {
        const { result, resumes } = await driveToEnd(worker, worker.run({ arguments: args.map(u32), fuel, quantum }), refill);
        row.runWallMs = now() - t1; row.runMs = result.runMs; row.resumes = resumes; row.executed = result.observation.executed;
        const o = result.observation, fault = o.lanes[0].fault;
        const identityOk = result.identity.sourceSha256 && result.identity.imageSha256 === compiled.imageSha256;
        if ('fault' in want) {
          row.expected = { status: 'Faulted', fault: want.fault }; row.actual = { status: o.status, fault, outputs: o.outputs };
          row.status = o.status === 'Faulted' && fault === want.fault && o.outputs === null && identityOk ? 'passed' : 'failed';
        } else {
          row.expected = { status: 'Complete', outputs: want.outputs }; row.actual = { status: o.status, fault, outputs: o.outputs };
          row.status = o.status === 'Complete' && fault === 0 && sameWords(o.outputs, want.outputs) && identityOk ? 'passed' : 'failed';
        }
        if (row.status === 'passed' && entry.minResumes !== undefined && resumes < entry.minResumes) { row.status = 'failed'; row.reason = `resumes ${resumes} < ${entry.minResumes}`; }
      } catch (error) { row.status = 'failed'; row.reason = `run threw ${error.message}`; row.failedAfterMs = now() - t1; }
      rows.push(row);
    }
  }
  for (const entry of corpus.rejections) {
    const source = expandSource(entry), request = { source, entry: entry.entry ?? 'main', profile: SOURCE_PROFILE };
    const row = { id: entry.id, kind: 'reject', status: 'failed', sourceBytes: utf8Length(source), expected: entry.expect };
    const t0 = now();
    // A prior good compile proves the refusal path cannot leave a runnable image behind.
    try {
      await worker.compile({ source: 'fn main()->i32{37i32}', entry: 'main', profile: SOURCE_PROFILE });
      let outcome;
      try { const result = await worker.compile(request); outcome = result.ok ? { accepted: true } : { diagnostic: result.diagnostic.code, message: result.diagnostic.message.slice(0, 160) }; }
      catch (error) { outcome = { refused: `${error.constructor?.name ?? 'Error'}: ${error.message}` }; }
      row.wallMs = now() - t0; row.actual = outcome;
      const want = entry.expect;
      const matched = want.kind === 'diagnostic' ? outcome.diagnostic === want.code : outcome.refused !== undefined && new RegExp(want.pattern).test(outcome.refused);
      // A compile diagnostic must leave no runnable image. A host-side input refusal never reaches the compiler, so the
      // earlier good compile stays the one-shot image and still yields its own output (37), never anything from the refused input.
      let staleRun = 'not-attempted';
      if (matched) {
        try {
          const result = await worker.run({ arguments: [], fuel: 16, quantum: 16 });
          staleRun = want.kind === 'refused' && sameWords(result.observation.outputs, [37]) ? 'prior-image-retained' : 'executed-unexpected-image';
        } catch (error) { staleRun = /run order|reentry/.test(error.message) ? 'refused' : `refused-other: ${error.message}`; }
      }
      row.staleRun = staleRun;
      row.status = matched && staleRun === (want.kind === 'refused' ? 'prior-image-retained' : 'refused') ? 'passed' : 'failed';
      if (outcome.accepted) row.reason = 'out-of-subset program was accepted';
    } catch (error) { row.status = 'failed'; row.reason = `harness error ${error.message}`; }
    rows.push(row);
  }
  return rows;
}

export function summarizeRows(rows) {
  const by = kind => rows.filter(r => r.kind === kind);
  const passed = list => list.filter(r => r.status === 'passed').length;
  return { runCases: by('run').length, runPassed: passed(by('run')), rejections: by('reject').length, rejectionsPassed: passed(by('reject')),
    failed: rows.filter(r => r.status !== 'passed').map(r => ({ id: r.id, reason: r.reason ?? r.actual, ...(r.failedAfterMs !== undefined ? { failedAfterMs: r.failedAfterMs } : {}), ...(r.staleRun ? { staleRun: r.staleRun } : {}) })) };
}

/** Nearest-rank percentile; returns null for an empty sample rather than inventing a value. */
export function percentile(values, p) {
  if (!values.length) return null;
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.max(0, Math.ceil(p * sorted.length) - 1))];
}
export function latencyStats(values) {
  const finite = values.filter(v => Number.isFinite(v));
  return { n: finite.length, min: percentile(finite, 0), p50: percentile(finite, 0.5), p95: percentile(finite, 0.95), max: percentile(finite, 1) };
}
/** Smallest positive step of the engine clock, observed over a bounded spin; engines that coarsen performance.now() show it here. */
export function timerResolutionMs(now = () => performance.now(), spinMs = 50) {
  let smallest = Infinity, last = now();
  const end = last + spinMs;
  while (last < end) { const t = now(); if (t > last) smallest = Math.min(smallest, t - last); last = t; }
  return Number.isFinite(smallest) ? smallest : null;
}
