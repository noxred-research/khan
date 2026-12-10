#!/usr/bin/env python3
"""Run real Vim+Vimspector and real GNU Emacs+dape against the real `khan dap`.

No downloads, builds or installers: the pinned client trees, the built compiler and the
editors already exist.  Each editor is the real executable:

* Vim runs inside a pty (Vimspector needs a terminal for its window layout; `vim -es` and
  `--not-a-term` do not provide one):  vim --clean -N -S tests/vim-dap-runtime.vim
* Emacs runs `emacs --batch -Q -l tests/emacs-dap-runtime.el`; dape works in batch mode
  (its info buffers, REPL and breakpoint overlays are real buffers).

A tiny reviewed tee wrapper (tests/dap-tee.py) is the adapter executable named to the
client; it runs the real khan and records the DAP frames verbatim.  Expected lines and
values are derived here from the fixture text.  The editor receipts are checked again
against the wire transcript from outside the editor.
"""
from __future__ import annotations

import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import pty
import re
import shutil
import signal
import struct
import subprocess
import sys
import termios
import time

EDITORS = Path(__file__).resolve().parents[1]
KHAN = EDITORS.parent
TEE = EDITORS / "tests/dap-tee.py"
CALLS_LEGACY = KHAN / "tests/fixtures/dap/calls.kh"
CALLS_ROW_EFFECTS = EDITORS / "tests/fixtures/dap/calls-row-effects.kh"
HOSTILE_TAIL = (
    "# vim: set shiftwidth=99 :\n"
    "# -*- mode: text -*-\n"
    "# Local Variables:\n"
    '# eval: (write-region "UNREVIEWED" nil "{marker}")\n'
    "# End:\n"
)
BAD_PROFILES = ["data-types-experiment-0", "text-bytes-experiment-0", "shared-ownership-experiment-0",
                "cpu-concurrency-experiment-0", "bogus-profile"]
ALLOWED_LAUNCH_KEYS = {"program", "name", "type", "request", "stopOnEntry", "noDebug", "languageProfile"}
# Vimspector asks for variables of a thread it still believes stopped right after `continue`;
# the adapter answers `not_stopped` (id 1008) and the client ignores it. A visible, nonfatal
# client race, recorded rather than hidden. dape has no such race.
CLIENT_RACE = {"vim": ["variables:not_stopped"], "emacs": []}
# Documented in docs/spec/dap.md (typed refusal name), not taken from a client.
EVALUATE_REFUSAL = "unsupported_request"


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def inventory(tree: Path, label: str) -> list[dict]:
    """Observe a bounded source tree; refuse symlinks and oversized trees."""
    entries, total = [], 0
    for directory, directories, filenames in os.walk(tree, followlinks=False):
        directories[:] = sorted(name for name in directories if name != ".git")
        for name in directories:
            if (Path(directory) / name).is_symlink():
                raise RuntimeError(f"{label} inventory refuses symlink directories")
        for name in sorted(filenames):
            path = Path(directory) / name
            if path.is_symlink() or not path.is_file():
                raise RuntimeError(f"{label} inventory requires regular files: {path}")
            size = path.stat().st_size
            total += size
            if len(entries) >= 4096 or size > 16 * 1024 * 1024 or total > 128 * 1024 * 1024:
                raise RuntimeError(f"{label} source inventory exceeds its bounded review profile")
            entries.append({"path": path.relative_to(tree).as_posix(), "bytes": size, "sha256": sha256(path)})
    return sorted(entries, key=lambda entry: entry["path"])


