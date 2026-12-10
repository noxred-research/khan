# Production-path local conformance corpus

## Separate lexical Wasm corpus

`lexical-wasm-v1.json` retains the 25 independently authored native-view sources
and all 100 check/reference/native/Wasm cells. Every cell is required under its
explicit contract. Wasm cells select `lexical-octets-wasm-v1` and may carry
`wasm_view_limits` with heap bytes, owners, active controls and cumulative work.
The same inclusive maxima as the native contract apply, but the production flags
are `--wasm-view-heap-bytes`, `--wasm-view-owners`, `--wasm-view-controls` and
`--wasm-view-work`. Missing contracts, cross-environment/profile grants, booleans,
negative/oversized values and unknown limits fail before process launch.

The new corpus includes Unicode/NUL extents, no-copy versus explicit-copy quotas,
nested generic active sums, cleanup/return/case changes, UTF-8 and decode traps,
zero work and instruction-free-loop fuel. Record-containing-sum storage remains
an explicit `NV003` build refusal. Runtime output and diagnostics come from the
shipped CLI and production Node loader, not a fixture interpreter.

```sh
python3 khan/tools/conformance.py --corpus khan/conformance/lexical-wasm-v1.json --khan khan/target/debug/khan --timeout 20 --output /tmp/khan-lexical-wasm-observations-new.json
```

The output must be new. These are frozen expectations, not passing observations.
`make conformance` runs both corpora and keeps separate reports. The original
`native-views-v1.json`, its 24 pending old-Wasm cells and one excluded old-Wasm
loop cell remain unchanged; the new contract never promotes their results.
Node execution does not qualify browsers, physical GPUs or a language release.

## Separate native lexical-view corpus

`native-views-v1.json` freezes 25 independently specified sources and all 100
check/reference/native/Wasm cells. Its required scope is 75 cells: source checking,
reference execution and explicit native execution or diagnostic build refusal.
The 24 original-route Wasm cells remain `pending`; its instruction-free infinite-loop
cell is `not_applicable` because the original Wasm route has no execution-fuel contract.
These are support expectations, not claimed successful observations. The complete
corpus must run after building the production CLI; retain failed reports unchanged.

Frozen corpus SHA-256:
`54d481d55c1c32031e262323e6c0a43acdf783dd00964b2b1ec330a3e9c03288`.

The first tooling run exposed missing `trap` declarations on the two authored
`42 println` sources. The corrected sources declare both `trap` and `host-io`,
as required by the print effect contract; manual output and diagnostic oracles
are unchanged. Preserve any report from the earlier corpus digest as failed
evidence rather than overwriting it. No corrected passing run is claimed here.

Version `lexical-octets-native-views-1-authoring-correction-2` corrects only the
check-output authoring omission after the effect declarations were fixed. The
production CLI prints `checked N functions\n`, where N counts compiled functions,
not record/enum declarations or inline lexical view bodies. Generic elaboration
adds a function for each selected word specialization. Independent source counts
give the following two-function cases; every other case declares only `main` and
therefore expects exactly `checked 1 functions\n`.

| Case | Compiled functions counted independently |
| --- | --- |
| `unicode-one-owner-no-copy` | `read`, `main` |
| `nested-bytes-relative-extent` | `read`, `main` |
| `generic-copy-prefix-view` | `main`, `count[i64]` specialization |
| `generic-record-nested-active-sums` | `main`, `read[bool]` specialization |
| `returned-active-sum-owner-reuse` | `make`, `main` |
| `loop-changing-active-sum` | `make`, `main` |
| `active-sum-view-trap-prefix` | `read`, `main` |
| `active-bytes-decode-trap-prefix` | `read`, `main` |
| `legacy-view-native-route-stays-closed` | `read`, `main` |

Check cells and environment-specific oracle tables now freeze that exact public
output, including its newline and the existing `functions` spelling for N=1.
All runtime sources, output/diagnostic goldens, support labels and the 100-cell
denominator remain unchanged by this check-oracle correction. Exact comparison
and production compiler/harness behavior are unchanged.

The first complete actual corpus report is preserved unchanged at
`/tmp/opencode/khan-wave2-Valk7K/native-view-observations.json`, under corpus digest
`8cb6887d86624d8510b05f59b2140ee533b189a62725361ba41c9c7418d92e79`.
Its report SHA-256 is
`663a01483c37ebf66018f2841883b511b0fc3021bb52d1734e81c1dcbd9c8ead`.
All failed cells were check stdout mismatches; all reference/native cells passed.

| Observed status in preserved report | Cells |
| --- | ---: |
| Passed | 50 |
| Failed | 25 |
| Pending | 24 |
| Not applicable | 1 |

