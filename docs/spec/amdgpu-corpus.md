---
normative: true
language_profile: collective-amdgpu-0
date: 2026-11-15
---

# AMDGPU kernel corpus, inspection and packaging

This document describes what the private AMDGPU backend does with the shared portable kernel corpus and what its evidence does and does not show. It covers P005-T01, P005-T02, P005-T03, P005-T04, P005-T05 and the environment records of P005-T06. **No AMD device is present on the development host** (no `/dev/kfd`; the HIP runtime reports zero devices), so nothing here has executed on AMD hardware. Compiling to a code object, passing the ELF/HSA metadata checks, loading through a fake driver, or selecting an image for a simulated device descriptor is never AMD support, correctness on hardware, or performance evidence. See [gpu.md](gpu.md) for the elementwise AMDGPU/HSA compiler and HIP adapter and [environment-2026-11-14.json](../../evidence/amd-ports/environment-2026-11-14.json) for the exact absence record.

## Reviewed targets

`AmdArchitecture::ALL` is the whole allowlist; the pinned LLVM 23.1.7 `llc` and `ld.lld` produce code-object version 4.

| Target | ELF machine | Feature setting | Wavefront | Matrix unit |
|---|---|---|---:|---|
| `gfx900` | `0x2c` | XNACK off (`:xnack-`) | 64 | none |
| `gfx90a` | `0x3f` | XNACK any, SRAMECC any | 64 | MFMA (not emitted) |
| `gfx942` | `0x4c` | XNACK any, SRAMECC any | 64 | MFMA (not emitted) |
| `gfx1030` | `0x36` | none | 32 | none |
| `gfx1100` | `0x41` | none | 32 | WMMA (not emitted) |
| `gfx1201` | `0x4e` | none | 32 | WMMA (not emitted) |

The sealed ELF check requires exactly the feature bits above in `e_flags`. On `gfx1201` the HSA descriptor has no IEEE-mode or DX10-clamp control (arithmetic there is always IEEE-compliant), so the descriptor mode check skips the IEEE bit for that target and still requires round-to-nearest and denormal-preserving settings. The descriptor's group segment size must equal the statically allocated local data share (LDS) bytes of the sealed kernel.

## Corpus port (P005-T04)

Elementwise kernels (`examples/saxpy.kh`, vector add f32/i32/u32, SAXPY with ReLU, the atomic histogram and atomic scatter-add) lower through `amdgpu::emit`. `gpu.atomic.add` is emitted as `atomicrmw add ... monotonic` on the global address space; an atomically bound buffer is bounds-checked per atomic add (minimum-lane fault) and not per lane. The reflection records `"execution": "not-measured"` for it. The scope is the LLVM default (system), a superset of the specified device scope; no AMD device has executed it.

The whole-tensor programs (u32 histogram, reduce and scan DAGs, finite-f32 transpose, tiled matmul and matmul with ReLU) are ported by `amdgpu::corpus::port`. Planning, pass order, grids, resources, scalars and fault classes are copied from the checked NVPTX-side `NativeProgram`; only each kernel's text is translated, line by line, failing closed on any construct it does not know:

* NVVM special registers become `llvm.amdgcn.workitem.id.*` and `llvm.amdgcn.workgroup.id.*`.
* The NVVM barrier becomes a workgroup-scope release fence, `llvm.amdgcn.s.barrier`, and a workgroup-scope acquire fence. The barrier intrinsic orders no memory by itself; the fences carry the LDS visibility.
* Convergence-control tokens are dropped. No kernel loop skips a barrier for some lanes and every barrier follows a join all lanes reach, so the barrier sits in uniform control flow.
* The `ptx_kernel` entry becomes `amdgpu_kernel` with the shared attributes (`amdgpu-flat-work-group-size`, IEEE denormals, no contraction) and `convergent` when the kernel has barriers.

