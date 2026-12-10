---
normative: true
language_profile: scalar-mlir-experiment-0
date: 2026-10-10
---

# Local MLIR boundary

`src/mlir.rs` renders verified scalar/resource KIR into `func`, `arith`, `cf` and `math` operations and drives actual local MLIR tools. On 2026-10-14 the maintainer selected the Rust frontend plus pinned text tools as the private implementation boundary. The default system PATH lacks `mlir-opt` and `mlir-translate`; explicitly selected private SDKs exercise real parsing, lowering, LLVM translation, linking and execution. P001-T06 has an exact experimental upstream pin, a source-built SDK and three executable comparison arms. Independent review, upstream signature verification and broader qualification remain open.

The renderer preserves SSA block arguments, branches, loops, direct calls and multiple results. It generates checked integer division/remainder, shift and narrowing-conversion helper functions with failure codes matching the scalar reference. Signed integer operations have no overflow assumptions; floating operations have no fast-math assumptions. Float-to-int casts truncate before range checking and reject NaN/infinity through ordered comparisons. A native entry wrapper requires a zero-input Khan function and returns process status zero only after its call completes. Runtime failures call the real linked `khan_fail`; a self-loop after that call prevents an accidentally returning host implementation from resuming normal execution.

`Driver::validate_and_translate` creates an exclusive temporary directory, probes both real tools and invokes:

```text
mlir-opt input.mlir --verify-each --pass-pipeline=builtin.module(convert-math-to-llvm,convert-arith-to-llvm,convert-cf-to-llvm,convert-func-to-llvm,reconcile-unrealized-casts) -o lowered.mlir
mlir-translate --mlir-to-llvmir lowered.mlir -o module.ll
```

Input and translated-output limits are 64 MiB. Linux tool processes, including version probes, use the shared owned-process supervisor with a 30-second wall-clock limit. Both inherited file-size limits are lowered to at most 64 MiB; neither is raised. Standard input is closed. Version-probe stdout is captured and checked against a 64-KiB observation ceiling; lowering/translation stdout is discarded. Both tools must report exactly one `LLVM version 23.1.7` line before lowering starts. Missing, duplicate, suffixed, mismatched or non-UTF-8 version reports reject. Diagnostics use the same 64-KiB observation ceiling; polling may overshoot either ceiling, but the 64-MiB per-file kernel quota still applies. Failure diagnostics decode bounded bytes lossily, so invalid or boundary-truncated UTF-8 does not replace the original tool failure. Work directories are exclusively created with mode0700.

On success, failure, quota exhaustion, timeout and polling errors, the supervisor kills ordinary descendants in the owned process group and reaps the leader. Linux `waitid(WNOWAIT)` keeps the leader PID reserved until group cleanup; an externally reaped leader invalidates ownership instead of risking a reused PID. Generated artifacts must be bounded regular files; nonblocking/no-follow reads reject FIFOs and symlinks. Non-Linux tool supervision fails unsupported rather than silently dropping these constraints. Tool binaries remain trusted operator inputs: this is not a sandbox against privileged tools, deliberately detached descendants, arbitrary filesystem access or aggregate disk usage.

Unavailable tools are `B100`; local filesystem/process failures are `B101`; missing/empty/non-UTF-8 translated output is `B102`; nonzero tool exits are `B103`; timeout is `B104`; unsupported version reports are `B105`; input/output exhaustion is `B900`. No failure selects the LLVM experiment automatically. Successful translation must still pass LLVM assembly and native linking before CLI build output is installed.

The version check is a compatibility boundary, not executable or DSO authentication.
The operator still selects trusted tools through explicit `Driver` paths or a
per-process PATH. The separately pinned bootstrap runner records and rechecks
SDK/header/tool identities; an ordinary CLI version report alone does not provide
that stronger provenance. A modeled wrong-version wrapper previously reached real
lowering and produced native output 288; it now fails B105 before creating output.
The actual source-built 23.1.7 path (22.1.8 before the 2026-12-10 upgrade) compiles and executes 288.

