# Khan implementation status

Detailed implementation status of the experimental Khan toolchain, kept from the pre-split project README. The short overview is in [README.md](../README.md); every claim here is scoped to local experiments, not release qualification.

A Rust implementation with maintained content hashing and platform filesystem bindings of experimental scalar, synchronous buffer, nominal record and owned Text/Bytes profiles. Whole and partial owning records execute locally; separate source/reference profiles add active variants and lexical Text/Bytes views. The full native/GPU/browser language plans remain active; this is local implementation evidence, not release qualification.

```sh
cargo test
cargo run -- check examples/square.kh
cargo run -- run examples/square.kh
cargo run -- build examples/square.kh --experimental-llvm -o target/square
target/square
```

Named functions, stack words, lexical immutable bindings, branches, stack-carried loops, direct/recursive calls, i32/i64/bool/f32/f64, checked casts, stack diagnostics and deterministic compile budgets are implemented. See [grammar](spec/grammar.md) and [scalar semantics](spec/scalar-semantics.md). A synchronous `Buffer<i64>` extension implements `in`, `inout`, `take`, checked indexing and cleanup across reference, LLVM/native and resource-Wasm paths; see [resources](spec/resources.md). A separate [elementwise GPU profile](spec/gpu.md) generates WGSL/reflection through an explicit target-legal parser; the same sealed elementwise IR also lowers to [experimental native PTX](spec/nvptx.md). Full resource/aggregate/higher-order generics, tensors, collectives and broader native GPU syntax remain unsupported.

Reference execution has step, call, combined control-frame, stack and output budgets. Combined function/block frames have an independent hard safety ceiling of128, even if a caller increases its call-depth budget. I/O that happened before a trap is not rolled back. Native binaries are trusted local AOT experiments; they do not inherit the reference runner's instruction or call budgets.

Verified [typed KIR](spec/kir.md) is the input to actual LLVM SSA emission with guarded signed division/remainder, shifts and casts and without unwarranted overflow/fast-math assumptions. LLVM verifies and Clang links tests with the Rust scalar/resource runtime. This is an explicit LLVM23.1.7 experiment. The [MLIR renderer and driver](spec/mlir.md) execute a real scalar program through private distribution-built and source-built MLIR22.1.8 and MLIR23.1.7 SDKs. Native C++ MLIR, pure Rust MLIR/LLVM C API and subprocess-tool comparison arms consume the same input and each execute expected output 288. Default PATH still lacks those tools and fails explicitly; `--experimental-llvm` selects the direct LLVM path. These scoped results do not select the bootstrap architecture or qualify the backend. Output installation protects sources and hard-link aliases.

`CheckedProgram` cannot be created or mutated by external safe Rust callers. Public immutable getters expose inspection; consuming it into an editable AST discards the witness and requires checking again.

Publication is disabled in Cargo metadata; CLI publication/deployment commands refuse. Everything remains in the current local branch. Experimental scalar/resource Wasm has actual-engine tests and an explicit [binding contract](../web/README.wasm.md). The ownership verifier checks source-level buffer contracts. [Compiled buffer operations](spec/buffer-backends.md) use opaque generation-checked tokens and verified cleanup. The [browser GPU runtime](../web/README.gpu.md) has scoped physical execution evidence, not public resource ABI qualification. The [worker scheduler](../web/README.worker.md) runs actual compiled Wasm in Node workers with bounded admission and explicit terminal outcomes; complete browser qualification remains open.

[Local tooling](spec/tooling.md) includes private package creation, token-preserving formatting, source/doc example tests and typed IR inspection. Full native GPU adapters/tensor backends, aggregate/callback FFI, complete ORC/MLIR/incremental qualification, general resource/aggregate support, full standard library/editor tooling and release qualification remain explicit plan work.

The separate [pure leaf ORC experiment](spec/jit-leaf.md) accepts checked
standalone, finite `() -> i64` functions through the locally pinned LLVM library.
Retained handles keep their original native code alive. It rejects package
inputs, calls, control flow, resources, I/O and traps. The broader
[checked native JIT](spec/checked-jit.md) is a separate explicit execution
lane; it does not widen this leaf API. Persistent resources, controlled
incremental compilation and the required actual MLIR pipeline remain open.

[Constant evaluation](spec/constant-evaluation.md) runs scalar entrypoints through the production reference evaluator after bounded transitive purity analysis. It rejects output even in untaken branches, allows bounded internal synchronous buffers, and preserves arithmetic and quota diagnostics. `khan const ...` exposes this local experiment. The separate [macro pre-pass](spec/macros.md) reuses that evaluator, with declared pinned inputs, hygienic token expansion, immutable derivation bundles, bounded caching and an explicitly pinned isolated worker. It does not approve the macro design or privileged-generator workflow.

