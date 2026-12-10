# Private common32 CPU Wasm host

`common32-wasm-v1` is a separate private ABI. It does not extend the old scalar or
resource Wasm contracts, claim GPU support, or qualify a browser/device/release.
It compiles the canonical `khan_common_vm` verifier and CPU runtime to
`wasm32-unknown-unknown`. This execution module has no second interpreter, source
parser/compiler, WASI adapter, network/filesystem/DOM import or public JS package.
The separate browser source compiler below is another Wasm artifact, not an
extension of this VM ABI.

## Build and artifact trust

Run from the repository root:

```sh
python3 khan/vm/build_wasm.py
cargo run --manifest-path khan/vm/Cargo.toml --locked --offline --no-default-features --example wasm_corpus -- khan/vm/target/wasm-corpus.json
node --test khan/vm/web/test-wasm.mjs
```

`make vm-wasm` performs this build/corpus/Node execution and strict Wasm-target
Clippy check. A separately observed Chrome 155.0.8059.39 loopback smoke runs four
manual/differential cases through direct and Worker APIs: arithmetic, fuel/resume,
typed memory lanes and division faults. These eight scoped browser observations
do not qualify other browsers, devices, GPU execution or the complete target.

The first command invokes `cargo rustc --locked --offline --release --lib
--no-default-features --features wasm-host --target wasm32-unknown-unknown` with
explicit linker arguments. No `.cargo` or toolchain override is installed.
`source` and `wasm-host` together on Wasm are a compile error. Native builds keep
the original `forbid(unsafe_code)` policy. Only the Wasm export-attribute module
allows the edition-2024 unsafe-attribute lint; its implementation has no unsafe
blocks, raw pointers or direct linear-memory access.

Artifacts, all ignored under `khan/vm/target/`:

- `wasm32-unknown-unknown/release/khan_common_vm.wasm`: actual Cargo module.
- `common32-wasm-v1.json`: build receipt with `abi`, relative `artifact`,
  `module_sha256`, `module_bytes`, `memory_max_pages`, `source_compiler`,
  `required_exports`, `allowed_linker_globals`, and `imports`.
- `wasm-corpus.json`: production native CPU checkpoints and separately stated
  manual expected results, produced by the native example before Node tests.

The host pins `moduleSha256` from an independently trusted build receipt. A
receipt downloaded beside an untrusted module does not establish module trust.
Likewise `trustedBytecodeSha256` must come from an independent trusted admission
decision, not the image's embedded hash or an untrusted image producer's claim.
The wrapper cannot prove provenance of a caller-supplied digest. Digest admission
is meaningful only when the trusted host, not guest input, controls these pins.

Before instantiation the loader hashes its owned module copy, inspects actual
binary imports/exports/function signatures/memory limits/start section, and asks
the engine to compile it. It rejects every import, every unknown export, wrong
function signatures, shared/unbounded/multiple memories, and module start code.
The only allowed non-ABI exports are linker globals `__data_end` and
`__heap_base`. The module must export its one memory internally; the JS API never
returns that memory or the instance, module, export table, pointer, transfer
buffer, revision, snapshot or handle.

Trusted host code includes the wrapper and Worker scripts, their fixed module
URLs, same-origin serving configuration, JS/crypto/WebAssembly built-ins, the
engine, and the external pin decision. This is not a hostile-JavaScript
same-realm sandbox or a defense against a compromised host/engine. The guest
image receives no JS reference and cannot call host capabilities.

## Exact bounds

| Boundary | Limit |
| --- | ---: |
| Module bytes before copy/compile | 16,777,216 |
| Bytecode image bytes | 131,072 |
| Binary admission transfer | 1,048,576 |
| Observation UTF-8 bytes | 1,048,576 |
| Session count per Wasm instance | 1 |
| Pending transfer per instance | 1 |
| Initial register rows / launch lanes | 64 |
| Initial register words per row | 64 |
| Aggregate guest memory words | 16,384 |
| Linear memory maximum pages | 1,024 |
| Linear memory maximum bytes | 67,108,864 |
| Linker stack bytes | 1,048,576 |
| Outstanding Worker requests | 8 |
| Per-request wall deadline, maximum milliseconds | 30,000 |
| Per-request wall deadline, default milliseconds | 10,000 |
| Maximum Worker error message characters | 1,024 |