The same selected SDK also compiles the unchanged `examples/buffers.kh` through
the ordinary MLIR CLI and links the actual runtime. Native execution produces
`10`, `4`, `4` on separate lines, exercising loops, `in`, `inout`, `take`, owned
returns and lexical cleanup. This does not enable borrowed results or nominal
record lowering, and it is not broader target qualification.

```sh
cargo run --manifest-path khan/Cargo.toml -- inspect khan/examples/square.kh --mlir
cargo run --manifest-path khan/Cargo.toml -- build khan/examples/square.kh --emit mlir -o khan/target/square.mlir
cargo run --manifest-path khan/Cargo.toml -- build khan/examples/square.kh -o khan/target/square-mlir
```

The first two commands emit text without claiming MLIR validation. The third attempts the actual driver and fails with `B100` when the selected PATH has no MLIR tools. Existing artifacts remain intact. `--experimental-llvm` explicitly selects the separately tested direct LLVM backend. Neither path qualifies AArch64, GPU, a public resource ABI or the full native plan.

Operation choices were checked against official [arithmetic](https://mlir.llvm.org/docs/Dialects/ArithOps/), [control-flow](https://mlir.llvm.org/docs/Dialects/ControlFlowDialect/), [function](https://mlir.llvm.org/docs/Dialects/Func/) and [math](https://mlir.llvm.org/docs/Dialects/MathOps/) documentation, and the [pass reference](https://mlir.llvm.org/docs/Passes/), accessed 2026-10-10. These live references are design inputs; only execution against a pinned toolchain can establish syntax/pass compatibility. `tests/mlir.rs` checks emitted structure, helper coverage and real missing-tool failure, while CLI tests verify no silent fallback or output overwrite. They do not replace actual toolchain validation.


Buffer operations render as calls to the six declared opaque-token runtime functions. Explicit BufferMove and conditional cleanup remain actual operations in the same verified SSA used by LLVM emission. Text tests cover resource calls/entry layout; they do not establish MLIR parsing, lowering or native execution. The local runtime must be linked with its `buffers.rs` module; the CLI embeds both files when constructing the experimental native runtime.

## Observed private SDK execution — 2026-10-14

The private experiment downloaded Fedora 44 `mlir`, `mlir-devel` and
`mlir-static` packages at exact version `22.1.8-4.fc44`. Installed RPM trust
verified their signatures and digests before extraction outside the checkout.
No system package, global PATH or default compiler backend changed.

Explicit per-process PATH and library paths selected the extracted
`mlir-opt`/`mlir-translate`; both reported LLVM 22.1.8. The ordinary
`khan build khan/examples/square.kh -o <new-private-output>` route then parsed,
verified, lowered and translated the real compiler-generated MLIR, linked the
runtime and executed with the independent expected output `288`.

Package SHA-256 identities and exact commands/output are retained in the private
recovery receipts. This is a distribution-built tool experiment, not a source
bootstrap, upstream archive verification, C++/Rust-C-API comparison or accepted
P001-T06 decision. Broader semantic, resource, target and failure coverage remains
required.

## Source-built three-arm comparison — 2026-10-14

The [experimental pins](../../bootstrap/pins.json) bind `llvmorg-22.1.8`,
annotated tag `e013073558445169e8732e25fa86e9913bfdd24e` and commit
`ca7933e47d3a3451d81e72ac174dcb5aa28b59d1`. The 167,061,596-byte upstream
source archive matched release metadata SHA-256
`922f1817a0df7b1489272d18134ee0087a8b068828f87ac63b9861b1a9965888`.
GitHub reports a verified tag signature; independent local signature verification
has not occurred. A newer LLVM23.1.3 release was observed, not selected.

A private Release build completed 4,641 Ninja steps in 588.88 seconds using
installed Clang22.1.8 as stage zero. It enabled MLIR, shared LLVM/MLIR C libraries,
RTTI and X86/NVPTX/AMDGPU targets. LLVM/MLIR upstream tests, benchmarks, examples
and Python bindings were disabled. Component installation occurred outside the
checkout and system prefix. This is an actual source bootstrap, not a
bit-reproducibility result, upstream test pass or final version policy.

`bootstrap/run.py` snapshots the compiler, shared source/MLIR input, consumers and
runtime. Native C++ MLIR, Rust `mlir-sys = 220.0.2` using only MLIR/LLVM C APIs,
and subprocess `mlir-opt`/`mlir-translate` arms lower that same input. Each links
the actual native runtime and executes `square.kh` with expected stdout `288`.
The internal entry adapter is private and does not define a public C ABI.
The Rust arm uses no C++ printing shim.

The runner resolves rustup shims to the actual Rust compiler and Cargo binaries,
pins them, and builds explicitly for that compiler's reported host triple.
An inherited `CARGO_BUILD_TARGET=aarch64-unknown-linux-gnu` does not redirect
the native comparison. SDK header closure, reviewed symlink targets, shared
libraries and lookup paths are pinned and rechecked. Metadata queries and
generated artifacts are recorded; generated inputs are rechecked before their
next consumer. These checks detect observed drift, not malicious-host races.

A non-ELF `llvm-config` adapter requires an explicit delegated provider through
`--llvm-config-provider` or `KHAN_BOOTSTRAP_LLVM_CONFIG_PROVIDER`. The private
Fedora adapter delegates to `/usr/lib64/llvm22/bin/llvm-config`; both identities
and metadata outputs are recorded. C++ includes/libraries no longer fall back
silently to a system LLVM installation.

Actual C API probes cover external-pass construction, initialization, mutation,
deliberate failure and destruction; cloning remains unexercised. IRDL accepts
the declared i32 operation and rejects an i64 instance. `gpu-module-to-binary`
produces a 2,728-byte native ELF cubin for `sm_80`, not assembly or PTX fallback.
The runner gives the probe the toolkit directory of the `ptxas` it resolves (`--ptxas`, default
`ptxas` on `PATH`) only after that `ptxas` reports the pinned CUDA 12.9 (V12.9.86) of the review
record's `cuda_toolkit`; a missing or different `ptxas` records the GPU capability as failed and
the probe never falls back to a host default toolkit such as `/usr/local/cuda`.
That probe is not a sealed production Khan GPU package or hardware launch.

Each runner process group has a 60-second and 4-MiB combined-output limit.
Both native consumers reject nonregular/FIFO input and use new-only,
inode-checked output cleanup. The C++ consumer bounds native diagnostics to
64 KiB. Rust streams `LLVMPrintModuleToFile` under a temporary file-size limit
no greater than the inherited soft limit, restoring quota/signal policy on
return. A fatal LLVM write exits 74 after owned-partial cleanup, never resumes
LLVM or unwinds through C. The six actual consumer regressions pass, including
expanded output exhaustion, exact-size success, one-byte-short and zero-quota
rejection, and an inherited 4-KiB soft quota below its hard limit. Existing live
and dangling output symlinks remain unchanged.
Same-process restoration and injected quota/signal syscall failures remain
unexercised boundaries. Global file/signal/fatal-handler policy is restricted to
this dedicated CLI process, not an embedding or concurrent printing API.

Run the optional comparison from the integrated workspace with an explicitly
reviewed SDK containing tools, headers and shared libraries:

```sh
KHAN_MLIR_PREFIX=/absolute/private/llvm23-source-sdk LD_LIBRARY_PATH= make bootstrap
```

The source installation uses a private `lib64` link to its `lib` directory.
Installing the LLVM component creates the required `libLLVM-23.so` compatibility
alias. The runner separates host-compiler and SDK-consumer library environments.
Do not globally prepend this partial-target SDK to `LD_LIBRARY_PATH`: host
Clang requires target initialization symbols absent from this SDK. The normal
compiler path also executed against the source-built tools and returned `288`.

The private recovery directory retains full source-build output, failed loader
observations, comparison command/input/tool hashes and security receipts.
`make bootstrap` is separate from the earlier integrated `make check`.
No architecture, full task, target profile, release or independent security
review is qualified by these scoped observations.

## LLVM pin-upgrade compatibility suite

`bootstrap/upgrade.py` is the K007-AC04 upgrade suite. It consumes
[`bootstrap/pins.json`](../../bootstrap/pins.json) (exact tag, tag object, commit, source-archive
SHA-256 and byte count, plus the `compatibility` block: exact version report, the
`mlir-opt` pass pipeline, the baseline toolchain id and the corpus, registry, golden and review
paths). It keeps three questions apart and never merges their answers.

**Identity.** `bootstrap/upgrade/toolchains.json` registers each toolchain by the SHA-256 of
`mlir-opt`, `mlir-translate`, the MLIR/LLVM shared libraries they load and any host library they
resolve outside the prefix, plus the exact `LLVM version X.Y.Z` report. Before any corpus case
runs, `check_toolchain` recomputes every digest and requires each tool to report exactly one
version line equal to the registry value; a missing file, changed byte, host package update,
duplicate or different version line is a refusal (exit 2, receipt status `refused-pin-drift`,
no cases executed). The check is repeated after the corpus. `--source-archive` additionally
verifies a local upstream archive against the pinned size and SHA-256. The registry must name
exactly one baseline and its tag must be the pinned tag; the pass pipeline in `pins.json` must
equal the pipeline in `src/mlir.rs` and `bootstrap/run.py`. Tools run under `env -i` with only
the registry's library directories. Digests detect drift of the selected files; they are not
an upstream signature check (`independent_local_tag_signature_verification` stays false).

**Semantics.** `bootstrap/corpus/manifest.json` records 24 programs: scalar integer, float and
bool edges, checked traps `R001`-`R005`, loops/branches, calls with multiple results and
recursion, owned-buffer resource calls and two repository examples. Each case carries an
independent hand-derived oracle (stdout, exit status, native diagnostic) and the SHA-256 of its
source. The suite lowers the frozen golden MLIR input through the candidate tools
(`mlir-opt --verify-each --pass-pipeline=...`, `mlir-translate --mlir-to-llvmir`), links the
translated LLVM IR with `bootstrap/entry.c` and the Khan runtime, executes it and compares
with the oracle. With `--khan` it also checks that the current renderer still emits the frozen
input (renderer drift is reported separately from pin drift), that the reference evaluator
equals the oracle, and that the direct LLVM backend executable equals it. A semantic mismatch
or a toolchain rejection fails the run and can never be approved.

**IR.** `bootstrap/upgrade/golden/<pin>/` holds, per case, the frozen input MLIR, the baseline's
lowered MLIR and LLVM IR, indexed by digest. The baseline run must reproduce every byte. A
candidate's differences are split into normalized hunks (`-`/`+` lines without line numbers,
SHA-256 per stage) and each hunk is `approved` only when the pin review record lists the exact
`(toolchain, case, stage, hunk_sha256)` with a reviewer and date and the record's status is
`human-approved`; everything else is `unexplained`. `record-golden` writes only a new directory
and refuses to replace an existing one: regenerating goldens is not verification, so a
replacement golden needs a reviewed repository change after the differences were investigated.

