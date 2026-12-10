# Experimental debug adapter (DAP) over the reference evaluator

`khan dap --stdio --language-profile <profile> --source-root <absolute-dir>` serves a
bounded Debug Adapter Protocol session over standard input/output (Content-Length
framing, as for LSP, but DAP's `seq`/`type`/`command` messages, not JSON-RPC). It
debugs the **reference evaluator** (`khan::eval`), the same bounded interpreter that
`khan run` uses. It is not a native debugger: native AOT debugging stays the separate
`scalar-dwarf-native-v1` DWARF prerequisite ([native-debug.md](native-debug.md)), and
LLDB/`lldb-dap` qualification remains pending. JIT, bytecode VM, Wasm, WebGPU and GPU
kernel debugging are unsupported profiles.

## Profiles and entry

| Profile | Supported |
| --- | --- |
| `legacy`, `row-effects-experiment-0`, `annotated-generics-experiment-0` | yes |
| every other profile (data, text, variants, returned loans, shared, CPU) | refused at startup: `unsupported_profile` |

The profile is an adapter argument, never a `launch` field that can change it; a
`launch` carrying a different `languageProfile` is refused with `unsupported_profile`
(1002). The entry is `main` with no arguments, on one thread (id 1).

## Authority

- The adapter reads exactly one `.kh` file, named by `launch.program`: an absolute,
  non-symlink path strictly below `--source-root` (`launch_denied` otherwise), a regular
  file within the source byte budget (1 MiB), valid UTF-8. It never writes files.
- No shell, process, socket, attach, expression or memory authority exists. Opening a
  source, `launch` and `setBreakpoints` never start execution; only `configurationDone`
  after a successful `launch` does. `disconnect`, `terminate` and EOF stop the debuggee
  at its next statement.
- Debugging runs under the ordinary reference `RunLimits` (1,000,000 steps, call depth
  128, control frames 128, 1 MiB output, stack 4096, heap 16 MiB). A client cannot raise
  them. Exhaustion is a trap reported as `output` (stderr) plus `exited` with exit code 1.
- Source, argument vector and root are operator choices (adapter argv), not source-file
  settings. Project hooks, build tasks and adapter initialization commands do not exist.

## Requests

Supported: `initialize` (1-based lines/columns and `pathFormat: path` only),
`launch` (`program`, `stopOnEntry`, `noDebug`, `languageProfile`, and the informational
`name`/`type`/`request`), `setBreakpoints`, `setExceptionBreakpoints` (empty filters),
`configurationDone`, `threads`, `stackTrace`, `scopes`, `variables`, `continue`, `next`,
`stepIn`, `stepOut`, `pause`, `terminate`, `disconnect`.

Capabilities advertised: `supportsConfigurationDoneRequest`, `supportsTerminateRequest`.
Everything else is absent (false). Any other request is refused. Typed refusals are
failed responses whose `message` is the name and whose `body.error.id` is the id:

| id | name | meaning |
| --- | --- | --- |
| 1001 | `unsupported_request` | `evaluate`, `setVariable`, `attach`, `restart`, `stepBack`, function/data/instruction breakpoints, memory, disassembly, `source`, unknown commands |
| 1002 | `unsupported_profile` | launch asked for a profile other than the session's |
| 1003 | `invalid_arguments` | malformed arguments, unknown frame/variable reference, thread other than 1 |
| 1004 | `unsupported_argument` | unlisted `launch`/`disconnect` fields (`args`, `env`, `cwd`, `console`, …), exception filters, `granularity: instruction` |
| 1005 | `launch_denied` | program outside the root, symlink, relative, `..`, not `.kh` |
| 1006 | `source_unreadable` | program missing, unreadable or not UTF-8 |
| 1007 | `compile_failed` | the compiler's own diagnostic code, message and line |
| 1008 | `not_stopped` | stack/scope/variable/resume request while running or terminated |
| 1009 | `wrong_state` | request out of session order (initialize → launch → configurationDone) |
| 1010 | `budget_exceeded` | source, breakpoint count or debuggee thread budget |

Malformed framing (missing/duplicate/oversized `Content-Length`, non-DAP JSON, duplicate
object keys, a non-request message, a negative or non-integer `seq`) ends the session with an
error: fail closed, the debuggee is stopped, a nonzero exit status results. Request `seq`
may start at 0 (Vimspector does); extra `initialize` fields such as `clientName`, `locale`
and the `supports*` client capabilities are ignored, not interpreted.

## Session order

`initialize` → `launch` → (adapter sends `initialized`) → `setBreakpoints`… →
`configurationDone` → stop/step/continue → `terminated`. `launch` compiles with the
real compiler before it answers: a diagnostic refuses the launch and nothing runs.
The program's `println` output arrives as `output` events (`stdout`).

## Breakpoints and stepping

Breakpoints are by source line only. A line is verified only if a statement (a block
node) of some function starts on it; a declaration header, closing brace, blank line or
comment is returned `verified: false` with a message at the requested line. The adapter
never moves a breakpoint to a nearby line. Conditions, hit conditions, log messages and
column breakpoints would need execution consent and are refused per breakpoint
(`verified: false`); they never fire. A breakpoint for another file is unverified.

Stepping is **line-granular**: a *line event* is the first statement executed on a new
source line within one activation. `stepIn` stops at the next line event at any depth
(including the first statement of a callee); `next` at the next line event in the same
or a shallower activation; `stepOut` at the next line event in a shallower activation (at
the entry function: run to the end). A loop or call written on a single line is one line
event, so `next` does not stop between its statements. Return to a caller mid-line does
not stop until the caller's next line. A hit breakpoint reports `breakpoint` even while
stepping. `stopOnEntry` stops at the first statement of `main` (`entry`). `pause` stops
the running program at its next statement (`pause`); it is refused while stopped.
`granularity` `statement` and `line` are accepted, `instruction` is refused.

## Frames and variables

Stack frames are the evaluator's active function calls, innermost first, with the
`.kh` path as given to `launch`, a 1-based line and a UTF-16 column. Each frame has two
scopes: `Locals` (named parameters and `let` bindings) and `Operand stack` (the stack
words, bottom to top, named `[index]`).

The innermost frame is rendered at the stop. A suspended caller is rendered from the
state captured at its call; a call made through a form that does not capture state shows
a single `<unavailable>` variable instead of inventing values. Scalars show their type
and value. A `Buffer<i64>` shows `len N [first 8 elements]` and, for the innermost frame
only, up to 64 expandable `[i]` children. Octet views, records and shared handles show a
type and `<... contents not rendered>`; moved values show `<moved or released>`. Names
that were truncated at the 128-variable budget end with a `…` entry. Values are copied
to bounded plain text; the adapter never holds an evaluator handle, so it cannot extend
a loan or change ownership. Values are not edited.

## Evidence

`khan/tests/dap_adapter.rs` drives the real binary over real framed stdio against
fixtures under `tests/fixtures/dap/`; every expected line and value derives from the
fixture text. The unit test `a_pause_request_stops_at_the_next_statement_of_a_running_program`
covers the pause path. Raw adapter-protocol session transcripts from that test are
retained under `evidence/editors/dap-protocol-v1/`; they are protocol evidence, not
editor evidence. Real Vim + Vimspector and Emacs + dape sessions against this adapter,
with wire transcripts, are under `evidence/editors/dap-v1/` and described in
[editor debugging](editor-debug.md) and, for native executables through GDB, [editor native debugging](editor-native-debug.md) (see also [editor integration](editor-integration.md)).
