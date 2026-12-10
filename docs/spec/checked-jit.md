---
normative: true
date: 2026-10-10
---

# Experimental checked native JIT

`jit::ScalarJit` executes actual checked source through a recoverable local
LLVM-ORC backend on Linux x86-64. It supports the five scalar types, multiple
results, current structured control flow/calls and internal `Buffer<i64>`
operations. Original-source `shared-ownership-experiment-0` additionally supports
internal Local/Atomic sharing, closed owned payloads and returned payload views;
its external entries remain scalar-only. It is selected explicitly; the
[REPL](repl.md) defaults to reference execution. The separate
[finite i64 LeafJit experiment](jit-leaf.md) retains its narrower admission contract.

This is an experimental direct LLVM implementation. It does not qualify
P002/K012, the required MLIR pipeline, another architecture or the full language.

## Source authority and compilation

`ScalarJit::load_pinned_local_llvm()` uses the same explicit LLVM 23.1.7 library
path, exact SHA256, process-lifetime library pin and synchronized initialization
as LeafJit. Candidate modules use a bare JITDylib and exact scoped lookup. The
checked lane installs a closed set of compiler-owned runtime symbols with exact
prototypes. LLVM-lowered aggregate copies receive an explicit `memcpy` binding;
no ambient process or arbitrary foreign-symbol lookup is enabled.
Runtime u8 bool/newline/drop flags use matching `i8 zeroext` declarations and
calls. User LLVM/object text, runtime/context pointers and symbol addresses are
not public admission inputs or results.

The public APIs are:

| API | Result/authority |
| --- | --- |
| `compile(&CheckedProgram, entry)` | One `NativeFunction` for an original standalone scalar declaration |
| `compile_package(&CheckedPackage, name)` | One `NativeFunction` for an actual root-public concrete declaration or root main |
| `compile_generation(&CheckedProgram)` | An incremental `NativeGeneration` containing all admitted original standalone scalar entries |
| `compile_generation_full(&CheckedProgram)` | An independent whole-generation compilation without cache reuse |
| `clear_incremental_cache()` | Releases the loader's current comparison/code cache; detached handles retain their batches |
| `NativeGeneration::incremental_stats()` | Logical compiled/reused function counts, created batches and compaction flag |
| `load_pinned_local_llvm_with_cache(&Path)` | Explicit private Linux object cache; the default constructor has no disk cache |
| `take_cache_diagnostics()` | Bounded J004 cache rejections/publication failures; native rebuild can still succeed |
| `NativeGeneration::function(name)` | An opaque retained handle from that generation's source-entry map |
| `NativeFunction::run(&[Value], &RunLimits)` | `Result<NativeRunResult, Box<NativeRunError>>` |
| `NativeFunction::run_with_writer(&[Value], &RunLimits, &mut dyn Write)` | The same result, with acknowledged streaming output |

Compilation consumes the immutable checked-source type/effect/resource
certificate and applies whole-program logical metadata/codegen admission before
cloning or rendering. Actual LLVM parsing, verification, runtime binding and
entry materialization must succeed before a handle is returned. Foreign calls
and every foreign declaration, including unused declarations, are unsupported.
There is no automatic reference fallback after a native admission/load failure.

The `legacy`, `row-effects-experiment-0` and
`annotated-generics-experiment-0` scalar profiles retain their existing admission.
Concrete
inferred words are valid source entries, even when they are private helpers and
not C-ABI export eligible. Explicit generic instances remain internal callees;
raw templates and generated specialization names cannot become public native
entries. Entry identity comes from actual source/provenance, not prefix spelling.

Package entry authority comes from immutable ModuleSymbol source ID, original
name, visibility and the concrete signature/function table. Private/imported
members cannot be exposed by passing a flattened program to the standalone API.
Root-public wrappers can call authorized private/imported/generic helpers.
Native errors retain the owning source ID and original local span. This private
execution boundary is separate from C/Wasm export eligibility; selecting a
concrete inferred helper does not publish a C ABI.

## Scalar and error ABI

External parameters/results are `i32`, `i64`, `bool`, `f32` or `f64`, with exact
typed argument checks. Buffer inputs, owned results and opaque resource tokens
cannot cross this boundary. Internal source resource operations still pass the
ordinary actual KIR ownership verifier.

