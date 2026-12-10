---
normative: true
language_profile: elementwise-nvptx-0
date: 2026-10-14
---

# Experimental NVIDIA PTX lowering

`gpu::emit_nvptx` lowers the existing immutable `CheckedKernel` into LLVM NVPTX IR. It uses the same parser, type checks, legal elementwise operations and index restrictions as WGSL/AMDGPU. `NvptxArtifact::compile_ptx` invokes the installed LLVM `llc` and returns sealed `CompiledPtxArtifact` bytes. `CompiledPtxArtifact::compile_cubin` adds a pinned real ptxas native-image producer. These APIs contribute to P004-T01/T02 and ADR-K010; implementation, compiler inspection and test definitions do not establish native-AOT execution, numerical qualification or completed acceptance criteria.

LLVM documents `ptx_kernel` entry points, global address space 1 and NVVM special-register intrinsics; the emitted module uses these conventions. Its `nvvm.reqntid` attribute records the exact block dimensions. LLVM NVPTX is distinct from NVIDIA's NVVM compiler library; this path does not require or bundle that proprietary compiler. [LLVM NVPTX usage guide](https://llvm.org/docs/NVPTXUsage.html)

## Explicit target and compiler contract

`NvptxOptions` contains an explicit `NvidiaArchitecture`. Only these experimental base profiles are accepted:

| Architecture | Requested PTX ISA | LLVM feature |
|---|---|---|
| `sm_70` | 6.0 | `+ptx60` |
| `sm_80` | 7.0 | `+ptx70` |
| `sm_90` | 7.8 | `+ptx78` |
| `sm_120` (`NvidiaArchitecture::Sm120`) | 8.7 | `+ptx87` |

Unknown targets and architecture/family suffixes such as `sm_90a` and `sm_90f` fail with N001. This allowlist is an emission contract, not a supported-device matrix or driver minimum. Actual driver compatibility still depends on PTX ISA, target instructions and the selected module-loading route.

The fixed compiler arguments select `nvptx64-nvidia-cuda`, the chosen architecture and PTX feature, `-fp-contract=off` and `-nvptx-fma-level=0`. There is no arbitrary extra-flag API. The current experiment records the observed installed LLVM 23.1.7 executable path, version output and SHA-256. That observation is not a stable toolchain pin or approval of other releases.

The local CLI requires the architecture explicitly. These commands generate PTX or LLVM plus reflection and a hash receipt; neither launches a GPU:

```sh
cargo run --manifest-path khan/Cargo.toml -- build khan/examples/saxpy.kh --target nvptx64 --gpu-arch sm_80 -o /tmp/khan-saxpy.ptx
cargo run --manifest-path khan/Cargo.toml -- build khan/examples/saxpy.kh --target nvptx64 --gpu-arch sm_80 --emit llvm -o /tmp/khan-saxpy.ll
llvm-as /tmp/khan-saxpy.ll -o /tmp/khan-saxpy.bc
```

Compilation creates an exclusively owned temporary directory, mode 0700 on Unix. Tool invocations have a 30-second timeout and bounded output files; PTX output is capped at the lower of the kernel artifact budget and 1 MiB. Missing executables, compiler failures, invalid target/entry/ISA output, or byte/time exhaustion return N003 without a compiled artifact. The selected compiler's bytes/version and LLVM input digest are checked before and after compilation. SHA-256 uses the installed `sha256sum`, consistent with the local CLI toolchain. The compiler executable, system hash utility and host remain trusted: this runner is neither a hostile-tool sandbox nor authentication of a compiler build.

`NvptxArtifact` exposes immutable LLVM, reflection, entry point, architecture, block size, typed argument layout, binding access modes and float-domain requirements. Its constructor is private. `CompiledPtxArtifact` similarly exposes read-only PTX, its source artifact, compiler identity and LLVM/PTX hashes; arbitrary PTX plus claimed metadata cannot construct it through the public Rust API. A CUDA adapter can consume this object without reparsing a mutable sidecar.

