# Debugging Khan from Vim and Emacs

Explicit, opt-in launchers that let two reviewed third-party DAP clients talk to
`khan dap` ([debug adapter](dap.md)): **Vim + Vimspector** and **GNU Emacs + dape**.
Only launcher code ships here. Neither client is vendored, downloaded, built or
installed by Khan, and neither is started by opening a file.

## What this is, and is not

- It debugs the **reference evaluator** through the Khan DAP adapter. It is not LLDB,
  `lldb-dap`, DWARF or native AOT debugging ([native-debug.md](native-debug.md)), and
  not JIT, VM, Wasm or GPU debugging.
- It is actual **Vim 9.2**, not Neovim (no Lua, no `nvim` APIs, no `vim.fn` shim), and
  GNU **Emacs 30.2**.
- The adapter's own protocol harness (`tests/dap_adapter.rs`) is not editor evidence.
  The editor runs below are separate and use the real editors, the real clients and
  the real `khan` binary. They are bounded smoke tests, not a full P007 editor
  qualification, and no ledger task is marked verified by them.

## Pins

| Client | Pin | Notes |
| --- | --- | --- |
| Vimspector | [`vimspector-pin-v1.json`](../../editors/vimspector-pin-v1.json): release `Build 8968291813`, commit `c93e59598a361582da2f7796a9aab63c91e2be7b`, archive SHA-256 `1920b831d7e659a0977927be8842af81e359785de9856eeefe86926be9ee0da5` (1,452,619 bytes), Apache-2.0 | Latest published GitHub release on the fetch date, 2026-11-15; unreleased commits exist on `master`. The digest is of the codeload archive as downloaded; GitHub publishes no stable digest, so a later download must be re-reviewed. |
| dape | [`dape-pin-v1.json`](../../editors/dape-pin-v1.json): GNU ELPA `dape-0.28.0.tar`, SHA-256 `51fec8cce4e67cbcc4256f98e6efe61dd55bff38dd969fa5f52b8ea555df7a1f` (358,400 bytes), GPL-3.0-or-later | Requires Emacs 29.1 and jsonrpc 1.0.25; Emacs 30.2 bundles jsonrpc 1.0.25, so nothing else is needed. The detached signature verified with Emacs's own `package-keyring.gpg` (GNU ELPA Signing Agent 2023); gpg still reports that key as not certified by a trusted signature. |

Both trees are extracted under
`/buildspace/workspace/khan-offline-toolchains-2026-10-14/{vimspector,dape}/src`. The
runner `editors/tests/run_dap.py` refuses a tree whose core files or complete source
inventory differ from the pin, and retains a full file inventory of each tree
(`vimspector-source-inventory.json`, `dape-source-inventory.json`). A matching inventory
shows the tree is the pinned one; it does not make the client code reviewed or
trustworthy beyond the review recorded in the pin.

## Trust model

Both launchers read three explicit settings and nothing else:

| | Vim | Emacs |
| --- | --- | --- |
| trusted absolute `khan` executable | `g:khan_debug_executable` | `khan-debug-executable` |
| absolute source root | `g:khan_debug_source_root` | `khan-debug-source-root` |
| language profile | `g:khan_debug_profile` | `khan-debug-profile` |

Set them in reviewed user configuration, never in a project. In Emacs they are `:risky`
and buffer-local values are refused. The adapter argv is one literal list
`[khan, "dap", "--stdio", "--language-profile", <profile>, "--source-root", <root>]`
handed to the client's process start: no shell, no interpolation, no environment from
the project. The source file is the saved `.kh` file of the current buffer, which must
be a plain absolute non-symlink file strictly below the source root; the adapter checks
the same again.

They refuse, with a visible error and before any process exists, when: the client is
missing; the Vim lacks `+python3`/`+channel`/`+job`; the executable is not an absolute
trusted path; the profile is unset or not one of `legacy`, `row-effects-experiment-0`,
`annotated-generics-experiment-0`; the root is not a normalized absolute directory;
the buffer is not a saved `.kh` file, has unsaved changes (the adapter debugs the file
on disk), or lies outside the root; a session is already active (one DAP owner per
session).

They never: install or download an adapter or gadget (`VimspectorInstall` is never
called), run a project `.vimspector.json` or `.dir-locals.el`, pass `args`, `env`, `cwd`,
`console` or any other launch field the adapter would refuse, run a compile or build
step, or execute anything at load time. Execution of the debuggee starts only at
`configurationDone` after an explicit start command; that command is the execution
consent.