These are pre-correction observations, not a passing run of the new digest.
Retain this failed report and use a new output path for subsequent observations.

```sh
python3 khan/tools/conformance.py --corpus khan/conformance/native-views-v1.json --khan khan/target/debug/khan --timeout 20 --output /tmp/opencode/khan-native-views-v1-observations.json
```

The output path must not already exist. This corpus adds no authority to older
corpora and does not modify their bytes, commands, or denominators. Its source
profiles are the closed names `text-views-experiment-0` and
`text-views-variants-experiment-0`. Native cells may opt into
`"native_contract": "lexical-octets-native-v1"`; only applicable native cells under
these two profiles may carry this field. There are no user-supplied command
fragments, target selectors, C links, package routes, or JIT grants.

An optional native-only `native_view_limits` object narrows the contract ceilings:

| Field | Production build flag | Inclusive maximum |
| --- | --- | ---: |
| `heap_bytes` | `--native-view-heap-bytes` | 16777216 |
| `owners` | `--native-view-owners` | 4096 |
| `controls` | `--native-view-controls` | 1024 |
| `work` | `--native-view-work` | 262144 |

Values must be integers, not booleans, floats, strings, or command fragments.
Heap, owner and work maxima may be zero; controls must be positive. Empty or
unknown ceiling sets, larger maxima, missing explicit contracts and cross-profile
or cross-environment combinations are rejected before process launch. Omitted
fields retain the production contract defaults. These are logical native quotas,
not process memory isolation or physical CPU-time bounds. Native `work` fuel
charges instructions and terminators; it is **not** reference `--steps`. Every
process still has the independent bounded host timeout and output cap.

Native authority-rejection cells use the optional `"expected_stage": "build"`.
They must specify a nonzero exit, empty stdout and a named diagnostic. The runner
compares the actual production build observation and rejects any published
artifact or manifest; it never substitutes execution or accepts an unexpected
successful build. Ordinary cells still require a successful production build
before executing the generated artifact. `NV` diagnostics are captured alongside
the existing diagnostic families.

Hand-written oracles cover Unicode octet/scalar distinctions, embedded NUL and
empty extents, nested relative byte views, no-copy versus explicit-copy quotas,
generic records inside nested active sums, branch and loop composition, owner
reuse after active-case drops, trap prefixes, UTF-8 boundaries and decode failures,
control reuse and exhaustion, zero quotas, and instruction-free loop fuel.
Environment-specific contract tables state different reference/native results
where a native ceiling or build-authority boundary applies. Their outputs and
diagnostic classes do not come from a fixture interpreter or compiler output.

Tight owner ceilings detect retained ownership across successful case transitions;
stdout alone does not prove cleanup chronology on success or trap. The existing
`khan/tests/native_views.rs` resource-trace suite supplies separate release-order
evidence and covers denied C/package/JIT/target routes. Wasm pending cells retain
real original-target build observations and cannot become passes automatically.
Neither this corpus nor those tests grant browser, GPU, ABI, or release qualification.

The tooling tests include actual small native CLI cases for a Unicode no-copy
extent, zero work, terminator-only infinite-loop fuel and a narrowed-contract
build refusal. Run them and the full corpus separately during integration:

```sh
python3 -m unittest discover -s khan/tools -p test_conformance.py
```

`active-variants-source-v1.json` adds21 independently specified source cases and
84 check/reference/native/Wasm cells. It covers consuming match-result calls,
reordered arms, nested conditionals, case-changing loops, mixed payloads, restored
Text fields, trap prefixes and static affine/exhaustiveness rejection. Actual
source/reference observations contain37 passes,32 pending backend cells and15
not-applicable cells. Each pending cell retains the real artifact build refusal
and never counts as a pass. Nested conditionals do not establish nested owning
sums, generics or borrowed refinement; process output does not prove cleanup
chronology. Separate resource-trace tests retain that evidence. All older corpus
files and denominators remain unchanged.

```sh
python khan/tools/conformance.py --corpus khan/conformance/active-variants-source-v1.json --khan khan/target/debug/khan --output /tmp/khan-active-variants-observations-new.json
```

`partial-records-source-v1.json` freezes 15 additional cases and all 60 check,
reference, native and Wasm cells. Expected values come from selected field
replacements, unchanged alternatives, independent sibling loans and complete
returning iterations. Three static negative cases check absent-field reads,
initialization over present storage and overlapping loans.

Check/reference positive cells and static checks are required. The 24 native
and Wasm positive cells remain `pending` until the new partial runtime ABI is
implemented; the runner records their actual build errors and never counts
them as passes. Nine runtime cells for static negatives are not applicable.
The initial private report preserves 20 failed required cells, seven passes,
24 pending build failures and nine not-applicable cells. Temporary compiler
diagnostic output is retained as a real stdout/stderr mismatch. This is an
unfinished source/backend matrix, not qualification.

