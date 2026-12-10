# Debugging native `scalar-dwarf-native-v1` executables from Vim and Emacs

Explicit, opt-in launchers that let the two reviewed DAP clients of [editor
debugging](editor-debug.md), **Vim + Vimspector** and **GNU Emacs + dape**, debug an
executable built with the [private scalar native-debug contract](native-debug.md) through
**GDB's built-in DAP server** (`gdb --interpreter=dap`). Only launcher code and a small
guard ship here; no client, debugger or adapter is vendored, downloaded or installed.

## What this is, and is not

- The debugger is **GDB 18.1 (Fedora), not LLDB**. The DWARF contract was designed around
  GDB's reader (`DW_LANG_C_plus_plus` is a name carrier, see `native-debug.md`).
- It is **not** the evaluator debugger of [dap.md](dap.md); that adapter reads source and
  runs no native code. Here **the native executable is run under GDB (ptrace)**.
- Scope is the contract's scope: Legacy scalar-only programs, Clang `-O0 -g`. Optimized
  builds, `Buffer<i64>`, packages, other profiles, GPU/JIT/Wasm are not covered, and no
  K007 acceptance follows. Neovim is not covered.
- The runs are bounded real-editor smoke tests on one fixture, with the real `khan`, real
  GDB, real Clang and real editors. They are not a full P007 editor qualification and mark
  no ledger task verified.

## lldb / lldb-dap availability

Retained in `khan/evidence/editors/dap-native-v1/lldb-availability.json` (2026-11-14, LLVM 22
era) and `khan/evidence/editors/dap-native-lldb-23.1.7-2026-12-10/` (2026-12-10):

- 2026-11-14: the pinned LLVM 22 SDK had **no lldb and no lldb-dap**. The only `lldb-dap`
  on the host was the unpinned Swift 6.3.2 toolchain's (LLVM/lldb 21.0.0, a Swift fork);
  it was driven once and recorded as an unpinned observation.
- 2026-12-10: the pinned **LLVM 23.1.7 SDK builds `lldb`, `lldb-dap`, `lldb-server` and
  `lldb-argdumper`** (`LLVM_ENABLE_PROJECTS` includes `lldb`; no Python, Lua, libedit or
  curses). `editors/tests/run_dap_native.py` now drives that SDK's `lldb-dap` (path from
  `KHAN_MLIR_PREFIX`, else `$KHAN_TOOLCHAINS_DIR/llvm23-source-sdk`) instead of the Swift
  one. `lldb-dap --version` reports `LLVM version 23.1.7` / `lldb version 23.1.7`.
- **Observation, not an adapter row.** The pinned `lldb-dap` is driven headlessly by a
  plain Python DAP client through the wire tee (`lldb-dap-observation/`), **not** by Vim or
  Emacs. On a `scalar-dwarf-native-v1` executable it verifies and hits the line-2
  breakpoint, reports the no-code line unverified, names the frames `square`, `main`,
  `main` (the Swift fork showed encoded linkage names), shows parameter `x = 12`, prints
  `144` and exits 0. It still differs from GDB: `next` from the callee returns to `main`
  line 7 (mid-line) rather than line 8, and `Locals` show `squared` as
  `<error: variable not available>`. No review or editor-client claim is made for it; it
  exposes evaluate and more capabilities and would need the same guard.

## The guard

GDB's DAP server can execute code on request: `evaluate` (expressions, inferior function
calls, and in the `repl` context arbitrary GDB commands including `shell`), `setVariable`,
conditional, hit-count and log breakpoints (expressions evaluated at every hit), memory
writes, `attach`, `restart`. A client cannot be configured not to send them. The launcher
therefore starts **`editors/dap-guard.py`** as the adapter and GDB behind it:

```
python3 dap-guard.py --program EXE --cwd DIR --source SRC -- gdb --interpreter=dap -nx -nh \
    -iex 'set auto-load off' -iex 'set debuginfod enabled off' \
    -iex 'set startup-with-shell off' -iex 'set may-call-functions off'
```

