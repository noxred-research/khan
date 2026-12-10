# Browser GPU runtime — local implementation

This is an original, dependency-free WebGPU adapter for the fixed SAXPY kernel, actual compiler-generated `elementwise-wgsl-0` packages, and the separate optional `common32-gpu-v1` VM host. It implements host resource ownership, typed binding/packing, dispatch, fault/readback and error paths. It does **not** certify a browser/device or claim hardware authentication, constant-time execution or GPU performance. A frozen elementwise baseline has physical-device evidence; the new GPU VM and browser-local source compiler do not inherit that evidence.

Run the lifecycle suite from the repository root:

```sh
cargo build --manifest-path khan/Cargo.toml
node --test --test-isolation=none khan/web/test/runtime.test.mjs
```

The instrumented adapter executes the production API path and checks allocation roles, packing, pipeline creation, binding, dispatch, queue completion and readback. Compiler tests build actual CLI sources and validate produced files with installed Naga 30.0.0. The adapter's independent registered arithmetic models run on the CPU; they do not execute WGSL. Offline Naga validation, protocol/model arithmetic and real-device observations are separate evidence. A dedicated private Chrome 155 loopback environment exercised the frozen production elementwise path on physical NVIDIA hardware; see the scoped record below. Environment skips in instrumented tests do not negate that separate observation or establish a new one.

## API

`GpuRuntime.create({gpu, budgetBytes, maxQueuedJobs, requiredFeatures})` requests an adapter/device and checks **granted** features and limits. Default `gpu` is `navigator.gpu`; tests inject the instrumented fake. Errors have a stable `GpuRuntimeError.code` and retain the original cause where useful.

For generated packages, pass `kernelPackage` to creation so required workgroup/storage/uniform/binding minima come from its validated reflection. Every later compiler submission checks actual granted limits again. Extra constructor bounds are `maxResourceHandles` (default 4096, includes private/empty resources) and `maxKernelPackages` (default 32 cached pipelines). `maxQueuedJobs` also bounds queued allocation requests, so requests waiting behind a compute job do not form an unlimited allocation queue.

Resource methods:

- `await createStorage({byteLength})` returns an opaque resource handle with storage/upload/readback-source usage.
- `await createUniform({byteLength})` returns a separate uniform/upload handle. It cannot be passed as storage.
- `await write(handle, Uint8Array, {byteOffset})` copies input immediately, checks alignment/range and waits for upload completion/error scopes. Full initialization is required before reading/dispatching; a partial first write does not initialize the entire buffer.
- `await read(handle, {byteOffset, byteLength})` uses internal MAP_READ/COPY_DST staging, waits for completion, maps, copies, unmaps and returns an owned `Uint8Array`. Mapping offsets are internal and always zero; storage-copy offsets/lengths must be multiples of four.
- `dispose(handle)` refuses leased/quarantined handles. `destroy()` terminates this runtime and destroys its resources; it does not enable reuse of old handles.
- `inspect(handle)` and `snapshot()` expose copied metadata only, including validity, lease counts, generation and last failure. They never expose a GPUBuffer or GPUDevice.

`submitSaxpy({x, y, a, length})` returns a handle immediately with `wait()`, `snapshot()`, `abandon()` and `cancel()`. The inputs must be distinct initialized storage resources from this runtime. `cancel()` succeeds only while recorded, before scheduled execution; afterward it marks the result unwanted and returns false. Cancellation and abandonment do not promise interruption of GPU work.

The fixed shader and reflection are in `shaders/`. `saxpy.mjs` embeds the browser-importable source; the `.wgsl` and `.reflect.json` fixtures are checked for exact agreement. Parameters are 16 bytes: f32 `a`, u32 length, zeroed padding. Each dispatch uses `(ceil(length/64), 1, 1)` groups, checked against the device limit. Zero length submits no GPU work. There are no data-dependent barriers or unbounded loops. The lower-level shader follows WGSL f32 behavior; no cross-device bitwise contract is promised.

## Compiler package consumption