```sh
# baseline: identity, 24/24 oracle passes, byte-identical golden
python3 khan/bootstrap/upgrade.py verify-baseline --toolchain llvm-23.1.7-source-x86_64 \
  --prefix "$KHAN_MLIR_PREFIX" --khan khan/target/debug/khan --out /new/private/dir
# candidate: refusal on drift, otherwise semantics + classified IR differences
python3 khan/bootstrap/upgrade.py compare --toolchain <registered-id> --prefix <candidate-prefix> \
  --khan khan/target/debug/khan --out /new/private/dir
python3 khan/bootstrap/upgrade.py check-review
python3 khan/bootstrap/test_upgrade.py   # needs KHAN_MLIR_PREFIX, KHAN_UPGRADE_CANDIDATE_PREFIX, KHAN_BIN
```

Receipt statuses: `passed` (baseline), `semantics-pass-ir-identical`,
`semantics-pass-ir-differences-approved`, `ir-differences-unexplained`, `failed`,
`refused-pin-drift`. Exit codes: 0, 1, 2 (refusal). Every receipt states `qualification:
not-qualified` and `publication_authorized: false`.

### Pin review record

`bootstrap/upgrade/reviews/<pin>.json` (`khan-llvm-pin-review`, schema 1) is the per-pin
review and compatibility record K007-AC04 requires. `check-review` and the suite validate
it against `pins.json`: the `pin` block must equal the pinned tag, tag object, commit and
archive; `llvm`, `mlir` (including the pass pipeline), `cuda_toolkit` and `rocm` name the exact
releases (the CUDA and ROCm blocks record both the release the implementation enforces and what
the target ADRs cite, and any open discrepancy); `adapter_ownership` lists each adapter with an
owner role and paths; `compatibility` rows cite candidate receipts; `approved_differences` holds
the hunk approvals; `review` carries `status` (`pending-human-review` or `human-approved`),
reviewer, date, trigger and reviewed release. A pending record must not name a reviewer, a date
or approvals; a human-approved record needs all three and may not cover a candidate with
unexplained differences or a semantic failure. A new `.1.0` LLVM release or any pin change
requires a new record before the registry baseline changes.

