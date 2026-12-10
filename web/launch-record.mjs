/**
 * One decision record per launch (P011-T02/T03, Proposed): the backend and CPU feature set of an execution plan
 * (execution-plan.mjs) and the structured-task scheduler's mode with its reasons, in the one reason vocabulary of
 * web-manifest.mjs (`FALLBACK_REASONS`). The scheduler half is predicted before launch from the manifest's declared
 * `scheduler` section and the deployment's facts, and completed by what the running scheduler reported (`selection.attempts`);
 * the record states whether prediction and observation agree. Nothing here changes how the scheduler decides: the prediction
 * is a second walk of the same declared table, and the tests compare it with the real scheduler and with real browsers.
 *
 * Deployment facts are inputs, never read from the environment: `workers`, `isolated`, `sharedArrayBuffer`,
 * `workerConstructorThrows` and `documentCsp` (the served Content-Security-Policy text, evaluated for the Worker script's
 * own origin; a CSP failure of a Worker is classified `worker-csp-denied`, any other Worker failure `worker-create-failed`).
 */
import {FALLBACK_REASONS, SCHEDULER_MODES, TASK_KINDS} from './web-manifest.mjs';

export class LaunchRecordError extends Error {
  constructor(code, message) { super(`${code}: ${message}`); this.name = 'LaunchRecordError'; this.code = code; }
}
const fail = (code, message) => { throw new LaunchRecordError(code, message); };
export const THREAD_REQUIRED = 'W010';

/** CSP fetch-directive fallback for Worker scripts: worker-src, then child-src, then script-src, then default-src. */
const WORKER_DIRECTIVE_CHAIN = ['worker-src', 'child-src', 'script-src', 'default-src'];

/**
 * Whether the policy allows a same-origin Worker script at `origin` (for example `http://127.0.0.1:8080`). Source expressions
 * understood: `'none'`, `'self'`, `*`, the origin itself, its scheme (`http:`) and a host wildcard that covers it. Nonces,
 * hashes, `'strict-dynamic'` and every other token never match a Worker script URL, which is the conservative reading.
 */
export function workerPolicy(policyText, origin) {
  if (policyText === undefined || policyText === null || policyText === '') return 'allowed';
  const directives = new Map();
  for (const part of String(policyText).split(';')) {
    const tokens = part.trim().split(/\s+/).filter(Boolean);
    if (tokens.length && !directives.has(tokens[0].toLowerCase())) directives.set(tokens[0].toLowerCase(), tokens.slice(1));
  }
  const name = WORKER_DIRECTIVE_CHAIN.find(candidate => directives.has(candidate));
  if (name === undefined) return 'allowed';
  const url = new URL(origin);
  const sources = directives.get(name);
  const matches = source => {
    const lower = source.toLowerCase();
    if (lower === "'self'" || lower === '*') return true;
    if (lower === `${url.protocol}`) return true;
    try { const parsed = new URL(source); return parsed.origin === url.origin; } catch { /* not an absolute URL */ }
    return false;
  };
  if (sources.length === 0 || sources.some(source => source.toLowerCase() === "'none'")) return 'denied';
  return sources.some(matches) ? 'allowed' : 'denied';
}

function availability(mode, facts) {
  if (mode === 'main-realm') return {ok: true};
  if (facts.workers === false) return {ok: false, reason: 'worker-create-failed'};
  if (mode === 'shared-memory-workers') {
    if (facts.isolated === false) return {ok: false, reason: 'not-cross-origin-isolated'};
    if (facts.sharedArrayBuffer === false) return {ok: false, reason: 'shared-memory-unavailable'};
  }
  if (facts.workerConstructorThrows === true) return {ok: false, reason: 'worker-create-failed'};
  if (facts.workerPolicy === 'denied') return {ok: false, reason: 'worker-csp-denied'};
  return {ok: true};
}