The guard (stdlib Python, ~300 lines, no configuration, opens no file) is an allow-list
proxy:

- Forwards only `initialize launch setBreakpoints setExceptionBreakpoints
  configurationDone threads stackTrace scopes variables continue next stepIn stepOut pause
  terminate disconnect`. Everything else gets a typed failed response (`message`
  `unsupported_request`, `body.error.id` 1001), so the client shows an error, not a result.
- Narrows the `initialize` capabilities to `supportsConfigurationDoneRequest` and
  `supportsTerminateRequest` with no exception filters.
- Before any GDB process exists, reads the executable's ELF and DWARF with bounded pure
  Python and compares the SHA-256 in the Khan compile unit's `sourceHash:` producer field and
  the MD5 of the source's line-table file entry with the bytes of `--source` on disk. A
  mismatch, a missing or ambiguous Khan compile unit or a malformed ELF refuses the session:
  `initialize` is answered, `launch` fails with `source_integrity_failed` (id 1020) and the
  reason, every other request is refused, and GDB is never started. Modification times play no
  part in the decision.
- Forwards `launch` only as `{program, cwd}` for the explicit program and cwd (anything else
  is `unsupported_argument` 1004 or `launch_denied` 1005). No `args`, `env`, shell.
- Forwards `setBreakpoints` only for a `.kh` file directly in the cwd and only bare `line`
  entries; an entry with `condition`, `hitCondition`, `logMessage`, `column`, ... is
  answered `verified:false` with "refused by the guard" and never reaches GDB.
- Never forwards a reverse request from GDB; renumbers all adapter messages; fails closed
  (status 2, GDB killed) on malformed framing or a non-request.

GDB itself is started with `-nx -nh`, auto-load, debuginfod, startup-with-shell and
inferior function calls off. This does not make GDB safe to point at an untrusted
executable: **starting a session runs the executable natively**, and a program that is
itself malicious is not contained. The consent model is: the user's explicit
`:KhanNativeDebugStart` / `khan-native-debug-start` is the consent to run that one trusted
executable under GDB; nothing else (evaluate, conditions, set-variable, shell) is reachable
from the editor without editing the guard.

## Trust model and refusals

Five explicit user settings, set in reviewed user configuration, never a project:

| | Vim | Emacs |
| --- | --- | --- |
| absolute `python3` (runs the guard) | `g:khan_native_debug_python` | `khan-native-debug-python` |
| absolute reviewed `dap-guard.py` | `g:khan_native_debug_guard` | `khan-native-debug-guard` |
| absolute `gdb` | `g:khan_native_debug_gdb` | `khan-native-debug-gdb` |
| absolute built executable | `g:khan_native_debug_program` | `khan-native-debug-program` |
| absolute source root | `g:khan_native_debug_source_root` | `khan-native-debug-source-root` |

In Emacs they are `:risky` and buffer-local values are refused; the adapter argv is one
literal list (no shell). Starting is refused, with a visible error and **before any
process exists**, when: the client or Vim features are missing; python/gdb are not trusted
absolute executables; the guard is not an absolute regular file; the program is not an
absolute, non-symlink, executable regular file (Emacs also: owned by the current user);
the program is group- or world-writable; the root is not a normalized absolute directory;
the buffer is not a saved `.kh` file directly in the root, has unsaved changes, or is
**newer than the executable** (the only staleness check; it is defeated by restoring the mtime, see below); a session is already active.

### Vim setup

```vim
set runtimepath^=/path/to/khan/editors/vim
set runtimepath^=/path/to/vimspector-c93e5959/src
let g:khan_native_debug_python      = '/usr/bin/python3'
let g:khan_native_debug_guard       = '/path/to/khan/editors/dap-guard.py'
let g:khan_native_debug_gdb         = '/usr/bin/gdb'
let g:khan_native_debug_program     = '/home/me/project/app'      " built below
let g:khan_native_debug_source_root = '/home/me/project'
```

### Emacs setup