The portable corpus uses plain separate `fmul`/`fadd`; it emits no MFMA, WMMA or fused multiply-add. **AMD-specific matrix and layout schedules are not implemented**: `matrix_unit()` names the hardware unit per target and nothing uses it. A specialized schedule would need its own numeric contract (matrix units accumulate fused), its own reference model and hardware measurement; it is an open gate, not a claim.

## Static ISA inspection (P005-T03, P005-T04)

`amdgpu::isa::inspect` disassembles a sealed code object with the pinned `llvm-objdump` and reports instruction counts, barrier events, LDS reads and writes, global atomics, matrix and fused instructions, and the register and memory resources in the HSA metadata. Observed facts for the 64-lane workgroups of the corpus (committed in [isa-2026-11-14.json](../../evidence/amd-ports/isa-2026-11-14.json) and asserted by `tests/amdgpu_isa.rs`):

* On the wave64 targets (`gfx900`, `gfx90a`, `gfx942`) a 64-lane workgroup is exactly one wavefront, and the backend removes every `s_barrier`. Correctness of the barrier-structured kernels there rests on in-order LDS execution inside one wave. A workgroup larger than one wavefront needs the barrier, so the schedule size (64) is part of the contract.
* On `gfx1030` and `gfx1100` each IR barrier survives as one `s_barrier`; on `gfx1201` as an `s_barrier_signal` plus an `s_barrier_wait`.
* Every barrier that follows an LDS write is preceded by an LDS completion wait (`s_waitcnt lgkmcnt(0)`, or `s_wait_dscnt`/`s_wait_loadcnt_dscnt` of zero on `gfx1201`).
* No kernel spills registers or uses scratch; no kernel uses a matrix unit or a fused floating-point operation; each kernel has an atomic read-modify-write on its private fault word (a native unsigned min or a compare-and-swap loop, depending on target).

Occupancy is deliberately not computed: it needs device limits that only a device query supplies. The report carries VGPR, SGPR and AGPR counts, LDS bytes and the declared wavefront size.

## Reference model

The executed reference model (`amdgpu::refmodel`) is a deterministic CPU interpreter of the emitted AMDGPU IR text. It checks masked tails, barrier participation, LDS race freedom between barriers, atomic order independence and fault words against independent oracles. It proves properties of the IR, not of hardware, drivers or the ISA.

## Packaging and selection (P005-T05)

`amdgpu::package::ProgramPackage` holds one sealed program per target for the same checked source, plan and contract. Selection takes the parsed `gcnArchName` of a device (for example `gfx90a:sramecc+:xnack-`):

* The base name must match exactly. A `gfx1100` image is not a `gfx1101` or `gfx1102` image, and `gfx1200` is not `gfx1201`; there is no generic-target or cross-family fallback.
* `gfx900` images need a device reporting `xnack-`. `gfx90a` and `gfx942` images load whatever XNACK and SRAMECC the device reports. A target without those features rejects a device that reports one on.
* Every rejection is code `A010` and names the requested device and the packaged targets. Optional run-time compilation is a separate deployment artifact that is not implemented; the manifest records `"runtimeCompilation": {"enabled": false, "deployment": "separate-artifact-not-implemented", "fallbackFromAot": "forbidden"}`.

`ImageCache` memoizes real compilations under a key over the exact LLVM text, reflection, contract, target id, compiler arguments and the SHA-256 of both tools. It never evicts silently: a full cache is error `A011`. A descriptor is only a parsed name; selecting an image never loads or runs it.

## Independent code-object inspection and device libraries (P005-T01)

