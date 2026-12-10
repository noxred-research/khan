#!/usr/bin/env python3
"""Offline install/upgrade/rollback/uninstall rehearsal of real signed releases into a scratch prefix (P008-T04).

Every step runs `release.py` inside `unshare --user --net --map-root-user` (no network interface) and records its
exit status and output. Positive steps also execute the installed `khan` against the fixture; negative steps
(tampered artifact, wrong trust store, future manifest, chain break, modified installed file) must fail closed and
leave the prefix unchanged. The receipt is a record of what ran, not a qualification.
"""
from __future__ import annotations

import argparse
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
RELEASE = HERE / "release.py"
FIXTURE = HERE.parent / "benchmarks/cases/gcd-sum.kh"


def isolated(command: list[str]) -> subprocess.CompletedProcess:
    return subprocess.run(["unshare", "--user", "--net", "--map-root-user", *command], capture_output=True, text=True, timeout=600)


def step(log: list[dict], name: str, command: list[str], *, expect_ok: bool, prefix: Path | None = None) -> dict:
    result = isolated(command)
    ok = result.returncode == 0
    record = {"step": name, "expect_ok": expect_ok, "exit": result.returncode, "as_expected": ok == expect_ok, "stdout": result.stdout.strip()[-1500:], "stderr": result.stderr.strip()[-600:]}
    if prefix is not None:
        record["prefix_files"] = sorted(str(p.relative_to(prefix)) for p in prefix.rglob("*"))[:60]
    log.append(record)
    return record


def run_installed(log: list[dict], name: str, prefix: Path, expect: str) -> None:
    result = isolated([str(prefix / "bin/khan"), "run", str(FIXTURE)])
    log.append({"step": name, "exit": result.returncode, "stdout": result.stdout.strip(), "as_expected": result.returncode == 0 and result.stdout.strip() == expect})


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--store", required=True)
    parser.add_argument("--first", required=True)
    parser.add_argument("--second", required=True)
    parser.add_argument("--trust", required=True)
    parser.add_argument("--wrong-trust", required=True, help="a trust store that does not contain the signing key")
    parser.add_argument("--bytes-only-for", nargs="*", default=[], metavar="ID",
                        help="historical candidates that are signed and byte-correct but incomplete: installed with --bytes-only, and recorded; "
                             "each is also shown to be refused without it")
    parser.add_argument("--out", required=True)
    args = parser.parse_args(argv)
    store = Path(args.store).resolve()
    log: list[dict] = []
    with tempfile.TemporaryDirectory(prefix="khan-rehearsal-") as scratch:
        scratch = Path(scratch)
        prefix = scratch / "prefix"
        base = [sys.executable, str(RELEASE)]
        flag = lambda rid: ["--bytes-only"] if rid in args.bytes_only_for else []
        common = lambda cmd, rid, strict=False: [*base, cmd, "--prefix", str(prefix), "--store", str(store), "--release-id", rid, "--trust", args.trust, *([] if strict else flag(rid))]
        for rid in args.bytes_only_for:
            step(log, f"install {rid} without --bytes-only is refused as incomplete", common("install", rid, strict=True), expect_ok=False)
            log[-1]["prefix_untouched"] = not (prefix / "state.json").exists()
        step(log, "install first", common("install", args.first), expect_ok=True, prefix=prefix)
        run_installed(log, "run installed first", prefix, "3816")
        step(log, "re-install of the installed release is refused", common("install", args.first), expect_ok=False)
        step(log, "upgrade to second", common("upgrade", args.second), expect_ok=True, prefix=prefix)
        run_installed(log, "run installed second", prefix, "3816")
        step(log, "doctor", [*base, "doctor", "--prefix", str(prefix), "--trust", args.trust], expect_ok=True)
        step(log, "rollback to first", [*base, "rollback", "--prefix", str(prefix), "--trust", args.trust], expect_ok=True)
        run_installed(log, "run installed after rollback", prefix, "3816")
        step(log, "rollback with nothing older", [*base, "rollback", "--prefix", str(prefix), "--trust", args.trust], expect_ok=False)
        step(log, "uninstall non-current second", [*base, "uninstall", "--prefix", str(prefix), "--trust", args.trust, "--release-id", args.second], expect_ok=True)
        # Negative: wrong trust store must refuse to install anything.
        step(log, "install under a trust store without the signing key", [*base, "install", "--prefix", str(scratch / "p2"), "--store", str(store), "--release-id", args.first, "--trust", args.wrong_trust, *flag(args.first)], expect_ok=False)
        log[-1]["prefix_untouched"] = not (scratch / "p2/releases").exists() or not any((scratch / "p2/releases").iterdir())
        # Negative: tampered artifact in a copy of the store.
        tampered = scratch / "tampered-store"
        shutil.copytree(store / "releases" / args.first, tampered / "releases" / args.first)
        artifact = next((tampered / "releases" / args.first).glob("x86_64-linux-gnu-cpu/khan@sha256-*"))
        artifact.chmod(0o755)
        artifact.write_bytes(artifact.read_bytes() + b"\0")
        step(log, "install with a tampered artifact", [*base, "install", "--prefix", str(scratch / "p3"), "--store", str(tampered), "--release-id", args.first, "--trust", args.trust, *flag(args.first)], expect_ok=False)
        log[-1]["prefix_untouched"] = not (scratch / "p3/state.json").exists()
        # Negative: a modified installed file blocks doctor and rollback target checks.
        step(log, "re-install of the installed release is refused again (state unchanged)", common("install", args.first), expect_ok=False)
        installed = prefix / "releases" / args.first / "bin/khan"
        installed.chmod(0o755)
        installed.write_bytes(installed.read_bytes()[:-1])
        step(log, "doctor after modification", [*base, "doctor", "--prefix", str(prefix), "--trust", args.trust], expect_ok=False)
        step(log, "uninstall everything", [*base, "uninstall", "--prefix", str(prefix), "--trust", args.trust], expect_ok=True)
        log.append({"step": "prefix empty after uninstall", "as_expected": not any(prefix.iterdir()) if prefix.exists() else True})
    receipt = {"kind": "khan-release-install-rehearsal", "schema_version": 1, "isolation": "each step ran under unshare --user --net --map-root-user (no network interface)",
               "first": args.first, "second": args.second, "bytes_only_for": args.bytes_only_for, "steps": log, "all_as_expected": all(s["as_expected"] for s in log),
               "scope": "a rehearsal into scratch prefixes; no qualification, no publication"}
    Path(args.out).write_text(json.dumps(receipt, indent=1, sort_keys=True) + "\n")
    print(json.dumps({"all_as_expected": receipt["all_as_expected"], "steps": len(log)}))
    return 0 if receipt["all_as_expected"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