## Sealed native cubin production and packaging

`CompiledPtxArtifact::compile_cubin(ptxas_path)` accepts only sealed PTX and
requires ptxas version output identifying CUDA 12.9, V12.9.86. It runs:

```text
ptxas --gpu-name=<base-target> --machine=64 --fmad=false --opt-level=3 --split-compile=1 --warning-as-error <owned-input.ptx> --output-file <owned-output.cubin>
```

There is no extra-flag API, driver assembler, PTX fallback or device-library
substitution. The existing owned 0700 directory, 30-second tool deadline,
captured output and at-most-1-MiB artifact bounds apply. Linux processes use the
shared owned-group supervisor: both inherited file-size limits are lowered to
the caller's per-file budget, and ordinary descendants are killed before the
leader is reaped on success, failure, timeout or quota exhaustion. Output reads
open nonblocking and validate regular descriptors; FIFO replacements cannot hang
artifact admission. Post-exit artifact sizes remain checked. Non-Linux execution
fails unsupported; privileged tools, detached descendants and aggregate disk
usage remain outside this trusted-tool contract. Before minting
`CompiledCubinArtifact`, the producer validates real output bytes and rechecks
assembler version/hash, PTX digest, source/contract/target identity files and
output bytes/hash. LLVM identity remains provenance from the sealed PTX producer;
the cubin stage does not rerun LLVM or authenticate either compiler binary.
Missing/wrong tools, malformed metadata, changed identities and exhaustion
return N003, not a compiled certificate.

The pinned ptxas ELF profiles are deliberately architecture-specific:

| Target | OS ABI / ABI version | ELF `e_version` | Exact `e_flags` | Kernel info section type | Constant parameter-bank base |
|---|---|---|---|---|---|
| `sm_70` | `0x33` / 7 | 129 | `0x00460546` | `0x70000000` | `0x160` |
| `sm_80` | `0x33` / 7 | 129 | `0x00500550` | `0x70000000` | `0x160` |
| `sm_90` | `0x33` / 7 | 129 | `0x005a055a` | `0x70000000` | `0x210` |
| `sm_120` | `0x41` / 8 | 1 | `0x06007802` | `0x70000000` | `0x380` |

These layouts come from ptxas 12.9.86 metadata probes, not a universal NVIDIA
ELF specification or device qualification. Validation requires ELF64
little-endian executable type, machine 190, exact target profile, bounded
program/section tables, one nonempty executable expected kernel and its global
entry symbol/extent. It checks kernel-info links, the unique constant-bank
section/symbol and sufficient bank extent. Blackwell additionally requires the
exact NVIDIA virtual-SM note for target 120. Extra kernel text/info and
PTX/fatbin-named sections are rejected.
SASS `.nv.info.<entry>` uses CUDA_INFO `0x70000000` on all four targets.
ELF8 type `0x70000083` belongs to separate `.nv.merc.nv.info` sections;
it is not accepted as the SASS launch-info section type.

The `.nv.info.<entry>` checks require exact `[blockX,1,1]`, parameter-bank
symbol/base/extent and complete, unique parameter ordinal/offset/size rows.
Parameter descriptors must use the pinned constant bank and expected global
pointer address-space encoding. Pointee log-alignment is not treated as the
argument slot's ABI alignment. This validates the selected trusted assembler's
launch ABI; it does not prove arbitrary hostile SASS implements checked IR.

`CompiledCubinArtifact` has private fields and read-only getters for cubin,
source artifact, LLVM/assembler identities and SHA-256 provenance.
`validate_deployment_bytes(bytes)` requires byte-for-byte equality with the
sealed cubin before ELF validation. ELF-shaped replacement bytes or a
matching caller-authored sidecar cannot mint a seal.