`loadKernelPackage(wgslBytes, reflection, {sha256})` in `kernel-package.mjs` requires an explicit digest from a trusted artifact contract, snapshots the bytes/reflection before hashing, checks the closed versioned ABI and returns an opaque package. It accepts only bounded UTF-8 WGSL carrying one `// khan.abi` semantic record that matches every reflection field. The final WGSL hash includes that record. Changing only sidecar storage/parameter types, access, layout, limits, dispatch or numeric assumptions under unchanged shader bytes cannot pass. Unknown fields and forged profiles fail. The compiler's local `.gpu.json` receipt pins final WGSL and reflection bytes; a receipt/digest is integrity data, not producer authentication or proof that arbitrary self-declared WGSL came from checked Khan IR. Obtain producer/digest trust independently. There is no raw-WGSL submission or raw GPUDevice/GPUBuffer API here.

The adapter consumes the exact [`gpu-scalars-le-0` layout](../docs/spec/gpu.md): logical length at offset 0, scalars at 4+4i, size rounded to 16 bytes, zeroed padding, and bool encoded as canonical u32 0/1. Bool is a scalar parameter type; storage bool is rejected. `packKernelParameters` checks dense scalar values and writes little-endian bytes. Package/schema errors have `KernelPackageError.code` (`KERNEL_SCHEMA`, `KERNEL_DIGEST`, `KERNEL_ABI`, `KERNEL_PACKAGE`, `KERNEL_PARAMETERS`).

- `await createTypedStorage({elementType: 'f32'|'i32'|'u32', length})` returns an opaque device-local typed handle. Positive allocations begin uninitialized. A logical empty handle is initialized metadata and allocates no GPU buffer; it still consumes the handle quota.
- `write` requires explicitly packed bytes and checks finite f32 values before upload. Full initial writes establish valid storage. `readTyped` returns a new owned typed array decoded from little-endian readback bytes.
- `submitKernel({kernelPackage, bindings, parameters, length, numericDomain})` accepts dense typed handles in reflected data-binding order, matching widths, initialized data, physical disjointness and current device generation. It returns the existing wait/snapshot/abandon/cancel job API. Parameters/handle references are captured before asynchronous work; state and lease admission are checked after caller getters run.

Example flow for the tested compiler SAXPY package, with verified artifact inputs and explicitly acknowledged finite-domain preconditions:

```js
import {loadKernelPackage} from './kernel-package.mjs';
import {GpuRuntime} from './runtime.mjs';

export async function compiledSaxpy({wgslBytes, reflection, trustedSha256, x, y, a, gpu}) {
  if (x.length !== y.length) throw new Error('SAXPY lengths differ');
  const kernelPackage = await loadKernelPackage(wgslBytes, reflection, {sha256: trustedSha256});
  const runtime = await GpuRuntime.create({gpu, kernelPackage});
  const encode = values => {
    const bytes = new Uint8Array(values.length * 4), view = new DataView(bytes.buffer);
    values.forEach((value, i) => view.setFloat32(i * 4, value, true));
    return bytes;
  };
  try {
    const xx = await runtime.createTypedStorage({elementType: 'f32', length: x.length});
    const yy = await runtime.createTypedStorage({elementType: 'f32', length: y.length});
    await runtime.write(xx, encode(x)); await runtime.write(yy, encode(y));
    const result = await runtime.submitKernel({kernelPackage, bindings: [xx, yy], parameters: [a],
      length: x.length, numericDomain: {mode: 'caller-assumed-finite'}}).wait();
    return result.value.outputs[0].bytes;
  } finally {runtime.destroy();}
}
```

This flow assumes the package is the stated SAXPY algorithm and that all float intermediates/results remain finite. Every artifact whose verified IR/declarations use f32 has bound `requiresFloatDomain: true`, including floating temporaries feeding integer outputs. It requires exactly `{mode: 'caller-assumed-finite'}`; missing/unknown/forged grants fail before dispatch. Integer-only packages require no float assumption. Finite uploads and returned float outputs are checked, but this does **not** prove intermediate ranges or numeric equivalence. A GPU overflow may have platform-permitted behavior that output finiteness alone cannot identify. No strict float or hardware qualification is inferred from successful submission. The legacy fixed SAXPY API does not establish a typed finite-output certificate; rewrite its typed output fully before using it as a generated-kernel finite input.

