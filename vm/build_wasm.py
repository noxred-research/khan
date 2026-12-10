#!/usr/bin/env python3
"""Build the private CPU-only module with explicit, pinned/offline Cargo flags."""
import hashlib
import json
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parent
ARTIFACT = ROOT / "target/wasm32-unknown-unknown/release/khan_common_vm.wasm"
MANIFEST = ROOT / "target/common32-wasm-v1.json"


def main():
    command = ["cargo", "rustc", "--manifest-path", str(ROOT / "Cargo.toml"),
               "--locked", "--offline", "--release", "--lib", "--no-default-features",
               "--features", "wasm-host", "--target", "wasm32-unknown-unknown",
               "--target-dir", str(ROOT / "target"), "--", "-C", "panic=abort",
               "-C", "link-arg=--max-memory=67108864", "-C", "link-arg=--stack-first",
               "-C", "link-arg=-zstack-size=1048576"]
    subprocess.run(command, cwd=ROOT, check=True, timeout=300)
    if not 8 <= ARTIFACT.stat().st_size <= 16_777_216:
        raise RuntimeError("Wasm artifact exceeds module ceiling")
    data = ARTIFACT.read_bytes()
    manifest = {"abi": "common32-wasm-v1", "artifact": str(ARTIFACT.relative_to(ROOT)),
                "module_sha256": hashlib.sha256(data).hexdigest(), "module_bytes": len(data),
                "memory_max_pages": 1024, "source_compiler": False,
                "required_exports": ["memory", "cm_version", "cm_begin", "cm_write", "cm_commit",
                                     "cm_command", "cm_result_len", "cm_result_byte", "cm_dispose"],
                "allowed_linker_globals": ["__data_end", "__heap_base"], "imports": []}
    MANIFEST.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(manifest, sort_keys=True))


if __name__ == "__main__":
    main()
