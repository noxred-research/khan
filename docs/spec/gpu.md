# Experimental elementwise GPU compiler

This is a checked compiler slice toward P010-T01/T04 and K008/K009/K018/K022/K023. It compiles an experimental allocation-free elementwise source profile to WGSL, closed versioned reflection and a private source map. The [WebGPU adapter](../../web/README.gpu.md) consumes the bound compiler artifact through typed owned handles, private fault readback and persistent leases. It also preserves its fixed SAXPY API. The same checked IR now feeds NVIDIA PTX/native cubin and AMDGPU/HSA producers, with explicit CUDA and HIP consumers. These implementations do not complete P010 or the native tracks, implement the tensor/tile track, or qualify a browser/device.

The implementation uses the existing Khan lexer, diagnostics and UTF-8 byte spans, with an independent `kernel` parser in `src/gpu.rs`. Scalar functions and their parser retain their own contracts. One kernel declaration per source is supported:

```khan nonexec reason="kernel source: parsed by the independent gpu kernel front end (khan build --target), not by the scalar checker that khan test uses"
kernel saxpy(in x Buffer<f32>, inout y Buffer<f32>, a f32) {
    y gpu.index
    a x gpu.index gpu.load *
    y gpu.index gpu.load +
    gpu.store
}
```

`gpu.index` identifies the invocation's element index. `gpu.load` consumes `binding index` and returns an element; `gpu.store` consumes `binding index value`. Only the exact proved invocation index can address storage. Locals and stack copies preserve that SSA operand; adding even a zero offset loses the proof and is rejected. The source uses postfix expressions, `let`, `dup`, `swap`, `drop` and eager `select`, whose stack order is `otherwise selected condition`. Every final stack must be empty.

The permanent `examples/saxpy.kh` is tested as this source profile. It is a WGSL build input, not a runnable reference `fn main` example:

```sh
cargo run --manifest-path khan/Cargo.toml -- build khan/examples/saxpy.kh --target webgpu-wgsl --workgroup-size 64 -o khan/target/saxpy.wgsl
naga --capabilities none khan/target/saxpy.wgsl
```

The build writes `saxpy.wgsl`, `saxpy.reflect.json` and `saxpy.gpu.json`, whose receipt records the final WGSL/reflection SHA-256 hashes. A local private map requires an additional explicit `--debug-source-map khan/target/saxpy.private.map.json`; it is never emitted by default. The validator command parses the generated shader and does not dispatch it.

| Item | Initial contract |
| --- | --- |
| Storage | `in` or initialized `inout` `Buffer<f32>`, `Buffer<i32>`, `Buffer<u32>` |
| Scalar parameters | f32, i32, u32, bool; bool wire representation is canonical u32 0/1 |
| Constants | Explicit decimal f32/i32/u32 suffix or true/false; unsuffixed core i64/f64 literals are rejected |
| Float operations | f32 addition, subtraction, multiplication, comparisons and select |
| Integer operations | Comparisons/select; explicit `gpu.add.wrap`, `gpu.sub.wrap`, `gpu.mul.wrap` |
| Checked core integer arithmetic | Rejected rather than silently changed into wrapping arithmetic |
| Local booleans | Equality, inequality, `and`, `or`, select conditions |
| Schedule | X-only workgroups, 1–256 invocations; default 64; no subgroup-width assumption |
| Excluded | out/take bindings, storage bool, i64/f64/f16, casts, division, arbitrary/scatter addressing, loops/branches, recursion/calls, heap allocation, collectives/barriers, subgroup intrinsics, atomics in user source, tiles/tensors, textures and vendor operations |

## Checked IR and legality

`KernelIr` is mutable untrusted input. `verify` infers types and uniformity, checks every earlier SSA operand, storage access mode, invocation-index provenance, identifier/source-span validity and budgets. Only `compile` or `verify` constructs `CheckedKernel`; its IR/type/uniformity views are immutable. Cloning a mutable IR removes that witness and requires verification again. Constants and uniform parameters are uniform; invocation indices/storage loads and their dependent expressions vary by invocation. No communication or collective operation is legal in this profile, including on error paths.

Generated identifiers are numeric or hex-encoded and never reuse source names as WGSL identifiers. Source names such as `array`, `var` and `vec2` cannot inject WGSL keywords. Unsupported types/features produce E0503, typing/SSA failures E0501, parse errors E0500, and exhausted compiler/reference budgets E0502. Layout/descriptor errors use E0504; portable-float reference-domain violations use E0505.

## Bounds, ownership and fault handoff

Each invocation first rejects the logical padded tail without touching data. It then checks physical `arrayLength` for every storage binding before any source load/store. A short binding records the minimum failing logical lane with `atomicMin` in a dedicated atomic-u32 storage word and returns. No collective is skipped because none is permitted. This `bounds-min-lane-v0` fault ABI is experimental: initialize the word to u32MAX, establish queue completion, read the fault word through owned readback, and expose output only when the sentinel remains unchanged and all device/error checks pass. Other lanes may already have written; any fault makes all outputs invalid and forbids silent CPU replay.

The guard uses a real conditional before the access, rather than selecting away an already performed invalid load. The shader's fault coverage is bounds only, not numeric overflow, device loss, aliasing or arbitrary memory errors. Storage bindings require initial valid data even when a kernel appears to overwrite every lane. `out` initialization proofs are deferred.

`plan_dispatch` is a bounded host-descriptor model, not a GPUBuffer certificate. It checks logical extents, checked element-size/offset/total-byte arithmetic, initialized storage, asserted data identities, granted alignment/size/workgroup limits and invocation-index range. A zero length returns no dispatch and requires no GPU allocation. Caller-supplied descriptor identities are not sufficient proof. The separate WebGPU adapter derives identity/device/generation from its owned resource table, checks that each allocation returns a fresh physical buffer, and enforces disjoint data, private uniform/fault and readback staging resources. It observes mapping states and retains leases and budget until completion and cleanup are known; unknown completion quarantines resources. These host protocol operations have instrumented adapter tests, but no browser/device qualification.

The launch is **mandatory one-dimensional**: dispatch ceil(logicalLength/workgroupSizeX) workgroups in X and exactly one in Y and Z. `DispatchPlan::dimensions` returns [X, 1, 1] and reflection's `dispatchContract` records this condition. Workgroup size [X, 1, 1] alone does not constrain dispatch dimensions. An actual consumer must reject any incompatible Y/Z launch before submission; multiple Y/Z workgroups would duplicate id.x and invalidate the disjoint-write proof.

## Numeric qualification boundary

Integer wrapping is explicit and the CPU oracle compares its exact modulo-32-bit results. `Strict` numeric mode is rejected. Portable f32 artifacts require finite inputs **and finite intermediates and outputs**, with algorithm-specific tolerances declared before device qualification; zero signs are numerically equivalent. Finite inputs alone do not prevent overflow. The compiler does not prove intermediate ranges and the bounds fault word does not detect numeric-domain violations. Reflection therefore states `domainProof: not-proved` and `shaderFaultCoverage: bounds-only`. The bound boolean `requiresFloatDomain` is derived from checked value types and f32 declarations, including float temporaries whose final storage outputs are integers. The adapter requires the explicit experimental grant `{mode: 'caller-assumed-finite'}` for these artifacts; this is an unsafe caller precondition, not a proof. Finite uploads and observed readback outputs are checked, but intermediate values are not. Integer-only artifacts require no float grant. The CPU algorithm oracle rejects nonfinite inputs/intermediates with E0505, but that is not a device numeric guard or proof. Browser acceptance requires independent algorithm-domain qualification and numerical validation; queue completion plus a clean bounds word does not establish the finite-domain precondition.

