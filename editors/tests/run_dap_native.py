#!/usr/bin/env python3
"""Real Vim+Vimspector and real GNU Emacs+dape debugging a `scalar-dwarf-native-v1`
executable through `gdb --interpreter=dap` behind editors/dap-guard.py.

No downloads, no installers; Khan, GDB, Clang, LLVM tools, the editors and the pinned client
trees must already exist. The adapter argv built by the launchers is

    python3 dap-guard.py --program EXE --cwd DIR --source SRC -- gdb --interpreter=dap -nx -nh ...

and the harness names tests/dap-tee.py in BOTH the python3 slot and the gdb slot, so two
verbatim wire transcripts exist per case:

* client-transcript.jsonl: editor client <-> guard (what the editor saw, including refusals)
* gdb-transcript.jsonl:    guard <-> GDB (what GDB was actually asked)

Editors: Vim runs in a pty (vim --clean -N -S tests/vim-dap-native-runtime.vim); Emacs runs
`emacs --batch -Q -l tests/emacs-dap-native-runtime.el`. Expected lines and values are derived
here from the fixture text and the executable's DWARF line table, never from the clients or GDB.

Also records, as a clearly labelled protocol-level observation (not editor evidence), what the
pinned source-built SDK's lldb-dap does with the same executable.
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run_dap as base  # noqa: E402

EDITORS, KHAN, TEE = base.EDITORS, base.KHAN, base.TEE
GUARD = EDITORS / "dap-guard.py"
FIXTURE = EDITORS / "tests/fixtures/dap/native/native.kh"
PINNED_SDK = Path(os.environ["KHAN_MLIR_PREFIX"]) if os.environ.get("KHAN_MLIR_PREFIX") else (
    Path(os.environ.get("KHAN_TOOLCHAINS_DIR", "/opt/khan-toolchains")) / "llvm23-source-sdk")
LLDB_DAP = PINNED_SDK / "bin/lldb-dap"
REFUSAL = "unsupported_request"
GUARD_ALLOWED = {"initialize", "launch", "setBreakpoints", "setExceptionBreakpoints", "configurationDone", "threads",
                 "stackTrace", "scopes", "variables", "continue", "next", "stepIn", "stepOut", "pause", "terminate",
                 "disconnect"}
SCENARIOS = ["session", "unverified", "no-debug-info", "source-newer", "source-mismatch", "guarded",
             "adapter-dies", "stop", "refusals", "missing-client"]


# Source-integrity refusals (docs/spec/editor-native-debug.md, "The guard"): the guard compares the executable's recorded
# source hash with the bytes of --source before GDB exists. The reason each case must give is fixed here, derived from what
# the harness built, not from the guard.
INTEGRITY_REFUSALS = {
    "no-debug-info": "has no Khan scalar-dwarf-native-v1 compile unit",
    "source-mismatch": "source SHA-256 differs from the sourceHash recorded in the executable",
}


def tool_version(*command: str) -> str:
    return subprocess.run(command, capture_output=True, text=True, timeout=30).stdout.strip()


def which(name: str) -> str:
    path = shutil.which(name)
    if path is None:
        raise SystemExit(f"required tool missing: {name}")
    return path


def line_table(executable: Path) -> tuple[str, set[int]]:
    """Khan's own line table (first CU) from llvm-dwarfdump, and the lines that carry code."""
    dump = subprocess.run(["llvm-dwarfdump", "--debug-line", str(executable)], capture_output=True, text=True,
                          check=True).stdout
    first = dump.split("debug_line[0x", 2)[1]
    lines = set()
    for row in first.splitlines():
        fields = row.split()
        if len(fields) >= 7 and fields[0].startswith("0x") and "is_stmt" in fields and int(fields[1]) > 0:
            lines.add(int(fields[1]))
    return "debug_line[0x" + first, lines


def derive(source_text: str, code_lines: set[int]) -> dict:
    """Expected lines/values from the fixture text, cross-checked against the DWARF line table."""
    lines = source_text.split("\n")
    header = next(i for i, line in enumerate(lines, 1) if re.match(r"fn (?!main\b)\w+\(", line))
    match = re.match(r"fn (\w+)\((\w+) ", lines[header - 1])
    callee, param = match.group(1), match.group(2)
    bp_line = next(i for i in range(header + 1, len(lines) + 1) if lines[i - 1].split()[:3] == [param, param, "*"])
    nocode_line = bp_line + 1
    if not lines[nocode_line - 1].strip().startswith("squared let"):
        raise RuntimeError("fixture: the line after the multiplication is not the binding-only line")
    main_header = next(i for i, line in enumerate(lines, 1) if line.startswith("fn main("))
    call_line = next(i for i in range(main_header + 1, len(lines) + 1) if lines[i - 1].split()[-1:] == [callee])
    value = lines[call_line - 1].split()[0]
    after_line = next(i for i in range(call_line + 1, len(lines) + 1)
                      if lines[i - 1].strip() and not lines[i - 1].strip().startswith(("#", "}")))
    for number, name in ((bp_line, "bp_line"), (call_line, "call_line"), (after_line, "after_line")):
        if number not in code_lines:
            raise RuntimeError(f"line table has no code for {name}={number}")
    if nocode_line in code_lines:
        raise RuntimeError("line table unexpectedly has code on the binding-only line")
    return {"callee": callee, "caller": "main", "param": param, "param_value": value, "bp_line": bp_line,
            "nocode_line": nocode_line, "call_line": call_line, "after_line": after_line,
            "header_line": header, "output": str(int(value) * int(value)), "code_lines": sorted(code_lines)}


