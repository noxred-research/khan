/** Closed tensor-u32 DAG authority; never a source, elementwise or one-pass package. */
import {COLLECTIVE_DAG_SHADERS} from './shaders/collective-dag-u32-w64.mjs';
import {bytes, freeze} from '../vm/web/contract.mjs';

const packages = new WeakMap();
const PROFILE = 'tensor-modulo-add-u32-w64-dag-0';
const MAX_PACKAGE_BYTES = 65536;
const MAX_GROUPS = 65535;
const MAX_LENGTH = MAX_GROUPS * 64;
const MAX_PASSES = 32;
const MAX_RESOURCES = 32;
const MAX_WORK = 67108864;
const MAX_SCRATCH_BYTES = 67108864;
const MAX_PRIVATE_BYTES = 134217728;
const MAX_STORAGE_BYTES = 67108864;
const MAX_TOTAL_BYTES = 134217728;
const ENTRY_POINTS = Object.freeze({reduce: 'khan_dag_reduce', scan: 'khan_dag_scan', scanTop: 'khan_dag_scan_top', offset: 'khan_dag_offset', fill: 'khan_dag_fill'});

export class CollectiveDagPackageError extends Error {
  constructor(code, message, cause) {
    super(message, cause === undefined ? undefined : {cause});
    this.name = 'CollectiveDagPackageError'; this.code = code;
  }
}
function ensure(condition, message, code = 'COLLECTIVE_DAG_SCHEMA') {
  if (!condition) throw new CollectiveDagPackageError(code, message);
}
function range(resource, count) { return {resource, start: 0, count}; }

/** Rebuild the fixed bounded schedule; no caller-provided graph grants authority. */
function reflectionFor(operation, logicalLength) {
  ensure(operation === 'reduce' || operation === 'scan', 'unsupported tensor DAG operation');
  ensure(Number.isSafeInteger(logicalLength) && logicalLength >= 0 && logicalLength <= MAX_LENGTH, 'tensor DAG logical extent exceeds profile');
  const outputLength = operation === 'reduce' ? 1 : logicalLength;
  const resources = [
    {id: 0, role: 'input', elements: logicalLength, firstPass: null, lastPass: null},
    {id: 1, role: 'output', elements: outputLength, firstPass: null, lastPass: null},
  ];
  const passes = [], writers = new Map();
  let scratchBytes = 0, work = 0;
  function scratch(elements) {
    ensure(resources.length < MAX_RESOURCES, 'tensor DAG resource budget exceeded');
    const size = elements * 4;
    ensure(size <= MAX_STORAGE_BYTES && scratchBytes + size <= MAX_SCRATCH_BYTES, 'tensor DAG scratch byte budget exceeded');
    scratchBytes += size;
    const id = resources.length;
    resources.push({id, role: 'scratch', elements, firstPass: null, lastPass: null});
    return id;
  }
  function pass(kind, input, output, totals, length, groups, reads, writes) {
    ensure(passes.length < MAX_PASSES && groups > 0 && groups <= MAX_GROUPS, 'tensor DAG pass or dispatch budget exceeded');
    work += groups * 64;
    ensure(work <= MAX_WORK, 'tensor DAG physical work budget exceeded');
    const dependencies = [...new Set([...reads, ...writes].map(r => writers.get(r.resource)).filter(id => id !== undefined))].sort((a, b) => a - b);
    const id = passes.length;
    passes.push({id, kind, input, output, totals, length, groups, dependencies, reads, writes});
    for (const access of [...reads, ...writes]) {
      const resource = resources[access.resource];
      if (resource.firstPass === null) resource.firstPass = id;
      resource.lastPass = id;
    }
    for (const access of writes) writers.set(access.resource, id);
  }
  if (operation === 'reduce') {
    if (logicalLength === 0) pass('fill', null, 1, null, 0, 1, [], [range(1, 1)]);
    else {
      let input = 0, length = logicalLength;
      for (;;) {
        const groups = Math.ceil(length / 64);
        const output = groups === 1 ? 1 : scratch(groups);
        pass('reduce', input, output, null, length, groups, [range(input, length)], [range(output, groups)]);
        if (groups === 1) break;
        input = output; length = groups;
      }
    }
  } else if (logicalLength > 0) {
    const levels = [];
    let input = 0, output = 1, length = logicalLength;
    for (;;) {
      const groups = Math.ceil(length / 64);
      if (groups === 1) {
        pass('scanTop', input, output, null, length, groups, [range(input, length)], [range(output, length)]);
        break;
      }
      const totals = scratch(groups);
      pass('scan', input, output, totals, length, groups, [range(input, length)], [range(output, length), range(totals, groups)]);
      const nextOutput = scratch(groups);
      levels.push({output, offsets: nextOutput, length, groups});
      input = totals; output = nextOutput; length = groups;
    }
    for (let i = levels.length - 1; i >= 0; i--) {
      const level = levels[i];
      pass('offset', level.offsets, level.output, null, level.length, level.groups,
        [range(level.offsets, level.groups), range(level.output, level.length)], [range(level.output, level.length)]);
    }
  }
  const empty = passes.length === 0;
  const fillOnly = operation === 'reduce' && logicalLength === 0;
  const privateBytes = empty ? 0 : fillOnly ? 12 : scratchBytes + 24 + outputLength * 4;
  const privateResources = empty ? 0 : fillOnly ? 3 : resources.length - 2 + 4;
  ensure(resources.every(r => r.elements * 4 <= MAX_STORAGE_BYTES), 'tensor DAG storage byte budget exceeded');
  ensure(privateBytes <= MAX_PRIVATE_BYTES && (logicalLength + outputLength) * 4 + privateBytes <= MAX_TOTAL_BYTES, 'tensor DAG peak byte budget exceeded');
  return {
    schemaVersion: 2, kind: 'khan-wgsl-collective-dag', profile: PROFILE,
    operation, logicalLength, outputLength, workgroupSize: [64, 1, 1], resources, passes,
    scratchBytes, privateBytes, privateResources,
    requiredLimits: {maxComputeWorkgroupSizeX: 64, maxComputeInvocationsPerWorkgroup: 64, maxComputeWorkgroupStorageSize: 256, maxStorageBuffersPerShaderStage: 3, maxUniformBuffersPerShaderStage: 1, maxUniformBufferBindingSize: 16, maxBindingsPerBindGroup: 4},
    faultProtocol: {kind: 'collective-fault-min-site-0', initialValue: 4294967295, sites: [], keyCount: 0, completion: 'queue-then-fault-readback', failedOutputs: 'all-invalid'},
    numericContract: 'u32-modulo-2^32-fixed-adjacent-tree', aliasPolicy: 'all-bindings-disjoint', zeroLength: 'reduce-device-fill;scan-validate-no-dispatch-no-allocation',
  };
}

