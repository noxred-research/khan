#!/usr/bin/env python3
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import public_hygiene as ph  # noqa: E402


class PublicHygiene(unittest.TestCase):
    def test_each_rule_fires_on_its_shape_and_clean_text_passes(self):
        seeded = {
            "home-path": b"/home/ws/.cargo/bin/cargo",
            "workspace-mount": b"/work" + b"space4/workspace/khan",
            "private-address": b"http://192.168.251.113:8080/",
            "gpu-uuid": b"UUID: GPU-5ab35ba5-7520-8304-00b1-891f3bc1cb78",
            "credential": b"-----BEGIN OPENSSH PRIVATE KEY-----",
            "private-toolchains-dir": b"khan-private-toolchains-2026-10-14",
        }
        for rule, text in seeded.items():
            with self.subTest(rule=rule):
                self.assertTrue(any(f.startswith(rule + ":") for f in ph.scan_bytes(text)), rule)
        clean = b"/home/me/project /home/user/x /usr/bin 127.0.0.1 192.168.1.1 GPU-00000000-0000-0000-0000-000000000000"
        self.assertEqual(ph.scan_bytes(clean), [])

    def test_allowed_paths_are_exact_reviewed_globs(self):
        self.assertTrue(ph.allowed("release/receipts-rc5-2026-11-15/releases/khan-0.1.0-rc5-132f67c/meta/provenance.json"))
        self.assertFalse(ph.allowed("release/receipts-rc5-2026-11-15/policy-scan.json"))

    def test_committed_tree_is_clean(self):
        self.assertEqual(ph.scan(), {})


if __name__ == "__main__":
    unittest.main()
