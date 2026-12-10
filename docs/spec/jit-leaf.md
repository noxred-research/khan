---
normative: true
date: 2026-10-10
---

# Experimental finite i64 ORC leaves

`jit::LeafJit` is an explicit local Linux x86-64 experiment that compiles a
checked standalone `() -> i64` leaf through the existing direct LLVM emitter
and executes actual ORC-generated native code. The [REPL](repl.md) defaults to
reference execution and can explicitly select the separate [checked native
backend](checked-jit.md). This leaf adapter is not the complete planned ORC
REPL, required MLIR pipeline or a qualified native backend.

## Loader identity and symbol isolation

`LeafJit::load_pinned_local_llvm()` accepts no library path or symbol address.
It opens `lib/libLLVM.so.23.1` below the private SDK prefix named by the
`KHAN_MLIR_PREFIX` environment variable (the source-built LLVM 23.1.7 SDK), checks the
exact file SHA256 and checks the loaded `LLVMGetVersion` result against 23.1.7:

```text
e793fae57b07f99bd707c62c2f18375ae7c63e5812411612615c778b894e26d7
```

These values are exposed as `LOCAL_LLVM_VERSION` and `LOCAL_LLVM_SHA256`.
Initial loading uses the held file descriptor through `/proc/self/fd` so a
pathname replacement cannot substitute another inode between hashing and
loading. Mutation of that inode by a trusted operator is outside this contract.
Unavailable/wrong-version/wrong-digest libraries, missing required C API symbols
and unsupported platforms fail with J001.

The loader serializes initialization and retains one pinned LLVM library until
process exit; the x86 target registry is initialized once. Releasing the last
generation does not unmap LLVM or imply zero process memory. Subsequent loader
instances have their own generation quotas and use the retained process library.
This local binary pin does not establish approved upstream provenance, dependency
reproducibility or another platform/toolchain's qualification.

Each generation installs its IR into a bare JITDylib. Exact symbol lookup searches
that dylib only, without inheriting LLJIT's default process imports. No ambient
process search generator, guest runtime symbol table, foreign address or
caller-supplied LLVM/object text is admitted through the public API. Actual
private tests deny both lookup and materialization of a `system` import. The
native compiler/library/host remain trusted; this is not a sandbox for arbitrary
machine code.

## Checked-source admission

`compile_pure_i64_leaf(&CheckedProgram, entry)` accepts the immutable compiler
certificate, not raw IR. The entry must be an explicitly annotated original
standalone source declaration with no arguments and exactly one i64 result.
Experimental source profiles additionally require the entry's declared export
eligibility. Inferred entries and generated specializations are rejected. All
module/package-origin programs are excluded, including a headerless legacy
package root. Genuine standalone user names that resemble compiler prefixes
retain their ordinary source identity; spelling alone is not an origin test.

Admission examines the whole concrete source program and KIR module, including
unused functions. Every body must be flat and contain only i64 literals and the
following existing words:

| Source operation | Contract |
| --- | --- |
| `+`, `-`, `*`, `neg` | Existing wrapping i64 arithmetic |
| `&`, `|`, `^` | i64 bit operations |
| `dup`, `swap`, `over`, `rot`, `drop` | Existing scalar stack transfers |

Every KIR function must have one block with i64 interfaces/parameters, no source
name metadata, and only i64 constants, the corresponding arithmetic/bitwise
instructions, and Return. Calls, branches/loops, division/remainder/shifts,
comparisons, casts, I/O, Buffer operations, explicit traps and foreign
declarations are rejected before execution. A permitted selected entry cannot
hide an unsupported unused function. This closed finite instruction set has no
guest backedge, recursive call or runtime callback; it does not implement a
general fuel or recoverable error ABI.

The existing checked-source type/effect/ownership gates run before adapter
admission. Native emission uses no synthesized entry-printing/main wrapper.
The adapter parses and verifies the emitted LLVM, applies the engine's target
triple/data layout, adds the candidate and materializes the exact entry before
returning a callable handle. Candidate failures do not replace earlier engines
or invalidate their handles. Admission does not fall back to reference execution.

The admitted LLVM lookup lane is synchronous: completion must occur on the
requesting thread and the outer C API call must return before its result is
consumed. Unsupported off-thread native completion fails and quarantines the
generation rather than unloading code while LLVM may still be finishing work.
This experiment does not promise asynchronous LLVM compilation or worker-task
teardown safety.

## API recipe

The following complete program uses the tested public API and prints `42`:

```rust
use khan::{compile, jit::LeafJit};

fn main() -> Result<(), khan::Diagnostic> {
    let jit = LeafJit::load_pinned_local_llvm()?;
    let checked = compile("fn answer() -> i64 {40 2 +}")?;
    let mut answer = jit.compile_pure_i64_leaf(&checked, "answer")?;
    println!("{}", answer.call()?);
    answer.close()?;
    assert!(answer.call().is_err());
    assert_eq!(jit.live_generations(), 0);
    assert!(jit.take_cleanup_diagnostics().is_empty());
    Ok(())
}
```

From the repository root, choose a fresh scratch directory and save that program
as its `example.rs`. Build the current library before compiling the recipe;
hashed Cargo test artifacts do not ensure an older top-level rlib is current:

