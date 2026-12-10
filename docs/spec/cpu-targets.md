---
normative: true
language_profile: cpu-feature-levels-0
date: 2026-11-14
---

# Experimental x86-64 CPU feature levels and load-time dispatch

A native Khan artifact can name the instruction-set level its code is compiled for and can carry additional, opt-in higher variants that a load-time probe chooses between. This is the local, executable part of P002-T03 and ADR-K012's multiversion obligation. It covers x86-64 only. AArch64 has no implementation here and is rejected: it needs native execution on AArch64 hardware (gap-map B-ARM), and cross-compilation would not satisfy that. The proposed ADRs and their acceptance criteria remain open.

## Levels and plans

The four levels are the x86-64 psABI microarchitecture levels, spelled `x86-64` (the baseline, SSE2), `x86-64-v2`, `x86-64-v3` and `x86-64-v4`. Each requires every feature of the level below it. The probe assigns one bit per feature (`cpu_target::FEATURES`): `sse3 ssse3 sse4.1 sse4.2 popcnt cx16 lahf` for v2; `fma avx f16c avx2 movbe bmi1 bmi2 lzcnt` added for v3; `avx512f avx512dq avx512cd avx512bw avx512vl` added for v4. A vector-register feature counts only when the operating system has enabled the matching state (`xgetbv`), not merely when `cpuid` lists it.

A plan is a baseline (default `x86-64`) and zero or more variants. Validation rejects, with a diagnostic and before any output: an unknown level name (T001), a variant equal to or below the baseline, or the same variant twice (T002), because such a variant could never be selected. A baseline above `x86-64` is allowed and means the artifact requires that level, see below.

```sh
khan build prog.kh --experimental-llvm --cpu-variant x86-64-v3 --cpu-variant x86-64-v4 -o prog
khan build prog.kh --emit cpu-manifest --cpu-variant x86-64-v3 -o plan.json
khan build prog.kh --emit c-header --export f=api_f --cpu-variant x86-64-v3 -o api.h
```

`--cpu-baseline <level>` and repeated `--cpu-variant <level>` apply to `--experimental-llvm` native executables, `--emit llvm`, `--emit cpu-manifest` and the C exports (`--emit c-header|c-llvm|c-manifest`, `c_abi::generate_for_cpu`). Every other route (Wasm, MLIR executables, debug, view contracts, GPU targets) refuses them with a message instead of ignoring them. An executable build also writes `<output>.cpu.json`, the manifest below. Without these options a native executable is linked with an explicit `-march=x86-64` on x86-64 hosts, so the baseline no longer depends on the driver's default CPU.

## What the rewrite does

`cpu_target::apply(ir, plan)` rewrites generated LLVM. Every Khan function (symbols `khan_<hex>`) exists once per level, named `<symbol>__cpu_<level>`, with internal linkage and an attribute group carrying `"target-cpu"="<level>"` and a complete `"target-features"` string: the level's own features on and every higher level's features off. A function with an explicit feature string never inherits the driver's `-march` or `-mattr`, so neither a hostile nor a generous default moves its code above or below the named level. Calls inside a copy go to the same level's copies, so a variant never calls baseline code and the baseline never calls a variant. Every function that foreign code or glue can reach (the Khan functions called from `main`, from C export wrappers or from any non-Khan definition) keeps its original symbol as a dispatcher compiled for the baseline; glue code itself is baseline too. Modules containing debug information, or declaring a non-x86-64 target triple, are refused (T003).

A baseline-only plan adds the attribute groups and one forwarding entry per reachable function and no probe or dispatch code.

## Dispatch, probing and inspection

When a plan has variants, or a baseline above `x86-64`, the module carries a probe (`khan_cpu_probe`, returning the feature mask from `cpuid` leaves 0, 1, 7, 0x80000000 and 0x80000001 and `xgetbv`), a pure selector (`khan_cpu_select(mask)`, the highest level whose features are all present, else the baseline) and a resolver. The first call of any dispatcher resolves once and publishes the choice in a process-wide atomic; every later call reads it. The selection depends on nothing but the probed mask and the removal mask below.

- **Inspect.** `khan_cpu_selected()` returns the selected index (0 is the baseline) and `khan_cpu_selected_name()` its level name, exported by C libraries and linked into executables. With `KHAN_CPU_REPORT` set, the first dispatch prints `khan-cpu: variant=<level>` to standard error. The manifest (`khan-cpu-target`, version 1) lists the plan, each level's `target_cpu`, required features and mask, the entry functions, the probe's bit assignment and a SHA-256 digest; the C ABI manifest embeds it under `cpu`, so `c_abi::verify_manifest` detects a dropped plan, a different baseline or a dropped variant.
- **Force a missing feature.** `KHAN_CPU_CLEAR_FEATURES=<hex>` removes feature bits from the probed mask before selection. It can only lower the selected level, never raise it, and a malformed value reads as zero. It stands in for a CPU that lacks those features: dispatch then behaves exactly as it would on such a CPU, and baseline code is the code that runs.
- **A baseline above x86-64.** If the CPU lacks the baseline's features, the resolver prints `khan-cpu: this CPU lacks the required <level> features` and exits with status 1 before any Khan code, instead of executing an illegal instruction.

