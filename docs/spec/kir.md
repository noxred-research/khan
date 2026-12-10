---
normative: true
language_profile: typed-kir-experiment-0
date: 2026-10-10
---

# Implemented typed KIR

The explicit [data profile](data-types.md) additionally admits nominal Copy record
transport, RecordConstruct and RecordField through reference/native LLVM paths
and the explicit [internal Wasm schema2 route](wasm-copy-records.md).
Raw programs own validated type tables; every defined reference is checked in
that context. Separate experimental profiles admit [whole owning records](owning-records.md),
[partial fields](partial-records.md), [owned Text/Bytes](text-bytes.md),
[active variants](active-variants.md) and [lexical Text/Bytes views](text-views.md).
Their checked KIR executes through the reference runtime. Owning records, partial
fields and Text/Bytes also have explicit native LLVM and internal Wasm contracts;
variant/view profiles do not grant native, Wasm, C, JIT or package artifact authority.
MLIR rejects the data profile before emission. The distinct
[native view contract](native-views.md) consumes sealed KIR from explicitly
selected standalone view profiles; it does not widen the default native, Wasm,
package or foreign ABI gates.

`src/kir.rs` lowers admitted type-checked profiles to typed SSA values, basic blocks, block arguments and explicit jump, conditional and return terminators. LLVM and MLIR rendering consume only their supported profile subsets. This is an executable local subset of the proposed KIR-Core design; general aggregate support, tensors, full effect semantics, kernels and general optimization remain open. MLIR text generation is distinct from validation by installed upstream MLIR tools.

Named parameters and equivalent stack-word inputs become entry-block arguments. Immutable bindings retain source-name metadata without introducing mutable storage. Branches join stack values through typed block arguments. Loops carry the checked stack and captured scalar bindings through headers and backedges. Direct calls carry explicit argument/result types, including multiple results. Instructions retain original byte spans; this mapping is not native debugger or device-source correlation.

`kir::verify` checks the actual IR, including directly constructed values. It requires valid identifiers, unique function and value definitions, contiguous block identities, matching entry/call/edge/return types, valid operation types, bool conditions, reachable blocks and dominating definitions. Same-block definitions must precede uses. Source-name metadata must refer to defined values. Each function has `input_modes` matching its input types: Copy for scalars and admitted Copy records, and profile-authorized In/InOut/Take contracts for owners and projections. A non-returning function is not exempt from interface validation.

The default budgets are 4,096 functions, 16,384 blocks, 1,000,000 defined values and value-ID range, 8,000,000 verification steps, and 1 MiB of identifier metadata. Each instruction is charged even when it has no operands or results. CFG traversal uses an explicit stack. Dominance uses iterative immediate-dominator construction with budgeted intersections, avoiding recursive graph traversal and a full block-by-block dominance-set matrix. Exhaustion is `K900`, not a partial certificate. Ownership projection has its corresponding operation/argument budgets. These structural choices are not a measured performance improvement or process-memory sandbox.

`VerifiedProgram` has private construction and immutable getters. Consuming `into_program()` discards the certificate; modifications require verification again. Transformations return newly verified results. Integer/bool constant folding preserves wrapping arithmetic and retains potentially trapping division, remainder, shifts and conversions; floating folding and reassociation are outside this experiment.

Its immutable [ground type context](type-context.md) supplies the current
primitive capability contract and the context used by resource projection.
Context-local IDs survive certificate cloning and are rejected after independent
raw-KIR reverification. Descriptor validation alone cannot admit new executable
types, grant scalar operations or replace source authority.

LLVM lowering converts block arguments to phi nodes. Parallel conditional edges to the same destination are split, including identical arguments, because LLVM phi validation preserves predecessor-edge multiplicity. Native tests assemble, link and execute all four condition/argument combinations with independent expected output. Guard insertion records the actual final predecessor label, including failure-check subblocks.

## Resource instructions and ownership boundary