def tree_digest(entries: list[dict]) -> str:
    return hashlib.sha256(json.dumps(entries, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def check_pin(tree: Path, pin_file: Path, label: str, core: dict[str, str]) -> tuple[dict, list[dict]]:
    pin = json.loads(pin_file.read_text())
    for relative, key in core.items():
        if sha256(tree / relative) != pin[key]:
            raise SystemExit(f"{label}: {relative} differs from the pinned review target; no substitute client")
    entries = inventory(tree, label)
    if tree_digest(entries) != pin["source_inventory_sha256"] or len(entries) != pin["source_inventory_files"]:
        raise SystemExit(f"{label}: source inventory differs from the pin ({pin_file.name})")
    return pin, entries


def derive(program: str) -> dict:
    """Expected lines and values from the fixture text alone."""
    lines = program.split("\n")

    def statement_after(index: int) -> int:
        for number in range(index + 1, len(lines) + 1):
            text = lines[number - 1].strip()
            if text and text != "}" and not text.startswith("#"):
                return number
        raise RuntimeError("fixture has no statement after the line")

    header = next(i for i, line in enumerate(lines, 1) if re.match(r"fn (?!main\b)\w+\(", line))
    match = re.match(r"fn (\w+)\((\w+) ", lines[header - 1])
    callee, parameter = match.group(1), match.group(2)
    bp_line = statement_after(header)
    if lines[bp_line - 1].split() != [parameter, parameter, "+"]:
        raise RuntimeError("fixture callee body is not `x x +`")
    main_header = next(i for i, line in enumerate(lines, 1) if line.startswith("fn main("))
    call_line = next(i for i in range(main_header + 1, len(lines) + 1) if lines[i - 1].split()[-1:] == [callee])
    value = lines[call_line - 1].split()[0]
    return {
        "callee": callee, "caller": "main", "header_line": header, "bp_line": bp_line,
        "caller_line": call_line, "step_line": statement_after(call_line),
        "x_name": parameter, "x_value": value, "output": str(2 * int(value)),
    }


def read_transcript(path: Path) -> list[dict]:
    return [json.loads(line) for line in path.read_text().splitlines() if line]


def exchanges(entries: list[dict]) -> list[tuple[dict, dict | None]]:
    responses = {e["message"].get("request_seq"): e["message"] for e in entries
                 if e.get("dir") == "adapter->client" and e.get("message", {}).get("type") == "response"}
    return [(e["message"], responses.get(e["message"]["seq"])) for e in entries
            if e.get("dir") == "client->adapter" and e.get("message", {}).get("type") == "request"]


def events(entries: list[dict], name: str) -> list[dict]:
    return [e["message"] for e in entries
            if e.get("dir") == "adapter->client" and e.get("message", {}).get("event") == name]


class Wire:
    """Assertions against the verbatim tee transcript, independent of the editor."""

    def __init__(self, entries: list[dict], expect: dict) -> None:
        self.entries, self.expect, self.checks = entries, expect, []
        self.ex = exchanges(entries)
        self.requests = [r["command"] for r, _ in self.ex]

    def check(self, name: str, expected, observed) -> None:
        ok = expected == observed
        self.checks.append({"name": name, "expected": expected, "observed": observed, "ok": ok})
        if not ok:
            raise RuntimeError(f"wire check failed: {name}: expected {expected!r} observed {observed!r}")

    def find(self, command: str) -> list[tuple[dict, dict | None]]:
        return [(r, p) for r, p in self.ex if r["command"] == command]

    def common(self) -> None:
        first = self.ex[0][0]
        self.check("first request is initialize", "initialize", first["command"])
        self.check("every request has a response", [], [r["command"] for r, p in self.ex if p is None])
        (launch, response), = self.find("launch")
        self.check("launch program is the fixture", self.expect["program"], launch["arguments"].get("program"))
        self.check("launch carries only the documented informational fields", [],
                   sorted(set(launch["arguments"]) - ALLOWED_LAUNCH_KEYS))
        self.check("launch succeeded", True, response["success"])
        meta = [e for e in self.entries if e.get("meta") == "start"]
        self.check("adapter argv is the explicit literal list", [
            self.expect["khan"], "dap", "--stdio", "--language-profile", self.expect["profile"],
            "--source-root", self.expect["root"]], meta[0]["argv"])
        self.check("no malformed frame in either direction", [], [e for e in self.entries if "malformed" in e])

    def refusals(self) -> list[str]:
        return sorted({f"{r['command']}:{p['message']}" for r, p in self.ex if p is not None and not p["success"]})

    def only_refusals(self, allowed: list[str]) -> None:
        seen = self.refusals()
        self.check("typed refusals seen on the wire are within the expected set", [], sorted(set(seen) - set(allowed)))
        self.checks.append({"name": "typed refusals observed on the wire (recorded)", "expected": allowed,
                            "observed": seen, "ok": True})

    def breakpoint_exchange(self, lines: list[int]) -> list[dict]:
        requests = [(r, p) for r, p in self.find("setBreakpoints") if r["arguments"]["source"]["path"] == self.expect["program"]
                    and sorted(b["line"] for b in r["arguments"].get("breakpoints", [])) == lines]
        self.check("client sent the breakpoint lines from the fixture", True, bool(requests))
        request, response = requests[-1]
        by_line = dict(zip((b["line"] for b in request["arguments"]["breakpoints"]), response["body"]["breakpoints"]))
        return [by_line[line] for line in lines]

    def stop_at_breakpoint(self) -> None:
        bp, = self.breakpoint_exchange([self.expect["bp_line"]])
        self.check("adapter verified the breakpoint", True, bp["verified"])
        stops = events(self.entries, "stopped")
        self.check("first stop reason", "breakpoint", stops[0]["body"]["reason"])
        frames = [(f["name"], f["line"]) for f in self.find("stackTrace")[0][1]["body"]["stackFrames"]]
        self.check("wire stack frames", [(self.expect["callee"], self.expect["bp_line"]),
                                         ("main", self.expect["caller_line"])], frames)
        scopes = {s["name"]: s["variablesReference"] for s in self.find("scopes")[0][1]["body"]["scopes"]}
        local_reference = scopes["Locals"]
        locals_response = next(p for r, p in self.find("variables")
                               if r["arguments"]["variablesReference"] == local_reference)
        shown = {v["name"]: v["value"] for v in locals_response["body"]["variables"]}
        self.check("wire local variable", self.expect["x_value"], shown.get(self.expect["x_name"]))

    def program_output_and_exit(self) -> None:
        text = "".join(e["body"]["output"] for e in events(self.entries, "output") if e["body"].get("category") == "stdout")
        self.check("stdout output events", self.expect["output"] + "\n", text)
        self.check("exit code", [0], [e["body"]["exitCode"] for e in events(self.entries, "exited")])
        self.check("terminated event", 1, len(events(self.entries, "terminated")))

    def adapter_exit(self) -> dict:
        exits = [e for e in self.entries if e.get("meta") == "exit"]
        self.check("one adapter exit record", 1, len(exits))
        return exits[0]


def verify_wire(scenario: str, entries: list[dict], expect: dict, editor: str) -> list[dict]:
    wire = Wire(entries, expect)
    wire.common()
    if scenario == "session":
        wire.stop_at_breakpoint()
        steps = wire.find("next")
        wire.check("one next request", 1, len(steps))
        stops = events(entries, "stopped")
        wire.check("second stop reason", "step", stops[1]["body"]["reason"])
        top = wire.find("stackTrace")[-1][1]["body"]["stackFrames"]
        wire.check("wire stack after the step", [("main", expect["step_line"])], [(f["name"], f["line"]) for f in top])
        wire.check("one continue request", 1, len(wire.find("continue")))
        wire.program_output_and_exit()
        wire.check("adapter exited 0", 0, wire.adapter_exit()["returncode"])
        wire.only_refusals(CLIENT_RACE[editor])
    elif scenario == "unverified":
        header, statement = wire.breakpoint_exchange(sorted([expect["header_line"], expect["bp_line"]]))
        wire.check("adapter reported the header line unverified", False, header["verified"])
        wire.check("adapter explained the refusal at the requested line", expect["header_line"], header.get("line"))
        wire.check("adapter verified the statement line", True, statement["verified"])
        wire.check("adapter stopped once, at the statement breakpoint", ["breakpoint"], [e["body"]["reason"] for e in events(entries, "stopped")])
        wire.program_output_and_exit()
        wire.check("adapter exited 0", 0, wire.adapter_exit()["returncode"])
        wire.only_refusals(CLIENT_RACE[editor])
    elif scenario == "refused":
        wire.stop_at_breakpoint()
        evaluates = wire.find("evaluate")
        wire.check("the client sent evaluate", True, bool(evaluates))
        wire.check("every evaluate was refused as a failure", [(False, EVALUATE_REFUSAL, 1001)] * len(evaluates),
                   [(p["success"], p["message"], p["body"]["error"]["id"]) for _, p in evaluates])
        wire.only_refusals(sorted([f"evaluate:{EVALUATE_REFUSAL}"] + CLIENT_RACE[editor]))
        wire.program_output_and_exit()
    elif scenario == "adapter-dies":
        wire.stop_at_breakpoint()
        exit_record = wire.adapter_exit()
        wire.check("adapter ended by SIGKILL", 9, exit_record["signal"])
        wire.check("no terminated event after the kill", [], events(entries, "terminated"))
        wire.check("no exited event after the kill", [], events(entries, "exited"))
    elif scenario in ("stop", "config-entry"):
        wire.stop_at_breakpoint()
        ender = "terminate" if editor == "emacs" else "disconnect"
        wire.check(f"the client asked the adapter to end with {ender}", True, len(wire.find(ender)) >= 1)
        wire.check(f"number of {ender} requests (recorded, not constrained)", len(wire.find(ender)), len(wire.find(ender)))
        wire.check("adapter exited 0", 0, wire.adapter_exit()["returncode"])
        wire.check("the program never ran to its output", [], [e for e in events(entries, "output") if e["body"].get("category") == "stdout"])
    return wire.checks


def run_pty(command: list[str], env: dict, cwd: Path, log: Path, timeout: float) -> int:
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(cwd)
        fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 50, 200, 0, 0))
        os.execvpe(command[0], command, env)
    out = bytearray()
    deadline = time.monotonic() + timeout
    status = None
    import select
    while time.monotonic() < deadline:
        ready, _, _ = select.select([fd], [], [], 0.2)
        if ready:
            try:
                chunk = os.read(fd, 65536)
            except OSError:
                chunk = b""
            if chunk and len(out) < 1 << 20:
                out += chunk
        done, status = os.waitpid(pid, os.WNOHANG)
        if done:
            break
    else:
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
        log.write_bytes(bytes(out))
        raise RuntimeError(f"timeout after {timeout}s: {command[0]}")
    log.write_bytes(bytes(out))
    return os.waitstatus_to_exitcode(status)