Canonical verifier instruction/constant/region/register/stack/quantum/fuel,
dispatch-work and cumulative-session-work limits still apply. This host tightens
lane and guest-memory ceilings; it does not change native common32 semantics.
Every admitted request has exact byte extent and typed u32 fields. Memory and
register values are bit-pattern u32 values; the verifier/runtime checks their
declared I32/U32/Bool meaning. Boolean input must be zero or one.

The linker passes `--max-memory=67108864`, `--stack-first` and
`-zstack-size=1048576`. The loader requires the actual memory section to declare
maximum 1,024 pages, with nonzero initial pages no greater than that maximum.
This bounds Wasm linear memory, not engine compilation memory, parent/Worker
process RSS, physical CPU time, or all JS allocation. Worker termination supplies
the host wall-time cancellation boundary. Direct loader calls are synchronous
CPU execution after initialization and have no interruptible wall-time boundary.
Use the Worker API when parent responsiveness or cancellation is required.

## Host API

```js
import { createSession } from './khan/vm/web/loader.mjs';
import { createWorkerSession } from './khan/vm/web/worker-host.mjs';

const options = {
  moduleBytes: new Uint8Array(moduleBytesFromTrustedBuild),
  moduleSha256: pinnedModuleSha256,
  bytecode: new Uint8Array(admittedCommon32Image),
  trustedBytecodeSha256: independentlyPinnedImageSha256,
  launch: {
    lanes: 1, workgroup_size: 1, workgroups: [1, 1, 1],
    quantum: 2, fuel: 1, generation: 7,
  },
  memory: { read_only: [], lane_partitioned: [], atomic: [] },
  initial: null,
};
const session = await createWorkerSession(options, 10_000);
let result = await session.run();
result = await session.resume(result.continuation, 5);
result = await session.resume(result.continuation, 0);
console.log(result.observation.outputs); // [5] for the generated corpus's fuel image
session.dispose();
```

`createSession(options)` returns a Promise of a frozen object with only
`run()`, `resume(continuation, refill = 0)`, `observation()`, and `dispose()`.
These methods are synchronous. `createWorkerSession(options, deadlineMs)` returns
a Promise of a frozen object with asynchronous `run()` and `resume()`, synchronous
`observation()`, and `cancel()`/`dispose()`. Observation returns the last
successfully received immutable observation. There is no transport request for
observation and no new authority is minted by observing.

Initialization copies module/image/config/guest words/initial rows synchronously
before any hash, compile, import or Worker await. Records must have exactly the
documented own data fields, arrays must be dense own data elements, digests must
be lowercase hex, and byte buffers must be ordinary non-shared `Uint8Array`s.
Accessors, sparse arrays, coercible numeric objects and shared byte buffers are
refused. The host must not mutate its own trusted built-ins. Synchronous method
reentry is refused before reading method inputs. Methods never invoke user
callbacks or coerce numeric objects.

`run()` and `resume()` return a deeply frozen
`{ abi: 'common32-wasm-v1', observation, continuation }`. Observation uses the
canonical `CpuSession::observation()` structure, including status, fuel,
executed/padding counts, outputs, memory and lane state. Outputs are null until
all lanes complete without a fault; memory on fault is audit state, not qualified
output. A continuation is a frozen opaque object or null. Only the exact object
returned by that session's current dispatch can authorize the next resume.
Copies, serialized objects, foreign-session tokens, old tokens and repeated runs
are rejected. A failed refill validation preserves the current continuation.

The Rust isolate retains the actual non-Clone `Continuation` and its authenticated
snapshot. The host token cannot create either. Resume uses exactly
`CpuSession::resume`, including issuer/program/generation/revision/fuel/snapshot,
typed checkpoint validation, refill overflow and work quota checks. No snapshot
import or deserialization API exists. Traps dispose the direct instance; caller
may dispose idempotently. Disposed instances cannot be read, started or resumed.

The Worker URL is fixed to `new URL('./worker.mjs', import.meta.url)`; no caller
script URL, eval, dynamic guest import or parent guest execution exists. Node
uses `worker_threads.Worker`; browsers use a module Worker. Initialization and
every operation carry an isolate generation and strictly ordered request ID.
Stale generations/replayed/out-of-order operations are rejected by the Worker;
stale replies never update parent state or create tokens. Queue overflow refuses
the request. Each accepted request has a deadline. Cancellation, disposal,
deadline, worker error/exit or transfer failure terminates the actual Worker and
rejects outstanding work. Cancellation does not refund VM fuel or permit restart
of that isolate. A new explicitly admitted session is required.

