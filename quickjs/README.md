# Private QuickJS native Khan embedding

This is a genuine C embedding of Bellard QuickJS. It links the engine directly,
then calls actual Khan compiler-generated scalar C exports through generated C
wrappers. It does not invoke `qjs` as an execution subprocess. It does not provide
WebAssembly, WebGPU, browser compatibility, profile qualification, publication
permission, or design acceptance.

## Exact engine and license inputs

- Official Bellard QuickJS **2026-06-04**, matching the previously observed
  executable version. The executable itself is not an embedding dependency.
- Official archive: <https://bellard.org/quickjs/quickjs-2026-06-04.tar.xz>.
- Vendored archive: `quickjs-2026-06-04.tar.xz`.
- SHA-256: `b376e839b322978313d929fd20663b11ba58b75df5a46c126dd19ea2fa70ad2a`.
- `quickjs.c` from that archive defines **`BC_VERSION 5`**. The build checks both
  that exact declaration and the archive's `VERSION` input.
- `LICENSE.quickjs` copies the pinned archive's MIT license verbatim, including
  Fabrice Bellard and Charlie Gordon copyright notices. The build checks equality
  with the archive license and records its digest.
- Only `quickjs.c`, `dtoa.c`, `libregexp.c`, `libunicode.c`, and `cutils.c` are linked.
  `quickjs-libc.c`, `qjs.c`, and `qjsc.c` are not linked.

The source archive is an input, not an installation or publication. No network
fetch occurs during the build. Upstream APIs are documented at
<https://bellard.org/quickjs/quickjs.html>.

## Reproducible private build and consumer commands

Run from the compiler repository root. Use a fresh output directory. This build
requires the real Khan executable, Clang, Rust, Python 3.11+, and POSIX process
resource limits. Build the compiler through its normal integrated owner check,
then run:

```sh
python3 khan/quickjs/build.py \
  --khan khan/target/debug/khan \
  --out /tmp/khan-quickjs-native-build
/tmp/khan-quickjs-native-build/khan-qjs khan/quickjs/example.js
python3 khan/quickjs/run_suite.py \
  --build /tmp/khan-quickjs-native-build \
  --receipt /tmp/khan-quickjs-native-receipt.json
```

If the owner uses a release compiler, supply its actual path through `--khan`.
The build invokes `khan build --emit c-header` and `--emit c-llvm` with identical
explicit export selections. It generates direct typed calls, compiles the real
LLVM library, links the existing `khan/runtime/native.rs` runtime, and links the
pinned QuickJS engine into `khan-qjs` and a separate native C consumer.

The build snapshots at most 1 MiB of native Khan source, the compiler executable,
bridge/generator/license/manifest inputs, and runtime Rust sources before use.
Only those file snapshots feed compilation. Tools resolve once and record their
executable hashes and versions before execution. Before publishing a manifest,
the build rechecks original inputs, frozen inputs, generated/linked artifacts,
and tool identities. An input revision change fails without a sealed manifest.

The example's independent expected JSON is:

```json
{"label":"native Khan scalar map","squares":["81","0","49"],"mixed":["-2147483648","9223372036854775807","1.25","-2.5","true"],"boolean":false}
```

Custom pure-scalar source can be built with explicit grants:

```sh
python3 khan/quickjs/build.py \
  --khan khan/target/debug/khan \
  --source /private/application.kh \
  --export square=api_application_square \
  --out /tmp/khan-quickjs-application
```

`consumer` and `run_suite.py` exercise the default `scalar.kh` interface. Custom
applications supply their own scripts rather than pretending the default fixture
names exist. The build manifest seals exact source, compiler binary, engine,
bridge inputs, generated header/LLVM/adapter, tool versions, and executables.
No acceptance result is recorded until the owner runs the consumer commands.

## Source-only and default-deny authority contract