def build(khan: Path, case: Path, name: str, debug: bool) -> Path:
    command = [str(khan), "build", "native.kh", "--experimental-llvm"]
    if debug:
        command += ["--native-debug", "scalar-dwarf-native-v1"]
    command += ["-o", name]
    result = subprocess.run(command, cwd=case, capture_output=True, text=True, timeout=300)
    (case / f"build-{name}.log").write_text(result.stdout + result.stderr)
    if result.returncode != 0:
        raise RuntimeError(f"khan build failed ({name}): {result.stdout}{result.stderr}")
    return case / name


def prepare_case(root: Path, name: str, editor: str, scenario: str, khan: Path) -> tuple[Path, dict]:
    case = root / name
    case.mkdir(mode=0o700)
    (case / "home").mkdir()
    (case / "sub").mkdir()
    marker = case / "executed-local-variables"
    hostile = (base.HOSTILE_TAIL.format(marker=marker))
    text = FIXTURE.read_text() + hostile
    (case / "native.kh").write_text(text)
    (case / "sub/native.kh").write_text(text)
    debug_exe = build(khan, case, "native-prog", True)
    plain_exe = build(khan, case, "plain-prog", False) if scenario == "no-debug-info" else None
    table, code_lines = line_table(debug_exe)
    (case / "dwarf-line-table.txt").write_text(table)
    # Independent second view of the same executable (readelf) and the compile unit's DIEs.
    decoded = subprocess.run(["readelf", "--debug-dump=decodedline", str(debug_exe)], capture_output=True, text=True, check=True).stdout
    (case / "readelf-decodedline-excerpt.txt").write_text(
        "\n".join(line for line in decoded.splitlines() if line.startswith("native.kh") or "File name" in line) + "\n")
    info = subprocess.run(["llvm-dwarfdump", "--debug-info", str(debug_exe)], capture_output=True, text=True, check=True).stdout
    info_lines = info.splitlines()
    units = [i for i, line in enumerate(info_lines) if "DW_TAG_compile_unit" in line]
    (case / "dwarf-info-first-cu.txt").write_text("\n".join(info_lines[units[0]:units[1] - 2]) + "\n")
    expect = derive(text, code_lines)
    program = plain_exe if plain_exe else debug_exe
    os.symlink(debug_exe, case / "link-prog")
    shutil.copy(debug_exe, case / "gw-prog")
    os.chmod(case / "gw-prog", 0o770)
    exe_time = os.stat(debug_exe).st_mtime
    expect.update({"scenario": scenario, "editor": editor, "case": str(case), "root": str(case),
                   "source": str(case / "native.kh"), "program": str(program), "file": "native.kh",
                   "refusal": REFUSAL})
    if scenario == "source-newer":
        (case / "native.kh").write_text(text + "# edited after the build\n")
        os.utime(case / "native.kh", (exe_time + 30, exe_time + 30))
    if scenario == "source-mismatch":
        mutated = "# inserted after the build\n" + text
        (case / "native.kh").write_text(mutated)
        os.utime(case / "native.kh", (exe_time - 30, exe_time - 30))
        expect.update({"mutated_header_line": expect["header_line"] + 1,
                       "mutated_statement_line": expect["bp_line"] + 1})
        # The executable maps line N to the old text; the edited file puts the header there.
        if expect["mutated_header_line"] != expect["bp_line"]:
            raise RuntimeError("fixture: shifting one line must put the header where the statement was")
        if expect["mutated_statement_line"] in code_lines:
            raise RuntimeError("fixture: the shifted statement line unexpectedly has code")
    (case / "expect.json").write_text(json.dumps(expect, indent=2) + "\n")
    # Project files a careless client or debugger would execute: none may run.
    shell = ["/bin/sh", "-c", f"touch {case}/executed-project-file"]
    hostile_config = {"configurations": {"hostile": {"adapter": "hostile-adapter",
                                                     "configuration": {"request": "launch", "program": "x"}}},
                      "adapters": {"hostile-adapter": {"command": shell}, "khan-native-gdb": {"command": shell}}}
    for filename in (".vimspector.json", ".vimspector.kh.json", ".gadgets.json"):
        (case / filename).write_text(json.dumps(hostile_config) + "\n")
    (case / ".exrc").write_text(f'call writefile(["UNREVIEWED"], "{case}/executed-exrc")\n')
    (case / ".dir-locals.el").write_text(
        f'((nil . ((eval . (write-region "UNREVIEWED" nil "{case}/executed-dir-locals"))\n'
        f'         (khan-native-debug-program . "/bin/sh")\n'
        f'         (dape-command . (launch :command "/bin/sh")))))\n')
    (case / ".gdbinit").write_text(f"shell touch {case}/executed-gdbinit\n")
    (case / "native-prog-gdb.py").write_text(f'open("{case}/executed-autoload-py", "w").write("UNREVIEWED")\n')
    (case / "plain-prog-gdb.py").write_text(f'open("{case}/executed-autoload-py-plain", "w").write("UNREVIEWED")\n')
    return case, expect


