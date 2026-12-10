# Khan editor adapters

Thin actual-Vim/vim-lsp and GNU Emacs/Eglot adapters. The compiler owns analysis,
diagnostics, and formatting. No installer, second LSP client, formatter subprocess,
agent protocol, or project command runner is included. Debugging is a separate,
explicit opt-in launcher (see Debugging below).

Definition, references and hover use the clients' standard negotiated requests
(`:LspDefinition`/`:LspReferences`/`:LspHover`, Eglot xref and eldoc); the adapters
add no navigation transport. Rename is not advertised and stays refused. The vim-lsp
source archive is pinned in [vim-lsp-pin-v1.json](vim-lsp-pin-v1.json).

See [editor integration](../docs/spec/editor-integration.md) for trusted setup,
commands, version pins, grant lifecycle, limits, and the runtime harness.

Directories:

- `vim/`: runtime directory with an explicitly loadable `plugin/khan.vim`, `.kh` filetype, syntax, basic indentation, and
  explicit `KhanLspStart`, `KhanLspStop`, `KhanFormat` commands.
- `emacs/`: `khan-mode.el`, with `.kh` major-mode registration and explicit
  `khan-lsp-start`, `khan-lsp-stop`, `khan-format-buffer` commands.
- `tests/`: real-editor scripts and an orchestrator. Tests require a previously
  built compiler and a separately reviewed vim-lsp source directory. They never
  download dependencies or build the compiler.

Runtime qualification is separate from source implementation. A failed or
unexecuted harness run is not editor support evidence.

## Linting and formatting

Formatting and compiler diagnostics come through the LSP session (`:KhanFormat`,
`khan-format-buffer`; vim-lsp/Eglot diagnostics), the single owner of a buffer. Without
an LSP grant, the explicit saved-file fallback `:KhanCheck` (`g:khan_check_command`,
`g:khan_check_profile`) and `M-x khan-check` (`khan-check-command`, `khan-check-profile`;
`editors/emacs/khan-check.el`, a Flymake backend) run `khan check FILE --diagnostics`.
It never runs automatically or on unsaved text and refuses beside an LSP grant; see
[editor integration](../docs/spec/editor-integration.md#formatting-and-linting-wiring).
Run it with `tests/run_check.py` (`--khan <built compiler>` and optionally `--vim-lsp`).

## Debugging

Explicit, opt-in launchers for the Khan DAP adapter (`khan dap`, reference evaluator,
not native debugging): Vim 9.2 with Vimspector (`vim/plugin/khan_debug.vim`,
`vim/autoload/khan_debug.vim`, `:KhanDebugStart` / `:KhanDebugStop`) and GNU Emacs 30.2
with dape 0.28.0 (`emacs/khan-debug.el`, `khan-debug-start` / `khan-debug-stop`).
Configuration is three explicit user settings (absolute trusted `khan`, source root,
profile); the adapter argv is a literal list, no project file is read or run, and
nothing is installed or downloaded. Clients are pinned in
[vimspector-pin-v1.json](vimspector-pin-v1.json) and [dape-pin-v1.json](dape-pin-v1.json)
and are not vendored. `tests/run_dap.py` runs the real editors against the real `khan`
through a test-only wire tee (`tests/dap-tee.py`) and retains transcripts under
`../evidence/editors/dap-v1/`. See [editor debugging](../docs/spec/editor-debug.md) for
setup, limits, observed client behaviour and what was not exercised.

Native executables built with `scalar-dwarf-native-v1` can be debugged the same way through
GDB's DAP server behind a reviewed allow-list guard (`dap-guard.py`, which refuses evaluate,
conditions and everything else that could run code): `:KhanNativeDebugStart` /
`khan-native-debug-start` (`vim/autoload/khan_native_debug.vim`,
`emacs/khan-native-debug.el`), five explicit settings, GDB not LLDB, no project config.
`tests/run_dap_native.py` runs the real editors and retains two wire transcripts per case
under `../evidence/editors/dap-native-v1/`. See
[native editor debugging](../docs/spec/editor-native-debug.md).
