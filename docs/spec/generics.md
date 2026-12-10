---
normative: true
language_profile: annotated-generics-experiment-0
date: 2026-10-11
---

# Experimental annotated generic words

The separate [data profile](data-types.md) additionally permits nominal Copy
records, generic record constructors and nested applications in signatures,
call arguments and record operations. Its universal Copy bound includes records
and therefore does not prove scalar Print or Eq. The original annotated-generics
profile below keeps its closed scalar substitution contract.

The explicitly selected `annotated-generics-experiment-0` profile implements
scalar word templates with declared type parameters, capabilities, stack
signatures and execution-effect upper bounds. It also admits the implemented
[stack-row inference](inference.md), [execution effects](effects.md) and
[terminal trap](bottom.md) syntax for ordinary concrete declarations. This is an
experimental standalone, [module](modules.md) and manifest-bound
[package](packages.md) contract; it does not complete the project's
96 tasks/144 acceptance criteria or qualify a language, ABI or target.

Select `LanguageProfile::AnnotatedGenericsExperiment0` with
`compile_with_profile(source, limits, profile)`. Standalone CLI `check`, `run`,
`const`, `inspect` and `build` accept
`--language-profile annotated-generics-experiment-0`. Unknown or duplicate
profile options fail. The default compile/parser/checker routes retain the
legacy grammar. A scalar language profile does not select a GPU kernel profile
or grant host/device authority.

The module API selects the same profile through `ModuleLimits.language_profile`.
Package schema v3 selects it in the anchored manifest and binds matching
transitive profiles, lock bytes and cache identity; an optional CLI profile flag
only asserts that selection. V1/v2 retain Legacy semantics.

## Declaration and call syntax

```text
word duplicate generic [T] where [T Copy] [T -- T T] effects [] { dup }
fn answer() -> i64 effects [] { 21 generic.call duplicate [i64] + }
fn main() effects [host-io trap] { answer println }
```