WGSL integer overflow is modulo the concrete type width; floating evaluation allows differences from strict IEEE arithmetic. WGSL layout, `arrayLength`, atomic minimum and numeric rules were checked against the dated [21 September 2026 WGSL draft](https://www.w3.org/TR/2026/CRD-WGSL-20260921/), including [memory layout](https://www.w3.org/TR/2026/CRD-WGSL-20260921/#memory-layouts), [array length](https://www.w3.org/TR/2026/CRD-WGSL-20260921/#array-builtin-functions), [atomic minimum](https://www.w3.org/TR/2026/CRD-WGSL-20260921/#atomic-min), and [floating evaluation](https://www.w3.org/TR/2026/CRD-WGSL-20260921/#floating-point-evaluation). These specification facts do not qualify Khan or a device.

## Artifact and packing schema

`emit(&CheckedKernel, source_name)` returns `GpuArtifact { wgsl, reflection, private_source_map, build_id }`. Reflection uses `schemaVersion: 1`, `kind: khan-wgsl-kernel`, `abiVersion: elementwise-wgsl-0`, `packingSchema: gpu-scalars-le-0`. Its closed fields are:

| Field | Contents |
| --- | --- |
| buildId, entryPoint | Non-authenticating private debug fingerprint; encoded WGSL entry name |
| workgroupSize | [X, 1, 1] |
| dispatchContract | dimensions=1, workgroupsY/Z=1, workgroupsX formula, mandatory=true |
| parameterBytes, parameters | Total rounded size and {name, type, wireType, offset} rows |
| bindings | {group, binding, name, role, access, elementType, elementBytes, usage, initialized} |
| requiredFeatures | Empty baseline list |
| requiredLimits | Exact workgroup, storage/uniform count, uniform size and binding-count minima |
| aliasPolicy | disjoint-storage-bindings |
| numericContract | floatMode, requiresFloatDomain, finiteDomain, domainProof, shaderFaultCoverage, comparison, signedZero, integerMode |
| faultProtocol | kind, binding, initialValue, faultCode, completion, failedOutputs |
| zeroLength | host-no-dispatch-no-allocation |

Data bindings are 0..N−1, uniform Params is N, fault storage is N+1, all at group 0. Storage/fault usage is 140 (STORAGE|COPY_SRC|COPY_DST); uniform usage is 72 (UNIFORM|COPY_DST). Usage reflection does not provide mapping, readback staging, leases or device ownership by itself.

Params stores logical length at offset 0, each scalar at 4+4i, little endian. Bool uses u32 0/1. `@align(16)` on the first WGSL member makes the structure alignment 16; size rounds upward to 16 bytes. The host packer starts with zeroed storage so trailing padding is initialized. Unpacking checks exact size, canonical bools, finite floats and zero padding. Nested structures, vector/array/matrix uniform layouts and general storage packing are not implemented. K023-AC01 therefore remains partial.

Final WGSL includes exactly one reserved `// khan.abi ` JSON comment with `schemaVersion: 1`, `kind: khan-wgsl-abi` and the exact semantic reflection. The loader validates the closed schema and requires semantic equality with the supplied reflection, including `requiresFloatDomain`, before instantiation. It copies and hashes the final WGSL bytes against an explicit trusted digest; the external `.gpu.json` receipt records WGSL and reflection paths/hashes without a self-reference. The record prevents relabeling unchanged shader bytes through metadata alone. A digest and record do not authenticate the compiler or prove arbitrary WGSL came from checked IR: consumers must trust their compiler/artifact source.

Source maps are private debug artifacts, keyed by `private-fnv64-*`. This deterministic FNV fingerprint is not an authentication, integrity or public content-addressing scheme; external provenance records use independently computed SHA-256 hashes. Maps include source name and half-open byte spans for each emitted IR statement. Generated line tracking is linear in emitted text size. CLI builds emit WGSL, `.reflect.json` and the `.gpu.json` receipt; a source map is withheld unless the explicit local `--debug-source-map` option is supplied. Publication still requires its separate approval gate.

## Bounds and actual evidence

Default compilation allows at most 1 MiB source, 4096 IR instructions, four data-storage bindings, 16 scalar parameters and 1 MiB for each artifact component. Default reference evaluation allows 1,048,576 elements and 16,777,216 work units. Before mutation it charges `length × (2 × instructions + storageBindings) + instructions + storageBindings + scalarParameters`, covering instruction execution, scratch reset/initialization, input scans and binding/parameter work. Checked arithmetic rejects overflow. One scratch SSA vector is reused across lanes. These are local work/allocation bounds, not a process-wide memory or time guarantee.

```sh
cargo test --manifest-path khan/Cargo.toml --test gpu
cargo test --manifest-path khan/Cargo.toml --test gpu actual_offline_naga -- --include-ignored
cargo test --manifest-path khan/Cargo.toml --test gpu report_large_emission -- --include-ignored --nocapture
```

The optional validator test requires the actually installed Naga 31.0.1 CLI and runs `naga --capabilities none` on compiler-generated WGSL. In this local environment 11 kernel families at workgroup sizes 1, 64 and 256 pass, including numeric extrema/subnormal/negative-zero literal parsing. This is actual offline shader parsing/validation, **not execution of shader values or browser/driver qualification**. The reference tests execute checked IR algorithms on owned CPU vectors with independent arithmetic expectations. A separate actual Node DataView test checks Rust packing against the emitted reflection. An actual JSON consumer checks private map locations. Timing measurements report emission work without a flaky timing threshold.

Recovered frozen-baseline evidence includes actual WebGPU dispatch and CUDA PTX-JIT dispatch. It does not exercise every current source-wave API or establish native-AOT, HIP or GPU-VM hardware success. GPU value/bit behavior across the full profile, fault readback ordering, device-loss/lease integration, mapped-state handling and typed source-to-browser qualification remain open. Nested packing, reductions/scans, colliding scatter/atomics, tiles/matmul, optional features, native qualification and full cross-target conformance also remain open. This is contributing implementation evidence; it does not close K008/K009/K018/K022/K023 or P010. All ADRs remain Proposed and no whole task is verified.

The local 2026-10-14 integration run subsequently passed the narrow RTX 5090
native-AOT integer/finite-f32 consumer with `CUDA_DISABLE_PTX_JIT=1`,
driver version 13040 and complete teardown. [CUDA](cuda.md) records this new
evidence separately from recovered PTX-JIT results. It does not qualify a
backend, establish HIP/GPU-VM success or verify a whole task.

## Experimental AMDGPU/HSA code-object compiler

`src/amdgpu.rs` adds checked elementwise AMDGPU lowering toward P005-T01.
It consumes the same immutable `CheckedKernel` IR, inferred value types and
uniformity as WGSL/NVPTX. The target-neutral scalar operation emitter is shared
with NVPTX; AMDGPU does not translate or rewrite PTX text. Existing WGSL and
NVPTX target preludes, layouts and reflection contracts remain separate.

The explicit LLVM 23.1.7 allowlist is `gfx900`, `gfx90a`, `gfx942`, `gfx1030`,
`gfx1100` and `gfx1201`. Architecture suffixes, feature strings, other processors
and strict numeric mode are rejected. `gfx900` explicitly disables XNACK;
`gfx90a` and `gfx942` carry the `any` XNACK and SRAMECC setting; the other
profiles do not support either. Code-object version 4 is pinned rather than following LLVM's
default. This is a compiler profile, not a hardware compatibility claim.

The Rust API is
`amdgpu::emit(&CheckedKernel, &AmdOptions { architecture }) -> AmdArtifact`,
then `AmdArtifact::compile_code_object(llc_path, linker_path) ->
CompiledAmdArtifact`. Both artifacts have private fields and read-only getters.
Only the checked producer constructs LLVM/reflection, and only the real tool
pipeline constructs a compiled code-object certificate. The public API exposes
code-object bytes, bound reflection, decoded HSA metadata and tool/input/output
identities. A reflection file or hash is not proof of trusted compilation.

```sh
cargo run --manifest-path khan/Cargo.toml -- build khan/examples/saxpy.kh --target amdgpu --gpu-arch gfx1030 --workgroup-size 64 -o khan/target/saxpy.hsaco
llvm-readobj --file-headers --notes --symbols khan/target/saxpy.hsaco
llvm-objdump -d khan/target/saxpy.hsaco
cargo test --manifest-path khan/Cargo.toml --test amdgpu
```

These commands are the intended local verification path; their inclusion here
does not claim they have run or passed. The build emits `.hsaco`,
`.reflect.json` and `.amdgpu.json`; publication is still separately gated.

### HSA argument, dispatch and fault ABI

The calling convention is `amdgpu_kernel` with target triple
`amdgcn-amd-amdhsa`. Every storage binding contributes an address-space-1
64-bit pointer followed by a physical element length in u64. Scalar arguments
follow in source scalar order: f32 or 32-bit integer wire values; bool uses
canonical u32 0/1 and becomes i1 locally. Logical length is u32, followed by an
address-space-1 pointer to the private fault word. Argument offsets align to
their 4/8-byte scalar alignment; the complete kernarg block aligns to eight
bytes. Padding must be initialized. Reflection lists every offset, size,
alignment, binding and access mode. There are no hidden OpenCL arguments:
`amdgpu-implicitarg-num-bytes` is explicitly zero. The compiler itself supplies
no raw HSA queue adapter. The separate `src/hip.rs` consumer packs arguments
from sealed descriptors and loads/dispatches code objects through HIP.

The mandatory dispatch is X-only, with exact workgroup size `[X,1,1]`,
`ceil(logicalLength/X)` groups in X, and one group in Y/Z. Both
`reqd_work_group_size` and `amdgpu-flat-work-group-size` bind the schedule.
Workgroup/thread intrinsics produce a u64 `blockX * X + threadX` lane.
Off-axis workgroups and lanes outside the logical length return before any
data/fault access. The fixed X multiplier is at most 256, so u32 block indices
cannot overflow that u64 calculation. Every physical storage length is checked
before any source load/store. Only a logically active lane is truncated to u32.

A short binding atomically minimizes the fault word with the failing lane.
The caller must initialize the word to u32MAX, provide aligned initialized
disjoint storage/fault allocations, establish actual HSA dispatch completion,
and read the fault word before accepting outputs. Any fault invalidates all
outputs; no silent CPU replay is allowed. The generated guard cannot prove
caller pointer ownership, actual allocation extents, initialization, absence
of aliasing, correct launch shape or completion. The fault ABI covers bounds
only, not numeric errors, device loss or arbitrary invalid pointers.

### Float and tool pipeline requirements

Supported operations remain finite elementary f32 add/subtract/multiply,
comparisons/select, explicit modulo-32 integer arithmetic and local booleans.
LLVM operations carry no fast, contract, no-wrap or inbounds flags.
`-fp-contract=off` forbids fusion; function attributes request IEEE f32
denormals, IEEE mode, no DX10 clamp, and no unsafe/no-NaN/no-infinity/no-signed-zero
assumptions. The returned code object checks descriptor round-to-nearest-even,
preserve-input/output-denormals and IEEE mode for float artifacts. These
descriptor requests do not qualify a device's subnormal behavior. Portable
finite inputs, intermediates and outputs remain caller assumptions, not range
proofs. Tests inspect separate multiplication/addition instructions rather than
claiming physical numeric execution.

Division, transcendental math, general calls and other unsupported operations
are rejected by the checked profile. No device-library call, fake fallback or
no-op implementation is emitted. The new HIP adapter consumes these self-contained
code objects; it does not silently link installed ROCm bitcode or provide general
ROCm device-library support. AMD execution, numerical tolerances and hardware
qualification remain separate obligations, not outcomes of this compiler slice.

The fixed production pipeline runs exact LLVM/LLD 23.1.7 tools:
`llc -mtriple=amdgcn-amd-amdhsa -mcpu=<allowed> -filetype=obj
-amdhsa-code-object-version=4 -fp-contract=off`, then
`ld.lld -shared --no-undefined`. It reuses the PTX runner's privately created
0700 temporary directory, null stdin, captured output, 30-second per-tool
deadline and bounded artifact/output reads. The shared Linux supervisor lowers
both inherited file-size limits to the caller's per-file budget and terminates
ordinary process-group descendants before reaping the leader. Each
LLVM/reflection/object/code object is bounded to at most 1 MiB and the checked
compiler's smaller budget. Nonblocking regular-file reads reject FIFO outputs.
Temporary files are removed when the owned work directory drops. This is not
a sandbox for privileged/escaping tools or an aggregate disk quota.

Before issuing a certificate, the backend checks ELF64 little-endian AMDGPU/HSA
ABI, code-object version, exact processor/XNACK flags, bounded section/program
tables, executable function, aligned 64-byte kernel descriptor and linked
descriptor entry mapping. The descriptor must point to the named kernel in an
executable load segment. HSA MessagePack metadata is decoded with byte,
collection, node and nesting bounds, then checked for exact target, kernel,
descriptor, argument layout/address spaces, kernarg size and workgroup/wavefront
profile. Undefined symbols, malformed output, unsupported tools, changed tool
or pipeline identities and budget overflow fail with A003; target selection
uses A001 and emission budget exhaustion A002.

The `.amdgpu.json` receipt binds SHA-256 of LLVM, reflection, relocatable object
and final code object, plus canonical tool paths, versions, executable hashes,
fixed argument lists and decoded metadata. Tools and every pipeline file are
rechecked before minting. Compiler/tool binaries remain trusted: owned paths
and identity checks are not a hostile-tool sandbox or proof against a malicious
compiler. This implementation and narrow offline tests do not close P005-T01,
the full P005/P007 tracks, or any whole-task qualification criterion.

The target ABI references are LLVM's [AMDGPU usage guide](https://llvm.org/docs/AMDGPUUsage.html)
and the pinned [LLVM 23.1.7 HSA metadata producer](https://github.com/llvm/llvm-project/blob/llvmorg-23.1.7/llvm/lib/Target/AMDGPU/AMDGPUHSAMetadataStreamer.cpp).
These references describe requested compiler/ABI semantics, not Khan hardware
qualification.

### Sealed ahead-of-time packages

`AmdCodeObjectPackage::new` consumes one to three `CompiledAmdArtifact` images,
with at most 3 MiB of code-object bytes in total. Only the existing checked
producer can construct these images. Empty packages, duplicate targets,
overflow, different checked source identities and different ABI/numeric/schedule
contracts fail with A003. Images retain their allocations and sort by target
name for deterministic manifests; this order does not rank device capabilities.
The common contract omits only the concrete architecture/target ID and uses
recursively sorted JSON object keys, including under Cargo feature unification.

`select(architecture, expected)` requires the exact allowed base target and
the expected checked source/common contract. There is no newer-generation,
cross-family or runtime-compiler fallback. The manifest binds source and common
contract SHA-256 plus each existing code-object certificate. Hashes identify
bytes; they do not authenticate a publisher. Packages are in-memory Rust API
values, not an external package importer, signed distribution format or new CLI.

On Linux, `HipRuntime::load_package` selects the observed device's exact base
target, then uses `load_kernel` for final feature checks, cache identity and
certificate retention. Missing target reports `Unsupported`; a contract mismatch
for an available target reports `Invalid`. Rejection occurs before module loading.
The package never relaxes existing XNACK/feature restrictions.

Actual LLVM/LLD builds and a standalone Rust consumer exercise all three targets,
content identities and rejection of a missing target or changed source. Dynamic
HIP fixtures exercise selection, module reuse, leases and fail-closed rejection;
they do not prove physical AMD execution. This is partial P005-T05 evidence, not
complete native packaging or hardware qualification.


## Experimental native consumers

The [NVPTX specification](nvptx.md) defines sealed `CompiledPtxArtifact`,
`CompiledCubinArtifact` and `CudaImagePackage` production. NVIDIA base targets
are `sm_70`, `sm_80`, `sm_90` and `sm_120`; `Sm120` requests PTX 8.7 and the
pinned ptxas 12.9.86 ELF8 profile. Suffix tiers remain rejected. The
[CUDA adapter](cuda.md) has independent PTX-JIT and native-image grants.
`CudaOptions::native_aot()` denies PTX JIT, accepts only sealed compatible
native images/packages and never substitutes PTX when native selection fails.
Neither external reflection nor an ELF-shaped replacement is a seal. Native
sidecars use `.nv.cubin.reflect.json` and `.nv.cubin.json`, distinct from PTX/
LLVM sidecars. Receipts identify bytes/contracts, not authentic tools or hardware.

### HIP runtime and pinned ABI

`src/hip.rs` implements an explicit unsafe dynamic AMD HIP adapter on Linux
x86_64. Other platforms fail with `Unsupported` before native entry.
`HipRuntime::load(path, HipOptions::experimental_code_object())` selects one
trusted library and device ordinal 0. There is no package/link dependency for
CPU builds, download, alternate backend, CPU replay or runtime device-library
substitution. Opening the library runs native constructors; the operator,
runtime library, host and producer tools remain trusted.

`ABI_VERSION` is `elementwise-hip-1`. The existing
[`hip-abi-inputs.json`](../../hip-abi-inputs.json) pins upstream `rocm-7.1.1`
declarations and implementation references by official URL and SHA-256:
[HIP runtime declarations](https://github.com/ROCm/HIP/blob/rocm-7.1.1/include/hip/hip_runtime_api.h),
[AMD driver types](https://github.com/ROCm/HIP/blob/rocm-7.1.1/include/hip/driver_types.h),
[primary-context ownership](https://github.com/ROCm/clr/blob/rocm-7.1.1/hipamd/src/hip_context.cpp)
and [thread device selection](https://github.com/ROCm/clr/blob/rocm-7.1.1/hipamd/src/hip_device_runtime.cpp).
AMD `hipDeviceptr_t` is `void*`, not CUDA's integer pointer typedef.
`hipGetDevicePropertiesR0600` uses the complete pinned `repr(C)` layout:
1472 bytes, alignment 8, `gcnArchName` at byte 1160. Upstream source pins,
distribution package identity and the loaded binary digest are distinct facts.
The manifest's historical installation observations do not assert matching
upstream binary provenance or current device availability.

The explicit runtime profile requires `70_100_000 <= hipRuntimeGetVersion() <
70_200_000` and the caller's minimum. Options cannot widen that HIP 7.1 range.
Defaults bound device allocation to 16 MiB, allocation records to 4096,
streams to 8, retained jobs to 32 and modules to 32; hard maxima are 4096
records, 64 streams, 256 jobs and 64 modules. Budgets must stay positive.
These bounds do not bound process memory, runtime internals or native blocking time.

### Explicit path and mapped identity

The HIP library path must contain `/`; a bare SONAME is rejected rather than
resolved through a search path. The adapter opens and retains a nonempty regular
file descriptor, bounded to 256 MiB. It captures the caller path, canonical
resolved path, descriptor-byte SHA-256 and device/inode. Capture and loading
recheck inode, size, mtime and ctime. Before HIP entry, bounded
`/proc/self/maps` inspection verifies that the executable mapping containing
resolved `hipInit` matches the retained file's device/inode.

Atomic pathname replacement cannot attribute replacement bytes to an older
resident runtime: mapping mismatch fails before `hipInit`. Loaded library inodes
must never be modified in place. Mapping verification covers the selected
`hipInit` identity, not every dependency/symbol or the behavior of native
constructors. It is identity accounting, not a hostile-library sandbox.
`snapshot().library` exposes `HipLibraryIdentity`; it exposes no native handle.
When map/stat device IDs differ but the inode agrees, the adapter requires
kernel-backed `/proc/self/map_files/<range>` metadata to establish full identity.
It returns `Unsupported` if that reference is unavailable; it never falls back
to inode-only or pathname-only equality. The local probe observed this limitation on the
local Btrfs installation: retained-file stat device `0:34`, executable mapping
device `0:33`, equal inode, and `map_files` stat denied with `EPERM`.
The system HIP probe therefore cannot reach `hipInit`; no real HIP runtime
initialization or AMD dispatch is established by that probe.


### Sealed load, typed resources and dispatch

`load_kernel(&CompiledAmdArtifact)` accepts only the sealed LLVM/LLD producer,
retains code-object backing and binds its certificate/reflection in the module
cache. The actual device target must match one of the six reviewed targets (see [amdgpu-corpus.md](amdgpu-corpus.md)).
Known `xnack+/-` and `sramecc+/-` suffixes may appear once each; unknown or
duplicate features fail. `gfx900` specifically requires explicit `xnack-`.
Block/grid limits come from actual pinned device properties, not caller claims.

The runtime is neither `Send` nor `Sync`. Native operations save the current
thread device with `hipGetDevice`, select the owned device with `hipSetDevice`
and restore the previous device. HIP primary contexts are borrowed; this adapter
never mutates the context stack, destroys a primary context or resets a global device.
Opaque `Buffer`, `Stream`, `Kernel` and `Job` tokens bind a nonreused owner
generation. They expose no device pointer or native handle. Owner exhaustion
fails before loading; losing a job token never releases retained work or leases.

`upload`, `write`, `read`, `free` and `inspect` use owned live allocation records.
Storage is initialized little-endian f32/i32/u32 with four-byte elements; bool
storage is rejected, f32 uploads/readbacks must be finite, and writes require
complete exact-sized reinitialization. Empty buffers consume metadata without
device allocation. Every live physical data/fault range must be disjoint;
rejected borrowed/overlapping allocations are not freed by the failed attempt.

`create_stream`, `destroy_stream`, `submit`, `poll`, `wait`, `cancel` and
`unload_kernel` enforce actual resource identity and persistent leases.
Submission checks descriptor counts, scalar types/canonical bools, finite
scalars, initialization, truthful extents, disjoint storage, budgets and actual
device limits. Logical length is at most 1,048,576. Sealed offsets determine
initialized argument packing and `hipModuleLaunchKernel`'s individual parameter
pointers; callers cannot supply raw physical arguments. Launch dimensions are
`[ceil(length/blockX),1,1]` with block `[blockX,1,1]`, no dynamic shared memory
and no alternate extra-argument buffer.

Float declarations or intermediates require
`Some(FiniteDomain::CallerAssumedFinite)`. Inputs, intermediates and outputs
must remain finite; clean bounds readback and finite observed outputs do not
prove finite intermediates. Positive jobs own a private initialized u32MAX
fault word and a recorded completion event. Zero jobs create no fault/event/
launch and collect empty output rows. `poll` returns `None` on HIP code 600
without releasing resources; `wait` uses native synchronization and may block.
After completion, noncanceled jobs check fault readback before output reads.
`JobOutput` exposes owned rows, code-object SHA-256 and the bound certificate
only after required readbacks and cleanup succeed.

### Leases, failures and safe release

`in` bindings hold shared leases; input reads remain legal, but writes/free do not.
`inout` bindings hold exclusive leases across all streams. A retained stream or
module cannot be destroyed/unloaded. Conflicting work must be collected first;
cross-stream dependency chaining is not implemented. Canceling discards results,
not work: leases remain until proven completion and cleanup. Bounds faults,
nonfinite observed outputs and collected cancellation invalidate all written
outputs; reuse requires explicit full reinitialization after leases end.

`HipError` preserves operation and original integer `driver_code`. Host validation
uses `None`; it never fabricates a native result or clears failure into success.
Native device-selection/restoration, launch, event, transfer or cleanup failures
quarantine the runtime and invalidate pending written outputs. Uncertain work
retains remaining resources, backing bytes, leases and budgets.

HIP cleanup differs from CUDA's owned-context destruction. `dispose` first
synchronizes every owned stream, then destroys events, frees allocations,
unloads modules and destroys streams. It removes each record only after native
release succeeds. Failed cleanup preserves remaining authority; retry does not
double-free released records. Successful disposal clears jobs and leases;
repeated successful disposal is a no-op. Failed Drop retains the library,
identity descriptor, code-object backing and authority records until process exit.
No global device reset or guessed completion provides a shortcut.

### Test definitions and absent AMD qualification

`tests/hip.rs` and `tests/fixtures/hip_driver.c` cover production dynamic loading,
typed transfers, physical aliases, source-generated code-object descriptors,
argument packing, thread-device restoration, budgets, shared/exclusive leases,
forgotten/canceled jobs, fault/numeric invalidity, failures, teardown retries and
path/mapped identity replacement. C fixtures model arithmetic/protocol in host
code; they never execute AMD kernels and remain E-model evidence.
The 2026-10-14 integration report records 12 passing C protocol fixture tests. Those modeled
tests do not establish AMD hardware execution. The real-system probe instead
encountered the fail-closed mapped-identity limitation described above.

```sh
cargo test --manifest-path khan/Cargo.toml --test hip
KHAN_REQUIRE_HIP_DEVICE=1 KHAN_HIP_LIBRARY=/explicit/path/to/libamdhip64.so cargo test --manifest-path khan/Cargo.toml --test hip real_system_runtime_probe_and_supported_device_dispatch -- --nocapture
```

The real-system test reports unavailable/unsupported environments when no device
is required. With `KHAN_REQUIRE_HIP_DEVICE`, missing runtime/device is a failure;
an available supported device must load actual code objects and compare real
integer dispatch results for lengths 1, 65 and 257. A passing unavailable probe
would not mean dispatch success. No AMD hardware load, dispatch, numeric
qualification or performance success is claimed here. The separate narrow
native-AOT CUDA no-JIT receipt does not transfer qualification to HIP.
These consumers do not close P004/P005/P007/P010, change Proposed ADR status
or verify any whole task.

## Structured host semantic and CPU reference component

`src/gpu_collectives.rs` implements a separate bounded host-semantic component.
`verify(Program, &Limits)` consumes untrusted tensor/operation descriptions and
returns an immutable `gpu_collectives::CheckedProgram`.
`evaluate(&CheckedProgram, &mut [gpu::StorageData])` executes real CPU algorithms.
This witness is not the source compiler's `CheckedProgram`, a `CheckedKernel`,
a GPU resource certificate, a dispatch DAG or a device barrier certificate.
This witness alone grants no source, target or host submission admission.

Runtime `Shape` and positive static `TileShape` are distinct fixed-rank metadata
types. Descriptors use checked element offsets and strides over typed host
storage. Verification checks rank, portable indices, access, complete
initialization, aliases, exact writer injectivity, operand shapes, single writers,
bounded loop/guard metadata and work/scratch/staging limits. Writer injectivity
uses four fixed radix passes with precharged address and scratch storage.
Caller-supplied identities support conservative host alias rejection only;
they do not authenticate device allocation, generation or provenance.

Implemented operations cover axis-removing sum/max and i32/u32 modulo reduction,
hierarchical exclusive scan, rank-two transpose, histogram, ordered colliding
scatter, rank-two/equally batched rank-three matmul and explicit matmul/ReLU,
masked softmax, ReLU, last-axis population layernorm and rank-three attention.
Attention preserves complete QK matmul, separate scaling, masked softmax and
dense PV matmul phases. Masking cannot erase another phase's finite-domain fault.
The softmax CPU oracle uses real exponential with the specified cutoff; this is
not an implementation or accuracy proof of the target `exp-neg-approx-0`.
Elementwise vector/SAXPY remains in the existing `gpu::evaluate` oracle.

Scoped workgroup reduction/scan keep participation separate from data validity.
Full-membership subgroup operations model widths from 1 through 1024, without a
fixed warp or power-of-two assumption. Ballot output has shape
`[callerCount, ceil(width/32)]`: every caller receives its group's complete
multiword mask with unused high bits zero. Shuffle returns the explicit typed
fill for an invalid source; a data-invalid caller can still read a valid source
because caller data validity does not remove participation. These host widths
and loops do not qualify any hardware subgroup feature or target schedule.

The evaluator borrows read-only inputs and fallibly stages only actual outputs.
All descriptor/control/work admission precedes element-scale validation or
execution. A failed transaction leaves original CPU buffers unchanged and
explicitly invalidates every program output. Empty scatter still validates masks
and selected indices; nonempty identity outputs are actual initialized fills.
Finite divide/sqrt and every evaluated f32 arithmetic step report deterministic
operation/index/phase faults. This host witness alone grants no source parsing,
typed structured SSA, convergence, target-plan or device/lease authority.
The explicit target components below perform their own narrower admission.

## Experimental single-workgroup u32 WGSL target component

`src/gpu_collective_wgsl.rs` provides a separate, explicit
`modulo-add-u32-w64-0` target component. It is not the proposed
`collective-tensor-experiment-0` source/target profile. No new source syntax,
elementwise profile, subgroup feature or device qualification is enabled.
`emit(&gpu_collectives::CheckedProgram, &gpu_collective_wgsl::Limits)` performs
additional target admission and returns an immutable `CollectiveArtifact`.
The CPU witness remains only a prerequisite, not a convergence certificate.

Admission requires exactly four disjoint, initialized, contiguous rank-one u32
tensors, offset zero and exact storage extent. Roles are input/read at tensor 0,
canonical validity/read at 1, aggregate/read-write at 2 and aggregate-validity/
read-write at 3. Exactly one `WorkgroupReduce` with `ModuloAdd`, width 64,
tile `[64]`, and a uniform or bounds guard is accepted. Logical extent is
0 through 64. Other operations, layouts, aliases, roles and over-limit programs
fail before an artifact is created. Target limits independently bound logical
extent, 512-byte workgroup scratch, storage binding bytes and package bytes.

The fixed WGSL source lives in `web/shaders/collective-u32-w64.mjs`; Rust embeds
the same raw literal at compile time. All 64 physical invocations initialize
value and validity scratch, participate in the fixed adjacent left/right
modulo-u32 tree, and reach every phase barrier. Bounds and invalid masks
neutralize data, never participation. Every logical caller receives the
aggregate and aggregate validity, including data-invalid callers. All-invalid
groups receive zero values and zero validity. No multipass DAG is claimed.

`CollectiveArtifact::package_bytes()` returns canonical UTF-8 JSON followed by
one newline: `{schemaVersion:1,kind:"khan-collective-package",reflection,wgsl}`.
The artifact's SHA-256 covers every package byte. Reflection fixes the complete
profile, logical extent, ordered roles, shader entry, workgroup, single pass,
limits and fault formula. `loadCollectivePackage(bytes,{sha256})` copies bytes
before asynchronous hashing, requires the trusted external digest, and rejects
noncanonical encoding or any shader/reflection/profile mismatch. Its immutable
branded handle cannot be passed to the old elementwise `submitKernel` entry.

Create the existing runtime with `GpuRuntime.create({collectivePackage})`, create
and initialize four typed u32 resources of the exact package extent, then call
`submitCollective({collectivePackage,bindings:[input,mask,aggregate,aggregateValid]})`.
The existing runtime owns jobs, shared-input/exclusive-output leases, pipeline
budgets and private allocations. It admits the complete uniform/fault/readback
peak before submission. Empty extents still validate package, limits, resources,
initialization, types and disjointness, but need no dispatch or private allocation.

The exact `collective-fault-min-site-0` ABI has one pass, one mask-validation
site, and one class, `NonCanonicalMask`. Its stable key is the logical index;
valid keys are `[0,logicalLength)`. A private atomic word starts at u32MAX.
Every mask above 1 atomically minimizes that word before neutral participation.
Queue completion precedes private fault readback, which precedes any output
readback or output validity grant. `COLLECTIVE_FAULT` reports `key`, `pass:0`,
`site:0`, `logicalIndex:key` and `faultClass:"NonCanonicalMask"`; malformed keys
fail with `FAULT_PROTOCOL`. All job outputs become invalid on submitted failure.
Unknown completion or cleanup failure retain/quarantine resources, leases and
budgets. Device loss voids the leases, because a lost device completes no work
and no in-flight job may block disposal; the bytes stay allocated and are never
recycled or reused until the runtime is destroyed, and the results of in-flight
work stay unusable. There is no host arithmetic substitution, replay or fallback.

Successful job values contain `kind:"KhanCollectiveResult"`, package `sha256`,
`profile`, `faultVerified:true`, `numericDomain:"u32-modulo"` and two owned-byte
outputs at bindings 2 and 3. Instrumented adapter tests exercise ownership,
admission and lifecycle only; final-byte WGSL validation and actual browser/device
execution remain required evidence for the target component.

## Experimental multipass tensor-u32 WGSL target component

`src/gpu_collective_dag.rs` implements the separate closed
`tensor-modulo-add-u32-w64-dag-0` target. Its
`emit(&gpu_collectives::CheckedProgram, &gpu_collective_dag::Limits)` returns
an immutable `CollectiveDagArtifact`. The checked descriptor seam is
`gpu::plan_collective_dag`, alongside the existing `plan_dispatch` seam.
Neither the host witness nor a reflection document grants device authority.
This is not the proposed source collective profile, the old single-workgroup
target, an elementwise kernel, or an executable sharing profile.

Admission requires exactly one rank-one u32 tensor `Reduce` or `ExclusiveScan`
with `axis:0` and `kind:ModuloAdd`, one initialized contiguous read input and
one initialized contiguous read-write output, offset zero, exact extents and
disjoint storage. Reduce output has extent one, including empty input. Scan
output has the input extent. These tensor operations have **no validity mask**.
Other operations, dtypes, axes, layouts, broadcasts, in-place aliases, extra
steps and additional bindings remain rejected.

### Narrow checked whole-tensor source bridge

`src/gpu_collective_source.rs` adds a separate source entry for exactly one
whole-tensor operation. This is not the full proposed tensor language or the
`collective-tensor-experiment-0` profile. It does not enable collectives in the
existing elementwise compiler.

The complete accepted kernel form is:

```khan nonexec reason="kernel source: parsed by the independent gpu kernel front end (khan build --target), not by the scalar checker that khan test uses"
kernel sum(in x Buffer<u32>, inout y Buffer<u32>) {
    x y tensor.reduce.add.wrap
}
```

Replace only the final word with `tensor.scan.exclusive.add.wrap` for exclusive
scan. Kernel and parameter names may be renamed to valid GPU identifiers;
the body must name the declared input followed by the declared output.
The existing Khan lexer handles whitespace and `#` comments. The shared GPU
header parser retains the same declaration grammar and diagnostics, including
its optional trailing parameter comma. The bridge then requires exactly two
ordered `in`/`inout` `Buffer<u32>` bindings and exactly three body words.
Extra declarations, operations, scalars, aliases, validity masks, casts,
branches, loops, rank/shape annotations, offsets, strides and other types or
collective words remain rejected. Source cannot choose WGSL or workgroup size.

Rust entry points are:

- `gpu_collective_source::compile(source, logical_length: u32, &Limits)`
  returns an immutable `CheckedSource`. `Limits` contains existing
  `gpu::GpuLimits` as `gpu` and `gpu_collectives::Limits` as `host`.
- `emit(&CheckedSource, &gpu_collective_dag::Limits)` returns the existing
  `CollectiveDagArtifact`, through the existing producer and planner.
- `plan(&CheckedSource, &[gpu::BindingDescriptor], &gpu::LaunchLimits,
  &gpu_collective_dag::Limits)` checks caller descriptors through the existing
  DAG planner. Caller allocation identities must be distinct, but need not
  equal compiler-local tensor descriptor IDs.
- `evaluate(&CheckedSource, &mut [gpu::StorageData])` executes the existing
  transactional checked-host CPU semantics. It is an oracle, not GPU execution.

Logical length is an explicit specialization, never inferred from a source
annotation or a caller buffer. It cannot exceed the existing target hard
ceiling of 4,194,240 elements. Reduce specializes output length to one,
including empty input; scan specializes output length to input length.
The source witness privately retains exact original UTF-8 bytes, their
compiler-computed SHA-256, kernel name, ordered binding declarations, the
collective word's exact byte span, and compiler-produced checked host semantics.
Read-only accessors expose those facts without a mutable or reverse constructor.
There is no source constructor from a checked host program, raw GPU IR, metadata,
type names or a caller digest. `gpu::verify` cannot mint this witness.

All production admission defaults stay unchanged. In particular the host
defaults remain 1,048,576 elements and 100,000,000 reference work units.
For explicitly bounded host stress admission, set `Limits.host.max_work`;
the bridge rejects values above `MAX_REFERENCE_WORK = 1_000_000_000`.
This allowance changes neither the target's physical work budget nor shader,
package or runtime limits. The reference estimate includes descriptor checks,
writable-address validation and padded CPU collective traversal, not just
arithmetic additions. The fixed deep boundary at 262145 therefore needs
explicit reference allowance. Host scratch/staging/element and all target
limits still apply independently. Source byte/token admission intersects
caller limits with existing 1,048,576-byte/100,000-token compiler ceilings.
GPU source binding/instruction/stack/numeric-mode gates remain active.
CPU execution uses the checked-host limits, not elementwise reference limits.
Artifact byte admission intersects the source GPU cap with the target cap.

The explicit CLI path is:

```text
khan build <kernel.kh> --target webgpu-collective-dag --logical-length <u32> -o <package.json> [--gpu-reference-work <u64>]
```

Only this target accepts the logical-length and reference-work flags.
Reference work is optional, at most 1,000,000,000; omitting it preserves the
default. The fixed W64 path rejects schedule, architecture, debug,
scalar-profile, native, C, Wasm and MLIR options. Output is the existing
canonical DAG package; stdout reports its package SHA-256.

An independent device consumer compiles one of the real
`tests/fixtures/collective-{reduce,scan}.kh` files at each explicit length,
emits the package, and passes `artifact.package_bytes()` plus
`artifact.sha256()` to `loadCollectiveDagPackage(bytes, {sha256})`.
Create the existing `GpuRuntime` with that loaded package, initialize distinct
u32 input/output handles at the exact specialized extents, and call
`submitCollectiveDag({collectivePackage, bindings:[input,output]})`.
Compare returned owned bytes with an independent wrapping-add oracle at
0, 1, 63, 64, 65, 4095, 4096, 4097 and 262145, including u32MAX and wraparound.
Also check untouched input, exact output shape, empty behavior, leases and
complete private-budget release under the existing runtime rules below.
These source/parser/CPU regressions do not establish hardware qualification.

Original-source identity remains in the source witness, not an added package
field. Semantically identical renamed/commented source may emit identical
existing package bytes. The source digest is not a package digest, a trusted
loader pin, an executable source sharing grant, or proof of arbitrary
structured convergence. Package ABI, fixed shaders, loaders, elementwise
gates, completion and failure rules remain unchanged.

### Fixed schedule, resources and zero lengths

`web/shaders/collective-dag-u32-w64.mjs` contains the exact fixed modules
embedded by Rust. Every launch has workgroup size `[64,1,1]`, dispatch
`[ceil(length/64),1,1]`, except empty reduce's one-group fill. Each reduction
group combines adjacent left/right subtrees modulo 2^32, writes one partial
and recursively reduces those partials. The final reduction pass writes the
public scalar directly; there is no final copy dispatch.

Scan uses padded Blelloch upsweep and downsweep. A local scan writes prefixes
and, only when another level is needed, group totals. Those totals recursively
feed the next scan. The one-group `scanTop` pass writes prefixes without an
unused totals buffer or store. Reverse-ordered offset passes add each group's
exclusive carry before its local prefix. Only ragged padding contributes
neutral zero; every in-range tensor value contributes. Every physical lane
initializes its workgroup scratch slot and reaches every barrier. Integer
additions wrap as actual u32 operations, with no float-domain or tolerance claim.

Empty reduce performs a real W64 fill dispatch that writes zero to its scalar
output. Length-one reduce performs one real reduction pass. Empty scan still
validates package, limits, types, initialized descriptors, generations and
disjointness, but allocates no compute state and dispatches nothing. Length-one
scan runs `scanTop` and writes actual zero.

Reflection records ordered resource IDs, roles and element counts, exact
per-pass reads/writes, sorted unique dependencies on the most recent producer,
and each resource's first/last accessing pass. Input/output IDs are zero/one.
Private scratch IDs follow allocation order. No scratch buffer aliases or
reuses another allocation: all scratch remains private and retained until job
cleanup. Thus `scratchBytes` is the sum of every scratch allocation, not a
theoretical reused peak. Plans with nonzero input reserve
`privateBytes = scratchBytes + 24 + outputLength*4` and
`privateResources = scratchBufferCount + 4`: uniform, sentinel, sentinel
readback and output readback account for the four non-scratch resources.
Empty reduce needs no unused uniform: its sentinel and two readbacks reserve
12 private bytes and three resources. Empty scan reports zero for both.

Hard target ceilings are 4,194,240 logical elements, 65,535 X groups per
pass, 32 passes, 32 resources, 67,108,864 physical lane-work units summed
across passes, 67,108,864 scratch/storage bytes and 134,217,728 private/total
bytes. Total launch bytes include the actual public backing allocations plus
the complete private peak. Admission intersects existing semantic limits with
these target ceilings; the default semantic element cap remains 1,048,576.
Lower caller limits may reject without changing canonical identity.
Counts, arithmetic, dispatches, scratch and package work
must be admitted before allocations or submissions; no quota increase or
multidimensional-dispatch escape is implied.

### Closed package and sentinel-only handoff

Canonical package bytes are exactly JSON.stringify-compatible UTF-8 in
insertion order, with one trailing newline:
`{schemaVersion:2,kind:"khan-collective-dag-package",reflection,wgsl}`.
Reflection kind is `khan-wgsl-collective-dag`; module keys are ordered
`reduce,scan,scanTop,offset,fill`. `loadCollectiveDagPackage(bytes,{sha256})`
copies at most 65,536 bytes before asynchronous hashing or JSON parsing,
requires an explicit trusted external SHA-256, rederives the complete bounded
plan and reflection, and compares exact canonical bytes and fixed shaders.
Duplicate/extra keys, alternate schemas, reordered fields, alternate WGSL and
forged lifetimes, dependencies or peaks cannot mint a handle. Its private
brand is distinct from source, schema1 one-pass and elementwise authority.
Existing loaders and runtime entries remain closed.

The exact `collective-fault-min-site-0` metadata has `initialValue:u32MAX`,
`sites:[]` and `keyCount:0`. There are no mask or numeric fault classes and no
invented integer faults. Exact host-owned resource extents and the fixed
schedule establish valid accesses; these kernels do not advertise arbitrary
untrusted-buffer bounds checking. Before each pass the runtime initializes a
private sentinel, establishes queue completion and performs owned sentinel
readback. The only valid value is u32MAX; any other value is a protocol
failure, never a fabricated decoded data-fault site. Device, completion,
mapping and error-scope failures still fail the job and invalidate its output.

### Runtime lifecycle and authority boundary

Create `GpuRuntime` with `{collectiveDagPackage}`, then call
`submitCollectiveDag({collectivePackage,bindings:[input,output]})` with owned
initialized typed u32 handles. One scheduler-owned job preflights and reserves
the complete private byte/resource peak before pipeline awaits or the first
submission. It also preflights every distinct missing shader pipeline-handle
slot for the full DAG; insufficient slots fail with `KERNEL_BUDGET` before
private allocation or GPU submission. Existing shared-input/exclusive-output
leases cover every pass and host readback gap. All dependent work uses the
same queue and waits for
the preceding completion plus sentinel/error gate. Failed gates suppress
descendants. Output authority is granted only after the final successful
completion, sentinel and owned output readback.

In-flight DAG cancellation drains the currently submitted pass and its
completion/fault gate, suppresses descendants, and invalidates the output.
Abandonment discards result authority, drains the entire submitted DAG and
then rejects with `ABANDONED`, invalidating the output. Neither action releases
unresolved leases or budgets. Unknown completion or cleanup failure
retains/quarantines private resources and public leases under the existing
runtime rules; device loss voids the leases but keeps the bytes allocated until
runtime destruction, with the in-flight outputs unusable. There is no CPU replay,
arithmetic substitution,
early scratch reuse or fallback.

Compiler-fixture package tests and instrumented lifecycle tests cover admission
and ownership behavior, not physical shader execution. Final emitted-byte Naga
validation and actual browser/device reduction/scan results require separate
evidence. This component does not enable source syntax, full tensor/collective
profiles, masks, other reduction operators, multidimensional tensors, floats,
subgroup assumptions, native backends, sharing, or whole-task qualification.

## Explicit finite-f32 transpose source and fixed WebGPU target

`src/gpu_transpose.rs` admits only the separate `transpose-f32-bits-w8-0`
profile. It does not widen the elementwise compiler, the rank-one u32 source
bridge, the schema-2 u32 DAG loader, or the proposed general tensor profile.
The complete source grammar is:

```text
kernel transpose_finite(in x Buffer<f32>, inout y Buffer<f32>) {
    x y tensor.transpose
}
```

The two declarations must be ordered read-only input and initialized inout
output. The body must name those declarations in that order and contain
exactly one `tensor.transpose`. Explicit `rows: u32` and `columns: u32`
specialize contiguous rank-two input `[rows,columns]` and output
`[columns,rows]`. Source cannot choose shapes, strides, offsets, masks,
batching, in-place access, another dtype or numeric mode, user control flow,
workgroup size, or shader code.

### Source authority and host reference

- `gpu_transpose::compile(source, rows, columns, &SourceLimits)` returns
  immutable `CheckedSource`. `SourceLimits { gpu, host }` uses the existing
  `gpu::GpuLimits` and `gpu_collectives::Limits` defaults.
- Read-only source accessors retain the exact original bytes and SHA-256,
  kernel name, ordered parameters, operation byte span, specialized shapes,
  and compiler-produced checked host semantics.
- `emit(&CheckedSource, &Limits)` returns immutable `TransposeArtifact`.
  Its accessors expose `plan()`, `wgsl()`, `reflection()`, `package_bytes()`,
  and `sha256()`.
- `plan(&CheckedSource, &[gpu::BindingDescriptor], &gpu::LaunchLimits,
  &Limits)` returns immutable `TransposePlan`, using shared checked descriptor
  and dispatch arithmetic. Distinct caller identities need not equal
  compiler-local tensor IDs. Descriptors assert layout, not GPUBuffer
  ownership or resource provenance.
- `evaluate(&CheckedSource, &mut [gpu::StorageData])` executes the existing
  transactional checked-host transpose. Failure leaves caller buffers
  unchanged and invalidates the complete output.

No constructor accepts a host description, checked host program, raw GPU IR,
reflection, caller digest, or shader text as source authority. Original source
identity remains outside the package: renaming source bindings may preserve
executable package bytes. The host reference's work allowance may be raised
explicitly, but `SourceLimits.host.max_work` cannot exceed 1,000,000,000.
Host scratch, staging, element, tile and source/token quotas remain live.
There is no CPU fallback or general source/device qualification.

### Bounded schedule and exact storage

Caller `Limits` only narrow these fixed hard caps:

| Resource | Hard cap or fixed requirement |
|---|---|
| Each shape dimension | 524280 = 65535 × 8 |
| Logical elements `L = rows × columns` | 1,048,576 |
| Workgroup and shared storage | `[8,8,1]`, 64 lanes, 544 bytes |
| Physical invocations | 16,777,216 |
| Storage binding | 67,108,864 bytes |
| Private peak and total physical bytes | Each at most 134,217,728 bytes |
| Canonical artifact | 16,384 bytes |

Nonempty dispatch is `[ceil(columns/8),ceil(rows/8),1]`, one pass, with
physical work `dispatchX × dispatchY × 64`. Nonempty public buffers each cost
`4L` bytes. Four retained private resources cost `4L + 24` bytes: output staging
`4L`, uniform 16, fault 4, and readback 4. The complete physical plan costs
`8L + privatePeakBytes`, not only the private peak.

If either dimension is zero, dispatch is `[0,0,0]`, physical work is zero,
and job-private resources, private peak and total physical bytes are all zero.
Existing zero-length typed handles are virtual (`buffer:null`), not padded
four-byte allocations. Empty jobs still check declarations, both dimensions,
exact lengths, initialized/disjoint descriptors, alignment, source/host limits,
and pipeline requirements. Pipeline creation still requires 544 shared bytes,
`maxBufferSize >= 16`, `maxStorageBufferBindingSize >= 4`, and at least one
supported workgroup per dimension. Empty acceptance is not an early bypass.

`Limits.max_resources` counts job-private resources, excluding the two public
buffers. `max_passes`, `max_resources`, `max_work`, `max_private_bytes`, and
`max_total_bytes` can therefore all be zero for an empty job.

### Canonical executable package and fault keys

Rust embeds the exact raw literal exported as `TRANSPOSE_F32_W8` from
`web/shaders/transpose-f32-w8.mjs`; JavaScript imports that same module.
The fixed `khan_transpose` entry uses only u32 storage bits. Every physical
lane initializes padded `tile_bits[8][9]` and validity `[8][8]`, reaches the
barrier, and guards output publication by transposed validity. Padded lanes
never touch global data. Finite signed zeros, subnormals, minimum normals,
and finite extrema retain every bit, without f32 loads, stores, or arithmetic.

Canonical package bytes are UTF-8 JSON plus one newline:
`{schemaVersion:1,kind:"khan-transpose-package",reflection,wgsl}`.
The SHA-256 covers every byte. Reflection keys are ordered:
`profile,elementType,shape,outputShape,logicalLength,entryPoint,workgroupSize,dispatch,sharedBytes,bindings,uniformWords,fault,physicalWork,privatePeakBytes,privateResources,totalPhysicalBytes,requiredLimits`.
Binding roles/accesses are input/read at 0, output/read_write at 1,
fault/read_write at 2, and params/uniform at 3. Uniform words are
`[rows,columns,0,0]`. Required limits include all three workgroup dimensions,
64 invocations, 544 shared bytes, three storage bindings, one uniform binding,
16 uniform bytes, four bind-group entries, `max(16,4L)` buffer bytes,
`max(4,4L)` storage-binding bytes, and
`max(1,dispatchX,dispatchY)` workgroups per dimension.

Exponent bits `0xff` identify every infinity/NaN representation. Invalid
lanes atomically minimize their **source-linear index** and suppress their
own writes while still reaching the barrier. The private fault word starts at
u32MAX. The `collective-fault-min-site-0` protocol fixes one site:
`{id:0,phase:"transpose_input",kind:"non-finite"}`, with `keyCount:L`,
`decoder:"key=logical-source-index"`, queue completion followed by owned
fault readback, and `failedOutputs:"all-invalid"`.
`TransposePlan::decode_fault` returns no fault for u32MAX, a `NonFinite`
fault for keys `[0,L)`, and a protocol error for all other keys.

Host traversal visits output permutation order, not source order. For shape
`[2,3]` with invalid source indices 1 and 3, the host first reports 3 while
the device minimum key is 1. Successful finite host output remains a useful
bit reference; its first error must not serve as a device minimum-key oracle.

### Independent consumer recipe and evidence boundary

Compile `tests/fixtures/transpose-f32.kh` at each explicit shape, emit the
artifact, and pass exact package bytes and `artifact.sha256()` to
`loadTransposePackage(bytes,{sha256})`. Create
`GpuRuntime.create({transposePackage})`, create distinct initialized owned
f32 input/output handles of exact extent `L`, and call
`submitTranspose({transposePackage,bindings:[input,output]})`.
The owned runtime, not caller descriptors or reflection, checks device,
generation, dtype, identity, leases and granted limits.

Compare owned output bytes with an independent source-order bit permutation
for zero, one-dimensional, aligned and ragged shapes, including every finite
boundary bit class. Check unchanged input, complete failure invalidation,
leases/private peaks and independent minimum source-index fault oracles.
Record actual per-adapter vendor, architecture, fallback state and granted
limits. Compiler/reference tests establish source admission and host semantics;
emitted-byte Naga validation and actual WebGPU execution require separate
evidence. No general source, native backend, sharing, or whole-task
qualification follows from this bounded component.

## PROPOSED next-profile implementation contract: collectives and tensors

**Status: PROPOSED source/target profile; not enabled, approved or qualified.**
The structured host semantic component implements reference algorithms only.
This section defines `collective-tensor-experiment-0` for the remaining cutover.
It does not change any implemented source, `KernelIr`, `CheckedKernel`, descriptor,
ABI or consumer above. The elementwise profile must continue rejecting every new
word/type below. Admission requires an explicit compiler profile selection and
matching host support; encountering a new word never switches profiles implicitly.

The contract carries ADR-K008 (internal design record),
ADR-K009 (internal design record),
ADR-K014 (internal design record),
ADR-K016 (internal design record),
ADR-K018 (internal design record)
and ADR-K022 (internal design record).
It retains P004-T05/G04, P005-T03/T04, P006-T01–T04 and P010-T05 scope,
including layernorm and attention building blocks, rather than treating matmul
alone as the tensor roadmap.

### Proposed source vocabulary and semantic IR

Reuse the Khan lexer, postfix stack rules, byte spans, `kernel`, `let`, scalar
operations and `in`/initialized `inout` ownership modes. Add borrowed
`Tensor<T,R>` bindings, with T in {f32,i32,u32} and literal rank R in {1,2,3};
the host supplies shape/strides, not a source pointer. `out`, allocation,
recursion, user atomics other than the operations below, arbitrary calls,
user branches/loops and unsafe synchronization remain excluded from this first
profile. Compiler-generated structured regions provide the required loops and
branches. Scalar `gpu.load`/`gpu.store` keep their proved-index meaning.

The following names and stack effects are proposed, not parser support. Stack
operands run left-to-right, bottom-to-top; `--` separates consumed/produced
operands. Binding operands name borrowed descriptors. Axes and tile shapes must
be compile-time constants. `Coord<R>` components are logical u32 coordinates.
`Shape<R>` contains u32 metadata extents, which may be dynamic or zero;
`TileShape<R>` contains compile-time positive u32 extents. These are distinct
immutable, non-storage types; shape metadata is not implicitly a tile shape.

| Words | Exact first contract |
| --- | --- |
| `gpu.coord.1`, `gpu.coord.2`, `gpu.coord.3` | `c0 [c1 [c2]] -- Coord<R>`; all components u32, rank follows suffix |
| `gpu.shape.1`, `gpu.shape.2`, `gpu.shape.3` | `s0 [s1 [s2]] -- TileShape<R>`; compile-time positive u32 extents; rank follows suffix |
| `gpu.tensor.shape`, `gpu.tensor.strides` | `tensor -- Shape<R>` or `Stride<R>`; launch-uniform metadata, strides are element counts |
| `gpu.tensor.load` | `tensor coord valid fill -- value`; bool `valid`; explicit scalar fill of T; guard before access |
| `gpu.tensor.store` | `tensor coord valid value --`; initialized `inout`; guard before access; require unique writer proof |
| `gpu.tile.mask` | `tensor origin tileShape -- Mask<R>`; element j is true exactly when checked `origin+j` lies in tensor shape |
| `gpu.tile.load` | `tensor origin tileShape mask fill -- Tile<T,R>`; static tile shape, explicit T fill, per-element guard |
| `gpu.tile.store` | `tensor origin mask tile --`; mask/shape agree; prove disjoint global destinations |
| `gpu.tile.transpose` | `tile -- tile`; rank 2, swap axes, including shape, validity and logical element identities |
| `gpu.workgroup.id`, `gpu.workgroup.lane`, `gpu.workgroup.size` | `-- u32`; flattened launch group, local lane and participant count |
| `gpu.workgroup.barrier` | `--`; workgroup execution rendezvous and acquire/release workgroup-memory visibility |
| `gpu.workgroup.reduce.add.wrap`, `gpu.workgroup.reduce.sum`, `gpu.workgroup.reduce.max` | `value valid -- aggregate aggregateValid`; all lanes receive result; aggregateValid is OR of input validity; false yields canonical typed zero; integer modulo-add or finite-f32 sum/max |
| `gpu.workgroup.scan.exclusive.add.wrap`, `gpu.workgroup.scan.exclusive.sum` | `value valid -- prefix prefixValid`; logical local-lane order; invalid elements contribute zero; prefixValid equals caller's valid |
| `gpu.subgroup.width`, `gpu.subgroup.lane`, `gpu.subgroup.participants` | `-- u32`, `-- u32`, `-- ParticipationMask`; optional target feature only |
| `gpu.subgroup.shuffle` | `value valid sourceLane participants fill -- result resultValid`; participants must be the full subgroup mask in this first safe profile |
| `gpu.subgroup.ballot` | `predicate valid participants -- LaneMask`; optional target feature, same full-participation restriction |
| `gpu.tensor.reduce.sum`, `gpu.tensor.reduce.max`, `gpu.tensor.reduce.add.wrap` | `src dst axis --`; remove axis; rank-1 reduction uses dst shape [1]; empty sum is zero; empty max faults only for nonempty dst |
| `gpu.tensor.scan.exclusive.sum`, `gpu.tensor.scan.exclusive.add.wrap` | `src dst axis --`; dst has src shape; independent ordered scan per remaining-coordinate tuple |
| `gpu.tensor.transpose` | `src dst --`; rank 2, dst shape [src.N,src.M], no in-place variant |
| `gpu.tensor.histogram` | `indices counts --`; rank-1 u32 indices, rank-1 u32 counts; replace counts with exact frequencies |
| `gpu.tensor.scatter.add.wrap` | `indices values mask dst --`; rank-1 u32 tensors, equally sized first three operands; mask values 0/1; zero dst then sum colliding valid values modulo 2^32 |
| `gpu.tensor.matmul` | `a b c --`; f32 rank 2 or equally batched rank 3; C=A×B, not C+=A×B; no implicit batch broadcasting |
| `gpu.tensor.matmul.relu` | `a b c --`; same f32 ranks/shapes and ordered dot-product as matmul, then ReLU; replace C with max(A×B,0), with no observable pre-activation intermediate |
| `gpu.tensor.softmax` | `src mask dst axis --`; f32 src/dst, canonical-u32 0/1 tensor mask of same shape; stable masked softmax per axis |
| `gpu.tensor.relu` | `src dst --`; f32, same shape, replace dst by max(src,0); eligible matmul epilogue |
| `gpu.tensor.layernorm` | `src gamma beta dst epsilon --`; f32 rank 2/3, last-axis normalization; rank-1 gamma/beta match that axis; finite positive f32 epsilon |
| `gpu.div.finite`, `gpu.sqrt.finite` | `numerator denominator -- f32`, `value -- f32`; finite operands/results, nonzero divisor or nonnegative radicand; numeric-domain faults otherwise |

Tile shapes in `gpu.tile.mask`/`gpu.tile.load` are `TileShape<R>` values; runtime
tensor shapes remain `Shape<R>`, including empty shapes. Each tile extent/product
must also fit the checked target resource and indexing limits.

`Tile<T,R>` carries static shape, logical coordinates, element validity, logical
layout and memory-space/effect information; it does not expose registers/shared
addresses. `Mask<R>` is a bool per logical tile element, not a participation
mask. A mask supplied to an access does not excuse an invalid true element:
false means no access and the explicit fill/no-store; true requires logical and
physical bounds. Coordinate addition must not wrap. `Stride<R>` is inspectable
metadata, not an integer-to-pointer escape.

Version the shared semantic representation as `kir-gpu-collective-tensor-0`.
Extend the existing compiler pipeline with typed structured SSA regions for
bounded uniform loops, conditional guarded accesses, tile computations and
collectives, followed by a verified dispatch DAG. Keep algorithm IR separate
from schedule/layout IR. Each operation records operand/result dtype, accumulator,
shape/axis, stride/offset constraints, layout/permutation, memory space, access
mode, masks, numeric order, source span, effects and convergence instance.
Each pass records reads/writes, launch dimensions, scratch initialization,
fault sites, synchronization and predecessor dependencies.

Reuse `gpu::compile`/`verify`'s untrusted-to-immutable witness pattern rather than
feeding tensors through unchecked `OperationKind::Unsupported` payloads.
Mutation/transformation consumes its witness and requires re-verification;
only checked IR constructs sealed target artifacts. Share scalar lowering where
legal with `emit_nvptx`/AMDGPU; WGSL still has its own target-legality/emission pass.
No transformation edits emitted shader/LLVM text to recover legality.

### Proposed descriptors, layouts and convergence

A tensor descriptor records element type/bytes, rank, logical extents, element
strides, byte offset, bound allocation extent, alignment, layout permutation,
access/initialization, device/owner generation and resource identity. Extents
are u32; host stride/offset/byte arithmetic is checked u64. Reject negative
coordinates/strides and nonrepresentable conversions. Read-only broadcast
stride zero is allowed. Writable mappings must be injective: sorted nontrivial
axes must have each stride at least the preceding occupied element span, or
carry an independently checked stronger proof. Outputs and scratch remain
initialized even when the operation replaces every logical element.

Prove `offset + sum(coord[i]*stride[i])*elementBytes` and the complete last
element against actual allocation bounds, including overflow/alignment.
Empty extents have no last element and perform no address calculation.
WGSL uses checked u32-addressable indexing and rejects descriptors whose proved
reachable element offsets cannot fit; native wider addresses do not enlarge
the shared portable contract silently. Distinct data bindings, fault/status,
uniforms, scratch and readback remain physically disjoint. Derived read-only
views of one binding may change permutation without creating another allocation;
they cannot alias a writable operand. No in-place transpose/scan/matmul is admitted.

Execution scopes are lane ⊂ subgroup ⊂ workgroup ⊂ launch. Memory scopes are
separate: workgroup memory, storage/device memory and host observation.
A barrier is a rendezvous plus its declared memory effects; a fence is not a
barrier. First portable barriers synchronize workgroup memory only. No shader
launch-wide rendezvous, inter-workgroup spin waiting or device/host memory
fence masquerades as a launch barrier. Device-wide dependency visibility comes
from completed pass submission and the target runtime's ordering contract.
Atomic integer updates/fault minima are relaxed device-memory operations;
they publish no accompanying non-atomic payload. Host completion/readback,
not relaxed atomics alone, establishes host observation.

Define convergence operationally: every required participant of a dynamic
collective instance reaches the same site, invocation ordinal and loop iteration,
with the same participation membership. The instance finishes only when all
required members arrive. Workgroup instance membership includes **all launched
local lanes**, including padded and faulted lanes. Analysis tracks launch-,
workgroup- and subgroup-uniform values/control separately. A subgroup-uniform
condition cannot justify a workgroup barrier. Reject divergent collective
branches, differing loop trip counts, exits, duplicated/hoisted instances and
unproved nested-call participation, with source of variation.

Participation P and data validity V are distinct. Tail/fault handling changes V,
never removes a required participant from P. Invalid lanes write initialized
neutral scratch and execute every required barrier/loop phase; they perform no
invalid global access or valid-data store. **No early return or lane-local trap
may precede required synchronization**, including the old elementwise bounds
guard. Once all required instances finish, a uniform exit is legal.
A uniform exit must be uniform over the scope of every remaining required
collective; subgroup-uniform exit does not excuse a later workgroup rendezvous.

For workgroup reduction, let `aggregateValid = OR(V[i])` over all participants.
Invalid inputs contribute no value. Combine two valid subtrees in fixed
left/right order; carry the sole valid value when only one subtree is valid.
Two invalid subtrees produce `(zero<T>, false)`, with canonical +0.0f32 or
integer zero. Thus an all-invalid workgroup max returns `(+0.0f32, false)`,
not a domain fault or an invented minimum. All lanes receive the same pair,
even when their own input validity is false. This differs from a tensor max
over an empty reduction axis with a nonempty destination, which faults.
Scan invalid inputs contribute typed zero; invalid callers receive canonical
typed zero and false prefix validity, while valid callers receive their ordered
prefix and true, including the first valid caller's zero prefix.

Optional subgroup masks carry runtime width plus `ceil(width/32)` u32 words,
lane i in bit i%32 of word i/32; unused high bits are zero. They are neither a
single universal u32 nor undefined inactive hardware bits. Initial P is full
existing subgroup membership; custom partial/divergent P is rejected. Ballot
sets bit i iff P[i] && V[i] && predicate[i]; other bits are zero. Shuffle returns
explicit fill and false validity if caller/source is outside P, source is
out-of-width, or source V is false; otherwise it returns the source value and
true. Never execute an undefined hardware shuffle then select away its result:
prove a safe physical source or use initialized workgroup scratch. Padded/faulted
lanes still arrive. Workgroup-only algorithms require no subgroup query/feature.

WGSL must pass pinned final-byte uniformity checks without diagnostic suppression.
LLVM 23.1.7 lowering must bind structured convergence entry/loop tokens and
convergence-control operand bundles to convergent communication operations,
preserve token dominance and dynamic instances, and inspect optimized IR.
A `convergent` label alone is not the participation argument. If the selected
NVVM/AMDGPU operation or pipeline cannot preserve this contract, reject that
lowering; do not weaken it to a side-effect marker.

### Proposed algorithms, pass plans and finite numeric contracts

The deterministic baseline uses W=64 local lanes, contiguous logical chunks and
workgroup scratch, independent of physical warp/wave width. Reduction/scan pad
each chunk to P=nextPowerOfTwo(W) with neutral values and separate validity.
Other permitted W values use the same explicit padding algorithm; W=0 is invalid.
The schedule fixes logical element order and tree, not cross-device f32 bits.
All sizes, pass counts, reference work and scratch/readback peaks are charged
with checked arithmetic before allocation/submission.

| Workload | Concrete baseline, scratch and pass contract |
| --- | --- |
| Vector add/SAXPY | Reuse checked scalar semantics, one pass with per-element guards; finite-f32 multiplication followed by addition, integer wrapping only when explicit |
| Sum/max reduction | For each axis row and W-element chunk, fill P scratch entries; combine adjacent left/right subtrees at strides 1,2,4,… with a barrier between stages. Sum uses zero; max combines `(value,valid)` under the workgroup validity rule and never fabricates -infinity. Write one partial and validity per chunk. Recurse over partials in chunk order until one remains. Two initialized partial buffers ping-pong; one P-element workgroup scratch array plus validity. Empty sum with nonempty dst runs a device zero-fill pass; an empty reduction axis for max with nonempty dst faults before dispatch |
| Exclusive scan | Blelloch upsweep/downsweep over P entries: left-before-right add, root becomes zero, barrier per stage. On downsweep, the right-child prefix is parent-prefix plus saved left-subtree total, in that operand order. Write local prefixes and chunk totals. Recursively scan totals; each final prefix is chunk's exclusive carry plus local prefix, in that order. Scratch holds prefixes/totals/carries at each level with checked O(N) peak. Empty output needs no dispatch |
| Transpose | One group per 8×8 source tile; 64 lanes guarded-load to initialized shared `[8][9]`, barrier, then guarded-store swapped coordinates. Every lane reaches barrier; partial tiles use zero fill plus validity. One pass, 288 workgroup bytes for values plus explicitly budgeted validity storage, no global intermediate |
| Histogram | Zero-fill counts first. Next, each valid u32 index checks `< binCount`, then relaxed atomic-u32 increments its bin. N≤u32MAX ensures exact count accumulation from zero, regardless of collision order. Out-of-range index faults, not modulo binCount. Global counts are atomic storage during the pass; completion gates non-atomic reads. No float atomic approximation |
| Colliding scatter | Zero-fill dst, then one logical destination owner visits source indices in ascending order, skips mask=0 and sums matching u32 values modulo 2^32. No racing writers. A separate validation pass checks every mask and selected index, including when dst is empty; suppress owner pass on fault. Work budget includes N×dstLength; oversize work fails, not CPU replay. An optional atomic-u32 add schedule has the same exact modulo result and declares its capability; f32 unordered scatter is rejected |
| f32 matmul | 8×8 output tiles, 64 lanes, K-blocks of 8 in ascending order. Cooperatively guarded-load A/B to two initialized 8×8 shared tiles (512 bytes), barrier, each lane performs eight ordered separate f32 multiply/add steps, barrier before reuse. Each lane owns one C element. Mask M/N/K tails; K=0 writes zero for nonempty C; M=0 or N=0 has empty output. One pass; no tensor-core instruction |
| Softmax | Per row: reduce valid max, compute guarded exponentials, reduce their sum, then normalize valid entries; invalid entries write zero. Large rows use reduction partials and an initialized N-element exponential buffer; dependencies gate every pass. All-invalid rows use the invalid max result to skip difference/exponential/division and write zero. No unmasked -infinity padding/input. Small-row fusion may use one workgroup only with the identical reduction order |
| Fused activation | ReLU computes max(value,0), with zero signs equivalent. `gpu.tensor.matmul.relu` applies ReLU only after the complete ordered dot-product and its finite-domain checks; ReLU cannot hide an overflowing pre-activation. It has no caller-visible pre-activation destination and needs no global intermediate. Standalone ReLU is one guarded pass. Other activations need their own named numeric/implementation contracts before admission |
| Layernorm | Per last-axis row of length L: fixed-tree sum and divide by L for mean; second fixed-tree sum of `(x-mean)^2` and divide by L for population variance; then `(x-mean)/sqrt(variance+epsilon)*gamma+beta` with separate operations. Mean/variance partials and bounded row scratch; one normalization pass. Empty output does no work; epsilon is finite positive; overflow at any intermediate violates domain |
| Attention blocks | QK^T uses matmul with a checked transposed read-only K view. Optional finite scale is a separate ordered multiplication. Masked softmax uses the mask contract above; PV uses matmul. Shapes are Q[B,M,K], K[B,N,K], scores/mask[B,M,N], V[B,N,D], result[B,M,D], with identical batches. Scores/probabilities are initialized scratch and stay leased through all phases. Causal masks derive `n<=m` from checked coordinates; no invented -infinity or implicit dropout |

Sum/scan accept f32 with f32 accumulation or i32/u32 explicit modulo-32
addition. Max initially accepts finite f32 only; an empty reduction axis faults
only when a tensor max must produce a destination value. Matmul,
matmul-plus-ReLU, softmax, ReLU, layernorm and attention initially use f32 storage and
accumulation only. Reject f16/BF16/FP8/TF32, integer matmul, strict-float promises,
implicit fused multiply-add and matrix hardware selection in the baseline.
Gamma/beta/scales and all evaluated inputs/intermediates/outputs must be finite;
observed finite output does not establish finite intermediates.

For softmax, define `exp-neg-approx-0`, not an unspecified device library:
first compute and domain-check the finite difference `t=x-max` for a valid
element. For t<−80 return canonical +0.0f32 without evaluating range reduction
or the polynomial. For −80≤t≤0 compute
`n=floor(t*1.4426950408889634f32+0.5f32)` and
`r=(t-n*0.693145751953125f32)-n*0.000001428606765330187f32`.
Evaluate degree-7 `sum(r^j/j!, j=0..7)` by descending Horner order using
each coefficient independently rounded from exact `1/j!` to nearest-even f32,
not coefficients obtained by recurrent f32 division. Use separate multiply/add
throughout range reduction and Horner evaluation, then multiply by exact normal
f32 `2^n`. Checked conversion gives n in [−115,0]; convert n back to exact f32
for the two products in r. This is a bounded polynomial/range-reduction
algorithm, not an emitted unresolved `exp` call.
The mathematical oracle uses real exp with the same cutoff, independently of
the polynomial code. Difference/normalization intermediates must remain finite;
nonempty valid rows include exp(0)=1, so the denominator is positive.
Division/sqrt use WGSL builtins or explicitly pinned native scalar lowering,
with their accuracy/subnormal behavior in the target numeric contract; no
implicit ROCm library substitution. Unsupported lowering fails before launch.

The portable finite domain excludes NaN/infinity inputs and finite-input
overflowing intermediates. Known nonfinite uploads/scalars fail admission.
For every semantically evaluated f32 input, arithmetic precondition and result,
the verifier must require a covering sound domain proof or generated runtime
checks; no unchecked case is admitted. Checks guard division/sqrt and checked
conversion before execution, and check arithmetic results before semantic use.
An observed violation must report a numeric-domain fault through the protocol
below, invalidate the job, and continue required synchronization with neutral
invalid data. Faulted data must not trigger later semantic arithmetic or
secondary faults from substitute values. A target unable to preserve these
checks or supply the covering proof must reject the lowering before launch.
These obligations are not a claim that a complete range proof exists.
Subnormals require a declared backend behavior and comparison contract;
preservation is not inferred from LLVM attributes. Signed zeros compare equal;
NaNs never compare successfully; infinity is a domain error, not a tolerance
match. Masked false accesses do not evaluate their memory values; arithmetic in
an active valid branch still owes its domain. Negative sqrt and zero division
fault; logarithm remains unsupported and is rejected rather than replaced with
a fake negative-logarithm result.

Before measurements, freeze each corpus row's shape, strides, data ranges,
accumulator/order, exceptional-value policy, numeric algorithm revision and
comparison limits. Exact integer results, shapes, masks and faults are mandatory.
Transpose compares copied f32 bits; ReLU compares values exactly except zero
signs. Proposed f32 sum/scan/matmul limits use
`abs(device-reference) <= atol + rtol*abs(reference)` with independently fixed
atol/rtol per frozen shape/range; record max absolute, relative and ulp error,
including cancellation cases. Softmax also checks nonnegativity, zero masked
entries, and row sum one (or zero for an all-invalid row); layernorm checks the
population-variance definition and epsilon cases. Numeric limits are acceptance
inputs, never adjusted after observing errors; no numeric/performance success
is asserted by this proposal.

### Proposed fault, scratch and host submission integration

Use a new `collective-fault-min-site-0` protocol, not `bounds-min-lane-v0`.
Assign each possible `(pass, fault site, row-major logical element, fault class)`
a checked stable u32 key in [0,u32MAX−1]; reject key-space overflow. A private
atomic-u32 word starts at u32MAX for each pass. Failing accesses/arithmetic
atomically minimize the key, set local sticky invalidity, substitute initialized
neutral scratch and continue all required synchronization. The descriptor
contains the exact decoding table/formula. No racing non-atomic diagnostic
payload accompanies the minimum.

Complete each pass, validate target errors/completion and read its fault before
submitting dependent passes. A fault suppresses all remaining dependent work;
other lanes may already have written, so every job output becomes invalid.
Never let one workgroup poll another's fault in the same dispatch. Fault-word
readback/reporting failure is a failed job, not clean bounds. No device
completion, bounds word or observed finite output alone proves numeric success.
No silent CPU device fallback, device-library fallback or replay occurs.
The independent CPU oracle is for explicit reference evaluation only.

Extend `gpu::plan_dispatch`'s checked budget/extents seam to a bounded multi-pass
plan, not a second unrelated launcher. Use existing `CudaRuntime`/`HipRuntime`
typed allocations, modules, streams/events, sealed artifacts and persistent
shared-input/exclusive-output leases. Use WebGPU `GpuRuntime.submitKernel`,
owned package validation, mapping generations, private staging and scheduler
jobs as the browser seam. These APIs currently accept elementwise descriptors;
their new-profile entry/admission must be explicit, never an unchecked payload
passed to the old signature.

One scheduler-owned job reserves all input/output resources and peak scratch,
uniforms, faults and staging before first submission, and retains authority
across the whole DAG, including host fault readback gaps. Internal scratch stays
private/exclusive and initialized before any read. Same-stream/queue ordering
plus completion gates is the baseline; arbitrary cross-stream DAGs are rejected
until event dependencies are implemented and validated. Forget/cancel discards
result authority, not outstanding work/leases. Failed numeric/bounds/canceled
writes require full reinitialization after known completion. Unknown completion
or cleanup failure quarantines retained resources/budgets/backing; device loss
voids the leases but leaves the backing allocated and unrecycled until destroy;
never use global reset, guessed completion or pool reuse as release proof.

Zero-size behavior follows output semantics, not just input length: empty
outputs need no output-compute shader/fault/event/scratch allocation or dispatch.
Descriptor/type/alias validation and required input-data validation still run.
In particular, scatter with an empty dst and nonempty inputs must validate every
mask and selected index in a validation-only device pass; all-zero masks succeed,
while a selected index faults. Empty output must not bypass this validation.
Nonempty identity outputs such as zero-length sum, histogram counts and K=0
matmul require a real device fill/compute pass. Zero-bin histogram with N>0
faults; zero-bin histogram with N=0 has empty output. Ragged tiles retain full
physical participation. Oversized shape/stride/offset/dispatch/work/fault-key/
scratch plans fail before allocation.

### Proposed transformations, schedules and versioned artifacts

Layout propagation preserves logical indexing, masks, dtype/accumulator and
order. Track row/column permutation, strided/broadcast reads, cooperative
lane-to-element mapping and padded shared layout explicitly. Insert a verified
layout conversion when consumers disagree; never relabel bits as a compatible
tile. Coalescing/vectorization requires alignment, complete vector-lane bounds,
unique writes and preserved scalar semantics. Read reuse cannot speculate a
masked access. Bounds elimination needs overflow, extent and alias proofs.

Fusion may remove an intermediate only when it is proven private and
unobservable, every use fits the same ordered workgroup schedule, destination
ownership stays unique, fault attribution/order and masks survive, and no
launch-wide dependency is converted into a barrier. A caller-supplied `inout`
binding remains observable even when source code never reads it again: retain
its required writes, or reject a fusion that would eliminate them. In particular,
`a b tmp gpu.tensor.matmul tmp c gpu.tensor.relu` must preserve tmp; it is not
equivalent to `a b c gpu.tensor.matmul.relu` when tmp is caller-visible.
Preserve f32 association, all evaluated finite-domain checks and separate
multiply/add unless a distinct numeric variant permits changes. ReLU epilogue
is the first example; cross-workgroup softmax or attention fusion requires
explicit retile/pass plans, not wishful single-kernel substitution. Lifetimes
cover producers, all consumers, fault readback and completion; reuse scratch
only after last use is ordered and completion/initialization are known. Report
register estimates, workgroup bytes, global scratch/readback peaks, binding
counts and dispatch counts.

Default scheduling is deterministic: W=64 reductions/scans, 8×8 transpose,
8×8×8 matmul, ascending chunks/K, no network or hardware search. Check these
against actual granted limits; unsupported baseline limits produce a diagnostic.
Optional native subgroup and NVIDIA matrix/AMD MFMA schedules declare exact
target features, supported width, lane mapping, dtype/accumulator, shapes/layouts,
memory scope and numeric variant. Qualify the feature independently on actual
hardware. A matrix schedule may not silently downcast f32 to TF32/f16.
Async copies/software pipelines require checked arrival/wait counts, tail
initialization and fault/cancel behavior; keep synchronous baseline until these
proof obligations land. This does not remove those P006-T02/T03 deliverables.

Opt-in tuning searches only verified schedules: proposed spaces W∈{32,64,128},
transpose tile∈{8,16}, matmul M/N/K tiles∈{8,16,32}, and declared optional
subgroup/matrix/pipeline variants. Filter limits first. The caller must supply
finite positive trial, host-time, compile-time, requested-byte and outstanding-job
ceilings; no default first-launch tuning. Validate every candidate against
independent expectations before timing/caching; preserve losing, wrong,
unsupported and timed-out cases. A host deadline cannot preempt an executing GPU:
stop new trials, quarantine uncertain work, and use isolated-runner recovery.
No winner means the verified deterministic baseline, not another device/CPU.

Cache identity binds source/semantic IR digest, semantic/numeric/fault revisions,
compiler/pipeline/tool/library identities, target architecture/features,
schedule/layout, all shapes/strides/offset/alignment classes, dtype/accumulator,
specialization values, resource limits, device/driver/runtime identity and tuning
protocol/corpus digest. Pipeline instances also bind device generation. Reject
stale/malformed/hash-mismatched entries and revalidate target admission on hits.
WGSL module-text identity differs from specialized-pipeline identity; typed
override values, entry point and layout belong to the latter.

Reserve a new closed `schemaVersion: 2`, `kind: khan-collective-tensor-program`
descriptor with shared `semanticVersion: kir-gpu-collective-tensor-0`, and distinct
`collective-wgsl-0`, `collective-nvptx-0`, `collective-amdgpu-0` target ABIs.
These are proposed identifiers, not accepted loader versions. Separate host
packing/dispatch revisions accompany WebGPU, CUDA and HIP. Schema1 elementwise
descriptors remain closed and unchanged; old consumers reject schema2.
The program descriptor binds the semantic DAG, all pass entries/digests,
typed tensors, layouts, numeric/fault contracts, launch shapes, scratch lifetimes,
initialization, required/granted features/limits and output-validity protocol.

Generate target packing and its offset/size/alignment reflection from one
checked target schema: WGSL has explicit little-endian uniform/storage layouts
and initialized padding; NVPTX has its own pointer/extent/scalar parameter ABI;
AMDGPU has its own AS1 pointers, kernarg alignment, descriptor/HSA metadata.
None borrows another target's native struct layout. Bind final WGSL and embedded
ABI/reflection, LLVM/PTX/cubin or HSACO metadata and every dependency/pass digest
to the sealed producer certificate and external SHA-256 receipts. Package
selection requires semantic equality across variants except declared target
fields, exact feature compatibility and actual-device admission. Native-AOT
grants still forbid PTX-JIT substitution. Tampered pass order, scratch extents,
mask/numeric mode or entry points fail before load/submission. Digests are byte
identity, not publisher authentication or a hostile-compiler proof.

### Proposed proof obligations and external qualification gates

Implementation ordering is source/types and structured verifier → independent
semantic reference → workgroup algorithms/pass planner → target emitters and
closed schemas → existing host lease/package integration → actual execution →
layout/fusion/specialization/tuning. Every stage retains the complete workload
set; this order is not a reduced acceptance subset.

Local obligations require no physical GPU: independent serial/exact integer
expectations; high-precision mathematical f32 expectations plus a separate
scheduled-order model; per-operation capability rejection; descriptor/packing
cross-consumers; uniformity/convergence assertions before and after optimization;
initialized scratch/unique-writer/guard assertions; deterministic emission and
cache invalidation. The oracle must not share reducer, scan, polynomial or
matrix-lowering implementation with the compiler. Test positive uniform loops,
scoped subgroups and negative varying barriers/exits/faults; model widths
{1,4,8,16,32,64} and K009's valid workgroup/count boundary matrix.

Exercise each workload with zero/one/power-of-two±1/ragged extents, five or more
ragged M/N/K triples including M=1, N=1, K<tile and zero, noncontiguous strides,
broadcast reads, rejected writable overlap/physical aliases, invalid masks,
short allocations, poisoned fills and overflow descriptors without huge
allocations. K018's ≥10^4 seeded cases per family and ≥10% overflow descriptor
cases remain required, not claimed executed. Include faults before barriers,
multiple competing deterministic fault keys, reporting/readback failure,
forgotten jobs, cross-stream conflicts, cancellation, stale generations,
allocation/event/device/cleanup failures and numeric adversaries. NaN/infinity,
overflow, subnormal and negative-logarithm cases check rejection/domain behavior,
not tolerant success for unsupported operations.

External gates remain separate: actual final-byte Naga/Tint and browser
compilation/execution; actual CUDA PTX-JIT and native-AOT execution where granted;
actual AMD code-object load/dispatch; real fault/readback/lease/device-loss tests;
independent hand-written WGSL comparisons on each tested adapter; pinned numeric
and optional-feature environment records. Synthetic widths, driver fixtures,
offline assembly and one-device elementwise receipts cannot satisfy these gates.
Cross-vendor qualification retains at least two AMD architecture families and
two NVIDIA compute-capability majors, plus the frozen browser environment
matrix; absent hardware is an acquisition/evidence gap, not a blocker to local
compiler algorithms and not permission to shrink the roadmap.

Only after correctness gates may P006 measurements freeze baselines, flags,
tolerances, tuning budgets, timers, samples and transfer scopes. Report build,
tuning, kernel and end-to-end costs, wins/losses/unsupported cases and uncertainty
under the canonical protocol/threshold registry. Keep portable, specialized and
external-library results separate. This proposed handoff supplies no executed
test, benchmark, hardware qualification, approval or publication evidence.

## P004-T05 staged kernel ports on the NVIDIA backend

Contributing evidence for P004-T05, not task closure. Sources live in
`examples/gpu-ports/` (plus the existing `examples/saxpy.kh`); the executable
checks are `tests/gpu_kernel_ports.rs`; receipts are in `evidence/gpu-ports/`.

| Kernel | Source | WGSL | NVPTX/native sm_120 | Executed on RTX 5090 |
| --- | --- | --- | --- | --- |
| Vector add f32 / u32 / i32 | `examples/gpu-ports/vector-add-*.kh` | emitted | native cubin | yes |
| SAXPY | `examples/saxpy.kh` | emitted | native cubin | yes |
| Fused SAXPY + ReLU (elementwise tensor kernel) | `examples/gpu-ports/saxpy-relu.kh` | emitted | native cubin | yes |
| Whole-tensor reduction, exclusive scan | `tests/fixtures/collective-{reduce,scan}.kh` | dedicated `webgpu-collective-dag` package only | elementwise: **E0503**; native DAG program ([below](#native-whole-tensor-programs-on-nvptx)) | yes |
| Finite-f32 transpose | `tests/fixtures/transpose-f32.kh` | dedicated `webgpu-transpose` package only | elementwise: **E0503**; native tile program ([below](#native-whole-tensor-programs-on-nvptx)) | yes |
| Histogram `tensor.histogram` (K008-AC01) | `examples/gpu-ports/histogram.kh` | dedicated `webgpu-histogram` package ([below](#wgsl-targets-for-histogram-and-gpuatomicadd-proposed)) | native cubin, relaxed device atomics ([below](#native-whole-tensor-programs-on-nvptx)) | yes |
| User-written atomic histogram / scatter-add (`gpu.atomic.add`, [Proposed](#proposed-scalar-atomic-add-for-the-elementwise-profile-elementwise-atomic-add-0)) | `examples/gpu-ports/atomic-{histogram-u32,scatter-add-u32,scatter-add-i32}.kh` | WGSL atomic arrays, ABI `elementwise-atomic-wgsl-0` ([below](#wgsl-targets-for-histogram-and-gpuatomicadd-proposed)) | native cubin | yes |
| Colliding scatter through plain indirect addressing | `examples/gpu-ports/unsupported/scatter-add.kh` | **E0503** | **E0503** | no |
| Workgroup-barrier reduction, softmax, tiled matmul | `examples/gpu-ports/unsupported/` | **E0503** | **E0503** | no |

The elementwise source profile (above) has no loops, shared storage, barriers,
atomics, indirect addressing, division or transcendental functions, so those
rows are unsupported gates (the whole-tensor words run through the separate native
programs below). Each is pinned with its exact diagnostic by
`unsupported_kernels_stop_at_exact_source_profile_diagnostics_for_every_target`
and by the production CLI test; the same diagnostics are recorded in
`evidence/gpu-ports/unsupported-gates-2026-11-14.json`. None is rewritten into
raw PTX/LLVM and no CPU fallback exists. The reduction/scan/transpose sources are
accepted only by the WGSL-only dedicated targets, which emit packages without
device execution here. A colliding scatter through *plain* indirect addressing stays
refused; collisions are expressed with the Proposed `gpu.atomic.add` (below). The
retained `unsupported-gates-2026-11-14.json` records `gpu.atomic.add` as refused at that
date; that word is now implemented, so the entry is historical (its source moved to
`examples/gpu-ports/atomic-histogram-u32.kh`).

Hardware command (RTX 5090, native AOT, PTX JIT disabled):

```sh
CUDA_DISABLE_PTX_JIT=1 KHAN_GPU_PORTS_RECEIPT=/new/receipt.json \
  cargo test --manifest-path khan/Cargo.toml --test gpu_kernel_ports sm120 -- --ignored --nocapture
```

The test compiles every port at workgroup sizes 1, 64 and 256 through real
`llc` and `ptxas`, loads each cubin with native-only `CudaRuntime`, and compares
the destination bytes with independent Rust arithmetic (exact: Khan disables FMA
contraction). Lengths are 0, 1, 2, 31–33, 63–65, 255–257, 1025, 4099, 65537, 65521,
262139 and the largest prime within the 1,048,576 cap (1,048,573); block size 1 stops at
4099. Every length runs with exact-size buffers and with 256 sentinel words after the
logical end, which must stay untouched; input bindings must stay unchanged; length
1,048,577 must be a `Budget` refusal. The checked-IR evaluator is cross-checked
separately on the same lengths. f32 inputs are finite; the numeric-domain proof stays
caller-assumed (`FiniteDomain::CallerAssumedFinite`).

`compute-sanitizer` memcheck (with `--leak-check full`), racecheck, synccheck and
initcheck run over the same ignored test with `--target-processes application-only`.
Racecheck and synccheck are vacuous for these kernels, which have no shared memory
or barrier; they are retained as negative receipts, not synchronization evidence.
Tensor tiling and AMD/HIP execution remain open for P004-T05, K008, K009, K010 and K018; a source-level workgroup barrier is the Proposed [structured profile](#proposed-structured-control-flow-workgroup-memory-and-the-workgroup-barrier-structured-workgroup-0).

### Native whole-tensor programs on NVPTX

`gpu_native_collective` lowers the existing checked whole-tensor sources to real
native cubins. A `NativeProgram` is sealed (only `from_*` constructors consume a
checked source witness) and carries one kernel per pass, a resource list (resource 0
is the caller's input, 1 the caller's initialized output, later ones private scratch)
and launch grids. `compile` runs the pinned `llc` then `ptxas` and cubin validation
for every kernel, through the same assembler as elementwise kernels
(`gpu::assemble_native_pass`, one pointer/length pair per binding, scalars, logical
length and a private fault word). `CudaRuntime::load_native_collective` loads the
real cubins (no PTX fallback) and `run_native_collective` launches the passes in
stream order, waits, reads the fault word and returns the output only when it is
clean. The run is synchronous: the input is leased read-only and the output
exclusively for its duration, but there is no asynchronous job lease for this route.

**Histogram (K008-AC01).** `kernel h(in indices Buffer<u32>, inout counts Buffer<u32>)
{ indices counts tensor.histogram }` is accepted by `gpu_histogram::compile(source,
length, bins, limits)`, specialized by explicit lengths (each at most 1,048,576).
Semantics follow the histogram baseline above exactly: a zero-fill pass writes every
count, then each index lane does one relaxed `atomicrmw add` (PTX
`atom.relaxed.sys.global.add.u32` from LLVM 23.1.7, which prints the order and the system scope of
a monotonic `atomicrmw`; LLVM 22.1.8 printed `atom.global.add.u32`, SASS
`REDG.E.ADD.STRONG.SYS`, previously `REDG.E.ADD.STRONG.GPU`) on its bin; an index at or above the bin count is not
wrapped but atomically minimizes the fault word with its logical index, so the host
reports the minimum failing index and every output is invalid. Zero indices dispatch
only the zero-fill; zero bins fault every index; both zero dispatch nothing. The
checked host reference (`gpu_collectives::Operation::Histogram`) is the CPU oracle and
agrees with an independent counting loop in the tests. The WGSL target is a separate package
([below](#wgsl-targets-for-histogram-and-gpuatomicadd-proposed)); the other fixed WGSL packages are under `web/`.

**Scalar atomics.** The normative spec defined user atomics only as the tensor-profile
operations (`gpu.tensor.histogram`, the optional atomic scatter schedule) and the fault
word, so scalar `gpu.atomic.add` was first refused. The Proposed
[`elementwise-atomic-add-0`](#proposed-scalar-atomic-add-for-the-elementwise-profile-elementwise-atomic-add-0)
section now defines it, pending owner and ADR review, and it is implemented for NVPTX.

**Reduction and scan.** `from_collective` consumes the existing checked
`gpu_collective_source::CheckedSource` (`tensor.reduce.add.wrap`,
`tensor.scan.exclusive.add.wrap`) and the existing `gpu_collective_dag` planner, which
alone decides resources, pass kinds, lengths and group counts; each planned pass is
one native launch. The five kernels mirror the fixed W=64 WGSL shaders and the spec's
fixed trees: reduce (adjacent-pair sum, strides 1…32, one barrier per stage), scan
(Blelloch up/down sweep, group totals, recursive top level, offset pass) and fill.
Each workgroup uses one 64-word workgroup array; every lane stores its (zero-padded)
element and reaches every barrier, tail and short lanes only change data.

**Transpose.** `from_transpose` consumes `gpu_transpose::CheckedSource` and its plan:
one 64-lane workgroup per 8×8 source tile, guarded load into a `[8][9]` shared tile
plus a validity tile, a barrier, then guarded swapped stores. Data move as integer
bits, so `-0.0`, subnormals and every finite pattern are preserved bit-for-bit. A
NaN/infinity source element is not stored; it atomically minimizes the fault word with
its source-linear index, and the run fails with `ErrorKind::Numeric` and an invalid
output. `CudaRuntime::upload_f32_bit_patterns` (new) creates the f32 input for this,
since ordinary `upload` rejects nonfinite floats; such a buffer cannot feed an
elementwise kernel.

**Barrier legality (K014/K009).** Each barrier kernel is `convergent`, takes
`llvm.experimental.convergence.entry` and binds that token to every
`llvm.nvvm.barrier.cta.sync.aligned.all` through a `convergencectrl` operand bundle
(LLVM 23.1.7's NVPTX backend accepts this; the spec's token requirement is met
literally). The kernels contain no loops, calls or early returns: barriers are at the
top level of straight-line code, a single `ret` follows the last barrier, and
data-dependent branches rejoin before each barrier. The tests assert the token binding,
the single return after the last barrier and the exact optimized PTX barrier count
(reduce 7, scan 14, transpose 1). Scope note: the kernels are fixed templates, not
user-written control flow, so there is no divergence analysis here; that remains
required for any source-level barrier.

**Limits discovered.** A source witness needs the checked host semantics, and the
unchanged 1e9 reference-work ceiling admits scan only up to 409,792 elements and reduce
up to 458,688 (the DAG target cap is 4,194,240), so the largest ragged lengths run are
the primes 408,997 (scan) and 457,987 (reduce); larger lengths are refused with E0510
at compile time, and the refusal is asserted. Transpose is bounded by the existing
1,048,576-element cap; shapes up to 2×524,269 and 524,269×1 run.

Hardware command and receipts:

```sh
CUDA_DISABLE_PTX_JIT=1 KHAN_GPU_COLLECTIVE_RECEIPT=/new/receipt.json cargo test \
  --manifest-path khan/Cargo.toml --test gpu_native_collective sm120 -- --ignored --nocapture
```

`sm120_histogram_collisions_match_cpu_reference_and_faults_are_exact` runs five index
distributions (all in one bin, two hot bins with 99% of the traffic, u^4-skewed,
uniform, round-robin) over bin counts 1, 2, 7, 64, 251 and 1024 and lengths 0, 1, 2,
31–33, 63–65, 255–257, 1025, 4099, 65521, 262139 and 1,048,573 (the largest prime under
the cap), 414 cells in all, against an independent counting loop; each cell also checks
that the counts sum to the length (no lost or duplicated increment), that the buffer
was pre-filled with garbage and fully replaced, and that the indices are unchanged.
Seven fault cells (bad indices at the first, last, tile edge and several positions,
`u32::MAX`, zero bins) check the exact minimum failing logical index against the host
reference and that the counts are invalid until reinitialized. Wrong extents and
aliased buffers are refused before any launch. Receipts:
`evidence/gpu-ports/rtx5090-histogram-receipt-2026-11-14.json` and
`evidence/gpu-ports/histogram-compute-sanitizer-*.log` (memcheck with `--leak-check
full`, racecheck, synccheck and initcheck, each 0 errors; racecheck/synccheck are
vacuous for the histogram because it has no shared memory or barrier, while memcheck
covers its atomics). The tensor test
`sm120_reduce_scan_and_transpose_match_independent_oracles_on_ragged_shapes`
(`--test gpu_native_tensors`) runs 84 reduce+scan cells (28 ragged lengths from 0 to
408,997 crossing the 64/4096/262144 plan thresholds, each over random, all-ones and
wrapping-ramp data with garbage-filled outputs) against an independent wrapping sum and
exclusive prefix, 23 transpose shapes bit-exactly and five nonfinite fault cells.
Receipts: `evidence/gpu-ports/rtx5090-tensors-receipt-2026-11-14.json` and
`evidence/gpu-ports/tensors-compute-sanitizer-*.log`. Here racecheck and synccheck
observe real shared-memory traffic and 14-barrier kernels, so their zero results are
meaningful, not vacuous. A sensitivity control keeps that honest
(`evidence/gpu-ports/racecheck-control/`: `run.sh`, a small CUDA-driver launcher
`control.c`, the Khan-emitted LLVM and the captured output): the same three Khan kernels
(reduce, scan, transpose) are run unchanged and again with every `bar.sync` deleted
from their PTX. Racecheck reports 0 hazards for the Khan images and 6, 12 and 2
hazards for the barrier-free mutants (the mutant reduce also returns the wrong sum, 48
instead of 64); synccheck stays at 0 for both, as it should, since a missing barrier is
a race, not a divergent barrier. The launcher is not part of the Khan runtime. Remaining open: asynchronous job leases for this route,
AMD/HIP, WGSL execution of these programs and atomic scatter (a source-level barrier is the
[structured profile](#proposed-structured-control-flow-workgroup-memory-and-the-workgroup-barrier-structured-workgroup-0)).

**`gpu.workgroup.barrier` as a source word (superseded).** The elementwise profile has no
workgroup memory declaration, no structured control flow and no validity bit, so a lone barrier
there could not affect any value and the elementwise front end still refuses the word
(`unsupported GPU word/call/collective: gpu.workgroup.barrier`; `gpu::compile`, AMDGPU, the
debug bundle and the web-dist `gpu` section). The vocabulary this paragraph asked for (workgroup
memory, structured uniform branches and bounded loops, a tail-participating lowering) is the
Proposed [`structured-workgroup-0` profile](#proposed-structured-control-flow-workgroup-memory-and-the-workgroup-barrier-structured-workgroup-0),
which the CLI selects for sources that use its words.

## PROPOSED scalar atomic add for the elementwise profile (`elementwise-atomic-add-0`)

**Status: Proposed implementation decision, pending owner and ADR review.** No ADR
accepts it and it is not a qualified or published contract. It is an incremental
profile on top of the implemented elementwise profile and the normative histogram
baseline above; every behavior it does not mention is unchanged. It adds the minimum
that ADR-K008-AC01 (internal design record)
needs from user-written source: a colliding histogram or scatter-add whose collisions
are resolved by a supported atomic operation.

ADR clauses implemented:

- **K008** (implementation obligations): "An irregular scatter example must demonstrate
  race prevention, collision handling, or a supported atomic operation rather than
  assuming disjoint indices" is met by the operation below; "Treat unordered
  floating-point atomic updates and reductions under an explicit numeric contract" is
  met by admitting integers only (no float contract exists, so f32 is refused).
  Acceptance: K008-AC01.
- **K018** (safe indexing): the data-dependent index is checked on every execution
  before any access, and failure uses the private fault-word protocol with a
  participation-safe failure path (no collective or barrier exists in this profile).
- **K014**: an atomic add is not a collective and takes no participation; a faulting
  lane stops without bypassing any required synchronization.
- **K009**: nothing depends on subgroup width, warp size or schedule order.
- The existing histogram baseline: same exact count semantics, same minimum-failing-index
  fault rule, and the existing statement that integer atomic updates are relaxed
  device-memory operations that publish no payload.

| Item | Contract |
| --- | --- |
| Word | `gpu.atomic.add` |
| Stack effect | `binding index value --` (same operand order as `gpu.store`; produces nothing) |
| Binding | borrowed, initialized `inout` `Buffer<u32>` or `Buffer<i32>` |
| Operands | `index` is any u32 SSA value (loaded, computed or constant); `value` has the binding's element type |
| Arithmetic | addition modulo 2^32; i32 uses the same two's-complement bits |
| Memory order | relaxed device-memory read-modify-write; atomic with respect to every other atomic add in the dispatch; publishes no other data |
| Result | none. A returned old value is excluded: it would expose the schedule-dependent order |
| f32 | refused (E0503): no numeric contract for unordered floating-point atomics exists |
| Targets | NVPTX/native, WGSL (ABI `elementwise-atomic-wgsl-0`) and AMDGPU (emitted and compiled to code objects, never executed on a device); the elementwise native-debug profile (`native-lines-v1`) refuses with E0503 (the tensor histogram's atomics are covered by the separate `native-program-lines-v1` profile) |

**Address rule.** Unlike `gpu.load`/`gpu.store`, whose address must be the proved
invocation index, an atomic add may use any u32 value. Before each execution the
lowering checks `index < element count of the binding` against the physical extent. An
out-of-range index performs no update; the invocation atomically minimizes the private
fault word with its invocation index and executes no later operation. The fault word
starts at u32MAX and is read only after queue completion, exactly as in the elementwise
bounds protocol. The reported key is the **minimum failing invocation index** across the
dispatch (equal to the source index in the histogram, which indexes by `gpu.index`). Any
fault invalidates every output, other invocations may already have updated, and there is
no CPU replay. An index operand of type i32 is rejected (E0501); index arithmetic must
be explicit u32.

**Binding extent.** An atomically bound buffer's extent is independent of the logical
length (a histogram has fewer bins than lanes). It is exempt from the rule that every
binding covers the logical length and from the per-lane shortness guard; it may have any
element count, including zero (every atomic then faults). Its initial contents are the
accumulation base: the kernel does not zero them. Non-atomic bindings keep the existing
rule. The output of an atomic binding is the whole binding.

**Aliasing rule (verifier-enforced).** Within one kernel, and therefore one dispatch, a
binding used by any `gpu.atomic.add` admits no `gpu.load` or `gpu.store` of that binding;
the verifier rejects the kernel with E0501 at the plain access. Several atomic adds may
share a binding, and a binding must be `inout`. Distinct bindings remain physically
disjoint under the existing alias policy. Because the host never reads an atomic binding
during the dispatch and atomics do not publish payload, no plain access can observe a
partial update.

**Determinism.** Integer addition modulo 2^32 is commutative and associative. For a
dispatch with no fault, every element of an atomically bound buffer equals its initial
value plus the sum, modulo 2^32, of the contributions addressed to it, regardless of
schedule, warp width, block size, contention or atomic implementation. The CPU reference
adds in ascending invocation order and is exact. Nothing else about the dispatch is
observable: there is no old-value result and no ordering between lanes. With a fault, all
contents are unspecified (invalid) and only the minimum failing invocation index is
deterministic.

**Open decisions for review.** (1) A returned old value (fetch-add) and other atomic
operations (min, max, and, or, xor). (2) A numeric contract for f32 atomics. (3) A fault
site table: with several atomics in one invocation the key identifies the invocation, not
the operation. (4) AMDGPU execution (AMDGPU emission and code objects exist but have never run on a device; WGSL: implemented, [below](#wgsl-targets-for-histogram-and-gpuatomicadd-proposed)). (5) Whether
`gpu.atomic.add` should accept an i32 index with a checked non-negative rule.

**Implementation status (experimental).** Implemented end to end for the NVPTX/native
target: `OperationKind::AtomicAdd` in the checked IR; the parser word `gpu.atomic.add`;
verifier rules (inout binding, u32 index, element-typed value, f32 refused with E0503,
no plain `gpu.load`/`gpu.store` of an atomically bound binding, E0501 at the plain
access, enforced in `gpu::verify` and so also for hand-built IR); the CPU reference
(`gpu::evaluate`: ascending invocations, modular add on the live buffer, an out-of-range
index fails with R005 naming the minimum failing invocation); and NVPTX lowering
(`zext` index, `icmp uge` against the binding's `%len`, a fault branch with
`atomicrmw umin` on the fault word that exits the invocation, then
`atomicrmw add ... monotonic`; PTX `atom/red.global.add.u32`). An atomic binding is
exempt from the per-lane shortness guard, so a kernel whose only binding is atomic has no
guard (`br i1 false`). `NvptxBinding::atomic` and `"atomic":true` in the reflection mark
such bindings; kernels without atomics keep byte-identical reflection. The CUDA runtime
exempts atomic bindings from the logical-length extent check and reports the whole binding
as the output (a zero-length launch dispatches nothing and reports no bytes). A typed E0503
refusal naming the atomic remains for the elementwise native-debug profile (which
assumes straight-line bodies; the tensor histogram's atomics have the separate native-program debug profile in [gpu-native-debug.md](gpu-native-debug.md)). WGSL emission and dispatch planning were refused here first and are
now implemented ([below](#wgsl-targets-for-histogram-and-gpuatomicadd-proposed)).

Evidence (RTX 5090, native AOT, PTX JIT disabled; command in the test header):
`sm120_user_written_atomic_histogram_and_scatter_match_cpu_reference` in
`tests/gpu_atomic.rs` runs three user-written sources
(`examples/gpu-ports/atomic-histogram-u32.kh`, `atomic-scatter-add-u32.kh`,
`atomic-scatter-add-i32.kh`) over five collision distributions (all lanes on one
destination, two hot destinations with 99% of the traffic, u^4-skewed, uniform,
round-robin), destination counts 1, 2, 7, 64, 251 and 1024 (always shorter than the
lane count) and lengths 0 to 1,048,573, each with a nonzero initial base, against both an
independent accumulation loop and the checked CPU reference; wrapping `u32` payloads and
negative `i32` payloads are included. Eight fault cells (out-of-range at several
positions, `u32::MAX`, an empty destination, three failing lanes at the largest prime)
check the exact minimum failing lane and that the output is invalid afterwards.
Negative tests cover plain-load/plain-store aliasing (source and hand-built IR), a
read-only binding, f32, an i32 index, a mistyped value and stack shape errors, plus the
four refusals above and the production CLI. Receipts:
`evidence/gpu-ports/rtx5090-atomic-receipt-2026-11-14.json` and
`evidence/gpu-ports/atomic-compute-sanitizer-*.log` (memcheck with `--leak-check full`,
racecheck, synccheck and initcheck, each 0 errors; memcheck covers the checked atomic
addresses, racecheck and synccheck are vacuous because the kernels have no shared memory
or barrier, and racecheck does not model device-memory atomics as races). Relative to the tensor
`histogram` program above, this runs the same collision semantics from user source
rather than a fixed whole-tensor word.

## WGSL targets for histogram and `gpu.atomic.add` (Proposed)

Both lowerings keep the NVPTX semantics above exactly: relaxed modulo-2^32 integer adds, a per-add
bounds check, the fault word starts at u32MAX and receives the **minimum failing invocation (index)**
through `atomicMin`, every output is invalid after a fault, no replay.

**`tensor.histogram`** (`khan build <kernel.kh> --target webgpu-histogram --logical-length N --bins B
-o <package.json>`; `gpu_collective_wgsl::emit_histogram`). One fixed W64 shader
(`web/shaders/histogram-u32-w64.mjs`, embedded by Rust from the same literal), profile
`histogram-u32-w64-0`, canonical single-line JSON package (reflection plus exact shader) pinned by its
SHA-256 and rebuilt by `web/histogram-package.mjs` for byte comparison. Bindings: read `indices`,
`array<atomic<u32>>` counts, a 16-byte uniform (`length`, `bins`), the fault word. The host zero-fills
the counts on the device (`clearBuffer`) in the same command encoder before the count pass; extents
are capped at 1,048,576. Zero indices dispatch only the clear; zero bins with indices is resolved by
the host as a fault at index 0 (a zero-extent binding has no GPU object; every lane would fault) and is
flagged `hostResolved`; both zero dispatch nothing. `GpuRuntime.submitHistogram` returns the counts
and throws `HISTOGRAM_FAULT` (`logicalIndex`, `faultClass: BinOutOfRange`).

**`gpu.atomic.add`** (`gpu::emit` delegates to `gpu_collective_wgsl::emit_atomic_kernel`). ABI
`elementwise-atomic-wgsl-0`, distinct from `elementwise-wgsl-0` so a consumer that does not know atomic
bindings refuses the package rather than applying the logical-length extent rule. Atomic bindings are
`array<atomic<u32>>` / `array<atomic<i32>>`, carry `"atomic":true`, and the reflection has an
`atomics` object (`bindings`, `extent: binding-independent-of-logical-length`, `index:
checked-u32-per-operation`, `faultKey: invocation-index`, `order: relaxed`, `resultValue: none`) and a
`private-sha256-<16 hex>` build id. Each atomic add is `if (idx >= arrayLength(&bN)) { _ =
atomicMin(&fault, i); return; }` then `_ = atomicAdd(&bN[idx], v)`; atomic bindings are not in the
per-lane shortness guard; plain bindings keep it. `gpu::plan_dispatch` exempts atomic bindings from the
`element_count >= length` rule only. `web/kernel-package.mjs` validates the ABI strictly (flag only on
read_write u32/i32 bindings, `atomics` must equal the flagged slots, no unknown field);
`GpuRuntime.submitKernel` skips the logical-length extent check for atomic bindings, reads back the
whole binding, and resolves a zero-extent atomic binding with `R005` at lane 0 (`hostResolved`).
f32 atomics and returned old values stay refused; AMDGPU atomics are emitted and compiled but unexecuted.

**Web-dist `gpu` section.** `khan build prog.kh --target wasm32-web --wasm-feature-sets --gpu-kernel
<kernel.kh>[:<fallback entry>] ... -o <dir>` lists each elementwise kernel as `wgsl/<entry>.<sha12>.wgsl`
and `reflection/<entry>.<sha12>.json` (bytes identical to `--target webgpu-wgsl`), sets target `webgpu`
and a `fallback_entry` naming a Wasm entry point. The loader (`gpu.loadKernel`) and `verifyWebAssets`
check size, digest, MIME, the reflection against the semantic record in the WGSL, and the manifest row's
workgroup size and binding count (`V014`); the kernel package handle never crosses module graphs, so the
call also returns the verified bytes for the runtime's own `loadKernelPackage`.

Evidence: `tests/gpu_histogram_wgsl.rs` (Naga 31.0.1 validation with a failing control, canonical
bytes, CLI); `web/test/gpu-wgsl-targets.test.mjs` and `web/test/web-gpu-section.test.mjs` (Rust/JS
canonical agreement, mutant matrices, fake-device protocol models, loader mutants); real WebGPU
execution with CPU-reference comparison in `evidence/web/webgpu-wgsl/` (`web/qualification/run-webgpu.mjs`,
headed Chrome under xvfb with `--enable-unsafe-webgpu`, so `experimental`): see
[web-wgsl-targets.md](web-wgsl-targets.md).

## P006-T01 tile planner, masks and fusion legality (Proposed choices)

Groundwork for tiled matmul under the Proposed tensor profile above; not an accepted
contract and not a qualification. `gpu_tile_plan` is pure checked arithmetic: shape and size
errors are rejected before any allocation or launch. Where this document left a choice open
the conservative option was taken and is listed here as **Proposed, pending owner/ADR review**.

Implemented as specified: fixed 8×8 output tiles, 64 lanes, K blocks of 8 in ascending order,
grid `[ceil(N/8), ceil(M/8), batch]`, `gpu.tile.mask` (element `(i,j)` true exactly when
`origin+(i,j)` is inside the extent, no wraparound), K=0 writing zero, empty outputs
dispatching nothing, two 8×8 f32 shared tiles (512 bytes) and two barriers per K block.

Proposed choices (each conservative; none is in the normative table):

1. **Per-tensor cap.** Each of A, B and C has at most 1,048,576 elements and the batch is at
   most 65,535 (grid z). Larger or u64-overflowing sizes are E0514 before any allocation. The
   cap is the CUDA runtime's per-submission logical cap, not a language limit.
2. **Exhaustive access audit.** `audit_masked_accesses` walks every workgroup, K block and
   lane exactly as the kernel does and proves: a true mask never addresses outside a tensor,
   each A element is loaded once per column tile, each B element once per row tile, each C
   element stored exactly once. An over-budget walk fails; it never samples.
3. **Fusion legality.** The spec requires only "no caller-visible pre-activation". The planner
   fuses a matmul into a following ReLU only when the pre-activation is compiler-private
   scratch written solely by the matmul and read solely by the ReLU; the ReLU destination is
   not a matmul operand and no step between the pair reads or writes it (moving the
   destination write earlier must change nothing). Otherwise the ReLU is kept with a typed
   reason (`no-matmul-producer`, `pre-activation-observable`, `pre-activation-consumed`,
   `destination-hazard`, `destination-aliases-operand`); malformed graphs are E0515.
4. **Single assignment.** Every written tensor has one writer, mirroring the host reference's
   rule; inputs are never written; scratch is never read before it is written.
5. **Equal batching.** Batched matmul needs identical batches; there is no implicit broadcast.

Evidence (CPU only): `conformance/gpu-tile-v1.json`, whose expectations were computed
independently by `conformance/gpu-tile-v1.gen.py` from closed-form tile arithmetic, holds 25
mask/shape cases (M=1, N=1, K below the tile, K=0, zero M/N/batch, rank 3), 12 size
rejections and 24 fusion cases (5 legal, 7 kept covering every refusal reason, 12 malformed).
`tests/gpu_tile_plan.rs` checks the planner and audit against it, runs a 10,000-case seeded
size sweep (sizes from {0, 1, 2^k±1, values near the index maximum divided by the element
stride}; over 1,000 cases overflow a 32-bit element-index×4 product and over 1,000 a 64-bit
one, all rejected before allocation, admitted cases audited) against wide-integer admission,
and runs every fusion decision on the checked host reference, comparing every caller-visible
output bit-for-bit before and after (plus a mutant proving an illegal fusion changes the
result). This covers only the planner family of K018-AC03; it has no optimized-versus-checked
kernel comparison.

### Checked tile IR and native tiled matmul (P006-T01, Proposed choices)

`gpu_tile` is the minimal checked tile IR for `gpu.tensor.matmul` and `gpu.tensor.matmul.relu`
over the tile vocabulary already defined above (`gpu.tile.mask`, `gpu.tile.load` with explicit
fill, `gpu.tile.transpose`, `gpu.tile.store`); it adds **no source word**. A `TileProgram` is
untrusted; `gpu_tile::verify` mints an immutable `CheckedTile` (E0516 on violation):

- **Tile type and layout propagation.** Every tile carries axis labels `(M,K)`, `(K,N)` or
  `(N,K)` and the identity of the load that owns its shared words. `gpu.tile.transpose` swaps
  the labels; the multiply-accumulate needs exactly `(M,K) × (K,N)`, so a right operand stored
  `[N][K]` is valid only through a transpose. Tile origins are the workgroup's row or column
  block or the K block and must match the tensor axis they index.
- **Masking.** A load or store may use only the `gpu.tile.mask` of its own tensor and origin,
  and the explicit fill of any load feeding the ordered sum must be +0.0.
- **Fusion legality inside the IR.** One accumulate in the K loop, nothing stored there, and
  one store in the epilogue; ReLU appears at most once, after the complete accumulation and
  before that store, so no pre-activation is ever stored.
- **Shared-memory plan.** One initialized 64-word tile per load (two tiles, 512 bytes), every
  lane writing its word (masked-off lanes write the fill) before the first barrier, and two
  barriers per K block, within a 48 KiB static budget.

`gpu_tile::evaluate` is the CPU reference with the device's exact order (per output tile, per
ascending K block, masked loads, eight separate multiply/add steps per block, ReLU on the complete
sum, masked store); on a fault the output is left untouched. `gpu_tile::compile` accepts exactly
`a b c gpu.tensor.matmul[.relu]` over `in`, `in`, `inout` `Buffer<f32>` bindings
(`examples/gpu-ports/tile-matmul{,-relu}.kh`); every other `gpu.tensor.*` word is E0503 ("no tile
lowering yet"), the elementwise `gpu::compile` rejects the tensor words (E0503) so no WGSL is
produced, and tile programs have no WGSL lowering (their compile-only AMDGPU port is in [amdgpu-corpus.md](amdgpu-corpus.md)). `gpu_tile_nvptx::lower_ir` /
`lower_source` lower the verified instruction list (not a template) to one real llc/ptxas cubin:
64 lanes per 8×8 tile, guarded loads into the planned shared tiles, a uniform-trip-count K loop
carrying a `llvm.experimental.convergence.loop` token bound (like the entry token) to both
barriers, eight ordered `fmul`/`fadd` pairs per block (no FMA, asserted in LLVM and PTX), ReLU
via `fcmp ogt`/`select` on the complete sum, and a masked store. The kernel is shape-generic
(M, K, N are launch scalars) and its artifact is bound to the source bytes or the IR structure,
never to a shape. `CudaRuntime::run_native_program` runs programs with several read-only inputs
(inputs and output must be distinct, exact-size allocations).

Proposed choices made here (pending owner/ADR review):

6. **Shapes at compile time.** The spec's `Tensor<T,R>` binding syntax is not introduced; the
   source uses `Buffer<f32>` bindings plus an explicit contiguous row-major shape, as the other
   whole-tensor sources do. A source witness needs the checked host semantics, so the unchanged
   host work ceiling bounds source shapes to about 7.8 million multiply-adds; larger shapes run
   through the verified IR path against the naive oracle only.
7. **Zero-padded accumulation.** K positions beyond the extent are loaded as +0.0 in both
   operands and are accumulated as +0.0 products instead of being skipped. This is bit-exact
   with the reference (an accumulator never holds -0.0, and 0+0 = +0), which is why the
   verifier insists on a +0.0 fill.
8. **Fault key.** A NaN/infinity operand, product or sum atomically minimizes the private fault
   word with the **first output index whose dot product consumes it** (an A element: the first
   column of its row; a B element: the first row of its column; a product or sum: its own
   output). This equals the checked host reference's first fault mapped to an output and is
   independent of schedule; the run fails with `ErrorKind::Numeric` and C is invalid.
9. **Transposed right operand.** The `(N,K)`-stored right operand with `gpu.tile.transpose` is
   reachable only through the IR builder (`RightLayout::Transposed`), because no source word
   requests a transposed view; it is lowered as a view over the same shared tile and verified
   bit-exact on hardware.
10. **Compiler-internal multiply-accumulate.** The accumulate and the epilogue ReLU are IR
    instructions, not words; they realize the spec's matmul algorithm and are not user syntax.
11. **Convergence.** The K loop uses the LLVM 23.1.7 convergence-loop token accepted by the
    NVPTX backend; loads and stores rely on the planner's exhaustive audit plus the runtime's
    exact-extent check instead of per-access physical checks.

Evidence (RTX 5090, native AOT, PTX JIT disabled; command in the test header):
`sm120_tiled_matmul_relu_matches_every_reference_on_ragged_shapes_and_faults_exactly` in
`tests/gpu_tile_native.rs` runs 124 cells (31 shapes × ReLU on/off × stored/transposed right):
24 ragged shapes including M=1, N=1, K below the tile, K=0, zero M/N/batch, rank 3 and a
130×129×131 case, and 7 larger ones (K=20,000; K=4,099; M=4,099; N=4,099; batched 6×65×66×67;
512×32×512; 200×199×197), every result bit-identical to the independent naive oracle and the
tile evaluator, and, for source-path shapes, to the checked host reference. All buffers are
exact size so a masked access that strays is caught by memcheck; empty outputs launch nothing and
stay untouched. Eighteen fault cells (nine inputs, both layouts) match the exact first consuming
output and leave C invalid; five cases compare the fused matmul+ReLU with matmul followed by a
separate elementwise ReLU kernel on the device bit-for-bit; wrong input count, aliased inputs
and wrong extents are refused before any launch. Receipts: the 2026-11-14 RTX 5090 receipt
`evidence/gpu-ports/rtx5090-tile-matmul-receipt-2026-11-14.json` (LLVM 22.1.8 cubin digests), the
2026-12-10 re-run on the same compute capability 12.0 with LLVM 23.1.7 (an RTX 5080: all cells
agree, only the cubin digests differ) `evidence/gpu-ports/rtx5080-tile-matmul-receipt-2026-12-10.json`, and
`evidence/gpu-ports/tile-matmul-compute-sanitizer-*.log`. Racecheck and synccheck observe real
shared-memory traffic; the control in `evidence/gpu-ports/racecheck-control-tile/` deletes every
`bar.sync` from the same Khan PTX and racecheck reports a hazard and the result is wrong in 18 of
90 elements, while the Khan kernel reports none. Still open: tensor-core or other specialized
schedules, tiles other than 8×8, batched broadcast, WGSL tile lowering, the remaining
`gpu.tensor.*` words (softmax, layernorm, attention), and optimized-versus-checked kernel
comparison for K018-AC03.

#### Tile matmul through the production CLI (Proposed choice)

The CLI builds tile matmul sources for NVIDIA native targets. `khan build <kernel.kh> --target nvptx64 --gpu-arch sm_120
--emit ptx|llvm|cubin -o <out>` accepts a kernel whose body is exactly `a b c gpu.tensor.matmul` or
`a b c gpu.tensor.matmul.relu` over `in`, `in`, `inout` `Buffer<f32>` bindings (`examples/gpu-ports/tile-matmul.kh`,
`tile-matmul-relu.kh`). It selects the tile pipeline when the elementwise compiler stops at one of those two words; every
other failure, including `gpu.tensor.softmax`, keeps its elementwise diagnostic and exit code. The image is shape
independent because M, N, K and batch are kernel scalars, so the CLI takes no shape flag and compiles against a fixed
1×1×1 placeholder shape. Tile images use the fixed 64-lane, 8×8 tile schedule, so `--workgroup-size` is accepted only as
64; any other value is a diagnostic instead of a silent no-op. Output extension rules, the pinned `ptxas` cubin path and
the reflection and receipt side outputs are those of the elementwise nvptx64 builds. The cubin is byte-identical to the
library `lower_source` cubin (`tests/gpu_tile_cli.rs`). Source-expressible images reproduce 2 of the 4 `cubinSha256`
digests in the RTX 5090 tile receipt; the other 2 belong to the IR-only transposed-right-layout program, which no source
spelling builds (`evidence/gpu-ports/tile-matmul-cli-reproduction-2026-11-14.json`). `--target webgpu-wgsl` still
refuses tile sources with the unchanged E0503.

## P006-T02/T03/T04 scheduled tiled matmul, tensor-core modes and bounded tuning (Proposed choices)

Builds on the checked tile IR above; not an accepted contract and not a qualification. The 8×8
baseline is unchanged and stays the default for tiny work. All items below are **Proposed, pending
owner/ADR review**. Sources: `gpu_tile_sched.rs` (capability model, legality, resource plan, bank
model, deterministic heuristic, mma tolerance), `gpu_tile_opt_nvptx.rs` (lowering),
`gpu_tile_tune.rs` (bounded tuner and cache).

### T02: coalescing, shared layouts, pipeline, async copies (exact family, bit-identical)

Exact tiled schedules use `bm×bn` tiles (16/32/64), K blocks 8/16/32 and `tm×tn` outputs per thread
(strided so consecutive lanes touch consecutive columns). Cooperative loads map consecutive lanes to
consecutive global addresses along the operand's contiguous axis (`[k][n]` along n, `[n][k]` along
k). Shared rows are padded by a per-operand pad chosen by the analytic bank-conflict model
(`TiledSchedule::pads`, pure function of the tile shape; never worse than unpadded, ≤2-way residual).
The `CpAsyncDoubleBuffer` schedule (sm_80+) stages the next K block with `cp.async` (zero-fill
src-size 0 for masked-off elements, so a masked element is never read) while the current block is
multiplied: one barrier per K block, one `cp.async.commit_group` per issuing path, `wait_group 0`
before the publishing barrier. Every output keeps the baseline's ordered separate f32 multiply/add in
ascending K, so results are bit-identical to the baseline; the fault key (first consuming output) is
unchanged, folded per thread in registers with one atomic only on a faulting thread.

Proposed choices: 12. **Bit-identical exact family.** Larger tiles, padding and pipelining may not
change a bit of the result; this is tested against the independent naive oracle and the baseline.
13. **Finite check on the final accumulator.** A non-finite accumulator never becomes finite, so
checking the complete sum equals the baseline's per-step checks. 14. **Resource caps.** ≤256
threads, ≤32 staged elements per thread per K block, ≤8 mma tiles per warp (keeps every artifact
under the 1 MiB budget and registers bounded). 15. **Module budget.** Each schedule is its own
module; the runtime's module budget (32) bounds sweeps, so test harnesses recycle the runtime.

### T03: tensor-core modes (explicit numeric opt-in)

`NumericMode::{ExactF32, MmaF16F32, MmaBf16F32}`. The mma modes round f32 inputs to f16/bf16
(round-to-nearest-even) and use `mma.sync.aligned.m16n8k16` with f32 accumulation. They are never
selected implicitly: the heuristic and `lower_scheduled` only ever produce the requested mode, and a
target without the instruction (architecture < sm_80, or capability flag cleared) is a refusal
(**E0517**, "no silent fallback"/"not substituted"); `llc` itself cannot select cp.async for sm_70,
so the gate is necessary. Artifacts carry `variant.class` (`portable-exact` or
`specialized-nvidia`), `variant.schedule` and `variant.numeric` in the reflection and the contract
identity (K008-AC04); the baseline artifact is unchanged.

Tolerance contract (K006-AC03, fast mode): with inputs rounded to the 16-bit type, `p = Σ a'b'`
exactly, the device result satisfies `|c − p| ≤ (K+1)·2⁻²³·Σ|a'b'| + 2⁻¹²⁶`; reduction order is
unspecified, results are deterministic on one device/cubin but not bit-identical across targets and
**not** bit-identical to the exact mode. Faults: NaN/∞ input or an input that rounds to ∞ in the
16-bit type (e.g. 65520 in f16; bf16 keeps the f32 range) faults the first consuming output; a
non-finite final accumulator faults its own output; an intermediate overflow later cancelled is order
dependent and not promised. Operand panels are swizzled (`mma_swizzle`) with an 8-word panel pad.

### T04: deterministic heuristic and bounded opt-in tuning

`select(request, caps)` is a pure function (no clock, hardware probe, file or network; K016-AC01):
empty output → baseline; K=0 → baseline; work < `SMALL_WORK_MACS` (2¹⁵ MACs) → baseline; otherwise
score admissible candidates (waste ≤25%, enough workgroups to fill the device (1/SM) → largest tile,
then micro tile/warp preference, then distance to `PREFERRED_K_BLOCK` 16; else most workgroups; else
least waste); K block ≤ next_pow2(K); cp.async only if ≥2 K blocks. The scoring constants
(1 workgroup/SM, K block 16, 8 warps) were informed by an exploratory RTX 5090 sweep
(`evidence/gpu-sched/rtx5090-exploratory-schedule-timing-2026-11-14.json`, labelled exploratory, not
a benchmark). Each decision has a canonical record and SHA-256 identity.

Tuning is opt-in only: `tune`/`resolve(.., Some(Tuning))` needs a `TuneBudget` whose trial,
host-time, compile-time, requested-byte and outstanding-job ceilings are all positive (**E0518**
otherwise). Candidates run in a fixed order (heuristic choice, its ranking, the rest of the space),
each validated against an independent expectation (bit-exact or tolerance) before timing; wrong,
unsupported, over-budget and not-attempted candidates are preserved; a host deadline cannot preempt
a running job, so an overrunning trial is quarantined and tuning stops; no winner means the
heuristic's schedule. The cache (`Cache`, one JSON file per key digest) stores only validated timed
winners and is keyed by schedule revision, program structure, shape/batch, layout, ReLU, numeric
mode, compiler/tool identities (llc/ptxas SHA-256), target caps, device name, compute capability,
driver version and tuning protocol. Lookups reject tampered (payload digest), stale (schema/revision),
key-mismatched, unknown-schedule and target-inadmissible entries.

Evidence: `tests/gpu_tile_sched.rs` and `tests/gpu_tile_tune.rs` (no device: heuristic purity across
threads, golden decisions, random-shape properties, capability refusals, bank model, rounding oracle,
LLVM/PTX barrier/cp.async/mma counts, budget ceilings, invalidation of every key field, rejection
cases); `tests/gpu_tile_sched_native.rs` and RTX 5090 receipts under `evidence/gpu-sched/` (native
AOT, PTX JIT disabled): exact schedules over ragged shapes and faults, the full exact search space,
`ptxas -v` resource reports (planned shared bytes equal ptxas's), mma tolerance and fault cells, the
device tuner; `evidence/gpu-sched/racecheck-control/` deletes every `bar.sync` and compares racecheck.
A preregistered balanced-pair benchmark now exists (`tools/gpu_sched_bench.py`, run
`benchmarks/gpu-sched/receipts-2026-11-15/`, the arm runner `examples/gpu_sched_bench.rs` and the cuBLAS
reference `tools/gpu_sched_cublas.cpp`): 8x8 baseline versus the deterministic heuristic's exact-f32
schedule and cuBLAS default-math sgemm versus the heuristic, three shapes, 30 balanced AB/BA pairs each,
two canaries. Every output equals an independent sequential-f32 oracle bit for bit (or, for cuBLAS, an f64
reference within a forward-error bound). The run was on a loaded host (load 7.5 to 26.8, shared GPU), the
registered quiet rule held in none of its 480 processes, variance exceeded the ceiling and both controls
failed, so every series is `unmeasured` and no speedup is claimed.
Still open: a quiet-host performance verdict, Hopper/Blackwell-specific instructions (wgmma/TMA/tcgen05), tf32/fp8, ragged
batch broadcast, WGSL/AMDGPU lowering of these schedules.

## P004-T05 row softmax on NVPTX (Proposed choices)

`gpu_softmax` implements the already-Proposed `exp-neg-approx-0` (above) as a bit-exact contract
over a dense row-major f32 tensor of `rows × cols` (a higher-rank softmax over its last axis is the
same program over flattened rows). It adds **no source word**: `gpu.tensor.softmax` and `gpu.exp`
stay E0503 in the source profile; the program is reached through `gpu_softmax::lower`. Everything
below is **Proposed, pending owner/ADR review**.

Rules (the CPU `gpu_softmax::evaluate` is the definition; the native kernel must equal it bit for bit):

1. **Stable form.** `y = e / s`, `e = exp-neg-approx-0(x − max)`, `s = Σ e`; the row maximum is exact.
2. **Exp domain.** `t = x − max ≤ 0`; `t < −80` returns `+0.0`; otherwise the spec's range reduction
   (`n = floor(t·log2e + 0.5)`, `r = (t − n·C1) − n·C2`), a degree-7 Horner polynomial with `1/j!`
   rounded to f32, and the exact scale `2^n` (n ∈ [−115, 0]); separate multiply/add, no fused
   operation (asserted in LLVM and PTX: no `ex2`, `fma.`, `div.approx`).
3. **Order.** One 256-lane workgroup per row; lane `l` sums `l, l+256, …` ascending from `+0.0`; the
   256 partials are combined by the fixed tree `p[i] += p[i+s]`, `s = 128 … 1`; the quotient is the
   IEEE f32 `div.rn`. The sum is in `[1, cols]` (the maximum contributes `exp(0) = 1`), so it is
   finite and positive.
4. **Faults.** A NaN/∞ input element, or a finite input whose difference `x − max` is not finite
   (|x| beyond half the f32 range), faults. The private fault word holds the minimum linear index of
   any faulting element; the run fails with `ErrorKind::Numeric` ("logical index N"), the output is
   invalid, scratch/fault resources are released. A faulting input is replaced by `+0.0` so the
   kernel stays uniform; no other value is ever produced by a fault.
5. **Ragged and empty.** Any `cols ≥ 1` (including 1, where every output is exactly 1.0), any
   `rows`; the tensor is capped at 1,048,576 elements (E0519 beyond); `rows = 0` or `cols = 0`
   dispatches nothing and writes nothing. All lanes reach all 19 `bar.sync` (no early exit).
6. **Accuracy against real exp** (independent f64 oracle, the spec's cutoff):
   `|p − r| ≤ r·(2⁻²⁰ + |d|·2⁻²³ + (⌈cols/256⌉ + 8)·2⁻²³) + 2⁻¹⁰⁰`, `d = x − max` exactly. The bound
   is fixed before measurement; the `exp-neg-approx-0` alone measures a worst relative error of
   2⁻²³·² over 3.2 million probes in [−80, 0].

Evidence: `tests/gpu_softmax.rs` (CPU: exp accuracy sweep, reference tolerance/normalization/
determinism over 77 cases, fault-index rules, emitted-code structure) and the RTX 5090 receipt
`evidence/gpu-softmax/` (native AOT, PTX JIT disabled; device bit-identical to the definition across
ragged shapes and seven data families, inside the tolerance, fault cells with exact indices) with
compute-sanitizer memcheck/initcheck/racecheck/synccheck logs and a barrier-deletion control. Open:
a masked or batched-axis source form, rows longer than the 1,048,576-element cap, and any performance
claim (none is made).

## P004-T04 asynchronous native collective and tile jobs (Proposed choices)

`CudaRuntime::submit_native_program` is the asynchronous form of the former synchronous native run
(which is now `submit_native_program` + `wait`). It follows the elementwise lease contract: inputs are
read-leased, the output is exclusively leased and invalid, and the job owns its private scratch and
fault word until `poll`/`wait` collects it. Proposed rules: a forgotten job keeps all of that and its
stream until collected or the runtime is disposed; overlapping streams are ordered only by collecting
the first job (a second job cannot write the output, or read it as an input, while the first is
outstanding); the output is valid only after every pass and the fault word are clean, and a faulted,
canceled or failed job leaves it invalid; a launch failure keeps the job quarantined with all its
resources until teardown. `JobOutput::collective` carries the report. Evidence:
`tests/gpu_native_async.rs` and `evidence/gpu-async/` (exact retained buffer, byte, stream and job
counts, memcheck/racecheck/synccheck/initcheck 0 errors).

## P004-T03 real Driver API failure coverage (Proposed choices)

Real-driver, non-mock tests in `src/cuda.rs` (`real_driver_failure_tests`, ignored without the
device) provoke genuine driver errors with invalid inputs and tampered state and assert exact
retained counts: a garbage module image (`cuModuleLoadData`), a valid image under another kernel's
entry name (`cuModuleGetFunction`), an unsatisfiable allocation (`cuMemAlloc_v2`, code 2), an
invalid device pointer (`cuMemFree_v2`), and a null function (`cuLaunchKernel`) in the
elementwise and native-program paths. The observed contract: a driver failure inside the context
quarantines the runtime; every resource the driver kept stays tracked (buffers, bytes, streams,
modules, jobs, leases, fault word and scratch) and the job is marked failed with its output invalid;
every further call is refused with `Quarantined`; `dispose` releases everything to zero. A refusal
before any driver call (for example a wrong output size) allocates nothing and leaves the runtime
active. Finding fixed: a symbol-lookup failure left a loaded module with no function in the module
table; it is now unloaded and forgotten (`cuModuleUnload`; if the unload itself fails the failure
stays quarantined), so the retained module count is exact. Bogus stream and event handles and a device-to-host copy from a stale or invalid device pointer crash
the real driver (SIGSEGV; observed, not validated by the driver), so copy, stream-destroy and event
failures, and event/stream/context *creation* failures, remain covered only by the fake driver (`tests/cuda.rs`,
`tests/spec_gpu_backends.rs`).

## P010-T05 WGSL tile matmul and softmax in the browser (Proposed choices)

Fixed web packages for the checked tile matmul (+ReLU) and the row softmax, the browser forms of the bit-exact
NVPTX contracts above. Everything is **Proposed, pending owner/ADR review**; this is browser execution evidence,
not a qualification and not a cross-adapter claim. No new source word and no CLI target: the packages are emitted by
`gpu_web_tile` (`tile_matmul_package_text`, `softmax_package_text`; example `gpu_web_packages`) and consumed through
`web/tile-packages.mjs` and `GpuRuntime.submitTileMatmul` / `submitSoftmax` / `writeTileInput`.

1. **Packages.** `tile-matmul-f32-w64-0` (64 lanes per 8×8 output tile, K blocks of 8, two 64-word workgroup tiles = 512
   bytes, 2 barriers per K block) and `softmax-f32-w256-0` (one 256-lane workgroup per row, 1,024 workgroup bytes, 19
   barriers per row). The shaders exist once, in `web/shaders/*.mjs`; the Rust emitter embeds those bytes. The package
   is the canonical JSON the loader rebuilds from the extents alone (shader, reflection, limits, fault protocol,
   numeric contract); the digest a consumer pins comes from the compiler. Tampered shader, profile, limits, relu word or
   encoding, a missing digest, a lookalike handle and extents beyond the profile are refused (tests).
2. **Extents.** Per tensor at most 1,048,576 elements; batch ≤ 65,535; M and N ≤ 524,280 (one dispatch dimension); softmax
   rows beyond 65,535 use the second dispatch dimension (`row = group.y*65535 + group.x`). K = 0 with a nonempty output
   dispatches and writes zeros; an empty output dispatches nothing and allocates nothing. The right operand is the stored
   `[K][N]` layout only; the transposed view stays NVPTX-only.
3. **Bit-exact default.** Matmul: ascending K, separate multiply and add, zero-padded ragged tails, ReLU as
   `!(sum > 0) → +0.0` on the complete sum. Softmax: exactly the rules of "P004-T05 row softmax" (exp-neg-approx-0,
   256-lane ascending sums, fixed tree, IEEE quotient). WGSL, unlike PTX with `--fmad=false`, permits fusing a multiply
   with an add, regrouping additions and flushing subnormals, and its division is only accurate to a few ulps. Observed
   on the RTX 5090 in Chrome: an unguarded shader regrouped `(t − n·C1) − n·C2` and the hardware quotient differed by one
   ulp in about 30 % of cases. The shaders therefore (a) pass every product and every sum through
   `bitcast<f32>(bitcast<u32>(x) | (params.guard >> 1u))`, an integer OR with a uniform that is always zero for the
   admitted word (0 or 1), so no compiler can fuse or regroup them, and (b) compute the softmax quotient with integer
   arithmetic (`div_rn`, round-to-nearest-even, subnormal results by integer shifting). The contract is stated for
   normal-or-zero operands: subnormal operands or products of a matmul may be flushed by a device and are outside it; the
   softmax intermediate values are normal by construction and its subnormal quotients are exact (a dedicated case).
4. **Faults.** The same `collective-fault-min-site-0` keys as NVPTX: a non-finite A element reports the first column of its
   row, a non-finite B element the first row of its column, a non-finite product or sum its own output; softmax reports
   the minimum element index of a non-finite input or difference. The run fails with `COLLECTIVE_FAULT`
   (`logicalIndex`), the output is invalid, private resources are released. Faulting elements are replaced by `+0.0`.
   Ordinary typed writes still refuse non-finite f32; `writeTileInput` is the explicit bit upload.
5. **Uniform control flow.** Every barrier is in uniform control flow (lane-dependent branches contain no barrier; the row
   early-return depends only on `workgroup_id` and a uniform). `naga` accepts both shaders and refuses a type-error
   mutant; naga does **not** enforce barrier uniformity (recorded), so the control "a barrier inside a lane-dependent
   branch is refused" runs against the browser's own compiler.
6. **References.** The browser compares against `web/qualification/tile-reference.mjs` (double operation + `Math.fround`,
   correct for + − × ÷). `web/test/fixtures/tile-golden.json` pins that reference, the Rust CPU definitions
   (`gpu_tile::evaluate`, `gpu_softmax::evaluate`), the package digests and the shader text to the same bytes; both
   `tests/gpu_web_tile.rs` and `web/test/tile-packages.test.mjs` check it.

Evidence: `tests/gpu_web_tile.rs`, `web/test/tile-packages.test.mjs`, `web/test/tile-runtime.test.mjs` (fake-GPU protocol
models of the real runtime, admission and lease paths), and the real-browser receipts `evidence/webgpu-tiles/` from
`web/qualification/run-webgpu-tiles.mjs` (headed Chrome, Edge and Chrome for Testing under xvfb on the RTX 5090 with
`--enable-unsafe-webgpu`, labelled experimental, and a SwiftShader software adapter). Not measured: other adapters,
Firefox/WebKit, subnormal matmul operands, device loss, performance.

## PROPOSED structured control flow, workgroup memory and the workgroup barrier (`structured-workgroup-0`)

**Status: Proposed implementation decision, pending owner and ADR review.** No ADR accepts it and it is not a
qualified or published contract. It answers P004-T01 (KIR-GPU operations, memory-space types, uniformity
analysis; K009-AC03, K014-AC01/02/03, K018-AC04) and P010-T01 (browser-legal subset: uniformity requirements,
the secret-role source-shape lint) for a deliberately small kernel language. It is a separate checked IR
(`src/gpu_structured.rs`), so every elementwise artifact above is byte-identical and the elementwise front end
still refuses these words (E0503). The conservative option was taken wherever the ADRs leave a choice.

ADR clauses implemented:

- **K014** (obligations): uniformity is tracked at three scopes (below) with the *source* of every non-uniform
  value; control dependence propagates through `if`, bounded `repeat`, masks (`gpu.active`) and the checked-fault
  path; a barrier needs a proof of valid participation; unsupported cases are rejected conservatively; execution
  and memory scope are preserved (the barrier is a workgroup rendezvous with workgroup-memory ordering, not a
  fence, and no fence word exists). Acceptance: AC01 (divergent barrier rejected with the source), AC02 (uniform
  branch/loop examples pass), AC03 (early-exit and masked-tail fixtures; there are no calls and no interpreter
  loop, so nested-call and interpreter fixtures do not exist), AC04 (IR assertions and device runs).
- **K018** (AC04): a potentially failing access before a collective uses a validated convergent failure
  protocol: a faulting invocation records the fault word, yields a defined value and keeps participating.
- **K009**: no subgroup width, warp size or schedule order is assumed; there is no subgroup scope at all, so
  AC03's distinct scopes are untouched (only the workgroup barrier exists).
- **P010-T01**: secret-indexed table lookups and secret-dependent control flow are refused in secret-role
  kernels as a source-shape lint with **no constant-time claim**.

### Source vocabulary

| Word | Stack effect | Meaning |
| --- | --- | --- |
| `workgroup NAME TYPE` | declaration | One workgroup array of `u32`/`i32`, one slot per invocation (length = workgroup size), uninitialized storage. Only before every other body word; at most four arrays, at most 16384 bytes in total |
| `gpu.local.index` | `-- u32` | Invocation index inside its workgroup |
| `gpu.workgroup.id` | `-- u32` | Workgroup index (x) |
| `gpu.workgroup.size` | `-- u32` | The scheduled workgroup size, a compile-time constant |
| `gpu.active` | `-- bool` | `gpu.index < logical length` |
| `gpu.repeat.index` | `-- u32` | Iteration of the innermost enclosing `repeat` |
| `gpu.workgroup.load` / `gpu.workgroup.store` | `array index -- value` / `array index value --` | Workgroup memory access; the store index must be `gpu.local.index` |
| `gpu.workgroup.barrier` | `--` | Workgroup rendezvous plus acquire/release ordering of workgroup memory only |
| `gpu.shl.mod`, `gpu.shr.mod` | `u32 u32 -- u32` | Shift by `amount mod 32` (explicit modulo-width lowering); right shift is logical |
| `COND if { … }` / `COND if { … } else { … }` | `bool --` | Structured branch; blocks are statements only |
| `repeat Nu32 { … }` | `--` | Bounded loop, literal trip count 1..1024 |
| `secret` (parameter marker) | | Role marker: `in secret key Buffer<u32>`, `secret s u32` |

Everything else of the elementwise profile carries over with `gpu.index`-only global access, `let`/`dup`/`swap`/
`drop`, `select` and explicit wrapping arithmetic, with two restrictions: only `u32`/`i32`/`bool` exist (f32 is
refused with E0503, since the profile has no float contract for workgroup reductions) and `gpu.atomic.add` is
refused (atomics under structured control are unspecified). A block starts with an empty stack and must end with an
empty one, so values never cross a block boundary except through `let` locals of the parent scope (visible inside)
and through memory. There is no `return`, `break`, `continue`, `discard`, `while`, call or recursion (E0503 names the
word); an invocation can never leave the kernel early. `repeat` is lowered by **full unrolling**: the IR keeps the
loop for analysis and the CPU reference, both lowerings emit each iteration with `gpu.repeat.index` as a constant,
and the unrolled instruction count (an invocation's dynamic instruction count) is bounded by the 4096-instruction
budget (E0502).

An accepted kernel (`examples/gpu-structured/tile-reverse-u32.kh`): every invocation stores its own slot, the
workgroup meets at one barrier, then each reads the mirrored slot.

```khan nonexec reason="kernel source: parsed by the independent gpu kernel front end (khan build --target), not by the scalar checker that khan test uses"
kernel tile_reverse(in x Buffer<u32>, inout y Buffer<u32>) {
    workgroup tile u32
    tile gpu.local.index x gpu.index gpu.load gpu.workgroup.store
    gpu.workgroup.barrier
    y gpu.index
    tile gpu.workgroup.size 1u32 gpu.sub.wrap gpu.local.index gpu.sub.wrap gpu.workgroup.load
    gpu.store
}
```

### Uniformity with provenance (K014)

Every value has a scope: **launch-uniform** (constants, scalar parameters, `gpu.workgroup.size`, loop indices),
**workgroup-uniform** (`gpu.workgroup.id` and values derived from it only) or **invocation-varying**
(`gpu.index`, `gpu.local.index`, `gpu.active`, every storage load, every workgroup-memory load). A derived value has
the maximum scope of its operands. Verification keeps, for every non-uniform value, the originating word with its
source location and the chain of operations it flowed through. A barrier inside an `if` whose condition is
invocation-varying (at any nesting depth, in either arm, inside bounded loops) is **E0521** at the barrier, for
example:

```text
$ khan build examples/gpu-structured/rejected/divergent-local-index.kh --target nvptx64 --gpu-arch sm_120 -o out.ptx
examples/gpu-structured/rejected/divergent-local-index.kh:7:9: E0521: workgroup barrier is under non-uniform control flow (K014): the `if` at 6:28 branches on a value that varies per invocation, derived from `gpu.local.index` at 6:5, through `<` at 6:26; every invocation of the workgroup must reach the barrier
```

(`--target webgpu-wgsl` prints the identical diagnostic; neither an output nor a sidecar file is created. The
outputs for every rejected example are retained in `evidence/gpu-structured/rejections-2026-11-14.txt`.)

The rule is checked on the IR, so hand-built IR gets the same refusal (bytes instead of line/column). A launch- or
workgroup-uniform condition (`examples/gpu-structured/tile-phases-u32.kh`, `tile-phase-workgroup-u32.kh`) is
accepted: the whole workgroup takes the same branch.

**Tail invocations.** Every launched invocation runs every statement. Tail invocations of the last workgroup are
`gpu.active == false`: `gpu.load` yields 0 and `gpu.store` is skipped; workgroup memory and barriers are not masked.
A binding shorter than the logical length makes each affected active invocation record the fault word with its
global index and mask its own global accesses; it does not leave. There is no early return before a barrier.

### Workgroup memory discipline

Workgroup memory is uninitialized on native targets, so the verifier applies a conservative, path-sensitive
discipline (**E0522**), checked on an abstract execution of the unrolled program. An array is *initialized* once an
unconditional store of `gpu.local.index` has executed on every path (a store under any `if` does not count), and
every load requires it. A store index must be `gpu.local.index` (each invocation owns one slot, so stores cannot
race with each other). A load at `gpu.local.index` is always allowed; a load at any other index (read of another
invocation's slot) is a read-after-write race unless a barrier follows the last store, and a store after such a read
is a write-after-read race unless a barrier separates them. Branches that may run concurrently (varying condition)
must not conflict on an array. This is why the tree reduction example has two barriers per round. The discipline is
not complete (it rejects racefree programs that need distinct slot ownership); it is meant to be sound, and the
reference evaluator checks that dynamically (below).

**Checked loads.** A workgroup load index is any `u32`. If it is `>= workgroup size`, the load yields 0, and an
*active* invocation records `atomicMin(fault, gid)`; it then continues, so the barrier is never skipped. The reported
key is the minimum failing active global invocation index; any fault makes every output invalid and forbids CPU
replay. A tail invocation never faults.

### Secret roles (P010-T01, source-shape lint)

Parameters marked `secret` (and values derived from them, including through workgroup memory per array) may not be
a workgroup-memory index or an `if` condition: **E0524**, naming the secret origin. Global access is at `gpu.index`
only, so a secret cannot index a global table either. Secrets may feed arithmetic, `select` data and stores. A
`select` on a secret condition is allowed because it is data flow; **no constant-time claim is made** (a compiler
may lower `select` to a branch, timing and cache behavior are unspecified, and no device was measured). The marker
is defined only in this profile: the elementwise front end refuses it (E0503).

### Targets, reference and CLI

- **CPU reference** (`gpu_structured::evaluate`): workgroups in order; inside a workgroup every instruction runs for
  all active lanes before the next, over a lane partition at each `if`. It additionally *detects* a workgroup data
  race within a barrier epoch (R007), a read of uninitialized workgroup memory (R006) and a barrier reached by a
  subset of the workgroup (R006). A verified kernel cannot trigger them; a randomized differential test generates
  thousands of programs and requires that no accepted program triggers one. A minimum-failing-invocation fault is
  R005. The work budget is `lanes × unrolled instructions` against `max_reference_steps`.
- **NVPTX/native**: the shared pointer/length/scalar/logical-length/fault ABI (`NativePassSpec`, family `structured`,
  variant `structured-workgroup-0`), so the existing CUDA runtime launches it. The function is `convergent`; every
  `llvm.nvvm.barrier.cta.sync.aligned.all` binds `llvm.experimental.convergence.entry`; there is a single `ret`;
  workgroup arrays are `internal addrspace(3)` globals; `reqntid` is the workgroup size. Optimized PTX is asserted
  to contain exactly one `bar.sync` per executed barrier.
- **WGSL**: ABI `structured-workgroup-wgsl-0` (distinct from `elementwise-wgsl-0`; a consumer that does not know
  workgroup memory refuses it), `var<workgroup>` arrays, `workgroupBarrier()` only in the verified uniform places, no
  `return`, closed reflection with a `structured` object (arrays, barrier counts, tail/bounds/fault/secret fields) and
  `maxComputeWorkgroupStorageSize` in `requiredLimits`. Naga 31.0.1 and Chrome's compiler validate the output.
- **CLI**: `khan build k.kh --target webgpu-wgsl|nvptx64 …` selects this profile when the body uses one of its words
  or a `secret` parameter marker. AMDGPU, `--gpu-debug-bundle` and the web-dist `gpu` section keep the elementwise
  front end and still refuse these words (E0503). The earlier gate `y gpu.index 0u32 gpu.workgroup.barrier gpu.store`
  is now a valid kernel: its barrier is at top level.

Error codes: E0521 barrier under non-uniform control flow; E0522 workgroup-memory discipline; E0524 secret-role
lint; E0500/E0501/E0502/E0503 as in the elementwise profile; R005/R006/R007 reference faults.

**Open decisions for review.** (1) f32 and 64-bit workgroup memory (needs a float numeric contract for unordered
reductions); (2) slot ownership richer than `gpu.local.index`, for example strided or tiled stores with a
disjointness proof; (3) subgroup scope and distinct barrier scopes (K009-AC03); (4) loops with non-literal bounds
(a uniformity proof would be needed); (5) workgroup-uniform values from workgroup memory (a read after a barrier is
uniform for a fixed index); (6) AMDGPU lowering; (7) whether `select` on a secret may count as control flow.

**Evidence (experimental; nothing here is a qualification).**

- `tests/gpu_structured.rs` (19 non-hardware tests, including Naga 31.0.1 validation and the production CLI): the
  six rejected divergent-barrier examples on workgroup sizes 1, 64 and 256 and on both targets (E0521 at the barrier,
  originating word with line:column and every hop; the CLI stderr is retained verbatim in
  `evidence/gpu-structured/rejections-2026-11-14.txt`, and no artifact is left); hand-built IR; early-exit words and
  masked tails; secret-role rejections; workgroup-memory discipline cases; budgets; reference results against
  independent per-tile oracles on workgroup sizes 1, 2, 3, 7, 32, 33, 64, 100, 255, 256 and ragged lengths
  (0, 1, 2, WG−1, WG, WG+1, 3·WG+5, 1025, 4099); a randomized differential (24,000 generated programs: 7,304 accepted,
  16,696 rejected, 87,648 reference executions, no race, uninitialized read or divergent barrier in an accepted
  program); static refusal of every single-barrier deletion of the shipped examples (E0522); IR assertions (entry
  convergence token on every barrier, a single `ret`) and optimized PTX with exactly one `bar.sync` per executed barrier.
- sm_120 hardware (`sm120_structured_kernels_match_cpu_reference_on_ragged_sizes_and_the_fault_protocol`, native AOT,
  `CUDA_DISABLE_PTX_JIT=1`; receipts `evidence/gpu-structured/rtx5090-structured-receipt-2026-11-14.json` (RTX 5090, LLVM 22.1.8) and
  `evidence/gpu-structured/rtx5080-structured-receipt-2026-12-10.json` (RTX 5080, LLVM 23.1.7; the sanitizer runs and barrier-deletion control
  of that date are in the same directory)): 1,041 cells
  (reverse, sum, scan, phases with `twice` true and false, phase-first, signed i32 max; workgroup sizes 1 to 256; lengths
  up to the prime 1,048,573; a 256-word sentinel guard after the logical end stays untouched; inputs unchanged) bit-exact
  against independent oracles, and 20 fault cells reporting the exact minimum failing active invocation.
- `compute-sanitizer` memcheck (`--leak-check full`), racecheck, synccheck and initcheck on the same test with
  `KHAN_GPU_STRUCTURED_QUICK=1` (851 cells, lengths ≤ 4099): 0 errors each (`evidence/gpu-structured/`). Racecheck and
  synccheck are non-vacuous here: the kernels use workgroup memory and 1 to 17 barriers. **Barrier-deletion control**
  (`racecheck-control/`, a small CUDA-driver launcher that is not part of the Khan runtime): with every `bar.sync` deleted
  from the Khan-emitted PTX, racecheck reports hazards on 10 of 10 mutants and 0 on the Khan kernels; the mutant output
  differs from the correct output in 4 of 10 launches (the hardware may hide a race), which is why the static E0522
  rule and racecheck, not output comparison, are the evidence for barrier necessity.
- **Naga limitation.** Naga 31.0.1 does not implement `workgroupBarrier` uniformity analysis: it accepts all 56
  divergent-barrier mutants of the emitted shaders (pinned by `actual_offline_naga_validates_structured_shaders_and_does_not_check_barrier_uniformity`),
  so Naga is not a control for K014-AC01 on the WGSL side.
- **Register.** `ADR-K014-AC01` in the internal semantics-audit register moves from `divergent` to
  `implemented_tested` with the executed repro above; the profile stays Proposed.

- **Browser (WGSL).** `web/kernel-package.mjs` validates ABI `structured-workgroup-wgsl-0` with a closed schema (exact key set, the `structured` object, `workgroupBytes` = sum of the array rows ≤ 16384 and ≤ 4 arrays, `maxComputeWorkgroupStorageSize` = max(4, workgroupBytes), build id `private-sha256-<16 hex>`, no `atomics`, no per-binding `atomic` flag, no f32); `GpuRuntime.submitKernel` runs it unchanged because the device limits come from the reflection. Receipts `evidence/web/webgpu-structured/` (`web/qualification/run-webgpu-structured.mjs`, headed Chrome 157, Edge 157 and Chrome for Testing 158 on the RTX 5090 adapter and Chrome 157 on SwiftShader, `--enable-unsafe-webgpu`, so `experimental`): 401 of 401 cells each (six kernels, workgroup sizes 1 to 256, lengths to 1,048,573, guard region and input immutability, exact minimum fault lanes) match an independent JavaScript oracle bit for bit; Firefox and Epiphany record `adapter-unavailable`, WebKit `unmeasured`. Controls: deleting every `workgroupBarrier();` at workgroup size 256 mismatched in every run of every kernel (an observation, not a guarantee: 1,877,797 of 6,291,438 cells for tile-reverse in Chrome), the unmodified shaders 0; a barrier under `if (lid < 4u)` is accepted by Naga and rejected by Chrome's compiler with `'workgroupBarrier' must only be called from uniform control flow`. `web/test/gpu-structured.test.mjs` adds Rust/JS canonical agreement, a reflection mutant matrix and fake-device protocol checks.

Not measured: AMDGPU, subgroup scope, f32 workgroup reductions, side-channel or timing behavior of any kernel (the
secret lint is a source-shape check only), performance, devices other than the RTX 5090.
