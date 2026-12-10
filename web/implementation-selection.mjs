/**
 * Implementation selection (P010-T06, Proposed): one table, a total order, stable reason codes and a `semantic_equivalence`
 * field. The selector takes exactly three inputs: the caller's declared `policy`, the artifact's `declared` implementations
 * and a `probe` that only the runtime's own capability attempt can mint. It reads no URL parameter, stored setting,
 * `globalThis` flag, user-agent string or caller-asserted environment claim, and a probe-shaped plain object is refused
 * (`FORGED_PROBE`), never believed. A CPU implementation is chosen only when it was declared with a `semantic_equivalence`
 * other than `none`. Failures after computation started are not selection inputs: they never replay (see README.gpu.md).
 */
export class SelectionError extends Error {
  constructor(code, message, reason) { super(message); this.name = 'SelectionError'; this.code = code; if (reason) this.reason = reason; }
}
const fail = (code, message, reason) => { throw new SelectionError(code, message, reason); };

export const POLICIES = Object.freeze(['cpu-only', 'prefer-gpu', 'gpu-required']);
/** Equivalence labels a declaration may carry. `none` never qualifies a fallback. */
export const EQUIVALENCES = Object.freeze(['bit-exact', 'tolerance-declared', 'caller-declared-equivalent', 'none']);
/** Failures of the capability attempt that precede any computation, in the order they are checked by the runtime. */
export const CAPABILITY_REASONS = Object.freeze(['GPU_UNAVAILABLE', 'ADAPTER_UNAVAILABLE', 'ADAPTER_CONSUMED', 'FEATURE_UNAVAILABLE', 'LIMIT_UNAVAILABLE', 'GPU_REQUIRED', 'DEVICE_REQUEST_FAILED']);

/** The authoritative table. Rows are tried in `order`; the first whose `when` holds decides. Total: the last row always matches. */
export const SELECTION_TABLE = Object.freeze([
  Object.freeze({ order: 1, when: 'policy is cpu-only', backend: 'cpu', reason: 'CPU_ONLY_POLICY' }),
  Object.freeze({ order: 2, when: 'the capability attempt succeeded', backend: 'gpu', reason: 'GPU_SELECTED' }),
  Object.freeze({ order: 3, when: 'the attempt failed with a capability reason, policy is prefer-gpu and a CPU implementation with semantic_equivalence other than none is declared', backend: 'cpu', reason: '<capability reason>' }),
  Object.freeze({ order: 4, when: 'the attempt failed with a capability reason, policy is prefer-gpu and no equivalent CPU implementation is declared', backend: 'none', error: 'NO_EQUIVALENT_FALLBACK' }),
  Object.freeze({ order: 5, when: 'the attempt failed with a capability reason and policy is gpu-required', backend: 'none', error: 'GPU_REQUIRED' }),
  Object.freeze({ order: 6, when: 'the attempt failed with any other reason', backend: 'none', error: 'UNKNOWN_FAILURE' }),
]);

const PROBES = new WeakSet();
/**
 * Mint the probe of one capability attempt. Called by the runtime only (trusted same-realm code): `outcome` is `{ready: true}` or
 * `{ready: false, code}` taken from the attempt's actual `GpuRuntimeError`.
 */
export function mintProbe(outcome) {
  const probe = Object.freeze(outcome.ready === true ? { status: 'ready' } : { status: 'failed', code: String(outcome.code) });
  PROBES.add(probe);
  return probe;
}

export function selectImplementation({ policy, declared, probe } = {}) {
  if (!POLICIES.includes(policy)) fail('INVALID_POLICY', 'Unknown execution policy');
  if (declared === null || typeof declared !== 'object') fail('INVALID_DECLARATION', 'Declared implementations are required');
  const gpu = declared.gpu, cpu = declared.cpu;
  if (gpu === null || typeof gpu !== 'object' || typeof gpu.algorithm !== 'string') fail('INVALID_DECLARATION', 'A GPU implementation declaration is required');
  if (cpu !== undefined && (cpu === null || typeof cpu !== 'object' || typeof cpu.algorithm !== 'string' || !EQUIVALENCES.includes(cpu.semantic_equivalence))) fail('INVALID_DECLARATION', 'Invalid CPU implementation declaration');
  if (!PROBES.has(probe)) fail('FORGED_PROBE', 'The capability probe was not produced by the runtime attempt');
  const choose = (order, backend, reason, equivalence, algorithm) => Object.freeze({ order, backend, reason, semantic_equivalence: equivalence, algorithm });
  const equivalentCpu = cpu !== undefined && cpu.semantic_equivalence !== 'none';
  if (policy === 'cpu-only') {
    if (!equivalentCpu) fail('NO_EQUIVALENT_FALLBACK', 'cpu-only requires a declared CPU implementation with a semantic_equivalence', 'CPU_ONLY_POLICY');
    return choose(1, 'cpu', 'CPU_ONLY_POLICY', cpu.semantic_equivalence, cpu.algorithm);
  }
  if (probe.status === 'ready') return choose(2, 'gpu', 'GPU_SELECTED', gpu.semantic_equivalence ?? 'reference', gpu.algorithm);
  if (!CAPABILITY_REASONS.includes(probe.code)) fail('UNKNOWN_FAILURE', 'The failure is not a pre-computation capability failure and selects nothing', probe.code);
  if (policy === 'prefer-gpu') {
    if (equivalentCpu) return choose(3, 'cpu', probe.code, cpu.semantic_equivalence, cpu.algorithm);
    fail('NO_EQUIVALENT_FALLBACK', 'No CPU implementation with a declared semantic equivalence exists for this artifact', probe.code);
  }
  return fail('GPU_REQUIRED', 'The policy requires a GPU and the capability attempt failed', probe.code);
}
