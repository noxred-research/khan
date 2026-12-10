// Engine-neutral pieces of `numeric-selftest@v1`: WGSL generation, input packing and result encoding. The only GPU
// dependency is the `device` passed to `runOperation`, so the pure parts are unit-tested in Node and the dispatch runs
// in a real browser page (numeric-selftest-page.mjs). Expected values and error analysis live in
// khan/tools/numeric_selftest.py; this file never judges a result.

export const WORKGROUP = 64;
const BUILTIN = {sin: 'sin', cos: 'cos', exp: 'exp', log: 'log', inverseSqrt: 'inverseSqrt', sqrt: 'sqrt', fma: 'fma', atan2: 'atan2'};
const ARITY = {sin: 1, cos: 1, exp: 1, log: 1, inverseSqrt: 1, sqrt: 1, fma: 3, atan2: 2};

/** The compute shader for one corpus operation. Inputs are runtime storage data, so nothing can be constant-folded. */
export function wgslFor(spec) {
  const builtin = BUILTIN[spec.op];
  if (!builtin || spec.arity !== ARITY[spec.op]) throw new Error(`unsupported numeric-selftest operation ${spec.id}`);
  const f16 = spec.format === 'f16';
  const args = spec.arity === 1 ? 'a' : spec.arity === 2 ? 'a, b' : 'a, b, c';
  const loads = ['a', 'b', 'c'].slice(0, spec.arity).map((name, index) => f16
    ? `  let ${name} = f16(unpack2x16float(in${index}[i]).x);`
    : `  let ${name} = bitcast<f32>(in${index}[i]);`).join('\n');
  const store = f16 ? `out[i] = bitcast<u32>(f32(${builtin}(${args})));` : `out[i] = bitcast<u32>(${builtin}(${args}));`;
  return `${f16 ? 'enable f16;\n' : ''}@group(0) @binding(0) var<storage, read> in0: array<u32>;
@group(0) @binding(1) var<storage, read> in1: array<u32>;
@group(0) @binding(2) var<storage, read> in2: array<u32>;
@group(0) @binding(3) var<storage, read_write> out: array<u32>;

@compute @workgroup_size(${WORKGROUP})
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
  let i = id.x;
  if (i >= arrayLength(&out)) { return; }
${loads}
  ${store}
}
`;
}

/** One Uint32Array per input column; every column has the operation's sample count (unused columns are zero). */
export function inputColumns(spec) {
  const count = spec.input_bits.length;
  const columns = [new Uint32Array(count), new Uint32Array(count), new Uint32Array(count)];
  spec.input_bits.forEach((row, index) => {
    if (row.length !== spec.arity) throw new Error(`${spec.id}: row ${index} has ${row.length} inputs, expected ${spec.arity}`);
    row.forEach((hex, column) => {
      if (!/^[0-9a-f]+$/.test(hex) || hex.length !== (spec.format === 'f16' ? 4 : 8)) throw new Error(`${spec.id}: malformed input pattern ${hex}`);
      columns[column][index] = parseInt(hex, 16);
    });
  });
  return columns;
}

export const toBase64 = words => {
  const bytes = new Uint8Array(words.buffer, words.byteOffset, words.byteLength);
  let text = '';
  for (let index = 0; index < bytes.length; index += 0x8000) text += String.fromCharCode(...bytes.subarray(index, index + 0x8000));
  return btoa(text);
};

const sha256Hex = async bytes => Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)), byte => byte.toString(16).padStart(2, '0')).join('');

/** Sparse difference of a run from the session's first run, plus the digest the analyzer re-derives: sha256 over operations sorted by id. */
export async function encodeRun(first, run) {
  const differences = {};
  for (const id of Object.keys(run)) {
    const changed = {};
    run[id].forEach((word, index) => { if (word !== first[id][index]) changed[index] = word; });
    if (Object.keys(changed).length) differences[id] = changed;
  }
  const parts = Object.keys(run).sort().map(id => new Uint8Array(run[id].buffer, run[id].byteOffset, run[id].byteLength));
  const joined = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
  let offset = 0;
  for (const part of parts) { joined.set(part, offset); offset += part.length; }
  return {sha256: await sha256Hex(joined), differences};
}

/**
 * Binding layout of a Khan-emitted elementwise WGSL kernel, read from the emitted text itself: `arity` read-only input buffers, one
 * read-write output buffer, the uniform `params` block and the `fault` word. Anything else is refused, never guessed.
 */