## Separate browser source compiler

`khan/browser-compiler` is a private `rlib`/`cdylib` crate. It depends on the real
`khan` frontend and on `khan_common_vm` with `source`, without `wasm-host`.
Its ABI is `khan-source-common32-v1`; the sole accepted browser profile is
`legacy-common32-source-v1`. This profile selects `LanguageProfile::Legacy`,
not one of the eight experimental language profiles and not a full-language
grant. Results explicitly retain `qualification: 'pending'` and
`fullLanguage: false`.

The source chain is:

1. Copy and admit source, selected entry and exact profile.
2. Run `compile_with_profile`, the existing checker and `kir::lower`.
3. Run `source::from_kir` and the canonical common32 verifier.
4. Return an owned image and source/producer/schema/image identities.
5. In the source Worker, instantiate the separately pinned execution-only
   `common32-wasm-v1` module and reverify the image before CPU execution.

The actual source witness is compiled locally. There is no server compiler,
native subprocess, LLVM/PTX tool invocation, dynamic guest JS import, second
parser or GPU execution in this chain.

### Entry subset and bounds

The entry name must occupy 1–256 UTF-8 bytes. Entries accept only scalar `i32`
and `bool` inputs and at most one scalar output. The existing Legacy adapter
supports its integer/Boolean operations, identity casts, branches, loops,
returns and traps. It rejects calls, owners, views, aggregates/buffer entries,
wider integers, floats and unsupported effects. Frontend acceptance alone
does not imply common32 admission. Function input registers and register types
are returned as metadata; the Worker maps exact argument counts into a zeroed
register row. Argument values are u32 bit patterns, including signed i32
representations, with canonical Boolean values 0 or 1.

| Compiler boundary | Maximum |
| --- | ---: |
| Source UTF-8 bytes | 65,536 |
| Entry UTF-8 bytes | 256 |
| JSON request transfer bytes | 400,000 |
| Output JSON bytes | 1,048,576 |
| Diagnostic message UTF-8 bytes | 2,048 |
| Frontend tokens | 8,192 |
| Frontend depth | 32 |
| Frontend steps | 200,000 |
| Frontend functions / locals | 128 / 128 |
| Frontend stack items | 512 |
| Default KIR verifier steps | 8,000,000 |
| Common32 verifier work units | 65,536 |
| Compiler raw module bytes | 67,108,864 |
| Compressed download bytes | 67,108,864 |
| Compiler linear memory pages | 4,096 |
| Compiler linear memory bytes | 268,435,456 |
| Compiler linker stack bytes | 2,097,152 |
| Source Worker concurrent operations | 1 |
| Worker startup / operation deadline milliseconds | 30,000 |
| Default Worker deadline milliseconds | 10,000 |

The 200,000-step frontend limit is not a single combined compiler budget:
KIR verification and common32 verification have their own limits. Common32
image/register/instruction/stack and CPU work limits also apply. The source
Worker runs exactly one lane with workgroup size 1 and no guest memory;
it does not expose the execution VM's broader memory/lanes interface.
Its argument array is bounded to 64 words.

### Artifact manifest, size and provenance

Build the separate artifact with
`python3 khan/browser-compiler/build_wasm.py`. The script requires Rust 1.100.1,
the standalone compiler lockfile, and `cargo rustc --locked --offline`.
It remaps checkout/home paths, inspects the emitted Wasm, rejects unexpected
custom sections and known absolute build paths, and rechecks the source snapshot
after compilation. Allowed custom sections are `producers`, `target_features`
and `name`; this is not an arbitrary secret scanner.

The ignored `browser-compiler/target/khan-source-common32-v1.json` manifest
records the content-addressed module and gzip paths, both byte lengths and
SHA-256 values, compiler producer digest, hashed source snapshot, Rust identity,
actual imports/exports and memory limits, frontend/transfer/output budgets,
capabilities, entry subset and separate VM ABI. Gzip uses deterministic metadata
(`mtime=0`). The producer digest is embedded in the compiler and checked against
`producerSha256`; native development builds instead use
`native-development-unpinned`, which is not an admissible browser producer pin.

The source snapshot covers compiler/Khan/VM Rust, generated Rust and schema,
source host JS/types, the execution loader/contract, named Cargo inputs,
toolchain file and build script. It is a declared producer input set, not
authentication, a hash of every repository file, or proof of reproducibility
across toolchains.

