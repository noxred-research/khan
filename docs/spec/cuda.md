# Experimental CUDA Driver adapter

`src/cuda.rs` implements an explicit native adapter toward P004-T03/T04,
K010 and K013. It loads a trusted CUDA Driver library at runtime on Linux
x86_64, with no CUDA link dependency or package dependency for CPU builds.
Other platforms return `Unsupported` before native entry. This is a trusted
local unsafe experiment, not a native sandbox or a qualified NVIDIA backend.

## Artifact and environment contract

`CudaRuntime::load(path, options)` is unsafe because opening the selected library
executes native code and its exported functions must obey the CUDA ABI. The
operator, driver, host and compiler tool are trusted. The library path is explicit;
the adapter has no download, alternate backend, CPU replay or Python runtime.

`CudaOptions::experimental_ptx_jit()` explicitly permits driver PTX JIT and denies
native images. It selects device ordinal 0, minimum `cuDriverGetVersion` value
12080, a 16 MiB device allocation budget, 4096 allocation records, 8 streams,
32 retained jobs and 32 modules. `CudaOptions::native_aot()` instead grants native
images, denies driver PTX JIT, and requests minimum driver version 12090 with the
same budgets. These grants are independent; custom options may grant both.
Options granting neither route fail before native entry. The common validation
floor is 12080; the native constructor's 12090 default is not a separate enforced
floor for custom options. Hard limits are 16 MiB, 4096 allocation records,
64 streams, 256 jobs and 64 modules. Callers may choose smaller positive budgets.
These version profiles do not qualify any driver/device combination.