### Vim setup

```vim
set runtimepath^=/path/to/khan/editors/vim          " khan.vim, khan_debug.vim
set runtimepath^=/path/to/vimspector-c93e5959/src   " the pinned checkout
let g:khan_debug_executable  = '/opt/khan/bin/khan'
let g:khan_debug_source_root = '/home/me/project'
let g:khan_debug_profile     = 'legacy'
```

`:KhanDebugStart` starts the session on the current saved `.kh` buffer;
`:KhanDebugStop` ends it (Vimspector `Reset`). Set breakpoints with Vimspector's own
`vimspector#ToggleBreakpoint()` (`<Plug>VimspectorToggleBreakpoint`) and use Vimspector's
step/continue mappings. The launcher passes Vimspector an ad hoc configuration, so
Vimspector never reads a project `.vimspector.json`. Do not call `vimspector#Launch()`
yourself in a directory you do not trust: that Vimspector entry point reads project
configuration, and this launcher does not guard it.

### Emacs setup

```elisp
(add-to-list 'load-path "/path/to/khan/editors/emacs")
(add-to-list 'load-path "/path/to/dape-0.28.0")   ; the pinned, extracted tarball
(require 'khan-mode)
(require 'khan-debug)
(setq khan-debug-executable  "/opt/khan/bin/khan"
      khan-debug-source-root "/home/me/project"
      khan-debug-profile     "legacy")
```

`M-x khan-debug-start` starts the session on the saved `.kh` buffer; `M-x khan-debug-stop`
ends it (`dape-quit`). Set breakpoints with dape's `dape-breakpoint-toggle`, step with
`dape-next` and `dape-continue`. The file also adds a `khan-debug` entry to `dape-configs`
for `M-x dape khan-debug`; that entry carries an `ensure` function that refuses every
changed command, argv, working directory, launch argument or extra key, so a typed
override or a `dape-command` default cannot change what runs. dape's generic `launch`
configuration remains a general-purpose command runner that the user types by hand; it is
outside this launcher.

## Evidence

```sh
python3 khan/editors/tests/run_dap.py --khan <built khan> \
    --vimspector <vimspector tree> --dape <dape tree> --output <new dir>
```

prints `PASS N actual editor DAP cases (...)`. The retained run is
`khan/evidence/editors/dap-v1/` (`identities.json`, `manifest.json`, `results.json`,
the two source inventories, and per case `receipt.json` from inside the editor,
`adapter-transcript.jsonl` from the wire, `expect.json`, client logs).

How the editors run, headless:

- **Vim**: the real `vim --clean -N -S tests/vim-dap-runtime.vim` inside a pty
  (50 by 200). Vimspector builds its window layout and needs a terminal; `vim -es` has
  none. `HOME` is a per-case directory.
- **Emacs**: the real `emacs --batch -Q -l tests/emacs-dap-runtime.el`. dape's process
  filters, info buffers, REPL and breakpoint overlays are real buffers in batch mode.
  There is no display, so nothing about redisplay or windows is exercised.
- **Wire**: `tests/dap-tee.py` is named to the client as the adapter executable. It runs
  the real `khan` with the argv the launcher built, forwards every Content-Length frame
  verbatim in both directions and appends one JSON line per frame to the transcript. A
  monitor process in its own session owns the real child, so khan's true exit status is
  recorded even when the client kills the tee (Emacs does). It is a test tool, not part
  of any shipped configuration.

Expected lines and values are derived by the runner from the fixture text
(`tests/fixtures/dap/calls.kh` for `legacy`, `editors/tests/fixtures/dap/calls-row-effects.kh`
for `row-effects-experiment-0`): the callee's first statement line, the caller line, the
next line after the call, the parameter name, the value written before the call and the
program output. Each case is checked twice: by the editor script against what the client
shows, and by the runner against the wire transcript.

Cases (Vim and Emacs each; `config-entry` is Emacs only):

