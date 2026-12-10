---
normative: true
language_profile: source-modules-experiment-0
date: 2026-10-11
---

# Explicit source modules

This experimental profile implements a bounded source-module layer over the existing lexer, parser, stack checker and ownership-verified KIR. It contributes to P001-T01/T04 and P007-T02. The Modules, visibility, packages RFC in the design plan remains open; this document does not accept that RFC or the language ADRs. Ordinary `compile(source)` keeps its existing grammar and acquires no filesystem authority.

## Source and graph contract

```khan nonexec reason="module fragment: needs the module loader with both files of this pair, which a single-source khan test cannot provide"
module app;
use numbers as n;

fn main() {
    9 n.square println
}
```

The separate source named `numbers` may declare:

```khan nonexec reason="module fragment: needs the module loader with both files of this pair, which a single-source khan test cannot provide"
module numbers;
pub fn square(x i64) -> i64 { x x * }
fn implementation_detail() {}
```

Every source starts with exactly one `module name;` declaration, followed by zero or more `use module.path as alias;` declarations and then function, word or unsafe C declarations. The explicitly selected Data profile additionally admits record declarations. `pub` applies to `fn` and `word`, including source-only generic words, and to records and their fields under Data. Headers cannot appear inside bodies or after declarations. Bodies are parsed by the existing parser, including scalar, buffer and explicit `unsafe.call` syntax; there is no second expression parser or type checker.

Module names, aliases, declarations, parameters and local bindings use `[A-Za-z_][A-Za-z0-9_]*` in this profile. Dotted `use` paths contain one or more such segments. The `__km_` prefix is reserved for internal names. Existing builtins, types and control/declaration keywords remain reserved; `module`, `use`, `as` and `pub` are additional contextual-header names reserved within this profile. Plain scalar compilation retains its prior dotted-identifier behavior.

`ModuleSource { id, name, text, imports }` supplies owned source bytes and an explicit permission map. `id` is an opaque unique source identity, independent of the declared module name. `imports` maps each allowed written module path to another supplied source ID. A `use` declaration must find exactly that route and an existing target. A route does not create an implicit import. Two dependency packages may both declare `module numbers;` because their IDs and authorized routes differ.

The package loader, separately, creates these maps from package manifests and direct dependency aliases. This compiler never reads directories, resolves URLs, downloads dependencies or infers a route from a filename. It does not grant transitive dependency visibility. All supplied sources are parsed and checked, including unused modules; an invalid unused source or import cycle fails the package. Import cycles, including self-imports, are rejected deterministically. Recursive calls within or across an acyclic import graph remain governed by the existing function/runtime rules.

## Names and visibility

Unqualified calls resolve within the declaring module. `alias.member` resolves only through an explicit local `use` alias, and the target must be a public function or word. There are no wildcard imports, reexports, overloads, imported bindings or multi-hop alias lookups. A private helper remains callable by its own module. Import aliases cannot collide with module declarations or local bindings. Original declaration, parameter and local names are checked for reserved words and module-level collisions before internal renaming.

Existing lexical scope and no-shadowing rules still apply. Each original local name receives the same internal name throughout its module, so renaming cannot hide duplicate live bindings. Distinct functions have independent environments, and mutually exclusive branch scopes may reuse a local name under the existing rules. Local variables in one module do not collide with unrelated declarations or foreign symbols in another module.

Function names and local names occupy separate internal prefixes with deterministic source-ID ordinals. The root entry remains `main`; other functions named `main` receive ordinary internal names. The executable root must declare its own ordinary `fn main()` with no inputs or results. An imported or foreign main cannot replace it. Source visibility is a static language access rule, not confidentiality against a host inspecting compiler data or native symbols. Package consumers must use the checked public-symbol map for foreign exports; a backend that cannot enforce the package export surface must reject that package route rather than expose all internal functions.

## Nominal Copy records

`ModuleLimits.language_profile = LanguageProfile::DataTypesExperiment0` enables
[Copy records](data-types.md) in the same authorized graph. Original tokens are
collected in two passes: all constructor headers first, then symbolic fields
and whole-unit bodies under one global source catalogue and ground table. Forward local and authorized imported types are
supported without flattening source text or cloning a type table per function.

A defining unit can declare:

```text
module geometry;
pub record Point { pub x i64, y i64 }
pub fn point() -> Point effects [] { 2 3 record.new Point }
pub fn sum(p Point) -> i64 effects [] {
    p field.get Point x p field.get Point y +
}
```

An app with an authorized geometry route can use:

```text
module app;
use geometry as g;
fn main() effects [trap host-io] {
    g.point field.get g.Point x println
    g.point g.sum println
}
```

