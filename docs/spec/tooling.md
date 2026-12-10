---
normative: true
language_profile: local-tooling-experiment-0
date: 2026-10-10
---

# Implemented local developer tools

These APIs operate on the actual implemented Khan grammar/compiler. The separate
[LSP profile](lsp.md) supplies scoped memory-only editor requests. These APIs do
not implement a network package resolver, public registry or full P007 qualification.

`check --diagnostics` adds [bounded structured reporting](diagnostics.md) for
standalone sources and locked packages. The [memory-only language server](lsp.md)
uses current compiler reports and negotiated versioned quick fixes. Strict
compilation, execution and formatter acceptance remain unchanged.

## Formatter

`tooling::format_source` first compiles the input. Invalid source returns its real diagnostic without producing a reformatted result. The formatter uses the actual lexer spans and copies each token's original spelling, including literal underscores and signs. It places braces on structured lines with four-space indentation and inserts token separators; comments from inter-token gaps retain their text. Comment line placement and surrounding whitespace may change.

The output is lexed again, its token-kind sequence must exactly match the input, and it must compile. Reformatting an already formatted file is idempotent. This is not formatting support for syntax the compiler does not accept. The normal source/token/nesting budgets apply; formatted text exceeding the source byte limit fails with `T001`. An internal token-preservation failure is `T002`.

The API returns text and does not overwrite files. `khan fmt file.kh` writes this result to stdout. `--check` compares it with the original bytes and fails as `T003` when they differ. Both commands leave the input intact. In-place formatting is outside this CLI subset.

`tooling::format_source_with_profile(source, limits, profile)` uses explicit
frontend `Limits` and exactly Legacy, RowEffectsExperiment0, or
AnnotatedGenericsExperiment0. Input and output compile under that same profile;
the lexer token sequence and original token/comment spelling remain authoritative.
The original `format_source` API and CLI keep default-limit Legacy semantics.
Unsupported formatter profiles return `T004`; no data, package, JIT, or module
formatting authority follows from this API. Output growth is checked before each
append, including indentation and comments, rather than after building an
oversized string. The memory-only LSP may further tighten the formatter output
allowance before constructing a standard whole-document edit.

## Private source package

`tooling::validate_manifest` accepts a deliberately closed TOML-compatible v1 subset. Every field appears exactly once; unknown fields, dependency tables, escaping, public publication and paths outside the package are rejected. Whole-line comments and blank lines are allowed. This is not a complete TOML parser.

```toml
schema_version = 1
name = "example"
version = "0.1.0"
entry = "src/main.kh"
publish = false
```

Package names contain 1–64 lowercase ASCII letters, digits, underscores or hyphens, starting with a letter. The version contains three unsigned decimal components, with no leading zero except `0`; prerelease labels are not yet supported. Entry paths are relative `.kh` paths without traversal, empty components, backslashes, drive separators or control characters. Every package remains private.

`tooling::create_project(path, name)` creates `Khan.toml`, a compiler-checked `src/main.kh` and `.gitignore` in a new directory. Existing paths are never replaced. No Git initialization, dependency download or publication occurs. Failed writes trigger cleanup only after this invocation successfully created the directory. Creation assumes the operator controls the destination parent; it is not a hostile same-user filesystem sandbox. Manifest errors use `T010`; filesystem creation errors use `T011`.

## Source tests and documentation examples

`SourceTest` contains a name, full source and independent expected stdout. `run_test_sources` runs the real compiler and reference evaluator with explicit `RunLimits`. Results carry pass/failure, actual output on completed execution, executed step count and any real compiler/runtime diagnostic. Wrong expected output is `T100`. A test passing does not qualify an entire language or environment profile. Runtime traps remain failed tests, even if earlier output happened.