[C exports](spec/c-abi.md) generate explicitly selected scalar wrappers and matching C11/C++ headers, with defined bool conversion and pointer outputs for multiple results. Actual C/C++ callers link and execute; this is an experimental target-specific contract, with imports/callbacks/records and public resources still open.

The GPU compiler produces checked elementwise IR, guarded WGSL, uniform/storage reflection and optional private source maps. Naga 31.0.1 validates emitted fixtures, and an actual Node host independently verifies packed bytes. The GPU adapter consumes bound compiler packages through typed handles, persistent leases, private fault/readback resources and exact1D dispatch. Private Chrome155/RTX5090 runs exercised the elementwise baseline and both common32 GPU VM dispatch forms. Numeric range assumptions remain explicit preconditions, not a proved general GPU trap contract.

The separate [AMDGPU artifact compiler](spec/gpu.md#experimental-amdgpuhsa-code-object-compiler)
consumes the same checked elementwise IR and uses real LLVM/LLD tools to produce
HSA code objects for explicitly selected `gfx900`, `gfx1030` and `gfx1100`.
`build --target amdgpu --gpu-arch <target>` produces new private `.hsaco`,
reflection and hash/tool receipts. `AmdCodeObjectPackage` groups sealed images
under one checked source/contract and selects exact targets without compilation
or cross-family fallback. The explicit HIP adapter loads sealed artifacts/packages
and implements typed resources, jobs, leases and fail-closed cleanup.
No physical AMD dispatch, device-library math or hardware qualification is claimed.

The [native CUDA route](spec/cuda.md) also produces sealed cubins through
pinned ptxas12.9.86, including base `sm_120`, and selects compatible images
without PTX fallback. Actual RTX5090 integer/f32 smoke passed with
`CUDA_DISABLE_PTX_JIT=1`; this remains a narrow, unqualified experiment.
The [browser source compiler](spec/common-vm-wasm.md#separate-browser-source-compiler)
uses its own bounded Wasm module and Worker, then a separately verified CPU VM.
An externally network-disabled Chrome run compiled new source and returned 37.
The [QuickJS embedding](../quickjs/README.md) calls actual compiler-generated scalar
C exports and exposes owned host resources under a dedicated process boundary.


The [frozen production conformance corpus](../conformance/README.md) executes static checking, reference, native and Node-Wasm paths with exact outputs/diagnostics. It preserves earlier failures and never turns passing subset results into release qualification. Floating prints now match the local reference across those paths, including signed zero, fixed decimal notation and observed shortest-decimal ties.

[Unsafe C imports](spec/c-imports.md) use explicit `extern c fn` declarations and `unsafe.call`. Native LLVM executables can link snapshotted standalone C units with repeated `--link-c` options; the actual C compiler checks each implementation against a forced generated header. Reference/constant/MLIR/browser paths reject foreign effects before execution. This is scalar interoperability, with richer foreign ownership/callback contracts still open.

[Evidence admission](spec/evidence.md) binds a partial immutable test registry to all144 current criteria, exact source/tool/test identities, raw execution and failure canaries. Local contribution admission never marks a full criterion, hardware profile or release qualified.

The [ground type context](spec/type-context.md) validates bounded nominal
descriptor graphs and derives capabilities. The current compiler integrates its
context into sealed KIR and resource verification. Explicit
[nominal Copy records](spec/data-types.md) now execute through the reference
and native LLVM routes, including inferred rows, generic record constructors,
nested/phantom applications and universal Copy word specialization.
Authorized module graphs import public nominal types while preserving private
fields and original defining-source identity; private schema-v4 package manifests bind
the Data profile, `data-modules-1` semantic contract and target ABI in their locks.
Constructor declarations and symbolic operations remain source-only; actual
specialization interns ground descriptors before ordinary checking and KIR.
The [schema2 Wasm route](spec/wasm-copy-records.md) executes the same internal
records through the production Node loader and Worker with scalar-only public
wrappers and independently checked canonical descriptors.
[Whole owning records](spec/owning-records.md) transfer Buffer-backed fields
and support scoped loans. [Partial records](spec/partial-records.md) add
field extraction, initialization, replacement, disjoint sibling projections and
correlated presence guards. Those operations execute in the reference runner,
experimental native LLVM route and schema 4 Wasm loader/Worker. Prepared partial
packages use a derived lock v5 contract; older Copy/whole-owning lock bytes and
Wasm schemas retain their meanings. Broader variant operations, general ownership
binders, public aggregate adapters and complete target qualification remain
required language work. The separate [Text/Bytes profile](spec/text-bytes.md)
now executes owned UTF-8 and arbitrary bytes through the canonical reference
pipeline, with explicit copies, checked scalar/byte access, consuming conversion
and record/generic/module ownership. The explicit native LLVM route also uses a
separate typed v2 storage contract. Wasm uses schema 5 and a typed host/Worker
contract; private Text packages use manifest 5 and prepared lock 6 with exact
source, storage, target and budget binding. Public adapters and full target
qualification remain open; old Data source names keep their original meanings.

The separate [active-variant profiles](spec/active-variants.md) execute
exhaustive consuming matches, unknown-case inputs/constructor results and genuine
case-changing owning loops in the reference runtime. The combined
`text-variants-experiment-0` profile composes Text/Bytes and Buffer-backed payloads
with partial record repair. Bounded generic Copy constructors and matches support
unknown nested owning sums. The separate `text-views-variants-experiment-0`
profile adds [lexical immutable Text/Bytes views](spec/text-views.md) to that
source/reference subset. The separate [native view contract](spec/native-views.md),
selected with `--native-contract lexical-octets-native-v1`, admits standalone
view-profile native LLVM builds, including bounded generic/nested active sums.
Default native/Wasm/C/JIT/package artifact authority stays closed for these
profiles; the view/variant composition also has no module authority.
The separately selected [lexical Wasm contract](../web/README.wasm.md#explicit-standalone-lexical-views-and-active-sums)
uses schema 6 and `--wasm-contract lexical-octets-wasm-v1` for standalone view
profiles. It binds the canonical sum graph and Wasm32 payload layout, preserves
nested origin leases, and emits instruction/terminator fuel. Existing schema
1–5 loaders and default view routes retain their original authority; this path
does not enable packages, modules, C, JIT or public borrowed JavaScript views.
Generic affine binders, records containing unknown nested sums, borrowed active
refinement, broader variant operations and independently versioned target storage
remain open.

The private [shared ownership profile](spec/shared-ownership.md#18-private-executable-source-sharing),
`shared-ownership-experiment-0`, connects original source to real reference
execution, experimental standalone LLVM/MLIR execution and recoverable checked
ORC execution on x86-64 Linux. External ORC entries remain scalar-only.
Both Local/Atomic strong and weak families support actual guarded
upgrade/unwrap outcomes, owned scalar/Text/Bytes/Buffer/record/variant payloads, nested
edges, regular weak recursion, immutable pinned views and explicit input-relative
returned payload paths. Generic and module contracts retain universal declared
capability conjunctions. Opaque host observations never retain through cloning;
their source context and moved obligation remain exact.
Reference execution is thread-confined, including atomic-family values.
The separate private [source-sharing Wasm route](../web/README.wasm.md#private-original-source-sharing-wasm)
builds original standalone source and locked packages with
`--target wasm32-local-shared-v1` or `--target wasm32-atomic-shared-v1`.
Both use schema 8 and a compiled Rust ownership runtime in the same module as
source LLVM; Local uses private memory, while Atomic uses real shared memory
and a dedicated Worker. Public JavaScript calls accept only scalar inputs and
zero or one scalar output; payload graphs, loans, handles and addresses remain
private. Local rejects Atomic descriptors; Atomic can also execute confined
Local graphs. These targets require the installed matching nightly/rust-src SDK.
`make web-shared` (or `npm --prefix web run test:shared`) builds real
standalone and locked-package fixtures for both modes and runs Node consumers;
this SDK-dependent gate is separate from the unchanged default `npm test`.
Legacy `wasm32-web`, constant evaluation, public C ABI, foreign linking and old
package schemas still reject shared source; source CPU tasks/channels remain
closed.
Exact schema7 source packages and lock8 contracts bind captured source,
ownership, visibility and target ABI; the shared semantic format remains 1.
`checked-jit` lock/check preparation does not change the CLI's reference `run`
semantics. Source-authenticated calls use complete joint-case lifetime summaries,
grounded recursive proof and actual caller substitution. Raw call boundaries
remain restricted; lexical inspection data grants no lifetime authority.
Scoped Node/Chrome execution does not qualify cross-thread source publication,
a whole plan/ADR, all targets or a public release.


```sh
cargo run --locked --offline -- build examples/text-views.kh --language-profile text-views-experiment-0 --experimental-llvm --native-contract lexical-octets-native-v1 -o target/text-views
target/text-views
```

The optional [common32 CPU VM](spec/common-vm.md) has a separate
[private Wasm/Worker host](spec/common-vm-wasm.md). It compiles the canonical
verifier/runtime without the source compiler, admits separately trusted image and
module digests, and preserves fuel and isolate-owned continuations. `make vm`
and `make vm-wasm` check these routes. Existing scalar/resource Wasm schemas and
public target authority remain unchanged; scoped Node/Chrome execution is not
full browser or GPU qualification.

The [private correctness policy](spec/ci.md) enforces exact local tool versions, locked/offline feature builds and actual nonempty integration-test discovery. Its reviewed workflow is a local template; remote provisioning and clean-checkout evidence remain open. The benchmark harness supports a preregistered statistical process experiment with raw paired observations, bootstrap uncertainty and real slowdown controls; historical reports keep their recorded identities.

[Source modules](spec/modules.md) and [locked local packages](spec/packages.md) now connect explicit import/public visibility to the same checker, ownership KIR and reference/native/Wasm backends. Package Wasm exports only the root public surface and entry; private helpers remain callable internally. Package outputs are new-only and input/source/lock changes invalidate their installation. [Bootstrap dependencies](../DEPENDENCIES.md) record exact maintained hashing/platform versions and open review gates.

The [REPL](spec/repl.md) checks complete source replacements
transactionally and runs scalar calls with fresh bounded resources.
The [reporting frontend](spec/diagnostics.md) collects bounded lexical,
syntax and package diagnostics without exposing partial executable certificates.
`khan check <source-or-locked-package> --diagnostics` emits structured reports;
the memory-only LSP offers current-version EOF fixes to capable clients. Strict
compilation still checks the entire original input.
`khan repl --language-profile annotated-generics-experiment-0 [--steps N]`
retains original templates and the last good generation after an invalid edit;
omitting the flag keeps Legacy semantics. The [stdio language server](spec/lsp.md)
accepts a matching explicit profile at initialize or through
`khan lsp --stdio --language-profile annotated-generics-experiment-0`. It reports
real compiler diagnostics and original template/binder/mode navigation over
explicit in-memory document/module grants, with bounded feature work and output.
Standard memory-only document formatting now validates the selected supported
profile and returns whole-document UTF-16 edits; authorized module documents fail
closed rather than receiving standalone formatting. Thin [Vim and Emacs adapters](spec/editor-integration.md)
use actual vim-lsp/Eglot clients with explicit startup, one diagnostic owner and
stale-buffer/session guards. They introduce no filesystem formatting or automatic
execution. `make editors` requires an explicitly reviewed `KHAN_VIM_LSP` directory.

The separate [private scalar native debug contract](spec/native-debug.md),
selected by `--experimental-llvm --native-debug scalar-dwarf-native-v1`, emits
bounded original-source DWARF for standalone Legacy five-scalar programs. Actual
DWARF/GDB checks cover named breakpoints, scalar values and source stepping; this
does not implement or qualify LLDB/DAP, resources, packages, Wasm, GPU or JIT debug.
Reference execution remains the default. Explicit
`khan repl --execution experimental-llvm-orc` uses the
[checked native JIT](spec/checked-jit.md) for all five scalars, multiple
results, calls/control and internal fresh buffers, with recoverable errors and
bounded native ticks/depth. All source entries materialize before a native
generation commits, and retained library handles keep older code alive.
Native generation compilation now reuses exact unchanged bodies, rebuilds
changed functions and dependent callers, and retains private dependency batches.
Bounded history compacts through an actual full rebuild; an explicit
`compile_generation_full` path remains available. Detached REPL handles retain
their original source-name/span mapping across edits and reset.
An explicit [private object cache](spec/jit-cache.md), selected through
`--jit-cache <absolute-private-directory>`, validates ownership, permissions,
exact source/build/target keys and hashes before loading actual ORC objects.
Rejected records rebuild natively with bounded diagnostics.
The required actual MLIR pipeline, persistent resources/general aggregates,
async closures, full incremental/cache qualification and package cache contracts,
package-aware editor loading and full P001/P002/P007 qualification remain open.

[Stack-row and effect inference](spec/inference.md) is now an explicit experimental profile. `word plus_one infer {1 +}` infers a concrete suffix and preserves the caller row through the same checker engine. Independent source/KIR summaries enforce declared effect bounds, and C/Wasm exports require declared interfaces. [Explicit scalar generic words](spec/generics.md) now validate rigid binders and specialize through that same ground compiler. [Generic modules](spec/modules.md) preserve authorized imports and original source identity; [package manifests v3/v4 and semantic locks](spec/packages.md) bind profiles across closed dependency graphs; manifest v4 exclusively selects the Data profile, with lock v5 for verified partial storage. Explicit [trap/bottom paths and concrete omitted-resource validation](spec/bottom.md) are implemented; general ownership binders, additional owner families and complete native/editor/target qualification remain open.