```elisp
(add-to-list 'load-path "/path/to/khan/editors/emacs")
(add-to-list 'load-path "/path/to/dape-0.28.0")
(require 'khan-mode)
(require 'khan-native-debug)
(setq khan-native-debug-python "/usr/bin/python3"
      khan-native-debug-guard "/path/to/khan/editors/dap-guard.py"
      khan-native-debug-gdb "/usr/bin/gdb"
      khan-native-debug-program "/home/me/project/app"
      khan-native-debug-source-root "/home/me/project")
```

Build from the source's own directory so that DWARF's relative `DW_AT_name`/`comp_dir`
(`native.kh`, `.`) resolve against GDB's working directory, which the launcher sets to the
source root:

```sh
cd /home/me/project
khan build native.kh --experimental-llvm --native-debug scalar-dwarf-native-v1 -o app
```

`:KhanNativeDebugStart` / `:KhanNativeDebugStop` and `khan-native-debug-start` /
`khan-native-debug-stop` start and end the session; set breakpoints with the client's own
commands. Emacs also gets a `khan-native-debug` `dape-configs` entry whose `ensure` refuses
any changed command, argv, cwd, program or extra key.

## Evidence

```sh
export KHAN_MLIR_PREFIX=<llvm23 sdk> PATH=<llvm23 sdk>/bin:$PATH
python3 khan/editors/tests/run_dap_native.py --khan <built khan> \
    --vimspector <vimspector tree> --dape <dape tree> --output <new dir>
```

prints `PASS N actual editor native-debug cases (...)`; the retained run is
`khan/evidence/editors/dap-native-v1/` (`identities.json` with khan, GDB, Clang, LLVM,
Vim, Emacs, Python, pins and harness-file digests, `manifest.json`, `results.json`,
`lldb-availability.json`, `lldb-dap-observation/`, and per case `receipt.json` from inside
the editor, `client-transcript.jsonl` and `gdb-transcript.jsonl`, `expect.json`,
`dwarf-line-table.txt`, `readelf-decodedline-excerpt.txt`, `dwarf-info-first-cu.txt`).
Executables are not retained (digests are in `results.json`).

Two verbatim wire transcripts exist per case because `tests/dap-tee.py` (a test tool, now
chainable) is named in both the python3 slot and the gdb slot: **client-transcript** is what
the editor saw (guard answers, refusals, renumbered `seq`), **gdb-transcript** is what GDB
was actually asked and answered. Both are checked from outside the editor. Vim runs in a
pty; Emacs in `--batch -Q` (no display). Expected values come from the fixture text
`tests/fixtures/dap/native/native.kh` (callee `square`, parameter `x`, call `12 square`,
output `12*12 = 144`) and the executable's own line table (the lines carrying code
are 1, 2, 6, 7, 8 and 0 for no-line rows; the binding-only line 3 has none), not from the
clients or GDB. Every case seeds hostile project files (`.vimspector.json`, `.gadgets.json`,
`.exrc`, `.dir-locals.el`, a modeline and an Emacs `Local Variables:` block, `.gdbinit`
and an objfile `-gdb.py` auto-load script next to the executable) and asserts none ran,
no file changed, no swap/autosave file appeared and no process is left running.