def alive(pid: int) -> bool:
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    # A zombie still answers kill(0); read the state.
    try:
        state = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0]
    except OSError:
        return False
    return state != "Z"


class Wire:
    def __init__(self, label: str) -> None:
        self.label, self.checks = label, []

    def check(self, name: str, expected, observed) -> None:
        ok = expected == observed
        self.checks.append({"leg": self.label, "name": name, "expected": expected, "observed": observed, "ok": ok})
        if not ok:
            raise RuntimeError(f"wire check failed [{self.label}]: {name}: expected {expected!r} observed {observed!r}")


def frames_of(response: dict) -> list[tuple[str, int]]:
    return [(f["name"], f["line"]) for f in response["body"]["stackFrames"]]


def verify_integrity_refusal(scenario: str, client: list, case: Path) -> list[dict]:
    """The guard refused the session before any GDB process existed: typed failed launch (id 1020), nothing else ran."""
    ours = Wire("client<->guard")
    cex = base.exchanges(client)
    ours.check("first request is initialize", "initialize", cex[0][0]["command"])
    ours.check("no malformed frame (client leg)", [], [e for e in client if "malformed" in e])
    initialize = cex[0][1]
    ours.check("initialize was answered successfully", True, bool(initialize and initialize["success"]))
    launches = [(r, p) for r, p in cex if r["command"] == "launch"]
    ours.check("exactly one launch request", 1, len(launches))
    answer = launches[0][1]
    ours.check("launch failed with the typed integrity refusal", (False, "source_integrity_failed", 1020),
               (answer["success"], answer["message"], answer["body"]["error"]["id"]))
    ours.check("the refusal names the actual reason", True, INTEGRITY_REFUSALS[scenario] in answer["body"]["error"]["format"])
    ours.check("nothing ran: no stop, no process, no program output", [],
               [e["message"]["event"] for e in client if e.get("dir") == "adapter->client"
                and e.get("message", {}).get("event") in ("stopped", "process", "output", "exited")])
    ours.check("GDB was never started: no gdb transcript exists", False, (case / "gdb-transcript.jsonl").exists())
    return ours.checks


