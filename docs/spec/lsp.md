# Experimental memory-only language server

`cargo run --offline --manifest-path khan/Cargo.toml -- lsp --stdio` starts the
experimental synchronous language server. It implements a bounded LSP 3.17
profile over standard input/output. Standard output contains framed JSON-RPC
messages only. There is no telemetry, socket listener, filesystem scanning,
file writing, dependency fetching, build-tool execution, FFI invocation, or
program execution. EOF finishes an embedded finite session; editor clients
send `shutdown`, wait for its response, then send `exit`. An `exit` before
`shutdown` returns an error and the CLI exits unsuccessfully.

## Authority and compiler profiles

`initialize.params.rootUri` must explicitly grant a normalized local file URI,
for example `file:///project`. The server accepts opened document URIs strictly
below that root. URI paths are ASCII and reject percent escapes, empty path
segments, dot segments, backslashes, query strings, and fragments. This narrow
URI profile avoids decoding ambiguity. `rootUri` grants document identity
scope; it never grants filesystem reads. `rootPath` and workspace folders do
not supply additional authority.

By default each opened document is compiled independently through the real
module compiler's `allow_legacy_root` profile. Ordinary legacy `fn`/`word`
sources retain the existing checker behavior. Module-form single sources must
satisfy the module compiler's entry contract. Other opened documents do not
become implicit dependencies.

The default semantic profile is Legacy. An unpinned server may select
`initializationOptions.khan.languageProfile` once during successful initialize,
with exactly `legacy`, `row-effects-experiment-0`, `annotated-generics-experiment-0`
or, with explicit module grants only, `data-types-experiment-0` or
`shared-ownership-experiment-0`. The library
`serve_with_profile(reader, writer, limits, profile)` and CLI
`khan lsp --stdio --language-profile <profile>` pin the session profile before
protocol input. Initialize may confirm that pin; a conflicting value fails.
Unknown/duplicate CLI profile options or duplicate `--stdio` fail before input.
Unknown, non-string or malformed profile options and malformed grants reject
initialize atomically, without granting document authority or changing the
session selection. Document/module notifications cannot override it.

For a source-only generic document, this initialize request selects the profile;
each JSON message must use the normal Content-Length framing:

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "initialize",
  "params": {
    "rootUri": "file:///project",
    "initializationOptions": {
      "khan": {"languageProfile": "annotated-generics-experiment-0"}
    }
  }
}
```

Opening `file:///project/main.kh` with the following text produces clean compiler
diagnostics; navigation uses the original template, binder and call locations:

```text
word duplicate generic [T] where [T Copy] [T -- T T] effects [] {dup}
fn main() effects [] {21 generic.call duplicate [i64] + drop}
```

The successful initialize response records the selected name in
`serverInfo.languageProfile`. A matching CLI pin accepts the same request:

```sh
khan/target/debug/khan lsp --stdio --language-profile annotated-generics-experiment-0
```

