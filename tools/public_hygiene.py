#!/usr/bin/env python3
"""Public-tree hygiene scan: no host identity or secret shapes in tracked files.

    python3 tools/public_hygiene.py [ROOT]

Scans every tracked file under ROOT (a git checkout; default: the repository) and exits non-zero when one holds
an absolute path under a personal home directory or a numbered workspace mount, a private-network address, a
GPU device UUID, or a credential shape. Synthetic example users (`me`, `user`, `alice`, `builder`, `runner`) are
allowed. Nothing is rewritten and nothing is sent anywhere.

Reviewed exceptions are listed in ALLOWED_PATHS with the reason each one exists. Add to it only with a reviewed
reason: a path that is byte-pinned by a signed record cannot be edited without invalidating the signature.
"""
from __future__ import annotations

import fnmatch
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SYNTHETIC_USERS = {"me", "user", "alice", "builder", "runner"}

# Signed release manifests pin the byte digest of each release's provenance record: editing one invalidates the
# manifest signature, so these build-provenance files (and the reproducibility reports they pin) keep the original
# build paths of the rehearsals.
ALLOWED_PATHS = {
    "release/receipts-*/releases/*/meta/provenance.json": "byte-pinned by the signed release manifest",
    "release/receipts-*/reproducibility*.json": "byte-pinned by the signed provenance records",
    "tools/public_hygiene.py": "defines the patterns",
    "tools/test_public_hygiene.py": "seeds the patterns",
}

RULES = {
    "home-path": re.compile(rb"/(?:home|Users)/([A-Za-z][A-Za-z0-9._-]*)/"),
    "workspace-mount": re.compile(rb"/workspace[0-9]+\b|/data/workspace\b"),
    "private-address": re.compile(rb"\b(?:10\.\d{1,3}\.\d{1,3}\.\d{1,3}|192\.168\.(?:[2-9]\d?|1\d\d|2\d\d)\.\d{1,3}|172\.(?:1[6-9]|2\d|3[01])\.\d{1,3}\.\d{1,3})\b"),
    "gpu-uuid": re.compile(rb"GPU-(?!0{8}-0{4}-0{4}-0{4}-0{12})[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}"),
    "credential": re.compile(rb"AKIA[0-9A-Z]{16}|gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{30,}|xox[abprs]-[A-Za-z0-9-]{10,}|-----BEGIN [A-Z ]*PRIVATE KEY-----"),
    "private-toolchains-dir": re.compile(rb"khan-private-toolchains-20"),
}


def tracked(root: Path) -> list[str]:
    out = subprocess.check_output(["git", "ls-files", "-z"], cwd=root)
    return [name.decode() for name in out.split(b"\0") if name]


def allowed(path: str) -> bool:
    return any(fnmatch.fnmatchcase(path, pattern) for pattern in ALLOWED_PATHS)


def scan_bytes(data: bytes) -> list[str]:
    found = []
    for rule, pattern in RULES.items():
        for match in pattern.finditer(data):
            if rule == "home-path" and match.group(1).decode() in SYNTHETIC_USERS:
                continue
            found.append(f"{rule}: {match.group(0)[:60].decode('utf-8', 'replace')}")
    return found


def scan(root: Path = ROOT) -> dict[str, list[str]]:
    findings: dict[str, list[str]] = {}
    for path in tracked(root):
        full = root / path
        if allowed(path) or full.is_symlink() or not full.is_file():
            continue
        found = scan_bytes(full.read_bytes())
        if found:
            findings[path] = sorted(set(found))
    return findings


def main(argv: list[str]) -> int:
    root = Path(argv[1]).resolve() if len(argv) > 1 else ROOT
    findings = scan(root)
    for path, items in sorted(findings.items()):
        for item in items:
            print(f"{path}: {item}")
    if findings:
        print(f"public hygiene: {len(findings)} file(s) with host identity or secret shapes", file=sys.stderr)
        return 1
    print("public hygiene: clean")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