`amdgpu::object::inspect` reads any AMDGPU HSA ELF code object (`ET_REL` or `ET_DYN`, code object v3 to v6, at most the 1 MiB artifact budget) with the same bounds-checked ELF helpers and metadata decoder as the sealed route, but without binding it to an artifact. A `CodeObjectReport` carries the ELF ABI version, derived code-object version, `EF_AMDGPU_MACH` target, XNACK/SRAMECC modes (`unsupported`, `any`, `off`, `on`), metadata version and target id, every kernel's name, symbol, kernarg/LDS/scratch sizes, wavefront size, workgroup limits, register counts, explicit and hidden arguments and kernel-descriptor fields, undefined symbols and the `.comment` producers. It mints nothing: a report is not a sealed image and the HIP adapter cannot load it.

`CodeObjectReport::mismatches(&artifact)` lists, field by field, where an object differs from a sealed Khan contract: ELF ABI version and type, machine, feature flags, metadata version, target id, undefined symbols, kernel count and name, kernarg size and alignment, required and maximum workgroup size, wavefront size, LDS, the full argument layout and the descriptor's LDS and kernarg size. An empty list means the object declares exactly the contract and nothing about its code. `CodeObjectReport::accepts_device` applies the target-ID rules to an external object: the base target must equal the device's exactly and each feature must be `any` or equal the device's reported setting (`unsupported` runs only where the device reports none).

The independent producer is ROCm's `hipcc` (clang 20.0.0.rocm, HIP 7.1.52802), built from `tests/fixtures/hipcc/increment.hip`, which uses only clang builtins so no HIP headers are needed. [code-objects-2026-11-15.json](../../evidence/amd-ports/code-objects-2026-11-15.json) records, for all six targets, the sealed Khan object and hipcc objects at code-object versions 4, 5 and 6 with their digests, full reports and mismatch lists (`tests/amdgpu_external.rs`, regenerate with `KHAN_AMD_CODE_OBJECT_RECEIPT`). Observed facts:

* An `llvm-readelf` oracle that shares no code with the reader agrees on ABI version, flags, target id, metadata version, kernarg/LDS sizes, wavefront size and register counts for all 18 hipcc objects.
* hipcc 7.1 defaults to code object v6 (ELF ABI version 4, metadata `[1, 2]`). Version 5 is ABI 3 with metadata `[1, 2]`; version 4 is ABI 2 with metadata `[1, 1]`, the only version the sealed route emits and accepts. The reader therefore reports `elfAbiVersion` and `metadataVersion` mismatches for v5/v6.
* Even at v4 no hipcc kernel carries `.reqd_workgroup_size` (the attribute is OpenCL-only), which the sealed contract requires, so no hipcc object satisfies it. Deliberate violations are named exactly: a 128-lane kernel (maximum workgroup size), implicit-argument use (88-byte kernarg with hidden arguments, in both the metadata and the descriptor), 512 bytes of LDS (metadata and descriptor), a swapped argument layout, a second kernel, another target (`machine` and `targetId`) and pinned `gfx90a:sramecc+:xnack-` features (`featureFlags`). hipcc's default `gfx900` is XNACK `any`, where Khan's sealed `gfx900` image is XNACK off.
* Damaged real objects (every seventh prefix, 4,000 deterministic single-byte mutations, and targeted ELF class, endianness, OS/ABI, ABI version, file type, machine, section-count, oversize and note-owner damage) never panic and structural damage fails closed.

Device libraries. The sealed route links none: `AmdArtifact::external_references()` lists every non-`llvm.*` function a kernel declares or calls, it is empty for every corpus image and elementwise port on all six targets, and `ld.lld --no-undefined` refuses undefined symbols. hipcc links ten bitcode files for `gfx1030` (`hip.bc`, `ocml.bc`, `ockl.bc`, `oclc_daz_opt_off.bc`, `oclc_unsafe_math_off.bc`, `oclc_finite_only_off.bc`, `oclc_correctly_rounded_sqrt_on.bc`, `oclc_wavefrontsize64_off.bc`, `oclc_isa_version_1030.bc`, `oclc_abi_version_600.bc`) whose digests are in the receipt; the linked hipcc objects still have no undefined symbols because those libraries are internalized. Khan kernels use no math library: a future kernel that needs OCML or OCKL needs its own reviewed device-library manifest, digests and numeric contract, and is not implied by this record.