`host.h` exposes UTF-8 **source** ingestion only. No public bytecode ingestion,
`JS_ReadObject`, `JS_EvalFunction`, dynamic native symbol lookup, or module loader
exists in the host. `--bytecode` fails explicitly. Non-NUL bounded UTF-8 source is
mandatory. Even a version-matching bytecode object is not an admitted input.
The C consumer and `stress.c` construct real upstream bytecode objects using
`JS_WriteObject` solely to test rejection at the shipped source ingestion API.
`kq_create` itself calls `JS_WriteObject` once on a trivial script, only to check
that the linked engine writes the leading version byte pinned by
`KQ_PINNED_BC_VERSION` (5, equal to `BC_VERSION` in the pinned archive); a host
linked against any other engine returns `NULL`. Nothing is ever deserialized.

Raw contexts install ordinary base objects, source compilation, JSON, and
Promises. They do not install Date, host timers, module loading, filesystem,
network, process, randomness, Wasm, or GPU authorities. `Math.random` is disabled.
`--bare` uses the same core initialization without installing `khan`. The negative
consumer checks missing globals instead of assuming browser APIs.

The native admission check permits direct calls to compiler-defined functions,
`khan_fail`, and three exact scalar LLVM intrinsics. It rejects native I/O,
buffer/resource runtime calls, foreign imports, indirect calls, and unknown calls
before linking or execution. The CLI uses the Legacy language profile. This is
not an adapter for the unstable native aggregate/resource ABI.

These authority rules do not claim an engine exploit sandbox or confidentiality.
Source, values, and host state remain visible to the trusted embedding process.

## Consumer API and ownership

- `khan.functions.<explicit C symbol>(...scalars)` calls the real native export.
  `i64` requires exact signed-range BigInt; `i32` requires exact signed-range
  Number; booleans require Boolean; floats require finite representable Number.
  Results are a scalar, `undefined`, or a copied scalar-tuple Array. Nonfinite
  native float results fail at the bridge boundary.
  Export symbols require the `api_` prefix followed by an ASCII letter and
  letters/digits/underscores. Public native definitions must exactly match
  selected exports; generic C aliases cannot replace watchdog or OS-limit calls.
- `khan.open(label, bigintArray)` copies UTF-8 label and signed-i64 values into
  host-owned storage charged to the QuickJS allocator. It returns an opaque
  instance/slot/generation token string, not a native pointer or credential.
- `khan.label(token)` and `khan.values(token)` return fresh copies. Mutating a
  returned Array cannot mutate host storage.
  Output elements are own data properties, so inherited Array setters cannot
  dispose storage during copying or swallow native map/tuple outputs.
- `khan.map(token, symbol)` calls the selected real `i64 -> i64` native export
  for each copied element. It returns a new BigInt Array without changing input.
- `khan.mapAsync(token, symbol)` returns a Promise and queues an engine-owned job.
  The job retains copied token/name values and checks the resource generation
  again before reading. Disposal before execution rejects the Promise.
- `khan.dispose(token)` frees owned label and values. Repeating disposal of the
  same current-generation token is safe. Reused slots invalidate old tokens.
  Cross-instance tokens fail. Only the canonical `kq:<owner>:<slot>:<generation>`
  spelling is accepted: no sign, whitespace, leading zero, overflow or trailing
  text. The token format is not a security-secret format.

Arrays and strings are **host-owned bridge resources**, not nominal Khan values
or an invented native Khan aggregate ABI. The actual computation always calls
compiler-generated Khan exports. Reentrant array getters cannot overwrite slots
or evade total admission budgets: admission checks again after copying values.

The C API returns copied UTF-8 string completions and copied exception text.
Labels and copied completion/exception text require Unicode-scalar UTF-8.
Embedded NULs remain supported. Escaped lone surrogates are rejected, not
silently replaced or returned as invalid UTF-8 bytes.
Scripts serialize their result explicitly; BigInts can use `map(String)`.
Call `kq_result_free` for each copied result and `kq_destroy` once per host.
`kq_destroy(NULL)` is safe. No raw engine values escape through this public API.

## Bounds, cancellation, traps, and shutdown