Generated jobs dispatch exactly `(ceil(length/workgroupSizeX), 1, 1)`. They privately allocate distinct uniform, fault and MAP_READ/COPY_DST readback resources after checking peak byte/handle budgets. The allocator rejects any previously claimed physical GPUBuffer before assigning ownership or cleanup authority, including provider-reused data/auxiliary/staging objects. All data/fault/uniform/staging buffers are distinct. There is no idle-time accounting removal or early recycling.

One command encoder executes the kernel then copies the atomic fault word and every written output into owned staging. The fault word starts at u32MAX. After known completion and error checks, the adapter maps/copies/unmaps the fault word; a valid failing lane reports `R005` and invalidates **every** output, even when some lanes already wrote. Only a clean sentinel permits output copies. Nonfinite float outputs, mapping, shader/pipeline, scope or validation errors cannot return valid results. Returned output rows identify binding/name/type and carry independently owned bytes; modifying them cannot change GPU storage. No failure replays the kernel on CPU.

Cancellation can also win while a generated pipeline is compiling, before any GPU submission. After submission it only abandons interest and returns false. Unknown queue completion or unmap/cleanup uncertainty quarantines data and private resources with leases and byte budgets retained; they cannot be disposed/reused until runtime destruction. Normal map rejection with known completion releases safe staging and reports `MAP_FAILED`. Destruction/device loss cannot resurrect later mapping results. Device loss follows its own policy (voided leases, bytes retained until destruction; see below). Zero logical work uses no shader/pipeline, private GPU allocation or dispatch.

## Closed finite-f32 transpose

`loadTransposePackage(bytes, {sha256})` in `transpose-package.mjs` accepts only intrinsic, non-shared `Uint8Array` bytes, bounded to 16,384 bytes. The independently trusted SHA-256 pins the entire actual compiler package. Exact canonical UTF-8 JSON, ordered reflection, fixed shader and profile `transpose-f32-bits-w8-0` must agree. BOMs, alternate encodings, duplicate/unknown fields, modified shader code and forged handles fail. Public snapshots never authorize execution.

Compile exactly `kernel transpose_source(in x Buffer<f32>, inout y Buffer<f32>) { x y tensor.transpose }` with explicit rows/columns specialization. Load the resulting package, create with `GpuRuntime.create({gpu, transposePackage, ...bounds})`, create two disjoint typed f32 storage handles of exactly `rows * columns` elements, fully initialize both, then call `runtime.submitTranspose({transposePackage, bindings: [input, output]})`. Constructor package families are mutually exclusive. Admission rechecks owned identity, generation, initialization, exact type/extent, physical disjointness and granted limits even for empty work.

Normal `write` retains its finite-f32 upload gate. The explicit `await runtime.writeTransposeInput({transposePackage, handle: input, bytes})` route admits a full exact, bounded intrinsic byte upload into idle owned f32 storage matching that verified package's extent. It preserves arbitrary f32 bits and records finiteness honestly; it does not confer a finite-domain grant. `submitTranspose` does not reject `knownFinite: false`: the shader checks actual exponent bits. Existing elementwise `submitKernel` still requires its original finite-input and explicit numeric-domain gates. Use raw `read` to inspect nonfinite input bytes; `readTyped` intentionally retains its finite-f32 check.

The shader transposes u32 bit patterns through an 8×8 tile with padded shared storage and validity flags. It performs no f32 arithmetic or f32 load/store. Successful finite values preserve signed zeros, subnormals, normal minima and finite extrema exactly. Every lane reaches the shared barrier; padding never accesses global elements. Nonfinite inputs atomically select the minimum **source-linear** index, not the first index encountered by a host output-order transpose. A valid failing key reports `COLLECTIVE_FAULT` with `key`, `logicalIndex`, `pass: 0`, `site: 0`, `phase: 'transpose_input'` and `faultClass: 'NonFinite'`. Keys at or above the logical extent, except u32MAX, report `FAULT_PROTOCOL`. Both failures invalidate the entire output and publish no success.