`CudaImagePackage::new(Vec<CompiledCubinArtifact>)` accepts 1–16 images and at
most 16 MiB total cubin bytes. Images must share exact source identity and
numeric/ABI/schedule contract; duplicate architectures fail. Construction sorts
by capability. `select(device_capability, expected_artifact)` rechecks the
expected contract and picks the highest same-major target whose minor does not
exceed the device minor. No compatible member means failure, never PTX JIT: the diagnostic code is the stable `N005` and its message names the requested device (`sm_<major><minor>`), every available image target and that the driver was not called (ADR-K010-AC02; selection never reaches the driver).
Source/contract identity prevents optimized byte equality from conflating
different source bytes, integer/float interfaces or finite-domain requirements.
For source compilation, source identity is the exact input bytes. Direct
`verify(KernelIr, ...)` instead seals the checked IR's debug representation;
its `sourceSha256` is not a digest of an unavailable original source file.

### CLI sidecars and provenance boundary

```sh
cargo run --manifest-path khan/Cargo.toml -- build khan/examples/saxpy.kh --target nvptx64 --gpu-arch sm_120 --emit cubin -o /tmp/khan-saxpy.cubin
```

This produces new-only private `khan-saxpy.cubin`,
`khan-saxpy.nv.cubin.reflect.json` and `khan-saxpy.nv.cubin.json`.
Native builds reject existing destinations and source/hardlink aliases rather
than replacing an earlier contract. PTX/LLVM builds use distinct
`.nv.reflect.json` and `.nv.json` sidecars, so a same-stem nonnative build
does not relabel an existing cubin. These files are not a public artifact importer
or an atomic multi-file transaction; publication remains separately gated.

The native receipt has `schemaVersion: 1`, `kind: khan-native-cubin`,
`tier: base`, `driverJit: false`, architecture, entry, native ELF ABI,
parameter-bank base, embedded reflection and `reflectionSha256`. It records
`sourceSha256`, `contractSha256`, `targetSha256`, `llvmSha256`, `ptxSha256`,
`cubinSha256`, `llvmTool` and `assembler` path/version/hash identities.
Target identity binds architecture/PTX ISA/base tier, fixed assembler policy
and ELF profile. `CudaImagePackage::manifest()` uses
`kind: khan-native-cuda-package`, `driverJit: false` and embedded image manifests;
it does not create a fatbin or import external images. Hashes bind observed
bytes and contracts, not compiler trust, signatures, formal acceptance or
hardware qualification. [CUDA](cuda.md) defines the native-only consumer grant.


## Launch ABI

The entry symbol is `khan_kernel_` followed by the source name's hexadecimal ASCII bytes. All arguments are individual scalar kernel parameters in this order:

1. For each storage binding in source storage order: a 64-bit global device pointer, then its actual element count as `u64`.
2. Each source scalar parameter in source scalar order: `f32`, `i32` or `u32`, with `bool` represented as `u32` and normalized by comparison with zero.
3. Logical element count as `u32`.
4. A separate 64-bit global pointer to one writable `u32` fault cell.

Pointers and `u64` argument slots have size/alignment 8; scalar and logical-length slots have size/alignment 4. Reflection provides every slot's offset, size and alignment for a naturally aligned packed argument representation. The CUDA Driver `kernelParams` route instead passes the address of each correctly typed host slot in that same order. Device data and fault addresses must themselves be aligned to at least four bytes, live for the complete operation and large enough for the truthful lengths. Length metadata does not prove an arbitrary raw pointer valid.

All storage bindings require initialized contents. Every data allocation and the private fault allocation must be physically disjoint, even for read-only inputs. The host must derive pointers, allocation lengths, types and access rights from its own live allocation records, not caller-supplied identities. No borrowed pointer, subview or external allocation is certified by this artifact.

For SAXPY's two buffers and one scalar, the slots are pointer/length at offsets 0/8 and 16/24, scalar at 32, logical length at 36 and fault pointer at 40, totaling 48 bytes. This is separate from WGSL's uniform-buffer layout.

