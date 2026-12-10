#!/usr/bin/env python3
"""Build the actual source compiler privately; measure bytes and inspect its emitted memory/import/export contract."""
import gzip
import hashlib
import json
import os
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parent
KHAN = ROOT.parent
ARTIFACT = ROOT / "target/wasm32-unknown-unknown/release/khan_browser_compiler.wasm"
MANIFEST = ROOT / "target/khan-source-common32-v1.json"
STATIC_LIMIT = 25 * 1024 * 1024


def snapshot():
    paths = set(KHAN.joinpath("src").rglob("*.rs"))
    paths.update(KHAN.joinpath("vm/src").rglob("*.rs"))
    paths.update(KHAN.joinpath("vm/generated").glob("*.rs"))
    paths.update(KHAN.joinpath("vm/generated").glob("*.wgsl"))
    paths.update(KHAN.joinpath("vm/schema").glob("*.json"))
    paths.update(ROOT.joinpath("src").rglob("*.rs"))
    paths.update(KHAN.joinpath("vm/web").glob("source-*.mjs"))
    paths.update(KHAN.joinpath("vm/web").glob("source-*.d.mts"))
    paths.update(KHAN.joinpath("vm/web", name) for name in ["loader.mjs", "contract.mjs"])
    paths.update([ROOT / "Cargo.toml", ROOT / "Cargo.lock", ROOT / "build_wasm.py",
                  KHAN / "Cargo.toml", KHAN / "rust-toolchain.toml", KHAN / "vm/Cargo.toml"])
    files = {str(p.relative_to(KHAN)): hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(paths)}
    encoded = json.dumps(files, sort_keys=True, separators=(",", ":")).encode()
    return files, hashlib.sha256(encoded).hexdigest()


def main():
    # Every compiler artifact build uses the shipped standalone lock and stays offline.
    if not (ROOT / "Cargo.lock").is_file():
        raise RuntimeError("missing compiler lock: run cargo generate-lockfile --offline --manifest-path khan/browser-compiler/Cargo.toml")
    files, producer = snapshot()
    rustc = subprocess.check_output(["rustc", "--version"], cwd=KHAN, text=True).strip()
    if not rustc.startswith("rustc 1.100.1 "):
        raise RuntimeError("browser compiler Rust pin drift")
    env = dict(os.environ, KHAN_BROWSER_PRODUCER_SHA256=producer)
    command = ["cargo", "rustc", "--manifest-path", str(ROOT / "Cargo.toml"), "--locked", "--offline",
               "--release", "--lib", "--target", "wasm32-unknown-unknown", "--target-dir", str(ROOT / "target"),
               "--", "-C", "link-arg=--max-memory=268435456", "-C", "link-arg=--stack-first",
               "-C", "link-arg=-zstack-size=2097152", "--remap-path-prefix=" + str(KHAN.parent) + "=/private-source",
               "--remap-path-prefix=" + str(Path.home()) + "=/private-toolchain"]
    # RUSTFLAGS remap dependencies too, not only this cdylib's top-level crate.
    env["RUSTFLAGS"] = " ".join([os.environ.get("RUSTFLAGS", ""),
        "--remap-path-prefix=" + str(KHAN.parent) + "=/private-source",
        "--remap-path-prefix=" + str(Path.home()) + "=/private-toolchain"])
    subprocess.run(command, cwd=KHAN, env=env, check=True, timeout=600)
    if snapshot() != (files, producer):
        raise RuntimeError("compiler source snapshot changed during build; artifact identity unsealed")
    data = ARTIFACT.read_bytes()
    if not 8 <= len(data) <= 67_108_864:
        raise RuntimeError("compiler module byte ceiling")
    scanner = KHAN / "vm/web/source-contract.mjs"
    script = """import {readFile} from 'node:fs/promises';
import {inspectCompilerModule} from SCANNER;
const raw = new Uint8Array(await readFile(ARTIFACT));
console.log(JSON.stringify(inspectCompilerModule(raw, PATHS)));"""
    script = script.replace("SCANNER", json.dumps(scanner.as_uri())).replace("ARTIFACT", json.dumps(str(ARTIFACT)))
    script = script.replace("PATHS", json.dumps([str(KHAN.parent), str(Path.home()), "~/.cargo", "~/.rustup"]))
    inspected = json.loads(subprocess.check_output(["node", "--input-type=module", "--eval", script], cwd=KHAN, text=True))
    compressed = gzip.compress(data, compresslevel=9, mtime=0)
    if len(compressed) > 67_108_864:
        raise RuntimeError("compiler compressed-download byte ceiling")
    identity = hashlib.sha256(data).hexdigest()
    # This copy has a stable content-addressed name; no deployment or service-worker cache is created.
    hashed = ARTIFACT.parent / ("khan_browser_compiler." + identity + ".wasm")
    hashed.write_bytes(data)
    hashed.with_suffix(".wasm.gz").write_bytes(compressed)
    manifest = {"abi": "khan-source-common32-v1", "profile": "legacy-common32-source-v1", "qualification": "pending",
        "full_language": False, "artifact": str(hashed.relative_to(ROOT)), "module_sha256": identity,
        "producer_sha256": producer, "module_bytes": len(data), "gzip_bytes": len(compressed),
        "gzip_artifact": str(hashed.with_suffix(".wasm.gz").relative_to(ROOT)),
        "gzip_sha256": hashlib.sha256(compressed).hexdigest(),
        "memory_max_pages": inspected["memoryMaxPages"], "memory_initial_pages": inspected["memoryInitialPages"],
        "memory_measurement": "linear-memory-high-water-not-process-heap",
        "worker_process_peak_memory_qualified": False,
        "imports": [], "required_exports": inspected["exports"], "custom_sections": inspected["customSections"],
        "rustc": rustc, "source_snapshot": files,
        "capabilities": {"network": False, "host_imports": False, "gpu": False, "shared_memory": False},
        "source_subset": {"language_profile": "Legacy", "entry_types": ["i32", "bool"],
            "function_calls": False, "aggregate_or_buffer_entries": False, "gpu": False},
        "frontend_limits": {"tokens": 8192, "depth": 32, "steps": 200_000,
            "functions": 128, "locals": 128, "stack_items": 512},
        "budgets": {"source_bytes": 65_536, "transfer_bytes": 400_000, "output_bytes": 1_048_576,
            "linear_memory_bytes": 268_435_456, "worker_deadline_ms": 30_000, "compressed_download_bytes": 67_108_864},
        "delivery": {"static_asset_ceiling_bytes": STATIC_LIMIT,
            "requires_artifact_worker": max(len(data), len(compressed)) > STATIC_LIMIT,
            "route": "private-artifact-worker-r2-required" if max(len(data), len(compressed)) > STATIC_LIMIT else "private-local-artifact",
            "external_delivery_verified": False},
        "separate_vm_abi": "common32-wasm-v1"}
    MANIFEST.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(manifest, sort_keys=True))


if __name__ == "__main__":
    main()