Beyond buffers, admitted profiles use OwnerRecordConstruct, OwnerMove, OwnerDrop,
OwnerFieldTake/Init/Replace and scoped field projection instructions. Text/Bytes
use OctetLiteral, OctetOperation and OctetProjectBegin/End. Active variants use
VariantConstruct, VariantTest and VariantPayload with checked selected-payload
ownership. The linked profile specifications define their runtime and authority
boundaries. The buffer-specific contract follows.

The actual SSA instruction set includes BufferNew, BufferMove, BufferLen, BufferGet, BufferSet and BufferDrop. New/move results have type BufferI64; lengths, indexes and stored values have type I64. BufferDrop has a boolean `conditional` field used for compiler-generated cleanup. Other scalar instructions cannot manufacture, compare, cast or print resource handles.

Every consuming buffer Call argument and every owned buffer Return operand must be a direct result of an explicit BufferMove instruction. Structural dominance and the ownership verifier still check that the move is valid and its result remains live. This rekeys the runtime opaque token before transfer, so later cleanup using the old token cannot free the transferred owner. No boolean annotation or AST certificate substitutes for the instruction.

After SSA/type validation, `resources::verify_kir` derives resource operations from this same CFG and invokes `ownership::verify_with_inputs`. Callee modes come from the module's actual function declarations; every body is verified. Calls create scoped shared/exclusive loans, consume moved arguments and introduce owned result identities according to the checked contract. Borrowed interfaces are explicit assumptions, not fake allocations.

Buffer block arguments alias their incoming buffer SSA values. The verifier derives those alias classes from actual edges and maps them to logical resource places. It then requires agreement of allocation identity, ownership, initialization and loans at joins/backedges. Two phi names cannot create two owners: moving or dropping either makes incompatible use of the other fail. Distinct-allocation owner phis and resource-changing loop identities remain conservatively rejected. Moving the same allocation through both branches can succeed when the resulting ownership states agree.

Source lowering inserts moves at bindings, consuming calls and owned returns, and inserts reverse-order conditional drops for lexical owners and owned parameters. Unnamed temporary buffer operands are destroyed after read/borrow use. The scalar and reference interpreters retain their own runtime safeguards, while native/Wasm rendering consumes these explicit instructions rather than reconstructing cleanup from AST.

`CheckedProgram` retains the verified typed SSA result. `kir::lower` returns that immutable result, and `CheckedProgram.resource_ir()` forwards its actual ownership projection. Reverification of a mutated raw Program derives a new projection; the former parallel AST resource pass has been removed. Resource certificates and source span maps remain available read-only for inspection.

`tests/kir.rs` mutates production IR to test undefined/duplicate/nondominating values, malformed edges, identifiers, metadata, ID budgets, input-mode mismatch, removed transfer moves, use after move/drop, borrowed returns, conflicting call aliases and phi-based owner duplication. Positive cases include source buffers, loop-carried aliases and equality of the source certificate with fresh verification of the same SSA. Native tests assemble/link/execute resource programs against reference results; Wasm tests compile the actual resource ABI fixture and execute it through the production binding in Node. This is regression evidence, not a formal soundness proof, real-browser qualification or complete conformance corpus.

```sh
cargo run --manifest-path khan/Cargo.toml -- inspect khan/examples/square.kh --kir
cargo test --manifest-path khan/Cargo.toml --test kir --test native
```

## Experimental source-interface provenance

The row/effect profile carries a complete source-interface table alongside concrete functions: declared/inferred origin, optional effect upper bound and export policy. Verification charges its owned keys and bounded fields, derives instruction/call/CFG effects independently and rejects understated declarations. Legacy KIR requires that table to be empty. Native normalization and raw-program reverification preserve the profile/table; module restrictions only remove export eligibility. This is compiler policy metadata, not authenticated source provenance. See [inference](inference.md).

Its [explicit Trap terminator](bottom.md) has no operands or CFG edges and keeps
the source span. Dead branches and loops allocate no fabricated joins or
results. Actual cleanup instructions are independently checked before terminal
exit. Lowering charges every emitted instruction, including generated cleanup,
against a shared program allowance before insertion; structural verification
retains its separate limits.
