// Known-answer-test harness for any cryptographic kernel proposed for the ledger (ADR-K029). No cryptographic kernel
// is registered yet: this harness is the gate such a kernel must pass on native wgpu with a software adapter and on
// real browsers. It carries no algorithm of its own; vectors are published constants and `execute` is the kernel under test.
export class KnownAnswerError extends Error {
  constructor(code, message) { super(`${code}: ${message}`); this.name = 'KnownAnswerError'; this.code = code; }
}
const ensure = (condition, code, message) => { if (!condition) throw new KnownAnswerError(code, message); };
const hex = bytes => Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('');

/** Runs every vector through `execute(inputCopy)`; returns the six-count run record. Never reports success for zero vectors. */
export async function runKnownAnswers({name, vectors, execute}) {
  ensure(typeof name === 'string' && name.length > 0, 'KAT_INPUT', 'a kernel name is required');
  ensure(typeof execute === 'function', 'KAT_INPUT', 'an executor is required');
  ensure(Array.isArray(vectors) && vectors.length > 0, 'KAT_EMPTY', 'a known-answer suite with zero vectors is refused');
  const seen = new Set();
  for (const vector of vectors) {
    ensure(typeof vector?.id === 'string' && vector.id && !seen.has(vector.id), 'KAT_VECTOR', 'vector ids must be unique and nonempty');
    seen.add(vector.id);
    ensure(vector.input instanceof Uint8Array && /^[0-9a-f]+$/.test(vector.expectedHex ?? '') && vector.expectedHex.length % 2 === 0, 'KAT_VECTOR', `${vector.id}: input bytes and lowercase expected hex are required`);
    ensure(typeof vector.source === 'string' && vector.source.length > 0, 'KAT_VECTOR', `${vector.id}: a published source citation is required`);
  }
  const counts = {discovered: vectors.length, executed: 0, passed: 0, failed: 0, skipped: 0, vacuous: 0};
  const outputs = new Map();
  const results = [];
  for (const vector of vectors) {
    let actual;
    try { actual = await execute(new Uint8Array(vector.input)); } catch (error) { actual = error; }
    counts.executed++;
    if (!(actual instanceof Uint8Array)) { counts.failed++; results.push({id: vector.id, outcome: 'failed', reason: 'executor did not return bytes'}); continue; }
    const observed = hex(actual);
    const matches = observed === vector.expectedHex;
    outputs.set(vector.id, observed);
    if (matches) counts.passed++; else counts.failed++;
    results.push({id: vector.id, outcome: matches ? 'passed' : 'failed', observed});
  }
  // Distinct inputs with identical outputs cannot all be correct answers of a real function: a constant executor is vacuous.
  const distinctInputs = new Set(vectors.map(vector => hex(vector.input))).size;
  if (counts.passed > 0 && distinctInputs > 1 && new Set(outputs.values()).size === 1 && vectors.length > 1) {
    counts.vacuous = counts.passed; counts.passed = 0;
    for (const result of results) if (result.outcome === 'passed') result.outcome = 'vacuous';
  }
  return {name, counts, results};
}

/** Admission gate: executed > 0 and no failed, skipped or vacuous vector. */
export async function assertKnownAnswers(suite) {
  const run = await runKnownAnswers(suite);
  ensure(run.counts.executed > 0 && run.counts.failed === 0 && run.counts.skipped === 0 && run.counts.vacuous === 0, 'KAT_FAILED', `${run.name}: ${JSON.stringify(run.counts)}`);
  return run;
}
