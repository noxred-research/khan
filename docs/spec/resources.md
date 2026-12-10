---
normative: true
language_profile: synchronous-buffers-experiment-0
date: 2026-10-11
---

# Source buffers and verified ownership execution

The local compiler accepts `Buffer<i64>` in reference execution and in the explicitly experimental native LLVM and resource-Wasm paths. This extends the scalar grammar and preserves its scalar operations. Actual native executables and a Wasm artifact exercised through the production Node binding cover the current subset; this is not real-browser or hardware qualification. The default native MLIR route has also built, linked and executed the buffer example below with pinned LLVM/MLIR 22.1.8, producing `10`, `4`, `4`; this scoped evidence covers owned buffers, `in`/`inout`/`take` and its loop, not returned loans or broader owning types. No GPU allocation or asynchronous source operation is supplied by this extension.

The executable [buffer example](../../examples/buffers.kh) fills four elements through an exclusive parameter, sums them through a shared parameter, and transfers the owner through a consuming call. From the workspace root:

```sh
cargo run --manifest-path khan/Cargo.toml -- run khan/examples/buffers.kh
```

Its output is exactly `10`, `4`, `4`, one value per line. Reference execution, an assembled/linked native executable and the production resource-Wasm binding execute this same source in integration tests. Local compiled paths are explicit:

```sh
cargo run --manifest-path khan/Cargo.toml -- build khan/examples/buffers.kh --experimental-llvm -o /tmp/khan-buffers
/tmp/khan-buffers
cargo run --manifest-path khan/Cargo.toml -- build khan/examples/buffers.kh --target wasm32-web -o /tmp/khan-buffers.wasm
```

The Wasm file requires its generated manifest and approved host bindings; it is not a standalone operating-system executable. Default native builds use the MLIR driver and fail explicitly when the required tools are unavailable.

## Source contract

```khan check
fn fill(inout values Buffer<i64>) {
    values 0 42 buffer.set
}

fn first(in values Buffer<i64>) -> i64 {
    values 0 buffer.get
}

fn identity(take values Buffer<i64>) -> Buffer<i64> {
    values
}

fn main() -> i64 {
    2 buffer.new let values
    values fill
    values first
}
```

Buffer parameters require an explicit `in`, `inout` or `take` mode. Scalar parameters retain their original value syntax. All signatures are resolved before resource lowering; mentioning a buffer name does not automatically consume it. Its eventual operation determines whether that operand is read, mutated, borrowed or moved. Repeated named references may serve two shared arguments; `dup` and `over` cannot copy a buffer operand.

| Mode | Contract |
|---|---|
| `in` | Shared initialized input; reads and further shared borrowing are permitted. Mutation, consuming calls, explicit drop and owned return are rejected. |
| `inout` | Exclusive initialized input; reads, mutations and nested shared/exclusive reborrows are permitted. Consuming calls, explicit drop and owned return are rejected. |
| `take` | Transfer unique ownership to the callee; the caller's binding is unusable after the call. The callee drops it or transfers it into an owned result. |

Every `Buffer<i64>` result is an owner. Borrowed returns remain forbidden. Returning a locally allocated owner or an owned input is supported; its allocation survives the callee's lexical cleanup. Word-form buffer inputs (`word pass [Buffer<i64> -- Buffer<i64>] {}`) have consuming mode and start on the operand stack.

Every borrowed result must explicitly identify its input-owner relationship, including local/private and recursive signatures. The separate [returned-loan experiment](returned-loans.md), selected only with `--language-profile returned-loans-experiment-0`, implements its supported subset through reference, native LLVM, pinned text-MLIR and schema7 Wasm. This current buffer profile still rejects borrowed returns. Internal Rust reference counting supplies neither source shared-owner types nor general region binders.

`let name` consumes an owned buffer into an immutable binding. Binding immutability means the owner cannot be rebound; `inout` access may still mutate its elements. Binding an existing owner under a new name moves it, so the old name becomes unusable. Unconsumed named owners are automatically destroyed at lexical scope exit in reverse declaration order; owned parameters are cleaned up in reverse parameter order. A local owner placed on an escaping result stack is moved before cleanup. Buffers are heap-backed, so an owned result does not carry a reference to a destroyed stack frame.

## Whole owning records

The explicit Data profile extends these rules to records containing Buffer
owners and nested owning records. Construction consumes each constituent once;
`let`, `take` and results move the whole object. `in`/`inout` retain borrowed
permission without owner drop flags. `field.get` reads only Copy fields;
`field.with ... in/inout { ... }` creates a scoped field view with an authentic
parent loan. The [owning-record contract](owning-records.md) specifies projections,
ordered field destruction, type-derived call results and the separate Wasm ABI.
The [partial-record extension](partial-records.md) adds `field.take`,
`field.init` and `field.replace`, explicit presence state and disjoint sibling
projections. Ordinary whole construction, arguments and returns still require
complete initialization.