`extract_doc_examples` finds every Khan fence outside other fences. A bare `khan` fence, or one declared `run`, is a complete program with `main` immediately followed, apart from blank lines, by an output fence; expected output is newline-terminated text and an empty output fence expects no bytes. ` ```khan check ` only compiles the block (fragments without `main`, declaration-only examples) and ` ```khan nonexec reason="..." ` is reported as not executed with its non-empty reason (at most 200 bytes). `profile=<name>` selects a language profile by its exact CLI name; the default is `legacy`, and a nonexec fence takes no profile. Only a run example may be followed by an output fence. Unknown attributes, a second mode, profile or reason, an unknown profile, an unpaired run example and unclosed fences fail as `T020`. There are at most 128 examples and 4 MiB of documentation input. Prose is not certified by running examples.

````markdown
```khan
fn main() { 42 println }
```

```output
42
```
````

No case is marked passed merely because the document compiles or contains a successful-looking transcript. `run_doc_examples` executes each run example under its declared profile and compares actual output (a mismatch is `T100`, a trap or compile error keeps its own diagnostic), compiles each `check` example, and only lists a `nonexec` example with its reason. `run_test_sources` remains the legacy-profile executor of `SourceTest` values for `khan test file.kh --expect`.

The CLI exposes `khan new directory [--name private_name]`, `khan test file.kh --expect stdout.txt` and `khan test file.md --doc`. `--doc` prints one line per example (`PASS`, `CHECKED` or `NOT-EXECUTED`, with line and profile; failures go to stderr as `FAIL`) and a summary `doc examples: declared=N run-passed=N check-passed=N not-executed=N failed=N`; the release report parses exactly these lines. Tests return a failing process status for compilation, runtime or output mismatches. Documentation with no Khan example at all fails with `T020` rather than reporting an empty successful suite; a page whose examples are all non-executable succeeds and says so in its summary. Input files must be regular files, with bounded UTF-8 reads: normal source uses the compiler byte limit, documentation uses 4 MiB, and expected output uses the evaluator output limit. CLI integration tests execute created sources and test both matching and deliberately wrong expectations.

## Local repository materialization

`tools/export_docs.py` builds the compiler and runs seven asserted reference
examples before writing a local documentation bundle. Other example sources are
explicitly listed as unexecuted. The default schema1 format requires an actual
Git baseline. Use `--local-source-v2` for a local schema2 bundle, including from an
exported compiler snapshot without Git metadata:

```sh
python khan/tools/export_docs.py /tmp/khan-local-docs-new --local-source-v2
```

Choose a new output directory. Relative paths are interpreted in the caller's
directory. Source-only identity hashes exact Unicode paths and bounded compiler
inputs; it contains no fabricated commit. Inventory collection rejects symlinks,
concurrent replacements and size/count exhaustion. The website accepts this
format only for local rendering; generic release/signing/artifact routes reject
it. The older schema1 identity encoding remains unchanged.

`scripts/export_repositories.py` (kept in the private design-record repository) consumes the future repository map and copies source into four local snapshots at a new destination disjoint from the original tree. It retains `design/docs/Khan_Plans_and_ADRs/` and `design/scripts/`, so the relocated real documentation checker continues to resolve its root correctly.

