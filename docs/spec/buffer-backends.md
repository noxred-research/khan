---
normative: true
language_profile: synchronous-buffer-backends-experiment-0
date: 2026-10-10
---

# Compiled synchronous buffers

The [resource source profile](resources.md) now lowers to the same typed KIR used for native and Wasm emission. Verification derives ownership operations from those SSA instructions and block-argument edges. `CheckedProgram` stores the sealed typed program and exposes its derived resource certificates; there is no second AST ownership pass. Directly constructed KIR must satisfy the same mode, alias, move, cleanup and return checks before code generation.

The six resource instructions are BufferNew, BufferMove, BufferLen, BufferGet, BufferSet and BufferDrop. Consuming call arguments and owned returns require explicit BufferMove results. Scalar and resource instructions retain source spans. Borrowed inputs remain interface assumptions established by checked callers; arbitrary foreign callers are outside this safe source contract.

## Internal runtime contract

The compiled representation is an opaque positive i64 token. It is not a pointer, payload address or serializable public capability. Allocation creates zero-initialized i64 elements. Moving an owner rekeys its token without copying its payload; the original token becomes stale. Read/length/write operations require a live token and bounds-checked indices. Explicit drop requires a live owner. Generated conditional cleanup accepts a previously issued stale/dead token, so cleanup of the original binding cannot free a transferred allocation.

| Runtime function | Physical signature |
|---|---|
| khan_buffer_new | i64 length → i64 token |
| khan_buffer_move | i64 token → i64 fresh token |
| khan_buffer_len | i64 token → i64 length |
| khan_buffer_get | i64 token, i64 index → i64 value |
| khan_buffer_set | i64 token, i64 index, i64 value → void |
| khan_buffer_drop | i64 token, i8 conditional flag → void |

Wasm represents the last i8 parameter physically as i32. Flags other than zero/one reject. Bounds failures are `R005`; negative/overflowing lengths, allocation failure and resource ceilings are `R105`; invalid/stale ownership is `R106`. Earlier output survives a later trap. Native failures terminate the process, whose allocations are then reclaimed. Wasm poison/disposal explicitly clears its private table.

Native runtime payloads are limited to 16 MiB and 4,096 live buffers, including zero-length buffers in the handle count. Fixed metadata is reserved fallibly. Tokens encode a 12-bit slot and a nonzero per-slot generation. Reuse and moves increment generations without wrap or gaps; lookup, indexing, move and drop use constant-time slot access. Conditional cleanup of an old generation cannot release a newer owner, and future/unallocated/zero tokens reject. Metadata mutation is protected by a mutex, but this alone does not implement Khan's planned CPU concurrency or FFI ownership semantics.

Wasm uses the separate `resource-wasm-0` package profile with explicit byte/handle ceilings and exact host import signatures. Its module table owns positive instance-specific BigInt tokens. JavaScript cannot call exports whose source inputs or outputs contain `Buffer<i64>`; scalar entries can call internal resource functions. No raw instance, table or buffer is exposed. [Wasm binding details](../../web/README.wasm.md) distinguish verified physical signatures, trusted compiler metadata and unqualified internal aggregate ABI details.

MLIR rendering emits these same verified operations as runtime calls. Its actual toolchain validation remains unverified because the required tools are absent; see [MLIR boundary](mlir.md). The LLVM native route remains explicit `--experimental-llvm`.

## Evidence and remaining work

Native tests assemble/link/run the real buffer example and compare source/reference/compiled outputs. They cover borrowed mutation, ownership through calls/returns, buffer plus scalar multiple results, same-owner branch phis, owner-carrying loops, full-payload allocation after temporary cleanup and defined failures. C-link tests exercise all internal functions, quota boundaries, slot reuse and invalid tokens. Standalone runtime tests cover all 4,096 slot indices, exhausted generation state and side-effect-free allocation rejection.

The production Wasm fixture is compiled by the actual CLI and executed through the real direct binding and Node workers. Tests cover the example, ownership results, repeated cleanup, reduced ceilings, invalid lengths/indices and poison/disposal after output callback failures. Adapter tests and text generation do not qualify a real browser, GPU or MLIR toolchain.

Distinct-allocation owner phis remain conservatively rejected; general aggregates/regions, asynchronous source resources, full C ABI/resource web APIs, target breadth and complete soundness/conformance are open plan work. These are internal experimental backends, not a complete language release.

```sh
cargo run --manifest-path khan/Cargo.toml -- run khan/examples/buffers.kh
cargo run --manifest-path khan/Cargo.toml -- build khan/examples/buffers.kh --experimental-llvm -o khan/target/buffers
khan/target/buffers
cargo test --manifest-path khan/Cargo.toml --test resources --test kir --test native --test wasm
```