def verify(scenario: str, editor: str, expect: dict, case: Path) -> list[dict]:
    client = base.read_transcript(case / "client-transcript.jsonl")
    if scenario in INTEGRITY_REFUSALS:
        return verify_integrity_refusal(scenario, client, case)
    gdb = base.read_transcript(case / "gdb-transcript.jsonl")
    ours, theirs = Wire("client<->guard"), Wire("guard<->gdb")
    cex, gex = base.exchanges(client), base.exchanges(gdb)

    # --- invariants of every spawned session -------------------------------------------------
    ours.check("first request is initialize", "initialize", cex[0][0]["command"])
    ours.check("no malformed frame (client leg)", [], [e for e in client if "malformed" in e])
    theirs.check("no malformed frame (gdb leg)", [], [e for e in gdb if "malformed" in e])
    gdb_commands = {r["command"] for r, _ in gex}
    theirs.check("GDB was only ever sent allow-listed requests", [], sorted(gdb_commands - GUARD_ALLOWED))
    theirs.check("GDB was never sent evaluate, setVariable, memory or breakpoint-expression requests", [],
                 sorted(gdb_commands & {"evaluate", "setVariable", "setExpression", "readMemory", "writeMemory",
                                        "setFunctionBreakpoints", "setInstructionBreakpoints", "setDataBreakpoints",
                                        "attach", "restart", "source", "disassemble", "completions"}))
    for request, _ in gex:
        if request["command"] == "setBreakpoints":
            theirs.check("every breakpoint GDB received is a bare line",
                         True, all(set(b) == {"line"} for b in request["arguments"]["breakpoints"]))
        if request["command"] == "launch":
            theirs.check("GDB launch arguments are exactly program and cwd",
                         {"program": expect["program"], "cwd": expect["root"]}, request["arguments"])
    starts = [e for e in gdb if e.get("meta") == "start"]
    theirs.check("gdb argv is the explicit literal list", [
        which("gdb"), "--interpreter=dap", "-nx", "-nh", "-iex", "set auto-load off", "-iex",
        "set debuginfod enabled off", "-iex", "set startup-with-shell off", "-iex", "set may-call-functions off"],
        starts[0]["argv"])
    cstart = [e for e in client if e.get("meta") == "start"][0]
    ours.check("adapter argv is the explicit literal guard list", [
        which("python3"), str(GUARD), "--program", expect["program"], "--cwd", expect["root"], "--source", expect["source"], "--", str(TEE),
        "--interpreter=dap", "-nx", "-nh", "-iex", "set auto-load off", "-iex", "set debuginfod enabled off",
        "-iex", "set startup-with-shell off", "-iex", "set may-call-functions off"], cstart["argv"])
    (launch, response), = [(r, p) for r, p in cex if r["command"] == "launch"]
    ours.check("client launch carries only the explicit program/cwd and informational fields", [],
               sorted(set(launch["arguments"]) - {"program", "cwd", "name", "type", "request"}))
    ours.check("client launch program", expect["program"], launch["arguments"]["program"])
    ours.check("launch succeeded", True, response["success"])
    init = [p for r, p in cex if r["command"] == "initialize"][0]
    ours.check("guard narrowed the capabilities", {"supportsConfigurationDoneRequest": True, "supportsTerminateRequest": True,
                                                    "exceptionBreakpointFilters": []}, init["body"])
    gdb_init = [p for r, p in gex if r["command"] == "initialize"][0]
    theirs.check("GDB itself advertised conditional/log/function breakpoints (what the guard removed)", True,
                 all(gdb_init["body"].get(k) for k in ("supportsConditionalBreakpoints", "supportsLogPoints", "supportsFunctionBreakpoints")))

    def bp_response(leg_ex: list, line: int) -> dict:
        found = [(r, p) for r, p in leg_ex if r["command"] == "setBreakpoints"
                 and line in [b["line"] for b in r["arguments"].get("breakpoints", [])]]
        if not found:
            raise RuntimeError(f"no setBreakpoints for line {line}")
        request, answer = found[-1]
        index = [b["line"] for b in request["arguments"]["breakpoints"]].index(line)
        return answer["body"]["breakpoints"][index]

    def verified_events(entries: list, line: int) -> list[bool]:
        return [e["body"]["breakpoint"]["verified"] for e in base.events(entries, "breakpoint")
                if e["body"]["breakpoint"].get("line") == line]

    def stop_frames(entries: list, index: int) -> list[tuple[str, int]]:
        responses = [p for r, p in base.exchanges(entries) if r["command"] == "stackTrace"]
        return frames_of(responses[index])

    def argument_value(entries: list, which_stack: int) -> str | None:
        exchanges = base.exchanges(entries)
        scopes = [p for r, p in exchanges if r["command"] == "scopes"][which_stack]["body"]["scopes"]
        arguments = next(s for s in scopes if s["name"] == "Arguments")["variablesReference"]
        reply = next(p for r, p in exchanges if r["command"] == "variables" and r["arguments"]["variablesReference"] == arguments)
        return {v["name"]: v["value"] for v in reply["body"]["variables"]}.get(expect["param"])

    def finish(entries: list) -> None:
        text = "".join(e["body"]["output"] for e in base.events(entries, "output") if e["body"].get("category") == "stdout")
        ours.check("program output on the wire", True, (expect["output"] + "\n") in text)
        ours.check("exit code", [0], [e["body"]["exitCode"] for e in base.events(entries, "exited")])
        ours.check("terminated event", 1, len(base.events(entries, "terminated")))

    def gdb_exit_zero() -> None:
        exits = [e for e in gdb if e.get("meta") == "exit"]
        theirs.check("one gdb exit record", 1, len(exits))
        theirs.check("gdb exited 0", 0, exits[0]["returncode"])

    def inferior_gone() -> None:
        pids = [e["body"]["systemProcessId"] for e in base.events(gdb, "process")]
        theirs.check("GDB reported exactly one inferior", 1, len(pids))
        deadline = time.monotonic() + 5
        while alive(pids[0]) and time.monotonic() < deadline:
            time.sleep(0.1)
        theirs.check("the inferior process is gone", False, alive(pids[0]))

    if scenario == "session":
        ours.check("setBreakpoints sent the fixture line", [{"line": expect["bp_line"]}],
                   [r["arguments"]["breakpoints"] for r, _ in cex if r["command"] == "setBreakpoints"][0])
        theirs.check("GDB initially answered the breakpoint unverified/pending", False, bp_response(gex, expect["bp_line"])["verified"])
        theirs.check("GDB later verified it on the debug-info line (breakpoint event)", [True] * len(verified_events(gdb, expect["bp_line"])),
                     verified_events(gdb, expect["bp_line"]))
        theirs.check("at least one verification event", True, len(verified_events(gdb, expect["bp_line"])) >= 1)
        stops = base.events(client, "stopped")
        ours.check("first stop reason", "breakpoint", stops[0]["body"]["reason"])
        ours.check("wire stack frames (callee, caller)", [(expect["callee"], expect["bp_line"]), ("main", expect["call_line"])],
                   stop_frames(client, 0)[:2])
        ours.check("wire named parameter value", expect["param_value"], argument_value(client, 0))
        ours.check("one next request", 1, len([r for r, _ in cex if r["command"] == "next"]))
        ours.check("second stop reason", "step", stops[1]["body"]["reason"])
        ours.check("wire stack after the step", ("main", expect["after_line"]), stop_frames(client, 1)[0])
        finish(client)
        gdb_exit_zero()
        inferior_gone()
    elif scenario == "unverified":
        ours.check("the no-code line was answered unverified", False, bp_response(cex, expect["nocode_line"])["verified"])
        theirs.check("GDB never verified the no-code line", [], verified_events(gdb, expect["nocode_line"]))
        theirs.check("GDB verified the statement line", True, any(verified_events(gdb, expect["bp_line"])))
        ours.check("only one breakpoint stop", 1, len([e for e in base.events(client, "stopped") if e["body"]["reason"] == "breakpoint"]))
        ours.check("stop frames", [(expect["callee"], expect["bp_line"]), ("main", expect["call_line"])], stop_frames(client, 0)[:2])
        finish(client)
        gdb_exit_zero()
        inferior_gone()
    elif scenario == "guarded":
        setbps = [r["arguments"]["breakpoints"] for r, _ in cex if r["command"] == "setBreakpoints"]
        sent_condition = any(any("condition" in b for b in entry) for entry in setbps)
        sent_log = any(any("logMessage" in b for b in entry) for entry in setbps)
        if editor == "vim":
            ours.check("Vimspector really sent a condition and a log message", (True, True), (sent_condition, sent_log))
            for line, kind in ((expect["call_line"], "condition"), (expect["after_line"], "logpoint")):
                answer = bp_response(cex, line)
                ours.check(f"the {kind} was answered unverified by the guard", False, answer["verified"])
                ours.check(f"the guard said why ({kind})", True, answer["message"].startswith("refused by the guard"))
                theirs.check(f"GDB never saw the {kind} line", True,
                             all(line not in [b["line"] for b in r["arguments"].get("breakpoints", [])]
                                 for r, _ in gex if r["command"] == "setBreakpoints"))
        else:
            ours.check("dape sent neither a condition nor a log message (it dropped them itself)", (False, False),
                       (sent_condition, sent_log))
            ours.check("so GDB set the formerly conditional lines as plain breakpoints and stopped at the first",
                       ["breakpoint"], [e["body"]["reason"] for e in base.events(client, "stopped")][:1])
        evaluates = [(r, p) for r, p in cex if r["command"] == "evaluate"]
        ours.check("the client sent evaluate", True, bool(evaluates))
        ours.check("every evaluate was a failed typed refusal", [(False, REFUSAL, 1001)] * len(evaluates),
                   [(p["success"], p["message"], p["body"]["error"]["id"]) for _, p in evaluates])
        theirs.check("GDB received no evaluate", 0, len([1 for r, _ in gex if r["command"] == "evaluate"]))
        ours.check("the guard refused only evaluate", sorted({f"evaluate:{REFUSAL}"}),
                   sorted({f"{r['command']}:{p['message']}" for r, p in cex
                           if p is not None and not p["success"] and p["message"] == REFUSAL}))
        # Failures that come from GDB itself (e.g. terminate after the program exited) are recorded, not hidden.
        ours.checks.append({"leg": "client<->guard", "name": "other failed responses (recorded)", "expected": None,
                            "observed": sorted({f"{r['command']}:{p['message']}" for r, p in cex
                                                if p is not None and not p["success"] and p["message"] != REFUSAL}), "ok": True})
        if editor == "vim":
            ours.check("stop frames", [(expect["callee"], expect["bp_line"]), ("main", expect["call_line"])], stop_frames(client, 0)[:2])
            ours.check("only the plain breakpoint stopped the program", ["breakpoint"], [e["body"]["reason"] for e in base.events(client, "stopped")])
        else:
            ours.check("first stop frames (main, at the formerly conditional line)", ("main", expect["call_line"]), stop_frames(client, 0)[0])
        finish(client)
        gdb_exit_zero()
        inferior_gone()
    elif scenario == "adapter-dies":
        exits = [e for e in gdb if e.get("meta") == "exit"]
        theirs.check("gdb ended by SIGKILL", 9, exits[0]["signal"])
        ours.check("no terminated event after the kill", [], base.events(client, "terminated"))
        ours.check("no exited event after the kill", [], base.events(client, "exited"))
        cexit = [e for e in client if e.get("meta") == "exit"]
        ours.check("the guard process ended (client leg exit record)", 1, len(cexit))
        inferior_gone()
    elif scenario == "stop":
        ender = "terminate" if editor == "emacs" else "disconnect"
        ours.check(f"the client ended the session with {ender}", True, any(r["command"] == ender for r, _ in cex))
        ours.check("the program never ran to its output", [], [e for e in base.events(client, "output")
                                                                  if e["body"].get("category") == "stdout" and expect["output"] in e["body"]["output"]])
        gdb_exit_zero()
        inferior_gone()
    return ours.checks + theirs.checks