A private uniform wrapper receives an invocation context and bounded 64-bit
input/output bit cells, and returns status. I32 and bool are converted explicitly;
float bit cells preserve their representations. Output cells are published and
decoded only after success. Internal error edges return normally and propagate
the first failure rather than calling the fatal AOT runtime, unwinding through C
or continuing guest effects.

`NativeRunResult` exposes `values`, complete-chunk `output`, native `steps`,
`released_bytes`, `cleanup_trace_truncated`, `live_buffer_bytes` and
`live_buffer_handles`. `NativeRunError` is boxed and exposes the same observation
fields plus `diagnostic` and optional `source_id`; it has no successful values.
Arithmetic/cast/index errors, explicit R012 traps, R100 fuel, R101 depth, R102
output, R104 I/O, R105 allocation and R106 stale/invalid resource errors retain
their actual source spans. A failed invocation does not poison the immutable
code handle; a later call uses a fresh context and may succeed.

## Verified API example

This complete program returns from a real native division error, then prints
`42` from a subsequent actual ORC call:

```rust
use khan::{compile, eval::{RunLimits, Value}, jit::ScalarJit};

fn main() -> Result<(), khan::Diagnostic> {
    let jit = ScalarJit::load_pinned_local_llvm()?;
    let checked = compile("fn divide(a i64, b i64) -> i64 {a b /}")?;
    let mut function = jit.compile(&checked, "divide")?;
    let failure = function.run(
        &[Value::I64(7), Value::I64(0)], &RunLimits::default()).unwrap_err();
    assert_eq!(failure.diagnostic.code, "R001");
    assert_eq!(failure.live_buffer_bytes, 0);
    let result = function.run(
        &[Value::I64(84), Value::I64(2)], &RunLimits::default()).unwrap();
    assert_eq!(result.values, vec![Value::I64(42)]);
    println!("42");
    function.close()?;
    assert_eq!(jit.live_generations(), 0);
    Ok(())
}
```

Save it as `example.rs` in a fresh directory. From the repository root, build the
current top-level library before compiling it:

```sh
cargo build --offline --locked --manifest-path khan/Cargo.toml --lib
rustc --edition=2024 "$jit_example_dir/example.rs" --extern khan=khan/target/debug/libkhan.rlib -L dependency=khan/target/debug/deps -o "$jit_example_dir/example"
"$jit_example_dir/example"
```

Here `jit_example_dir` is the new directory's absolute path. Execution is native
in the host process, without substituting an AOT guest or reference evaluation.

## Invocation, output and lifetime

Each call runs on an 8 MiB scoped worker stack and constructs RuntimeContext
inside that worker. It owns a fresh bounded heap, counters, output/history and
release trace. The thread-bound engine/handle stays retained by the caller until
the worker joins. Only private immutable code/scalar bits cross to the worker;
an arbitrary non-Send caller writer remains on the parent thread.

Streaming uses bounded chunks of at most 512 bytes with an acknowledgement for
each write. The guest cannot continue past that output callback until the parent
acknowledges success or the actual writer failure. Failure becomes sticky R104
and stops later guest effects. Runtime result/error output records only complete
acknowledged chunks; a failing writer may already contain a shorter physical
prefix of its failed chunk. Those physical bytes are not rolled back or falsely
reported as a complete chunk. Writer and callback panic payload disposal is
guarded so a second payload-destructor panic cannot unwind across C.

Text transport chunks end at UTF-8 scalar boundaries and preserve embedded NUL.
The entire print's output-byte quota is checked before the first write. Each
complete acknowledged packet commits its valid UTF-8 history independently;
later failure cannot discard that already acknowledged prefix.

A host panic payload whose destructor also panics has an explicit leak boundary:
the callback forgets that one secondary payload rather than unwinding through C.
Its size and owned host resources are not part of the guest heap budget.
Guest cleanup and zero-live-heap observations do not claim this host allocation
was reclaimed.

Internal buffers use the actual invocation-local generation/slot heap. Normal
source cleanup runs, and terminal/error completion drains remaining invocation
owners in reverse current ownership order. Borrowed resources are not invented
or transferred through the external scalar boundary. Release trace/zero live
heap observations do not claim physical zeroization or whole-process RSS release.