```sh
python3 khan/tools/conformance.py --corpus khan/conformance/partial-records-source-v1.json --khan khan/target/debug/khan --output /tmp/khan-partial-conformance.json
```

Keep all older corpus files, denominators and reports unchanged. The separate
Rust/reference fixtures assert cleanup order; process stdout alone does not
prove resource chronology. Each new runtime/profile qualification requires its
own executed artifact evidence.

`copy-records-v1.json` separately freezes20 data-profile cases across the same
four environments:12 valid programs and8 reject-only sources. Its80 cells
produce56 expected checks/executions and24 explicitly not-applicable runtime
cells. The original43-case corpus and172-cell denominator below are unchanged.
Each data case selects a closed known language_profile; arbitrary compiler
arguments or unknown profile labels are rejected. Output and DT/EF/C/standard
diagnostic families are captured from actual bounded production processes.

```sh
python3 khan/tools/conformance.py --corpus khan/conformance/copy-records-v1.json --khan khan/target/debug/khan --output /tmp/khan-record-conformance.json
```

Initial data runs exposed a real native CLI rejection through an unnecessary
C-import-header path; the corrected path executes native records while foreign
C adapters stay gated. These observations are additional local evidence, not
browser, GPU, ABI or whole-language qualification.

`fixtures.json` freezes 43 independently specified source cases and four explicit environment cells per case: static checking, reference execution, experimental native LLVM execution and Wasm execution through the production JavaScript host. The denominator is always 172 cells. This is an executable regression corpus for the current subset, not full language, browser, GPU or release qualification.

From the workspace root, after building the real compiler CLI:

```sh
python3 -m unittest discover -s khan/tools -p test_conformance.py
python3 khan/tools/conformance.py --khan khan/target/debug/khan --output /tmp/khan-conformance.json
```

The output path must be new; reports are never silently overwritten. No golden-update or drop-failure option exists. A changed expectation requires a reviewed corpus change and therefore a new corpus digest.

## What is executed

Every applicable source is written to a temporary file and passed to the real `khan` executable. Native cells use `khan build --experimental-llvm`; they do not substitute the reference evaluator or claim that the MLIR pipeline ran. Wasm cells use `khan build --target wasm32-web`, the generated package manifest, and `khan/web/wasm-runtime.mjs`'s real `instantiatePackage`/`call` API under Node. The runner embeds and hashes its small I/O bridge in the report. It does not provide a replacement language runtime or handwritten Wasm module.

Cases cover signed wraparound, division/remainder, invalid shifts, numeric conversions, NaN/negative-zero predicates, branches, carried loops, multiple results, finite recursion, instruction budgets, type/stack rejection, owner moves/aliasing/escape/joins, zero-initialized buffers, borrowed mutation, buffer bounds and allocation failures. Integer wrap and factorial expectations are cross-checked using independent Python arithmetic. Other outputs and diagnostic codes come from frozen, hand-written contract tables, not observed compiler output.

Static negative cases must fail before execution. Their reference/native/Wasm cells remain explicitly `not_applicable` in the denominator. The infinite-loop instruction-budget case runs only in the reference evaluator, where a step budget is defined; native/Wasm cells are explicitly not executed. This avoids pretending an interpreter development budget is a native termination guarantee.

Version 1 kept eight buffer native/Wasm cells pending. Version `local-scalar-resources-print-2` explicitly promotes those cells to required after coordinator review of actual native source and Wasm direct/Worker integration evidence. Expected outputs and diagnostic codes were not changed. The pending classifier remains supported and regression-tested for future incomplete features; a pending observation can never promote itself. A build failure in a required scalar cell remains a failure. The runner does not reinterpret missing functionality as a pass or quietly switch backends.

## Golden results and observations

Each executed cell compares exact stdout, expected successful/diagnostic exit and the ordered unique diagnostic-code sequence. This includes output emitted before a trap. A host signal, timeout, output-cap violation or malformed UTF-8 is never accepted as a language diagnostic. Diagnostic prose and source locations remain captured evidence but are not frozen, so useful explanatory wording can improve independently of stable error codes.

Every result records the actual commands and templates, observations from compilation and execution, source digest, expected result and environment status. Successful builds record artifact digests; Wasm additionally records its package-manifest digest. Reports embed source cases, corpus/harness hashes, compiler/tool identities, actual Rust compiler identity behind rustup, production Wasm-host and transitive literal-relative-module hashes, platform information and all failure/pending/not-applicable cells. Identity changes during a run invalidate pass admission across the run.

