# Local scalar and private-resource WebAssembly execution

Scalar and resource schema 1 programs can also be built as a web-dist directory
(`khan build prog.kh --target wasm32-web --wasm-feature-sets -o prog-dist`): `khan.web.json` plus content-hashed
`mvp`, `simd128` and `threads` modules and loader assets. `loadWebPackage` from the dist's own
`js/loader.<sha256-12>.mjs` resolves every asset through the manifest and an explicit `baseUrl`, verifies size and
digest before use, and selects by executable probes with a deterministic scalar fallback;
`wasm-features.mjs` inspects the module bytes for optional instructions. See the
[web package manifest](../docs/spec/web-package-manifest.md) and [feature sets](../docs/spec/wasm-feature-sets.md).
Node tests `test/wasm-features.test.mjs` read artifacts that `cargo test --test wasm_features` writes under
`target/wasm-tests/features`; `test/web-manifest.test.mjs` builds its own dists with the compiler.

Partial records additionally use the separate schema 4
`partial-records-wasm-0` contract and `buffer-i64-partial-records-v1` resource
mode. The loader prepares a canonical descriptor at context 1, validates the
embedded and sidecar layout/type contract, and admits only the exact transaction
import. Guest descriptor registration and old batch rekey imports reject.
Scalar wrappers remain the public entry surface; owning aggregate helpers stay
internal. Private packages bind this mode through version 5 derived storage
locks. See [partial records](../docs/spec/partial-records.md) and
[packages](../docs/spec/packages.md).

The partial runtime reserves physical token partner namespaces across legacy
and partial modes without changing legacy encoding. Returning/trapping calls
have manual cleanup and zero-resource checks. A forced Worker termination proves
isolate/scheduler removal, not an observed final internal cleanup callback.
Node execution is not browser or hardware qualification.

The standalone data profile additionally supports actual internal Copy records
through [schema2 copy-records-wasm-0](../docs/spec/wasm-copy-records.md). Its
canonical type graph and exact embedded ABI are checked before instantiation;
only supported scalar wrappers are physically exported. The same binding runs
in actual Node Workers. Public aggregate adapters and browser qualification
remain unsupported. The schema1 scalar/resource contract below is unchanged.

The compiler emits real Wasm modules with versioned package metadata. The loader supports the backward-compatible `scalar-wasm-0` profile and the explicit `resource-wasm-0` profile for internal owned `Buffer<i64>` operations. Node's actual Wasm engine executes the resulting functions; no interpreter result is substituted.

```sh
cargo run --manifest-path khan/Cargo.toml -- build khan/examples/square.kh --target wasm32-web -o khan/target/square.wasm
cargo test --manifest-path khan/Cargo.toml --test wasm
node --test --test-isolation=none khan/web/test/*.test.mjs
```

The Cargo test first compiles the actual source fixtures; the Node integration tests use those emitted modules and metadata. The resource fixture runs borrowed calls, ownership moves and returned buffers (`main` prints `10\n4\n4\n`, `ownership` returns `42n`). Repeated lexical/loop cleanup followed by a full 16 MiB allocation checks resource reclamation. Tests cover actual bounds/length traps, poisoning with live resources, callback reentry/failure, shrunken budgets and the same package executing in real Node workers. Hand-built binaries are used separately for rejection tests, not as compiler-codegen evidence.

`instantiatePackage(manifest, ownedBytes, {output})` copies bytes before asynchronous SHA-256 verification, permits only profile-authorized imports, checks actual binary scalar/single-result resource signatures and all host import signatures, hidden and exported memory/table maxima, rejects start sections before instantiation, checks ABI metadata, and exposes immutable call/snapshot/dispose wrappers. The wrapper exposes no raw instance, memory buffer, host table, or host-import API. Declared resource arguments/results have no public JS call path. The manifest provides integrity, not independent publisher authenticity: callers must obtain its digest/trust through the artifact contract.