Transpose and the existing u32 tensor DAG share one private planned-job runner. Before asynchronous pipeline work, a nonempty transpose reserves four real private resources: output staging `4L`, uniform 16, fault 4 and fault readback 4 bytes. Private peak is `4L + 24`; public buffers cost `8L`, so total physical peak is `12L + 24`. Empty work uses zero physical bytes, private resources, pipelines and dispatches; its distinct virtual typed handles still count toward the handle quota. The required shared-memory limit remains 544 bytes even for empty package creation.

The shared runner retains leases and actual byte/handle budgets through compilation, queue completion, fault readback, output readback and error scopes. Only a clean sentinel and the last publication checks can return owned output bytes and mark output finite. Cancellation and abandonment can suppress publication after submission but cannot interrupt device work. Unknown completion, queue-write uncertainty or unmap/cleanup uncertainty quarantines all affected resources and retains their leases/budgets. Ordinary map rejection after known completion releases safe resources. Loss, uncaptured errors and destruction cannot resurrect delayed outputs. No replay, reset, CPU fallback or caller reflection authority exists.

Profile hard bounds are 524,280 per dimension, 1,048,576 elements, 16,777,216 physical invocations, 67,108,864 storage-binding bytes and 134,217,728 private/total planned bytes. Runtime/device budgets may narrow these bounds. One nonempty package requires one pipeline and one two-dimensional dispatch.

Focused checks for the integration owner:

```sh
node --test --test-isolation=none khan/web/test/transpose-package.test.mjs khan/web/test/transpose-runtime.test.mjs
node --test --test-isolation=none khan/web/test/runtime.test.mjs khan/web/test/collective-runtime.test.mjs khan/web/test/collective-dag-runtime.test.mjs
```

The focused tests obtain actual source-compiler artifacts through `KHAN_TRANSPOSE_COMPILER` or Cargo. `KHAN_TRANSPOSE_FIXTURES` can instead name a retained directory containing `manifest.json` rows `{rows, columns, file, sha256}`. The fake adapter's independent serial source-order protocol model tests lifecycle, permutation, fault ordering and exact byte ownership; it does **not** execute WGSL or prove the shader's numerical behavior. Physical shader execution and real per-adapter vendor/architecture/fallback provenance require separate retained evidence. No qualification follows from these model tests.

## Optional common32 GPU VM

This is a separate package family, not an `elementwise-wgsl-0` package or a full-language GPU backend. The canonical verifier supplies immutable `VerifiedProgram` to `vm/src/wgsl.rs::emit`, which binds exact image/schema/program/WGSL identities, reflection, reachable stack facts and work limits. `generate.py` and `wgsl_generate.py` derive switch and select-chain shaders from the same canonical instruction schema as CPU dispatch. The select-chain speculates only safe arithmetic/load expressions; selected predicates guard state writes, stores and atomics. It does not promise branchless or constant-time execution.

```js
import {loadGpuVmPackage, createGpuVmSession} from '../vm/web/gpu-host.mjs';

const vmPackage = await loadGpuVmPackage(packageBytes, {sha256: trustedProducerPackageSha256});
const session = await createGpuVmSession({
  vmPackage,
  runtime: null, // Create a session-owned production GpuRuntime.
  launch: {lanes: 1, workgroup_size: 1, workgroups: [1, 1, 1],
    quantum: 64, fuel: 4096, generation: 1},
  memory: {read_only: [], lane_partitioned: [], atomic: []},
  initial: null,
});
try {
  let result = await session.run();
  while (result.observation.status === 'Yielded') {
    result = await session.resume(result.continuation);
  }
  // Accept outputs only when result.observation.status === 'Complete'.
} finally {
  session.dispose();
}
```

The example requires an admitted scalar image needing no guest backing. Package admission copies at most 2,097,152 bytes and requires an independently trusted full-package pin. The JS consumer checks exact schema/reflection/image/code identities but trusts the producer's canonical verifier facts; a digest supplied by an untrusted package is not authority.