An editor may explicitly grant a module overlay during initialization:

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "initialize",
  "params": {
    "rootUri": "file:///project",
    "initializationOptions": {
      "khan": {
        "rootModuleUri": "file:///project/main.kh",
        "modules": [
          {
            "uri": "file:///project/main.kh",
            "name": "app",
            "imports": {"util": "file:///project/util.kh"}
          },
          {"uri": "file:///project/util.kh", "name": "util"}
        ]
      }
    }
  }
}
```

The corresponding editor documents can contain
`module app; use util as u; fn main(){u.answer drop}` and
`module util; pub fn answer()->i64{42}`. Every granted source must have been
opened before the overlay can check successfully. Closing a required source
invalidates overlay analysis. Import routes refer only to declared, opened
URI identities; the server never loads implicit or transitive disk files.
The actual module resolver enforces declarations, import visibility, cycle
checks, source identity, stack typing, and ownership checks. This profile does
not load package manifests or infer package authority from a workspace path.

## Implemented messages

| Message | Behavior |
| --- | --- |
| `initialize` | Requires an explicit workspace root; advertises UTF-16 positions and exactly the features below. |
| `initialized` | Accepted as an ignored notification. |
| `shutdown` / `exit` | Implements the request-response shutdown lifecycle. |
| `textDocument/didOpen` | Holds versioned editor text in memory and checks it. |
| `textDocument/didChange` | Requires a strictly newer signed 32-bit version and full-document changes; sequential full replacements use the final text. |
| `textDocument/didClose` | Releases text, clears its diagnostics, and rechecks dependent overlays. |
| `textDocument/publishDiagnostics` | Reports bounded current lexical/syntax diagnostics and the strict semantic graph error, preserving stack/ownership context and owning URI. |
| `textDocument/codeAction` | Returns only recomputed compiler EOF repairs with current URI/version/snapshot identity and versioned workspace edits. |
| `textDocument/formatting` | Returns one profile-checked whole-document `TextEdit`, or an empty array only when valid source is already canonical. |
| `textDocument/completion` | Lists checked function/word declarations in the current module and public imported declarations under their written aliases; filters the current token prefix. |
| `textDocument/hover` | Shows checked source signatures, parameter modes and generic binder capabilities. |
| `textDocument/definition` | Resolves actual source calls, named parameters and generic binders to original name ranges in the owning source. |
| `textDocument/references` | Requires `context.includeDeclaration`; returns `Location[]` for original parameters, `let` bindings, generic binders and callable declarations, or `null` when the cursor is not on a checked source binding. |
| `textDocument/documentSymbol` | Lists checked function/word declarations with full declaration and name-selection ranges. |

Navigation follows immutable checked source provenance and SourceOrigin
identities; a bounded source catalog retains original declarations, including
unused generic templates. Source token spans refine declaration-name and binder
selections; source generic-call nodes resolve templates even without a selected
instance. Completion/symbol/hover output includes source templates and written
capabilities rather than generated specialization symbols. Named parameters
resolve before callable names and expose their actual modes/types. Local
bindings, keywords, comments and builtins do not receive invented function
definitions. Foreign declarations
can be inspected without binding or invoking their functions.

## Binding navigation and references

Definition, hover and references share one lexical binding index built from the
original parsed declaration nodes of the checked source; no second parser,
checker or filesystem read exists. Parameters are visible in the whole body. A
`let` is visible after it in its block and nested blocks. `if` branches and
`while` condition/body blocks fork scope as the checker forks its binding maps,
so sibling branches may reuse a name for distinct bindings and references never
merge them. A word that matches a visible local is a local use; any other word,
`unsafe.call` target or `generic.call` callee is a call site resolved through the
explicit module graph (alias-qualified names resolve only to public, opened
imports). Generic binders include their declaration, `where` clauses, interface
rows and `generic.call` argument lists, never the callee name, and a second
template that reuses a binder name is a distinct binding.

A callable's references cover every opened source of the granted overlay and
return the original URI and UTF-16 range. For `alias.name` only the `name` part is
ranged. Generated specialization symbols are never source references.
`includeDeclaration: true` adds the declaration name, otherwise it is omitted.
Results are ordered by source then offset. `null` means no checked binding:
keywords, builtins, comments, literals, and invalid, stale, closed or incomplete
source graphs. An empty array is a checked binding with no included location.
Data-family sessions are limited to `data-types-experiment-0` and
`shared-ownership-experiment-0` and require explicit module grants, because a data
source must be module-form. The catalog takes each declaration from the module
compiler's own parse (`CheckedPackage::original_declarations`), which already has
the data type context, instead of re-parsing a slice. A data module has no local
recovery report (the per-unit report would be the spec'd `M001`); the complete
graph compile supplies its first strict error. The binding index walks `if`/`while`
blocks, variant arms, shared-match bodies and `with` bodies, forking scope for
each as the checker does, and counts a generic binder wherever it is written in a
type argument group (`record.new Box[T]`, `generic.call f [T]`) as well as in the
interface. Record, enum and variant names are not navigable because checked nodes
carry only type and variant indices. Hover marks a generic interface type
application as `<type application>`.

Initialize refuses, with no document authority, the other data-family profiles
(`text-variants-experiment-0`, `active-variants-reference-v1`,
`text-views-variants-experiment-0`, `returned-loans-experiment-0` and the remaining
text/view profiles), the CPU profile, and a data-types or shared-ownership session
without module grants. The module compiler rejects variant operations in those
variant profiles with `M003`, and CPU sources do not yet check reliably, so no
reference answer could be built for them. A CPU task-scope or worker-reference node
that reached the index would fail the request instead of omitting names.
References never produce edits, commands or rename capability. Work, name and
`max_output_bytes` budgets apply as for other source features; exhausting the
location output budget returns an explicit error rather than a partial list.

Authorized generic imports obey the same explicit module grants and privacy
rules. Definitions return the original URI and UTF-16 source range, including
Unicode comments and original pre-mangling names. A generated symbol is never
presented as a source definition. Compiler diagnostics rewrite actual known
instance operation labels to original `generic.call` labels; unrelated user
names that resemble internal symbols remain unchanged. Additional rendered
diagnostic growth is bounded to 4,096 bytes, not a formatting-work or heap bound.

The server never returns semantic results from an invalid or incompletely
opened source graph. Invalid text returns empty completion/symbol lists and
null hover/definition results. Stale versions, duplicate opens, unsupported
incremental changes, and rejected edits invalidate affected semantic analysis;
`LSP0001` explains the synchronization failure. A newer valid full replacement
restores analysis. Accepted newer but invalid edits advance the held version;
older edits cannot restore a previously valid document. Diagnostics carry the
held editor version. A module failure is attached to its owning source rather
than copied into every dependent source's diagnostic list.

Positions and ranges use UTF-16 code units, including supplementary Unicode
characters in comments and lexical errors. LF, CRLF, and CR line endings are
recognized. Requests outside document/line bounds or inside a surrogate pair
return `InvalidParams` rather than clamping to another source position.

Diagnostic recovery uses the [bounded reporting contract](diagnostics.md).
Quick-fix literals are enabled only when initialize announces code-action
literal support and `workspace.workspaceEdit.documentChanges: true`. Otherwise
the provider is false and requests return no edits; diagnostics remain available.
A well-formed empty or unfamiliar kind list still supports literal actions.
Each action is recomputed from the current authorized source/profile and
contains a versioned text-document edit. Supplied diagnostic context must match
the current URI, version, snapshot hash, index and byte/range identity. Old or
forged context cannot choose replacement text. The server returns edits for
client review and never writes files, applies edits or executes code. This
negotiation follows the official [code-action contract](https://raw.githubusercontent.com/microsoft/language-server-protocol/gh-pages/_specifications/lsp/3.17/language/codeAction.md).

## Memory-only document formatting

Initialize advertises `documentFormattingProvider: true`. Formatting uses plain
standard `TextEdit` results and does not require literal code-action or versioned
workspace-edit capability negotiation. Requests have exactly these parameters:

```json
{
  "textDocument": {"uri": "file:///project/main.kh"},
  "options": {"tabSize": 4, "insertSpaces": true}
}
```

The URI must be authorized below the initialized root, currently open, and
opened with `languageId: "khan"`. Other existing analysis requests retain their
previous language-ID behavior. Full changes preserve the original document type;
close/reopen is required to change it. Formatting rejects unknown parameters,
document descriptor fields and options, missing or mistyped values, tab
indentation, and indentation widths other than four. Optional LSP whitespace
policies are not silently ignored or claimed: they are rejected in this subset.

The formatter uses the immutable current held version and full source snapshot.
Standalone input and output pass strict compilation under the session's Legacy,
row-effects or annotated-generics profile. Lexemes and comments come from the
existing token-preserving formatter, not recovered syntax or a second parser.
Invalid source, stale/invalidation state, unsupported profiles and budget failures
return errors without any edit; they do not return a successful empty array.

Explicitly module-granted documents fail closed, even when the opened module
graph is valid. Module/import-form standalone sources likewise cannot obtain
standalone formatter certification. This bounded subset does not format module
overlays, infer grants, load dependencies or certify a partial checked program.

A changed result contains exactly one edit from UTF-16 position `(0, 0)` to the
current document's EOF position. CRLF, CR and LF boundaries and supplementary
Unicode characters use the existing position index. `newText` is the entire
checked canonical source. An unchanged, valid document returns `[]`.
Source growth is bounded during formatting; exact escaped JSON text and response
envelope bytes are charged before constructing the edit. Output exhaustion does
not emit a partial edit or partial frame.

Authority, document-type and option errors use `InvalidParams` (`-32602`).
Compiler/synchronization, module-boundary and formatting budget failures use LSP
`RequestFailed` (`-32803`). Standard edits carry no version field: clients must
discard replies if their buffer changed after sending the request. This server
handles requests synchronously and does not claim active cancellation. It never
applies edits, writes sources or artifacts, or executes formatted programs.

## Protocol and resource limits

Content-Length measures UTF-8 body bytes. Header termination is CRLF CRLF.
Duplicate or missing lengths, oversized lengths, truncated frames, non-ASCII
headers, unsupported headers, and unsupported content types terminate the
session with a protocol error. The accepted optional content type is
`application/vscode-jsonrpc`, with absent charset, `utf-8`, or legacy `utf8`.
Malformed JSON and decoded duplicate object keys return JSON-RPC ParseError
`-32700` with a null ID. Invalid envelopes return `-32600`, unknown requests
return `-32601`, invalid request parameters return `-32602`, and requests before
initialization return `-32002`. Unknown well-formed notifications are ignored.
Formatting failures after parameter validation use `-32803` as described above.
Requests after shutdown receive an error. JSON batches are unsupported.

| Budget | Default |
| --- | --- |
| ASCII header | 4 KiB hard ceiling |
| Incoming JSON body | 1 MiB hard ceiling |
| JSON nesting | 32, shared parser hard ceiling 64 |
| JSON tokens | 100,000, shared parser hard ceiling 100,000 |
| Open documents / module grants | 64 hard ceiling |
| Feature symbol/qualified-name bytes | 256 (`max_name_bytes`) |
| Source text per document | 1 MiB frontend limit |
| Total held source text | 4 MiB |
| Compiler tokens / functions | 100,000 / 4,096 |
| Outgoing JSON body | 2 MiB hard ceiling |
| Completion construction | At most 4,096 items, bounded serialized item bytes |
| Work per semantic feature request | `min(frontend.max_steps, 10_000_000)` |

The library's `LspLimits` may tighten budgets. Compiler parsing, checking, and
resource lowering also use the existing frontend limits. Completion returns
an LSP completion list with `isIncomplete: true` when its item or byte budget
is reached; otherwise it returns the ordinary completion-item array. Other
oversized output frames fail explicitly before writing a partial frame.

Feature work covers the whole request, including original source catalog/token
inventory, name lookup, prefix matching, references, signature construction and
serialization. Names and prospective output are checked before construction or
copying; a catalog's successful creation does not exempt later work. Completion
truncation returns `isIncomplete: true` at its item/output allowance. Work or
name exhaustion instead rejects the feature explicitly. `max_name_bytes` is a
UI budget, capped at 256, not a new source-language identifier restriction: a
source-valid long name may retain clean compiler diagnostics while its feature
request fails. These are logical compiler/feature budgets, not physical heap/RSS
or wall-clock bounds.

## Evidence and remaining scope

`cargo test --offline --manifest-path khan/Cargo.toml --test lsp` runs real
Content-Length sessions through the production server. Coverage includes actual
stack and exclusive-borrow diagnostics, module ownership of definitions and
private symbol visibility, stale versions, closed documents, malformed JSON,
duplicate keys, framing/resource budgets, partial completion, foreign declaration
analysis, surrogate boundaries, and LF/CRLF/CR ranges. `tests/lsp_profiles.rs`
additionally covers atomic profile selection/pins, original templates/binders,
parameter modes, generic imports and independent feature/name/output work caps.
`tests/lsp_binding_navigation.rs` with the fixtures in
`tests/fixtures/lsp-binding-navigation/` covers references/definition for
parameters, sibling-branch `let` reuse, generic binders and call sites, alias
calls across granted modules, stale/invalid/closed sources, the output budget and
the refusal of data, variant, shared and CPU profile sessions. Real Vim 9.2 with
vim-lsp and Emacs 30.2 with Eglot exercise definition, references, hover, refused
rename and invalid-source `null` results through
[`editors/tests/run.py`](../../editors/tests/run.py); see
[editor integration](editor-integration.md).
The focused clippy check is
`cargo clippy --offline --manifest-path khan/Cargo.toml --test lsp --test lsp_binding_navigation -- -D warnings`.

This is local experimental tooling evidence for P007-T01. It does not establish
full language-server qualification or completion of P007: package/library
authority loading, incremental synchronization, rename, semantic tokens,
references for variant/shared/CPU-profile sources, real Vim/Emacs request
qualification of references, debugger/profiler integration, and editor extension
distribution remain outside this implemented profile.

Protocol contracts follow Microsoft's [LSP 3.17 specification](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/)
and its [official source](https://github.com/microsoft/language-server-protocol/blob/gh-pages/_specifications/lsp/3.17/specification.md).
