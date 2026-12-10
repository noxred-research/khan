---
normative: false
language_profile: none
date: 2026-11-14
---

# Vendor feasibility dossier (P001-T05)

This dossier assembles the bounded feasibility spike that PLAN-P001 T05 asks for from receipts that already exist. For each target it names the artifacts, the loader outcome, the specialization assumptions and either an execution receipt or an explicit statement that no device was available. It is local observation, not support, qualification or performance evidence, and it does not close K009-AC02 (hard-coded subgroup widths): the specialization rows only make the assumptions visible.

The machine-readable record is [`evidence/feasibility/dossier-v1.json`](../../evidence/feasibility/dossier-v1.json); the gate is `tools/feasibility_dossier.py`, with mutation tests in `tools/test_feasibility_dossier.py`.

## Rows

<!-- feasibility-table:begin -->
| Row | Claim | Devices / absences | Artifact digests | Specialization assumptions |
|---|---|---|---|---|
| `nvidia` NVIDIA sm_120 native cubins (RTX 5080) | `executed` | NVIDIA GeForce RTX 5080, compute capability 12.0, driver 13050 | 15 device-object (0 file, 15 recorded); 4 source (4 file, 0 recorded) | Images are sm_120 native cubins; no PTX or other architecture was loaded or JIT-compiled; Each port is specialized per workgroup size (1, 64, 256); the one-element launch uses the size-1 image and a length-1 cell; Results hold on this one device and driver; no other NVIDIA architecture or driver is measured |
| `amd` AMD gfx900/gfx90a/gfx942/gfx1030/gfx1100/gfx1201 offline code objects | `device-absent` | ABSENT: No AMD device is present on this host: /dev/kfd does not exist, rocm-smi finds no amdgpu driver and the HIP runtime reports zero devices. Nothing here executed on an AMD device. | 108 device-object (0 file, 108 recorded) | gfx900 code objects are specialized for wavefront size 64; gfx90a code objects are specialized for wavefront size 64; gfx942 code objects are specialized for wavefront size 64; gfx1030 code objects are specialized for wavefront size 32; gfx1100 code objects are specialized for wavefront size 32; gfx1201 code objects are specialized for wavefront size 32; Wave64 targets execute 64-lane workgroups as one wavefront and the backend removes every barrier there; this is unmeasured on hardware; XNACK and SRAMECC feature modes are not taken from any real device |
| `webgpu-wgsl` WGSL emitted for WebGPU, executed in browser engines | `executed` | Google Chrome 158 on a NVIDIA Blackwell adapter (command-line WebGPU flags, experimental); Microsoft Edge 158 on a NVIDIA Blackwell adapter (command-line WebGPU flags, experimental); Chrome for Testing 159 on a NVIDIA Blackwell adapter (command-line WebGPU flags, experimental); Google Chrome 158 with a software (SwiftShader) adapter, labelled software; ABSENT: Firefox 161/159: navigator.gpu is undefined; nothing executed in this engine.; ABSENT: GNOME Web 50.6: navigator.gpu is undefined; nothing executed in this engine.; ABSENT: Playwright WebKit 2388 cannot launch on this host; nothing executed in this engine. | 44 device-object (3 file, 41 recorded) | Chromium-family runs needed command-line WebGPU flags (Vulkan/ANGLE), so every executed row is experimental; Hardware rows ran on one NVIDIA Blackwell adapter; the software row ran on SwiftShader; bit-exactness is observed on these adapters only; No subgroup width is assumed by the elementwise and histogram packages; the adapter advertises subgroups but no row depends on a width |
| `cpu-native` x86-64 Linux glibc native CPU (LLVM-native AOT) | `executed` | x86-64 host, Fedora Linux 44, glibc, clang 23.1.7 | 1 compiler-binary (0 file, 1 recorded); 1 corpus (0 file, 1 recorded) | The recorded target is x86-64 Linux with glibc; no AArch64 or other CPU target was executed; Executables are produced with the pinned clang 23.1.7 and a release binary built reproducibly from one commit; The profile is experimental and unqualified; the row records feasibility, not support |
<!-- feasibility-table:end -->

## What the gate checks

Run from `khan/`: `python3 tools/feasibility_dossier.py` (add `--run` to execute the non-ignored reproduction tests, `--write` to regenerate the table above).

- All four rows exist: `nvidia`, `amd`, `webgpu-wgsl`, `cpu-native`.
- Every pinned receipt exists, hashes to its pinned SHA-256, parses, and does not mark itself qualified or publication-authorized.
- Every artifact digest resolves. A `file` digest equals the SHA-256 of the checked-in file. A `recorded` digest equals the string at a JSON pointer inside a pinned receipt. Cubins, AMD code objects, histogram packages and native executables are not checked in, so their digests resolve only to the receipt that recorded them; the AMD receipt is regenerated and compared by `amdgpu_isa::committed_isa_evidence_matches_the_instructions_the_pinned_backend_produces_now`.
- A row that claims `executed` cites at least one execution entry naming the recorded device, and every assertion of that entry (`eq`, `ge`, `gt`, `contains`, `len_ge` against a JSON pointer) holds in its receipt. A claim of execution without a receipt, or with an assertion the receipt contradicts, fails.
- A row that is `device-absent` cites no execution and carries an absence statement whose assertions hold in the environment receipt (no `/dev/kfd`, no amdgpu driver, HIP device count 0, every target profile `executed: false`).
- Each row states its loader API and outcome, its specialization assumptions (each backed by receipt assertions), what it does not claim, and a reproduction test or the reason there is none.

## Reading the rows

- **NVIDIA.** 15 native sm_120 cubins (three workgroup sizes for five ports) ran on one RTX 5080, driver 13050, with the driver PTX JIT disabled, over 500 cells including a one-element launch. Sources that exist in `examples/gpu-ports` resolve as file digests. Other architectures and drivers are unmeasured.
- **AMD.** 108 offline code objects for six targets (gfx900, gfx90a, gfx942, gfx1030, gfx1100, gfx1201) were produced by the pinned LLVM backend. There is no AMD device on this host: `/dev/kfd` is absent, `rocm-smi` finds no amdgpu driver and `hipGetDeviceCount` returns code 100 with count 0. No code object was loaded or executed. Wavefront size 64 (gfx9) or 32 (gfx10/11/12) and the wave64 barrier elision are recorded assumptions, unmeasured on hardware.
- **WebGPU/WGSL.** Khan-emitted WGSL and histogram packages ran in three Chromium-family engines on an NVIDIA Blackwell adapter and once on SwiftShader, all with command-line WebGPU flags and therefore experimental. Firefox, GNOME Web and Playwright WebKit are recorded absences (`navigator.gpu` undefined, or the engine cannot launch).
- **CPU native.** The x86-64 Linux glibc profile bundle records 102 production-corpus fixtures and 31 C ABI cells passing on a reproducibly built release binary. Emitted native executables are not retained, so the digests identify the compiler binary and the corpus. AArch64 is not executed.