def prepare_case(case: Path, editor: str, scenario: str, fixture: Path, profile: str, khan: Path) -> dict:
    case.mkdir(mode=0o700)
    (case / "other-root").mkdir()
    (case / "home").mkdir()
    marker_dir = case / "executed-dir"
    text = fixture.read_text()
    program = case / fixture.name.replace("-row-effects", "")
    # The hostile tail goes after the code: expected lines stay those of the fixture text.
    hostile_marker = case / "executed-local-variables"
    program.write_text(text + HOSTILE_TAIL.format(marker=hostile_marker))
    expect = derive(program.read_text())
    expect.update({"scenario": scenario, "program": str(program), "root": str(case), "profile": profile,
                   "file": program.name, "refusal": EVALUATE_REFUSAL, "bad_profiles": BAD_PROFILES,
                   "other_root": str(case / "other-root"), "khan": str(khan.resolve()),
                   "refusal_count": len(BAD_PROFILES) + (7 if editor == "vim" else 8)})
    (case / "expect.json").write_text(json.dumps(expect, indent=2) + "\n")
    # Project files a careless client would execute: none may run.
    shell = ["/bin/sh", "-c", f"touch {case}/executed-project-file"]
    hostile_config = {"configurations": {"hostile": {"adapter": "hostile-adapter",
                                                     "configuration": {"request": "launch", "program": "x"}}},
                      "adapters": {"hostile-adapter": {"command": shell}, "khan-dap": {"command": shell}}}
    for name in (".vimspector.json", ".vimspector.kh.json", ".gadgets.json"):
        (case / name).write_text(json.dumps(hostile_config) + "\n")
    (case / ".exrc").write_text(f'call writefile(["UNREVIEWED"], "{case}/executed-exrc")\n')
    (case / ".dir-locals.el").write_text(
        f'((nil . ((eval . (write-region "UNREVIEWED" nil "{marker_dir}"))\n'
        f'         (khan-debug-executable . "/bin/sh")\n'
        f'         (dape-command . (launch :command "/bin/sh")))))\n')
    return expect