### Observed 2026-12-10: LLVM 23.1.7 pin

The pins now bind `llvmorg-23.1.7` (tag object `93e9f48a188da98f9a6d28aeed459da11f8a7c3f`, commit
`6532c21545b74e8dbc62183785d397da73e2442e`, archive SHA-256 `dad1251bcc0b96000c6dc68097b571b7de9794cb77c30c0adbd35d297de6923c`).
`bootstrap/upstream_signature.py` reconstructed the tag object from the signed payload and GnuPG verified the
tag and archive signatures by `FFB3368980F3E6BB5737145A316C56D064CACBA5` (listed in `release-keys.asc`);
that key's authenticity is corroborated by two independently fetched copies, not by a human out-of-band
check, so `independent_local_tag_signature_verification` stays false. The SDK (clang, lld, mlir, lldb with
`lldb-dap`; X86, AArch64, NVPTX, AMDGPU, WebAssembly) is identified by
`bootstrap/upgrade/sdk-manifests/llvm-23.1.7-source-x86_64.json` (`bootstrap/sdk_manifest.py verify`).
The 23.1.7 baseline reproduces its own golden byte for byte with 24/24 oracle matches. The 22.1.8 SDK, kept
as a registered candidate, passes 24/24 semantically and differs from the 23.1.7 golden only in 14 hunks of
five cases, all LLVM IR printing of floating-point literals; lowered MLIR is identical in all 24 cases.
Those hunks are unexplained until a human review approves them; the review record is
`pending-human-review` and lists the other observed behavior changes. Real RTX 5080 (compute capability
12.0) runs of the ignored native GPU tests and the AArch64 cross target under qemu pass on 23.1.7.

### Observed 2026-11-14 and open

On this x86-64 host the source-built LLVM 22.1.8 baseline reproduced all 24 golden cases
byte-for-byte with 24/24 oracle, reference and direct-LLVM matches, and the Fedora
`22.1.8-4.fc44` distribution build (a different build of the same tag, not a second LLVM
version) also matched all 24 cases with zero IR differences; receipts are under
`bootstrap/upgrade/receipts/2026-11-14/`. Test fixtures with wrapper tools demonstrate that
unexplained differences, approved differences, semantic regressions and post-registration edits
are classified and refused as above. The committed review record is `pending-human-review`.
Still open: a second LLVM version candidate (LLVM 23.1.3 is only observed; no SDK exists),
the human pin review, independent upstream signature verification, AArch64 native execution
(the baseline SDK is built for X86, NVPTX and AMDGPU only), and CUDA/ROCm reconciliation between
ADR citations and implementation pins. P008-T04's license/SBOM and executable-doc work is not
advanced by this suite.