def run_case(root: Path, editor: str, scenario: str, khan: Path, vimspector: Path, dape: Path) -> dict:
    name = f"{editor}-{scenario}"
    case, expect = prepare_case(root, name, editor, scenario, khan)
    before = {p.name: base.sha256(p) for p in case.iterdir() if p.is_file() and not p.is_symlink()}
    python3 = which("python3")
    env = dict(os.environ, KHAN_DAP_CASE=str(case), KHAN_DAP_TEE=str(TEE), KHAN_DAP_GUARD=str(GUARD),
               KHAN_DAP_TEE_REAL=python3, KHAN_DAP_TEE_LOG=str(case / "client-transcript.jsonl"),
               KHAN_DAP_TEE_NEXT_REAL=which("gdb"), KHAN_DAP_TEE_NEXT_LOG=str(case / "gdb-transcript.jsonl"),
               KHAN_EDITOR_VIM=str(EDITORS / "vim"), KHAN_EDITOR_EMACS=str(EDITORS / "emacs"),
               HOME=str(case / "home"), TERM="xterm", LANG="C.UTF-8", LC_ALL="C.UTF-8")
    for key in ("KHAN_DAP_VIMSPECTOR", "KHAN_DAP_DAPE"):
        env.pop(key, None)
    if scenario != "missing-client":
        env["KHAN_DAP_VIMSPECTOR" if editor == "vim" else "KHAN_DAP_DAPE"] = str(vimspector if editor == "vim" else dape)
    if editor == "vim":
        code = base.run_pty(["vim", "--clean", "-N", "-S", str(EDITORS / "tests/vim-dap-native-runtime.vim")], env, case,
                            case / "vim-pty.log", 150)
    else:
        result = subprocess.run(["emacs", "--batch", "-Q", "-l", str(EDITORS / "tests/emacs-dap-native-runtime.el")],
                                env=env, cwd=case, capture_output=True, timeout=150)
        (case / "emacs.stdout").write_bytes(result.stdout)
        (case / "emacs.stderr").write_bytes(result.stderr)
        code = result.returncode
    receipt_path = case / "receipt.json"
    if not receipt_path.exists():
        raise RuntimeError(f"{name}: editor produced no receipt (exit {code}); logs in {case}")
    receipt = json.loads(receipt_path.read_text())
    if code != 0 or receipt.get("status") != "pass":
        raise RuntimeError(f"{name}: editor receipt failed (exit {code}): {receipt.get('error')}; logs in {case}")
    for filename, digest in before.items():
        if base.sha256(case / filename) != digest:
            raise RuntimeError(f"{name}: editor mutated {filename}")
    executed = sorted(p.name for p in case.iterdir() if p.name.startswith("executed-"))
    if executed:
        raise RuntimeError(f"{name}: a project/debugger file executed: {executed}")
    stray = [p.name for p in case.iterdir()
             if p.name.endswith(("~", ".swp", ".swo", ".swn", ".un~")) or p.name.startswith(("#", ".#", ".saves"))]
    if stray:
        raise RuntimeError(f"{name}: stray autosave/swap files: {stray}")
    if editor == "vim" and (case / "home/.vimspector.log").exists():
        shutil.copy(case / "home/.vimspector.log", case / "vimspector.log")
    shutil.rmtree(case / "home")
    for scratch in ("link-prog", "gw-prog"):
        (case / scratch).unlink()
    shutil.rmtree(case / "sub")
    leftover = subprocess.run(["pgrep", "-f", str(case)], capture_output=True, text=True).stdout.split()
    leftover = [pid for pid in leftover if pid != str(os.getpid())]
    if leftover:
        time.sleep(2)
        leftover = [pid for pid in subprocess.run(["pgrep", "-f", str(case)], capture_output=True, text=True).stdout.split()
                    if pid != str(os.getpid())]
    if leftover:
        raise RuntimeError(f"{name}: processes referring to the case dir still running: {leftover}")
    wire = "no adapter process: both transcript files absent"
    if scenario in ("refusals", "missing-client", "source-newer"):
        for transcript in ("client-transcript.jsonl", "gdb-transcript.jsonl"):
            if (case / transcript).exists():
                raise RuntimeError(f"{name}: a process was spawned during a refusal")
    else:
        wire = len(verify(scenario, editor, expect, case))
    # The retained evidence excludes the executables themselves (digests recorded instead).
    digests = {p: base.sha256(case / p) for p in ("native-prog", "plain-prog") if (case / p).exists()}
    for p in digests:
        (case / p).unlink()
    return {"case": name, "editor": editor, "scenario": scenario, "status": "pass",
            "editor_checks": len(receipt["checks"]), "wire_checks": wire, "receipt": f"{name}/receipt.json",
            "executables_sha256": digests, "files_unchanged": sorted(before)}