The host launches `(ceil(logicalLength / blockX), 1, 1)` blocks of `(blockX, 1, 1)` threads. `blockX` is the checked schedule, currently 1–256. Zero logical length requires no allocation or dispatch. Granted launch-extent, block, allocation and stream limits must be checked by the adapter. The reflection field `launch` (`"ceil(logicalLength/blockX),1,1"`) carries this contract; the earlier key `grid` is removed (ADR-K009: launch scope, not grid). The kernel defensively exits off-axis blocks, but that does not authorize a multidimensional launch contract.

## Bounds, ownership and completion

The kernel widens the block index, block size and thread index before computing the lane in `u64`; the logical `u32` bound is checked before truncation. Each participating lane compares against every storage length **before any body load or store**. Every access uses the same proved `gpu.index`; arbitrary gather/scatter indexing remains rejected by the shared verifier. Pointer arithmetic carries no `inbounds` assumption.

Before launch, the host initializes the private fault word to `0xffffffff`. A short physical storage length triggers an atomic unsigned minimum with that logical lane and exits that invocation. The sentinel cannot collide with a valid lane: the largest admitted logical length is `u32::MAX`, whose last lane is `u32::MAX - 1`. NVIDIA documents global unsigned atomic minimum and the relevant atomic memory semantics; the implementation uses LLVM `atomicrmw umin` with monotonic ordering. [NVIDIA PTX ISA, atomic instructions](https://docs.nvidia.com/cuda/parallel-thread-execution/#parallel-synchronization-and-communication-instructions-atom)

Successful submission is insufficient. The adapter must establish stream/event completion and copy back the fault word before treating any output as valid. A reported fault invalidates **all** writable outputs; other invocations may already have written partial data. Unknown completion retains allocation/access leases until the adapter establishes safe cleanup or destroys its context. There is no automatic CPU replay or transactional rollback.

## Numeric domain and supported operations

The implemented operations are the shared finite-f32 arithmetic/comparisons, explicit wrapping i32/u32 arithmetic, boolean operations, select and elementwise load/store. Integer arithmetic has no LLVM `nsw` or `nuw` assumptions. Signed and unsigned comparisons use their respective LLVM predicates. Float constants preserve bit patterns; no fast-math flags, FMA contraction or flush-to-zero mode are requested.

The finite domain remains a caller obligation for inputs, intermediates and outputs; the compiler does not prove it, and the fault word covers bounds only. A float intermediate requires the float-domain contract even when all storage and interface values are integers. Disabling contraction is not a promise of cross-device bitwise equality, subnormal behavior or complete native/WGSL equivalence. General transcendental functions, libdevice linking, reductions, shared memory, barriers, atomics in source, subgroups and tensor operations remain unsupported.

## Evidence boundary and test definitions

Recovered pre-wave LLVM/PTX tests exercised real assembly and inspectable
compiler output. `tests/nvptx.rs` covers the original three base targets/ISA
requests, bounds/fault instructions, separate float multiply/add,
signed/unsigned comparisons, wrapping arithmetic, select, layouts and domain
metadata. New native-image tests additionally compile `Sm120` through LLVM/PTX
and ptxas. Negative cases cover suffix targets, missing tools, malformed input,
size exhaustion and mismatched output. Source IR remains the backend input;
no test substitutes Python arithmetic for generated PTX.

`tests/cuda_native_images.rs` covers real LLVM/ptxas production, native package
ordering/compatibility/contract rejection, changed deployment bytes, type/domain
identity and actual CLI sidecar collisions. Private library tests mutate real
cubin target, table, virtual-SM, symbol, parameter-bank and launch metadata.
The local 2026-10-14 integration run passed two native cubin ABI unit tests and
six native integration tests, with the hardware test initially ignored.
An explicit run then passed actual RTX 5090 integer and finite-f32 native
dispatch with `CUDA_DISABLE_PTX_JIT=1`, driver version 13040 and clean teardown.
[CUDA](cuda.md) records the test contract and invocation. Recovered PTX-JIT
execution is separate historical evidence, not the basis for this no-JIT result.

These are narrow artifact and hardware results, not a qualified backend.
Driver/image matrices, broad numerical qualification and timing remain open.
All ADRs remain Proposed and no whole task is verified.
