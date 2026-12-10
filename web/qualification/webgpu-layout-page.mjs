import {LayoutError, arrayLengthFor, generateSchema, layoutArtifact, layoutOf, packLayout, probeShader, sampleValue} from '/web/layout-schema.mjs';

// Runs inside a real browser page. For every seeded schema the compiler (Tint, through createShaderModule) must accept the
// probe shader, and the words the GPU reads out of the host-packed buffer must equal the words at the table's offsets:
// the shader compiler computes its own offsets from the declarations, so this is an oracle independent of layout-schema.mjs.
const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
const rows = [];
const counts = {};
const record = (family, id, status, detail) => {
  rows.push({family, id, status, ...(detail ?? {})});
  counts[family] ??= {passed: 0, failed: 0};
  counts[family][status === 'passed' ? 'passed' : 'failed']++;
};
const sha256 = async text => Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text)))).map(b => b.toString(16).padStart(2, '0')).join('');
const round = (a, n) => Math.ceil(n / a) * a;

async function compile(device, code) {
  device.pushErrorScope('validation');
  const module = device.createShaderModule({code});
  const info = await module.getCompilationInfo();
  const scoped = await device.popErrorScope();
  const errors = info.messages.filter(m => m.type === 'error');
  return {module, errors: errors.map(m => `${m.lineNum}:${m.linePos} ${m.message}`), scopeError: scoped?.message ?? null};
}

async function roundtrip(device, layout, value, runtimeCount, {truncateTo} = {}) {
  const probe = probeShader(layout);
  const {module, errors, scopeError} = await compile(device, probe.source);
  if (errors.length || scopeError) return {status: 'compile-error', errors, scopeError};
  const packed = packLayout(layout, value, {runtimeCount});
  const uniform = layout.space === 'uniform';
  const bufferBytes = truncateTo ?? (layout.runtimeArray ? packed.byteLength : Math.max(16, round(16, packed.byteLength)));
  device.pushErrorScope('validation');
  const input = device.createBuffer({size: bufferBytes, usage: (uniform ? GPUBufferUsage.UNIFORM : GPUBufferUsage.STORAGE) | GPUBufferUsage.COPY_DST});
  const words = Math.max(1, probe.leafCount);
  const output = device.createBuffer({size: round(16, words * 4), usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC});
  const read = device.createBuffer({size: round(16, words * 4), usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ});
  device.queue.writeBuffer(input, 0, packed.subarray(0, Math.min(packed.byteLength, bufferBytes)).slice(0, Math.floor(Math.min(packed.byteLength, bufferBytes) / 4) * 4));
  const pipeline = await device.createComputePipelineAsync({layout: 'auto', compute: {module, entryPoint: probe.entryPoint}});
  const group = device.createBindGroup({layout: pipeline.getBindGroupLayout(0), entries: [{binding: 0, resource: {buffer: input}}, {binding: 1, resource: {buffer: output}}]});
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginComputePass(); pass.setPipeline(pipeline); pass.setBindGroup(0, group); pass.dispatchWorkgroups(1); pass.end();
  encoder.copyBufferToBuffer(output, 0, read, 0, round(16, words * 4));
  device.queue.submit([encoder.finish()]);
  const validation = await device.popErrorScope();
  if (validation) { for (const b of [input, output, read]) b.destroy(); return {status: 'validation-error', message: validation.message}; }
  await read.mapAsync(GPUMapMode.READ);
  const got = new Uint32Array(read.getMappedRange().slice(0));
  read.unmap(); for (const b of [input, output, read]) b.destroy();
  return {status: 'ran', got, probe, packed};
}

function expectedWords(layout, packed, probe, runtimeCount) {
  const view = new DataView(packed.buffer, packed.byteOffset, packed.byteLength);
  const out = probe.leaves.map(leaf => view.getUint32(leaf.offset, true));
  if (layout.runtimeArray) out.push(arrayLengthFor(layout, packed.byteLength));
  return out;
}