In the annotated-generics profile only `word` supports the generic declaration
form. Data additionally permits generic `record` declarations; see
[data constructors](data-types.md#generic-record-constructors). Each declaration has 1..8
distinct binders, each with exactly one written capability. Its complete
`[inputs -- outputs]` signature and `effects [...]` clause are mandatory;
`effects []` is an explicit empty upper bound. Generic `fn`, `extern C`, `main`,
inferred generic signatures, overloads and implicit type arguments are excluded.

| Capability | Admitted substitutions |
| --- | --- |
| `Copy` | `i32`, `i64`, `f32`, `f64`, `bool` |
| `Numeric` | `i32`, `i64`, `f32`, `f64` |
| `Integer` | `i32`, `i64` |

Integer implies Numeric and Copy; Numeric implies Copy. These are closed
language capabilities, not user-defined traits. An argument list is ordered and
explicit: `generic.call duplicate [i32]`. Ordinary callers supply concrete
scalars. Inside a template, arguments may forward its own binders:

```text
word twice generic [U] where [U Copy] [U -- U U] effects [] {
  generic.call duplicate [U]
}
```

Calling a template by its bare name fails. A type binder is scoped to its own
declaration and is not a value word. Duplicate/reserved binders, unknown or
repeated bounds, missing bounds, wrong argument counts and out-of-scope parameter
ordinals fail, including through constructed source ASTs. Value bindings cannot
shadow original template declarations. Generated symbols avoid source
declarations, parameters and nested bindings; spelling an internal name does
not grant access to a generated instance.

The canonical AST stores each binder's normalized fixed-size `CapabilitySet`
in `TypeParameter.bounds`. Integer includes Numeric and Copy; no scalar fact
implies Transfer or Share. Existing executable profiles still require exactly
one written Copy/Numeric/Integer bound. They reject empty, Transfer/Share and
other unsupported normalized sets before rigid primitive inference or the
scalar ownership marker. Their existing canonical single-bound tags remain
Copy=0, Numeric=1 and Integer=2.

The separate [standalone source-type component](type-context.md#authenticated-standalone-source-types)
accepts empty and multiple bounds on type declarations only. It does not admit
generic word bodies, an executable sharing profile or non-Copy word erasure.


## Universal validation and concrete verification

`parser::parse_source` returns source-only `SourceProgram` declarations,
`GenericWord`, `TypeExpr::Ground`/`Parameter` and `NodeKind::GenericCall`. Data
also retains a bounded constructor catalogue, `TypeExpr::Application` and
source-only symbolic record construction/projection. Existing
ground parser APIs reject template-bearing input rather than discarding it.
Executable `Type`, ordinary `Program` and KIR remain concrete.

`check::check_generic_templates` validates every template, including unused
ones, through the existing Checker block, primitive, branch, loop and bottom
rules. Resolver-minted binder identity consists of the original declaration
index and parameter ordinal. Equal binder spellings in separate declarations
do not identify the same type. Distinct rigid binders cannot unify merely
because their capability domains overlap; a rigid binder cannot become a
concrete type, even when its domain has one member. A flexible intrinsic
variable may attach to a rigid binder only when it admits the binder's entire
domain. Capability checks prove inclusion of that domain without narrowing it.

Consequently, `[T T -- T] { + }` requires Numeric, and
`[T U -- T] { + }` fails for independent Numeric binders. A literal `1` is i64:
`T Numeric [T -- T] { 1 + }` fails universal validation even if its only caller
selects i64. There are no generic literals or casts to a binder.

Templates are scalar-only in this initial profile: signatures, explicit type
arguments, resource builtin operations and helper interfaces cannot introduce
`Buffer<i64>` or affine resources. Ordinary concrete wrappers retain their
resource operations, and a scalar instance may preserve an untouched caller
prefix containing owned resources. Actual concrete ownership verification
remains necessary. A helper with a scalar interface may use resources internally;
the template must call it through an explicit signature and declared effects.
An inferred or effect-unannotated helper interface fails. Foreign calls require
`unsafe.call` and retain all six effects.

`CheckedTemplates` has private fields and borrows the exact source AST; it exposes
`source()`, `declaration_id(name)` and `required_effects(name)`. This witness
certifies universal template checking, not executable ordinary helper bodies.
The elaborator substitutes requested instances and removes generic calls and
template declarations. Every resulting ordinary function and concrete instance
then passes the normal source checker, KIR verifier, ownership verifier and
independent source/KIR effect comparison. A directly constructed ground AST with
a remaining GenericCall fails before execution or lowering.

Data universal checking constructs real solver applications with exact resolved
constructor identity and ordered rigid arguments. Construction substitutes the
constructor's field expressions; projection returns the substituted field type.
Constructor bounds are proved from the current declared assumptions, even in
unused templates. Grounds can decompose to a validated application for comparison
with symbolic terms. Different heads, argument order or rigid binders cannot
unify merely because fields or capabilities match. Flexible-variable links use
bounded direct/indirect occurs checks; exhaustion or rejection cannot publish a
partial link. Specialization substitutes nested expressions before selecting
ground instances. No symbolic application reaches executable KIR.

Template effects join the reviewed primitive effects over the complete admitted
operand domain. This finite effect union does not replace rigid body checking
with sample instantiations. Numeric division needs `trap`, even if only a float
instance is selected. Calls use declared interface bounds, so conservative
overannotation survives specialization and constant-evaluation restrictions.
A concrete float body's effects may be smaller than the template's upper bound;
its actual source/KIR reports must agree. Dead scalar paths retain name/type
validation and contribute no executed effects. Live recursive components and
loop backedges contribute `nontermination-possible`.

## Instance identity and recursion

A compilation selects instances by resolved declaration identity and ordered
ground arguments within its fixed language profile. It records the instance
before traversing its body, so repeated identical requests and same-key
recursion reuse the existing instance. Separate argument tuples remain separate
instances. The cache is local to one compilation.

Before expansion, a bounded symbolic walk starts at every template, including
unused templates, and follows the resolved mixed graph of generic and ordinary
declarations. It composes forwarded arguments along each path. Reentering an
active declaration requires exactly the same ordered symbolic tuple:

| Path | Judgment |
| --- | --- |
| `A[T] -> A[T]` | Allowed |
| `A[T,U] -> B[U,T] -> A[T,U]` | Allowed; the composition restores A's tuple |
| `A[T,U] -> A[U,T]` | Rejected with G005, even though the permutation has a finite orbit |
| `A[T] -> B[T] -> A[i64]` | Rejected with G005 |
| Data `A[T] -> A[Box[T]]` | Rejected with G005 |

The direct permutation is rejected universally even if a caller later supplies
equal ground arguments. Unused changing-key cycles also fail. An identical-key
cycle requires declared signatures/effects and does not prove termination.
Selected concrete dependency paths receive a separate depth check after cache
construction. Previously caching a leaf or both members of a recursive pair
cannot hide another instance level; ordinary helpers do not reset this count.
Reentering the identical active concrete function closes that path.

## Provenance and export policy

`CheckedProgram.generics()` exposes immutable `GenericProvenance`: source SHA256,
selected profile, resolved template declaration/name/span and binder constraints,
instance declaration/ordered arguments/generated symbol/template span, bounded
requesting call-site spans and caller identities, and logical usage counters.
Callers distinguish original functions from instances. Standalone spans/names
refer to that source directly. Modules retain originals through the accompanying
`source_identity()` declaration records and source-coordinate mapping.

`source_sha256()` always hashes one exact original text: the standalone input,
or the root unit for a module compilation. It is not the graph's cache key.
`source_identity()` distinguishes `Standalone` from `ModuleGraph`. The module
form exposes root ID, canonical unit records, every authorized route (including
unused routes), and original declaration names/ordinals with local and virtual
spans. Its versioned, length/count-framed `semantic_sha256()` binds that complete
source graph and selected profile. `locate(span)` returns a bounded
`SourceCoordinate` with source ID and original/virtual ranges for a valid module
span. Standalone identity uses its text digest and has no module unit table.
For Data, the module base identity has its own v2 encoding of constructor
origins and bounds, zero-arity type hashes/visibility and exact defining-unit
digests. Those unit digests bind symbolic fields, applications and written
visibility. A separate
`khan-data-constructor-source-identity` v1 domain binds that base digest and the
sorted final ground-instance hashes, including instances created by word
specialization. Standalone constructor compilation similarly binds the actual
original text hash to final instances. Original `source_sha256()` remains the
exact input/root text hash. Non-Data identity bytes remain unchanged.
Neither digest authenticates source or substitutes for the package
compiler/target cache key; see [module identity](modules.md) and
[package locks](packages.md).

Materialized AST signatures retain `SignatureOrigin::Specialized`. KIR retains
that origin, the declared effect bound and `export_allowed=false` in its complete
source-interface table. Specialized KIR requires the generic profile, a declared
bound and the private mask. C and Wasm ABI selection reject direct instance
exports with F006. An explicitly annotated concrete wrapper is the export
surface. Native normalization and transformations preserve interface policy and
reverify the actual concrete instructions. Relabeling origin alone does not
remove the private mask.

Raw KIR is trusted host-authored input. Reverification checks concrete types,
effects, resources and declared policy; it cannot authenticate historical source
text it was not given. A host that consumes a certificate and reauthors both
origin and export permission has requested verification of a different concrete
program. Immutable checked-source provenance and raw-IR consistency are separate
contracts.

The implementation authority is source forms in `src/ast.rs`,
the profile parser in `src/parser.rs`, the shared checker in `src/check.rs`,
the rigid solver in `src/infer.rs`, specialization in `src/generics.rs` and
concrete KIR verification in `src/kir.rs`. Rust's official
[ParamEnv explanation](https://rustc-dev-guide.rust-lang.org/typing-parameter-envs.html)
provides precedent for checking a body under its declared assumptions;
rust-analyzer's official [hir_def API](https://rust-lang.github.io/rust-analyzer/hir_def/index.html)
separately names `GenericDefId` and `GenericParamId`. These references explain
design precedents only. Khan's closed capabilities, rigid identities, recursion
and export policy are established by its own implementation and checks.

## Deterministic budgets and diagnostics

`generics::compile(source, limits, generic_limits)` accepts explicit
`GenericLimits`. Every requested generic limit must be positive; effective
values are capped as follows:

| Logical allowance | Default | Effective hard cap |
| --- | ---: | ---: |
| Parameters per template | 8 | 8 |
| Instances per declaration | 128 | 1,280 |
| Total instances | 1,024 | 10,240 |
| Selected instance depth | 32 | 128 |
| Specialized AST nodes | 100,000 | 1,000,000 |
| Specialization work | 1,000,000 | 10,000,000 |
| Logical copied metadata bytes | 1,048,576 | 16,777,216 |

Source/frontend, solver, effects and KIR limits remain independent. Source
declarations also obey `min(Limits.max_functions, 4096)` and elaborated functions
obey `Limits.max_functions`. Interface lengths obey
`min(Limits.max_stack_items, 65_536)`; AST traversal is capped at 256 and the
inherited effect traversal at 128. The symbolic declaration walk has a separate
4,096-frame ceiling.

Charges precede the corresponding copied interfaces, expansion, keys, symbols,
binding-state copies and provenance growth. Specialized node usage includes
every specialized body node, each input/output signature entry and the function
interface header; an empty wide-signature template is not a zero-node instance.
Repeated requests still charge lookup and call-site work. A fixed 512-byte
logical provenance allowance includes the source digest and headers, including
for empty source. Failed concrete checks have a separate bounded 4,096-byte
appended diagnostic-context allowance. These are logical budgets, not bounds on
heap residency, allocator capacity, process RSS or all compiler allocations.
Raising allowed limits may permit an exhausted input to finish, but cannot
change a completed program's judgment or recorded usage.

| Diagnostic | Meaning |
| --- | --- |
| G001 | Malformed generic declaration, argument, identity or helper interface |
| G002 | Rigid equality/capability failure or inadmissible substitution |
| G003 | Attempt to materialize an unresolved rigid type |
| G004 | Unsupported generic resource interface, argument or operation |
| G005 | Recursive reentry changes the declaration's argument tuple |
| G900 | Invalid generic limits or exhausted logical generic allowance |
| G901 | Unelaborated generic call at a concrete checker/lowering boundary |

Ordinary parser, type, effect, ownership and export failures retain their
existing diagnostics. Concrete call failures preserve the original source-call
span, diagnostic code and before/after stacks, and append the original template
name, ground arguments and template span under the separate context allowance.
Exhaustion or failed validation returns no checked-program certificate.

## Executable examples and remaining work

Save the first example as `/tmp/khan-generic-example.kh`. From the repository
root, these commands check and execute the actual reference route, evaluate the
pure wrapper, inspect concrete KIR and emit LLVM:

```sh
cargo build --offline --locked --manifest-path khan/Cargo.toml --bin khan
khan/target/debug/khan check /tmp/khan-generic-example.kh --language-profile annotated-generics-experiment-0
khan/target/debug/khan run /tmp/khan-generic-example.kh --language-profile annotated-generics-experiment-0
khan/target/debug/khan const /tmp/khan-generic-example.kh --function answer --language-profile annotated-generics-experiment-0
khan/target/debug/khan inspect /tmp/khan-generic-example.kh --kir --language-profile annotated-generics-experiment-0
khan/target/debug/khan build /tmp/khan-generic-example.kh --emit llvm --language-profile annotated-generics-experiment-0 -o /tmp/khan-generic-example.ll
```

Both `run` and `const` print `42`. Finishing same-key recursion also works:

```text
word descend generic [T] where [T Copy] [T i64 -- T]
  effects [trap nontermination-possible] {
  dup 0 > if { 1 - generic.call descend [T] } else { drop }
}
fn main() effects [host-io trap nontermination-possible] {
  42 4 generic.call descend [i64] println
  true 3 generic.call descend [bool] println
  1.5f32 2 generic.call descend [f32] println
}
```

The reference route prints `42`, `true`, `1.5` on separate lines. Existing
`tests/generics_frontend.rs`, `tests/generics.rs` and
`tests/generic_profile_gates.rs` exercise rigid unused-template checking,
specialization, quota boundaries, cache-independent depth, finishing recursion,
actual reference/native execution, and physical Wasm wrapper exports. Local
execution and emitted text do not qualify targets or establish MLIR validation.

Public template imports and module-bound declaration/binder provenance use the
implemented [module route](modules.md); package v3 binds the semantic profile
through its complete local graph. Ground parser routes still reject template
declarations, and a package override that conflicts with its manifest fails
P104. `tests/module_generics.rs` and `tests/package_profiles.rs` exercise actual
imports, source identity, profile-bound locks and concrete wrapper execution.
Independent review remains separate from these implementation checks.
Data `tests/constructor_frontend.rs`, `tests/constructor_solver.rs` and
`tests/constructor_generics.rs` exercise nested and phantom applications,
unused-body bounds, application equality/occurs checks, symbolic fields, repeated
DAG children and source-only/executable boundaries. Imported constructors and
actual locked-package reference/native/Wasm execution are covered by
`tests/constructor_modules.rs`. These extend the Data experiment, while the
annotated-generics profile retains its original scalar contract.

Data editor/REPL selection, implicit generic arguments, generic resources/loans,
owned aggregates, higher-order values, general JIT generations and unrestricted
polymorphic recursion remain required work. These checks do not complete the
full project or qualify a platform.