A `required` mismatch or unavailable tool returns nonzero from the runner. A report with only satisfied required cells and pending cells reports `observed_with_pending`; pending cells never count as passes. `qualification`, `whole_package_qualification` and `publication_authorized` always remain false.

## Limits and interpretation

The standard-library process runner is currently POSIX-only. It uses bounded source/corpus sizes, a per-process deadline and a combined captured-output cap; timeout/output exhaustion kills the launched process group. Defaults are five seconds per process and one MiB combined stdout/stderr. No network, dependency installation, remote repository operation or cloud execution is performed.

Tools are locally trusted executables; this is not a sandbox for a compromised compiler. Dynamic libraries, kernel state and every transitive toolchain input are not fully pinned. Node Wasm execution does not establish real-browser compatibility. A matching case proves only that observation for those exact inputs and identities; it does not establish memory-model soundness or complete any P001/P007/P008 gate by itself.

The first observed run retained 19 actual native-build failures because the CLI's temporary runtime omitted the newly introduced `buffers.rs` module. That is an integration defect, not a reason to change expected arithmetic results. Re-run after the production path is fixed and retain the earlier report as failure evidence.

## Version 2 transition and float-print evidence

The v1 corpus digest is `ddd347387e79d50638b94e3b17873f3fbd9acb48c39d22b17b3b3e37b1b08700`. A test independently pins all 37 original IDs, source texts and exact per-environment output/diagnostic expectations with projection SHA-256 `2e2d39d026e9a67e7c1a77a62c12b4ec17d2b6b9a70f9c0497dee8f844697d72`. Promotion changes only the eight buffer support labels; five new cases are appended rather than rewriting old expectations.

New float-print cases freeze the reference/native scalar Display contract before the Wasm fix: type-specific shortest round-trip decimals in plain notation, signed zero, NaN, positive/negative infinity and subnormals. The 0.1f32 case also prints the computed 0.1f32 + 0.2f32 result. These expected strings were not taken from the old JavaScript `String()` formatter.

The pre-fix v2 execution was retained at `/tmp/khan-conformance-v2-before-float-fix.json`: 122 passing cells, 41 not applicable and five failing Wasm float-print cells, with unchanged recorded identities. All eight promoted buffer cells passed. The original v1 failure report remains at `/tmp/khan-conformance-first-observations.json`; temporary report locations are local evidence, not permanent archive URLs. A fresh post-fix report is required before declaring these new cases passing.

## Version 3 shortest-decimal tie regression

Version `local-scalar-resources-print-3` appends one case containing exact quarter-valued f64 and f32 inputs with equally short decimal representations. It freezes the existing reference/native Display results `1000000000000000.3`, `-1000000000000000.3`, `700882402927233.3`, `1048576.3` and `1048576.8`. This tests decimal-display tie selection, not a change to binary arithmetic rounding.

All 42 v2 source/golden records remain pinned by projection SHA-256 `f496ce694680475feffedc969792d536ce02cd37ccc7d776d7f5c68dccd7ec25`; the v2 corpus SHA-256 is `654648383b85ff4767cd657d2c34a91433e5b22ded8cd89fe84b4ee8415efbd9`. The denominator is now 172 cells, with 41 deliberately not applicable. Both earlier failure reports remain unmodified. A complete passing run would therefore contain 131 actual passing observations and still make no whole-language qualification claim.

## Post-fix local observation

The complete v3 run at 2026-10-10T00:01:51Z is stored privately in the internal design repository as `conformance-resource-v3.json`: **131 passing applicable observations, 41 explicitly not applicable, zero required failures and zero changed identities**, covering all 172 cells. This report is internal evidence and is not part of this repository.

- Corpus SHA-256: `c49e4ddf4b1d8a7e95c45b167758c0ba4892c6d1c2f833168461842cccc2d89a`.
- Compiler SHA-256: `03489f614f8f131bc5ff935ebf5499cdf47f27e8ca76ff03adf601813d6345ef`.
- Report SHA-256: `ed85d8724b7298f023977c5f11ea39a213450571c958296dd8a15ad23528f566`.

The report pins all four production Wasm-host modules, including buffer handling and float formatting. The original failures were copied without byte changes to `conformance-initial-native-failure.json` in the internal design repository and `conformance-resource-v2-before-float-fix.json`. These results establish the recorded cases only; qualification and publication flags remain false.


The owning-records-v1 corpus separately covers whole ownership, scoped helper loans, generic values, fresh and old/fresh joins, consuming permutations, stale aliases and omitted-source legality. Its oracle values follow the stated field, branch, stack and loan contracts, with static negatives checked before any runtime artifact.