| Case | What the real client does and what is checked |
| --- | --- |
| `session` (legacy) | toggle a breakpoint on the callee statement, start; adapter verifies it; the client shows the stop, frames `twice` and `main` at the fixture lines, the program counter, and `x` equal to the value written before the call; step over; the next stop is the line after the call; continue; output `42`, exit code 0, thread shown terminated; stop ends the adapter with status 0 |
| `session-row-effects` | the same on `row-effects-experiment-0` |
| `unverified` | one breakpoint on the `fn` header line and one on the statement; the adapter answers the header breakpoint `verified:false` with its message and the client shows it unverified (Vimspector's disabled sign, dape's shadowed row and no verified flag) while the statement breakpoint stops |
| `refused` | at a stop, the client's own evaluate (Vimspector `:VimspectorEval` and watch, dape `dape-evaluate-expression`) is answered `unsupported_request` (1001) and shown as an error, not a value; the session stays stopped and finishes |
| `adapter-dies` | `SIGKILL` the adapter at a stop; the client ends or shows the exit (status 137) visibly, clears the program counter and stack, and does not pretend the session continues |
| `stop` | the explicit stop command at a stop ends the adapter process with status 0 and clears the client state; a second stop is refused |
| `refusals` | before any process: bad and unset profiles, relative and missing executables, source outside the root, relative root, modified buffer, no file, (Emacs) buffer-local options; the transcript file is never created |
| `missing-client` | without the client installed the launcher refuses; no process |
| `config-entry` (Emacs) | typed `M-x dape khan-debug` overrides of command, argv, cwd, an extra launch key and `:program` are refused before any process; the unmodified entry reaches a breakpoint stop through dape's own config reader |

Every case also seeds hostile project files (`.vimspector.json`, `.vimspector.kh.json`,
`.gadgets.json` naming an adapter that would touch a marker, `.exrc`, `.dir-locals.el`
with `eval`, a `# vim: set ...` modeline and an Emacs `Local Variables:` block with
`eval` in the source) and asserts that no marker was created, that no Khan source or seeded file changed
(SHA-256 before and after), and that no swap, backup or autosave file appeared. The
Emacs harness deliberately enables local evaluation globally so that the `.kh` guard in
`khan-mode.el` is what is tested.

## Observed behaviour worth knowing

These are real, visible behaviours kept in the evidence, not hidden:

- Vimspector numbers requests from 0 and sends extra `initialize` fields. The adapter
  was changed to accept both (commit `f694e6d`); before that the real Vimspector could not
  start a session.
- After `continue`, Vimspector can ask for `variables` of the thread it still believes
  is stopped. The adapter answers `not_stopped` (1008); the client ignores it but logs it
  as `ERROR ... Request failed (unhandled)` in `vimspector.log`. The runner allows exactly
  that typed refusal for Vim and records whether it occurred (`variables:not_stopped`
  appears in some runs and not others).
- Vimspector shows the debuggee exit code only as a transient `:echo`, not in
  `:messages`. The durable client state is the thread line `(terminated)`; the exit code
  is verified on the wire.
- Vimspector keeps the session open after `terminated` and the adapter stays alive until
  `:KhanDebugStop` (`disconnect`). After the adapter dies the launcher refuses a second
  start until `:KhanDebugStop` releases the owner.
- Vimspector parses `.gadgets.json` beside the source and merges its adapter names into
  its lookup table even in an ad hoc launch. The launcher hands Vimspector an inline
  adapter, never a name, so the file cannot select a command (the seeded file is not
  executed), but a malformed file is still read. Vimspector also writes its own
  `~/.vimspector.log` and `vimspector.*` buffers.
- dape sends `terminate` twice on stop (the second after the adapter's `terminated`
  event); the adapter answers both. dape then kills the adapter process with `SIGKILL`
  (that is why `[jsonrpc] Server exited with status 9` is on stderr of every normal
  Emacs run); khan's own exit status (0) is recorded by the tee's monitor, not by dape.
  dape reports adapter messages in its REPL buffer and an adapter that dies on its own as
  `[jsonrpc] Server exited with status 137`.
- dape's generic `launch` and `attach` configurations stay installed and are not
  restricted by this launcher.

## Not exercised

Conditional, log and hit-count breakpoints (the adapter refuses them: `verified:false`),
function, data, exception and instruction breakpoints, `setVariable`, hover and balloon
evaluate, attach, restart, `stepIn` and `stepOut`, `pause`, `stopOnEntry` and `noDebug`,
frame selection, the `Operand stack` scope, `Buffer<i64>` expansion, multiple threads
(the adapter has one), Vimspector's breakpoint view, session save/restore, dape's
breakpoint save/load, memory and disassembly views, dape REPL commands other than
evaluate, mouse input, graphical Vim and Emacs, display rendering, other Vim or Emacs
versions, other platforms, and Neovim. A client feature that is not listed under
"Cases" has no evidence here.

Vim's wire evidence comes from a pty-hosted Vim 9.2 (`+python3/dyn-stable`) driven by a
script, Emacs's from batch mode; neither is an interactive human session.