/** The digest must come from a trusted compiler artifact, never package metadata. */
export async function loadCollectiveDagPackage(input, {sha256} = {}) {
  let owned;
  try { owned = bytes(input, MAX_PACKAGE_BYTES, 'collective DAG package'); }
  catch (cause) { throw new CollectiveDagPackageError('COLLECTIVE_DAG_SCHEMA', 'invalid collective DAG package bytes or byte budget', cause); }
  ensure(owned.byteLength > 0, 'empty collective DAG package');
  ensure(typeof sha256 === 'string' && /^[a-f0-9]{64}$/.test(sha256), 'explicit trusted package digest is required', 'COLLECTIVE_DAG_DIGEST');
  const digest = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', owned)), b => b.toString(16).padStart(2, '0')).join('');
  ensure(digest === sha256, 'collective DAG package digest mismatch', 'COLLECTIVE_DAG_DIGEST');
  let text, parsed;
  try { text = new TextDecoder('utf-8', {fatal: true, ignoreBOM: true}).decode(owned); parsed = JSON.parse(text); }
  catch (cause) { throw new CollectiveDagPackageError('COLLECTIVE_DAG_SCHEMA', 'invalid collective DAG package UTF-8/JSON', cause); }
  const reflection = reflectionFor(parsed?.reflection?.operation, parsed?.reflection?.logicalLength);
  // Exact bytes reject extra/duplicate fields, alternative schemas, reordered fields and shaders.
  ensure(text === JSON.stringify({schemaVersion: 2, kind: 'khan-collective-dag-package', reflection, wgsl: COLLECTIVE_DAG_SHADERS}) + '\n',
    'collective DAG shader, plan, profile, limits or canonical encoding mismatch');
  freeze(reflection);
  const snapshot = Object.freeze({profile: PROFILE, sha256, operation: reflection.operation,
    logicalLength: reflection.logicalLength, outputLength: reflection.outputLength, passes: reflection.passes.length});
  const handle = Object.freeze({kind: 'KhanCollectiveDagPackage', snapshot: () => snapshot});
  packages.set(handle, Object.freeze({reflection, codes: COLLECTIVE_DAG_SHADERS, shaders: COLLECTIVE_DAG_SHADERS, sha256, entryPoints: ENTRY_POINTS}));
  return handle;
}

/** Private-brand lookup for the fixed runtime entry; structural lookalikes are rejected. */
export function collectiveDagPackageData(handle) {
  ensure(packages.has(handle), 'unknown or unverified collective DAG package', 'COLLECTIVE_DAG_PACKAGE');
  return packages.get(handle);
}