The delivery policy compares **both** raw and gzip bytes against 25 MiB
(26,214,400). If either exceeds that static-asset ceiling, the manifest records
`requires_artifact_worker: true` and
`route: 'private-artifact-worker-r2-required'`; otherwise it records
`private-local-artifact`. These fields do not upload anything or prove external
delivery. `external_delivery_verified` and
`worker_process_peak_memory_qualified` remain false. Use measured current
manifest lengths rather than guessing that the compiler fits static hosting.

Before instantiation, `source-loader.mjs` copies module bytes, verifies the
independently trusted module digest, inspects binary imports/exports/signatures,
bounded nonshared memory and absence of start code, then compiles it. The one
memory must have nonzero initial size and exactly 4,096 maximum pages.
Only the ABI functions, memory and optional linker globals `__data_end` and
`__heap_base` may be exported. No imports are allowed. The wrapper checks
`bc_version()` and all 64 embedded producer identity bytes before source work.

Module/producer/VM pins must come from the trusted host's independent admission
decision. Downloading a manifest beside arbitrary bytes is not authentication.
Within the trusted source Worker, the image pin comes from this admitted compiler,
not a source-supplied sidecar; the independent VM still verifies the image.
Success identities bind compiler module/producer, VM module, source, image,
schema, profile, compiler revision and Worker generation. They describe
provenance under those trust assumptions, not hardware attestation.

### Direct and Worker surfaces

`createSourceCompiler({moduleBytes, moduleSha256, producerSha256})` from
`vm/web/source-loader.mjs` returns a Promise of a frozen object with synchronous
`compile({source, entry, profile})`, `info()` and `dispose()`.
Successful direct compilation returns copied `bytecode: Uint8Array` plus frozen
metadata. Mutating that byte array cannot change compiler state; it is not an
execution proof. Failure returns `ok: false` with code/message/source span.
The direct wrapper exposes no instance, memory, pointer or export table and
refuses reentry. A Wasm runtime trap disposes it. Direct compilation has no
interruptible wall-time boundary.

`createSourceWorker({compiler, vm}, deadlineMs = 10_000)` from
`vm/web/source-worker-host.mjs` returns immediately with `ready`,
`compile(request)`, `run({arguments, fuel, quantum})`,
`resume(ticket, refill = 0)`, `cancel()` and `dispose()`.
`compiler` has the direct loader's three fields; `vm` has
`moduleBytes` and `moduleSha256`. `ready` and operation results are Promises.
The fixed module URL is `./source-worker.mjs`; browsers use a module Worker
and Node uses `worker_threads`. Copied inputs precede awaits. Exact own-data
records, dense argument arrays, valid UTF-16/UTF-8, nonshared byte arrays,
u32 fields and lowercase digest strings are required.

The Worker verifies both artifacts at startup. A new compile disposes any old
execution session and continuation; a failed compile leaves no runnable image.
Run is allowed once per successful compile. The parent receives metadata and
identity, not the compiled image or the internal VM continuation. Resume uses
the current opaque parent ticket and retained canonical Rust continuation.
Copies, replay, cross-session tokens and out-of-order requests fail; rejected
refill validation preserves current authority. Generations and request IDs
bind replies so stale messages cannot mint a ticket.

No operation queue exists: a second operation while one is active is refused.
Startup and each request have deadlines. Cancellation, disposal, timeout,
Worker failure or transfer failure terminates the whole isolate and rejects
outstanding work. A fresh explicitly admitted Worker is required afterward.
The Worker replaces common network constructors/functions with denying
bindings; the compiler and VM have no imports. Fixed host scripts, their module
loads, JS built-ins and browser remain trusted. These controls are not a
hostile same-realm JS sandbox or protection from a compromised engine.

Internal compiler exports are `bc_version()`, `bc_identity_byte(index)`,
`bc_begin(revision, length)`, `bc_write(revision, index, byte)`,
`bc_commit(revision)`, `bc_result_len(revision)`,
`bc_result_byte(revision, index)` and `bc_dispose()`. Arguments/results are i32
bit patterns. Transfers consume monotonically increasing nonzero revisions
below u32MAX, permit one pending transfer and require sequential byte writes.
Failed transfers cannot reuse their revision. Result length outside a live
revision is u32MAX; an out-of-range result/identity byte is 256.
`bc_version()` returns 1; mutating commands return zero on success, one on
refusal, or two on a Rust host borrow/reentry refusal.

