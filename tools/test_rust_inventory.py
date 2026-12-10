#!/usr/bin/env python3
"""Tests for tools/rust_inventory.py: the committed inventory must be what the generator derives from Cargo.lock."""
import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import rust_inventory  # noqa: E402

ROOT = HERE.parent


class CommittedInventory(unittest.TestCase):
    def test_committed_inventory_matches_the_lock(self):
        self.assertEqual(rust_inventory.main(["--check"]), 0)

    def test_every_locked_package_is_inventoried_with_its_checksum(self):
        inventory = json.loads((ROOT / rust_inventory.INVENTORY).read_text())
        lock = (ROOT / "Cargo.lock").read_bytes()
        self.assertEqual(inventory["cargo_lock_sha256"], hashlib.sha256(lock).hexdigest())
        import tomllib
        locked = {(p["name"], p["version"]): p["checksum"] for p in tomllib.loads(lock.decode())["package"] if "checksum" in p}
        listed = {(d["name"], d["version"]): d["registry_checksum"] for d in inventory["dependencies"]}
        self.assertEqual(listed, locked)


class Synthetic(unittest.TestCase):
    def crate(self, directory: Path):
        (directory / "src").mkdir()
        (directory / "src/lib.rs").write_text("")
        (directory / "Cargo.toml").write_text('[package]\nname = "probe"\nversion = "0.0.0"\nedition = "2024"\n')
        subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=directory, check=True, capture_output=True)
        (directory / "dependencies").mkdir()

    def test_stale_inventory_is_refused_and_rewrite_repairs_it(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            self.crate(root)
            self.assertEqual(rust_inventory.main(["--root", str(root)]), 0)
            self.assertEqual(rust_inventory.main(["--root", str(root), "--check"]), 0)
            path = root / rust_inventory.INVENTORY
            record = json.loads(path.read_text())
            self.assertEqual(record["dependencies"], [])
            self.assertEqual(record["root_direct_dependencies"], [])
            record["cargo_lock_sha256"] = "0" * 64
            path.write_text(json.dumps(record, indent=2, sort_keys=True) + "\n")
            self.assertEqual(rust_inventory.main(["--root", str(root), "--check"]), 1)
            self.assertEqual(rust_inventory.main(["--root", str(root)]), 0)
            self.assertEqual(rust_inventory.main(["--root", str(root), "--check"]), 0)


if __name__ == "__main__":
    unittest.main()