## HIP program route (P005-T02)

`HipRuntime::load_program`, `submit_program` and `run_program` run a sealed `CompiledAmdProgram` (the multi-pass corpus programs above) under the same lease contract as the CUDA native-program route. Admission checks (program/module identity, retained-job budget, input count, aliasing, typed initialized extents, leases) run before anything is allocated. A submitted job read-leases its inputs, exclusively leases its output (invalid until success) and owns its private scratch and fault word and a completion event until `poll` or `wait` collects it; a forgotten job retains all of it and the stream; a second stream cannot touch the output until the first job is collected. Every pass's arguments are built and validated before any native object exists; launch grids are checked against all three device grid limits; the fault word is decoded by fault class (`IndexOutOfBounds` and `NonFinite` keys inside the logical key space become `Bounds` and `Numeric` errors naming the key; a key outside it, or any key from a program with no fault protocol, is an invalid report). Faulted, canceled and failed jobs leave the output invalid and release resources exactly.

Failure policy matches CUDA: a non-driver refusal after allocation (such as a grid over the device limit) frees what it created and leaves the runtime active; any driver failure quarantines the runtime and retains the already-created private buffers, event, leases and job until `dispose`. One CUDA-parity defect was fixed: a failed `hipModuleGetFunction` used to leave a module with no function tracked; the module is now unloaded and forgotten (and kept, with the runtime quarantined, only if the unload also fails). `tests/hip.rs` (24 tests, `tests/fixtures/hip_driver.c`) asserts exact buffer, byte, stream, module and job counts for each case and adds an independent histogram model to the fake driver so the real packed arguments, pass order, grids and fault minimum are checked end to end. This is fake-driver and protocol evidence. A physical launch remains an explicit gate: `KHAN_REQUIRE_HIP_DEVICE=1 cargo test --test hip real_system_runtime_probe_and_supported_device_program_dispatch` loads and runs the histogram program on a real device and fails, rather than skips, when none is present.

## Candidate environment profiles (P005-T06)

[candidate-profiles-2026-11-15.json](../../evidence/amd-ports/candidate-profiles-2026-11-15.json) records one candidate profile per reviewed target (OS, host ABI, runtime, toolchain, sealed target id, family, wavefront, matrix unit, the hardware rows still required, the acquisition gap with its owner role and the exact commands to run on arrival) beside a fresh host probe. Every profile is `unsupported`/`not-qualified`; the record carries no device, no qualified family (P005-G03 asks for two) and no scope decision, and `tests/amdgpu_profiles.rs` fails if the committed rows diverge from the code's target table or any row claims qualification.

## Status by gate

| Gate | Status |
|---|---|
| Code objects for the six targets, ELF/HSA contract checks | implemented, tested (`tests/amdgpu.rs`, `tests/amdgpu_corpus.rs`) |
| Static ISA facts | implemented, tested, evidence committed |
| IR reference model | implemented (see `tests/amdgpu_refmodel.rs`) |
| Multi-variant packaging, selection, rejection, cache | implemented, tested against simulated descriptors |
| Execution on AMD hardware, subgroup/barrier/atomic/memory-scope behavior on devices | unmeasured |
| HIP module loading on a real runtime | unmeasured (`tests/hip.rs` uses a fake driver; the real-device tests fail, not skip, under `KHAN_REQUIRE_HIP_DEVICE`) |
| Independent (hipcc) code-object inspection, mismatch matrix, device-library inputs (P005-T01) | implemented, tested, evidence committed |
| HIP multi-pass program route, error paths and retained-resource parity (P005-T02) | implemented, tested against the fake driver |
| Matrix-unit schedules | not implemented |
| Run-time compilation deployment | not implemented |
| Performance, occupancy, per-device qualification (P005-T06) | unmeasured |
