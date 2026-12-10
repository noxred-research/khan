---
normative: true
language_profile: data-types-experiment-0
date: 2026-10-11
---

# Experimental nominal records

The [constructor example](../../examples/constructors.kh) constructs and
projects `Box[i64]` and `Box[bool]` through universally checked generic words.
Local documentation export runs it under the explicit Data profile and checks
the exact `42` and `true` output alongside the four existing examples.

The explicitly selected `data-types-experiment-0` profile implements standalone and explicitly authorized module
nominal records, including explicitly applied generic record constructors, whose
Copy fields are existing scalars or other Copy records. The
[whole owning-record extension](owning-records.md) also admits Buffer-backed
fields, whole moves and scoped views under its separate ownership rules. The
[partial-record extension](partial-records.md) adds field extraction,
initialization, replacement and disjoint sibling projections.
Actual source programs pass the checker, certified KIR and reference or native
LLVM execution. Tagged-union operations, text, representation
attributes and public aggregate adapters remain required work.

Use `LanguageProfile::DataTypesExperiment0` with `compile_with_profile`, or the
standalone CLI option `--language-profile data-types-experiment-0`. Existing
profiles keep their grammar and scalar generic semantics. The data profile
includes the implemented row, effect, trap and annotated-word generic syntax.

## Declarations and operations

```text
record Point { x i64, y i64 }
fn main() effects [trap host-io] {
    2 3 record.new Point field.get Point x println
}
```

This program prints `2`. `record.new Point` consumes the declared fields in
order, with the first field lowest on the required operand stack. It produces
one Point value. `field.get Point x` consumes exactly a Point and produces its
declared x field. A field may itself be a record. Construction and access are
typed operations; no dynamic string lookup or unchecked physical offset is used.

The same program is retained as [records.kh](../../examples/records.kh). Local
documentation export executes it with the explicit data-profile flag and checks
the exact output alongside the existing scalar and buffer examples.

Record type names are available in concrete parameters, stack signatures,
results and explicit generic arguments. A two-pass declaration inventory permits
forward field-type references. Every declaration is validated, even when unused.
Duplicate names or fields, unknown field types and cycles fail. Supported
non-Copy fields follow the owning-record extension; unsupported owner families
remain rejected.
Empty records are valid and retain distinct nominal identity. Field order and
names are significant. Identical shapes with different nominal names are not
interchangeable in a call, branch, loop, construction or projection.

Copy records support ordinary stack shuffles and transport through calls, joins,
loops and inferred word rows. Annotated generic Copy words can specialize to a
record. Numeric and Integer reject records. In this profile, a universal Copy
bound cannot prove scalar printing, equality or arithmetic; exact numeric bounds
and explicit scalar interfaces retain their implemented rules. Source record
`==`, `!=`, printing, numeric casts and arithmetic remain rejected.

## Generic record constructors

```text
record Box generic [T] where [T Copy] { value T }
word box generic [T] where [T Copy] [T -- Box[T]] effects [] {
    record.new Box[T]
}
word unbox generic [T] where [T Copy] [Box[T] -- T] effects [] {
    field.get Box[T] value
}
fn main() effects [trap host-io] {
    41 generic.call box [i64] generic.call unbox [i64] 1 + println
    true generic.call box [bool] generic.call unbox [bool] println
}
```

The production reference fixture prints `42`, then `true`. Constructors have
1..8 explicit declaration-scoped binders, each with a written Copy, Numeric or
Integer bound. `Box[i64]` and `Box[bool]` are distinct nominal types;
`Box[Box[i64]]` is a nested application. Multiple arguments use whitespace,
for example `Pair[i64 bool]`; commas separate fields. Applications are accepted
in fields, concrete and word signatures, generic call arguments, construction
and projection. Bare generic names, wrong arity, primitive applications,
implicit arguments and higher-kinded binders are rejected.

The universal checker proves symbolic construction and projection under the
written bounds, including unused words. It does not try sample scalar instances
or strengthen a Copy binder after arithmetic use. `Box[T]` does not acquire
Numeric from T. All unused constructor fields, bounds, names and arities are
validated. Direct, mutual and changing-argument by-value constructor cycles
reject even without a ground call; this wave introduces no pointer indirection.

A compilation-local source catalogue holds resolved constructor declarations,
bounded application expressions and ground-instance mappings. Symbolic
`TypeExpr::Application`, `RecordNewExpr`, `RecordGetExpr` and `FieldWithExpr` remain source-only.
Specialization deeply substitutes them and interns each ground application once
before concrete checking. Executable AST/KIR contains only ground descriptors
and verified Copy/owning record operations; raw executable input with symbolic forms
rejects. Phantom arguments remain part of nominal identity even with no fields.
The solver unifies applications by exact constructor identity and ordered
arguments, with bounded direct and indirect occurs checks. Primitive overload
masks continue to describe only primitive operations.

## Type tables and certificate boundaries

Raw AST and KIR programs now carry a `RawTypeTable`. AST programs also retain
original type-declaration spans. `Type::Defined(index)` is a raw table-local
reference, not persistent identity or source authority. Primitive shorthand
resolves through that table. Defined references to primitive entries are rejected
instead of providing a second representation of the same primitive.