Both CLI Wasm profiles embed a `khan.abi` custom section in the final hashed module. Its UTF-8 JSON record includes schema version 1, kind `khan-wasm-abi`, ABI/feature profile, memory/resource maxima, and the exact source function map (`export`, `inputs`, `outputs`, `callable`). The section has no module path or digest self-reference. The loader requires one bounded record (at most 1 MiB of JSON payload), rejects duplicates and malformed UTF-8/JSON/schema, and compares profile and all function names/fields semantically before instantiation. Object-field order and module filename may change. Function/resource types and callability cannot be changed only in the sidecar while keeping the module bytes and digest unchanged; real compiler `make`/`size` relabel regressions exercise this boundary directly and in a Node worker.

`resource-wasm-0` requires the embedded record. Legacy hand-generated `scalar-wasm-0` fixtures without a record remain accepted under the existing scalar import/type restrictions. Any present record always binds its profile and semantic map, including resource programs that contain only a borrowed no-op and have no resource host imports to reveal an attempted downgrade. Sidecar memory/resource grants may narrow the embedded maxima and cannot expand them. Host resource budgets enforce narrowed grants directly; linear-memory narrowing also requires the module's actual declared maximum to fit the grant, because the loader does not rewrite Wasm memory declarations. Resource-budget narrowing, compatible memory narrowing, expanded-grant rejection, missing/malformed/duplicate records and exact function matching have local tests.

`i64` arguments require BigInt within signed 64-bit range; i32 requires an integer in range; bool requires boolean; float inputs are explicit numbers. Public calls expose zero or one scalar result. Internal tuple helpers retain the compiler's Clang structure-return convention and remain noncallable; their physical aggregate signatures/layout are not yet specified in package metadata or independently checked by the declaration reader. Their public memory/aggregate ABI is rejected until specified. There are no borrowed JS views, arbitrary host imports, shared memory or WASI in either profile.

`resource-wasm-0` requires explicit positive integer `max_resource_bytes` (at most 16 MiB) and `max_resource_handles` (at most 4096). `scalar-wasm-0` rejects these fields and all resource imports. Function metadata spells the resource type `Buffer<i64>`; any function with a resource input or output must declare `callable: false`. Forged callable resource declarations fail before instantiation, and public `call` rejects internal resource functions without entering Wasm. Scalar entry points can use verified resource helpers internally, including borrowed calls, ownership transfer and returned buffers. The compiler/checker establishes loan and parameter-mode semantics; the physical i64 host binding enforces live owner tokens, bounds and budgets.

The private host binding permits exactly these physical `env` imports:

| Import | Inputs | Output |
| --- | --- | --- |
| `khan_buffer_new` | i64 length | i64 owner token |
| `khan_buffer_move` | i64 owner token | i64 replacement owner token |
| `khan_buffer_len` | i64 owner token | i64 length |
| `khan_buffer_get` | i64 owner token, i64 index | i64 element |
| `khan_buffer_set` | i64 owner token, i64 index, i64 element | none |
| `khan_buffer_drop` | i64 owner token, i32 conditional | none |

New buffers are zero-initialized. Positive signed-i64 tokens encode a private table owner and monotonically increasing generation; move rekeys the same allocation and invalidates the old token without changing its byte/handle budget. Live bytes and handles are bounded independently of Wasm linear memory. Strict drop (`conditional = 0`) rejects dead, moved, foreign and unknown tokens with `R106`. `DropIfLive` (`conditional = 1`) ignores only previously issued dead or moved tokens belonging to the same table. It rejects zero, unknown, foreign and malformed tokens. Generation checks do not require an ever-growing dead-token table. Index checks use the original BigInt before numeric conversion (`R005`); invalid lengths, allocation/heap/handle exhaustion report `R105`. Only fixed host code can access the private table; its exported binding factory is an internal host/testing utility, not a JS resource-handle API.

Entry is reserved before any argument getters/iteration; arguments use dense own indices, and running instances reject reentry/disposal. Defined traps and host-output failures poison the instance. Poisoning and disposal clear retained resources and release the wrapper's instance reference; resource snapshots report aggregate `resource_bytes` and `resource_handles` without exposing tokens or storage. Earlier output is not rolled back, and subsequent calls fail. Invalid call arguments are rejected before execution. Wasm memory has an explicit 16 MiB maximum; the wrapper checks initial/after-call memory size as another boundary. Releasing host references permits garbage collection; it does not establish a process-wide memory quota or confidential memory erasure.