`GpuRuntime.create({gpu, vmPackage, ...bounds})` requests the VM's granted limits; `kernelPackage` and `vmPackage` are mutually exclusive constructor choices. An existing production runtime may be passed instead of null. Fixed private-brand runtime operations and one-use host request tokens protect the VM seam from caller-overridden instance methods. The session exposes asynchronous `run()`/`resume(ticket, refill = 0, snapshot?)` and synchronous `snapshot()`, `observation()`, `inspect()`, `cancel()`, `abandon()` and `dispose()`. It never exposes raw buffers, device or runtime resource handles.

The VM uses exact `[lanes,1,1]` dispatch with workgroup size `[1,1,1]`, at most 4,096 lanes, 1,048,576 logical guest words and quantum 65,536, further bounded by image/device limits. Six distinct bindings separate immutable program, read-only guest words, lane-partitioned guest words, atomic-only guest words, private control and private launch data. Program bytes use mapped-at-creation STORAGE-only allocation, with no COPY_DST/COPY_SRC/MAP usage after initialization. Guest offsets cannot address program/control or another lane's partition. Private speculative scratch adds one physical word per lane beyond logical lane memory.

Each quantum reserves slots, mandatory mutable readbacks, scratch/minimum buffers, host copies, observations and checkpoints against dispatch/cumulative quotas of 16,777,216/67,108,864 work units. Repeated snapshots/observations and zero-fuel resumes still cost host work. Refills do not reset quotas. Six bound buffers and three persistent staging buffers count toward byte/handle budgets. This is not hard GPU wall-time preemption or a browser/process-memory bound.

Only the current session's single-use continuation object plus unchanged live checkpoint can resume. Program, format/profile, device/resource generations, full-width revision/fuel and quantum are bound. Serialized/copied tokens or snapshots alone have no authority. Guest memory remains in the live resource set. Queue completion, error scopes and checked control readback precede any completed outputs; faults expose diagnostic memory only. Failed dispatch invalidates the session. Unknown completion/cleanup retains leases, quarantine and budgets. There is no automatic CPU replay or persistent restore; cancellation cannot preempt submitted work.