`manifest.json` declares exact limits. Defaults: 32 MiB engine heap, 512 KiB engine
stack, 1 MiB source/result, 4096 callbacks/jobs per evaluation, 32 live resources,
4096 total i64 elements, 64 KiB total UTF-8 labels, and eight callback nesting levels.
Limits can be lowered, never raised above this profile. Promise jobs drain before
returning; a pending Promise with no runnable job fails rather than waiting on
nonexistent timers. Unhandled rejection tracking is separately bounded.

The host **must run in a dedicated POSIX process**. It reserves `SIGALRM` and
`ITIMER_REAL`, applies a 512 MiB process address-space bound, 8 MiB native stack,
30-second cumulative CPU limit, and disables core dumps. Only one evaluation may
run at a time across all hosts in that process. Engine access stays on one thread;
only `kq_cancel` may run on another thread. Join a cancellation thread before
freeing its host.

A monotonic deadline and QuickJS interrupt handler bound engine execution. A
hard OS timer bounds each callback to 250 ms and an evaluation to two seconds.
The native callback bound includes conversion and output construction. Timer
expiry calls async-signal-safe `_exit(124)`. The operating system releases process
memory and resources; no cleanup JavaScript or unsafe longjmp recovery executes.
Watchdog setup failure is a terminal host failure, not an unbounded fallback.

QuickJS cannot safely preempt an arbitrary native Khan function. `kq_cancel` is
sticky and stops engine/job work; a running native callback either returns before
its deadline or the watchdog terminates the dedicated process. **Khan traps keep
the existing runtime's diagnostic and terminate the process. They are not
catchable JavaScript exceptions.** The native division-by-zero and infinite-loop
consumer cases run in separate processes and assert these terminal outcomes.

Normal shutdown cancels the host, discards queued jobs, releases every owned
resource, and destroys context/runtime. No JavaScript finalizer runs. A job-budget
failure or early exception leaving pending jobs poisons the host; destroy it rather
than reusing abandoned jobs. Stale handles remain invalid. The owner must treat
terminal process outcomes as failed/disposed sessions, never resume their handles.

## Acceptance scope

The supplied native consumer checks independently expected scalar values, tuple
packing, exact scalar bounds, UTF-8/NUL string copies, array independence, real
native maps, Promise completion, disposal races, stale/reused/cross-instance
handles, upstream-produced bytecode rejection, shutdown without explicit disposal,
and cancellation during execution. The separate process suite covers bare-engine
missing authorities, import denial, budgets, recursion, native traps, watchdogs,
unhandled errors, pending Promises, source bounds, malformed input, inherited
Array setter disposal attempts, lone surrogates, native export-name collisions,
and a real build whose source changes while Clang consumes its frozen snapshot.

These files supply executable acceptance work. They do not claim any plan task is
closed, accept ADR-K027, or qualify a profile; a receipt only says what one run
observed.

## Release evidence

One command reproduces the whole embedding-profile evidence set. It builds the
pinned engine and bridge with `build.py`, runs `run_suite.py`, and then measures
the bare-engine negative (the same probe script run against an unrestricted
`JS_NewContext` engine, a `quickjs-libc.c` engine as a positive control, `--bare`,
and the profile), the pinned `BC_VERSION` including mutated copies, strings,
arrays, async, disposal and handle boundary stress, bytecode refusal, and an
AddressSanitizer/UBSan/LeakSanitizer pass:

```sh
python3 khan/quickjs/evidence.py --khan khan/target/debug/khan \
  --receipt khan/evidence/quickjs/<new-receipt>.json
```

The receipt records every case with expected and observed values, file hashes,
toolchain versions and what stayed unmeasured. Receipts are never overwritten;
a differing case is kept as failing evidence. `khan/evidence/quickjs/` holds the
receipts that were actually run. The sanitizer build replaces only the
`RLIMIT_AS` call (`sanitizer_shim.c`, linked with `--wrap=setrlimit`) because
that bound cannot coexist with AddressSanitizer; the shipped build keeps it.