The compiler derives composite transitions from actual typed KIR and reuses the
same ownership kernel and omitted-source checkpoints. Generic templates retain
rigid typing and separately verify their ownership representation; erasing a
Copy-implied binder to zero resources does not turn an unsupported non-Copy
descriptor into a scalar. Host owning-record inputs/results remain rejected,
although source-to-source calls can transfer them.

## Builtins

Stack effects below list the leftmost argument lowest on the operand stack.

| Word | Effect | Ownership/access |
|---|---|---|
| `buffer.new` | `i64 -> Buffer<i64>` | Allocate an owned, zero-initialized buffer of the requested length. |
| `buffer.len` | `Buffer<i64> -> i64` | Read the length; preserve a named owner. |
| `buffer.get` | `Buffer<i64> i64 -> i64` | Read an initialized element after checking the index. |
| `buffer.set` | `Buffer<i64> i64 i64 ->` | Check and write one element through exclusive access. |
| `buffer.drop` | `Buffer<i64> ->` | Consume and destroy an owner. |
| `drop` | Existing scalar effect or `Buffer<i64> ->` | Generic owner consumption for buffers. |

A read or write consuming an unnamed temporary buffer destroys that temporary after the operation. Use a named owner to retain the allocation across accesses. Buffer comparisons, implicit scalar conversions and direct buffer printing are not implemented. The only implemented element type is `i64`; there are no slices, suballocations, pointer arithmetic, user destructors or uninitialized-buffer constructors.

Negative lengths, byte-count overflow, allocation failure or exceeded heap budget report `R105` before an invalid allocation. Indexes below zero or at least the length report `R005` before a memory access. `RunLimits.max_heap_bytes` defaults to 16 MiB of live logical buffer payload across all nested calls. Size multiplication is checked; vector reservation is fallible. The accounting follows allocation lifetime, including temporary borrows; lexical release allows bounded-memory loops to reuse the budget. This payload quota is not a bound on all Rust allocator overhead or compiler memory use.

The host Rust API represents output ownership with `Value::Buffer(OwnedBuffer)`, which contains an owned `Vec<i64>`, never an index into a dead interpreter arena. `OwnedBuffer::as_slice()` is immutable; `into_vec()` transfers ownership. A host-side Clone creates independent storage, not an alias to the same Khan allocation. `Value` is consequently Clone but no longer Copy. `execute` consumes its Rust argument vector; source-level borrowing governs calls within the program and is not a Rust borrowed-argument FFI API.

## Actual analysis pipeline

1. The parser records modes and buffer types. Ordinary typed stack checking verifies operand shapes, scalar/owner Copy restrictions and signatures.
2. Source lowering creates actual typed SSA resource instructions and CFG edges alongside scalar instructions. Function input modes are part of the IR. BufferNew, BufferMove, BufferLen, BufferGet, BufferSet and BufferDrop are concrete operations, not side annotations.
3. `kir::verify` checks this actual IR, including directly constructed programs. `resources::verify_kir` derives interface inputs and edge-alias classes from it; a borrowed parameter is not modeled as a new allocation.
4. The derived ownership CFG contains allocation, move, access, scoped call loans, consuming call boundaries, owned-result transfer and cleanup effects corresponding to the SSA. Every Take call argument and buffer return must use an explicit BufferMove result; the verifier cannot be bypassed with a forged “checked” annotation.
5. `ownership::verify_with_inputs` checks alias, move, region, initialization and join/backedge invariants. Every function body must verify before `CheckedProgram` is produced, including a callee appearing later in the source.
6. `CheckedProgram.resource_ir()` exposes the immutable projection of its verified typed SSA, with span and logical-place maps. LLVM/Wasm rendering uses the same SSA instructions and exact cleanup operations. The former parallel AST ownership pass has been removed.

An owned call result is a fresh **logical ownership identity**, not a claim that the callee allocated new physical memory. It may be the same allocation transferred through a `take` parameter; no caller owner or incompatible loan survives that transfer. The source pipeline checks all closed-module callee bodies against those contracts. The abstract `CallBoundary` primitive assumes a trusted, checked callee contract and is not proof that arbitrary foreign code obeys it. Foreign resource interfaces, callbacks and dynamic function targets are outside this profile. Explicit scalar-only [unsafe C imports](c-imports.md) may coexist with local resources; the foreign implementation must obey its unsafe contract and must not interfere with Khan ownership state.