The production module fixture prints `2`, then `5`. Records and fields are
private by default; `pub record` permits the imported type name and `pub x`
permits its projection. The app cannot read y or construct Point because
construction requires access to every field. Functions and templates execute
under their defining module's access rules. Public signatures and public fields
cannot expose a private constructor anywhere in a type expression, including
nested and phantom arguments; private fields may retain such
types in the compiler's complete descriptor graph. Visibility controls source
access, not artifact confidentiality.

Type names use exactly a written direct alias/member route. Private names,
transitive aliases, bare foreign module names and guessed internal symbols do
not grant access. Type, function, template, import-alias and binder collisions
reject before renaming. Every type and template is validated even when unused.
The merged table shares the six primitives; every ground signature, operation,
generic argument and descriptor edge refers to that same checked context.

Nominal identity uses the actual complete defining unit SHA-256 and original
record name, retaining field order. Source enumeration order and internal names
do not change it. Distinct source IDs containing byte-identical whole units and
the same record name fail M006 because the current nominal format cannot
separate their authority. Repeated aliases to one actual source share one type.
Private source witnesses recheck original module routes, record/field syntax,
visibility, descriptor identity and byte spans. Record ordinals remain separate
from function/template ordinals; raw AST metadata cannot mint source authority.

Generic record declarations use the same leading record/field `pub` rules:

```text
module dep;
pub record Box generic [T] where [T Copy] { pub value T }
pub word box generic [T] where [T Copy] [T -- Box[T]] effects [] {
    record.new Box[T]
}
```

An authorized `use dep as d;` permits `d.Box[i64]`, `d.Box[bool]` and nested
applications. Repeated aliases to the same defining unit reuse the constructor
and its ground instances. Each constructor retains its original declaration
ordinal; several instances do not create several source headers. All constructor
bounds/field expressions are checked even if the constructor is unused. Public
interfaces traverse both application heads and arguments, so `Tag[Secret]`
cannot hide a private type merely because Tag has no fields. Private-field
construction/projection remains available to defining functions/templates and
unavailable to imported callers. Original source witnesses independently
rederive constructor declarations and substituted ground layouts.

## Explicit generic templates

`ModuleLimits.language_profile` selects Legacy by default, or the separate
row/effect, [annotated generic](generics.md) or Data experiment explicitly. The generic
route retains source-only declarations and uses the existing `parse_source`
parser, rigid template witness, bounded elaborator and concrete source/KIR gate.
It checks every template in every supplied unit, including unused definitions;
an invalid unused template cannot disappear during resolution.

A public template is imported through an authorized route and written `use`,
with explicit `generic.call alias.member [arguments]` at the call site:

```text
module app;
use numbers as n;
fn main() effects [host-io trap] {
  21 generic.call n.duplicate [i64] + println
}
```

Its supplied `numbers` unit may declare:

```text
module numbers;
pub word duplicate generic [T] where [T Copy] [T -- T T] effects [] {
  generic.call private_copy [T]
}
word private_copy generic [U] where [U Copy] [U -- U U] effects [] { dup }
```

The template's own private helper resolves in its defining module. An importing
caller gains access only to the public template; it cannot directly call that
helper, an unauthorized transitive alias or an invented internal symbol, even
after a trap. Ordinary and generic declarations share duplicate detection and
the same visibility resolver. Original declarations, parameters, local names
and type binder spellings are checked before internal renaming. Binder ordinals
remain local to the declaration; equal spellings across units do not share a
type identity.

Canonical units are ordered by source ID; declarations retain source order
within each unit, with existing exact extern-prototype coalescing. The shared
checker assigns declaration IDs over that resolved source program. Each rigid
binder uses its resolved declaration ID plus local ordinal. Explicit type
arguments and forwarding follow the same capability/recursion contract as
standalone templates. `ModuleLimits.generic_limits` supplies specialization
budgets independently of module/frontend limits.

Public templates remain in source symbol provenance, but have no executable
function until a concrete instance is selected. `CheckedPackage::exported_symbol`
excludes source-only templates. Generated instances remain private, with durable
`SignatureOrigin::Specialized` and the KIR private export mask. Root-public
concrete wrappers and main supply the C/Wasm surface; public template visibility
grants source instantiation, not a direct ABI export.

## Foreign imports and ownership

An `extern c fn` declaration stays private to its source module. Only that module's explicit `unsafe.call` can refer to it directly; a public Khan wrapper can call it under the existing unsafe foreign contract. Identical external symbols may coalesce only when their scalar input/output types and modes agree exactly. Conflicting declarations fail even when unused. External declarations cannot be public or accessed through `alias.member`.

After name resolution, the compiler creates one AST and runs the existing checker and actual KIR verifier. Buffer parameter modes, moves, loans, cleanup and call effects are therefore checked across module boundaries by the same implementation as single-source programs. Name resolution never selects a candidate by trying ownership-changing interpretations. Unsupported foreign execution still fails before effects in reference, constant, MLIR and browser paths under their existing contracts.