export function khanLayout(wgsl, arity) {
  const buffers = [...wgsl.matchAll(/@group\(0\) @binding\((\d+)\) var<storage, (read|read_write)> b(\d+): array<f32>;/g)]
    .map(match => ({binding: Number(match[1]), access: match[2], index: Number(match[3])}));
  const uniform = /@group\(0\) @binding\((\d+)\) var<uniform> params: Params;/.exec(wgsl);
  const fault = /@group\(0\) @binding\((\d+)\) var<storage, read_write> fault: atomic<u32>;/.exec(wgsl);
  const entry = /fn (khan_kernel_[0-9a-f]+)\(/.exec(wgsl);
  if (buffers.length !== arity + 1 || !uniform || !fault || !entry) throw new Error(`unexpected Khan WGSL layout: ${buffers.length} buffers, uniform=${!!uniform}, fault=${!!fault}`);
  buffers.forEach((buffer, position) => {
    if (buffer.binding !== position || buffer.index !== position) throw new Error('Khan WGSL buffer bindings are not dense and in order');
    if (buffer.access !== (position < arity ? 'read' : 'read_write')) throw new Error('Khan WGSL buffer access does not match the in/in/inout kernel shape');
  });
  return {entry: entry[1], buffers, uniform: Number(uniform[1]), fault: Number(fault[1])};
}

/** Dispatch a Khan-emitted kernel over the corpus inputs; the fault word must come back unchanged. */
export async function runKhanOperation(device, spec, kernel, pipelineCache) {
  const layout = khanLayout(kernel.wgsl, spec.arity);
  const columns = inputColumns(spec).slice(0, spec.arity);
  const count = spec.input_bits.length;
  const buffers = columns.map(column => {
    const buffer = device.createBuffer({size: column.byteLength, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST});
    device.queue.writeBuffer(buffer, 0, column);
    return buffer;
  });
  const output = device.createBuffer({size: count * 4, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC});
  const params = device.createBuffer({size: kernel.parameterBytes, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST});
  device.queue.writeBuffer(params, 0, new Uint32Array([count, ...new Array(kernel.parameterBytes / 4 - 1).fill(0)]));
  const fault = device.createBuffer({size: 4, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC | GPUBufferUsage.COPY_DST});
  device.queue.writeBuffer(fault, 0, new Uint32Array([0xffffffff]));
  const staging = device.createBuffer({size: count * 4 + 4, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST});
  let entry = pipelineCache.get(spec.id);
  if (!entry) {
    const layoutEntries = [...layout.buffers.map(buffer => ({binding: buffer.binding, visibility: GPUShaderStage.COMPUTE, buffer: {type: buffer.access === 'read' ? 'read-only-storage' : 'storage'}})),
      {binding: layout.uniform, visibility: GPUShaderStage.COMPUTE, buffer: {type: 'uniform'}}, {binding: layout.fault, visibility: GPUShaderStage.COMPUTE, buffer: {type: 'storage'}}];
    const bindLayout = device.createBindGroupLayout({entries: layoutEntries});
    const module = device.createShaderModule({code: kernel.wgsl});
    const info = await module.getCompilationInfo();
    const errors = info.messages.filter(message => message.type === 'error').map(message => message.message);
    if (errors.length) throw new Error(`${spec.id}: Khan WGSL compile errors: ${errors.join('; ')}`);
    entry = {layout: bindLayout, pipeline: await device.createComputePipelineAsync({layout: device.createPipelineLayout({bindGroupLayouts: [bindLayout]}), compute: {module, entryPoint: layout.entry}})};
    pipelineCache.set(spec.id, entry);
  }
  const group = device.createBindGroup({layout: entry.layout, entries: [...[...buffers, output].map((buffer, binding) => ({binding, resource: {buffer}})),
    {binding: layout.uniform, resource: {buffer: params}}, {binding: layout.fault, resource: {buffer: fault}}]});
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginComputePass();
  pass.setPipeline(entry.pipeline); pass.setBindGroup(0, group);
  pass.dispatchWorkgroups(Math.ceil(count / WORKGROUP));
  pass.end();
  encoder.copyBufferToBuffer(output, 0, staging, 0, count * 4);
  encoder.copyBufferToBuffer(fault, 0, staging, count * 4, 4);
  device.queue.submit([encoder.finish()]);
  await staging.mapAsync(GPUMapMode.READ);
  const all = new Uint32Array(staging.getMappedRange().slice(0));
  staging.unmap();
  for (const buffer of [...buffers, output, params, fault, staging]) buffer.destroy();
  if (all[count] !== 0xffffffff) throw new Error(`${spec.id}: Khan kernel reported a bounds fault at lane ${all[count]}`);
  return all.slice(0, count);
}

/** Dispatch one operation over the corpus inputs and read back the raw result words. */
export async function runOperation(device, spec, pipelineCache) {
  const columns = inputColumns(spec);
  const count = spec.input_bits.length;
  const usageIn = GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST;
  const buffers = columns.map(column => {
    const buffer = device.createBuffer({size: column.byteLength, usage: usageIn});
    device.queue.writeBuffer(buffer, 0, column);
    return buffer;
  });
  const output = device.createBuffer({size: count * 4, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC});
  const staging = device.createBuffer({size: count * 4, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST});
  let entry = pipelineCache.get(spec.id);
  if (!entry) {
    const layout = device.createBindGroupLayout({entries: [0, 1, 2].map(binding => ({binding, visibility: GPUShaderStage.COMPUTE, buffer: {type: 'read-only-storage'}}))
      .concat([{binding: 3, visibility: GPUShaderStage.COMPUTE, buffer: {type: 'storage'}}])});
    const module = device.createShaderModule({code: wgslFor(spec)});
    const info = await module.getCompilationInfo();
    const errors = info.messages.filter(message => message.type === 'error').map(message => message.message);
    if (errors.length) throw new Error(`${spec.id}: WGSL compile errors: ${errors.join('; ')}`);
    const pipeline = await device.createComputePipelineAsync({layout: device.createPipelineLayout({bindGroupLayouts: [layout]}), compute: {module, entryPoint: 'main'}});
    entry = {layout, pipeline};
    pipelineCache.set(spec.id, entry);
  }
  const group = device.createBindGroup({layout: entry.layout, entries: [...buffers.map((buffer, binding) => ({binding, resource: {buffer}})), {binding: 3, resource: {buffer: output}}]});
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginComputePass();
  pass.setPipeline(entry.pipeline); pass.setBindGroup(0, group);
  pass.dispatchWorkgroups(Math.ceil(count / WORKGROUP));
  pass.end();
  encoder.copyBufferToBuffer(output, 0, staging, 0, count * 4);
  device.queue.submit([encoder.finish()]);
  await staging.mapAsync(GPUMapMode.READ);
  const result = new Uint32Array(staging.getMappedRange().slice(0));
  staging.unmap();
  for (const buffer of [...buffers, output, staging]) buffer.destroy();
  return result;
}