Full semantics, exact reflection and evidence boundaries are in [common-vm.md](../docs/spec/common-vm.md#optional-common32-webgpu-vm). `make vm-gpu` supplies generation, Naga and Node checks. The 2026-10-14 production browser harness passed 118 differential cases and 48 negative cases on physical NVIDIA Blackwell in Chrome 155, covering both dispatch forms and all 49 GPU-legal opcodes. This is scoped execution evidence, not device or language qualification.

## Separate browser-local source compiler

The browser source compiler is another private Wasm module and fixed module Worker, not the GPU runtime or execution-only common32 Wasm artifact. `createSourceCompiler` exports only direct `compile`/`info`/`dispose`; `createSourceWorker` exports `ready`, `compile`, `run`, `resume`, `cancel` and `dispose`. It compiles actual Legacy source through the existing frontend/checker/KIR/common32 verifier, then the separately pinned CPU VM reverifies the result. It does not produce WGSL or invoke this GPU host.

The only source profile is `legacy-common32-source-v1`: i32/bool scalar entries, at most one output, supported scalar control flow, no calls/aggregates/buffers/floats/GPU. Source is bounded to 65,536 UTF-8 bytes; compiler linear memory to 256 MiB; one Worker operation runs at a time with a 30-second maximum deadline. Both compiler module and embedded producer identity, plus separate VM module, require trusted pins. Current manifest raw/gzip sizes determine whether the 25 MiB static-asset ceiling requires private artifact-worker delivery; the manifest does not prove deployment or process-memory qualification.

See [common-vm-wasm.md](../docs/spec/common-vm-wasm.md#separate-browser-source-compiler) for exact exports, frontend/verification/transfer quotas, manifest/provenance, cancellation and offline proof requirements. The 2026-10-14 external harness disabled Chrome networking and cache after preload; a fresh control fetch failed, then source compilation and separate CPU VM execution returned 37. The retained receipt binds exact artifacts and network observations. The page's self-reported result alone is not offline proof.

## Structured workgroup packages (Proposed `structured-workgroup-0`)

`structured-workgroup-wgsl-0` is a third kernel ABI next to `elementwise-wgsl-0` and `elementwise-atomic-wgsl-0` (`STRUCTURED_KERNEL_ABI` in `kernel-package.mjs`). A consumer that does not know it refuses the package. The reflection is the elementwise one plus a closed `structured` object (profile, `workgroupMemory` rows `{name, element u32|i32, count == workgroupSize[0], bytes == 4*count, initialization}`, `workgroupBytes` = row sum <= 16384 with at most four arrays, `barriers` `{scope, static, perInvocation, control, tailInvocations}` with `perInvocation >= static >= 0`, the fixed loop/global-access/inactive-load/bounds/fault-key/secret-lint strings and `secretRoles`). `requiredLimits` additionally carries `maxComputeWorkgroupStorageSize == max(4, workgroupBytes)`, the build id is `private-sha256-<16 hex>`, `atomics` and per-binding `atomic` flags are absent, f32 scalars/bindings are not admitted, and every data binding is a plain u32/i32 `read` or `read_write` storage binding. Binding layout, 1-D dispatch `ceil(length/WG)`, parameter packing, fault protocol, zero-length no-dispatch and the final-WGSL/reflection equality and SHA binding are unchanged.

`submitKernel` runs these packages like any elementwise package: it requests the reflected limits (including `maxComputeWorkgroupStorageSize`), checks every data binding covers the logical length, dispatches `ceil(length/WG)` workgroups, reads the fault word (the minimum failing active global invocation, outputs invalid) and returns the logical extent of every writable binding. Tail invocations of the last workgroup take part in barriers; their loads are 0 and their stores are skipped.

`node --test khan/web/test/gpu-structured.test.mjs` builds every `examples/gpu-structured` kernel with the CLI and checks the strict schema (mutant matrix), the dispatch/fault/limit protocol on the fake device (an independent JS model; it does not execute WGSL). Real-device execution is `web/qualification/run-webgpu-structured.mjs --khan <khan> --out khan/evidence/web/webgpu-structured` (headed Chrome under xvfb with `--enable-unsafe-webgpu`, so every receipt is `experimental`): six kernels at workgroup sizes 1, 3, 33, 64, 100 and 256 against an independent oracle bit for bit, a 256-word guard region and the inputs checked untouched, `tile-gather` fault cells with exact minimum lanes, a control with every `workgroupBarrier();` deleted (a race may or may not manifest; mismatch counts are observations) and a divergent-barrier control. Naga 30.0.0 does not check barrier uniformity and accepts the divergent text; the browser's own compiler rejects it. The receipts are local observations, not qualification, and make no performance, cross-adapter or constant-time claim.

## Lifecycle guarantees and limits

The scheduler roots each job and acquires resource leases before asynchronous compilation. Losing/abandoning its public handle cannot release the lease. Host reads/writes and disposal are conservatively forbidden while any lease is active. Multiple GPU read leases can coexist; incompatible GPU writes are rejected.

Queue-prefix completion, error-scope outcome and output validity are separate. A completed queue with a validation error still fails the job. If completion is unknown, resources remain quarantined with their leases and allocation budget; they cannot be recycled. A device-loss or uncaptured-error event invalidates the runtime and all handles. Device loss voids every lease of the runtime (a lost device completes no work, so an in-flight job cannot hold a lease and disposal is never blocked); the bytes stay allocated, are never recycled or reused until the runtime is destroyed, and the result of in-flight work, including a pending map, stays unusable. An uncaptured-error event quarantines the runtime's resources and keeps their leases. Recover by creating a new runtime and explicitly restoring authoritative inputs; there is no automatic replay of partial mutations.

Operations are serialized to avoid overlapping asynchronous WebGPU error-scope stacks. This intentionally conservative first scheduler waits for a queue prefix; it makes no per-kernel timing or throughput claim. Budgets bound requested bytes, queued jobs and dispatch dimensions, not browser/process OOM or hard wall-clock GPU execution time.

The surrounding JavaScript realm, browser implementation and device APIs remain trusted. Opaque handles prevent accidental access through this API; they do not create confidentiality against a hostile host controlling WebGPU itself.

## Device negotiation, wipes, pools, recovery and selection (P010-T03, T04, T06 — Proposed, experimental)

* **Limits.** `GpuRuntime.create` requests exactly the artifact's reflected `requiredLimits` (never the adapter maximum) and re-checks the **granted** `device.limits`. A device requested without limits has exactly the WebGPU default limits (`device-limits.mjs` `DEFAULT_LIMITS`); `deviceReport()` returns a frozen log: adapter kind, requested features and limits, the granted values of the requested and the compute limits, selected features and `limitProfile` (`default` when nothing exceeds the defaults, else `raised`). A zero or missing compute limit on the adapter or the granted device refuses with `GPU_REQUIRED` and `details = {reason: 'zero-compute-limit', stage, limits}` **before any device, resource or pipeline exists**; it is a capability failure, so `prefer-gpu` may use a declared equivalent CPU implementation and `gpu-required` throws it.
* **Adapter kind** (`adapter-kind.mjs`) reads only `isFallbackAdapter` (on the adapter or its info) and the sanitized coarse `vendor`/`architecture`; `description`, `device` and `requestAdapterInfo()` are never touched (tested with a throwing proxy). A missing or non-boolean flag is `withheld`.
* **Lost observer first.** The runtime object, and with it the `device.lost` observer, exists before the granted limits are inspected and before any resource is created. A device already lost creates no resource. Loss is reported asynchronously by the engine: the runtime fails closed once it observes it.
* **Hooked allocators.** Every physical buffer must carry exactly its role's usage and size (`USAGE_MISMATCH`): an allocator that adds `COPY_SRC` or `MAP_READ` is detected and the buffer destroyed. A user-authored kernel with a storage binding can still copy that buffer out; the storage role is not a confidentiality boundary (ADR-K029 non-claim, demonstrated in the receipts).
* **Wipe and pools.** `wipe(handle)` clears the whole storage or uniform resource on the device and proves queue completion before the resource is valid again (all zero); the VM program role has no `COPY_DST` and is wiped only by destruction. `createPool({byteLength, capacity, elementType?})` hands out zeroed storage handles; a row returns to the pool only through `release` (idle, completion proven, wipe proven) or leaves through destruction; nothing is reclaimed by age (`gpu-pool.mjs`). A release while GPU work still holds the row stays leased (`LEASE_CONFLICT`); an unproven completion destroys the row (it is quarantined and never reused).
* **Adapters and recovery.** An adapter object yields at most one device (`ADAPTER_CONSUMED`). `GpuRuntime.recover({previous, ...options})` accepts only a lost or faulted runtime, requests a fresh adapter, continues the generation counter and never replays; handles of the lost runtime are foreign to the new one and the caller restores authoritative inputs explicitly.
* **Selection** (`implementation-selection.mjs`): one frozen table (six rows, total order), inputs only the declared policy, the artifact's declared implementations and a probe that only the runtime's own capability attempt mints; a forged probe-shaped object is refused (`FORGED_PROBE`). Nothing is read from the URL, storage, globals or the user agent. A CPU implementation is chosen only with a declared `semantic_equivalence` other than `none`. `runSaxpy` returns `semantic_equivalence` and `selection_order`. Shader, validation, submission, completion, loss and mapping failures are returned and never replayed.
* **Observability.** `SHADER_COMPILE_FAILED` carries frozen `details.diagnostics` (type, line, column, message; at most 32, 256 characters each, never the source). `timings()` is a bounded (256) host-side log of upload, compute, readback and wipe jobs with `totalMs`, `compileMs` and `completeMs`; browsers coarsen the timers and the numbers are single runs on a shared host, not a performance claim.

Real-device evidence: `web/qualification/run-webgpu-runtime.mjs` (receipts in `khan/evidence/web/webgpu-runtime/`) runs these on Chrome 157, Edge 157, Chrome for Testing 158 (RTX 5090) and a SwiftShader software adapter, headed under xvfb with `--enable-unsafe-webgpu` (experimental): exact buffers and error scopes, the dispatch bound at and one above the granted limit, adapter-kind and zero-limit fixtures for every compute limit, lost-observer ordering, a hooked allocator, exfiltration, and on seven GPU paths (SAXPY, a copy kernel, atomic scatter, histogram, transpose, tiled matmul, softmax) leases, ignored jobs, cancellation before and after submit, device loss with recovery, foreign/disposed/destroyed handles and faults. Observed contract detail: elementwise/atomic/histogram jobs complete exactly when abandoned, while the planned transpose/matmul/softmax jobs invalidate their output on abandonment or cancellation and never publish a partial result. Not covered: Safari, mobile, Windows and macOS hosts, non-NVIDIA adapters, memory-pressure and quota conditions, the collective DAG path in this stress, and cross-adapter equivalence.

## Explicit fallback

`runSaxpy({x: Float32Array, y: Float32Array, a, policy, cpuFallback, gpu})` is a copied-input convenience route. Policies are `gpu-required`, `prefer-gpu` and `cpu-only`. An optional fallback must be explicitly injected as `{algorithm: 'saxpy-f32-v1', run}` and return an equal-length Float32Array. The caller must qualify its numerical equivalence; the algorithm label is not proof.

Automatic fallback is considered only for capability/device-creation failures **before computation**. Shader, validation, submission, completion and mapping failures are returned; they never replay on CPU. The result names `backend` and a stable `reason`, with independently owned values. Empty work returns `backend: 'none'` and `EMPTY_WORKLOAD` rather than claiming GPU execution.

## Real-browser probe and remaining gates

`demo.html` provides an explicit user-triggered, real WebGPU-only probe with a known answer and no CPU fallback. Serve `khan/web/` from a trusted loopback HTTP server, then open the local page in a WebGPU browser. Nothing is uploaded or deployed by this module. Earlier sandbox loopback restrictions are not a blanket current browser limitation: a dedicated private Chrome 155.0.8059.39 environment obtained a non-fallback NVIDIA/Blackwell adapter through ANGLE/Vulkan on RTX 5090.

The host uses standard [WebGPU device operations](https://gpuweb.github.io/types/interfaces/GPUDevice), [buffer mapping/readback operations](https://gpuweb.github.io/types/interfaces/GPUBuffer.html) and [granted limits](https://gpuweb.github.io/types/interfaces/GPUSupportedLimits.html). These API references support the host protocol, not environment qualification.

The recovered frozen baseline exercised two actual compiler-generated WGSL packages in four physical dispatch cases: u32 wrapping/ragged lengths 1, 65 and 257, and finite-domain SAXPY length 65. Independent expected values, output hashes, granted limits, CDP driver identity and visual output were retained. Both runtimes destroyed with zero allocated bytes, pending jobs and quarantined resources. See the workstation-recovery record (internal design record, EXECUTION_STATUS). This was the frozen elementwise host, not the new common32 GPU VM, browser source compiler or a replay of the current source wave.

Partial contributions include checked elementwise package consumption in P010-T01/T02/T03/T04, fixed-algorithm fallback in T06, and the optional bounded GPU VM implementation. The physical baseline does not qualify CTS, fault ordering, device loss, other browsers/mobile, complete floating-point domains, performance or hardware authentication. Current GPU VM/compiler integration checks and browser evidence, broader manifest/release coherence, pooling/mapped-state breadth, recovery/checkpoints, reductions/matmul and optional features remain separate open gates. All ADRs remain Proposed; no whole plan task is accepted by these scoped observations.

* **One plan across CPU and GPU** (`execution-plan.mjs`, P011-T02, Proposed): `planExecution({manifest, policy, probe, kernel, cpuEquivalence, host})` imports `selectImplementation` and `SELECTION_TABLE` and, when the table picks the CPU, chooses the CPU feature set with `selectFeatureSet` from the package's own entries, so backend, reason, table order and feature set (with every rejected candidate) are one record. A kernel's `fallback_entry` declares a CPU entry but no equivalence, so the default `cpuEquivalence: 'none'` never qualifies a fallback. There is no adapter input and unknown options are refused: software, withheld and hardware adapters of equal capability plan identically, and `runSaxpy` selects identically for them (`test/execution-plan.test.mjs`).
