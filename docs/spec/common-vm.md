# Optional common32 CPU and GPU VM

`khan/vm` is a separate, unpublished Rust crate. It implements a verified
common32 bytecode image, a deterministic CPU runtime, fuel accounting, and
session-bound continuations. The native compiler does not depend on this crate.
The `source` feature depends on `khan` through `path = ".."` and adds the Legacy
source adapter and `common-vm` CLI.

The CPU runtime, separate [CPU Wasm host](common-vm-wasm.md), and optional WebGPU
VM are distinct execution paths. `wgsl::emit` and the browser GPU host implement
the bounded GPU path described below; their presence does not qualify generated
WGSL or device execution. The schema retains its experimental
`common-vm-32-experiment-0` profile. Neither `gpu_legal` metadata nor successful
translation of a checked kernel is execution evidence.

## Image and admission

`schema/instructions.json` defines instruction encodings, types, layouts, faults,
and resource limits. `generate.py` produces the checked-in Rust dispatch,
verifier metadata, Python reference dispatch, layout metadata, malformed image
corpus, both WGSL dispatch forms, and the browser `gpu-contract.mjs` under
`generated/`. `wgsl_generate.py` renders GPU instruction effects from that same
schema. Generation uses only files in `khan/vm` and Python's standard library.
It does not consume review checkpoints or logs.

All image words use little-endian encoding. The image has these sections in
order, with no padding or trailing data:

| Section | Encoding |
| --- | --- |
| Header | 32 `u32` words, 128 bytes |
| Instructions | `[opcode, x, y, z]`, 16 bytes per instruction |
| Constants | `[value_type, bits]`, 8 bytes per constant |
| Register types | One `u32` type tag per register |
| Regions | Eight `u32` words, 32 bytes per descriptor |

`generated/layout.json` lists each field in order. PCs and jump targets are
instruction **word offsets**, not byte offsets or instruction indices. They
must be multiples of four. Types are `I32`, `U32`, and canonical `Bool` bits.
`ValueType::Any` is internal metadata, not an admissible image type.

The header binds format, profile, declared resources, optional output register,
schema SHA-256, and content SHA-256. The content hash covers the entire image
with its own header field zeroed. A separate trusted SHA-256 covers the exact
image bytes, including the content hash. The embedded hashes identify bytes;
they do not authenticate the producer.

Call `verify(bytes, TrustedDigest::from_trusted_source(digest))` only with a digest
obtained independently from a trusted producer or host policy. An attacker can
recompute every hash and supply a matching sidecar. Never admit an image using
a digest obtained only from that same untrusted image or sidecar.

Verification checks exact lengths, declarations, reserved fields, every encoded
opcode and operand, register/constant/region types, Boolean bits, region rights,
geometry, and writable aliasing. Reachable control flow receives typed-stack
dataflow checks: underflow, overflow, merge depth/type, and fallthrough bounds.
The verifier rejects unsupported and host-only instructions, including code
outside the reachable entry graph. Unreachable instructions do not receive
reachable-stack facts and cannot become continuation entry points.

Successful verification returns an immutable, owned `VerifiedProgram`. Caller
mutation of the original byte buffer cannot change this program. An image proof
does not authenticate original source text. Reverified raw KIR supplies semantic
IR authority, not original-source authentication.

## CPU semantics

Each lane starts at the verified entry PC, with a zeroed typed register file and
empty stack, unless the host supplies one exact register row per lane. Boolean
input bits must be canonical. The launch must describe an exact one-dimensional
lane count; lane-partitioned regions must agree with that count.

The instruction set includes constants, moves, lane IDs, integer arithmetic,
comparisons, Boolean operations, typed stack operations, branches, loads/stores,
unsigned atomic add, halt, and trap. `I32`/`U32` arithmetic wraps at 32 bits.
Signed division truncates toward zero; remainder has the dividend's sign.
Division by zero and signed minimum divided or remaindered by minus one fault.
Shifts require a count below 32; rotates reduce their count modulo 32. Signed
right shifts extend the sign bit. Faulting operations preserve the destination
and zero flag, and the first fault remains recorded.