```sh
jit_example_dir=$(mktemp -d)
# Save the Rust program above as "$jit_example_dir/example.rs".
cargo build --offline --locked --manifest-path khan/Cargo.toml --lib
rustc --edition=2024 "$jit_example_dir/example.rs" --extern khan=khan/target/debug/libkhan.rlib -L dependency=khan/target/debug/deps -o "$jit_example_dir/example"
"$jit_example_dir/example"
```

This calls ORC native code in the host process; it does not launch an AOT guest
executable or invoke the reference evaluator. This leaf experiment has no CLI
selection flag; the separate checked backend provides native REPL selection.

## Retention and cleanup

`PureI64Leaf` is an opaque clonable handle. Its engine, resource tracker and
library references remain alive while any handle retains the generation. Handles
and loaders are thread-bound through Rc ownership; native code addresses never
escape. A handle may outlive its loader. Separate compilations of the same source
name use separate immutable engines, so retained old/new handles preserve their
original native meanings.

For example, with `jit` loaded as above:

```rust
let mut old = jit.compile_pure_i64_leaf(
    &compile("fn value() -> i64 {40 2 +}")?, "value")?;
let retained = old.clone();
let mut new = jit.compile_pure_i64_leaf(
    &compile("fn value() -> i64 {9 2 -}")?, "value")?;
assert_eq!(retained.call()?, 42);
assert_eq!(new.call()?, 7);
assert!(old.close().is_err());
assert_eq!(retained.call()?, 42);
drop(retained);
old.close()?;
assert!(old.call().is_err());
assert_eq!(new.call()?, 7);
new.close()?;
```

`close(&mut self)` rejects a still-shared generation before attempting unload;
the retained handles remain callable. With sole ownership, it removes the
tracker and disposes the engine. A closed handle rejects calls, and repeated
close succeeds without another unload. Dropping the last handle also attempts
cleanup. These finite synchronous calls have no callback/resource retention edge
that can escape the handle.

After an attempted native unload, the public handle is no longer callable even
if cleanup returns an error. Uncertain native cleanup retains the library and
quarantines the generation's charge rather than certifying release or refunding
quota. Explicit close returns the error; destructor failures are reported and
recorded for `LeafJit::take_cleanup_diagnostics()`. Diagnostic reporting is best
effort and does not panic on a failed stderr sink. Successful generation release
does not unload the intentionally retained process LLVM library.

Tracker/API-returned errors and execution-session reporter diagnostics are
separate channels. Pinned LLVM 23.1.7's DisposeLLJIT returns success while some
endSession teardown errors are sent to its error reporter. The adapter captures
that reporter in bounded heap-owned, non-unwinding context through cleanup;
quarantine retains the context if native callbacks may remain possible. Reporter
overflow is explicit. `take_cleanup_diagnostics()` also drains native compiler,
session and late quarantined-session reports, not just explicit close failures.
Modeled returned-dispose faults test the defensive error
path; they do not establish that the actual LLVM destructor returns those errors.

## Logical allowances

| Adapter allowance | Fixed ceiling |
| --- | ---: |
| Retained/quarantined generations per loader | 8 |
| Source functions and KIR functions | 32 each |
| Flat source nodes across the program | 1,024 |
| KIR instructions across the module | 512 |
| Entry/function/parameter name bytes | 128 |
| Per-function inputs/outputs and block parameters | 16 each |
| Emitted LLVM text bytes | 1 MiB |
| Loaded library file bytes | 1 GiB |
| Copied LLVM diagnostic payload | 4,096 raw bytes |
| Buffered execution-session diagnostics | 8 plus an overflow indicator |
| Pending diagnostics per loader | 32, including an overflow diagnostic |
| Retained quarantined reporter states per loader | 8 |

Source/KIR counts and shapes are checked before native-emitter clones and
formatting; emitted text is also checked against its byte allowance. Copied LLVM
diagnostics may include a prefix, UTF-8 replacement and truncation marker beyond
the raw payload. These ceilings are logical input/object-count bounds, not
physical LLVM heap, generated-code residency, process RSS or wall-clock limits.
The eight-generation quota counts retained and quarantined engines; clones do
not consume a new engine slot, and successful final cleanup releases one.
Independent loaders have separate quotas, not a process-global cap. J001 denotes
adapter admission, identity, compilation, materialization, handle or cleanup
failure; ordinary source compiler diagnostics retain their own codes.

## Evidence and required next work

`tests/jit.rs` exercises real checked-source ORC execution, wrapping arithmetic,
standalone/package origin, retained old/new meanings, closed handles, loader
lifetime, quota recovery and rejection of unsupported whole-program input.
Private `jit::tests` exercise actual parse/verifier/add/lookup failures, scoped
ambient-symbol denial, lookup completion lifetime, pinned identity and cleanup
quarantine. The two recipes above were compiled against the current library and
executed on the pinned LLVM 23.1.7 SDK on Linux x86-64 installation.

The broader design remains the ORC JIT design note (internal design record).
Recoverable errors and all scalar ABIs, resources/ownership cleanup, execution
fuel/depth, source diagnostics across native generations, modules/packages,
transactional REPL integration, controlled incremental compilation and the
required actual MLIR→LLVM→ORC pipeline remain required work. This finite direct
LLVM slice does not complete P002-T05/K012, qualify another platform or establish
performance/cache-trust claims. All 16 plans, 96 tasks, 33 Proposed ADRs and
144 criteria remain in scope. Work is local/private; no publication is implied.