For the generic profile this AST is a resolved `SourceProgram`; specialization
produces the concrete AST before ordinary checking and lowering. Templates in the annotated-generic profile keep
the initial scalar-only signatures, arguments and operation restrictions. Data
Copy templates may specialize to records and retain defining-module private
field access; Numeric and Integer bounds still reject records.
Ordinary resource wrappers retain the independently verified concrete ownership
contract.

## Budgets and diagnostics

`ModuleLimits` supplies frontend limits plus bounds on source count, total source bytes, total tokens and declared import edges. The implementation also bounds source identities, spellings, permission maps and graph traversal. Source IDs are sorted before assigning internal ordinals and virtual span ranges, so source-vector and permission-map insertion order cannot change resolution or diagnostics.

Each source occupies a disjoint virtual byte range. Every function, parameter and expression span is relocated before the existing checker runs. `CheckedPackage::locate` maps diagnostics back to the owning source ID and original half-open UTF-8 byte span. The virtual zero span is reserved for package-wide diagnostics; invalid or cross-source spans receive no invented origin. Internal names in diagnostic messages are translated back to their original source names. The checked package exposes immutable source/symbol provenance for downstream tools.

Generic template/binder spans and instantiation sites use those same ranges,
starting at offset one. `CheckedProgram.generics().source_identity()` exposes an
immutable `SourceIdentityKind::ModuleGraph`, root ID, ordered unit records and
declaration origins. Units retain source ID/name, original raw-text SHA256,
virtual range and every authorized route, including unused routes. Declaration
origins retain resolved name, original name/source ID/local ordinal and both
local and virtual spans. The bounded `locate(span)` view supplies a
`SourceCoordinate` with source ID and both coordinate ranges; malformed,
cross-source and global-zero spans have no invented source origin.

Its `semantic_sha256()` hashes the versioned
`khan-module-source-identity-v1` tag, root ID, selected language profile,
canonical unit count/records and declaration count/origins. Strings are length
framed and route lists have explicit counts, so changing unused routes or unit
boundaries changes identity without relying on ambiguous concatenation. Original
source text enters through each raw-text SHA256; the root text is not a synthetic
concatenation. `source_sha256()` continues to mean the exact original root text
hash. Standalone generics use `SourceIdentityKind::Standalone` and their single
text hash instead.

Data graphs use the distinct `khan-data-module-source-identity-v2` tag and encode
the actual Data profile. Their base digest binds ordered original constructor
origins and binders/bounds, plus zero-arity type hashes and visibility. Exact
original unit digests bind symbolic fields, applications and their written
visibility. Final specialization binds that base digest and sorted final
ground-instance hashes under
`khan-data-constructor-source-identity` v1. Original unit digests, declaration
ordinals and spans remain separate from the compilation-local constructor and
application indices. The annotated-generic v1 identity format
remains unchanged. The semantic source digest does not replace the package lock
or compiler/target cache identity and does not authenticate source authorship.

Module/header, visibility, graph and budget errors use the M-code family. Existing lexical, parser, type, ownership and runtime codes are preserved when mapped to source units. Strict compilation returns the first deterministic error. Separate [diagnostic reports](diagnostics.md) collect module syntax errors under explicit context without minting a checked graph for scalar/resource profiles; the [memory-only LSP](lsp.md) uses those actual module grants and original source mapping. Data package reports require the complete graph and report its first strict error; single-unit Data module reports return M001, so the memory-only LSP publishes no local report for a data module and reports the complete-graph error instead. Data REPL sessions remain unsupported. Data-types and shared-ownership LSP sessions are admitted only with explicit module grants; the checked package exposes `CheckedPackage::original_declarations()`, the exact declarations the module parser produced (original names and original-source spans, before renaming and relocation), so tools need not re-parse a declaration slice without the data type context. The headerless legacy-root route has none.

## Variants and shared handles in module graphs (Proposed; pending owner review)

This section records the behavior the code and tests already exercise; it adds no new language rule. It is Proposed text, not an accepted contract, and waits for owner review.

- Under `shared-ownership-experiment-0` a module graph admits `enum` declarations, `enum.new`/`enum.match`, shared-handle constructors and `shared.*.match` forms through the executable source catalogue. Whether an importing module may use an enum or one of its cases is decided by the module compiler's variant authority check, which rejects a private case with `M004`; this section does not restate case-visibility syntax. The fixtures are the module cases in `tests/shared_source_package.rs` and `tests/lsp_binding_navigation.rs`.
- Under `active-variants-reference-v1`, `text-variants-experiment-0` and `text-views-variants-experiment-0` a module graph rejects every variant operation with `M003` ("active variants require a distinct module/package contract"). Those profiles keep their single-source contracts in [active-variants.md](active-variants.md); this document proposes no module contract for them.
- Each arm of an `enum.match`, each shared-match body and each `field.with` body forks the lexical binding scope as `if` branches do, so sibling bodies may reuse a local name for distinct bindings. Enum, record and variant names are indices in checked nodes and are not bindings that tools can navigate.
- The CPU concurrency profile keeps its own gates; no language-server session or module navigation contract is proposed for it.