copy-records-v1 remains immutable historical evidence. Its owned-record-field case expected DT002 when Buffer-backed record declarations were unsupported. The expanded experimental Data contract intentionally admits that declaration; current v1 execution therefore records a real required failure. copy-records-v2 preserves the other19cases exactly and changes only this case to the new normative result. Both reports and corpus hashes are retained by the implementation checkpoint. This source-experiment transition does not alter old Wasm readers or Copy package lock bytes and does not qualify a language release.

## Pinned CTS adapters and numeric self-test (P013-T02, P008-T02)

Nothing here qualifies a profile, a browser, the language or a release. Every report says so (`qualification: false`).

### Pins

`cts-pins-v1.json` names the exact upstream inputs and their digests. The archives were fetched from
`codeload.github.com` at the full commit and unpacked under
`/buildspace/workspace/khan-offline-toolchains-2026-10-14/conformance-suites/` (override with `KHAN_CTS_SUITES_DIR`).
Every adapter verifies the SHA-256 of each file it reads and refuses a mismatch.

| Input | Commit | Used for |
| --- | --- | --- |
| `WebAssembly/testsuite` | `92a3d806c7d70f5b63f125e6155b8d76304509f1` | nine `.wast` files: `i32`, `i64`, `f32`, `f64`, `f32_cmp`, `f64_cmp`, `f32_bitwise`, `f64_bitwise`, `conversions` |
| `gpuweb/gpuweb` | `10be35c70d7bfc37e0557f2d0e38ec42742aba63` | `wgsl/index.bs`, section "Floating Point Accuracy" (the bounds quoted in `numeric-selftest-v1.json`) |
| `gpuweb/cts` | `e18f9fbfea25ff9419b5fa8355c68a61592c915c` | 16 queries `webgpu:shader,execution,expression,call,builtin,{sin,cos,exp,log,inversesqrt,sqrt,fma,atan2}:{f32,f16}:*`; built with `npm ci --ignore-scripts` and `npx grunt standalone` (lockfile and cache-hash digests pinned) |

No other CTS or spec-testsuite file was run. In particular no `assert_invalid`/`assert_malformed` Wasm validator test, no WebGPU API or
validation CTS test, no abstract-float case and no CTS worker or compatibility mode. CTS success is not Khan language soundness proof.

### Wasm spec-testsuite adapter (`khan/tools/cts_wasm.py`)

```sh
python3 khan/tools/conformance.py cts-wasm run --khan <khan> --out <new>.json.gz --keep-artifacts <new dir>
node khan/web/qualification/run-numeric-wasm.mjs --artifacts <that dir> --out <new dir> [--only <engine id>]
python3 khan/tools/conformance.py cts-wasm browser-merge --report <new>.json.gz --receipts <flat dir of receipts> --out <new>.json
```

The adapter rewrites each `assert_return`/`assert_trap` over a single-operation numeric export into a Khan program and executes the same
programs through the reference runner, the LLVM native route and the production Wasm host (Node), then replays the identical Wasm
artifacts in every installed browser. A case never passes by omission: statuses are `passed`, `trap_match`, `diverged_value`,
`diverged_trapped`, `diverged_returned_value`, `diverged_trap_kind`, `nan_class_only`, `unobserved`, `build_error` and, for cases that were
not executed, `no_khan_operation`, `inexpressible_input` and `unmapped_export`. Only `passed` and `trap_match` count as passing. NaN results
are `nan_class_only` because Khan prints NaN without payload bits; NaN inputs with an explicit payload are `inexpressible_input`.

Measured on this host with the Khan CLI snapshot `3de8ac74…` (tree state of 2026-11-14, built from the shared working tree, digest in the report):

| Count | Value |
| --- | ---: |
| Assertions read from the nine files | 11871 |
| Executed (Khan defines the operation and can express the inputs) | 7138 |
| `no_khan_operation` | 3201 |
| `inexpressible_input` | 1532 |
| passed / trap_match / diverged_trapped / nan_class_only, each of reference, native, Wasm-Node | 6467 / 36 / 43 / 592 |
| Programs on which reference, native and Node-Wasm printed identical lines and trap | 135 of 135 |

`assert_invalid`, `assert_malformed` and similar forms (185 in these files) are never executed. Chrome 157.0.8103.78, Edge 157.0.4341.46, Chrome for Testing 158.0.8127.18,
Firefox 160.0, Firefox 159.0 and GNOME Web 50.6 (WebKitGTK) reproduce the same per-case verdicts on the same artifact digests; the Playwright
WebKit bundle does not launch (exit 127) and is `unmeasured`.