Sharing uses the same counted kernel as standalone native code through distinct
recoverable callbacks and an invocation-local heap. Counted controls, payloads
and ordinary octet/Buffer storage share the invocation's budget; lexical
Text/Bytes views do not become owners. Buffer payloads retain the original
ordinary-heap token and its existing byte/handle charges. A dedicated validated
Buffer cleanup action releases that owner exactly once; extraction does not
copy or rekey it. Terminal cleanup closes counted inventory before draining the
remaining octet/buffer heap. A trap, writer error or quota failure preserves the
first diagnostic and complete acknowledged output. Cleanup finishes before the
host releases its code-generation owner; the same handle can run again with a
fresh invocation. Atomic-family source execution remains thread-confined.

The checked lifecycle helpers live in `runtime/shared_checked.rs`, included
beside the same counted kernel. CPU checked owners and the selected private
Wasm targets share one allocation-free close algorithm: drain payload
continuations, sweep remaining strong/weak controls, then unlink the invocation
before ordinary heap drain. All generated frames, loans, callbacks and pins
must end first, with artifact/code and heap hooks retained throughout.

CPU owners select `CheckedClosePolicy::DrainOwnedInventory`, preserving their
existing exclusive drain/free behavior. Native callbacks retain their existing
signatures and heap-borrow rules; the CPU ABI does not change. The executable
compatibility identity includes the helper's actual bytes. Reuse grants no
concurrent access to an invocation-local heap.

Wasm selects `CheckedClosePolicy::RetainInvocationOnError`. Failed or uncertain
retirement retains the complete invocation, controls, heap hooks and artifact/
code instead of forcing the final sweep. The Wasm lifecycle flags uncertainty,
refuses context deallocation and poisons the instance. Its private host loader
retains the full memory reservation until trusted quiescence or independent
Worker exit; abrupt browser termination without that evidence quarantines it.
No engine trap authorizes speculative reentry into Rust cleanup.

Checked native and Wasm scalar formatting share `runtime/scalar_text.rs`'s
fixed 512-byte stack buffer. Quota checks, callback acknowledgement and commit
timing remain caller-specific. The JIT compatibility identity includes the
formatter's source bytes; the Wasm builder includes them in its complete runtime
source inventory. Neither route adds formatting allocations or a public ABI.