## Compatibility and alternatives

`ModuleLimits.allow_legacy_root` defaults to false. When explicitly enabled for exactly one headerless root with no import routes, non-Data compilation delegates to the existing single-source profile without inserting a synthetic header or changing spans. Data requires an actual module header and rejects this headerless compatibility route. This permits the package loader's original standalone v1 format to retain its existing main/signature behavior. Dependency graphs require the module profile.

Text concatenation was rejected because it loses source identity and leaks private names. Reimplementing expression parsing or ownership checking was rejected because the existing parser and verified IR already define those semantics. Allowing cycles, wildcard imports or automatic filesystem lookup would require additional contracts and is deferred. Internal symbol names and this experimental module syntax are not promised stable ABI or language-version commitments.

## Rule-to-test evidence

The current defaults permit at most 64 modules, 256 declared import edges, 4 MiB aggregate source and 100,000 aggregate tokens, alongside ordinary per-source frontend limits. A hard 4,096-entry bound applies to supplied permission routes. Source IDs are limited to 512 bytes before any diagnostic copies them; spellings are limited to 64 bytes. Aggregate budget failures have package-wide diagnostics. Duplicate IDs and invalid unit names are reported deterministically after bounded identity validation.

The executable fixtures in `tests/modules.rs` cover these rules:

| Rule | Fixture |
|---|---|
| Authorized direct public access, private and transitive denial | `public_imports_resolve_through_explicit_routes_and_actual_checker`, `private_members_transitive_aliases_and_missing_routes_are_rejected` |
| All-source checking, missing routes and cycle rejection | `all_declared_modules_cycles_and_import_permissions_are_checked` |
| Original-name protection, lexical scope and builtin alias separation | `original_names_and_lexical_shadowing_survive_mangling`, `alias_collisions_and_builtin_namespace_aliases_are_rejected` |
| Buffer modes, owned returns and moved-owner rejection across calls | `resource_modes_and_ownership_are_checked_across_module_calls` |
| Identical C prototype coalescing, conflicting declarations and private foreign access | `foreign_symbols_coalesce_only_exact_prototypes_without_leaking_visibility` |
| Original UTF-8 diagnostic ranges and runtime trap locations | `diagnostics_return_original_utf8_source_spans_and_runtime_origins` |
| Stable symbols, IR and invalid-input diagnostics under source reordering | `input_order_does_not_change_symbols_ir_or_diagnostics`, `invalid_units_have_order_independent_bounded_diagnostics` |
| Explicit entry/legacy/budget contracts and no accidental root lookup | `entry_legacy_and_resource_budgets_are_explicit`, `library_cannot_resolve_root_main_without_an_import_or_guess_internal_names` |
| Actual LLVM assembly, native linking and execution of public words plus owned buffers | `native_backend_executes_public_words_and_owned_buffers_from_modules` |

The native fixture compares actual executable output with reference execution (`14`, then `42`). `tests/module_generics.rs` additionally covers public/imported templates, private defining-module helpers, unused invalid bodies, isolated binders, source/declaration identity and unused-route sensitivity, original UTF-8 diagnostics, specialization limits and actual reference/native/Wasm wrapper execution. `tests/module_records.rs` and `tests/module_record_generics.rs` cover public/private record access, original nominal identity, forward/nested/empty records, imported Copy specialization, defining private-field authority and unused invalid declarations. Private tests in `src/source_witness.rs` check exact record/field tokens, visibility, separate type/function ordinals and fabricated-origin rejection. `tests/package_record_cli.rs` executes the locked Data Point graph through reference/native/Wasm and the production Worker, checking exact `2\n5\n` output and actual root-only physical exports. These are implementation checks; independent review is a separate gate. They do not establish package publication, a stable module ABI or completion of the broader module/package RFC or the 96 tasks/144 criteria. `tests/constructor_modules.rs` additionally exercises two/nested imported
instances, repeated aliases, private phantom-argument rejection, defining-module
field authority, unused constructor cycles/bounds and actual locked-package
reference/native/Wasm output `42\ntrue\n13\n`. Wasm execution uses the
production Node loader and admits only root scalar wrappers and entry.
Owning generic resources/aggregates, higher-order values, general JIT generations,
Data editor integration and platform qualification remain required.
