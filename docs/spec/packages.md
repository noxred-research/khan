---
normative: true
language_profile: private-local-package-0
date: 2026-10-11
---

# Experimental private local packages

This is the `private-local-package-0` source/lock profile for P007-T02 and the
bounded module slice of P001. It does not implement a registry, version-range
solver, download, build script, plugin, environment expansion or publication.
The package reader and resolver never run a command or consult a clock. The
caller explicitly supplies the workspace root and the compiler/target identity.

## Manifest and module routes

The filename is `Khan.toml`. Existing v1 manifests and projects created by
`tooling::create_project` remain supported as standalone single-source packages.
They do not gain dependency or module authority. A multi-package graph using
Legacy semantics uses v2:

```toml
schema_version = 2
name = "example"
version = "0.1.0"
entry = "main"
publish = false

[sources]
main = "src/main.kh"
helper = "src/helper.kh"

[dependencies]
math = "libs/math"
```

V3 uses the same explicit sources and dependency routes, with exactly one
additional required header field:

```toml
schema_version = 3
name = "example"
version = "0.1.0"
entry = "main"
publish = false
language_profile = "annotated-generics-experiment-0"

[sources]
main = "src/main.kh"
```

The three profiles admitted by v3 are `legacy`, `row-effects-experiment-0`
and `annotated-generics-experiment-0`. V1/v2 always select Legacy and reject a
`language_profile` field. V3 requires one known quoted value; missing, duplicate,
unknown or unsupported fields/profiles fail P201. Every transitive dependency,
including unused dependencies, must select the root manifest's semantic profile;
a mismatch fails P104. V3 Legacy may depend on v2 Legacy. V1 remains standalone.
The selected profile comes from the anchored root manifest, independently of
the caller-supplied compiler digest and target identity.

V4 retains exactly the v3 header keys and exclusively selects
`language_profile = "data-types-experiment-0"`. Every transitive dependency,
including unused dependencies, must also be a private v4 Data package. V3 Data,
v4 Legacy/Row/Generic, missing/duplicate profiles and unknown headers fail P201;
mixed dependency profiles fail P104. There is no schema downgrade or profile
flag override.

```toml
schema_version = 4
name = "app"
version = "0.1.0"
entry = "main"
publish = false
language_profile = "data-types-experiment-0"

[sources]
main = "src/main.kh"

[dependencies]
geo = "libs/geo"
```