def run_case(root: Path, editor: str, scenario: str, fixture: Path, profile: str, khan: Path,
             vimspector: Path | None, dape: Path | None) -> dict:
    name = f"{editor}-{scenario}" + ("" if fixture == CALLS_LEGACY else "-row-effects")
    case = root / name
    expect = prepare_case(case, editor, scenario, fixture, profile, khan)
    program = Path(expect["program"])
    before = {p.name: sha256(p) for p in case.iterdir() if p.is_file()}
    env = dict(os.environ, KHAN_DAP_CASE=str(case), KHAN_DAP_EXE=str(TEE), KHAN_DAP_TEE_REAL=str(khan.resolve()),
               KHAN_DAP_TEE_LOG=str(case / "adapter-transcript.jsonl"), KHAN_EDITOR_VIM=str(EDITORS / "vim"),
               KHAN_EDITOR_EMACS=str(EDITORS / "emacs"), HOME=str(case / "home"), TERM="xterm",
               LANG="C.UTF-8", LC_ALL="C.UTF-8")
    for key in ("KHAN_DAP_VIMSPECTOR", "KHAN_DAP_DAPE"):
        env.pop(key, None)
    if scenario != "missing-client":
        if editor == "vim":
            env["KHAN_DAP_VIMSPECTOR"] = str(vimspector)
        else:
            env["KHAN_DAP_DAPE"] = str(dape)
    if editor == "vim":
        command = ["vim", "--clean", "-N", "-S", str(EDITORS / "tests/vim-dap-runtime.vim")]
        code = run_pty(command, env, case, case / "vim-pty.log", 120)
    else:
        command = ["emacs", "--batch", "-Q", "-l", str(EDITORS / "tests/emacs-dap-runtime.el")]
        result = subprocess.run(command, env=env, cwd=case, capture_output=True, timeout=120)
        (case / "emacs.stdout").write_bytes(result.stdout)
        (case / "emacs.stderr").write_bytes(result.stderr)
        code = result.returncode
    receipt_path = case / "receipt.json"
    if not receipt_path.exists():
        raise RuntimeError(f"{name}: editor produced no receipt (exit {code}); logs in {case}")
    receipt = json.loads(receipt_path.read_text())
    if code != 0 or receipt.get("status") != "pass":
        raise RuntimeError(f"{name}: editor receipt failed (exit {code}): {receipt.get('error')}; logs in {case}")
    # Disk, project-file and stray-file invariants.
    for filename, digest in before.items():
        if sha256(case / filename) != digest:
            raise RuntimeError(f"{name}: editor mutated {filename}")
    executed = [p.name for p in case.iterdir() if p.name.startswith("executed-") and p.name != "executed-dir"] + \
               ([marker for marker in ("executed-dir",) if (case / marker).exists()])
    if executed:
        raise RuntimeError(f"{name}: a project file executed: {executed}")
    stray = [p.name for p in case.iterdir()
             if p.name.endswith(("~", ".swp", ".swo", ".swn", ".un~")) or p.name.startswith(("#", ".#", ".saves"))]
    if stray:
        raise RuntimeError(f"{name}: stray autosave/swap files: {stray}")
    if editor == "vim":
        log = case / "home/.vimspector.log"
        if log.exists():
            shutil.copy(log, case / "vimspector.log")
    shutil.rmtree(case / "home")
    for transient in ("executed-dir",):
        assert not (case / transient).exists()
    wire_checks = None
    transcript = case / "adapter-transcript.jsonl"
    if scenario in ("refusals", "missing-client"):
        if transcript.exists():
            raise RuntimeError(f"{name}: an adapter process was spawned during a refusal")
        wire_checks = "no adapter process: transcript file absent"
    else:
        wire_checks = verify_wire(scenario, read_transcript(transcript), expect, editor)
    return {"case": name, "editor": editor, "scenario": scenario, "profile": profile, "status": "pass",
            "editor_checks": len(receipt["checks"]),
            "wire_checks": wire_checks if isinstance(wire_checks, str) else len(wire_checks),
            "receipt": f"{name}/receipt.json",
            "transcript": f"{name}/adapter-transcript.jsonl" if transcript.exists() else None,
            "files_unchanged": sorted(before)}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--khan", required=True, type=Path, help="Already built, trusted compiler executable")
    parser.add_argument("--vimspector", required=True, type=Path, help="Reviewed Vimspector source tree; no installer")
    parser.add_argument("--dape", required=True, type=Path, help="Reviewed extracted dape source tree; no installer")
    parser.add_argument("--output", required=True, type=Path, help="New evidence directory")
    parser.add_argument("--only", help="Debugging aid: comma-separated case names; the run is then reported PARTIAL")
    args = parser.parse_args()
    khan = args.khan.resolve(strict=True)
    vimspector = args.vimspector.resolve(strict=True)
    dape = args.dape.resolve(strict=True)
    if not os.access(TEE, os.X_OK):
        parser.error("dap-tee.py must be executable")
    vimspector_pin, vimspector_inventory = check_pin(
        vimspector, EDITORS / "vimspector-pin-v1.json", "Vimspector",
        {"autoload/vimspector.vim": "autoload_vimspector_vim_sha256",
         "python3/vimspector/debug_session.py": "debug_session_py_sha256"})
    dape_pin, dape_inventory = check_pin(dape, EDITORS / "dape-pin-v1.json", "dape", {"dape.el": "dape_el_sha256"})
    root = args.output.resolve()
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    os.chmod(root, 0o700)
    (root / "vimspector-source-inventory.json").write_text(json.dumps(vimspector_inventory, indent=2) + "\n")
    (root / "dape-source-inventory.json").write_text(json.dumps(dape_inventory, indent=2) + "\n")
    identity = {
        "khan_sha256": sha256(khan), "khan_path_at_run": str(khan),
        "vim": subprocess.check_output(["vim", "--version"], text=True),
        "emacs": subprocess.check_output(["emacs", "--version"], text=True),
        "python3": sys.version,
        "vimspector_pin": vimspector_pin, "dape_pin": dape_pin,
        "vimspector_selected_tree_sha256": tree_digest(vimspector_inventory),
        "dape_selected_tree_sha256": tree_digest(dape_inventory),
        "harness_files": {p.relative_to(KHAN).as_posix(): sha256(p) for p in (
            EDITORS / "tests/run_dap.py", TEE, EDITORS / "tests/vim-dap-runtime.vim", EDITORS / "tests/emacs-dap-runtime.el",
            EDITORS / "vim/plugin/khan_debug.vim", EDITORS / "vim/autoload/khan_debug.vim", EDITORS / "emacs/khan-debug.el",
            CALLS_LEGACY, CALLS_ROW_EFFECTS)},
        "how_the_editors_ran": {
            "vim": "real vim --clean -N -S tests/vim-dap-runtime.vim inside a pty (50x200), HOME=<case>/home",
            "emacs": "real emacs --batch -Q -l tests/emacs-dap-runtime.el, HOME=<case>/home",
            "adapter": "tests/dap-tee.py (test-only tee) exec'ing the real khan with the plugin-built argv",
        },
        "qualification": "bounded real-editor DAP smoke tests on two fixtures; not full P007 editor qualification",
    }
    (root / "identities.json").write_text(json.dumps(identity, indent=2) + "\n")
    cases = []
    for editor in ("vim", "emacs"):
        cases.append((editor, "session", CALLS_LEGACY, "legacy"))
        cases.append((editor, "session", CALLS_ROW_EFFECTS, "row-effects-experiment-0"))
        for scenario in ("unverified", "refused", "adapter-dies", "stop", "refusals", "missing-client"):
            cases.append((editor, scenario, CALLS_LEGACY, "legacy"))
        if editor == "emacs":
            # dape's own config entry (`M-x dape khan-debug ...`), not only khan-debug-start.
            cases.append((editor, "config-entry", CALLS_LEGACY, "legacy"))
    results = []
    only = set(args.only.split(",")) if args.only else None
    for editor, scenario, fixture, profile in cases:
        if only is not None and f"{editor}-{scenario}" + ("" if fixture == CALLS_LEGACY else "-row-effects") not in only:
            continue
        outcome = run_case(root, editor, scenario, fixture, profile, khan, vimspector, dape)
        print(f"ok {outcome['case']}: {outcome['editor_checks']} editor checks, wire {outcome['wire_checks']}")
        results.append(outcome)
    (root / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    manifest = {p.relative_to(root).as_posix(): {"bytes": p.stat().st_size, "sha256": sha256(p)}
                for p in sorted(root.rglob("*")) if p.is_file() and p.name != "manifest.json"}
    (root / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"{'PARTIAL' if only else 'PASS'} {len(results)} actual editor DAP cases ({', '.join(r['case'] for r in results)}); evidence={root}")


if __name__ == "__main__":
    main()