Float print imports use `format-scalars.mjs` to match the local Rust Display contract: shortest round-trip decimal for the value's f32/f64 width, expanded fixed notation, preserved `-0`, and `NaN`, `inf`, `-inf` spellings. F32 selects the first 1–9 digit candidate that round-trips to the same binary32 value. F64 starts with JavaScript's shortest candidate and compares exact binary/decimal rationals to correct equal-distance decimal ties toward greater magnitude, matching the observed Rust oracle. Candidate checks retain IEEE numeric conversion behavior; decimal display tie policy is separate from arithmetic rounding. The fixed-seed test compares 51,359 random/edge bit patterns with an independently executed, std-only Rust `from_bits` Display formatter, including explicit tie regressions. Source tests compile the same float literals through reference, native and Wasm execution, including subnormals and both zero signs. These finite samples support the local contract and do not constitute exhaustive float conformance or a formal formatting proof. The tests require the locally built Khan CLI and rustc/Clang; the Rust oracle formats bits only and does not stand in for Khan execution.

This is trusted local execution, with no instruction-fuel or hard CPU deadline in the direct loader. The existing [Worker scheduler](README.worker.md) loads the same binding and supplies host cancellation/deadlines without new module authority. Resource imports provide no network, filesystem, DOM or GPU capability. Browser deployments must also serve `buffer-runtime.mjs` and `format-scalars.mjs` with the other loader/worker module assets. No browser target is qualified from Node tests; browser CSP/isolation, package authenticity, full cross-target ownership/resource ABI and real-browser conformance remain open plan work. Float text formatting does not imply cross-platform NaN payload or arithmetic conformance.

The bounded declaration reader is not a general Wasm interpreter or complete feature-membership verifier. The maintained WebAssembly engine validates instruction legality. Resource and scalar types both lower to physical i64, so the embedded semantic record binds distinctions that physical signatures alone cannot recover. This prevents metadata-only relabeling of unchanged hashed artifacts; it does not establish ownership correctness for an arbitrary module with an attacker-supplied record and newly computed digest, or authenticate the producer. Imported resource functions also cannot be aliased as public entries. Trusted compiler artifacts and authenticated manifest/digest provenance remain necessary. The compiler emits the selected MVP target; package authenticity and feature qualification require the independent release contract before general distribution.
## Text/Bytes standalone profile

The explicit `text-bytes-experiment-0` source profile uses schema 5,
`text-bytes-wasm-0`, `buffer-i64-octets-partial-records-v2` and
`text-bytes-records-v2`. Use the same strict `instantiatePackage` entry point or
the Node/browser Worker scheduler with an explicit output callback. Owned values
stay behind scalar wrappers; no public resource-token or returned-loan ABI is
granted. See the [Text/Bytes specification](../docs/spec/text-bytes.md) for literal,
ownership, output and quota rules.

Schema 5 validates the full canonical type graph and KPT2 layout, exact physical
import/export declarations and embedded ABI metadata before initializing the
host. Every supported schema preserves declaration-name BOM, requires canonical
exported memory and rejects duplicate embedded JSON keys. Valid original schema
1–4 compiler artifacts keep their bytes and behavior. The host copies payload
bytes, validates Text as strict UTF-8,
preserves NUL/BOM without normalization and distinguishes byte/scalar operations.
KPX2 transactions enforce exact Buffer/Text/Bytes field families, current tokens
and attachments. Allocation failures publish no partial owner; disposal does not
allocate. Work/output limits persist across calls, and terminal traps drain and
poison the instance. Existing schemas 1–4 retain their versioned contracts.

## Explicit standalone lexical views and active sums

Schema 6 is the distinct `lexical-octets-wasm-v1` contract. Select it explicitly:

```sh
khan build main.kh --target wasm32-web \
  --language-profile text-views-experiment-0 \
  --wasm-contract lexical-octets-wasm-v1 -o main.wasm
cargo test --manifest-path khan/Cargo.toml --test lexical_wasm
```