Function-return transfer occurs before conditional drop flags. `DropIfLive` is generated cleanup only; it does not replace strict checking of an explicit source drop or access. `E0300` reports ownership failures, including the underlying O-code, or a K110 transfer-contract failure for constructed IR lacking an explicit move. Typed SSA structure/type errors use the K-code family and verification exhaustion uses K900. The former AST-only E0302/E0303 paths have been removed.

## CFG and runtime limits

Conditional owning results may merge distinct initialized alternatives with the same type, including consumed old-versus-fresh results and lawful output/field permutations. Differing result interfaces require actual consuming moves on every predecessor; the shared kernel checks an injective correspondence of owned roots and ordered descendants. Surviving external owners, loans, views, jobs, regions, capabilities and initialization remain exact. Missing moves, duplicate owning edges, borrowed results and one-sided consumption of an external owner reject. Raw abstract callers cannot invent the private consuming interface.

Continuing backedges must preserve the carried ownership contract. SSA aliases
of the same owner may flow through branches/loops; they do not create additional
owners. A loop may allocate and clean up local buffers, mutate an existing
buffer, or perform borrowed calls while preserving ownership state. The partial
record extension also permits checked path restoration: private receipts bind
actual CFG edges, installation operations, paths and unchanged external facts.
It does not permit arbitrary consumption or identity renaming of an outer owner
on a repeatable path. Correlated presence alternatives require every remaining
state to admit an operation; genuine SSA Boolean guards refine those
alternatives, and iteration boundaries expire old guard facts without restoring
holes. See [partial records](partial-records.md) for the complete local contract.

Reference execution uses private reference-counted storage for synchronous loan lifetimes and shared binding cells so moves inside nested scopes invalidate the original binding. Call argument aliases and permissions are checked defensively at runtime as well. These private references are never returned as dangling host handles. Instruction/output/call limits remain in force; combined nested control/call frames have a hard ceiling of 128. Normal runtime errors propagate through Rust cleanup; already-written output is not rolled back.

Conditional transfers use compiler-authenticated function/node ordinal masks, not source spans. Reference execution builds their source-node lookup lazily per executed function; index/sort work charges `max_steps`, and retained metadata is capped at 1 MiB. All selected owners are preflighted before binding consumption, and cleanup preserves one ownership event per actual move. The [owning-record rules](owning-records.md) cover aggregate field order and scoped views.

## Compiled host ABI

The current compiled ABI uses opaque i64 owner tokens for `khan_buffer_new`, `move`, `len`, `get`, `set` and `drop`. A move issues a fresh token and invalidates the old one. Conditional cleanup ignores only a previously issued dead/moved token; it must not ignore an unknown or foreign token or free a later owner. Callers perform explicit BufferMove before passing Take arguments, and callees move owned results before cleanup/return. Borrowed calls pass the same live token under verified modes.

The native host runtime stores payloads in bounded Rust storage. The resource-Wasm host stores payloads in a private JavaScript table of `BigInt64Array`s, separate from Wasm linear memory. Its manifest declares `resource-wasm-0` and separate resource-byte/handle limits. The public JS call wrapper currently exposes scalar entrypoints only; functions with buffer parameters/results are not callable through that wrapper. Internal compiled Khan functions can use those interfaces. Arbitrary calls to the raw native/host imports are not a safe public FFI contract.

Host payload quotas limit live logical data, not resident memory or GC timing. The Wasm wrapper clears its table when poisoned/disposed after a trap. Source-level failures do not promise transactional rollback of prior writes/output. These distinctions remain necessary even though source ownership and compiled cleanup now share verified SSA.

Asynchronous ownership primitives still exist in the abstract resource IR, with persistent leases and quarantine tests. They are **not source-language GPU or thread implementations**. Borrowed interface inputs cannot escape through an abandoned asynchronous job in that verifier. Full region inference, complete partial-aggregate qualification, additional owner families, stable FFI loans, exceptions, concurrency and soundness proofs remain unfinished work.

## Evidence

`tests/resources.rs` executes actual source programs and inspects their emitted resource certificates. It covers initialized values, `in`/`inout`/`take`, nested reborrows, repeated shared aliases, exclusive/consuming alias rejection, moved bindings, forbidden borrowed returns, valid owned returns, CFG joins, loop scope cleanup, checked indexing, byte quotas, immutable host ownership and invalid later callee bodies. Additional integration cases verify both consuming branches release their allocation before a subsequent allocation, temporary borrowed call arguments release their payload within an eight-byte loop budget, nested bounds failures preserve prior output, and native emission uses explicit resource host calls. `tests/kir.rs` mutates actual SSA to challenge transfer moves, aliases and callee modes; native/Wasm suites execute compiled artifacts. The error test establishes propagation/output behavior, not an allocator leak measurement or proof of every unwind path. These tests establish the implemented subset; they do not mark P003 or the full language plan complete.