The native definitions were checked against the installed CUDA 12.8 header
(`CUDA_VERSION=12080`, `CUdeviceptr` unsigned 64-bit, pointer context/module/
stream/event/function handles, integer `CUresult`) and NVIDIA's official
[12.8 context](https://docs.nvidia.com/cuda/archive/12.8.0/cuda-driver-api/group__CUDA__CTX.html),
[execution](https://docs.nvidia.com/cuda/archive/12.8.0/cuda-driver-api/group__CUDA__EXEC.html)
and [memory](https://docs.nvidia.com/cuda/archive/12.8.0/cuda-driver-api/group__CUDA__MEM.html)
contracts. Explicit versioned symbols include `cuCtxCreate_v2`,
`cuCtxDestroy_v2`, `cuCtxPopCurrent_v2`, `cuMemAlloc_v2`, `cuMemFree_v2`,
`cuMemcpyHtoD_v2`, `cuMemcpyDtoH_v2`, `cuStreamDestroy_v2` and
`cuEventDestroy_v2`; they do not assume the current unversioned context-creation
signature. The selected context flag is the header's `CU_CTX_SYNC_MEMOPS=0x80`
so owned host transfer bytes cannot outlive nominally synchronous copies.

The runtime owns one context and is neither `Send` nor `Sync`. Creation pushes
that context; construction pops it and verifies the returned context and restored
ambient current context. Individual operations temporarily bind the owned context
and restore the caller's previous current context. The application must not use
the owned context through another unsafe/native API. Context stack restoration
has a stack-aware actual C FFI regression, not only a single-value model.

`load_kernel(&CompiledPtxArtifact)` accepts only the sealed shared checked
compiler result described in [NVPTX](nvptx.md), and requires `allow_driver_jit`.
`load_native_kernel(&CompiledCubinArtifact)` requires `allow_native_images` and
loads the retained native cubin through `cuModuleLoadData`. The latter never
passes PTX to the driver, invokes driver compilation, or falls back to PTX.
Missing or incompatible native images fail before module loading. Native-only
options reject `load_kernel` even when a valid sealed PTX artifact exists.

`load_native_package(&CudaImagePackage, &NvptxArtifact)` checks the expected
source/numeric/ABI/schedule contract, then selects the highest compatible base
target independently of insertion order. Packages contain only sealed cubins,
not PTX members or an arbitrary external fatbin. Native compatibility requires
the same compute-capability major and a device minor at least the target minor.
The PTX route instead requires device capability at least the requested base
target. The allowlist now includes `Sm70`, `Sm80`, `Sm90` and `Sm120`, spelling
`sm_70`, `sm_80`, `sm_90` and `sm_120`. Architecture/family suffix tiers remain
excluded; neither route treats an `a`/`f` image as its base architecture.

Artifacts bind source types/access modes, physical parameter descriptors,
architecture, workgroup size, fault ABI and float-domain requirements. Cubin
production pins ptxas 12.9.86 and validates its real architecture-specific ELF
and launch metadata; [NVPTX](nvptx.md) defines those profiles and exact sidecars.
No loader accepts external PTX/cubin plus claimed reflection as a sealed object.
Hashes identify bytes and provenance; they do not authenticate tools or prove
hardware results. Modules retain their input image until context teardown.

Actual block X/thread limits are checked before loading. Native module rejection
or PTX JIT rejection returns the original Driver result without kernel launch.
The bounded cache binds image digest, image kind, exact reflection and checked
source/numeric/ABI/schedule identity. Byte-identical optimized code cannot erase
distinct integer/float or source contracts. `JobOutput::ptx_sha256` records the
compiler PTX identity for both routes; `cubin_sha256` is `Some` only for native
images. A PTX provenance digest on a native result does not indicate driver JIT.

## Typed resources, submission and results

All `Buffer`, `Stream`, `Kernel` and `Job` tokens are opaque and bound to the
runtime's device generation. Tokens expose no native pointer, context, driver,
module, function or stream handle. The runtime owns the resource table.

A process-wide atomic namespace reserves each positive owner ID before dynamic
library loading or context setup. IDs are never reused, including after failed
loading attempts or context disposal. The final u64 ID may be reserved once;
the namespace then remains exhausted permanently. Further attempts return
`Budget` at `owner-identity` with no Driver code or native entry. Concurrent
reservations cannot wrap to zero or alias a retired runtime. Private tests exercise
the production allocator near exhaustion without resetting the global namespace
or exposing a test override in the public API.

`upload(GpuType, bytes)` supports initialized f32/i32/u32 storage with exact
four-byte elements. Storage bool is rejected. Bytes use little endian on the
selected x86_64 host ABI; f32 uploads must be finite. Positive lengths allocate
and copy through the Driver API; empty storage uses a bounded metadata record
without a device allocation. Before claiming an allocation, the adapter checks
non-null pointers, checked physical ranges and overlap with every live allocation,
including private fault storage. A rejected borrowed/overlapping pointer is never
freed by the failed allocation attempt.

`write` requires complete exact-sized reinitialization; `read` returns owned bytes;
`free` rejects retained allocations. `inspect` and `snapshot` expose only typed
metadata, validity, lease counts, live budgets and runtime state. Caller-provided
descriptors cannot override actual allocation size, element type or identity.

`create_stream` makes a nonblocking stream. `submit(kernel, stream, bindings,
scalars, logical_length, finite_domain)` verifies exact binding/scalar counts,
types, initialization, actual extents, disjoint storage, persistent access leases,
device limits and budgets before launching. Scalar f32/i32/u32/bool values use
four bytes, bool uses canonical u32 0/1, and nonfinite scalar floats are rejected.
The fixed launch is `[ceil(length/blockX),1,1]` with block `[artifactX,1,1]`,
zero dynamic shared memory and no extra launch parameter buffer.

The physical argument order is each storage pointer-u64/length-u64 pair in source
storage order, scalar values in source scalar order, logical length-u32 and final
fault pointer-u64. The sealed producer descriptors determine it; the adapter
never accepts a caller-supplied physical argument array. Logical length is bounded
to 1,048,576 elements. A zero-length submission creates no fault allocation,
event or device launch and returns empty owned output rows when collected.

Artifacts requiring f32, including float temporaries leading to integer outputs,
require `Some(FiniteDomain::CallerAssumedFinite)`. The caller assumes finite
inputs, intermediates and outputs in this unsafe numerical experiment. Uploads
and observed output floats are checked, but neither finite outputs nor a clean
bounds word proves finite intermediate values or correct numerical results.
Integer-only artifacts require no float-domain grant.

Each positive launch owns an initialized private aligned u32 fault allocation,
whose sentinel is u32MAX, and a recorded completion event. `poll` returns `None`
for Driver code 600 (`CUDA_ERROR_NOT_READY`) while retaining all resources.
`wait` uses native event synchronization and may block; no timeout or preemption
is advertised. Successful completion is followed by fault readback before any
output is exposed. A bounds lane invalidates every written output. Outputs are
copied into owned `JobOutput` rows only after all readbacks and native cleanup
succeed; observed nonfinite floats also invalidate every output. A failed output
can be reused only through explicit full reinitialization after its lease ends.

## Lifetime and error states

The submission holds shared leases on `in` storage and exclusive leases on
`inout` storage. Shared input reads are compatible; writes/free are forbidden.
An exclusive lease forbids read/write/free and overlapping submissions on every
stream. A stream with an outstanding job cannot be destroyed. Cross-stream
dependency chaining is not implemented; conflicting work must be collected first.
The runtime owns submissions independently of public job tokens, so losing or
forgetting a token cannot release an allocation or access lease.

`cancel` is a request to discard a result. It does not interrupt GPU work or
establish completion. Leases remain until event completion and cleanup; collection
then returns `Canceled` and leaves written outputs invalid. No automatic replay
or fallback occurs.

`CudaError` preserves `operation` and the original integer `driver_code`; local
validation has `driver_code: None` and identifies a host check rather than claiming
a failing native call. Earlier successful native operations may have occurred,
for example before a host rejects a bounds or numeric readback.
Errors after an attempted launch, event/query/synchronization failure, failed
readback or native cleanup never imply non-submission or completion. The runtime
becomes `Quarantined`, denies access and further work, invalidates pending outputs
and retains allocations, fault storage, events, modules, streams, leases and budget.
This is deliberately conservative even when an earlier completion event succeeded
but a later cleanup call failed. NVIDIA documents that Driver calls may report
errors from earlier asynchronous launches; no error is silently cleared into success.
[Event semantics](https://docs.nvidia.com/cuda/cuda-driver-api/cuda_driver_api/group__CUDA__EVENT.html)

`dispose` releases every owned driver resource itself before it destroys the context:
a healthy runtime first waits for each outstanding job's event (a forgotten job keeps its
leases until teardown, so its work is finished before its buffers go), then destroys the
events, frees every device allocation including private scratch and fault words, unloads
modules and destroys streams, and only then calls context destruction. Every step is
attempted and the first driver failure is returned after the context is gone; a quarantined
runtime releases on a best-effort basis without waiting (its work and state are uncertain) and
does not report the failures again. The runtime counts successful device allocations and frees
(`device_ledger`); after `dispose` they are equal, and `compute-sanitizer --leak-check full`
over the asynchronous-job target reports 0 bytes leaked (before this release path the same run
reported 14 allocations, 2,487,640 bytes, that only context destruction reclaimed). Only a
successful Driver return clears resources and leases; repeated successful disposal is a no-op.
Failed teardown retains state and authority. Drop attempts teardown; if it fails, the native
library reference remains resident rather than unloading code under an uncertain live context.
The safe release boundary is successful context destruction, whose cleanup
contract is documented by [NVIDIA](https://docs.nvidia.com/cuda/archive/12.8.0/cuda-driver-api/group__CUDA__CTX.html).
These limits bound owned device records/work, not process memory, driver internal
allocation, JIT cost or native blocking time.

## Local verification and open qualification gates

```sh
cargo test --manifest-path khan/Cargo.toml --test cuda
cargo test --manifest-path khan/Cargo.toml --test cuda real_system_driver -- --nocapture
cargo clippy --manifest-path khan/Cargo.toml --lib --test cuda -- -D warnings
```

Tests build an independent C shared driver fixture with local Clang and exercise
the actual production `dlopen`/`dlsym` and CUDA FFI calls. Kernel descriptors and
PTX come from the actual checked compiler and installed LLVM `llc`. The fixture
checks argument/launch/lifetime protocol and computes an independent known-source
CPU arithmetic model; it does not interpret PTX or run on a GPU. Tests cover
physical overlap rejection without freeing borrowed allocations, context-stack
balance, identical-PTX/type cache collisions, quotas, zero dispatch, original
errors, cancellation, forgotten tokens, shared inputs, cross-stream exclusive
conflicts, bounds/numeric invalidity and completion/cleanup uncertainty.
Portable allocator unit tests check the terminal owner ID and concurrent exhaustion.
Linux loader tests also use an actual local C shared-library constructor to verify
that exhaustion prevents native entry. The library unit harness is enabled for
these meaningful tests; the empty binary unit harness remains disabled.

Earlier local probe evidence reported `cuInit` code 100
(`CUDA_ERROR_NO_DEVICE`). Later recovered PTX-JIT CUDA dispatch evidence exists;
the earlier probe is not a current claim that this host has no CUDA device.
The separate native-AOT result below does not retroactively qualify either probe.

`tests/cuda_native_images.rs` covers actual LLVM/ptxas artifacts, package
selection and contract rejection, changed deployment bytes, byte-identical
code/type identity and native CLI sidecar isolation. The local 2026-10-14
integration run passed both native cubin ABI unit tests and six native integration
tests; the device test was initially ignored in the normal integration run.
A separate explicit run invoked `sm120_native_aot_integer_and_float` with
`CUDA_DISABLE_PTX_JIT=1`; it passed actual integer and finite-f32 dispatch,
tail lengths 1/65/257, leases, image identities and teardown on an sm_120 GPU (RTX 5090 on 2026-11-14, RTX 5080 on 2026-12-10).
The recorded snapshot has compute capability `(12,0)`, driver version 13040,
state `Disposed` and zero allocations, buffers, streams, jobs and modules.
The test also rejects forced PTX JIT and incompatible native images. These are
narrow observed device results, not qualification of the full profile. Invocation:

```sh
CUDA_DISABLE_PTX_JIT=1 cargo test --manifest-path khan/Cargo.toml --test cuda_native_images sm120_native_aot_integer_and_float -- --ignored --nocapture
```

This native-AOT hardware run does not establish broad numerical qualification,
device-loss recovery, sanitizer results, the full target/image/driver matrix,
native performance or P004 qualification. Neither this run nor C protocol
fixtures and recovered PTX-JIT dispatch close K010/K013.
All ADRs remain Proposed; no whole task is verified and no publication is authorized.