The 43 divergences are all Khan being stricter than Wasm, never a different value: `i32/i64.shl` and `shr_s` with a count at or above the width
trap `R003` where Wasm masks the count; `i32/i64.rem_s` of MIN by -1 traps `R002` where Wasm returns 0; `i32.wrap_i64` outside the target range
traps `R004` where Wasm wraps; `f32.demote_f64` of a finite value above the `f32` maximum traps `R004` where Wasm returns infinity. They are published
with the case ids in the `divergence_list` of the report. Unsigned, rotate, `clz/ctz/popcnt`, `abs/copysign/sqrt/min/max/ceil/floor/trunc/nearest`,
saturating and reinterpret operations have no Khan word and are counted separately.

### `numeric-selftest@v1` (`khan/conformance/numeric-selftest-v1.json`)

A frozen corpus of WGSL `sin`, `cos`, `exp`, `log`, `inverseSqrt`, `sqrt`, `fma` and `atan2` in f32 and (where the adapter grants `shader-f16`) f16:
384 (f32) or 256 (f16) inputs per operation, all inside the operation's accuracy domain stated in the corpus (`sin`/`cos`: the real interval
[-π, π]; `exp` has no stated range in the pinned revision, so inputs are limited to finite normal results; `atan2`: |x| in the stated range and
y finite normal, additionally limited so the exact result is normal). Expected bit patterns come from exact rational arithmetic with
round-to-nearest-even (`khan/tools/numeric_reference.py`, no libm). The bounds are the pinned table: `sin`/`cos` absolute 2^-11 (f16 2^-7),
`exp` 3+2|x| ULP (f16 1+2|x|), `log` absolute 2^-21 on [0.5, 2] else 3 ULP, `inverseSqrt` 2 ULP, `sqrt` inherited from `1/inverseSqrt`,
`fma` inherited from `x*y+z` (any value between the fused and separately rounded evaluation), `atan2` 4096 ULP (f16 5). The PRNG is Khan-owned
SplitMix64 seeded from the operation id; `python3 khan/tools/conformance.py numeric-selftest verify` regenerates and compares the corpus.

N is fixed in the corpus before collection: 3 fresh browser launches (restart-to-restart) x 5 passes (run-to-run). The page returns raw
result words; `numeric_selftest.py analyze` derives per-operation maximum absolute and ULP error, the stability record and the divergence list as a pure
function of the raw file. A divergence is any result that differs from the correctly rounded value; `spec-violation` marks results outside the bound and
blocks that profile's `qualified` state. An operation without its feature is `unmeasured`.

```sh
node khan/web/qualification/run-numeric-selftest.mjs --out <new dir> --only <engine id> [--adapter-mode hardware|fallback-software]
python3 khan/tools/conformance.py numeric-selftest publish --evidence khan/evidence/web/numeric-conformance --out <new>.json
python3 khan/tools/conformance.py numeric-selftest verify-published --evidence khan/evidence/web/numeric-conformance --published <that file>
```

Observed on this host (`khan/evidence/web/numeric-conformance/divergences-v1.json`): Chrome 157, Edge 157 and Chrome for Testing 158 (Playwright bundle) on the
NVIDIA Blackwell adapter (`hardware`, Chromium flags `--enable-unsafe-webgpu --ignore-gpu-blocklist --enable-features=Vulkan --use-angle=vulkan`, so `experimental`)
show no `spec-violation` in 16 of 16 operations and are bit-stable across 15 runs; 13 operations differ from the correctly rounded value at some inputs
(only `fma.f32`, `fma.f16` and `atan2.f16` matched exactly). Chrome with SwiftShader (`fallback-software`) measured the eight f32 operations and left the f16 ones `unmeasured`.
Firefox 160/159 and GNOME Web have no `navigator.gpu`, and the Playwright WebKit bundle does not launch: those profiles are `unmeasured`.
Safari, mobile and non-NVIDIA hardware were not run. Software-adapter rows are never hardware claims. The corpus tests WGSL built-ins directly, not Khan-emitted WGSL: the scalar profile has no
transcendental words, so no Khan kernel exercises these operations.

### CTS in the browser (`run-cts.mjs`)

`node khan/web/qualification/run-cts.mjs --out <new dir> [--only <engine id>] [--adapter-mode hardware|fallback-software]` drives the pinned CTS loader in the
page's main thread. A zero-discovered query fails the run, skip and warn never count as pass, and a software adapter is labelled `fallback-software`. Observed:
Chrome 157, Edge 157 and Chrome for Testing 158 each pass 256 of 256 discovered cases (16 groups x 16 cases) on the Blackwell adapter; Chrome on
SwiftShader passes 128 and skips 128 (f16 is not granted), so the run status is `observed-with-warnings-or-skips`. The CTS passing the same operations that
the self-test measures is consistent, not redundant evidence: the CTS decides pass/fail against interval-derived expectations, the self-test records the actual error.

