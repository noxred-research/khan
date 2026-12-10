#!/usr/bin/env python3
"""Regenerate dependencies/rust-inventory-v2.json from the root Cargo.lock and offline `cargo metadata`.

    rust_inventory.py            rewrite the inventory
    rust_inventory.py --check    exit 1 when the committed inventory differs from the lock

Run it after every change to the root Cargo.lock, then `release_legal.py generate` and `release_legal.py check`
(docs/spec/tooling.md). The inventory records exact locked package versions, registry checksums, resolved
features/edges and declared licenses; it is an observation of the lock, not a legal clearance.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
INVENTORY = "dependencies/rust-inventory-v2.json"


def build(root: Path) -> bytes:
    command = ["cargo", "metadata", "--locked", "--format-version", "1"]
    # The inventory is derived from the lock alone; the registry cache is used when it already holds every crate, otherwise cargo fetches metadata.
    offline = subprocess.run(command + ["--offline"], cwd=root, capture_output=True)
    meta = json.loads(offline.stdout if offline.returncode == 0 else subprocess.check_output(command, cwd=root))
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root_id = meta["resolve"]["root"]
    lock = (root / "Cargo.lock").read_bytes()
    checksums = {(p["name"], p["version"]): p.get("checksum") for p in tomllib.loads(lock.decode())["package"]}
    dependencies = []
    for package_id, package in packages.items():
        if package_id == root_id:
            continue
        node = nodes[package_id]
        dependencies.append({
            "declared_dependencies": [
                {"kind": d["kind"], "name": d["name"], "optional": d["optional"], "requirement": d["req"], "target": d["target"]}
                for d in package["dependencies"]
            ],
            "license_declared": package["license"],
            "name": package["name"],
            "registry_checksum": checksums[(package["name"], package["version"])],
            "resolved_dependencies": sorted({f'{packages[d["pkg"]]["name"]}@{packages[d["pkg"]]["version"]}' for d in node["deps"]}),
            "resolved_features": sorted(node["features"]),
            "rust_version": package["rust_version"],
            "source": package["source"],
            "version": package["version"],
        })
    dependencies.sort(key=lambda d: (d["name"], d["version"]))
    direct = [{"name": d["name"], "requirement": d["req"]} for d in packages[root_id]["dependencies"] if d["kind"] is None]
    inventory = {
        "cargo_lock_sha256": hashlib.sha256(lock).hexdigest(),
        "dependencies": dependencies,
        "kind": "khan-bootstrap-dependency-inventory",
        "publication_authorized": False,
        "redistribution_review": "not-completed",
        "root_direct_dependencies": sorted(direct, key=lambda d: d["name"]),
        "schema_version": 2,
        "scope": "Default-profile resolved graph and upstream declarations; optional declared edges are not assertions of enabled code or redistribution clearance.",
        "source": "Cargo.lock and cargo metadata --locked --offline --format-version 1",
    }
    return (json.dumps(inventory, indent=2, sort_keys=True) + "\n").encode()


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args(argv)
    path = args.root / INVENTORY
    data = build(args.root)
    if args.check:
        if path.read_bytes() != data:
            print(f"{INVENTORY} is stale: run tools/rust_inventory.py", file=sys.stderr)
            return 1
        return 0
    path.write_bytes(data)
    return 0


if __name__ == "__main__":
    sys.exit(main())
