# Thin editor integration

These adapters implement basic editing and explicit compiler-backed LSP sessions.
Runtime qualification is a separate gate: the harness must run with the actual
editors, reviewed clients, and the actual compiler. Source presence alone does not
establish a completed P007 qualification matrix or a release support claim.

## Bounded compatibility profile

| Component | Reviewed baseline | Boundary |
| --- | --- | --- |
| Actual Vim | Vim 9.2 with `+channel`, `+job`, UTF-8 encoding | Not Neovim; no Lua APIs or standalone JSON-RPC transport. |
| Vim LSP client | vim-lsp `faded7c4f3715556864db4d52c95696eaa88d07f` (master on 2026-12-10; the 12 editor cases re-ran green, `evidence/editors/runs-2026-12-10/lsp`; the source links below are permalinks at the originally reviewed commit `81481196`) | Separately supplied runtime directory; no dependency download/install in the adapter. |
| Emacs | GNU Emacs 30.2, bundled Eglot 1.17.30 and jsonrpc | Internal synchronization/process/version helpers are pinned to this baseline; external package overrides need a new review. |
| Khan language profiles | `legacy`, `row-effects-experiment-0`, `annotated-generics-experiment-0` | An explicit choice is mandatory; other profiles fail before startup. |
| Transport | Standard LSP over the trusted executable's stdio | Root scope and submitted text only; no directory graph, module discovery, build, or program execution. |

Reviewable upstream sources:

- [vim-lsp registration, request flushing, and callbacks](https://raw.githubusercontent.com/prabirshrestha/vim-lsp/81481196aa69036d6cdf96cd9374d4827a708ba4/autoload/lsp.vim)
- [vim-lsp client transport dispatch](https://raw.githubusercontent.com/prabirshrestha/vim-lsp/81481196aa69036d6cdf96cd9374d4827a708ba4/autoload/lsp/client.vim)
- [vim-lsp buffer/EOL snapshot rules](https://raw.githubusercontent.com/prabirshrestha/vim-lsp/81481196aa69036d6cdf96cd9374d4827a708ba4/autoload/lsp/utils/buffer.vim)
- [vim-lsp MIT license](https://raw.githubusercontent.com/prabirshrestha/vim-lsp/81481196aa69036d6cdf96cd9374d4827a708ba4/LICENSE)
- [Emacs 30.2 Eglot](https://raw.githubusercontent.com/emacs-mirror/emacs/emacs-30.2/lisp/progmodes/eglot.el)
- [Emacs 30.2 jsonrpc](https://raw.githubusercontent.com/emacs-mirror/emacs/emacs-30.2/lisp/jsonrpc.el)
- [Emacs 30.2 file visiting and mode-selection lifecycle](https://raw.githubusercontent.com/emacs-mirror/emacs/emacs-30.2/lisp/files.el)
- [Emacs 30.2 mode-hook/local-variable ordering](https://raw.githubusercontent.com/emacs-mirror/emacs/emacs-30.2/lisp/subr.el)

Only adapter code ships here. Upstream client code is not vendored. The runtime
harness records editor version output, compiler SHA-256, and the actual vim-lsp
source inventory. It requires `autoload/lsp.vim` SHA-256
`39be0e8f1d2d221bc117c84f40c103a826cdf1235a9bd9db0acb2d56321382aa`
as its reviewed core API compatibility pin. It separately records the review-target
revision, leaves selected commit provenance unverified, and hashes the bounded
inventory of the supplied tree (excluding `.git`). A matching core file does not
authenticate the rest of that tree or qualify the whole client. The operator must
verify the complete supplied archive/checkout against the exact revision first;
directory names never establish provenance. The inventory rejects symlinks and
oversized trees rather than silently omitting source files.

The reviewed source archive is pinned by commit and SHA-256 in
[`vim-lsp-pin-v1.json`](../../editors/vim-lsp-pin-v1.json): tarball
`ac3a1b2c70530915986b24985f48ef3e8e5751bd6bfd249d137aaf17e436ae25` for commit
`81481196aa69036d6cdf96cd9374d4827a708ba4`, extracted under the private
toolchains directory (`khan-offline-toolchains-2026-10-14/vim-lsp/src`). The
harness still performs no download; the operator fetches and verifies the archive.

## Trust and grants

The user must configure an absolute trusted executable and a literal argument
list, an explicit root URI, and an explicit profile. These are execution choices,
not source-file settings. No command is interpolated into a shell. Neither adapter
starts a server merely because a `.kh` file opens. No project config, modeline,
directory-local variable, unsafe local evaluation, automatic save, on-save format,
dependency fetch, build hook, or module-overlay discovery is added.

The mode disables source modelines/local evaluation. Emacs guards `.kh` visits
before mode selection, so a source mode cookie cannot bypass the policy. Only
that exact extension receives this early guard; other filetypes retain their policy.
The same extension-scoped denial is restored in `change-major-mode-after-body-hook`
before Emacs applies file/directory locals. It therefore survives explicit major-mode
changes as well as source reopening, without changing ordinary files' policy.
Emacs disables ordinary autosaving and buffer-local `auto-save-visited-mode`, which
would otherwise save directly to the original file independently of ordinary autosave.
Vim disables swap files and persistent undo for Khan buffers and
does not add any save or autosave action; separately installed
user autosave plugins remain outside this adapter's authority. The adapters cannot
sandbox an already trusted editor's arbitrary user configuration or plugins.
Use the clean-runtime harness to qualify the integration itself.

Each start authorizes exactly the current named buffer under the explicit root.
Other already opened buffers do not become sources. Starting another buffer needs
another explicit command. Profiles, command arguments, and root grants are copied
into a session. Changing configuration does not change that live session. Stop
before selecting a different profile, executable, or root; then start a new session.
There is no automatic reconnect configured by the adapter.

Only normalized local ASCII `file:///` URIs are accepted. Percent escapes, spaces,
non-ASCII path names, empty/dot path segments, backslashes, `?`, `#`, remote buffers,
and a trailing slash in the root are rejected. The opened document must be strictly
below that root. The root never grants disk reads. Use an explicit supported path;
the adapter does not invent escaping or widen the grant. Emacs additionally rejects
a root whose canonical Eglot URI differs, including symlink aliases.

This first profile does not expose module-overlay configuration. Multi-document
module grants remain a separately reviewed server capability. A root does not make
an importing source standalone-formatable. Such compiler failures remain errors;
no disk scan supplies the missing modules.

## Vim setup and commands

Supply the reviewed vim-lsp runtime directory separately. Put both runtime paths
in reviewed user configuration, before enabling filetype plugins:

```vim
set runtimepath^=/absolute/reviewed/vim-lsp
set runtimepath+=/absolute/khan/editors/vim
let g:lsp_auto_enable = 0
runtime plugin/lsp.vim
runtime plugin/khan.vim
filetype plugin indent on
syntax enable
let g:khan_lsp_command = ['/absolute/trusted/khan', 'lsp', '--stdio']
let g:khan_lsp_root_uri = 'file:///absolute/approved/source-root'
let g:khan_lsp_profile = 'legacy'
```

This is configuration to review and apply yourself, not an installer. The explicit
Khan plugin load registers filetype hooks even if Vim already loaded filetype
detection before this runtime was added. A `BufReadPre` hook disables modelines
before source loading; `.kh` registration outranks generic content-based detection.
Runtime loading does not register a Khan server. Without vim-lsp, filetype, syntax,
comments, and basic indentation still work; LSP startup reports the missing client.
Missing Vim channel/job support or the required version also fails clearly.

- `:KhanLspStart`: register with real `lsp#register_server`, copy the explicit grant,
  and activate real vim-lsp for this buffer.
- `:KhanFormat`: guarded asynchronous standard formatting of unsaved text.
- `:KhanLspStop`: revoke the buffer grant, discard pending edits, and stop its server.

The active buffer uses `khan.lsp<N>` as a per-session filetype, with Khan syntax and
the Khan ftplugin. This deliberately isolates vim-lsp's filetype-based allowlist;
registering a server for every `khan` buffer would silently submit unrelated files.
The server receives language ID `khan`. Stopping restores filetype `khan`.
Renaming, deleting, or wiping the buffer revokes its grant. Generic vim-lsp actions
cannot restart a revoked registration because its command callback returns no argv.
Inactive registrations remain client metadata because this reviewed vim-lsp has no
implemented unregister API. They are no longer allowed for any filetype.

Use vim-lsp's negotiated hover/navigation/completion/diagnostic display. Its default
diagnostic state/rendering remains upstream-owned; this adapter records compiler
diagnostic versions for synchronization and formatting guards. Full stale-diagnostic
UI qualification is not claimed by the smoke tests. Do not use unguarded generic
`:LspDocumentFormat` as a substitute for `:KhanFormat`.

## Navigation: definition, references and hover

The adapters add no navigation transport. Both clients use their negotiated
standard requests against the compiler server, which advertises
`definitionProvider`, `referencesProvider` and `hoverProvider` and never advertises
rename (see the [language-server contract](lsp.md)).

| Action | Vim (vim-lsp `81481196`) | Emacs 30.2 (Eglot 1.17.30) |
| --- | --- | --- |
| Definition | `:LspDefinition` (`lsp#ui#vim#definition`) | xref definitions (`xref-find-definitions`, backend `eglot`) |
| References | `:LspReferences` (`lsp#ui#vim#references`); fills the quickfix list | xref references (`xref-find-references`, backend `eglot`) |
| Hover | `:LspHover` (`lsp#internal#document_hover#under_cursor#do`) | `eglot-hover-eldoc-function` through eldoc |
| Rename | `:LspRename` sends nothing because rename is not advertised | `eglot-rename` signals before sending |

Both clients send `includeDeclaration: true`, so the binding itself is part of every
references list. Requests flush the unsaved buffer first. An invalid or stale
document returns `null`, which the clients show as "no definition/references"; they
never display results computed from older text. These requests only list locations.
The server returns no edit, and the adapters apply none: rename needs edit authority
this profile does not grant, so it stays refused.

## Emacs setup and commands

Load only the local mode from reviewed user configuration:

```elisp
(add-to-list 'load-path "/absolute/khan/editors/emacs")
(require 'khan-mode)
(setq khan-lsp-command '("/absolute/trusted/khan" "lsp" "--stdio")
      khan-lsp-root-uri "file:///absolute/approved/source-root"
      khan-lsp-profile "legacy")
```

Loading the mode does not load Eglot or start a server. `.kh` files select
`khan-mode` and receive comments, strings, keywords, and basic indentation.

- `M-x khan-lsp-start`: load the actual selected Eglot client, register its major-mode
  contact, and explicitly connect this granted buffer.
- `M-x khan-format-buffer`, or `C-c C-f`: guarded asynchronous standard formatting.
  The major-mode map remaps interactive `eglot-format-buffer` to the guarded action.
- `M-x khan-lsp-stop`: revoke the grant, suppress pending responses, and shut down
  the server. Killing the buffer or changing major mode also stops it.

`M-x eglot` without an existing explicit Khan grant reports that `khan-lsp-start`
is required. There is no `eglot-ensure` hook. A buffer-specific synthetic project
prevents Eglot from managing other open files. Its project-files method returns no
discovery list. The Eglot subclass preserves the upstream Flymake producer while
rejecting compiler diagnostic notifications from another URI/session/version.
No second linter computes diagnostics.

Connection setup dynamically denies file/directory locals and evaluation. A scoped
guard on the pinned workspace-configuration helper also prevents its temporary
buffer from evaluating directory-local code, including later explicit configuration
actions. Server `workspace/configuration` requests receive one empty object per
item without reading scope URIs or interpreting directory locals. Other Eglot server
classes keep their existing configuration behavior.

Khan stop hooks run at depth `-90`, before Eglot's depth-zero teardown removes the
current buffer's tracker where hook ordering permits. Kill-time teardown can still
detach that tracker. Stop resolves the exact source owner from the server, cancels
its idle-change timer, and flushes only if its tracker remains registered and managed
by that same server. It sends real `shutdown`/`exit` with public `jsonrpc-request`
and `jsonrpc-notify`, then uses the normal jsonrpc process cleanup/Eglot sentinel
path. It does not call `eglot--request`, whose implicit current-buffer flush is not
valid during teardown. Errors propagate; no tracker assertion or warning is hidden.

Pinned internals: `eglot--signal-textDocument/didChange`,
`eglot--track-changes-fetch`, `eglot--track-changes`,
`eglot--versioned-identifier`, `eglot--change-idle-timer`,
`eglot--workspace-configuration-plist`, `eglot--shutdown-requested`,
`track-changes--trackers`, and `jsonrpc--process`. Public Eglot registration,
connection, shutdown, capability, URI, and notification APIs otherwise supply the
client. The adapter does not implement an alternative transport.

## Formatting and diagnostics

Formatting requires negotiated `documentFormattingProvider`. Both commands submit:

```json
{"textDocument":{"uri":"file:///approved/current.kh"},"options":{"tabSize":4,"insertSpaces":true}}
```

Clients synchronize the full unsaved buffer first. The request binds buffer URI,
content, modification tick, wire version, copied profile/grant, and connection
identity. Vim uses the initialized-connection generation and compiler diagnostic
version received after vim-lsp flushes pending changes. Eglot flushes tracked changes
before capturing its actual document version and process object.

Only `[]` or one exact whole-document TextEdit is accepted. Bounds use UTF-16 code
units, including supplementary and combining characters, and the complete submitted
text's line endings. Partial, oversized, malformed, late, closed-buffer, switched-
buffer, reconnected, or revoked responses do not edit user text. New requests
supersede older pending requests. Suppression is client-side, not a promise that the
synchronous compiler interrupts active work. Errors remain visible.

An applied edit is a separate undo group and preserves cursor/view. No source file
is written. Vim retains EOL metadata; a returned trailing LF for a `noeol/nofixeol`
buffer is represented by an ordinary final empty buffer line, so text undo restores
the exact earlier snapshot. Emacs uses an ephemeral memory buffer for atomic text
replacement, not a temporary disk file. Source/replacement limits are 1 MiB;
protocol and compiler budgets may reject smaller escaped messages.

The supported scalar profiles do not admit Text/Bytes literals. Syntax highlighting
recognizes those lexical forms, but compiler diagnostics correctly reject their
semantic use (`TX001`). Tests preserve Unicode and written escape spellings in
comments and test this unsupported literal path as a real error.
Legacy also rejects experimental `effects` annotations. Initial saved fixtures use
the common unannotated `fn main(){}`; negative fixtures omit annotations in Legacy
so the asserted type/literal error is not masked by a profile-selection error.

Do not enable ALE LSP/CLI linting or Flycheck/lsp-mode alongside the selected Khan
owner. Vim refuses an already allowed LSP server or explicitly enabled ALE buffer;
Emacs refuses existing Eglot/lsp-mode/Flycheck ownership and uses only Eglot's Flymake
backend for the active buffer. Other trusted user configuration must honor the same
single-owner policy.

When LSP is deliberately unavailable, an explicit saved-snapshot fallback is:

```sh
/absolute/trusted/khan check /absolute/approved/saved.kh --diagnostics
```

This reads that authorized saved file through the real CLI. Its diagnostics are
**saved-snapshot diagnostics**, never unsaved buffer analysis. Record the file hash
and process exit/error output if retaining evidence. Stop LSP first to avoid duplicate
analysis producers. There is no automatic CLI linter or fake diagnostics fallback.

## Actual runtime harness

After the compiler and adapter source freeze, run:

```sh
python3 khan/editors/tests/run.py \
  --khan /absolute/already-built/khan \
  --vim-lsp /absolute/reviewed/vim-lsp-81481196aa69036d6cdf96cd9374d4827a708ba4
```

The runner creates private artifacts under `/tmp/opencode`. An optional `--output`
must name a new directory. It invokes `vim --clean -es -S ...` and
`emacs --batch -Q -l ...`, using the real clients and real stdio Khan process.
No network mock, client shim, installer, build, or download occurs.

Cases cover changed unsaved sources, semantic stdout before/after formatting,
byte-idempotence, Unicode/escape-bearing comments, a supplementary UTF-16 end bound,
named Copy/read/inout/sequential loan/take forms, actual invalid diagnostics,
unsupported literals, explicit startup/private root/profile, unrelated open buffers,
late typing and switched-buffer responses, grant revocation, undo/cursor behavior,
modeline/local-eval rejection, mode-only editing, and unchanged source disk hashes.
Emacs regressions include hostile mode cookies and directory-local eval with global
local evaluation enabled, later configuration dispatch, the real auto-save-visited
timer callback, and clean zero-status shutdown across stop/restart/mode-change/kill.
Kill regressions retain both current-source and unrelated-current-buffer contexts.
Directory-local denial assertions also mark each mode-change/reopen/kill stage;
the final marker-denial assertion remains required.
Missing prerequisites and test failures are errors, not successful empty runs.

Navigation cases run in every case/profile after the formatting cases, on a
separate `nav.kh` buffer. Expected positions come from whole-word searches of the
editor buffer, never from server output. The cases check definition of a parameter
use, a `let` use and a callable call, references to each (and, in the generic
profile, to a template and its binder), hover text, refused rename without a request
or buffer change, and `null` results on invalid source. Each editor writes
`navigation.json` per case; `results.json` records the check counts and receipt
paths.

The harness writes local version/source identities, bounded case stdout/stderr,
formatted fixture copies, and results. They may contain local paths and source text;
keep the directory private, review/redact before sharing, and delete it after the
evidence owner archives approved records. It does not upload telemetry.
Earlier failing runtime logs remain evidence; code changes do not turn those failed
or unexecuted cases into a complete qualification claim.

## Formatting and linting wiring

**Formatter.** The compiler formatter reaches both editors only through standard LSP
`textDocument/formatting` (`:KhanFormat`, `khan-format-buffer`), which formats the
unsaved buffer in memory with the session profile and applies guarded whole-document
edits. `khan fmt FILE` still writes to standard output and `--check` only compares;
it is not an editor transport (no stdin mode, no temporary-file adapter, no on-save
replacement), and it formats the Legacy profile only. The formatting cases of the
runtime harness above are the evidence.

**Linter.** The compiler's own diagnostics reach the editor through the LSP session
(vim-lsp / Eglot), which is the single diagnostic owner of a buffer. No lint rules exist
in editor code. When no LSP grant is wanted there is an explicit CLI fallback over the
**saved file**, in
[`autoload/khan_check.vim`](../../editors/vim/autoload/khan_check.vim) (`:KhanCheck`) and
[`khan-check.el`](../../editors/emacs/khan-check.el) (`M-x khan-check`, a Flymake backend):

- It runs `khan check FILE --diagnostics --language-profile P` from the user's explicit
  `g:khan_check_command` / `khan-check-command` (a trusted absolute executable plus an
  argument list, never a shell string) and explicit `g:khan_check_profile` /
  `khan-check-profile`. Buffer-local or file-local configuration is rejected.
- It starts only on the explicit command: no autocmd, `after-save-hook`, idle or
  mode-enable start. It refuses a buffer with unsaved changes (the quickfix title and
  Flymake source state the saved file path; a saved-file result is never presented as the
  current unsaved text), a buffer owned by an active LSP grant, and a missing or invalid
  configuration, all before any process starts.
- Output is bounded (1 MiB) and the wall time is 20 seconds (`g:khan_check_timeout_ms` /
  `khan-check-timeout` may only lower it); an overrun kills the process. Exit 0 requires an
  empty report, exit 1 a non-empty `khan-diagnostic-report` with `utf-8-bytes` spans; any
  other exit code, malformed or inconsistent report is a visible refusal (Vim error and
  `b:khan_check_status = 'refused'`; Flymake panic with an explanation), never a clean
  result and never a modified quickfix/Flymake state.
- Byte spans are mapped to the buffer's line/column in the editor (Vim `byte2line`,
  Emacs UTF-8 decoding of the saved bytes), including non-ASCII text and CRLF files.

`editors/tests/run_check.py` runs it in real Vim and Emacs for each supported profile
(valid, invalid, non-ASCII, CRLF source; unsaved, LSP-owned, relative/missing executable,
bad/missing profile, failing/lying/oversized/hanging compiler stubs; unchanged disk files;
no stray autosave/swap files; no directory-local evaluation; a timed-out checker process is
gone). Expected positions come from the editor buffer (`searchpos`, `search-forward`).
Retained receipts: `evidence/editors/check-v1/` (`manifest.json` lists digests).

These are bounded batch-editor smoke tests, not full interactive UI qualification,
all P007 matrix cells, alternate clients, all compiler limits, or all newline/Unicode
edge cases. Neovim, ALE as LSP owner, lsp-mode, lldb-dap/native debugging, ACP/agent
actions, remote servers, and extra language profiles remain proposed or separately
qualified. Debug-adapter and ACP-client status is recorded in their own specs
([dap](dap.md), [acp-client](acp-client.md)); nothing in this file qualifies them.