The dependency must have its own v4 Data manifest. A written
`use geo.geometry as g;` accesses a declared public geometry module member through
that direct dependency route. [Data module rules](modules.md#nominal-copy-records)
control public records, private fields, construction and defining-module generic
authority. Captured original bytes retain nominal identity and visibility.

### Private source-sharing packages

Source sharing requires exactly `schema_version = 7` and
`language_profile = "shared-ownership-experiment-0"` in every package, including
unused transitive dependencies. Earlier schemas cannot acquire sharing through
a flag override. Source/module names, field visibility, defining-module generic
authority and root-public entry selection retain their original meaning.

`prepare_contract` checks immutable captured source and binds canonical nominal
descriptors, capabilities, declared generic expressions/bounds/effects, typed
KIR, exported signatures, returned payload paths and joint lifetime relations.
Canonical contract bytes do not encode allocation addresses, per-process type
nonces or `Debug` formatting. Failed preparation changes neither lock bytes nor
cache identity and publishes no artifact ABI. Filesystem freshness still
requires `verify_unchanged`; semantic preparation does not reread newer source.

Reference execution, explicit native LLVM/MLIR emission and the checked ORC API
reuse the prepared graph. `--target checked-jit` selects
`checked-jit-experimental-0` for lock/check preparation; package `run` retains its
existing reference semantics. Actual checked execution uses
`ScalarJit::compile_package` with a root-public scalar declaration or root
`main`. Private/imported declarations and flattened package symbols do not gain
standalone entry authority. Wasm, public C, foreign sharing and constant
evaluation remain closed. No target fallback changes these boundaries.


This is a closed TOML-compatible subset, not arbitrary TOML. Header fields must
appear exactly once. Modular schemas require a nonempty `[sources]` table; `[dependencies]`
is optional. Unknown fields/tables, duplicate keys/tables, arrays, interpolation,
escapes, inline tables, trailing syntax and `publish = true` are rejected.
Blank lines and whole-line comments are accepted. Versions retain v1's exact
three unsigned decimal components; no ranges, prerelease selection or implicit
`latest` exists. Source names and dependency aliases are basic ASCII identifiers.
The `entry` names one source-table key; it is not a guessed filename.

Source paths are relative to their package. Dependency paths are relative to the
explicit workspace root, **not** the current directory or the importing package.
For example, workspace `/work/tree`, package `/work/tree/app`, and dependency
`libs/math` select `/work/tree/libs/math/Khan.toml`. Paths cannot escape through
`..`, absolute selectors, symlinks, control characters, drive/URL syntax or
alternate physical aliases. The root package may equal the workspace only when
no nested dependency root is needed. Package roots may not nest: use sibling
package roots beneath the explicitly granted workspace.

Every modular source declares its matching module name. Local routes are exactly the
source-table names; dependency routes are `alias.module` for modules belonging
to that direct dependency. There are no implicit transitive routes or wildcard
imports. Repeated dependency aliases can point to the same canonical package
node; that node and its sources are loaded once. Distinct filesystem spellings
of the same file, including hard links, are rejected. Cyclic dependency graphs
are rejected even when a particular import is unused. Two distinct package
roots cannot declare the same package name and exact version.

All declared modules are checked, including unused ones. Every `.kh` or `.khan`
file under the package's declared source trees must appear in `[sources]`.
For `src/main.kh`, the source tree is `src`; declaring a root-level source makes
the package root its source tree. No `.gitignore` or hidden-directory rule drops
source inputs. Other regular non-source files are not language inputs. Directory
walking is bounded, and symlinks/special files in an inspected source tree fail.

## Bounded snapshots and file authority

`package::resolve` accepts absolute workspace/package roots, a `BuildIdentity`
and `PackageLimits`, returning a sealed immutable `PackageSnapshot`. Linux is
the initial filesystem profile. Directory handles anchor component-by-component
no-follow traversal; leaf reads are nonblocking, regular-file-only and bounded.
The implementation uses the maintained SHA-256 implementation in
`crate::digest`, never a shell hash command. File identities detect hard-link
aliases, replacement during reads and later source changes.

Budgets cover package/dependency depth and count, declared source count, directory
entries, individual manifest/source/lock bytes and cumulative source/input bytes.
Exhaustion rejects resolution; it cannot drop a dependency, source or diagnostic
and return a smaller successful graph. Names, versions, routes and graph order
are deterministic. Absolute installation paths, inodes, timestamps, environment
variables and clock values do not enter the lock or cache identity.

The snapshot retains exact manifest and source bytes and the root's selected
language profile. `language_profile()` exposes this immutable authority.
`compile(ModuleLimits)` requires that same profile; a mismatch fails P104 before
source checking. Compilation feeds captured bytes, the matching profile
and explicit import routes to the actual module resolver, which returns
the existing checked program for KIR/reference/native/Wasm consumers. Legacy
header omission is enabled only for an exact standalone v1 root. Source IDs and
original unit spans remain available for diagnostics; source text is not joined
or prefixed to fake a module declaration.

Data callers use `prepare_contract(&ModuleLimits)` to compile those captured
bytes once under their exact profile and limits, derive the semantic artifact
contract, and atomically replace the expected lock. The returned `CheckedPackage`
is reused for checking, execution or emission. No compilation cache, additional
source read or second whole-graph compilation selects the ABI. Preparation checks
captured content; `verify_unchanged` independently checks filesystem freshness.
An unprepared owning Wasm graph cannot pass `compile`: it fails P104.

`prepare_lock_contract` preserves capture-only locks when source compilation
fails, allowing diagnostics on invalid source. A successful semantic compilation
must derive and render its actual contract; shape, allocation or lock-render
failures propagate and cannot downgrade a valid owning graph to Copy. Failed
preparation leaves lock bytes, cache identity and prepared contract unchanged.
A capture-only lock does not authorize execution of invalid source.

Sharing deliberately has no invalid-source capture fallback:
`prepare_lock_contract` propagates every sharing compilation failure.
Descriptor-wide failures may lack a single source-body location; localized
ownership and recursive-relation diagnostics retain original source origins.


## Lock and target identity

`Khan.lock` uses a closed canonical tab-separated text grammar. Graphs containing
only v1/v2 manifests retain exactly their original `khan-lock-v1` records and
cache identity. Records pin the package profile, compiler SHA-256, target, root package,
every transitive package name/version/raw manifest digest, every declared source
name/path/byte length/digest and every dependency edge. A final SHA-256 binds the
preceding canonical records. No hash includes itself.

A graph containing a v3 manifest uses `khan-lock-v3`. It retains those exact
input/compiler/target/edge records, adds a `language-profile` record for the
root-selected semantic profile and appends schema version and semantic profile
to every package record, including v2 Legacy dependencies. The final graph hash
binds the complete canonical record text. Changing a profile changes
the manifest digest, lock and cache identity. A CLI flag cannot reinterpret an
existing lock. These content identities do not authenticate a publisher or
create filesystem or execution authority.

V4 Data graphs use `khan-lock-v4`, retaining those anchored input, package,
compiler, target, schema and semantic-profile records. They additionally record
`data-module-contract = data-modules-1`, `type-contract = ground-types-v1` and an
`artifact-abi` value selected by the actual target:

| Target | Artifact ABI identity |
|---|---|
| Reference | `reference-data-0` |
| Native LLVM | `native-llvm-internal-records-0` |
| Wasm, Copy-only ground records | `copy-records-wasm-0` |
| Wasm, owning ground records | `owning-records-wasm-0` |
| Native MLIR | `unsupported-data-mlir-0` |

These labels describe tab-separated lock records, not additional manifest keys.
The MLIR identity explicitly retains an unsupported backend rather than
substituting LLVM. Original type/visibility/source/route changes stale the lock;
compiler or target changes also change its identity. The `data-modules-1` marker
binds executable generic record constructor/application semantics. Earlier
`data-modules-0` Data locks fail canonical `--locked` validation; refreshing a
lock requires the explicit new-output lock operation. The ground-type v1
encoding and existing Copy artifact ABI identities remain unchanged. Existing v1/v3 lock and
cache formats retain their exact bytes. The Data compiler's separate v2 semantic module identity binds original
constructor origins, bounds, expressions and visibility, with a derived v1
identity binding final ground-instance hashes; neither it nor the
package key admits a Data executable cache or authenticates a publisher.

Source-sharing graphs use `khan-lock-v8`. The lock adds
`shared-source-modules-v1`, `finite-recursive-shared-descriptors-v1` and
`joint-source-owner-borrow-lifetimes-v1` contracts. Prepared storage records
`source-shared-semantic-v1`, exact hexadecimal semantic bytes and their SHA-256.
The selected target binds a separate artifact ABI:

| Target | Sharing artifact ABI |
|---|---|
| Reference | `reference-source-shared-v2` |
| Native LLVM / native MLIR | `khan-shared-native-v2` |
| Checked ORC preparation | `khan-shared-checked-jit-v2` |

Actual target layouts and generated glue/runtime identities participate in
native contracts. Lock validation recompiles captured source under the requested
limits and compares the complete contract; a matching hash alone cannot replace
that check. Old lock grammars do not gain sharing authority. Package cache
identity is not a transported executable-object cache or publisher signature.

The v2 sharing targets admit the distinct owned `Buffer<i64>` payload leaf.
Reference execution moves the original vector; compiled engines keep its
existing generation-checked ordinary-heap token. Shared native artifact
descriptors require version 2 and reject version 1 before publication.
Manifest 7, lock 8 and canonical semantic-format versions remain unchanged:
their exact artifact-ABI fields and compiler/runtime fingerprints distinguish
the new contract. No old-ABI fallback or Wasm authority is added.


Owning Wasm selection uses the final validated descriptor context, including
unused ground records and generated generic instances. It derives capabilities
and checks executable ownership shapes; text containing `Buffer` or an unused,
uninstantiated generic owner constructor does not select an owning ABI. Owning
locks add `ownership-contract` with value `owning-records-v1` and an
`owning-type-graph` SHA-256. The latter hashes the domain
`khan-owning-package-type-graph\0v1\0`, the little-endian 64-bit descriptor count,
and all final canonical ground-type hashes sorted lexicographically. Allocation
is bounded before retaining these hashes. The existing input records separately
bind visibility, declarations, source routes, profile, target and compiler.
Old v1/v2/v3 locks and v4 Copy locks keep their exact bytes. An old Copy lock or
forged ownership/ABI/type-graph record fails P205 for a prepared owning graph.
The actual emitted schema 3 ABI must match the prepared package contract before
build output is installed.

Validation compares the complete canonical lock bytes against the freshly
resolved snapshot. Unknown, duplicate, reordered or truncated records, changed
bytes, graph additions/removals, target changes and compiler changes all fail.
There is no unlocked fallback. Generating a new proposed lock is a distinct
explicit operation; a lock is content integrity, not publisher authentication.

Targets are separate identities: reference, experimental native LLVM, native
MLIR and Wasm. Checking can inspect any declared target without executing it;
execution/build must select the corresponding target and satisfy its existing
backend gates. Merely recording the MLIR target does not establish available
MLIR tools. GPU kernel/tensor packages and extra foreign C build inputs are not
silently authorized by this profile. A complete output cache must additionally
bind any separately granted backend/toolchain inputs; this package cache key
identifies the closed source graph, compiler digest and declared target, with
explicit schema/profile records for v3/v4 graphs and Data contract/ABI records
for v4. The generic compiler's separate
module source identity is not a substitute for this package/build cache key.

## APIs and output protection

Snapshots expose immutable input path/byte/digest getters, `root_source_id`,
`module_sources`, `is_legacy`, `language_profile`, `target`, `artifact_abi`,
`lock_bytes` and `cache_key`.
`validate_lock_bytes` validates an explicit in-memory lock. `load_lock` reads an
explicit confined lock file, validates it and adds it to the protected inputs.
`verify_unchanged` rereads the anchored input identities and exact contents;
`protect_output` rejects every manifest/source/loaded-lock path and hard-link
alias. `write_new` and `write_new_executable` stage bytes in an unnamed Linux
`O_TMPFILE` file. They set private 0600 or executable 0700 permissions on that
held file before installation. `linkat` follows its `/proc/self/fd` reference
into a held output-directory descriptor, atomically failing if the destination
already exists. No replaceable staging pathname supplies the installed inode;
closing an uninstalled anonymous file cleans up its storage. Filesystems without
the required unnamed-file operation fail explicitly. These operations follow
the Linux [open](https://man7.org/linux/man-pages/man2/open.2.html) and
[linkat](https://man7.org/linux/man-pages/man2/link.2.html) contracts.

Input and directory identities are rechecked before and after installation.
Captured source bytes remain immutable if a file later changes. A failure before
the link installs no output. If a post-link check fails, P206 reports that the
destination remains for inspection and is not admitted; cleanup never unlinks
a destination that could have been replaced by another caller. Source files and
several artifact names are not one filesystem transaction. If a later artifact
fails, earlier installed files also remain, and the overall operation must not
be reported successful. The caller controls the output directory; this is not
a sandbox against a hostile same-user process or a guarantee against subsequent
edits to installed files. CLI installation must honor every failure.

V1 migration is nondestructive: a proposed v2 manifest is returned as text for
review or a separately named new file. The helper does not replace `Khan.toml`,
source files or an existing lock, and does not invent module declarations.
Module-aware source edits must be explicit. No migration publishes a package.

These are local implementation contracts. Full package distribution, artifact
cache trust, target pruning, cross-platform filesystem qualification, registry
operations and the original plan's broader requirements remain open.

## Local CLI integration

The CLI accepts an explicit package directory, workspace and lock. Relative CLI arguments are anchored to the invocation directory; the resolver receives absolute roots and never guesses them. Lock creation and every artifact installation require a new output path. These forms have actual reference/native/Wasm integration coverage:

```sh
khan lock workspace/app --workspace workspace --target reference -o workspace/reference.lock
khan run workspace/app --workspace workspace --locked workspace/reference.lock
khan lock workspace/app --workspace workspace --target native-llvm -o workspace/native.lock
khan build workspace/app --workspace workspace --locked workspace/native.lock --experimental-llvm -o workspace/program.native
khan lock workspace/app --workspace workspace --target wasm32-web -o workspace/wasm.lock
khan build workspace/app --workspace workspace --locked workspace/wasm.lock --target wasm32-web -o workspace/program.wasm
```

The package argument in these forms names a directory within the declared workspace; choose the actual relative or absolute path for that tree. `check` and `inspect` accept an explicit target identity without executing it. `run` and `const` require the reference identity; `const` retains the same100k-step/1MiB default budgets as the single-source constant evaluator. LLVM/C-wrapper emission requires native LLVM identity; MLIR text emission requires native MLIR identity. Default native compilation invokes the existing MLIR gate and fails when actual tools are absent. No flag silently reinterprets a lock target or ignores a requested C export. Extra C translation units are unsupported until separately declared and bound build inputs exist.

V2/v3/v4 command entry selection uses only concrete root-public functions plus the root entry. C exports remain supported only under the existing scalar/resource contracts; Data C imports/exports, MLIR and checked JIT/cache admission reject explicitly. Public generic templates remain source interfaces; they and private generated instances cannot be selected directly for C/Wasm ABI export. Explicit concrete wrappers can call instances. Wasm embeds the same selected logical/compiled-symbol ABI in its hashed module and emits exactly those physical function exports; private module helpers remain internally callable. This is static/public surface control, not confidentiality against a host inspecting compiled code. Legacy v1 keeps its old single-source entry/export behavior and rejects module headers before applying that policy.

Data `check --diagnostics` uses the bounded whole-graph analyzer with a
report-only `analyze_package_with_checker` callback. After the analyzer's input,
work and retained-report allowances pass, its callback prepares the captured
semantic contract at most once. The CLI validates and loads the exact anchored
lock before writing any diagnostic report. Invalid source retains its captured
baseline lock and reports the compiler's actual diagnostic; a valid owning
program paired with an old Copy lock fails P205 with no report output. Mutable
diagnostic reports and trusted callbacks are not executable certificates.

Actual compiler work is staged in a private directory. Bounded regular-file reads feed the snapshot's descriptor-bound new-only installer after full input rechecks. Existing outputs remain untouched. A multi-file Wasm build can retain an already installed module when later metadata installation fails; the command returns failure and such partial output is not an admitted complete package. No rollback removes an ambiguous destination.

## Language-profile boundary

V1/v2 manifests bind Legacy language semantics and retain their original lock
format. They cannot acquire experimental semantics through a `ModuleLimits`
override: `PackageSnapshot.compile` rejects the mismatch with P104. V3 explicitly
binds Legacy, row/effect or annotated-generic semantics; v4 exclusively binds
Data. These selections bind manifests, transitive dependency compatibility, lock
bytes and cache identity. The CLI constructs ModuleLimits
from the verified snapshot; optional `--language-profile` only asserts equality
with that manifest selection, including on `lock`. Unknown or duplicate flags
fail. It performs no second pathname manifest read to select a profile.

Profile/source edits stale the canonical lock and cache. A snapshot still owns
its captured bytes/profile, but its anchored-input rechecks reject stale output
installation. Source/manifest/loaded-lock alias protections, descriptor-bound
new-only installation and the existing partial-output failure contract apply to
all schemas. No successful profile selection relaxes those protections.

For a one-source v3 example, save the v3 manifest above as `app/Khan.toml`
inside a fresh explicit workspace and save this source as `app/src/main.kh`:

```text
module main;
pub word duplicate generic [T] where [T Copy] [T -- T T] effects [] { dup }
pub fn answer() -> i64 effects [] { 21 generic.call duplicate [i64] + }
fn main() effects [host-io trap] { answer println }
```

From the repository root, with `package_workspace` set to that workspace's
absolute path, each output below must be new. The reference run, constant call
and native executable print `42`; inspection shows concrete KIR. The matching
profile flag on `check` is optional:

```sh
cargo build --offline --locked --manifest-path khan/Cargo.toml --bin khan
khan/target/debug/khan lock "$package_workspace/app" --workspace "$package_workspace" --target reference -o "$package_workspace/reference.lock"
khan/target/debug/khan check "$package_workspace/app" --workspace "$package_workspace" --locked "$package_workspace/reference.lock" --language-profile annotated-generics-experiment-0
khan/target/debug/khan run "$package_workspace/app" --workspace "$package_workspace" --locked "$package_workspace/reference.lock"
khan/target/debug/khan const "$package_workspace/app" --workspace "$package_workspace" --locked "$package_workspace/reference.lock" --function answer
khan/target/debug/khan inspect "$package_workspace/app" --workspace "$package_workspace" --locked "$package_workspace/reference.lock" --kir
khan/target/debug/khan lock "$package_workspace/app" --workspace "$package_workspace" --target native-llvm -o "$package_workspace/native.lock"
khan/target/debug/khan build "$package_workspace/app" --workspace "$package_workspace" --locked "$package_workspace/native.lock" --experimental-llvm -o "$package_workspace/program.native"
"$package_workspace/program.native"
khan/target/debug/khan lock "$package_workspace/app" --workspace "$package_workspace" --target wasm32-web -o "$package_workspace/wasm.lock"
khan/target/debug/khan build "$package_workspace/app" --workspace "$package_workspace" --locked "$package_workspace/wasm.lock" --target wasm32-web -o "$package_workspace/program.wasm"
```

The [module route](modules.md) admits public scalar templates and explicit
authorized imports under the generic profile. `tests/package_profiles.rs`
executes v3 row, local generic and imported generic packages through actual
reference/native/Wasm routes; it checks physical wrapper exports, strict profile
selection, stale-input rejection and exact v1/v2 lock bytes. This is local
experimental evidence, with independent review separate from implementation
checks. `tests/package_records.rs` additionally checks v4-only admission, exact
contract/ABI lock records, visibility/source/route/compiler/target tampering and
anchored symlink/hardlink/special-file/input protections.
`tests/package_record_cli.rs` executes the Data Point graph through actual
reference/native/Wasm and the production Node loader/Worker with exact `2\n5\n`
output. Default Wasm exports include only eligible root-public scalar wrappers
and main; record/resource/multiple-result interfaces, imported helpers and generic
instances remain physically hidden. Explicit unsupported selections fail B008
before output installation, with existing inputs and outputs preserved.

`tests/constructor_modules.rs` additionally creates actual private v4 packages
with imported Box constructors and nested applications. Reference, native LLVM
and Wasm CLI artifacts print `42`, `true`, `13` on separate lines. The production
Node loader independently verifies nominal argument descriptors and physical
exports containing only the root entry. This does not grant a public aggregate
ABI or relax anchored-input/output protections.

Buffer-backed generic owning records now execute through real locked private
reference/native/Wasm packages; [owning package tests](../../tests/owning_package.rs)
and [CLI tests](../../tests/owning_package_cli.rs) cover schema 3 loaders/Workers,
helper privacy, diagnostics, tampered contracts and unchanged Copy controls.
Partial aggregate ownership, additional resource families, higher-order values, general JIT generations,
Data editor integration, distribution and platform qualification remain required. No full task/criterion or Proposed ADR is closed by these checks.


## Derived partial storage locks

Manifest schema 4 continues to select `data-types-experiment-0`; it gains no
new language-profile field or caller-selected storage mode. Lock version 5 is
used only when the captured checked package's verified KIR contains partial
record take, init or replace instructions. Source spelling, a caller Boolean,
and a supplied digest cannot select these semantics. The package prepares a
closed descriptor from the sealed canonical type context, including unused
ground declarations and generated generic instances. Physical descriptor and
layout limits must pass before the contract is bound atomically.

A partial lock retains the existing Data module and ground-type records, then
binds `storage-contract\tpartial-records-v1` and
`partial-type-layout\t<layout SHA-256>`. The latter is the exact descriptor
layout digest, including canonical nominal identities, ordered field edges,
wire structure, storage semantics and bounded runtime limits. It matches the
schema 4 Wasm artifact's embedded and sidecar ownership contract. Artifact
identity is `partial-records-native-0` for native LLVM,
`partial-records-wasm-0` for Wasm, `reference-data-0` for the reference evaluator,
and `unsupported-partial-mlir-0` for the unsupported MLIR target. Unsupported
MLIR and C adapter emission remain explicit errors; a lock grants no backend
or foreign-interface admission by itself.

Captured source/module routes and public declarations, manifests, compiler
identity, target, language profile and partial layout bind the canonical lock
and graph cache key. Any drift invalidates the lock. A fresh snapshot must
prepare its semantic contract before validating an existing partial lock or
compiling partial KIR. Compilation uses captured bytes, while lock loading and
output installation separately recheck anchored filesystem inputs. Explicit
Wasm export selections remain per-build output choices: they are checked
against the captured root-public surface and physically hide unselected
functions. There is no persistent package artifact cache keyed only by the
source graph; any future artifact cache must additionally bind its exact
validated export mapping and emission settings.

Preparation uses the caller's exact compiler limits and manifest-bound profile.
A profile mismatch, compiler resource-limit failure, descriptor/layout failure,
or lock rendering failure cannot downgrade a partial package to the previous
capture contract. Failed preparation leaves prior lock bytes, cache identity and
prepared authority unchanged. Invalid source may still produce its original
capture-only lock for diagnostic tooling; this grants no partial or executable
artifact authority. V1/v2/v3 and v4 Copy/whole-record packages retain their
original lock bytes and meanings. Wasm schemas 1/2/3 remain unchanged; the new
lock encoding does not reinterpret any existing manifest or artifact schema.


## Text/Bytes manifest 5 and semantic lock 6

Manifest schema 5 selects exactly `text-bytes-experiment-0`, retains the explicit
source/dependency inventory and requires `publish = false`. Manifest numbering
is separate from Wasm artifact schema 5. Earlier manifests and lock formats keep
their meanings and valid bytes.

`khan-lock-v6` first records capture-only source authority, without an artifact
ABI. Semantic preparation derives `text-bytes-records-v2` from the actual checked
source graph and sealed KIR. It binds the complete KPT2 layout (including unused
and instantiated declarations), bounded streamed KIR digest, root public/main
export surface, compiler and target identity, and every requested frontend,
generic, module and package limit. All fields and the new lock/cache key are
prepared before snapshot replacement. A failed or changed-limit preparation
leaves previous authority intact. Source errors may support diagnostic capture;
resource/work/capacity errors, including compiler-wrapped resource diagnostics,
propagate unchanged and do not become successful capture.

Prepared target ABIs are `reference-text-bytes-0`, `octets-native-0` and
`text-bytes-wasm-0`; native MLIR rejects P104. Runtime grants pin the reference
1,000,000-step ceiling and native/Wasm octet/storage ceilings. Text package
`run`/`const` cannot increase that reference grant through `--steps`; a larger
request rejects P104 before entry/output. Smaller requested budgets remain
usable. Existing Data/Legacy execution policies are unchanged. Source, target,
profile, layout, KIR, exports, limits or runtime drift rejects rather than
selecting an older ABI.

Wasm output retains the exact schema-5 embedded record/sidecar and exports only
eligible root-public scalar wrappers. Owned helpers and imported/private symbols
stay internal. Defining-module authority still governs field projection. No new
public C/JS resource-token, borrowed-return or richer aggregate ABI is granted.

Lock/cache preparation is atomic in memory. Output installation retains anchored
new-path staging and freshness checks; separate artifact and sidecar filenames
are not one filesystem transaction. Preflight drift creates neither output.
A post-install race is unadmitted and retained for inspection under the existing
rule against unlinking a pathname another writer may have replaced. No broader
filesystem atomicity or release qualification is implied.

[Source authority tests](../../tests/text_package.rs) and
[actual CLI package tests](../../tests/text_package_cli.rs) cover these contracts,
manual Unicode/NUL output, consuming decode failure, reference/native/Wasm/Worker
execution, budget closure and canonical repository paths. Full original language,
browser, package and release qualification remains required; work stays local.

## Macro-derived modules (P007-T02/T04)

A schema 2 or later manifest may declare that a module is the output of the
isolated macro engine ([macros](macros.md)). Two optional tables carry the
declaration; `[generated]` names the receipt and `[grants]` is the complete list
of generator authority the package accepts:

```toml
[generated]
main = "src/main.macro.json"

[grants]
main.generator = "khan-macros-1"
main.isolation = "observed-bwrap"
main.worker = "<sha256 of the reviewed khan-macro-worker>"
main.bwrap = "<sha256 of the reviewed bwrap>"
main.seed = "7"                 # or "none"
main.limits = "default"
main.input.ten = "tokens:<sha256>"
```

`main` must be a declared `[sources]` module whose file is exactly the receipt's
expanded source. Every grant field except `input.*` is mandatory; a missing or
unknown field, an unsupported generator, `limits` other than `default`, a worker
or bwrap pin that does not accompany `observed-bwrap` (and only it), or a grant
naming a module with no `[generated]` entry is P208. A malformed table, a
receipt path that is not a confined `.macro.json`, or a v1 package using the
tables is P201/P202.

Resolution reads the receipt written by `khan expand` and its three sidecars
(`request`, `manifest`, `span_map`, which must be sibling files named by the
receipt) as binary `Evidence` inputs. They count against the package source and
total byte budgets and are re-read by `verify_unchanged` like every other input.
It then rejects with P207 unless all of these hold:

* the expanded source, span map, request and manifest bytes hash to the
  receipt digests, and the receipt's derived-source-bundle digest recomputes over
  the four captured artifacts;
* the request is canonical, its declared inputs still hash to their pins, and its
  original source hashes to the receipt source digest;
* the request's compiler identity is the receipt's and is the compiler of this
  build, so a package expanded by a different compiler must be re-expanded, and
  its language profile is the package profile;
* the generator manifest agrees with the request and receipt on generator,
  compiler, profile, source id, every digest, the seed, `external-generators
  not-executed-by-this-engine`, and each recorded input.

Anything the evidence carries beyond the grants is P208: a request seed other
than the granted seed, an input that was not granted or whose kind/digest
differs, a granted input absent from the request, budgets other than
`MacroLimits::default()` (so a package cannot accept an enlarged budget by
omission), a different isolation claim than the granted one, a worker or bwrap
identity that is not the pinned reviewed one, or a receipt with
`publication_authorized` true.

The lock keeps its existing version header. Each derived module adds one
`generated` line (package, module, receipt path and digest, bundle digest,
generator, compiler, isolation, worker, bwrap, request, original-source,
expanded, span-map and manifest digests, seed, `not-executed-by-this-engine`) and
one `grant` line per input (with the generator's own used/unused record) after
the package's `dependency` lines. Because the cache key is the digest of the lock
text, changing any bound artifact, any grant, the compiler or the original source
changes the lock and the cache key, and a stale lock fails P205.
`PackageSnapshot::derived_modules()` exposes the bound records and `khan lock`
prints one `bound macro-derived module` line per module.

Independent rederivation (opt-in). Resolution itself never runs a generator, a
process or a macro, so by default it shows only that the evidence is exactly
bound and within the grants. `khan lock|check|run|build PKG --workspace W
--rederive REVIEW.json` additionally re-runs, for every derived module, the
canonical request captured in the bundle through the reviewed worker in a fresh
bwrap sandbox (`IsolatedExpander::rederive_bundle`, the `macro-identity`
descriptor supplies the worker and bwrap pins) and requires the expanded bytes,
the span map, the request and the derivation part of the manifest (everything
before `os-isolation`, minus `from-cache`) to be byte-identical. A bundle whose
digests were rewritten consistently around forged output or a forged derivation
record passes the binding checks but fails here with MX622 and nothing is locked
or run; the descriptor must name this module's compiler (MX602), the primary
descriptor must be the granted worker and bwrap: a fresh run by any other build
violates the pin (P208) even when it reproduces the bundle, and a package with no
derived module is a P201 usage error. Adding `--rederive-verifier REVIEW2` runs a
second reviewed descriptor as an independent check
(`IsolatedExpander::rederive_bundle_cross_checked`): its worker bytes must differ
from the primary's (a copy of the same binary is the same build and is refused
MX602), it must also reproduce the captured bundle byte for byte, and the two
fresh expansions must agree (MX622); `--rederive-verifier` without `--rederive`
is P201. It needs Linux/glibc and bwrap (MX601
otherwise, no unconfined fallback). It is only as strong as the reviewed worker:
a compromised worker can lie consistently, which the second, separately built
verifier narrows (two builds of the same source must both agree; a flaw in the
shared source or compiler toolchain would still be shared by both). The
rederivation also depends on the descriptors being independent of the bundle's
author.

What the binding does not do. The sandbox's own `limit` and namespace lines are
bound only through the manifest digest, not individually granted. The original
source and inputs must live outside the package source roots (an extra `.kh`
there is an undeclared source, P203) and a bundle larger than the package
per-source budget is P200. A failed or refused `khan expand` publishes no bundle
(the CLI and the expansion cache publish nothing on failure), so a package
declaring it cannot resolve.

[Package macro provenance tests](../../tests/package_macro_provenance.rs) cover
these rules with bundles produced by the real isolated CLI.
