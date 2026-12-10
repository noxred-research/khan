/** Instrumented lifecycle double. Its CPU arithmetic is NOT shader validation or GPU performance evidence. */
export function createFakeGpu(options = {}) {
  const calls = [], pending = [], pendingMaps = [], pendingPipelines = [], buffers = new Set(), scopes = [], listeners = new Map();
  const record = (name, detail) => calls.push({ name, detail });
  const limits = { maxComputeWorkgroupSizeX: 256, maxComputeWorkgroupSizeY: 256, maxComputeWorkgroupSizeZ: 64, maxComputeInvocationsPerWorkgroup: 256, maxComputeWorkgroupStorageSize: 16384, maxStorageBuffersPerShaderStage: 8, maxUniformBuffersPerShaderStage: 12, maxUniformBufferBindingSize: 65536, maxBufferSize: 1024 * 1024, maxStorageBufferBindingSize: 1024 * 1024, maxComputeWorkgroupsPerDimension: 65535, maxBindingsPerBindGroup: 1000, minStorageBufferOffsetAlignment: 256, ...options.limits };
  let resolveLost;
  const lost = new Promise(resolve => { resolveLost = resolve; });
  let mapCalls = 0, unmapCalls = 0, completionCalls = 0;
  const fake = { calls, buffers, holdCompletion: false, rejectCompletion: false, rejectCompletionAt: 0, rejectWriteAt: 0, copyFaultValue: undefined, rejectMap: false, holdMap: false, rejectUnmap: false, rejectMapAt: 0, rejectUnmapAt: 0, holdPipeline: false, faultLane: undefined, nextScopeError: null, failDispatch: false, failShader: false, failPipeline: false, finish() { this.holdCompletion = false; for (const resolve of pending.splice(0)) resolve(); }, finishMap() { this.holdMap = false; for (const resolve of pendingMaps.splice(0)) resolve(); }, finishPipeline() {this.holdPipeline = false; for (const resolve of pendingPipelines.splice(0)) resolve();}, lose() { resolveLost({ reason: 'unknown' }); }, uncaptured() { listeners.get('uncapturederror')?.({ error: { message: 'test uncaptured' } }); } };
  const queue = {
    writeCalls: 0,
    writeBuffer(buffer, offset, source) {
      record('writeBuffer', { offset, size: source.byteLength });
      this.writeCalls++;
      if (fake.rejectWriteAt === this.writeCalls) throw new Error('Injected queue write failure');
      if (!(buffer.usage & 8) || buffer.destroyed) throw new Error('Invalid upload usage');
      const bytes = source instanceof ArrayBuffer ? new Uint8Array(source) : new Uint8Array(source.buffer, source.byteOffset, source.byteLength);
      buffer.bytes.set(bytes, offset);
    },
    submit(commands) {
      record('submit');
      for (const command of commands) for (const op of command.ops) {
        if (op.kind === 'clear') {
          if (!(op.buffer.usage & 8) || op.buffer.destroyed || op.offset % 4 || op.size % 4) throw new Error('Invalid clear usage');
          op.buffer.bytes.fill(0, op.offset, op.offset + op.size);
        } else if (op.kind === 'copy') {
          if (!(op.source.usage & 4) || !(op.destination.usage & 8)) throw new Error('Invalid copy usage');
          op.destination.bytes.set(op.source.bytes.subarray(op.from, op.from + op.length), op.to);
          if (fake.copyFaultValue !== undefined && op.source.label === 'Khan fault') new DataView(op.destination.bytes.buffer).setUint32(op.to, fake.copyFaultValue, true);
        } else if (op.pipeline.entryPoint === 'khan_transpose') {
          if (typeof options.transposeModel !== 'function') throw new Error('No independent CPU protocol model registered for transpose artifact');
          options.transposeModel({buffers: op.bindings.entries.map(entry => entry.resource.buffer), groups: op.groups});
        } else if (op.pipeline.entryPoint === 'khan_tile_matmul') {
          if (typeof options.tileMatmulModel !== 'function') throw new Error('No independent CPU protocol model registered for tile matmul artifact');
          options.tileMatmulModel({buffers: op.bindings.entries.map(entry => entry.resource.buffer), groups: op.groups});
        } else if (op.pipeline.entryPoint === 'khan_softmax') {
          if (typeof options.softmaxModel !== 'function') throw new Error('No independent CPU protocol model registered for softmax artifact');
          options.softmaxModel({buffers: op.bindings.entries.map(entry => entry.resource.buffer), groups: op.groups});
        } else if (op.pipeline.entryPoint === 'khan_histogram_u32_w64') {
          if (typeof options.histogramModel !== 'function') throw new Error('No independent CPU protocol model registered for histogram artifact');
          record('histogramCpuModel');
          options.histogramModel({buffers: op.bindings.entries.map(entry => entry.resource.buffer), groups: op.groups});
        } else if (op.pipeline.entryPoint?.startsWith('khan_dag_')) {
          if (typeof options.collectiveDagModel !== 'function') throw new Error('No independent CPU protocol model registered for tensor collective artifact');
          options.collectiveDagModel({entryPoint: op.pipeline.entryPoint, buffers: op.bindings.entries.map(entry => entry.resource.buffer), groups: op.groups});
        } else if (op.pipeline.code?.startsWith('// khan.collective modulo-add-u32-w64-0\n')) {
          if (typeof options.collectiveModel !== 'function') throw new Error('No independent CPU protocol model registered for collective artifact');
          record('collectiveCpuModel');
          const bound = op.bindings.entries.map(entry => entry.resource.buffer);
          options.collectiveModel({buffers: bound, groups: op.groups});
          if (fake.faultLane !== undefined) new DataView(bound[5].bytes.buffer).setUint32(0, fake.faultLane, true);
        } else if (op.pipeline.code?.includes('// khan.abi ')) {
          const line = op.pipeline.code.split('\n').find(line => line.startsWith('// khan.abi '));
          const reflection = JSON.parse(line.slice('// khan.abi '.length)).reflection;
          if (typeof options.kernelModel !== 'function') throw new Error('No independent CPU model registered for compiler artifact');
          record('compilerKernelCpuModel', {entryPoint: reflection.entryPoint});
          options.kernelModel({reflection, buffers: op.bindings.entries.map(entry => entry.resource.buffer), groups: op.groups});
          if (fake.faultLane !== undefined) {
            const fault = op.bindings.entries[reflection.faultProtocol.binding].resource.buffer;
            new DataView(fault.bytes.buffer).setUint32(0, fake.faultLane, true);
          }
        } else {
          const [x, y, params] = op.bindings.entries.map(entry => entry.resource.buffer);
          const view = new DataView(params.bytes.buffer), a = view.getFloat32(0, true), length = view.getUint32(4, true);
          const xx = new Float32Array(x.bytes.buffer), yy = new Float32Array(y.bytes.buffer);
          for (let i = 0; i < length; i++) yy[i] = Math.fround(Math.fround(a * xx[i]) + yy[i]);
        }
      }
      options.onSubmit?.(fake);
    },
    onSubmittedWorkDone() {
      record('onSubmittedWorkDone');
      completionCalls++; options.onCompletion?.(fake, completionCalls);
      if (fake.rejectCompletionAt === completionCalls) return Promise.reject(new Error('Injected later completion failure'));
      if (fake.rejectCompletion) return Promise.reject(new Error('Unknown completion'));
      if (fake.holdCompletion) return new Promise(resolve => pending.push(resolve));
      return Promise.resolve();
    },
  };
  const device = {
    limits: { ...limits, ...options.grantedLimits }, features: new Set(options.features ?? []), queue, get lost() { record('lostObserved'); return lost; },
    addEventListener(name, callback) { listeners.set(name, callback); },
    pushErrorScope(filter) { record('pushErrorScope', filter); scopes.push(filter); },
    async popErrorScope() {
      record('popErrorScope'); const filter = scopes.pop();
      if (filter === 'validation' && fake.nextScopeError) { const error = fake.nextScopeError; fake.nextScopeError = null; return error; }
      return null;
    },
    createBuffer(descriptor) {
      record('createBuffer', descriptor);
      if (typeof options.bufferHook === 'function') {const existing = options.bufferHook(descriptor, fake); if (existing) return existing;}
      const buffer = {
        ...descriptor, bytes: new Uint8Array(descriptor.size), state: 'unmapped', destroyed: false,
        async mapAsync(mode, offset, size) {
          record('mapAsync', { mode, offset, size });
          if (mode !== 1 || !(this.usage & 1) || offset % 8 || size % 4 || this.state !== 'unmapped') throw new Error('Invalid mapping');
          this.state = 'pending';
          mapCalls++;
          options.onMap?.(fake, mapCalls);
          if (fake.rejectMap || fake.rejectMapAt === mapCalls) { this.state = 'unmapped'; throw new Error('Injected mapping failure'); }
          if (fake.holdMap) await new Promise(resolve => pendingMaps.push(resolve));
          if (this.destroyed) {this.state = 'destroyed'; throw new Error('Buffer destroyed while mapping');}
          this.state = 'mapped';
        },
        getMappedRange(offset, size) { record('getMappedRange'); if (this.state !== 'mapped') throw new Error('Not mapped'); return this.bytes.buffer.slice(offset, offset + size); },
        unmap() { record('unmap'); unmapCalls++; if (fake.rejectUnmap || fake.rejectUnmapAt === unmapCalls) throw new Error('Injected unmap failure'); this.state = 'unmapped'; },
        destroy() { record('destroyBuffer'); this.destroyed = true; this.state = 'destroyed'; },
      };
      buffers.add(buffer); return buffer;
    },
    createShaderModule(descriptor) {
      record('createShaderModule', descriptor);
      return { code: descriptor.code, async getCompilationInfo() { return { messages: fake.failShader ? [{ type: 'error', message: 'Injected WGSL error' }] : [] }; } };
    },
    async createComputePipelineAsync(descriptor) {
      record('createComputePipelineAsync', descriptor);
      if (fake.failPipeline) throw new Error('Injected pipeline failure');
      if (fake.holdPipeline) await new Promise(resolve => pendingPipelines.push(resolve));
      return { code: descriptor.compute.module.code, entryPoint: descriptor.compute.entryPoint, getBindGroupLayout(index) { record('getBindGroupLayout', index); return { index }; } };
    },
    createBindGroup(descriptor) { record('createBindGroup', descriptor); return descriptor; },
    createCommandEncoder() {
      record('createCommandEncoder'); const ops = [];
      return {
        beginComputePass() {
          record('beginComputePass'); let bindings, pipeline;
          return {
            setPipeline(value) { record('setPipeline'); pipeline = value; },
            setBindGroup(index, value) { record('setBindGroup', index); bindings = value; },
            dispatchWorkgroups(x, y, z) { record('dispatchWorkgroups', { x, y, z }); if (fake.failDispatch) throw new Error('Injected dispatch failure'); if (!pipeline || !bindings || y < 1 || z < 1 || z !== 1 && pipeline.entryPoint !== 'khan_tile_matmul' || y !== 1 && !['khan_transpose', 'khan_tile_matmul', 'khan_softmax'].includes(pipeline.entryPoint)) throw new Error('Invalid dispatch'); ops.push({ kind: 'compute', bindings, pipeline, groups: [x,y,z] }); },
            end() { record('endComputePass'); },
          };
        },
        clearBuffer(buffer, offset = 0, size = buffer.size - offset) { record('clearBuffer', { offset, size }); ops.push({ kind: 'clear', buffer, offset, size }); },
        copyBufferToBuffer(source, from, destination, to, length) { record('copyBufferToBuffer', { from, to, length }); ops.push({ kind: 'copy', source, from, destination, to, length }); },
        finish() { record('finishEncoder'); return { ops }; },
      };
    },
    destroy() { record('destroyDevice'); resolveLost({ reason: 'destroyed' }); },
  };
  if (options.lostAtRequest) resolveLost({ reason: 'unknown' });
  const adapter = { features: new Set(options.features ?? []), limits: options.adapterLimits ?? limits, ...(options.isFallbackAdapter === undefined ? {} : { isFallbackAdapter: options.isFallbackAdapter }), ...(options.adapterInfo === undefined ? {} : { info: options.adapterInfo }), async requestDevice(descriptor) { record('requestDevice', descriptor); if (options.rejectDevice) throw new Error('Denied device'); return device; } };
  fake.gpu = { async requestAdapter(descriptor) { record('requestAdapter', descriptor); return options.noAdapter ? null : adapter; } };
  return fake;
}