Guest memory is owned by the session and split into three physical roles:

| Region class | Access and addressing |
| --- | --- |
| `ReadOnly` | Loads at `base + offset`; stores forbidden |
| `LanePartitioned` | Loads/stores at `base + lane * stride + offset`; offset is below stride |
| `AtomicOnly` | Unsigned atomic add at `base + offset`; ordinary loads/stores forbidden |

Writable descriptors of the same class cannot overlap. Read-only descriptors
may alias. Every access checks its role, declared extent, lane partition, and
physical backing. CPU lanes run in ascending order. Atomic add wraps and does
not return a previous value. This deterministic CPU ordering does not promise
an ordering for the optional device backend.

`outputs()` and `completed_memory()` succeed only after all lanes halt without
fault. `audit_memory()` and JSON observations can expose partial writes after
a fault; these values are diagnostics, not qualified outputs. Guest memory
writes are not rolled back when execution faults.

## Fuel and continuations

A dispatch grants every lane `min(remaining fuel, quantum)` slots. Each slot
consumes one unit of that lane's fuel. A halted or faulted lane spends subsequent
slots as padding without changing registers, flags, PC, or guest memory. Shared
remaining launch fuel decreases by the slot count, not by the lane count;
executed and padding observations sum work across lanes.

The runtime reports `Complete`, `Faulted`, `Yielded`, or `FuelExhausted` after a
dispatch. Faults take precedence over completion, which takes precedence over
fuel exhaustion. Only `Yielded` and `FuelExhausted` issue a continuation.

`Continuation` is an opaque, non-cloneable, single-use host capability. It binds
the issuing live session, program identity, format, profile, generation,
revision, exact fuel, and snapshot hash. Serialized snapshot bytes alone cannot
authorize execution, restore another session, or permit replay. Snapshots cover
control state, registers, and stacks; guest memory remains owned by the same
live session and is not a portable serialized checkpoint.

Resume with `session.resume(ticket, &session.snapshot(), refill)`. The runtime
checks capability identity, unchanged snapshot, reachable PC, typed stack,
canonical control fields, exact checkpoint fuel, checked refill addition, and
host work quotas before dispatch. Failed validation returns the unconsumed
ticket in `ResumeError`; successful resume consumes its revision. `run()` cannot
bypass a pending continuation. There is no persistent or cross-process resume
format in this integration.

Guest fuel and host work quotas are separate. Host work bounds include lane
initialization, dispatch slots, and checkpoint handling; refill does not reset
the cumulative session quota.

| Resource | Maximum |
| --- | ---: |
| Instructions | 4,096 |
| Registers | 64 |
| Stack entries | 64 |
| Constants | 256 |
| Regions | 16 |
| Lanes | 4,096 |
| Workgroup size | 256 |
| Aggregate guest words | 1,048,576 |
| Image bytes | 131,072 |
| Verifier work units | 65,536 |
| Quantum | 65,536 |
| Dispatch work units | 16,777,216 |
| Cumulative session work units | 67,108,864 |

## Source adapters

`source::from_kir` accepts the compiler's immutable `kir::VerifiedProgram` and
checks `LanguageProfile::Legacy` before entry lookup or translation. All eight
experimental profiles are refused, including empty or otherwise scalar-only
functions. The adapter does not retag a certificate to acquire admission.

The supported Legacy function subset has `i32`/`bool` values, scalar constants,
supported integer/Boolean operators, identity casts, branches, loops, returns,
and traps. It permits at most one scalar output and refuses calls, owners,
views, effects outside that instruction subset, wider numbers, and floats.
Control-flow edge arguments use typed push/pop staging so simultaneous phi
copies remain correct, including swaps and loop-carried aliases. Resource
limits still apply after translation. `ProducedImage::source_inputs()` maps
function inputs to registers for library hosts.