| Case | What the real client does and what is checked |
| --- | --- |
| `session` | breakpoint on the `x x *` line; GDB first answers it pending, then verifies it; stop; frames `square@2`, `main@7`; `Arguments` shows `x = 12`; `next` lands on `main@8` (the line after the call); continue; output `144`, exit 0; gdb exits 0 and the inferior is gone |
| `unverified` | breakpoint on the binding-only line (no code) and on the statement: the first is never verified by GDB and shown unverified (Vimspector disabled sign, dape shadowed row), the second stops |
| `no-debug-info` | the same source built **without** `--native-debug`: the guard refuses the session before GDB exists (`launch` fails `source_integrity_failed`, id 1020, "no Khan scalar-dwarf-native-v1 compile unit"); no stop, no program counter, no output, no GDB transcript |
| `source-newer` | source mtime after the executable's: refused before any process |
| `source-mismatch` | source edited after the build with mtime restored (the launcher's timestamp check passes): refused by the guard's hash comparison, `source_integrity_failed` (id 1020, "source SHA-256 differs from the sourceHash recorded in the executable"); nothing runs |
| `guarded` | evaluate (Vimspector Console and watch; dape repl and hover contexts), a conditional and a log breakpoint: refused/not forwarded; GDB's transcript has no evaluate and only bare line breakpoints; the session continues |
| `adapter-dies` | `SIGKILL` GDB at a stop: the client ends/shows the exit (137), clears the program counter and stack; the inferior is gone |
| `stop` | the stop command at a stop ends GDB with status 0 and clears client state; a second stop is refused; the inferior is gone |
| `refusals` | 16 (Vim) / 17 (Emacs) refusals before any process: relative/missing python, gdb and guard; relative, missing, symlink, non-executable, directory and group-writable program; relative root; source not directly in root; modified buffer; no file; (Emacs) buffer-local option |
| `missing-client` | without the client installed the launcher refuses; no process |

## Observed behaviour worth knowing

Real, visible behaviours kept in the evidence, not hidden:

- **Header lines have code here.** With this DWARF the function's first line (`fn square`)
  has a line-table row, so GDB verifies a breakpoint there (the Khan evaluator adapter does
  not). The line with no code is the binding-only line.
- **GDB verifies late.** `setBreakpoints` is answered `verified:false, reason:pending`; the
  `breakpoint` event with `verified:true` follows once the program is loaded. Both clients
  update; the transcript shows both.
- **Locals are conservative.** At the first statement `squared` is `<optimized out>` (not
  yet bound); the contract only describes values that exist. A `Registers` scope of 85
  entries is also listed by GDB and fetched by dape.
- **`next` from the callee lands on the line after the call** (`main@8`); a further `next`
  reaches `main` line 0 (no source line, past the last statement). The bottom frames
  `main` (line 0) and libc frames are shown by the clients.
- **dape silently degrades conditions.** Because the guard removes the capabilities, dape
  warns ("Adapter does not support `dape-breakpoint-expression'", likewise log points) and
  sends a **plain** line breakpoint: the formerly conditional breakpoint stops
  unconditionally. Nothing executes, but the breakpoint is not conditional. Vimspector sends
  the condition and log message, so the guard refuses them (`verified:false`) and the
  breakpoints never fire.
- **dape sends `terminate` after the program exited**; GDB answers "The program is not
  being run." (a GDB-originated failure, recorded, not a guard refusal).
- **Stale `variables`.** Vimspector can ask for variables after `continue`; GDB's DAP
  server then answers `list index out of range` (an internal Python error in GDB's DAP
  implementation, seen in some runs only). The client ignores it.
- **GDB's banner** arrives as `output` events and is shown in the consoles.
- **Source content check.** The guard compares the executable's recorded `sourceHash` and the line-table MD5 with the bytes
  of `--source` (see "The guard"). Earlier harness revisions recorded `source-mismatch` as undetected (GDB mapped line
  numbers onto the edited text); that is superseded by the refusal above. Not covered: a source replaced between the
  guard's read and GDB's execution of the executable, and sources that differ only in files the contract does not carry
  (the contract has no imports or includes).
- `dap-tee.py` gained chaining (`KHAN_DAP_TEE_NEXT_*`) after the `dap-v1` evidence was
  retained, so the digest of the tee in `dap-v1/identities.json` is the earlier file;
  `run_dap.py` still passes unchanged with the current tee.

## Not exercised

Optimized builds; `stepIn`/`stepOut`/`pause`; stepping through `println`'s runtime;
expansion of structured values (none exist in scalar programs); multiple threads;
attach/restart; Vimspector hover balloons (the guard refuses `evaluate` in every context;
dape's `hover` context was exercised); GDB pretty-printers and auto-load (disabled);
`debuginfod` (disabled); remote GDB; other GDB versions; the Android Studio and any LLDB
adapter under the editors; Neovim; graphical editors; mouse input; other platforms. A
client feature not listed under the cases has no evidence here.