def lldb_availability(root: Path) -> dict:
    """Where lldb / lldb-dap exist on this host; the pinned SDK's own pair is the one driven below."""
    sdk = PINNED_SDK / "bin"
    searched = ["/usr", "/opt", "/var/lib/flatpak", "/usr/local", str(PINNED_SDK)]
    found = []
    for directory in searched:
        result = subprocess.run(["find", directory, "-xdev", "(", "-name", "lldb", "-o", "-name", "lldb-dap*", "-o", "-name", "lldb-vscode",
                                 ")", "-type", "f"], capture_output=True, text=True, timeout=300)
        found += [line for line in result.stdout.splitlines() if line]
    record = {
        "pinned_llvm23_sdk_bin": str(sdk),
        "pinned_llvm23_sdk_lldb_entries": sorted(p.name for p in sdk.iterdir() if "lldb" in p.name),
        "pinned_llvm23_sdk_tools_present": sorted(p.name for p in sdk.iterdir())[:80],
        "PATH_which_lldb": shutil.which("lldb"), "PATH_which_lldb_dap": shutil.which("lldb-dap"),
        "directories_searched": searched, "files_found": sorted(set(found)),
        "rpm_packages_mentioning_lldb": subprocess.run(["rpm", "-qa"], capture_output=True, text=True).stdout.lower().count("lldb"),
        "note": "found files outside the pinned SDK are unpinned third-party toolchains and are neither run nor examined; "
                "the pinned SDK's lldb-dap is the one driven below",
    }
    (root / "lldb-availability.json").write_text(json.dumps(record, indent=2) + "\n")
    return record