The verifier validates the entire table before type-dependent operations and
checks every executable reference, including unused values and interfaces.
VerifiedProgram retains the actual immutable context; CheckedProgram delegates
to it. Public context queries retain private invocation-bound TypeIds. Clone and
lower preserve those IDs; consuming and rechecking AST/KIR creates fresh IDs and
discards original-source authority. Folds and source/IR pairing preserve and
validate the matching table rather than attaching a new unrelated primitive
context. Raw owning descriptors alone grant no execution authority; supported
Buffer-backed owning records additionally require the ownership verification
boundary described in [owning records](owning-records.md).

RecordConstruct checks the exact output descriptor and ordered operand types.
RecordField checks the declaring nominal receiver, field index and output type.
These existing Copy operations require derived Copy. Owning construction,
moves, Copy-field reads and scoped projection use distinct verified operations.
Scalar
operations keep positive scalar type checks. Source checking, omitted-code
checking after trap, KIR validation and ownership projection remain separate
required passes; a record operation cannot hide a buffer move or duplicate.

Production source compilation derives nominal identity from the actual complete
source digest and declaration name. The original type extents are retained;
private source witnesses rederive constructor headers, binders, bounds, fields,
application uses and each substituted ground layout from the original bytes
without changing function/template ordinals. One declaration may justify several
instances; an instance never invents another source declaration or ordinal.
Caller-supplied raw digest labels and type origins cannot mint those witnesses. The [module route](modules.md) resolves
authorized direct public type names into one validated context, retaining the
original defining unit digest and declaration name. Record origins have their
own ordinals and do not shift function/template ordinals. Byte-identical whole
units with the same record name under different source IDs fail with M006;
repeated aliases to the same actual source share its descriptor.

Module records and fields are private by default. `pub record` exposes a type
name; individual `pub` fields permit projection through an authorized direct
import. Construction requires access to every field. Public functions and
templates keep their defining module's private-field authority. Public
signatures and public fields cannot expose a private constructor anywhere in an
application, including nested or phantom arguments.
Original record/field tokens bind these access rules; Copy capability or a
canonical hash grants no source visibility. Standalone field access retains its
existing rules.

## Reference values and native representation

`eval::Value::Record` owns immutable record storage and retains the matching
validated context/TypeId. Values remain usable after the CheckedProgram is
dropped. Imports require the exact context identity, field count and field types;
an equivalent independently compiled context does not authorize an imported
record. Runtime work, depth, stack and heap limits apply. Field storage is
reserved before allocation/copying, including reservations for containing
records during imports.

Immutable record storage may share a DAG internally. Host equality compares
storage pairs iteratively with memoization; it preserves scalar NaN inequality,
signed-zero equality, differing leaves and context identity. Host Debug emits a
shallow summary with UTF-8-safe bounded name length. These host operations do not
enable source aggregate equality, ordering, hashing or user-defined formatting.

Native LLVM uses named aggregate types keyed by validated canonical type hashes,
typed insert/extract operations and matching call/phi signatures. Nested and
empty records execute through actual assembled and linked fixtures. Internal
LLVM layout is not a C or WGSL representation contract. Before emission, a
conservative 16 MiB aggregate-expansion ceiling rejects exponential physical
layouts, including unused declarations. This is not a native execution stack,
heap, time or cross-platform ABI qualification.

## Entry points, limits and remaining work

Standalone diagnostics check the complete data source through the strict compiler
and return its first error under reporting reservations. General multi-error
record recovery and EOF fixes are not enabled. Authorized module graphs and
[private schema-v4 packages](packages.md) now compile under the Data profile.
Package diagnostics strictly check the complete graph through the bounded
report-only callback and validate the prepared/captured lock before report
output; invalid source can retain its capture-only diagnostic lock. They return
the compiler's first error; a single-unit module report returns M001 because imported types require
the graph. The module API rejects headerless Data roots even when the legacy
root option is selected; standalone Data compilation remains a separate route. LSP and REPL data sessions remain unsupported.
Pinned LSP initialization cannot grant data document authority. REPL rejects
before backend/session creation. No profile flag grants filesystem authority.

MLIR, public C adapters and JIT/cache candidates reject the data profile
before unsupported output or executable cache admission. Existing scalar/resource
profiles remain supported under their own contracts. The separate
[schema2 Wasm contract](wasm-copy-records.md) now enables actual internal Copy
records with scalar-only public wrappers, including eligible root-public package
functions and the root entry. Standalone and locked private-package owning artifacts use the separate
schema 3 ABI described in [owning records](owning-records.md). Programs with
verified partial field operations use the separate schema 4 contract described
in [partial records](partial-records.md), including the production Node loader
and Worker. Semantic package preparation derives that storage contract from
the checked program: partial packages use lock v5, while Copy and whole-owning
v4 lock bytes remain unchanged. The package manifest still uses schema v4.
Data editor integration, general module/package
distribution and remaining artifact/canonical cache formats remain required.

Declaration names, fields, context metadata, type-resolution work, solver terms
and KIR work retain bounded logical allowances. Constructor binders/arguments
are capped at eight; nominal instances at 4,090 plus six primitives; application
nodes at `min(max_tokens, 65,536)`; retained constructor metadata at 1 MiB;
type-expression depth at `min(max_depth, 128)`. Ground-context edge limits remain
independent. Shared expression DAGs reuse interned nodes/instances rather than
expanding repeated children. Exhaustion returns DT900/G900/I900 at the relevant
phase, with no partial certificate. Parser and source-to-KIR control
dispatch keep large leaf temporaries out of recursive frames; normal-stack
depth regressions pass without increased stack or depth limits. Logical budgets
do not prove physical process-resource isolation or language soundness.