Use `text-views-variants-experiment-0` for generic/nested active owning sums.
The loader and existing Worker scheduler use the same exact contract. Deploy
`lexical-contract.mjs` and `lexical-buffer-runtime.mjs` with their existing octet
dependencies. No package/module/C/JIT/GPU or public borrowed-JS-view grant follows.
Schemas 1–5 retain their bytes, imports, admission rules and behavior.

The full canonical sum/record graph and derived Wasm32 payload layout are bound
in both the embedded record and sidecar. Source sums are not reinterpreted as
schema-5 records. Private payload placeholders grant no runtime sum authority.
Public interfaces remain scalar; an aggregate-returning zero-input `main` uses
a void terminal wrapper that drops only its actual active initialized outputs.
Records containing sums remain fail-closed with `NV003`.

Optional `--wasm-view-heap-bytes`, `--wasm-view-owners`,
`--wasm-view-controls` and `--wasm-view-work` bound payload bytes, owning handles,
active lexical controls and cumulative work. Defaults are 16777216, 4096, 1024
and 262144. Unlike old direct-loader profiles, this contract emits both
instruction and terminator ticks; even instruction-free loops exhaust `R100`
fuel. Work grants are exact, not sidecar-only narrowing.

Borrowed extents retain origin generation, exact family, UTF-8 byte boundaries
and nested parent leases. They do not copy payload bytes or consume owning
handles. Stale/forged/foreign/relabelled tokens, ancestor-first termination and
overlapping origin transfers reject with `R106`. Traps drain controls and owners,
poison the instance and retain earlier output. `snapshot()` adds
`resource_views` and `view_work_remaining`, never tokens or raw storage.
See the [separate contract specification](../docs/spec/native-views.md#separate-standalone-wasm-contract).

The permanent Rust regression emits real CLI artifacts for direct and Node
Worker runs; the Node test also checks production private host helpers.
Node tests do not qualify browser execution or the complete planning tasks.

## Private original-source sharing Wasm

The explicit `shared-ownership-experiment-0` profile has two private,
experimental targets: `wasm32-local-shared-v1` and
`wasm32-atomic-shared-v1`. Both emit schema 8, not a reinterpretation of
schemas 1–7. Original checked source becomes LLVM linked with the real Rust
ownership runtime in one Wasm module. Buffer/Text/Bytes, records, sums,
recursive strong/weak graphs and source-authenticated returned loans remain
internal; JavaScript does not model their ownership or read-copy their payloads.
Local rejects Atomic descriptors anywhere in the checked graph. Atomic uses
actual shared memory and can also execute confined Local graphs.

### Build standalone source

Run the commands below from the repository root with the `khan` CLI available.
The host compiler needs its normal pinned Rust/Cargo dependencies. These targets
also require Python 3, installed `rustup`, `nightly-2026-08-01` with matching
`rust-src` (including `library/Cargo.lock`), offline Cargo dependencies for the
standard-library rebuild, and Wasm-capable `clang`/`wasm-ld` on `PATH`.
The runtime builder resolves the already-installed SDK and rebuilds the whole
matching `std,panic_abort` offline for each mode; it never installs components.
Enabling atomics only on the application is not a substitute for that rebuild.
Runtime build artifacts are cached below `khan/target/shared-wasm-runtime/`.

Save this as `local.kh`:

```khan
fn main()->i64 effects [allocation trap] {
  7 local.shared.new[i64] let owner
  owner local.shared.payload[i64] owner local.shared.drop[i64]
}
```

Save the Atomic counterpart as `atomic.kh`:

```khan
fn main()->i64 effects [allocation trap] {
  7 atomic.shared.new[i64] let owner
  owner atomic.shared.payload[i64] owner atomic.shared.drop[i64]
}
```

```sh
khan build local.kh --language-profile shared-ownership-experiment-0 \
  --target wasm32-local-shared-v1 -o local.wasm
khan build atomic.kh --language-profile shared-ownership-experiment-0 \
  --target wasm32-atomic-shared-v1 --export main=run -o atomic.wasm
```

Each build writes the final module and matching `local.web.json` or
`atomic.web.json` sidecar. Without `--export`, standalone builds select only the
original `main`; the Local example therefore exposes `main`. Explicit selection
uses exactly `--export original=public`, not the reverse. The Atomic example
exposes `run`, backed by source `main`. Repeat the option for multiple entries.
Explicit standalone selections may name original private functions, but never
fabricated helpers or a flattened package source. All selected entries require
scalar inputs and zero or one scalar output; non-scalar or borrowed selections
fail rather than silently disappearing.

### Build a locked source package

Use a private schema-7 `Khan.toml` with shared language profile. For example,
put the following manifest at `workspace/app/Khan.toml`:

```toml
schema_version = 7
name = "app"
version = "0.1.0"
entry = "main"
publish = false
language_profile = "shared-ownership-experiment-0"

[sources]
main = "src/main.kh"

[dependencies]
```

Create `workspace/app/src/main.kh` with `module main;` followed by the Local
source above. Lock, check and build with the same explicit target:

```sh
khan lock workspace/app --workspace workspace \
  --target wasm32-local-shared-v1 -o workspace/local.lock
khan check workspace/app --workspace workspace \
  --target wasm32-local-shared-v1 --locked workspace/local.lock
khan build workspace/app --workspace workspace \
  --target wasm32-local-shared-v1 --locked workspace/local.lock \
  --export main=run -o workspace/local.wasm
```

For Atomic, use the Atomic source in `src/main.kh`, create a new lock with
`--target wasm32-atomic-shared-v1`, and use that target and lock for check/build.
Use distinct `workspace/atomic.lock` and `workspace/atomic.wasm` outputs.
Changing source or target requires a fresh matching lock; Local locks do not
authorize Atomic artifacts.

Package selection without `--export` includes root-public functions and root
`main`, not dependency exports or private root helpers. Explicit
`--export original=public` selects only that same root-public/main surface,
using original root names rather than internal module-mangled names.
Dependency functions can execute through authorized root wrappers.
All selected entries must satisfy the scalar boundary.
Manifest 7, lock 8 and shared semantic format 1 retain their meanings.
The package sidecar's `source_contract_sha256` is the existing composite
semantic contract hash, including source/storage/target binding, not merely a
canonical graph hash.

### Load either artifact

Import the separate loader from `wasm-shared-runtime.mjs`; the legacy
`instantiatePackage` API and its schemas 1–7 remain unchanged. This browser
example loads either the standalone Atomic build or a package build with a
`run` alias. Point `manifestUrl` at the matching sidecar:

```js
import {instantiateSharedPackage} from './wasm-shared-runtime.mjs';
import {parseSharedJson} from './wasm-shared-contract.mjs';

const manifestUrl = new URL('./atomic.web.json', import.meta.url);
const manifestResponse = await fetch(manifestUrl);
if (!manifestResponse.ok) throw new Error('Cannot fetch shared manifest');
const manifest = parseSharedJson(await manifestResponse.text());
const moduleResponse = await fetch(new URL(manifest.module.path, manifestUrl));
if (!moduleResponse.ok) throw new Error('Cannot fetch shared module');
const bytes = new Uint8Array(await moduleResponse.arrayBuffer());
const program = await instantiateSharedPackage(manifest, bytes, {
  output(text) { console.log(text); }, // Synchronous; do not return a Promise.
});
try {
  console.log(await program.call('run', [])); // 7n; use 'main' for Local default.
  console.log(program.snapshot());
} finally {
  await program.dispose();
}
```

Node uses the same loader with sidecar text and module bytes read through
`node:fs/promises`; use Node 24 for the maintained web package.
`i64` inputs/results use in-range BigInt, `i32` uses in-range integers, `bool`
uses boolean, and `f32`/`f64` use numbers. The frozen wrapper exposes only
`call`, `snapshot` and `dispose`. It copies instruction bytes before asynchronous
digest checking, verifies the exact embedded contract and binary declarations,
and keeps the Wasm instance, memory, table, contexts, 24-byte handles, payload
views and addresses private. Snapshots expose status/counters, acknowledged
output and reservation state, not payload storage. Obtain the manifest through
trusted provenance: matching hashes provide integrity, not publisher identity.

Ship `wasm-shared-runtime.mjs`, `wasm-shared-contract.mjs`,
`wasm-shared-engine.mjs`, `wasm-shared-worker.mjs` and `wasm-binary.mjs` with their
transitive relative imports. The binary reader also imports legacy declaration
helpers; deploying only the four shared modules is insufficient. Shipping the
existing top-level `web/*.mjs` module assets together preserves that dependency
graph. Serve module scripts with valid JavaScript MIME types and allow their
relative module/Worker URLs under the deployment's CSP.

### Isolation, output and disposal

Local reserves fixed private 32 MiB memory and needs no cross-origin isolation.
It executes on the caller's isolate; its asynchronous wrapper does not create
source CPU concurrency. Atomic reserves fixed shared 64 MiB memory and runs
source on a dedicated module Worker (`node:worker_threads` in Node).
Browser Atomic execution requires `crossOriginIsolated === true`,
`SharedArrayBuffer`, Wasm atomics/bulk-memory and Workers. Serve from a secure
context with suitable COOP/COEP headers, for example
`Cross-Origin-Opener-Policy: same-origin` and
`Cross-Origin-Embedder-Policy: require-corp`, with compatible subresource policy.
A plain nonisolated page rejects Atomic rather than falling back to Local.
The loader allocates the Atomic Worker's private stack/TLS and calls
`__wasm_init_tls` before source execution; callers never initialize or expose
TLS themselves.

Both targets bind an 8 MiB stack, final module limit of 8 MiB, sidecar limit of
1 MiB and explicit private table maximum of 65,536 entries. The contract binds
step/depth, resource and output quotas. Calls reject concurrent entry, callback
reentry and disposal while executing. An output callback must return
synchronously; thrown errors or Promise/thenable returns produce status 104.
Atomic output waits for the matching synchronous acknowledgement. Previously
acknowledged output survives later failure. Checked source failures can recover
after cleanup; terminal engine/finish traps poison the wrapper.

Always await disposal after the last settled call. Atomic releases its
reservation only after trusted Worker quiescence or observed Node Worker exit.
Abrupt browser termination supplies no exit proof: the loader quarantines the
full 64 MiB reservation instead of declaring it reusable. A disposed snapshot
can therefore still report retained/quarantined memory. These are reservation
accounting rules, not proof of immediate garbage collection or memory erasure.
The legacy Worker scheduler does not grant this new source-sharing authority.

### Maintained real-fixture gate and limits

```sh
make web-shared
# Equivalent SDK-dependent runner:
npm --prefix khan/web run test:shared
# Retain generated original source and artifacts in a new directory:
python3 khan/tools/test_shared_wasm_runtime.py --out /tmp/khan-shared-fixtures
```

This separate gate builds genuine standalone and locked dependency-package
fixtures for both modes, then runs their production Node consumers. Each source
form also selects scalar-only entries without `host-io`; these consumers prove
admission and calls after final linker garbage collection. The required typed
output import stays present even when no selected entry emits output.
The runner does not replace compiler output with synthetic Wasm or install
missing SDK components.
Default `npm test` remains the legacy `test/*.test.mjs` suite; running it alone
does not run this SDK-dependent gate.

Scoped real Node and Chrome execution is not blanket browser/target
qualification, whole-plan/ADR completion or publication authority. These
targets reject other language profiles. Shared source remains refused by
legacy `wasm32-web`, old package schemas, constant evaluation, public C ABI and
foreign linking. Source CPU tasks/channels and general cross-thread source
publication remain closed; a private Atomic Worker is not such a grant.

## Generated scalar JavaScript/TypeScript bindings

`khan/tools/generate_web_bindings.py` turns a schema-1 `scalar-wasm-0` package manifest (`khan build` output) into a typed
consumer API (P009-T03, ADR-K020). It reads two versioned inputs, `web/bindings/abi-schema.json` and
`web/bindings/error-table.json`, and writes `<name>.mjs`, `<name>.d.mts`, `<name>.unsafe.mjs`, `<name>.unsafe.d.mts`,
`<name>.internal.mjs` and a `package.json` whose `exports` map admits only `.` and `./unsafe`.

```sh
python3 khan/tools/generate_web_bindings.py --manifest khan/web/bindings/fixtures/scalar.web.json --name scalar \
  --out khan/web/bindings/generated/scalar [--runtime-import ../../../wasm-runtime.mjs] [--check]
```

The committed `web/bindings/generated/scalar/` is the generator output for the committed compiler artifact in
`web/bindings/fixtures/`; `--check` (also run by `test/bindings.test.mjs` and `tools/test_generate_web_bindings.py`) fails on any drift.

- Types: `i32`/`f32`/`f64` are `number`, `i64` is `bigint` and `bool` is `boolean`. The generated codec rejects a wrong
  type, a non-integer or out-of-range `i32`, an out-of-range `i64` (a `number` is never coerced to `bigint`), an `f32`
  outside its range, a wrong argument count and any `Buffer<i64>`/string/record signature (the generator refuses it).
  Functions whose manifest entry is not callable are omitted and listed in `BINDING_INFO.omitted_functions`.
- `init({bytes, output?, maxOutputBytes?})` is single-flight per (module, configuration): while an instance is pending or live,
  an identical configuration returns the same promise, a different one rejects with code 4100. The module digest, signatures and
  memory ceiling are verified by `instantiatePackage` before any Wasm executes; a rejected load (code 4101) leaves nothing live.
- `dispose()` and `[Symbol.dispose]()` are idempotent, first invalidate the module and then release the runtime; a call or
  dispose while a call is running is rejected with code 4099. `liveHandleCount()` reports modules not yet disposed; a dropped
  module stays counted (no finalizer). After a trap the module is `poisoned` and must be disposed.
- Every failure is a `KhanError` with `{code, kind, message, recoverable, partial_effects, diagnostic, detail}` taken from the
  generated `ERROR_TABLE`. The table has one source, `src/abi_errors.rs`: `web/bindings/error-table.json` is generated from it
  (`KHAN_UPDATE_ERROR_TABLE=1 cargo test --test abi_error_table` rewrites the file, the test fails on any difference) and
  `runtime_diagnostic` in `src/jit_runtime.rs` is a lookup into it, so no layer keeps its own copy; the Python tests compare the
  generated file with the Rust source. The `wasm` row 103 is `R103`: the guest `memset` wrapper of the partial/lexical Wasm
  wrappers (`src/native.rs`) fails when the fill leaves the linear memory or exceeds 1 MiB. The reference evaluator uses the same
  `R103` identifier for an exhausted stack value budget, an unresolved double meaning. Binding rows start at 4096.
  `wasm-runtime.mjs` attaches the numeric `abiCode`, so no code is parsed from
  message text. Results are copied scalars; the public module exposes no `WebAssembly.Memory`, raw export or allocator. They are
  reachable only through `unsafeAccess()` from the `./unsafe` subpath, for a ready module.
- TypeScript: `typescript-pin.json` pins TypeScript 6.0.3 (tarball sha256, lock digest, `lib/tsc.js` digest) installed outside
  the repository; `test/bindings.test.mjs` compiles `bindings/consumer/positive.ts` with `tsc --strict --noEmit` and requires each
  `bindings/consumer/negative/*.ts` to fail with its expected diagnostic. The tests skip the compiler steps when the install root is absent.

Browser execution of the generated binding is recorded by `qualification/run-bindings.mjs` (receipts in
`khan/evidence/web/bindings/`, one per installed engine; Node control in `test/bindings-browser.test.mjs`).

Not covered here: UTF-8 strings and byte spans, opaque handles and resources, records, `Option`/`Result` codecs, memory-growth
view tests and async lifetimes. Those P009-T03 obligations remain open.

## Per-profile pin records and the release-artifact scan

`web/abi/wasm-profile-pins.json` records, for every implemented package profile (`scalar-wasm-0`, `resource-wasm-0`,
`copy-records-wasm-0`, `owning-records-wasm-0`, `partial-records-wasm-0`, `text-bytes-wasm-0`, `lexical-octets-wasm-v1`,
`returned-loans-wasm-v2`) and feature set, plus the two schema-8 shared profiles (`khan-shared-wasm32-checked-local-v1`,
`...-atomic-v1`: pages 512/1024, stack, runtime limit maxima, the output import, the lifecycle exports, the Atomic TLS start
section and the `producers` section that the Rust build emits) and, under `web_dist`, the `khan.web.json` contract (exact key
sets of every section, authority vocabulary, GPU section shape, custom-section allowlist, file roles) and the fixed host-authority
registry of `host-authorities.mjs` (`khan-web-host-v1`: import signatures, authorities, forbidden names). The package profiles
record, for each feature set, the schema/ABI identity, the exact host-import set with signatures, the memory ceiling
(16 MiB, declared maximum equal to the manifest's `max_memory_bytes`), the fixed exports besides the manifest functions, the
custom-section allowlist, the lifecycle states and the SHA-256 of `web/bindings/error-table.json`, plus the LLVM pin
(`khan/bootstrap/pins.json`) and the exception-lowering decision. `web/abi/derive-profile-pins.mjs --khan <khan> --write`
derives it, and the generated block in `wasm-binary.mjs`, from artifacts of the production compiler built from
`web/abi/profile-catalog.json`; `test/wasm-release-scan.test.mjs` fails when a compiler change alters any pinned fact.
Scalar and resource artifacts still export the wasm-ld linker symbols (`__data_end`, `__dso_handle`, `__heap_end`, ...); the pin
lists them as emitted, not as endorsed. Shared artifacts come from `python3 khan/tools/test_shared_wasm_runtime.py --out <dir>`;
`derive-profile-pins.mjs --shared <dir>` (or `KHAN_SHARED_FIXTURES`) derives their records and the tests that need the artifacts
skip with that reason when the variable is unset; without `--shared` the committed shared records are kept.

`scanReleaseArtifact` (`wasm-binary.mjs`, run by `instantiatePackage` after the legacy declaration check and before compilation)
and `release_scan` (`src/wasm_features.rs`) apply the same rules and codes: `F020` export list or unpinned profile (declared
functions must be exported as functions, every other export must be pinned with its kind, no duplicates), `F021` private
debug/linking section (`.debug_*`, `reloc.*`, `linking`, `sourceMappingURL`, `external_debug_info`, `build_id`), `F022` absolute
host path in a custom section or an import/export name (and any caller-supplied build-host string anywhere in the module), `F023`
memory (one memory, declared maximum equal to the ceiling, shared and imported only for `threads`), `F024` import (only pinned
`env` functions with the pinned signature; `env.memory` for `threads`), `F025` custom section outside the allowlist, `F026` start
section. The Rust scan adds `F027` (a `khan_fail` code that is not a non-`binding` row of the error table, or is not an immediate
constant) and the feature-set instruction scan. `release: true` (the build-time gate) also requires the pinned memory and fixed
exports; the loader runs without it so hand-assembled scalar modules remain loadable.

`web/abi/release-mutants.mjs` mutates every catalog artifact once per defect class (380 cases for the JavaScript scan, plus a Rust-only F027 class; 518 with the shared artifacts);
both scans must reject each mutant with its class code and accept the unmodified artifacts. `cargo test --test wasm_release_scan`
runs the Rust side on the same corpus (add `KHAN_SHARED_FIXTURES` to include the four shared artifacts). `khan build
--target wasm32-web` runs `release_scan` with `release: true` on every artifact before it writes anything (the `F02x` refusal,
with the work and output directories as build-host paths), `write_web_dist` runs it again on each module and checks the produced
manifest against the web-dist pins (`WD020`); `cargo test --test wasm_release_cli` drives both through a `clang` shim that injects
one defect into the real linker output. Release scans of shared artifacts found two build-host leaks: the Rust runtime embedded
absolute toolchain, source-checkout and cargo paths (now remapped by `tools/build_shared_wasm_runtime.py`), and a standalone
shared build records its source path as given on the command line in the contract (bound by `spec_shared_ownership`, so the
scan masks those names; build with a relative path to avoid the leak).