### Offline proof and remaining gates

`make browser-compiler` builds the real artifact, runs native/source Node checks
and compiler Clippy. These commands describe available checks, not a new pass.
`vm/web/source-browser-smoke.html` preloads both manifests/modules, initializes
the Worker and sets `sourceSmokeReady`. An external browser harness must then
disable network **before** calling `runSourceSmoke()`, retain request/blocked
network evidence, and record exact module/producer/source/image identities.
The page alone cannot certify offline mode: its result explicitly says
`offlineEvidence: 'external-harness-required'`. Its arithmetic oracle expects
37 for argument 10 and separately checks an unsupported-f32 diagnostic.
Same-origin manifest pins in that development page are not a production
independent-trust bootstrap.

The source wrapper reports initialization/compile/run elapsed times and sampled
Wasm `peakLinearMemoryBytes`. This is a linear-memory high-water observation,
not Worker process peak RSS, JS heap, total compile memory or performance
qualification. The final integrated 2026-10-14 artifact measured 2,942,668 raw
bytes and 658,820 gzip bytes; rebuilding may change these values and the exact producer identity.
Eight Node cases passed, including real nonterminating-Wasm termination.
The private Chrome 155 smoke disabled network through CDP after preload and
disabled the cache. A fresh control fetch failed before source compilation;
actual compilation and separate CPU VM execution then returned the independent
expected value 37 and the unsupported-f32 diagnostic. Retained
`browser-source-offline-final.json` contains network observations and exact
module/producer/source/image identities. This does not establish independent
production pin delivery, process-memory bounds or cross-browser qualification.

## Internal scalar transfer ABI

All numeric arguments/results are Wasm i32 bit patterns. Internal exports:

| Export | Arguments | Result |
| --- | --- | --- |
| `cm_version` | none | 1 |
| `cm_begin` | total admission bytes | status |
| `cm_write` | sequential byte index, byte | status |
| `cm_commit` | none | status |
| `cm_command` | operation, expected revision, refill | status |
| `cm_result_len` | none | UTF-8 result byte count |
| `cm_result_byte` | byte index | byte, or 256 outside result |
| `cm_dispose` | none | none |

Status zero means success; one means refusal. Refusal produces bounded JSON
`{"error":{"class":"...","message":"..."}}`. Successful admission/dispatch
produces `{"revision":N,"resumable":BOOL,"observation":OBJECT}`. Host wrappers
strip the revision and replace resumable status with isolate-owned token identity.
Command operation 1 starts with revision/refill zero; operation 2 resumes using
the current successful-dispatch revision; operation 3 observes with both extra
arguments zero. Revision increments only after successful dispatch. Only one
admission is permitted; disposal permanently invalidates the instance.

Admission is little-endian binary, not source or a serialized session:

| Byte offset | Field |
| --- | --- |
| 0–31 | Independently supplied trusted full-image SHA-256 bytes |
| 32 | Image byte count, u32 |
| 36, 40 | Launch lanes and workgroup size, u32 |
| 44, 48, 52 | Workgroup dimensions, u32 |
| 56, 60, 64 | Quantum, fuel, generation, u32 |
| 68, 72, 76 | Read-only, lane-partitioned, atomic word counts, u32 |
| 80, 84 | Initial row count and column count, u32 |
| 88 onward | Exact image bytes |
| After image | Three guest buffers in declared order, then row-major initial words |

Zero rows/columns means no initial override. Otherwise rows equal launch lanes,
all columns agree, and canonical register shape/type checks apply. Transfer
writes must be sequential; neither indices nor u32 arguments are pointers.

## Qualification and smoke

Node tests require freshly generated Cargo Wasm and native corpus artifacts.
There are no checked-in pretend Wasm fixtures. Tests compare every checkpoint
against production CPU observations and manual arithmetic/control/memory/lanes,
fault and fuel oracles. They include wrong-output canaries, independently pinned
bytecode/module failures, real binary export/import/memory-max mutations, input
copy/accessor/immutability/private-memory checks, raw transfer/revision refusals,
one-shot continuation checks and actual Node Worker cancellation/queue/deadline/
protocol/parent-responsiveness checks.