`source::from_kernel` separately accepts an existing `CheckedKernel` for a narrow
CPU translation: integer/Boolean values, supported wrap/comparison/select
operations, uniform scalar parameters, and storage indexed directly by the
checked lane index. Writable bindings receive one cell per lane. The adapter
exposes binding roles and typed, lane-uniform input rows. Unsupported kernel
types and operations fail closed. This library adapter does not launch a GPU.

The separate `khan/browser-compiler` crate reuses this exact Legacy/KIR adapter.
It is not compiled into the execution-only Wasm VM. Its browser source profile,
Worker chain, quotas and provenance rules are documented in
[common-vm-wasm.md](common-vm-wasm.md#separate-browser-source-compiler).

## Optional common32 WebGPU VM

### Producer and trusted package

`wgsl::emit(&VerifiedProgram, DispatchForm::{Switch, SelectChain})` returns an
opaque `GpuVmPackage` with `bytes()`, `digest()` and `wgsl()`. The producer checks
every instruction, including unreachable code, against `gpu_legal`. `CALL`,
`RET` and `HOST_IMPORT` are GPU-illegal. The producer consumes only the canonical
verifier's immutable proof; it does not accept an arbitrary unverified image.

The JSON package binds schema/profile/format, exact image bytes and digest,
generated WGSL and digest, dispatch form, reflection, verifier view, reachable
PC stack facts, and canonical limits. It uses package kind
`khan-common32-gpu-vm`, schema version 1 and reflection ABI `common32-gpu-v1`.
The program digest is inserted into the generated shader as eight full-width
u32 words; PCs, fuel, generations and revisions are not narrowed.

`loadGpuVmPackage(packageBytes, {sha256})` from `vm/web/gpu-package.mjs` copies
at most 2,097,152 bytes, checks an independently trusted full-package SHA-256,
and validates exact package fields, reflection, schema identity, opcode
admission and image/WGSL hashes. It returns an opaque package handle with a
copied `snapshot()`. The JS consumer is not another canonical image verifier:
it relies on the trusted producer's verifier view and facts. An attacker who
chooses both package and pin can forge those assertions. A self-supplied digest,
reflection, embedded identity or successful shader compilation is not producer
authentication.

### Dispatch semantics and storage separation

Both generated forms use the same canonical instruction rows and effects.
`switch` selects an opcode case. `select-chain` selects pure arithmetic results
and faults with WGSL `select`, while guarding state changes and memory writes
with the opcode predicate. It is not a claim of branchless or constant-time
execution. Potentially evaluated division operands use a safe nonzero divisor,
and shifts mask speculative counts; the selected operation still reports the
canonical divide/overflow/shift fault and preserves its destination and flags.
Speculative loads clamp addresses within their storage role and lane partition.
One private scratch word per lane follows logical lane memory; host observations
trim those scratch words. Stores and atomics execute only for the selected,
valid operation.

Every lane executes exactly `min(fuel, quantum)` slots per quantum, including
halt/fault padding. There are no data-dependent early loop exits or collectives.
The entry point is `khan_vm`, with workgroup size `[1,1,1]` and dispatch
`[lanes,1,1]`. Host admission requires 1–4,096 lanes, workgroup size 1, exact
matching workgroups and lane partition counts, nonzero generation, and quantum
within both the image and canonical 65,536 ceiling. Granted device limits may
tighten these bounds.

Six physically distinct bindings separate authority:

| Binding | Role | Buffer usage and access |
| --- | --- | --- |
| 0 | Immutable program image | STORAGE only (128), shader read-only |
| 1 | Guest read-only words | STORAGE/COPY_DST (136), shader read-only |
| 2 | Guest lane-partitioned words plus private scratch | STORAGE/COPY_SRC/COPY_DST (140), read/write |
| 3 | Guest atomic-only words | STORAGE/COPY_SRC/COPY_DST (140), atomic access |
| 4 | Private per-lane control | STORAGE/COPY_SRC/COPY_DST (140), read/write |
| 5 | Private launch parameters | UNIFORM/COPY_DST (72), read-only |

The runtime initializes program bytes through `mappedAtCreation`, then unmaps
them. The program has no COPY_DST, COPY_SRC or MAP usage. Guest offsets cannot
address program, launch, control or another lane's partition. Control has 148
u32 words (592 bytes) per lane; launch has 20 words (80 bytes). Empty guest
bindings receive a physical minimum of one word without expanding logical
guest authority. The runtime also owns three persistent readback buffers.
These usage restrictions do not provide secrecy against trusted host JS,
browser, driver or device owner.

### Browser API, continuation and quotas

`createGpuVmSession({vmPackage, runtime, launch, memory, initial})` from
`vm/web/gpu-host.mjs` returns a Promise of a frozen session. `runtime` is an
existing production `GpuRuntime`, or null to create a session-owned runtime.
Launch uses the CPU field names; memory has `read_only`, `lane_partitioned`
and `atomic` u32 arrays, with aggregate logical capacity 1,048,576 words.
Initial rows are null or exactly one typed register row per lane. Boolean
inputs must be canonical. The source compiler Worker does not invoke this API.

Session methods are asynchronous `run()` and
`resume(ticket, refill = 0, snapshot?)`, plus synchronous `snapshot()`,
`observation()`, `inspect()`, `cancel()`, `abandon()` and `dispose()`.
Only one quantum may be pending. Checkpoint and observation reads are forbidden
while work holds leases. The production host uses fixed private-brand runtime
operations and one-use request capabilities, not caller-overridable dispatch
hooks. No raw GPU resource handle escapes the session.

A yielded/fuel-exhausted dispatch issues a single-use, session-owned object
capability. It binds format, profile, program, device/resource generations,
revision, exact fuel, quantum and exact control snapshot. Resume requires the
current object identity and unchanged snapshot; copied, serialized, foreign,
stale or consumed tokens fail. Snapshot bytes alone grant no authority.
Refill addition checks the full u32 range. Failed validation leaves the ticket
unconsumed, although charged host-copy work is not refunded. Guest memory stays
in the live resources; checkpoints are not portable restores.

The shader checks full program and control identity. After queue completion and
error scopes, the host checks readback extent, generations, revision, fuel/slot
accounting, aligned PC, canonical flags/Booleans and verifier stack facts.
`Faulted` takes precedence over `Complete`, then `FuelExhausted`, then `Yielded`.
Only all-lane, no-fault completion exposes outputs. Fault memory is audit state,
not qualified output; writes are not rolled back.

The host reserves work before dispatch, including slots multiplied by lanes,
control upload/readback, mutable guest readbacks, physical scratch/minimum
buffers, copied observations and checkpoints. Read-only guest words remain on
device but repeated observation copies still cost work. Explicit `snapshot()`,
`observation()` and resume checkpoint comparisons also charge the cumulative
quota, even with zero instruction fuel. Dispatch work is at most 16,777,216
units and cumulative session work at most 67,108,864; refills do not reset them.
These are software work quotas, not elapsed-time or process-memory limits.

The shared [`GpuRuntime`](../../web/README.gpu.md) additionally checks granted
binding/buffer/dispatch limits, allocation bytes, resource handles, queued jobs
and cached pipelines. Each VM session reserves six bound buffers plus three
staging buffers, including their peak bytes. Leases persist through queue and
mapping completion. Unknown completion/cleanup quarantines resources and keeps
budgets charged. Device loss or failed dispatch invalidates the session; no
automatic CPU replay or restore occurs. Cancellation can prevent submission,
but cannot preempt submitted GPU work. A session-owned runtime is destroyed on
disposal; a borrowed runtime keeps responsibility for quarantined resources.

### Evidence boundaries

`make vm-gpu` generates native CPU/reference/manual differential packages,
validates emitted WGSL with Naga and runs the Node package suite. The real-device
harness is `vm/web/browser-smoke-gpu-vm.html`, using
`gpu-differential.mjs`; it calls the production WebGPU path without a CPU model
or fallback. A harness result must record its actual artifacts and adapter.
Neither the presence of these checks nor an unexecuted harness proves a pass.

The 2026-10-14 private Chrome 155.0.8059.39 run exercised the production
common32 GPU VM on physical NVIDIA RTX 5090/Blackwell through ANGLE/Vulkan,
with `isFallbackAdapter: false`. Both dispatch forms passed 118 differential
cases and 48 negative cases covering all 49 GPU-legal opcodes. Retained
`gpu-vm-physical-smoke.json` records package identities and observed outputs;
the private recovery directory also retains a viewport screenshot.
The separate source compiler passed an externally enforced offline browser
arithmetic/diagnostic smoke. The older recovered `make check` receipt still
covers pre-wave source only. Device-loss/quarantine qualification, CTS,
cross-browser/device coverage, performance, constant-time behavior,
hardware authentication and full-language qualification remain unproved.
All relevant ADRs remain Proposed; no whole plan task is accepted by this API
documentation.

The P012-T04 production-host qualification (`vm/web/gpu-qualification-run.mjs`,
receipts under `evidence/web/vm-gpu/`, `qualification: "not-qualified"`) ran
both dispatch forms through `createGpuVmSession` in every local engine that
exposes WebGPU, on the 2026-11-14 host. System Chrome, system Edge and
Playwright Chromium 1254 reported an NVIDIA/Blackwell adapter with
`isFallbackAdapter: false` (command-line WebGPU flags, so experimental); system
Chrome with `--use-webgpu-adapter=swiftshader` reported a Google/SwiftShader
fallback adapter and is labelled a software adapter. Each of those four engines
passed 146 rows per run: same-PC and distinct-PC workloads (2 to 4,096 lanes,
including checkpoint-resumed divergent PCs), continuation faults (five distinct
fault codes in one dispatch, a first fault only after one or more resumes,
suppressed stores, a refused run/resume after a fault), under-dispatch and
lane-collision launch shapes refused by the host before device access, raw-device
under-dispatch detected by the host readback predicate, and the 59-case baseline
differential. Raw-device over-dispatch probes are recorded as `observed`
negative controls only; on this host some corrupted guest memory the host
predicate cannot see, which is why the host refuses those shapes up front.
Firefox and Epiphany expose no `navigator.gpu` (recorded `adapter-unavailable`)
and Playwright WebKit cannot launch (missing libraries; unmeasured). A static
check (`gpu-static-check.mjs`) finds no collective, `return`, `break`,
`continue` or `discard` in either generated module's interpreter loop, with
in-memory negative controls. This is not profile qualification, performance,
cross-adapter equivalence or device-loss evidence. `cargo run --example gpu_corpus -- khan/vm/target/gpu-vm` (the `make vm-gpu`
step) also writes the multi-lane qualification corpus to `khan/vm/target/gpu-vm-qual`, which `test-gpu-vm.mjs` reads.

## CLI

Enable `source` to build the separate `common-vm` binary. The source CLI uses
the Legacy compiler path, translates `main`, requires zero function inputs,
and limits source files to 1 MiB. It writes an image and a
`IMAGE.trusted-sha256` sidecar. The digest is trustworthy only while the producer
and transport are trustworthy.

CLI input paths must identify stable, trusted regular files. The CLI checks
metadata size before reading; it does not provide hard bounded reads or regular
file admission against concurrently changed paths, FIFOs or devices. These
operator input requirements are separate from the verified image/runtime bounds
and do not establish process memory or I/O-time isolation.

`build` exclusively creates both output names before writing either file. It
refuses existing images, sidecars, directories, hard links, and symlinks,
including aliases of the source and dangling symlinks. It reports success only
after both files have been fully written and flushed. On failure, Unix rollback
holds each created file open and compares its device/inode with the current
non-symlink path before removing it. Preexisting outputs are never adopted by
the cleanup guard; detected replacement paths are left untouched. Cleanup
failures are reported on stderr. Non-Unix hosts conservatively retain created
files on failure rather than risk deleting a replacement without held-file
identity.

Output directories must be trusted and not concurrently renamed or mutated by
other writers. Unix identity checking and unlinking are separate operations,
not an atomic conditional unlink. The two-file publication is not crash-atomic;
termination or a cleanup failure can leave incomplete new outputs. Existing
outputs must be moved aside explicitly before a new build; there is no overwrite
option. Flush does not promise crash durability.

```sh
cargo build --locked --offline --manifest-path khan/vm/Cargo.toml --features source
khan/vm/target/debug/common-vm build khan/vm/examples/scalar.kh --target vm-cpu -o main.kvm
khan/vm/target/debug/common-vm run main.kvm --trusted-sha256 "$(tr -d '\n' < main.kvm.trusted-sha256)"
```

`run` uses one lane, no guest memory or initial inputs, fuel 4,096, and quantum
64. It resumes yielded execution without refill until completion, fault, or
fuel exhaustion, then prints JSON observations. Successful command execution
is not equivalent to `Complete`; inspect `status` before accepting outputs.
Programs requiring host-provided inputs, guest backing, or another launch
configuration must use the library API. The CLI does not run arbitrary native
instructions or host imports.

The included scalar example returns `5`; its observation must report
`"status":"Complete"` and `"outputs":[5]`.

## Generation and verification

From the repository root:

```sh
python3 khan/vm/generate.py
python3 khan/vm/generate.py --check
make vm
```

`make vm` checks generated drift, Rust formatting, both the compiler-independent
CPU configuration and the full `source,mutations` test suite, and strict
all-target Clippy. To exercise the compiler-independent configuration alone, use:

```sh
cargo test --locked --offline --manifest-path khan/vm/Cargo.toml --no-default-features
```

Tests execute generated image fixtures through the shipped verifier. Mutation
canaries disable individual verification guards through the explicit
`mutations` feature and observe real fixture rejection changes. That feature
does not return executable proofs through the mutation hook.

Differential tests execute generated Python dispatch in child processes and
compare full CPU observations with the independent reference runtime and manual
semantic goldens. The reference consumes a view exported by the Rust verifier;
it is not an independent image verifier or continuation authority. Integration
tests execute the generator, detect stale generated outputs, consume freshly
generated images, execute freshly generated reference dispatch, and exercise
CLI build/run and refusal paths. Source tests also compare CPU execution with
the existing compiler evaluator. No private review log substitutes for these
repository-local executable checks.

## Opcode-table consistency

`schema/instructions.json` is the single declaration of each opcode's operand kinds and types, stack effect, register write,
flag effect, fault classes, GPU legality and control flow. Three independent checks bind the declaration to behaviour:

- `generate.py` refuses a row whose declared effects disagree with its `operation` (`check_rows`): a wrong operand kind or
  type, stack effect, register write, flag effect, fault class, flow, cost class, an operation without declared
  semantics, a duplicate name, an `unsupported` operation marked executable on GPU, and a fault class that no row declares.
  `tests/opcode_table.rs` mutates a scratch copy of the table 14 ways and requires the generator to refuse each, and to
  regenerate the shipped bytes from an unmodified copy.
- `tests/opcode_table.rs` proves the shipped decoder, verifier spec and the generated CPU and reference dispatch agree with
  every one of the 53 rows (and that nothing else decodes), then runs each of the 49 executable opcodes on a real
  `CpuSession` over an edge-value matrix. Each instruction is observed through the authenticated one-shot continuation
  boundaries (state after a flag-setting prefix, then after the instruction), so changed registers, stack depth, zero flag,
  program counter, halt and fault are the instruction's own. The observed effects must equal the declared ones; results
  must equal an oracle written in the test from first principles by opcode name; observed fault classes must equal the
  declared ones; guest memory and lane isolation are checked for loads, stores and atomic adds on every legal region class;
  and 8,160 programs must produce an identical full observation in the independent Python reference
  (`reference_batch.py`). `STACK` is raised only by a runtime guard that the verifier's dataflow makes unreachable for any
  accepted program (`stack_underflow`, `stack_overflow`), so it is checked statically and not observed at run time. The
  four non-executable opcodes (`CALL`, `RET`, `HOST_IMPORT`, `RESERVED_UNIMPLEMENTED`) are refused by the verifier with
  the class their flags declare. A canary test proves the effect checker rejects a wrong declaration in every dimension.
- Generated artifacts are drift-checked end to end: `generate.py --check` is part of `make vm`, and
  `every_generated_artifact_is_drift_checked_and_a_missing_one_is_refused` appends a byte to, and separately deletes, each
  of the 10 files in `generated/` and requires the check to name that file, then requires the regenerated files to equal the
  committed ones byte for byte.
- `opcode_mutation_check.py` applies 13 single behavioural or declaration mutations to a private copy of the crate
  (arithmetic, signedness, overflow and shift guards, flag effect, partition bound, stack depth, atomic add, branch sense,
  trap fault, generated dispatch and verifier spec) and requires `tests/opcode_table.rs` to fail on every one and pass on
  the unmutated copy. Receipt: `khan/evidence/vm/opcode-table-mutations-2026-11-14.json` (13 of 13 killed). The script uses its
  own Cargo target directory: Cargo keys workspace-member artifacts by path relative to the package, so a mutated copy in
  a shared target directory leaves mutated artifacts behind.

## Malformed-image mutation corpus

Beyond the 34 per-class fixtures in `generated/malformed.json`, `tests/malformed_sweep.rs` drives a deterministic corpus
through the shipped verifier `khan_common_vm::verify` (`tests/support/sweep.rs`): every bit of two valid images under three
trust treatments (content digest re-embedded, stale content digest, and the original image's external digest);
every truncation and growth up to and past the image-size ceiling; every word replaced by 35 boundary values; an
opcode-by-operand grid with full-width opcodes (158,184 images); 80,000 small typed control-flow programs that reach the
stack merge, underflow and overflow classes structurally; straight-line programs at, below and above the verifier work
budget for nine stack depths; and 47,912 composed structural edits from fixed PRNG seeds. A separate test locates the
accept/reject boundary of `verifier_work` through the verifier for each depth and requires it to equal the closed form
`sum(1 + depth) <= 65,536`.

The receipt `khan/evidence/vm/malformed-sweep-2026-11-14.json` (`cargo run --example mutation_sweep --features mutations --
<new receipt>`; never overwritten) records 318,117 mutants with zero verifier or CPU panics, only declared rejection classes, no
mutant accepted under the original image's trusted digest (88 edits that changed nothing are not counted as mutants),
every declared class reached by a generated family and not only by its fixture, and every one of the 34 guards detected by
the corpus when removed through the `mutations` feature. The 30,267 unique accepted mutants all execute on the CPU session
(23,330 complete, 132 fault, 6,805 exhaust fuel) and each full observation equals the independent Python reference.

The Wasm build is checked on a 2,425-image subset (`examples/wasm_corpus.rs` writes `target/malformed-wasm-corpus.json` next to
the Wasm corpus with the native verdict of each image: the 37 fixtures, every bit flip of the good image with the content
digest re-embedded, every truncation and boundary words). `node --test khan/vm/web/test-wasm.mjs` creates a session from each
image and requires the same verdict (464 accepted, 1,961 refused with the same class). The one structural difference is
explicit: an image shorter than the 128-byte header never reaches the verifier, because the Wasm admission layer refuses it
first as `wasm_host`, where the native verifier says `image_length`.

The corpus is bounded: it is not exhaustive over images, the full corpus runs on the native library rather than the Wasm build,
and the reference shares the verified view exported by the Rust verifier. P012-T01 stays `in_progress`.