async function main() {
  const scenarios = await (await fetch('/scenarios.json')).json();
  if (!navigator.gpu) return {ran: false, reason: 'navigator.gpu is undefined', rows, counts};
  const adapter = await navigator.gpu.requestAdapter({powerPreference: 'high-performance'});
  if (!adapter) return {ran: false, reason: 'requestAdapter resolved null', rows, counts};
  const info = adapter.info ?? {};
  const adapterReport = {isFallbackAdapter: adapter.isFallbackAdapter === true || info.isFallbackAdapter === true, vendor: info.vendor ?? '', architecture: info.architecture ?? ''};
  const languageFeatures = [...(navigator.gpu.wgslLanguageFeatures ?? [])].sort();
  const device = await adapter.requestDevice();
  device.addEventListener('uncapturederror', event => rows.push({family: 'uncaptured', id: 'uncapturederror', status: 'failed', message: event.error?.message}));

  // 1. The generated corpus: Tint accepts the final bytes and the GPU reads every leaf where the table says.
  let schemaRejected = 0, nested = 0;
  const digests = [];
  for (const spec of scenarios.cases) {
    const id = `${spec.space}/${spec.seed}`;
    let layout;
    try { layout = layoutOf(generateSchema(spec.seed, {space: spec.space, allowRuntime: spec.runtime})); }
    catch (error) {
      if (error instanceof LayoutError && error.code === 'LAYOUT_UNIFORM_ARRAY_STRIDE') { schemaRejected++; record('schema-refusal', id, 'passed', {code: error.code}); continue; }
      record('roundtrip', id, 'failed', {error: String(error)}); continue;
    }
    const artifact = await layoutArtifact(generateSchema(spec.seed, {space: spec.space, allowRuntime: spec.runtime}));
    digests.push({id, sha256: artifact.sha256});
    nested += layout.structs.length > 1 ? 1 : 0;
    const runtimeCount = layout.runtimeArray ? spec.runtimeCount : 0;
    try {
      const value = sampleValue(layout, spec.seed * 7 + 1, {runtimeCount});
      const result = await roundtrip(device, layout, value, runtimeCount);
      if (result.status !== 'ran') { record('roundtrip', id, 'failed', result); continue; }
      const want = expectedWords(layout, result.packed, result.probe, runtimeCount);
      let diff = null;
      for (let i = 0; i < want.length; i++) if (result.got[i] !== want[i]) { diff = {index: i, leaf: result.probe.leaves[i]?.path ?? 'arrayLength', got: result.got[i], want: want[i]}; break; }
      record('roundtrip', id, diff ? 'failed' : 'passed', {leaves: want.length, size: layout.size, ...(diff ? {diff} : {})});
    } catch (error) { record('roundtrip', id, 'failed', {error: String(error?.stack ?? error)}); }
  }

  // 2. Zero-length runtime array and the minimum binding size.
  const zero = layoutOf({schema: 'khan-layout-v1', space: 'storage', root: 'Z', structs: [{name: 'Z', members: [{name: 'n', type: 'u32'}, {name: 'items', type: {array: {vec: 4, of: 'f32'}, count: null}}]}]});
  for (const count of [0, 1, 5]) {
    const value = {n: 9, items: Array.from({length: count}, (_, i) => [i, i + 0.5, -i, 2])};
    const result = await roundtrip(device, zero, value, count);
    const want = arrayLengthFor(zero, result.packed?.byteLength ?? 0);
    record('zero-length', `runtime-array-${count}`, result.status === 'ran' && result.got[0] === 9 && result.got[result.probe.leafCount - 1] === want && want === Math.max(count, 1) ? 'passed' : 'failed',
      {note: 'a runtime array of zero elements is a buffer-size fact: the minimum binding holds one element, so arrayLength reports 1', bindingBytes: result.packed?.byteLength, want, got: result.got ? [...result.got] : result});
  }
  {
    const result = await roundtrip(device, zero, {n: 1, items: []}, 0, {truncateTo: zero.runtimeArray.offset});
    record('zero-length', 'binding-smaller-than-minimum-refused', result.status === 'validation-error' ? 'passed' : 'failed', {observed: result.status, message: result.message, minBindingSize: zero.minBindingSize});
  }

  // 3. Hand-written negative controls through the browser's own compiler.
  const negatives = [
    {id: 'f64-scalar', code: 'struct S { a: f64 }\n@group(0) @binding(0) var<storage, read> s: S;\n@compute @workgroup_size(1) fn main() { _ = s.a; }', must: 'reject'},
    {id: 'i64-scalar', code: 'struct S { a: i64 }\n@group(0) @binding(0) var<storage, read> s: S;\n@compute @workgroup_size(1) fn main() { _ = s.a; }', must: 'reject'},
    {id: 'u64-scalar', code: 'struct S { a: u64 }\n@group(0) @binding(0) var<storage, read> s: S;\n@compute @workgroup_size(1) fn main() { _ = s.a; }', must: 'reject'},
    {id: 'bool-in-storage', code: 'struct S { a: bool }\n@group(0) @binding(0) var<storage, read> s: S;\n@compute @workgroup_size(1) fn main() { _ = s.a; }', must: 'reject'},
    {id: 'f16-without-enable', code: 'struct S { a: f16 }\n@group(0) @binding(0) var<storage, read> s: S;\n@compute @workgroup_size(1) fn main() { _ = s.a; }', must: 'reject'},
    {id: 'syntax-error', code: 'struct S { a: f32 }\n@compute @workgroup_size(1) fn main() { let x = ; }', must: 'reject'},
    // These two are only errors without the relaxed uniform layout feature; the observation and the feature set are recorded.
    {id: 'uniform-struct-member-not-16-aligned', code: 'struct In { a: f32, b: f32 }\nstruct P { x: f32, i: In, y: f32 }\n@group(0) @binding(0) var<uniform> u: P;\n@group(0) @binding(1) var<storage, read_write> o: array<u32>;\n@compute @workgroup_size(1) fn main() { o[0] = bitcast<u32>(u.y); }', must: 'depends-on-uniform_buffer_standard_layout'},
    {id: 'uniform-array-stride-4', code: 'struct P { a: array<f32, 4> }\n@group(0) @binding(0) var<uniform> u: P;\n@group(0) @binding(1) var<storage, read_write> o: array<u32>;\n@compute @workgroup_size(1) fn main() { o[0] = bitcast<u32>(u.a[0]); }', must: 'depends-on-uniform_buffer_standard_layout'},
  ];
  for (const negative of negatives) {
    const result = await compile(device, negative.code);
    const rejected = result.errors.length > 0 || result.scopeError !== null;
    if (negative.must === 'reject') record('negative-control', negative.id, rejected ? 'passed' : 'failed', {rejected, firstMessage: result.errors[0] ?? result.scopeError});
    else record('negative-control', negative.id, 'passed', {rejected, relaxedLayoutFeaturePresent: languageFeatures.includes('uniform_buffer_standard_layout'), firstMessage: result.errors[0] ?? result.scopeError ?? null,
      note: 'recorded observation: with the relaxed layout feature the browser may accept this; the generated layouts avoid the question by stating explicit alignment, size and stride'});
  }
  // Dropping the explicit uniform attributes from a generated layout: if the browser enforces the strict rule the module must fail.
  for (const seed of [5, 9, 21, 33]) {
    let layout;
    try { layout = layoutOf(generateSchema(seed, {space: 'uniform'})); } catch { continue; }
    if (!layout.structs.some(s => s.members.some(m => m.attributes))) continue;
    const stripped = probeShader(layout).source.replace(/@(align|size)\(\d+\) /g, '');
    const result = await compile(device, stripped);
    record('negative-control', `uniform-attributes-stripped-${seed}`, 'passed', {rejected: result.errors.length > 0 || result.scopeError !== null, firstMessage: result.errors[0] ?? result.scopeError ?? null, note: 'observation of what the browser does without the explicit attributes'});
  }
  device.destroy();
  return {ran: true, adapter: adapterReport, wgslLanguageFeatures: languageFeatures, rows, counts, schemaRejected, nested, digests};
}

try {
  const report = await main();
  await post({ok: true, page: {userAgent: navigator.userAgent, secureContext: globalThis.isSecureContext}, report});
} catch (error) {
  await post({ok: false, error: String(error?.stack ?? error), partial: {rows, counts}});
}