The separate [selected Wasm contract](shared-ownership.md#115-selected-private-wasm-execution-contract)
now compiles original standalone and locked-package source with schema-8
`wasm32-local-shared-v1` / `wasm32-atomic-shared-v1` artifacts. Internal payloads
and returned loans remain private; external entries accept scalars and return
zero or one scalar. The frozen `instantiateSharedPackage` API exposes only
`call`, `snapshot` and `dispose`, with bounded synchronous output acknowledgements
and fresh checked contexts. Local runs in the caller realm; Atomic uses one
dedicated Worker with matching rebuilt std, private stack/TLS and actual shared
memory. Legacy `wasm32-web` still rejects sharing.

Actual original-source Node consumers and four Chrome 155 standalone/package ×
isolated/plain surfaces exercise that selected private route, beyond the older
physical kernel probes. These focused observations do not claim current-wave
full make/CI/bootstrap/canary/quality gates, general source cross-Worker
publication, TLS destruction, cancellation safety or total allocator reclamation.
They neither widen the checked CPU target nor qualify all plans or targets.

A separate private lifecycle self-check compiles an unchanged production Rust
prefix with a test-only Rust entry and valid counted scalar descriptors. Its
fallible drop callback arms only after primary R012. Local and Atomic execution
preserve that diagnostic, set uncertainty and retain the same context/report,
one owner and its 80-byte charge after refused context drop. The callback runs
once; the test does not retry cleanup. The real production loader poisons the
handle, rejects subsequent calls before guest entry and releases the reservation
only after quiescent disposal. Actual Node Worker/TLS/output acknowledgement and
exit are observed for Atomic. A normal counterpart drains to zero and recovers.
This is runtime-boundary evidence, not original-source compiler provenance,
browser termination qualification or an OS/allocator reclamation measurement.
The earlier invalid generated-drop probe remains rejected evidence.

Sharing target ABI `khan-shared-checked-jit-v2` requires shared artifact
descriptor version 2. Old version 1 descriptors reject before publication.
External scalar entry and immutable payload-view boundaries remain unchanged.

NativeFunction handles are opaque, clonable and thread-bound. Retained handles
own their immutable batch and its dependency batches; REPL replacement/reset can detach current source
while an older handle still executes its original code. `close` refuses shared
ownership before unload. The final owner releases the tracker/engine, or records
cleanup uncertainty and quarantines its charge; a closed handle cannot run.
The process LLVM library remains intentionally pinned. `live_generations()` and
`take_cleanup_diagnostics()` expose counts and bounded native diagnostics.

## Generations and REPL selection

`compile_generation` checks the whole standalone candidate before every cache
lookup, including unused source declarations, ownership certificates and the
whole-program 16 MiB logical expansion allowance. Cold compilation emits all
concrete functions into one private batch. Subsequent compilation retains exact
unchanged bodies and emits the changed functions plus their transitive callers
into one new batch. Recursive groups rebuild together. All selected bodies,
including unused resource helpers and generic instances, and all selected scalar
wrappers materialize before publication. The generation combines old and new
owned entries; its wrappers remain private uniform entries, separate from C ABI
exports. Templates without concrete functions require no batch. A resource-only
concrete candidate materializes its internal bodies for later reuse, while
resource interfaces and generated names cannot become scalar invocation entries.

Sharing generations use a whole-artifact rebuild when any authenticated sharing
contract changes. An exact unchanged artifact can retain its existing code;
sharing does not claim selective per-function reuse across changed layouts.
Retained old handles keep their original layouts, glue and runtime identity.

Private keys compare bounded canonical checked AST, concrete KIR, signatures,
effects, ownership, profile, diagnostic spans and actual generic provenance.
Hashes are indexes; exact bytes decide reuse. Actual source compilation retains
a bounded immutable witness of original input units and exact declaration and
template spans. Clone preserves it; consuming and rechecking an AST drops raw
source authority. AST-only APIs explicitly use their checked AST witness. Moving embedded source
spans rebuilds code. In-process compatibility binds the actual loader capability,
compiler/runtime implementation identity, pinned LLVM, explicit empty direct-LLVM
pass pipeline and numeric/ABI policy. Materialized dependency batches must agree
on actual LLJIT target triple and data layout. Host CPU features follow LLVM's
implicit native policy in this process; this does not establish a portable or
qualified CPU feature baseline.

Stable callees bind only exact compiler-private addresses owned by retained
healthy batches in the same loader. New batches retain those owners. Failed
construction or lookup leaves the previous cache intact; uncertain cleanup
quarantines the batch and its dependency owners. No public raw pointer, LLVM
input, object input or ambient symbol search grants executable authority.

History is bounded by eight retained or quarantined batches. When active history
reaches seven, a changed candidate compacts by fully rebuilding current functions
in an available overlap slot. Detached handles and quarantines remain charged;
when they consume that slot, an edit fails without replacing good code. An exact
hit needs no new slot even at the quota. `clear_incremental_cache` drops current
strong cache ownership; externally retained handles remain callable.

`incremental_stats` reports compiled/reused concrete functions, created batches,
compaction and object-cache hit/publication flags. An object hit loads a new owned
batch with zero LLVM-compiled functions. These are logical observations,
not measured speed, native bytes, physical RSS or stack bounds. Comparison
catalogs allow at most 128 functions, 4 MiB canonical key bytes, 512 KiB graph
cells and 262,144 planning work units. `compile_generation_full` is the explicit
whole-generation rollback path. Package compilation retains its separate root
authority path and does not yet use this incremental cache. The explicit
[private object cache](jit-cache.md) now captures and reloads actual pre-link ORC
objects with ownership/permission/hash validation. Complete K012 cache-key and
filesystem/target qualification remain required work.

The REPL selects `ExecutionBackend::ExperimentalLlvmOrc` through
`Repl::with_backend(limits, profile, backend)` or
`serve_with_backend(reader, writer, limits, profile, backend)`. Its existing
constructors/serve methods choose Reference. CLI `--execution reference|experimental-llvm-orc`
selects once alongside profile/steps; unknown/duplicate options fail before
session input. For example:

```sh
khan/target/debug/khan repl --execution experimental-llvm-orc <<'KHAN'
fn divide(a i64,b i64)->i64{a b /}
:commit
:run divide 7 0
:run divide 84 2
:quit
KHAN
```

The session reports R001 and then `=> 42i64`. The full proposed generation must
pass compiler and native materialization before replacing source/code; failures
leave the last good generation intact. `Repl::native_handle(name)` retains an
original scalar entry and its immutable source-name/span mapping across
replacement/reset. Detached calls have independent
RunLimits outside REPL session accounting, but still occupy its loader's engine
quota. Reset does not replenish spent source, command or execution reservations.

## Effective limits and metric domains

| Limit | Effective allowance |
| --- | --- |
| Native call frames | `min(max_call_depth, max_control_frames, 16)` |
| Native KIR ticks | `min(max_steps, 10_000_000)` |
| Output bytes | `min(max_output_bytes, 1 MiB)` |
| Invocation Buffer bytes | `min(max_heap_bytes, 16 MiB)` |
| Heap token slots / release trace | 4,096 each; trace overflow is reported |
| Static SSA definitions per function | At most 256; invocation request also constrains the module's largest frame via `max_stack_values` |
| Sharing source/wrapper frame storage | At most 128 KiB of aligned explicit slots and pointer-call ABI scratch per frame |
| Source/KIR functions and generation wrappers | 128 each |
| Combined input/output signature entries | 32 |
| Source nodes / KIR instructions | 32,768 each |
| KIR blocks | 4,096 |
| Logical source/certificate metadata bytes | 1 MiB, with 262,144 admission work units |
| Logical pre-render LLVM expansion reservation | 16 MiB |
| Retained/quarantined engines per loader | 8 |

Sharing admission and emission use one physical-slot inventory, including
value/mask/guard/view storage, scratch and simultaneous edge transfers.
At depth 16, policy reserves another 128 KiB per source frame for backend
spills/copy/glue, yielding a 4 MiB conservative source-frame envelope and 4 MiB
remaining worker headroom. This is a compiler admission policy, not a measurement
or proof of LLVM's final machine-frame sizes. Oversized frames reject before
ORC publication, including cached and generation routes; the standalone AOT
storage policy is unchanged.

Metadata admission scans original source, names, signatures, effects, resource
certificates, generic provenance and source catalogs while borrowed, charging
before clones. Rendered expansion is reserved conservatively for wrappers,
instructions, terminators, guards, aggregate results and normalized edges before
the emitter allocates them; reaching a source/KIR count ceiling does not ensure
that the expansion allowance will admit the program.

Native `steps` count KIR instruction/terminator ticks, not reference AST steps.
SSA frame admission counts actual static definitions/block parameters across
each function; it is not the reference runner's operand-stack height. Tests may
compare values, diagnostics, cleanup and output without claiming equal fuel or
identical stack metrics. An 8 MiB worker stack and logical shape caps do not
qualify all native physical frame sizes, machine-code residency, heap/RSS or
wall-clock limits. The pinned compiler/runtime/host remain trusted.

## Evidence and remaining work

`tests/native_checked.rs` verifies real LLVM/shim execution, scalar/multiple-result
ABI, control/resource/error paths, callback prototypes and expansion admission.
`tests/checked_jit.rs`, `repl_jit.rs` and `checked_jit_cli.rs` execute the actual
ORC adapter, transactional native REPL and CLI; private runtime/metadata tests
exercise limits, callbacks, output errors and ownership facts. These focused
checks and the examples above do not invent broader integrated test/CI totals.

`tests/incremental_jit.rs` exercises actual reuse, selective calls and recursive
groups, source-span invalidation, retained resource/aggregate ABIs, quota hits,
history compaction, a 128-function cold batch and detached diagnostic origins.
Private loader tests check unhealthy/mismatched owners and transitive dependency
retention during modeled quarantine. Those fault models do not prove an actual
LLVM destructor failure or physical stack qualification.

General aggregates outside the private sharing closure, persistent resources,
source CPU tasks, asynchronous closures/jobs, the actual MLIR→LLVM→ORC pipeline,
complete incremental/cache qualification and other-platform qualification remain required. All 16 plans,
96 tasks, 33 Proposed ADRs and 144 criteria remain in scope. This direct LLVM
source slice does not qualify P002/K012 or complete the full goal; work remains
local/private with no publication implied.