### Khan-emitted WGSL numeric path (`numeric-selftest-khan-wgsl-v1.json`)

The shipped `khan build --target webgpu-wgsl` kernel profile can emit exactly four numeric forms today: `f32` add, subtract, multiply and the
unfused-source multiply-add (`a*b+c`). Division and `neg` are refused with `E0503`; there is no `sqrt`, `fma` or transcendental kernel word
(`examples/gpu-ports/unsupported/softmax.kh` records `exp` as unsupported). The corpus therefore holds 384 in-domain inputs for each of those four
(normal operands, exact result zero or normal) and records the absent operations in `khan_wgsl.absent_operations`; a test asserts that `/`, `neg` and `sqrt`
still fail to compile, so the record cannot go stale silently. The runner builds each kernel with the CLI given by `--khan`, dispatches the emitted WGSL by the
bindings found in the emitted text (input buffers, output, uniform `params`, fault word required to stay `0xffffffff`) and hashes the CLI, the kernel source, the
WGSL and the reflection into the raw file. Add, sub and mul must be bit-identical to the correctly rounded value; multiply-add may be the fused or the separately
rounded value. On the NVIDIA Blackwell adapter in Chrome 157, Edge 157 and Chrome for Testing 158, and on SwiftShader, all four operations matched the correctly
rounded value at 384 of 384 inputs for 15 runs: the driver fuses multiply-add. `divergences-khan-v1.json` (`numeric-selftest publish --khan`) is recomputed from the raw files.

### Per-profile evidence bundles (`tools/profile_bundle.py`, `khan/evidence/profiles/`)

`profile-spec-v1.json` names 17 environment profiles and the rows each bundle must contain; `bundles-v1/` holds one bundle per profile plus an index.
A bundle never qualifies anything: profile support states are only `unsupported` or `experimental`, `qualification` is always `not-qualified`, and the tool cannot
write `qualified`. Each row is one of the four P008-T02 dimensions (ABI, runtime, safety, performance), consumes existing receipts by SHA-256 and carries the artifact
and tool identities those receipts recorded, and states its binding to the bundle binary:

| Binding | Meaning |
| --- | --- |
| `bundle-binary` | the receipt records the bundle binary's own digest |
| `reproduced-artifact` | the bundle binary re-emits the exact artifact the receipt executed (CUDA images) |
| `clean-checkout-source` | built from the same `git archive` commit by `cargo test`, not the release binary |
| `other-artifact` | collected with some other build; labelled with that digest and not re-run |
| `not-applicable` | no Khan artifact (upstream suites) or nothing was run |

The bundle binary is `khan` built from `git archive ad66df15…` (main after the Rust 1.100.1 formatting change) with locked, vendored crates and the pinned toolchains
(Rust 1.100.1, LLVM 23.1.7 SDK, Node 26.15.0, Python 3.14.11; `evidence/profiles/fresh-2026-12-10/build.json`): SHA-256 `de17ee52…`. A second build under a different path length,
time zone, locale, user, uid (user namespace) and job count produced the same bytes for `khan` and `khan-macro-worker`. The `--remap-path-prefix` in `release_repro.py` covers only the
lexical prefix of a build directory, so build directories must be given as resolved paths (a symlinked build path leaked the canonical vendored-crate path into the 2026-11-14 attempt and two
builds differed by 152 bytes; the superseded builds are kept outside the repository and the finding is recorded here rather than hidden). The inputs of the previous generation stay in
`evidence/profiles/fresh-2026-11-14/` as dated receipts; the bundles are always regenerated from the newest set. Recorded host paths follow the public-tree convention: the user is `me` and the
toolchain directory is `/buildspace/workspace/khan-offline-toolchains-2026-12-10` (identical-length replacement), and the GPU UUID is the all-zero placeholder.