/**
 * Walk the declared fallbacks from the requested mode exactly as a launch would: a fallback is taken only when declared for
 * the observed reason and marked equivalent for the task kind; otherwise the task is refused with W010.
 * Returns `{requested, attempts, selected, refusal}` in the shape of the scheduler's own `selection`.
 */
export function predictScheduler({scheduler, kind, requested, facts}) {
  if (!Object.hasOwn(TASK_KINDS, kind)) fail('UNKNOWN_KIND', `unknown task kind ${JSON.stringify(kind)}`);
  const declared = new Set(scheduler.modes.map(mode => mode.name));
  let mode = requested ?? (TASK_KINDS[kind].equivalent ? scheduler.default : 'shared-memory-workers');
  const first = mode; const attempts = [];
  if (!declared.has(mode)) return {requested: first, attempts, selected: null, refusal: THREAD_REQUIRED};
  for (;;) {
    const entered = availability(mode, facts);
    if (entered.ok) { attempts.push({mode, outcome: 'selected'}); return {requested: first, attempts, selected: mode, refusal: null}; }
    attempts.push({mode, outcome: 'unavailable', reason: entered.reason});
    const fallback = scheduler.fallbacks.find(item => item.from === mode && item.reasons.includes(entered.reason));
    if (!fallback || !fallback.equivalent_for.includes(kind)) return {requested: first, attempts, selected: null, refusal: THREAD_REQUIRED};
    mode = fallback.to;
  }
}

const strip = attempts => attempts.map(attempt => ({mode: attempt.mode, outcome: attempt.outcome, ...(attempt.reason ? {reason: attempt.reason} : {})}));

/**
 * Merge an execution plan with the scheduler's prediction and what the running scheduler reported.
 * `observed` is `{selected, attempts, refusal}` from a task result (`declared_mode`, `selection.attempts`, error code W010).
 * Throws on any structural violation (a reason outside the manifest vocabulary, an attempt chain that is not a path through the
 * declared fallbacks); a mere prediction/observation mismatch is reported in `agreement`, never hidden.
 */
export function launchRecord({execution, scheduler, kind, requested, facts, observed}) {
  const predicted = predictScheduler({scheduler, kind, requested, facts});
  const record = {execution, scheduler: {kind, requested: predicted.requested, predicted, observed: null, agreement: null}};
  if (observed) {
    const attempts = strip(observed.attempts);
    for (const [index, attempt] of attempts.entries()) {
      if (!Object.hasOwn(SCHEDULER_MODES, attempt.mode)) fail('UNKNOWN_MODE', `attempt ${index} names ${attempt.mode}`);
      if (attempt.outcome === 'unavailable' && !FALLBACK_REASONS[attempt.mode].includes(attempt.reason)) fail('UNKNOWN_REASON', `${attempt.mode} cannot report ${attempt.reason}`);
      const next = attempts[index + 1];
      if (next) {
        const row = scheduler.fallbacks.find(item => item.from === attempt.mode && item.to === next.mode && item.reasons.includes(attempt.reason) && item.equivalent_for.includes(kind));
        if (!row) fail('UNDECLARED_FALLBACK', `${attempt.mode} -> ${next.mode} on ${attempt.reason} is not a declared fallback for ${kind}`);
      }
    }
    const last = attempts.at(-1);
    if (observed.selected !== null && !(last?.outcome === 'selected' && last.mode === observed.selected)) fail('SILENT_DOWNGRADE', 'the mode that ran is not the last selected attempt');
    record.scheduler.observed = {requested: attempts[0]?.mode ?? null, attempts, selected: observed.selected, refusal: observed.refusal ?? null};
    const equal = JSON.stringify(strip(predicted.attempts)) === JSON.stringify(attempts) && predicted.selected === observed.selected && predicted.refusal === (observed.refusal ?? null);
    record.scheduler.agreement = {matches: equal, predicted_selected: predicted.selected, observed_selected: observed.selected};
  }
  return Object.freeze(record);
}
