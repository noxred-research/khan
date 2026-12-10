#!/usr/bin/env python3
"""Write the declaration inventory (`khan-private-lean-sdk-identity`) of an extracted Lean SDK.

    lean_sdk_identity.py <sdk-prefix> <identity.json>

`tools/check_ownership_proof.py` compares every listed file (size, SHA-256) with the installed SDK before it runs the
checker, and `proofs/toolchain.json` pins the SHA-256 of the identity file. Regular files, plus symlinks that resolve to a regular file inside the SDK
(recorded by the target's content, as the checker reads them); anything else is refused.
"""
import hashlib
import json
import os
import sys
from pathlib import Path


def identity(prefix: Path) -> dict:
    prefix = prefix.resolve(strict=True)
    files = {}
    for directory, names, leaves in os.walk(prefix):
        for name in sorted(names + leaves):
            path = Path(directory) / name
            if path.is_symlink():
                target = path.resolve(strict=True)
                if not target.is_file() or prefix not in target.parents:
                    raise ValueError(f"SDK symlink does not resolve to a file inside the SDK: {path}")
            elif not (path.is_dir() or path.is_file()):
                raise ValueError(f"SDK entry is not a regular file or directory: {path}")
        for name in sorted(leaves):
            path = Path(directory) / name
            files[str(path.relative_to(prefix))] = {"size": path.stat().st_size, "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}
    return {"kind": "khan-private-lean-sdk-identity", "prefix": str(prefix), "files": dict(sorted(files.items()))}


def main(argv) -> int:
    if len(argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    record = identity(Path(argv[1]))
    Path(argv[2]).write_text(json.dumps(record, indent=1, sort_keys=True) + "\n")
    print(f"{len(record['files'])} files")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