Rows re-run on the bundle binary (identity changes abort a run): the three production conformance corpora (`fixtures` 102/102, `native-views` 75/75 with 24 pending Wasm cells not counted, `lexical-wasm`
native-route cells 75/75), the Rust ABI, trap, ownership, atomic and task suites (`cargo test`, 31 and 128 tests, in the clean checkout), and the re-emission of every CUDA image the RTX 5080 receipts
executed. The CUDA profile is the RTX 5080 (sm_120) because the 2026-12-10 receipts were produced with LLVM 23.1.7 on that device; the RTX 5090 receipts of 2026-11-14 predate LLVM 23 (their image
digests differ by construction) and stay as dated receipts. For the CUDA profile the receipts of every hardware-run test were regenerated on the RTX 5080 (`evidence/gpu-ports`, `gpu-sched`, `gpu-softmax`,
`rtx5080-*-2026-12-10`), and the four Compute Sanitizer tools were re-run over the port, softmax and async-job targets (`gpu-ports/sanitizer-summary-2026-12-10.json`, `gpu-structured/sanitizer-summary-2026-12-10.json`, 17 runs, 0 errors, memcheck with `--leak-check full`; the softmax target also has a full-length racecheck run of 59 minutes, `gpu-softmax/softmax-racecheck-full-2026-12-10.log`). The bundle binary
reproduces 65 of 65 atomic, elementwise-port and structured-kernel images and 2 of 2 tile-matmul images the CLI can express; the other two tile-matmul images are the transposed-right-layout variants, which only the IR-level
library program builds (`tile::compile` from source always builds the stored layout), so they are `skipped` with that reason, not passed. Emission is deterministic: each of the 78 images the binary emits is
re-emitted from another working directory, time zone, locale and temporary directory and all are byte-identical, and the release binary itself is byte-identical across three clean builds. The structured-control
receipt (47 images, 1041 cells, 20 fault cells) was regenerated on the RTX 5080 too, with its barrier-deletion racecheck control (`gpu-structured/racecheck-control/control-output-2026-12-10.txt`: 0 hazards on the Khan kernels, 10 of 10 mutants with hazards).
All other rows (browser suites, Wasm spec-testsuite differential, Khan-emitted WGSL numeric corpus, GPU hardware receipts, sanitizer logs, CPU benchmark reports, the web benchmark) were consumed by digest and
are `other-artifact`: they were not re-run on the bundle binary because the collections are expensive and their recorded builds still identify exactly what ran. A profile whose engine build has no receipt of a
family (for example the Playwright Chromium 1255 scalar-binding, numeric and CTS receipts, which were collected only for the previous engine build) has an `unmeasured` row with that reason; receipts of an
earlier build of the same engine are never carried over. The CPU benchmark reports both failed their variance gate on a loaded host and stay `observed-failures`.

| Profile group | Rows | Observed | Bound to the bundle binary or its source |
| --- | ---: | ---: | ---: |
| x86-64 Linux native CPU | 8 | 8 | 5 |
| RTX 5080 (sm_120) CUDA | 7 | 7 | 2 |
| Chrome 158, Edge 158 (hardware adapter) | 13 to 14 each | all | 0 |
| Chrome for Testing 159 (Playwright 1255, hardware adapter) | 13 | 8 | 0 |
| Firefox 161/159, GNOME Web 50.6 (no WebGPU) | 13 each | 9 each | 0 |
| Chrome on SwiftShader (`fallback-software`) | 7 | 4 | 0 |
| Playwright WebKit 2388 (does not launch), AArch64, AMD, Safari macOS/iOS, Chrome Android, Windows, macOS | 4 to 13 each | 0 | 0 |

`profile_bundle.py validate` refuses: a profile without a bundle or a bundle absent from the spec, a missing required row or an empty dimension, observed rows that are vacuous,
contradict their counts, lack identity or receipts, or label a binding the identity does not support, `unmeasured`/`unsupported` rows without a reason or carrying passes, a software
adapter inside a hardware-class row, a receipt whose bytes changed (stale digest) or vanished, tampered bundle bytes, summaries or spec, unavailable profiles that carry observed
rows, and any claim of `qualified` or publication. Every rule has a killed mutant in `test_profile_bundle.py`, which also re-validates the committed bundles against `HEAD`. Hosted CI (`ci.yml`) runs `profile_bundle.py validate` and `test_profile_bundle.py`: both need only Python and git, so a receipt that
changes without a regenerated bundle fails the build. Regenerating needs the pinned toolchains (clean release builds, `clang`, `llc`, `ptxas`, Node) and therefore stays local.

```sh
python3 tools/profile_bundle.py collect-host --out <new>.json
python3 tools/profile_bundle.py collect-build --first <build-a>/build.json --second <build-b>/build.json --out <new>.json
python3 tools/profile_bundle.py collect-cargo --log <cargo test log> --target-dir <test target dir> --out <new>.json --commit <sha> --tool rustc=... 
python3 tools/profile_bundle.py collect-cubins --khan <bundle khan> --work <dir> --out <new>.json --commit <sha>   # needs ptxas on PATH
python3 tools/profile_bundle.py build --fresh evidence/profiles/fresh-2026-12-10 --out <new bundles dir>
python3 tools/profile_bundle.py validate --bundles evidence/profiles/bundles-v1 [--rev HEAD]
```