The export records source/destination hashes and file inventory, validates design links, runs the relocated checker, and only then atomically installs the staging directory with a no-replace operation. Existing destinations, symlinks, private-key markers, broken links, changing source bytes and unsupported atomic-install platforms fail closed. Build products, Git metadata, `.planning`, `.local`, dependency installs and named credential paths are excluded. In a Git checkout, untracked paths that Git ignores are also omitted (reported in the inventory's `excluded` list as `git-ignored file`/`git-ignored directory`); tracked files are never omitted by ignore rules, and a checkout whose ignore state cannot be read refuses the export. The inventory exposes unassigned source files and always states `separation_complete: false` and `publication_authorized: false`.

A repository entry in the map may carry `root_sources`, a list of source directories whose contents land at that repository's root (for example `repo-roots/design/LICENSES/Apache-2.0.txt` becomes `design/LICENSES/Apache-2.0.txt`). This is how license, security, contribution and conduct files reach `design`, whose other selections keep their workspace-relative paths. A root source must be a directory, obeys the same exclusion, ignore, symlink and case-collision rules as other selections, and is sealed in the inventory with the rest of the map.

Linux uses `renameat2(RENAME_NOREPLACE)` through Python's standard-library FFI; Windows rename's no-replace behavior is used there. Other platforms require a qualified equivalent. This is a local file-layout rehearsal, not remote separation, history export, secret-clearance certification or permission to publish. Filename/PEM exclusions are not a complete secret scanner. Originals remain in place and authoritative until a separate accepted handoff.

### Independently pinned verification and previous-pin rehearsal

New exports write inventory version 2. Its exact UTF-8 bytes are identified by
`snapshot_sha256` in the export command's JSON receipt. Retain that digest outside
the exported directory. Verification requires this independently supplied pin;
an inventory cannot authenticate itself. A digest proves identity against the
operator's retained pin, not authorship, secret clearance or authorization.
Version 1 archives remain untouched. Their missing sealed-map contract makes
this verification API explicitly unsupported; it never silently migrates them.

```sh
python3 scripts/export_repositories.py --source /path/to/workspace --destination /path/to/new-export
python3 scripts/export_repositories.py --verify --destination /path/to/new-export --snapshot-sha256 "$CURRENT_PIN"
python3 scripts/export_repositories.py --verify --destination /path/to/new-export --snapshot-sha256 "$CURRENT_PIN" --source /path/to/workspace
python3 scripts/export_repositories.py --rehearse-rollback --destination /path/to/new-export --snapshot-sha256 "$CURRENT_PIN" --previous /path/to/previous-export --previous-snapshot-sha256 "$PREVIOUS_PIN"
```

`verify_export(destination, expected_snapshot_sha256, source=None, map_path=None)`
first admits the inventory's exact pinned bytes, then validates its strict
consumer contract, sealed map text, classifications and all four trees. Absolute
paths, traversal, duplicate JSON fields, symlinks (including root ancestors),
case collisions, missing/extra files or directories, changed bytes and changed
executable state fail closed. Extra files fail even when the exporter would have
excluded their names from source collection. Only after full hash admission may
the existing relocated read-only documentation checker run. Verification disables
Python bytecode writes and rechecks exported bytes and paths afterward.

Receipts include `snapshot_sha256`, `map_sha256`, `source_sha256` and
`destination_sha256`. The map hash covers its exact original UTF-8 bytes. Source
and destination identities hash compact, sorted-key UTF-8 JSON arrays, ordered by
exact Unicode path; each entry has `path`, `sha256`, `size_bytes` and `executable`.
These identities cover classified exported regular files, not excluded build
products, workspace-only contents, historical revisions or unassigned contents.
The full inventory pin also binds unassigned paths, workspace classifications,
source-root provenance and recorded documentation validation.

Without `--source`, archived verification does not consult the original source
and reports `source_freshness: "not-checked"`. With `--source`, current map bytes,
classified file paths/content/executable state and unassigned path classification
must still match. Drift fails as a live-source freshness error; it does not
invalidate an otherwise intact archived snapshot. `--map` can independently check
a current map against the sealed map without requiring live source files.

`rehearsal_rollback(previous, current, previous_pin, current_pin)` verifies both
disjoint retained exports, compares their inventory entries, selects the previous
identity and verifies that selection again. It never restores authoritative
source, deletes or replaces an export, writes a pointer, enables workflows, or
changes credentials. Its receipt reports changed destination paths and both
snapshots' exact identities. `source_restored`, `outputs_modified`,
`handoff_complete` and `remote_rollback_qualified` remain false. This is a
previous-pin selection drill, not an accepted source handoff or remote rollback.

The owner-managed `.omp/` directory and `repomix-output.xml` aggregate are
explicit workspace-only classifications. Collection prunes them without reading
or copying generated contents. The exporter does not edit these paths or
`.gitignore`. The original integrated source remains authoritative. All export,
verification and rollback receipts retain `separation_complete: false`,
`publication_authorized: false` and `remote_operations: false`; narrow local
regressions do not complete P014-T01 or P014-T06.
