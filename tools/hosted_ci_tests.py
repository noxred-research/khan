#!/usr/bin/env python3
"""Run the Rust lib/bin unit tests that a GitHub-hosted runner can run.

    python3 tools/hosted_ci_tests.py            run them (cargo test --locked --lib --bins, minus ci/hosted-skip.json)
    python3 tools/hosted_ci_tests.py --check    verify every skipped name exists; no tests run

The skip list names tests that need an external toolchain or device the hosted runner lacks (see the reason of each
group in ci/hosted-skip.json). The local `make compiler` run does not use it.
"""
from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LIST = ROOT / "ci/hosted-skip.json"


def skipped() -> list[str]:
    data = json.loads(LIST.read_text(encoding="utf-8"))
    names = [name for group in data["groups"] for name in group["tests"]]
    if len(names) != len(set(names)) or not all(group["reason"] for group in data["groups"]):
        raise SystemExit("ci/hosted-skip.json: duplicate test names or a group without a reason")
    return names


def existing() -> set[str]:
    out = subprocess.run(["cargo", "test", "--locked", "--lib", "--bins", "--", "--list"], cwd=ROOT, check=True,
                         capture_output=True, text=True).stdout
    return {line[: -len(": test")] for line in out.splitlines() if line.endswith(": test")}


def check() -> list[str]:
    known = existing()
    return [name for name in skipped() if name not in known]


def main(argv: list[str]) -> int:
    if "--check" in argv:
        stale = check()
        for name in stale:
            print(f"skip list names a test that does not exist: {name}", file=sys.stderr)
        return 1 if stale else 0
    command = ["cargo", "test", "--locked", "--lib", "--bins", "--", "--exact"]
    for name in skipped():
        command += ["--skip", name]
    return subprocess.run(command, cwd=ROOT).returncode


if __name__ == "__main__":
    sys.exit(main(sys.argv))