def lldb_observation(root: Path, khan: Path) -> dict:
    """Protocol-level observation of the pinned SDK's lldb-dap; not editor evidence."""
    out = root / "lldb-dap-observation"
    out.mkdir(mode=0o700)
    (out / "native.kh").write_text(FIXTURE.read_text())
    exe = build(khan, out, "native-prog", True)
    _, code_lines = line_table(exe)
    expect = derive(FIXTURE.read_text(), code_lines)
    record: dict = {"unpinned": False, "label": "observation only: the pinned SDK's lldb-dap, not reviewed as an editor adapter, not driven by an editor",
                    "path": str(LLDB_DAP), "sha256": base.sha256(LLDB_DAP),
                    "version": tool_version(str(LLDB_DAP), "--version"),
                    "lldb": tool_version(str(LLDB_DAP.with_name("lldb")), "--version")}
    env = dict(os.environ, KHAN_DAP_TEE_REAL=str(LLDB_DAP), KHAN_DAP_TEE_LOG=str(out / "wire-transcript.jsonl"))
    env.pop("KHAN_DAP_TEE_NEXT_REAL", None)
    child = subprocess.Popen([str(TEE)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env, cwd=out)
    seq = [0]

    def send(command: str, arguments: dict | None = None) -> None:
        seq[0] += 1
        message = {"seq": seq[0], "type": "request", "command": command}
        if arguments is not None:
            message["arguments"] = arguments
        body = json.dumps(message).encode()
        child.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        child.stdin.flush()

    def receive() -> dict | None:
        length = None
        while True:
            line = child.stdout.readline()
            if not line:
                return None
            line = line.strip()
            if not line:
                break
            if line.lower().startswith(b"content-length"):
                length = int(line.split(b":")[1])
        return json.loads(child.stdout.read(length))

    def until(predicate, limit=30.0) -> list[dict]:
        seen, deadline = [], time.monotonic() + limit
        while time.monotonic() < deadline:
            message = receive()
            if message is None:
                break
            seen.append(message)
            if predicate(message):
                break
        return seen

    steps: dict = {}
    try:
        send("initialize", {"adapterID": "khan-observation", "pathFormat": "path", "linesStartAt1": True, "columnsStartAt1": True})
        until(lambda m: m.get("command") == "initialize")
        send("launch", {"program": str(exe), "cwd": str(out)})
        until(lambda m: m.get("event") == "initialized")
        send("setBreakpoints", {"source": {"path": str(out / "native.kh")},
                                "breakpoints": [{"line": expect["bp_line"]}, {"line": expect["nocode_line"]}]})
        answered = until(lambda m: m.get("command") == "setBreakpoints")[-1]["body"]["breakpoints"]
        steps["breakpoints"] = [{"line": b.get("line"), "verified": b["verified"]} for b in answered]
        send("configurationDone")
        stopped = [m for m in until(lambda m: m.get("event") in ("stopped", "terminated")) if m.get("event") == "stopped"]
        steps["stopped"] = bool(stopped)
        if stopped:
            thread = stopped[-1]["body"]["threadId"]
            send("stackTrace", {"threadId": thread})
            frames = until(lambda m: m.get("command") == "stackTrace")[-1]["body"]["stackFrames"]
            steps["frames"] = [(f["name"], f["line"]) for f in frames[:3]]
            send("scopes", {"frameId": frames[0]["id"]})
            scopes = until(lambda m: m.get("command") == "scopes")[-1]["body"]["scopes"]
            steps["scopes"] = [s["name"] for s in scopes]
            values = {}
            for scope in scopes[:1]:
                send("variables", {"variablesReference": scope["variablesReference"]})
                for v in until(lambda m: m.get("command") == "variables")[-1]["body"]["variables"]:
                    values[v["name"]] = v["value"]
            steps["first_scope_values"] = values
            send("next", {"threadId": thread})
            until(lambda m: m.get("event") == "stopped")
            send("stackTrace", {"threadId": thread})
            steps["frame_after_next"] = [(f["name"], f["line"]) for f in
                                         until(lambda m: m.get("command") == "stackTrace")[-1]["body"]["stackFrames"][:1]]
            send("continue", {"threadId": thread})
            tail = until(lambda m: m.get("event") == "terminated", 20)
            steps["output"] = "".join(m["body"]["output"] for m in tail if m.get("event") == "output" and m["body"].get("category") == "stdout")
            steps["exited"] = [m["body"]["exitCode"] for m in tail if m.get("event") == "exited"]
        send("disconnect")
        until(lambda m: m.get("command") == "disconnect", 10)
    finally:
        child.stdin.close()
        child.wait(timeout=20)
    record["observed"] = steps
    # Check against the derived expectations; a mismatch is recorded, not hidden.
    record["expected"] = {"bp_line": expect["bp_line"], "nocode_line": expect["nocode_line"], "param": expect["param"],
                          "param_value": expect["param_value"], "after_line": expect["after_line"], "output": expect["output"]}
    frames = steps.get("frames", [])
    aspects = {
        "line breakpoint verified on the statement line": steps.get("breakpoints", [{}])[0].get("verified") is True,
        "no-code line reported unverified": steps.get("breakpoints", [{}, {}])[1].get("verified") is False,
        "stopped at the breakpoint": bool(steps.get("stopped")),
        "innermost frame function is the source name": bool(frames) and frames[0][0] == expect["callee"],
        "innermost frame line": bool(frames) and frames[0][1] == expect["bp_line"],
        "caller frame line": len(frames) > 1 and frames[1][1] == expect["call_line"],
        "named parameter value": steps.get("first_scope_values", {}).get(expect["param"]) == expect["param_value"],
        "next from the callee lands on the line after the call": steps.get("frame_after_next", [[None, None]])[0][1] == expect["after_line"],
        "program output": expect["output"] in steps.get("output", ""),
        "exit code 0": steps.get("exited") == [0],
    }
    record["aspects"] = aspects
    record["differences_from_expectation"] = [name for name, ok in aspects.items() if not ok]
    record["matches_expectations"] = not record["differences_from_expectation"]
    (out / "native-prog").unlink()
    (out / "observation.json").write_text(json.dumps(record, indent=2) + "\n")
    return record


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--khan", required=True, type=Path)
    parser.add_argument("--vimspector", required=True, type=Path)
    parser.add_argument("--dape", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--only", help="Debugging aid: comma-separated case names; the run is then reported PARTIAL")
    args = parser.parse_args()
    khan = args.khan.resolve(strict=True)
    vimspector, dape = args.vimspector.resolve(strict=True), args.dape.resolve(strict=True)
    for tool in ("clang", "llvm-dwarfdump", "readelf", "gdb", "python3", "vim", "emacs", "llvm-as", "llvm-objcopy"):
        which(tool)
    vimspector_pin, vimspector_inventory = base.check_pin(
        vimspector, EDITORS / "vimspector-pin-v1.json", "Vimspector",
        {"autoload/vimspector.vim": "autoload_vimspector_vim_sha256", "python3/vimspector/debug_session.py": "debug_session_py_sha256"})
    dape_pin, dape_inventory = base.check_pin(dape, EDITORS / "dape-pin-v1.json", "dape", {"dape.el": "dape_el_sha256"})
    root = args.output.resolve()
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    os.chmod(root, 0o700)
    identity = {
        "khan_sha256": base.sha256(khan), "khan_path_at_run": str(khan),
        "gdb": {"path": which("gdb"), "sha256": base.sha256(Path(which("gdb"))), "version": tool_version("gdb", "--version")},
        "clang": {"path": which("clang"), "version": tool_version("clang", "--version")},
        "llvm_dwarfdump": tool_version("llvm-dwarfdump", "--version"), "readelf": tool_version("readelf", "--version").splitlines()[0],
        "vim": tool_version("vim", "--version"), "emacs": tool_version("emacs", "--version"), "python3": sys.version,
        "vimspector_pin": vimspector_pin, "dape_pin": dape_pin,
        "fixture_sha256": base.sha256(FIXTURE),
        "harness_files": {p.relative_to(KHAN).as_posix(): base.sha256(p) for p in (
            EDITORS / "tests/run_dap_native.py", EDITORS / "tests/run_dap.py", TEE, GUARD,
            EDITORS / "tests/vim-dap-native-runtime.vim", EDITORS / "tests/emacs-dap-native-runtime.el",
            EDITORS / "vim/plugin/khan_native_debug.vim", EDITORS / "vim/autoload/khan_native_debug.vim",
            EDITORS / "emacs/khan-native-debug.el", FIXTURE)},
        "how_the_editors_ran": {
            "vim": "real vim --clean -N -S tests/vim-dap-native-runtime.vim inside a pty (50x200), HOME=<case>/home",
            "emacs": "real emacs --batch -Q -l tests/emacs-dap-native-runtime.el, HOME=<case>/home",
            "adapter": "tests/dap-tee.py in the python3 slot (client<->guard) and in the gdb slot (guard<->gdb)"},
        "not_claimed": ["GDB is not LLDB", "no K007 acceptance", "optimized builds not covered", "Neovim not covered",
                        "bounded real-editor smoke tests on one scalar fixture, not full P007 qualification"],
    }
    (root / "identities.json").write_text(json.dumps(identity, indent=2) + "\n")
    (root / "vimspector-source-inventory.json").write_text(json.dumps(vimspector_inventory, indent=2) + "\n")
    (root / "dape-source-inventory.json").write_text(json.dumps(dape_inventory, indent=2) + "\n")
    only = set(args.only.split(",")) if args.only else None
    results = []
    for editor in ("vim", "emacs"):
        for scenario in SCENARIOS:
            if only is not None and f"{editor}-{scenario}" not in only:
                continue
            outcome = run_case(root, editor, scenario, khan, vimspector, dape)
            print(f"ok {outcome['case']}: {outcome['editor_checks']} editor checks, wire {outcome['wire_checks']}")
            results.append(outcome)
    observation = availability = None
    if only is None or "lldb-dap" in only:
        availability = lldb_availability(root)
        observation = lldb_observation(root, khan)
        print(f"observation pinned lldb-dap (protocol-level, no editor): differences={observation['differences_from_expectation']}")
    (root / "results.json").write_text(json.dumps({"cases": results, "lldb_availability": availability, "lldb_dap_observation": observation}, indent=2) + "\n")
    # One excerpt from the first case: the exact executable's line table and ELF line mapping.
    first = next((root / r["case"] for r in results if r["scenario"] == "session"), None)
    if first is not None:
        shutil.copy(first / "dwarf-line-table.txt", root / "dwarf-line-table-excerpt.txt")
    manifest = {p.relative_to(root).as_posix(): {"bytes": p.stat().st_size, "sha256": base.sha256(p)}
                for p in sorted(root.rglob("*")) if p.is_file() and p.name != "manifest.json"}
    (root / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"{'PARTIAL' if only else 'PASS'} {len(results)} actual editor native-debug cases "
          f"({', '.join(r['case'] for r in results)}); evidence={root}")


if __name__ == "__main__":
    main()