For a browser harness served from repository root, fetch the three generated
artifacts and select `cases.find(c => c.name === 'fuel')`. Convert its
`options.bytecode` array with `Uint8Array.from`. Add module bytes and the build
receipt's `module_sha256`. Do not pass the entire corpus case as options.

The fuel case's manual dispatch observations are:

| Call | Status | Fuel | Executed | Padding | Outputs |
| --- | --- | ---: | ---: | ---: | --- |
| `run()` | FuelExhausted | 0 | 1 | 0 | null |
| `resume(first.continuation, 5)` | Yielded | 3 | 3 | 0 | null |
| `resume(second.continuation, 0)` | Complete | 1 | 4 | 1 | [5] |

The scalar `add` case completes in one run with outputs `[5]`, executed `4`,
padding `4`, and fuel `0`. Both direct and Worker APIs accept the same options.
A ready-to-run real-browser smoke page is
`/khan/vm/web/browser-smoke.html` on a repository-root loopback HTTP server. It
checks direct and module-Worker arithmetic, fuel, memory/lanes and division fault
observations against the generated native checkpoints and manual goldens. The
page sets `data-smoke="pass"` or `data-smoke="fail"` on the HTML element and emits
one JSON result in `#result`. It has a wall watchdog and disposes Worker sessions.
A real browser/engine smoke must record observed results separately; successful
Node tests do not constitute browser, GPU, device or release qualification.

## Real-engine lifecycle matrix

`khan/vm/web/vm-lifecycle-run.mjs` drives `vm-lifecycle-scenarios.mjs` in every locally installed engine
(`node khan/vm/web/vm-lifecycle-run.mjs --out khan/evidence/web/vm-lifecycle`). A loopback origin serves the page with
`default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; worker-src 'self'` and every module script
(the Worker graph) with `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'none'`. The page loads the
pinned `khan_common_vm.wasm`, creates direct sessions and real module Workers and reports 14 scenarios, each compared with
the native CPU observations recorded in `target/wasm-corpus.json`:

- the artifact is the pinned bytes with no imports and exactly the declared exports, and the loader refuses a changed
  byte, a renamed export, an injected import and a raised memory ceiling;
- all 14 non-`loop` corpus cases through both routes equal the native checkpoints, replayed tickets are refused and
  observations are frozen;
- executed plus padding slots equal what the fuel, quantum and refill rules predict, and one dispatch of the 64-lane `loop`
  case with `fuel = 4294967295` stops at `lanes * quantum = 4194304` executed slots while the parent timer keeps running;
- a ticket is single use, session bound, unforgeable (`structuredClone`, an empty frozen object, `null`) and survives a
  refused refill (`0xffffffff` overflow; `-1`, `1.5`, `NaN`, `2**32`, `'3'`, `null`, an object with `valueOf`);
- the raw Worker protocol refuses a stale generation, an out-of-order id, a replayed id, a second `init` and an unknown
  operation, ignores a wrong ABI and never answers after `dispose`;
- every fault case (`div_zero`, `div_overflow`, `shift_fault`, `bounds`) repeats five times identically, equals the native
  observation, leaves no outputs and mints no ticket;
- cancellation during a dispatch rejects the pending request while the parent stays responsive; the request queue ceiling,
  the 1 ms and over-ceiling deadlines, 25 sequential and 8 concurrent isolates all behave as documented;
- caller mutation after the call and accessor-bearing options cannot reach a session;
- the origin records **no request** between `exec-begin` and `exec-end` while sessions created beforehand run, resume and
  dispose; and a probe Worker served under the same CSP shows that the engine really blocks `fetch` and `eval` there while the
  VM Worker still equals the native observations.

Observed on one Linux host (receipts under `khan/evidence/web/vm-lifecycle/`, `qualification: not-qualified`): Chrome 157.0.8103.78,
Edge 157.0.4341.46, Chrome for Testing 158.0.8127.18, Firefox 160.0, Firefox 159.0 and GNOME Web 50.6 passed 14 of 14 scenarios with
zero requests inside the execution window, zero unexpected requests, and a CSP probe that blocked `fetch` and `eval` in the
Worker in every engine. Playwright WebKit 2370 cannot start (missing shared libraries) and is `unmeasured`. Nothing was run in
Safari, iOS, Android, Windows or macOS, and one run per engine on a loaded host measures nothing about timing, Worker process
memory or CPU time. The matrix does not change the claim above that the Worker is not a hostile same-realm sandbox. P012-T02
stays `in_progress`.