Nothing retargets silently: an artifact either runs a level it names or exits with that message.

## Baseline purity evidence

`tests/cpu_target.rs` compiles the rewritten module with deliberately hostile driver defaults (`-march=x86-64-v4` and `-march=native`) and scans the object's disassembly (`llvm-objdump`) function by function. All baseline copies, the dispatchers and `main` contain no instruction that needs more than the baseline: no VEX or EVEX instruction, no `ymm` or `zmm` operand, and none of the SSE3-through-SSE4.2, `popcnt`, `cmpxchg16b`, `lahf`/`sahf`, BMI1/BMI2, `lzcnt`, `tzcnt`, `movbe` or ADX mnemonics. The same scan finds `vmulsd` in the v3 copies and instructions in the v4 copies, and finds vectorized code in the same module when no per-function CPU is given, so the scan can see what it excludes. The probe's one non-baseline instruction, `xgetbv`, is guarded by the OSXSAVE bit. A default executable built by the command line is scanned the same way. The scan covers the code the Khan compiler generates; the Rust runtime archive linked into the executable is separate code compiled for the default Rust target and is not claimed or scanned here.

## Evidence and limits

On this host (Clang/LLVM 23.1.7, x86-64 with AVX-512) the tests check: probe output equal to the kernel's `/proc/cpuinfo` flags; the selector against an independent model for synthetic CPUs, including every level with one feature removed or added; load-time dispatch with each probed feature cleared in turn, everything cleared and nothing cleared, where an instrumented build shows that calls run in the selected level's copies and in no other's and stdout and results are identical across variants; the baseline-above-x86-64 exit; executables built by the command line with output equal to the reference evaluator; and every rejection above.

Not shown: execution on a physical CPU that lacks a feature (the forced-missing mask exercises the same dispatch code and the baseline copies are shown free of optional instructions, but no such CPU was available); any machine other than this host; performance of any variant (no benchmark was run); AArch64 or any other architecture; ORC/JIT or the MLIR executable route, which do not take these options; a stable ABI or cache-key policy for artifacts carrying variants. Function copies grow code size linearly with the number of levels.

## AArch64 Linux cross-compilation (emulated; P002-T02, P002-T03)

`khan build <file> --experimental-llvm --target aarch64-unknown-linux-musl -o <exe>` is the only cross target. It builds the same checked scalar/resource LLVM as the x86-64 route with the same Rust runtime archive (`rustc --target aarch64-unknown-linux-musl`, path-remapped so builds are byte-reproducible), compiles with Clang and links statically, non-PIE, with LLD against the musl objects (`crt1.o`, `crti.o`, `libc.a`, `libunwind.a`, `crtn.o`) that ship in the active Rust toolchain's `self-contained` directory; the host libc, loader and linker search path are not consulted. A missing standard library or object is `B010` naming the file; an unlisted triple (including `aarch64-unknown-linux-gnu` and any RISC-V triple) is `unsupported target`; `--emit`, `--link-c`, native/Wasm views, `--cpu-baseline`/`--cpu-variant` (x86-64 only), GPU kernels and shared, returned-loan or data profiles are `B011` refusals that publish nothing.

Every cross build publishes `<exe>.target.json` (`khan-cross-target-record`): target triple, libc and linkage, host triple, Clang, LLD and rustc identities, every sysroot object with bytes and SHA-256, and the LLVM, runtime-archive and executable digests. It records `qualification: not-qualified` and that nothing was executed. This is the recorded sysroot, linker and ABI that P002-G03 asks for; availability of LLVM code generation is not a support claim.

`tests/cross_target_cli.rs` (5 tests) checks the ELF (AArch64, static, no `PT_INTERP`/`PT_DYNAMIC`), that the record's digests are the bytes of the consumed files, reproducibility, the refusals, a missing standard library, and, under `qemu-aarch64-static` named by path, that output, stderr and exit status for integer, wrapping, shift, f32/f64 and trap programs equal the x86-64 native executable and the reference interpreter. `tools/cross_native.py` ran the 29 required native cells of the production corpus both ways under the emulator: 29 of 29 matched (`evidence/cross/aarch64-musl-qemu-2026-11-15/`). **This is emulated execution on an x86-64 host, not native AArch64 execution**; B-ARM stays open, no AArch64 profile is qualified, and multiversion dispatch (ADR-K012) is unmeasured on AArch64.
