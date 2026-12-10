#!/usr/bin/env python3
"""Identity manifest of an installed LLVM/MLIR SDK prefix.

`generate` walks a prefix and writes a deterministic JSON manifest: every regular file (relative
path, size, SHA-256, executable bit), every symlink (relative path, target) and every directory.
`verify` recomputes the walk and refuses on any added, removed or changed entry. The manifest's own
SHA-256 is printed by both commands; it is the value recorded in bootstrap/upgrade/toolchains.json
(`sdk_manifest`). The prefix path itself is never recorded.

    python3 bootstrap/sdk_manifest.py generate --prefix <sdk> --toolchain <registered id> --out <file>
    python3 bootstrap/sdk_manifest.py verify --prefix <sdk> --manifest <file> [--sha256 <digest>]
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import stat
import sys
from pathlib import Path

KIND = "khan-sdk-identity-manifest"
SCHEMA = 1


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def walk(prefix: Path) -> list[dict]:
    entries: list[dict] = []
    for root, directories, files in os.walk(prefix, followlinks=False):
        directories.sort()
        base = Path(root)
        for name in sorted(directories + files):
            path = base / name
            relative = path.relative_to(prefix).as_posix()
            mode = path.lstat().st_mode
            if stat.S_ISLNK(mode):
                entries.append({"path": relative, "kind": "symlink", "target": os.readlink(path)})
            elif stat.S_ISDIR(mode):
                entries.append({"path": relative, "kind": "directory"})
            elif stat.S_ISREG(mode):
                entries.append({"path": relative, "kind": "file", "bytes": path.stat().st_size,
                                "sha256": sha256_file(path), "executable": bool(mode & 0o111)})
            else:
                raise SystemExit(f"unsupported file type in SDK prefix: {relative}")
    entries.sort(key=lambda entry: entry["path"])
    return entries


def render(toolchain: str, entries: list[dict]) -> bytes:
    document = {
        "kind": KIND,
        "schema_version": SCHEMA,
        "toolchain": toolchain,
        "counts": {k: sum(1 for e in entries if e["kind"] == k) for k in ("file", "symlink", "directory")},
        "entries": entries,
    }
    return (json.dumps(document, indent=1, sort_keys=True) + "\n").encode()


def generate(prefix: Path, toolchain: str, out: Path) -> str:
    raw = render(toolchain, walk(prefix))
    out.write_bytes(raw)
    return hashlib.sha256(raw).hexdigest()


def verify(prefix: Path, manifest: Path, sha256: str | None) -> str:
    raw = manifest.read_bytes()
    digest = hashlib.sha256(raw).hexdigest()
    if sha256 is not None and digest != sha256:
        raise SystemExit(f"manifest digest {digest} differs from the expected {sha256}")
    recorded = json.loads(raw)
    if recorded.get("kind") != KIND or recorded.get("schema_version") != SCHEMA:
        raise SystemExit("not a khan SDK identity manifest")
    if render(recorded["toolchain"], walk(prefix)) != raw:
        have = {e["path"]: e for e in recorded["entries"]}
        now = {e["path"]: e for e in walk(prefix)}
        problems = [f"removed: {p}" for p in sorted(have.keys() - now.keys())]
        problems += [f"added: {p}" for p in sorted(now.keys() - have.keys())]
        problems += [f"changed: {p}" for p in sorted(have.keys() & now.keys()) if have[p] != now[p]]
        raise SystemExit("SDK prefix differs from the manifest:\n" + "\n".join(problems[:50]))
    return digest


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    g = sub.add_parser("generate")
    g.add_argument("--prefix", type=Path, required=True)
    g.add_argument("--toolchain", required=True)
    g.add_argument("--out", type=Path, required=True)
    v = sub.add_parser("verify")
    v.add_argument("--prefix", type=Path, required=True)
    v.add_argument("--manifest", type=Path, required=True)
    v.add_argument("--sha256")
    args = parser.parse_args(argv)
    if args.command == "generate":
        print(generate(args.prefix.resolve(strict=True), args.toolchain, args.out))
    else:
        print(verify(args.prefix.resolve(strict=True), args.manifest, args.sha256))
    return 0


if __name__ == "__main__":
    sys.exit(main())