### Worker process memory and CPU time (P012-T02, P013-T05)

`khan/vm/web/vm-resources-run.mjs` (receipts `khan/evidence/web/vm-resources/`, checks `khan/web/test/vm-resources-receipts.test.mjs`) runs 60
module-Worker sessions of the pinned artifact over the native-CPU corpus (create, run, every recorded refill, dispose) and samples the browser's
whole process group at stage markers the page fetches: summed PSS from `/proc/<pid>/smaps_rollup` and CPU time (utime + stime) from
`/proc/<pid>/stat`. The four budgets were committed before any run (`vm-resources-budgets-v1.json`, commit `28a3115`): PSS growth after the cycles
and a 3 s idle at most 128 MiB, at most 400 ms of CPU per session, no Worker alive after the cycles, and all 60 sessions equal to the native session.
Observed: every engine ran all 60 sessions equal to the native session with zero live Workers. Chrome 157, Edge 157, Chrome for Testing 158 and Firefox 159 are
within every budget (PSS growth 14 to 43 MiB, 15 to 21 ms of CPU per session). **System Firefox 160 is over the PSS budget** (207,738 kB growth) while its process count rose from 9 to 12 between
the markers; the miss is retained and the threshold is not changed (a change is a new budgets file). Limits: figures are sums over the process group, since no engine pins a module Worker to its own
process; CPU of a process that exited between markers is not counted; WebKit is not sampled; one shared host that other agents use.

#### Attribution of the system Firefox 160 miss

The v1 figure summed PSS over the whole process group. `vm-resources-run.mjs` now records one row per process (pid, parent, `comm`, role from `/proc/<pid>/cmdline`, PSS,
CPU) at every marker, and `vm-resources-attribution.mjs` splits the change of the group sum into processes present at both markers (per role), processes that appeared and
processes that exited; the parts add up to the group figure by construction and a disagreement is refused. The process that hosted the Workers is the content process
(Chromium renderer; Gecko Web Content or Isolated Web Content) present at every stage whose CPU time in the cycle stage is at least three times that of the next content
process; otherwise the row is unmeasured. `vm-resources-budgets-v2.json` (written after the v1 run and after exploratory per-process runs, which it states) keeps the four v1
budgets unchanged and adds `vm.host_process_pss_growth_kb` with the same 131,072 kB threshold. The v1 receipts, with the miss, stay under `evidence/web/vm-resources/v1-2026-11-14/`.

Controls (`controls/`): with `--mode none` (the same markers and sleeps, **no Worker at all**) system Firefox 160 grows 151,709 to 216,785 kB over the same interval (three of three
runs over the 131,072 kB threshold); 138 to 167 MB of that is the browser parent process and 0 or 41 MB is spare content processes spawned between the markers (the 9 to 12 process count
of the v1 receipt). Playwright Firefox 159 under the same control shrinks by about 3 MB. Workers that run no Khan code (`--mode null-worker`, 600 creations) grow the content process by
1.7 to 2.4 MB. The CPU VM sessions do cost transient memory in the hosting content process, collected lazily: 60 sessions leave +24 to +25 MB at 3 s, 240 sessions +74 MB, and 600 sessions peak at
+154 MB at the end of the cycles and fall to +5.5 to +5.8 MB after a 30 s idle (Playwright Firefox 159: +11 MB), which is the shape of garbage collection and not of a per-session leak. A seeded leak
(`--mode leak-positive`, a touched 4 MiB buffer retained per session, 240 MiB) is reported over budget by the per-process row in Chrome 157, Edge 157, Chrome for Testing 158, Firefox 159
and Firefox 160 (256,053 to 264,448 kB), so the row can see a retained allocation in the hosting process.

Recorded v2 run (budgets v2, all measured engines): the host-process row is within budget everywhere (Chrome 157 14,216 kB, Edge 157 19,490, Chrome for Testing 158 16,389, Firefox 159 26,833,
Firefox 160 26,275). The v1 group-sum row for system Firefox 160 is still over budget (132,843 kB in the v2 run, 207,738 kB in v1); the miss is not removed, it is explained: parent-process growth
that a run without any Worker reproduces. Limits: the host process is identified from CPU time, which is an inference; a single shared Linux host; the cause of the Firefox 160 parent growth in a fresh
headless profile is not investigated; WebKit is not sampled.
