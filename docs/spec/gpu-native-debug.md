---
normative: true
language_profile: elementwise-nvptx-0
native_debug_profile: native-lines-v1
date: 2026-10-14
---

# Private native NVIDIA source correlation

This profile supplies P004-T06 and the native source-correlation portions of K007-AC03/K010-AC04. It is an explicit, private inspection profile, not a physical-profiler, browser, AMD, numerical, or whole-backend qualification. The source language remains the checked straight-line elementwise subset in [NVPTX](nvptx.md). It adds no collective, tensor, synchronization, device-library, or arbitrary LLVM escape. Generated native program kernels (collectives, softmax, tiled matmul) are covered only by the separate Proposed [`native-program-lines-v1` profile](#native-program-profile-native-program-lines-v1) at the end of this document; it adds no Khan syntax either.

## Explicit API and source admission

`gpu::emit_nvptx_debug(&checked, &NvptxOptions { architecture }, source)` is the opt-in entry point. Ordinary `gpu::emit_nvptx` does not request line tables, emit a private source snapshot, or add debug receipt fields. The ordinary LLVM body, compiler flags, native ABI, reflection, schedule, numeric policy, and ordinary assembler policy remain unchanged.

The debug producer requires exact original source bytes from `gpu::compile`. A private source-provenance marker is granted only after successful source compilation binds the exact source bytes to the parser-produced IR and spans. The debug producer checks this marker and exact byte equality; it does not repeat frontend compilation. An arbitrary `verify(KernelIr, ...)` certificate has no such provenance and cannot obtain a source debug profile by supplying a source string. The marker has no caller-visible constructor or setter. Every mapped span must be a nonempty, bounded UTF-8 byte range.

`NvptxDebugSource` has private fields and read-only source, filename, checked locations, and JSON line-map getters. Each location identifies the operation ordinal, original half-open byte span, one-based line, and one-based UTF-8 byte column. Columns greater than 65535 fail rather than silently truncating LLVM metadata. Source, LLVM, and map files each obey the existing artifact budget, capped at 1 MiB.

The virtual filename is `khan-<exact-source-sha256>.kh`, with directory `.`. No caller path is accepted or inferred. The explicit private bundle includes the exact source snapshot under this name. Debug tables carry the relative content-addressed filename, not the original workstation path and not embedded source text. The hash itself reveals source equality; this is another reason debug publication must remain explicit and private.

## Checked source to LLVM to PTX

The NVPTX-only debug producer annotates the existing shared scalar emitter's ordered operation groups. One LLVM instruction belongs to each operation; loads and stores additionally have their checked address instruction. The annotator checks this shape and fails if it drifts. It does not alter the shared scalar emitter or AMD lowering.

The function receives a `DISubprogram`; each checked body instruction receives its operation's `DILocation`. A `DICompileUnit` uses `DebugDirectivesOnly`, debug-info version 3 and DWARF version 2. LLVM 23.1.7 emits optimized PTX `.file`/`.loc` directives under this mode without the full-debug `.target ..., debug` flag, which ptxas rejects for optimized code. Pinned ptxas creates the actual native `.debug_line` section with `--generate-line-info`. `DW_LANG_C` is the interoperable line-table language tag, not a claim that Khan has C variable/debug ABI semantics. Compiler-generated lane arithmetic, bounds/fault handling and return machinery are not attributed to source operations by the producer.

Debug compilation requires a compiler version line exactly identifying LLVM 23.1.7 plus NVPTX64 support. It retains the normal exact base target, PTX ISA, no-contraction flags, immutable artifact certificate, supervised process execution, tool byte/version rechecks and input hash checks. LLVM input bytes must match the immutable artifact; the PTX digest binds the bytes actually read, with output-byte and digest rechecks before sealing. It accepts only one PTX source file ordinal, numbered 1, with the sealed virtual filename. Source locations must refer to that file and a checked source line/column, except compiler line zero and the kernel declaration. At least one checked operation line must survive. Missing/substituted `.file` or `.loc` correlation fails with N003.

The JSON map binds exact source SHA-256, LLVM SHA-256, architecture, PTX ISA, entry point, numeric/ABI/schedule contract SHA-256, reflection SHA-256 and every checked operation span. LLVM/PTX and subsequent cubin digests remain the normal sealed build identities; a map never replaces an artifact certificate.

Optimization is retained. Constants, index copies and dead intermediates can disappear; adjacent operations can share a line, and one source operation can produce several instructions. Correlation is optimized, many-to-many line attribution. This is not a promise of one native instruction per operation, lexical variable inspection, faithful single-stepping, breakpoint coverage, column-level native attribution, or attribution for compiler-generated guards. A map lists checked operations even when optimization removes their instructions.

## Actual native assembly and resource reporting

The existing sealed PTX producer invokes pinned ptxas CUDA 12.9, V12.9.86. Only the explicit profile adds `--generate-line-info --verbose` to the existing fixed native command. The target identity includes `native-lines-v1|generate-line-info|verbose`, so debug and ordinary native build policies do not share a target hash. Source/ABI/schedule contract identity remains the same.

Native ELF/target/entry/symbol/parameter-bank/launch metadata remain exact. Debug output requires a unique nonempty, non-allocated, non-executable PROGBITS `.debug_line` section. Pinned ptxas emits `.nv_debug_ptx_txt` and, on `sm_120`, `.nv.merc.nv_debug_ptx_txt`: only this explicit profile accepts these exact unique, non-loadable, NUL-delimited debug-text sections. They contain generated PTX, not a driver fallback image. Other PTX/fatbin members and unexpected kernels remain rejected. The exact ELF8 line-info flags are `0x09007802`; ordinary `sm_120` flags remain `0x06007802`. Other target/tier encodings are unchanged and never masked. Regression fixtures reject allocated/executable debug sections, changed target bits and debug images supplied under ordinary artifact policy.

`CompiledCubinArtifact::assembler_report()` exposes captured actual ptxas stdout/stderr only for this profile. The combined report obeys the artifact byte budget. `assembler_resources()` exposes parsed registers, stack-frame bytes, spill-store bytes and spill-load bytes. The report must contain exactly one complete ptxas compilation header naming the exact entry and target, exactly one complete function-properties header naming the exact entry, and each required numeric field exactly once. Duplicate fields on the same line and substituted field-name suffixes fail. Missing or malformed reports fail, never become zero/default/estimated resource counts. The raw report preserves other architecture-dependent resource fields, including constant/shared/global memory and barrier reports when ptxas prints them. Register counts are not PTX virtual-register counts. They do not establish occupancy, runtime performance or profiler success.

`CompiledCubinArtifact::inspect_debug(nvdisasm_path)` invokes pinned nvdisasm CUDA 12.9, V12.9.88 with `--print-line-info --print-code` on the exact sealed cubin. CUDA tools must report their required version as a complete version line, not as a substring of another diagnostic. Inspection parses the exact kernel text section and entry label, then requires a `//## File "<sealed-virtual-filename>", line <checked-line>` annotation followed by an addressed native instruction in that section. A source comment alone, a filename containing the sealed name as a substring, an unchecked source line or a matching name in an unrelated diagnostic does not establish correlation. The parser accepts the compiler's line-zero/kernel-declaration annotations without counting them as checked operation evidence. It binds tool path/version/SHA-256 and rechecks tool and input identity. Returned `NativeGpuInspection` has private fields and read-only SASS/tool getters. A compiler-produced line section alone does not substitute for this native SASS inspection step. The text grammar follows the [CUDA 12.9 nvdisasm line-information format](https://docs.nvidia.com/cuda/archive/12.9.1/cuda-binary-utilities/index.html#nvdisasm-line-info).

Observed local tool metadata: LLVM 23.1.7 (22.1.8 on 2026-11-14); ptxas 12.9.86; nvdisasm 12.9.88; Nsight Compute 2025.2.1.0. Actual optimized LLVM → PTX → cubin → correlated SASS inspection now passes on all four base targets. The same inspected `sm_120` image executes 257 wrapping-u32 elements on an RTX 5090 (2026-11-14) and again on an RTX 5080, also compute capability 12.0 (2026-12-10), with `CUDA_DISABLE_PTX_JIT=1`; this is narrow native source-correlation/runtime evidence, not broad target or numerical qualification.

Tool versions and observed executable digests bind one invocation; they are not a release-binary allowlist or a hostile-tool authentication scheme. The caller must select trusted compiler/assembler/disassembler executables. These checks detect substitution and drift within the sealed pipeline; a deliberately dishonest executable can forge version text and output. No such executable becomes trusted merely by printing a supported version.

## Private new-only bundle and substitution rejection

`image.publish_debug_bundle(new_directory, &inspection)` reserves a new directory, mode 0700 on Unix, and creates files with create-new semantics and mode 0600. Existing directories and symlink destinations fail; no source path or earlier artifact is overwritten. This is trusted-local publication, not a hostile-filesystem sandbox or atomic directory rename transaction. Failed publication removes only the directory it just reserved.

The bundle contains:

- `khan-<source-sha256>.kh`: exact private source snapshot.
- `kernel.ll`, `kernel.ptx`, `kernel.cubin`, `kernel.sass`: actual generated pipeline and inspected native assembly.
- `line-map.json`, `reflection.json`, `ptxas-report.txt`, `receipt.json`.

The receipt embeds the native image manifest, including source/contract/target/LLVM/PTX/cubin/reflection hashes and observed compiler/assembler identities. It adds line-map, raw assembler-report and SASS hashes, disassembler identity and parsed resources. Its `deviceExecution` and `profilerQualification` fields remain false: publication is not a runtime or profiler certificate, even if a caller separately runs that image.

`validate_debug_inputs(source_bytes, map_bytes)` requires byte-for-byte agreement with the sealed source/map. Substituted source, operation ranges, target, schedule or map bytes fail. Publication requires inspection from the same exact cubin and map, not an inspection with matching symbol names. Existing `validate_deployment_bytes` still requires exact sealed cubin bytes before native validation. There is no external JSON/cubin/map importer or constructor that mints a compiler seal from caller claims.

## Parent verification and tool smoke commands

These commands are verification instructions, not a claim they have run on this revision. The production CLI selects the same sealed pipeline explicitly; the library example also supplies a complete path.

```sh
khan build source.kh --target nvptx64 --gpu-arch sm_120 --gpu-debug-bundle new-private-directory
```

The directory must not exist. `--gpu-debug-bundle` accepts optional `--workgroup-size`, but rejects ordinary `-o`, `--emit`, scalar profiles, C inputs and `--experimental-llvm`. Package/module builds receive no grant. No GPU launch or profiler invocation occurs automatically.

```sh
cargo test --manifest-path khan/Cargo.toml --test gpu_native_debug -- --nocapture
cargo test --manifest-path khan/Cargo.toml --lib native_debug_rejection_tests -- --nocapture
cargo test --manifest-path khan/Cargo.toml --test nvptx --test cuda_native_images --test amdgpu
ripwire khan --quality-delta --scope=src/gpu.rs,tests/gpu_native_debug.rs,examples/native_gpu_debug.rs
```

Create a fresh evidence parent directory. The example's destination itself must not exist:

```sh
evidence=$(mktemp -d /tmp/khan-native-debug.XXXXXX)
cargo run --manifest-path khan/Cargo.toml --example native_gpu_debug -- khan/examples/saxpy.kh sm_120 "$evidence/sm120"
llvm-as "$evidence/sm120/kernel.ll" -o "$evidence/debug.bc"
nvdisasm --print-line-info --print-code "$evidence/sm120/kernel.cubin"
cuobjdump --dump-resource-usage "$evidence/sm120/kernel.cubin"
```

The example checks the caller input snapshot again before publication. Its status prints observed ptxas register/stack/spill counts, not a guessed count. For the complete explicit base-target emission matrix:

```sh
for arch in sm_70 sm_80 sm_90 sm_120; do
  cargo run --manifest-path khan/Cargo.toml --example native_gpu_debug -- khan/examples/saxpy.kh "$arch" "$evidence/$arch"
done
```

The existing `$evidence/sm120` and new `$evidence/sm_120` are distinct directories. No command overwrites an earlier bundle.

Actual RTX 5090 native-only runtime smoke uses the same debug-sealed image that the hardware test inspects. Missing device/driver or compilation/inspection failure is a hard error, not a skipped success:

```sh
CUDA_DISABLE_PTX_JIT=1 KHAN_NATIVE_DEBUG_BUNDLE="$evidence/runtime-sm120" \
  cargo test --manifest-path khan/Cargo.toml --test gpu_native_debug \
  sm120_debug_native_aot_executes_same_sealed_image_without_ptx_jit -- --ignored --nocapture
```

This narrow test dispatches an actual checked wrapping-u32 kernel over 257 elements, checks readback and exact cubin identity, and frees resources. It is not a numeric-device matrix or a profiler result. The unchanged native integer/f32 runtime regression remains separate:

```sh
CUDA_DISABLE_PTX_JIT=1 cargo test --manifest-path khan/Cargo.toml --test cuda_native_images \
  sm120_native_aot_integer_and_float -- --ignored --nocapture
```

## Actual profiler prerequisite and evidence boundary

Nsight Compute is optional and is not launched by compilation or inspection. An actual private profiler invocation on the same RTX 5090 returned exit 1 and `ERR_NVGPUCTRPERM`: this user lacks NVIDIA GPU Performance Counter permission on device 0. The native test itself passed, but profiling did not. The exact diagnostic and command are retained in the parent recovery evidence. No permission bypass, privileged driver change or profiling-success flag was used. Counter authorization and successful correlated profiler output remain external prerequisites; assembly inspection is not a substitute.

An explicit profiler command can import the exact private source snapshot published by the hardware test. It permanently includes private source in the `.ncu-rep`; keep that report private. This command uses kernel replay, not application replay, so new-only bundle publication is performed once. Neither `--force-overwrite` nor an automatic profiler fallback is used:

```sh
CUDA_DISABLE_PTX_JIT=1 KHAN_NATIVE_DEBUG_BUNDLE="$evidence/profile-sm120" \
  ncu --target-processes all --set basic --kernel-name 'regex:^khan_kernel_' \
  --import-source yes --source-folders "$evidence/profile-sm120" \
  --export "$evidence/native-debug-profile" \
  cargo test --manifest-path khan/Cargo.toml --test gpu_native_debug \
  sm120_debug_native_aot_executes_same_sealed_image_without_ptx_jit -- --ignored --nocapture
ncu --import "$evidence/native-debug-profile.ncu-rep" --page source --print-source cuda,sass
```

Only actual profiler output with correlated source/native instructions can establish that narrow profiler result. The compiler bundle deliberately records no profiler-success flag. Physical browser/WebGPU execution, AMD debugging/profiling, broad native numeric qualification and performance claims remain separate acceptance work.

## Native-program profile (`native-program-lines-v1`)

Status: Proposed design choice for P004-T06 (K007-AC03, K010-AC04), pending owner/ADR review. This section extends the private inspection profile to the native program kernels that `gpu::compile` cannot express: the multi-pass `NativeProgram` families histogram, reduce, scan, transpose (`gpu_native_collective`), the row softmax (`gpu_softmax`) and the tiled matmul (`gpu_tile_nvptx`, and the scheduled `gpu_tile_opt_nvptx` variants). It is explicit, private and opt-in, adds no Khan syntax, and is not a physical-profiler, counter, browser, AMD, numerical or whole-backend qualification. The `native-lines-v1` rules above are unchanged, including the E0503 refusal of elementwise `gpu.atomic.add` kernels by `emit_nvptx_debug`.

### Design choice: generated-kernel lines

These kernels are fixed generated LLVM templates, not parsed from Khan statements, so no Khan statement has a line per instruction. The profile therefore correlates SASS to lines of the generated kernel LLVM text. That text is a sealed virtual file `khan-<sha256 of the ordinary, unannotated LLVM>.ll` with directory `.`: content-addressed, no workstation path, never a caller path. The debug LLVM only appends `, !dbg !N` to existing instruction lines and adds metadata after the function, so line `L` of the virtual file is line `L` of the ordinary artifact's LLVM, and the exact ordinary LLVM bytes are the file's content (`source()`).

The originating Khan source is recorded at program level. A program lowered from a checked source witness (`gpu_histogram`, `gpu_collective_source`, `gpu_transpose`, `gpu_tile`) carries a `gpu::NativeKhanOrigin`: the exact source bytes, their SHA-256 and the half-open byte span, one-based line and byte column of the tensor word (`tensor.histogram`, `tensor.reduce.add.wrap`, `tensor.scan.exclusive.add.wrap`, `tensor.transpose`, `gpu.tensor.matmul`). `NativeKhanOrigin::new` is crate-private; it re-hashes the source, requires a nonempty UTF-8 span within bounds and a column of at most 65535. Only crate lowerings that consume a checked source witness construct one, `debug_profile` copies it, and a caller cannot attach one, so provenance cannot be forged. Programs without a Khan source word (softmax, `lower_ir`, `lower_scheduled` without a source) have `khanSource: null` and provenance `fixed-generated-template-without-khan-source-word`. `lower_scheduled_source` binds a checked tile source to a scheduled program. The elementwise `has_checked_source` rule is unchanged.

### API and identity

`NativeProgram::debug_profile()` returns a separate program whose kernels carry the profile; the ordinary program and its artifacts are untouched and byte-identical, and a debug program cannot be profiled again. `is_debug()` and `origin()` are read-only. The program digest and the native target identity include the profile: ptxas receives `--generate-line-info --verbose` and the target identity is `...|native-program-lines-v1|generate-line-info|verbose`, so debug and ordinary target hashes never collide. Source and contract identity are unchanged. `bind_images` requires the exact kernel LLVM text and the profile at every position, so an ordinary image cannot bind to a debug program, nor the reverse.

`CompiledNativeProgram::inspect_debug(nvdisasm)` runs the pinned `nvdisasm --print-line-info --print-code` on every kernel through the existing `CompiledCubinArtifact::inspect_debug`; `publish_debug_bundle(new_directory, &inspection)` publishes the bundle below. `validate_debug_ptx`, `validate_debug_cubin`, `validate_debug_sass`, the ptxas resource parser and the single-image publisher are the existing validators, generalized by the profile id rather than copied.

### Annotation and line map

The annotator accepts only a generated native pass (`collective-nvptx-0` contract) with no earlier metadata, an exact kernel declaration, an `entry:` block directly after the definition, two-space-indented instruction lines and unindented labels. A comment, foreign metadata, declaration drift, trailing text, an empty body or a byte-budget overflow fails closed. Every instruction line, including `call ... [ "convergencectrl"(token %conv) ]` barrier calls and `atomicrmw`, receives one `DILocation(line: L, column: indent + 1)`. Pinned llc 22.1.8 accepts `!dbg` on convergence-bound barrier calls, and ptxas keeps `bar.sync` and atomics.

`line-map.json` has kind `khan-private-nvptx-line-map` and profile `native-program-lines-v1`. It binds the virtual filename, the virtual-file SHA-256 (`sourceSha256`), the annotated LLVM SHA-256, architecture, PTX ISA, entry, generated family, contract and reflection SHA-256, the `khanSource` object (or `null`) and one row per instruction line: `ordinal`, `line`, `role`, `block`. `roleCounts` summarizes the roles. The role is a textual classification of the generated instruction and its basic block, not a proof of intent:

| Role | Meaning |
|---|---|
| `thread-index` | NVVM special-register read |
| `bounds-guard` | compare, boolean or conversion derived from the logical length, a physical binding length or an extent scalar, and a branch on such a value; loop-trip compares against extents are included |
| `fault-path` | any instruction in a basic block whose label contains `fault`, and any `atomicrmw` on the private fault word |
| `atomic` | other `atomicrmw`/`cmpxchg` |
| `barrier` / `convergence-token` | workgroup barrier call / convergence-control token |
| `global-load`, `global-store`, `shared-load`, `shared-store`, `address` | memory access by address space; address computation |
| `tensor-core-mma`, `async-copy` | `@llvm.nvvm.mma*` and `@llvm.nvvm.cp.async*` calls |
| `float-arithmetic`, `integer-arithmetic`, `arithmetic` | floating, integer and remaining value instructions |
| `control-flow` | branch, return, phi, unreachable |

`validate_debug_inputs(source, map)` requires byte-for-byte agreement with the sealed virtual file and map. A substituted LLVM text, a substituted role, line, target or `khanSource`, another kernel's map or another family's map is rejected. Correlation is optimized many-to-many: the same guarantees and non-guarantees as `native-lines-v1` hold. There is no variable or lexical-scope inspection, no stepping or breakpoint claim, and a role does not say what a Khan author wrote.

### Program bundle

`publish_debug_bundle` reserves a new directory (mode 0700; create-new files 0600; existing directory and symlink destinations fail; failed publication removes only the reserved directory):

- `khan-<source-sha256>.kh`: exact private Khan source snapshot, only when a checked source produced the program.
- `kernel-NN-<entry>/`: the single-image bundle of each distinct kernel (`khan-<virtual-sha256>.ll`, `kernel.ll`, `kernel.ptx`, `kernel.cubin`, `kernel.sass`, `line-map.json`, `reflection.json`, `ptxas-report.txt`, `receipt.json`). Passes sharing a kernel (scan levels) share its directory.
- `program-receipt.json`: kind `khan-private-native-program-debug-bundle`; family, architecture, program SHA-256, program source SHA-256, `khanSource`, provenance, resources, per-kernel digests (LLVM, PTX, cubin, line map, ptxas report, SASS, per-kernel receipt), workgroup size and parsed ptxas resources, and the pass plan (kernel index, grid, logical length, bindings, scalars). `deviceExecution` and `profilerQualification` remain false.

### Observed results (sm_120; pinned LLVM 23.1.7, ptxas 12.9.86, nvdisasm 12.9.88)

Measured on 2026-12-10 with the LLVM 23.1.7 SDK. The 2026-11-14 LLVM 22.1.8 run differed in three rows: reduce used 14 registers and 112 SASS instructions, scan and scan-top 22 and 20 registers and the cp.async tiled matmul 56 registers and 472 instructions.

Every kernel passes the real-toolchain tests; ptxas reports no stack and no spills for all of them.

| Kernel | Registers | SASS instructions | `BAR` | Distinct sealed lines in SASS |
|---|---|---|---|---|
| histogram fill / count | 8 / 8 | 40 / 48 | 0 / 0 | 13 / 17 |
| reduce (64 lanes) | 20 | 128 | 7 | 68 |
| scan / scan-top / offset | 23 / 21 / 12 | 184 / 168 / 48 | 14 / 14 / 0 | 120 / 112 / 17 |
| transpose 8x8 | 14 | 104 | 1 | 46 |
| softmax (256 lanes) | 20 | 416 | 19 | 209 |
| tile matmul baseline | 39 | 216 | 2 | 96 |
| tile matmul tiled cp.async 32x32x16 | 53 | 464 | 1 | 336 |
| tile matmul mma f16 32x32x16 | 78 | 688 | 1 | 389 |

Observed, asserted by the tests and not a promise of other tool versions: the `nvdisasm --print-code` instruction sequence of every debug cubin equals the ordinary cubin's, so debug changes neither barrier, atomic nor branch counts; `BAR`, `ATOM`/`RED`, `HMMA` and `LDGSTS` instructions are attributed to the generated barrier, `atomicrmw`, `mma` and `cp.async` lines; and the debug kernels' `.debug_line` section exists while ordinary cubins carry no `.debug_line` or `.nv_debug_ptx_txt`. Recompiling the same sealed input yields the same cubin SHA-256.

### Hardware and launch-record profiler correlation

The ignored hardware test executes the debug-sealed images of histogram, reduce, scan, transpose, softmax and two tile matmul schedules on the RTX 5090 with `CUDA_DISABLE_PTX_JIT=1`: results are bit-exact against independent CPU oracles (the checked softmax definition for softmax), the runtime-reported cubin digests equal the inspected images', and the published bundle receipts carry the same digests. The tensor-core f16 schedule is compiled and inspected but not executed by this test (it rounds inputs to f16).

`nsys profile --trace=cuda` needs no performance-counter permission and records one row per kernel launch. `khan/tools/gpu_profile_correlation.py correlate` joins those rows with the bundles' program receipts: in launch order, kernel name equals the sealed entry symbol, grid equals the pass plan, block equals the sealed workgroup size, static shared memory equals the ptxas `bytes smem`, dynamic shared memory is zero, local memory per thread equals the ptxas stack frame, and per-image instance counts equal the pass counts. `registersPerThread` equals the ptxas register count for every image with 16 or more registers (scan 22, scan-top 20, softmax 20, tile 39, tiled 56). Every image with fewer registers (8, 12, 14) is reported as exactly 16: the receipt marks this relation `raised-to-observed-floor` and records the floor 16 as an observation of this host (RTX 5090, sm_120, driver reported by nvidia-smi 620.70.06), not a documented guarantee; any other count fails the check. This is launch-record correlation, not counter, SASS-metric or source-level profiling, and it supports no performance claim.

Nsight Compute counter profiling is denied on this host: `ncu` exits 1 with `ERR_NVGPUCTRPERM` (the user lacks NVIDIA GPU Performance Counter permission on device 0). The denial is retained verbatim in `ncu-counter-denial.json`. No permission bypass, privileged driver setting or profiler fallback was used, and the native test itself still passed under `ncu`. Per-instruction metrics, source-level SASS counters and stall reasons remain unavailable until counter access is granted externally.

### Evidence and commands

The retained, date-stamped evidence is under `khan/evidence/gpu-debug/2026-11-15/` with `index.json` listing every file's SHA-256 and the exact commands. The regenerable bundle command:

```sh
cargo run --manifest-path khan/Cargo.toml --example native_gpu_program_debug -- histogram sm_120 "$evidence/histogram" khan/examples/gpu-ports/histogram.kh 1000 7
cargo run --manifest-path khan/Cargo.toml --example native_gpu_program_debug -- reduce sm_120 "$evidence/reduce" khan/tests/fixtures/collective-reduce.kh 5000
cargo run --manifest-path khan/Cargo.toml --example native_gpu_program_debug -- scan sm_120 "$evidence/scan" khan/tests/fixtures/collective-scan.kh 5000
cargo run --manifest-path khan/Cargo.toml --example native_gpu_program_debug -- transpose sm_120 "$evidence/transpose" khan/tests/fixtures/transpose-f32.kh 20 30
cargo run --manifest-path khan/Cargo.toml --example native_gpu_program_debug -- softmax sm_120 "$evidence/softmax" 4 300
cargo run --manifest-path khan/Cargo.toml --example native_gpu_program_debug -- tile-matmul sm_120 "$evidence/tile" khan/examples/gpu-ports/tile-matmul.kh 40 50 60 [baseline|tiled-cpasync|mma-f16]
```

Tests and hardware run (hardware failure or missing device is a hard error):

```sh
cargo test --manifest-path khan/Cargo.toml --test gpu_native_program_debug -- --nocapture
cargo test --manifest-path khan/Cargo.toml --lib native_debug_rejection_tests -- --nocapture
CUDA_DISABLE_PTX_JIT=1 KHAN_NATIVE_PROGRAM_DEBUG_BUNDLE="$evidence/runtime" \
  cargo test --manifest-path khan/Cargo.toml --test gpu_native_program_debug sm120 -- --ignored --nocapture
CUDA_DISABLE_PTX_JIT=1 KHAN_NATIVE_PROGRAM_DEBUG_BUNDLE="$evidence/nsys-bundles" \
  nsys profile --trace=cuda --sample=none --cpuctxsw=none --output="$evidence/native-program-debug" \
  cargo test --manifest-path khan/Cargo.toml --test gpu_native_program_debug sm120 -- --ignored --nocapture
nsys export --type sqlite --output "$evidence/native-program-debug.sqlite" "$evidence/native-program-debug.nsys-rep"
python3 khan/tools/gpu_profile_correlation.py correlate --sqlite "$evidence/native-program-debug.sqlite" --bundles "$evidence/nsys-bundles" \
  --programs histogram,reduce,scan,transpose,softmax,tile-matmul,tile-matmul-tiled-cpasync --out "$evidence/nsys-launch-correlation.json" \
  --command '<the nsys command above>' --nsys-version "$(nsys --version | head -1)"
python3 khan/tools/test_gpu_profile_correlation.py
```

### Limits of this profile

- Line correlation targets the generated kernel LLVM text, not Khan statements; the Khan source is a program-level span of one tensor word.
- No lexical variable inspection, stepping, breakpoints, column-level attribution or promise of one instruction per LLVM line; optimization may merge, reorder or delete lines.
- Roles are a textual heuristic; a loop-trip compare against an extent scalar is labelled `bounds-guard`.
- The nsys check is a launch-record check on one host and driver. It shows no counters, stall reasons or timing claims, and the register floor is an observation.
- Softmax and the unsourced tile paths have no Khan source word; the mma f16 schedule is not executed by the hardware test.
- AMD/HIP, WebGPU, other architectures than the compile-only matrix of `native-lines-v1`, and numeric qualification remain separate work.
- Reproducibility is byte-level for LLVM, PTX, cubin, SASS, line map, reflection and the sealed virtual file (rebuilds on this host gave identical bytes through the test, the example and a later re-run), but `ptxas-report.txt` contains a wall-clock `Compile time = N ms` line, so that report and every receipt hashing it (`receipt.json`, `program-receipt.json`) differ between runs. Compare runs by the cubin, LLVM, PTX, SASS and line-map digests.
