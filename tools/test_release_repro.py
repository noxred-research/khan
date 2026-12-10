"""Reproducible-build path remapping: symlinked and resolved build roots must not leak into the artifacts."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import release_repro as rr


def targets(flags):
    return [flag.split("=", 2)[2] for flag in flags]


def prefixes(flags):
    return {flag.split("=", 2)[1] for flag in flags}


class RemapFlagTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name).resolve()
        (self.root / "real/home-a").mkdir(parents=True)
        (self.root / "real/src/khan").mkdir(parents=True)
        self.link = self.root / "link"
        self.link.symlink_to(self.root / "real", target_is_directory=True)
        self.toolchain = self.root / "tc"
        self.toolchain.mkdir()

    def test_symlinked_base_maps_both_spellings_of_every_prefix(self):
        flags = rr.remap_flags(self.link, "a", toolchain_root=self.toolchain)
        found = prefixes(flags)
        for piece in ("", "home-a", "target", "src/khan"):
            lexical, canonical = str(self.link / piece).rstrip("/"), str(self.root / "real" / piece).rstrip("/")
            self.assertIn(lexical, found, piece)
            self.assertIn(canonical, found, piece)
        self.assertIn(str(self.toolchain), found)

    def test_no_symlink_means_no_duplicate_flags(self):
        flags = rr.remap_flags(self.root / "real", "a", toolchain_root=None)
        self.assertEqual(len(flags), len(set(flags)))
        self.assertNotIn("/rust-toolchain", targets(flags))

    def test_targets_do_not_depend_on_location_or_label(self):
        (self.root / "other/deeper/home-zz").mkdir(parents=True)
        one = targets(rr.remap_flags(self.link, "a", toolchain_root=self.toolchain))
        two = targets(rr.remap_flags(self.root / "other/deeper", "zz", toolchain_root=self.toolchain))
        self.assertEqual(sorted(set(one)), sorted(set(two)))

    def test_specific_prefixes_follow_generic_ones_because_the_last_match_wins(self):
        flags = rr.remap_flags(self.link, "a", toolchain_root=None)
        order = targets(flags)
        self.assertEqual(order[0], "/build")
        self.assertLess(order.index("/build"), order.index("/build/home"))
        self.assertLess(order.index("/build"), order.index("/build/khan"))
        self.assertLess(order.index("/build"), order.index("/build/target"))

    def test_build_environment_carries_the_flags_and_the_home_registry_is_under_a_remapped_prefix(self):
        with patch.object(rr, "run", return_value=type("R", (), {"stdout": str(self.toolchain) + "\n"})()):
            env = rr.build_environment(label="a", base=self.link, epoch=1, tz="UTC", lang="C", jobs=1, remap_toolchain=True)
        flags = env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")
        self.assertEqual(flags, rr.remap_flags(self.link, "a", toolchain_root=self.toolchain))
        cargo_home = Path(env["CARGO_HOME"])
        self.assertTrue(any(str(cargo_home).startswith(prefix) for prefix in prefixes(flags)))
        self.assertTrue(any(str(cargo_home.resolve()).startswith(prefix) for prefix in prefixes(flags)))

    def test_lexical_only_flags_are_the_defect_this_fixes(self):
        old = [f"--remap-path-prefix={self.link / 'src' / 'khan'}=/build/khan"]
        canonical_source = str((self.link / "src" / "khan").resolve())
        self.assertFalse(any(canonical_source.startswith(prefix) for prefix in prefixes(old)), "the previous flags missed the canonical spelling")
        self.assertTrue(any(canonical_source.startswith(prefix) for prefix in prefixes(rr.remap_flags(self.link, "a", toolchain_root=None))))


class RealPairTests(unittest.TestCase):
    """The committed real pair: built through a symlinked path and a resolved path under different environments."""
    report_path = Path(__file__).resolve().parents[1] / "evidence/release-repro/symlink-pair-2026-11-14.json"

    def test_recorded_symlink_pair_is_identical_and_leak_free(self):
        report = json.loads(self.report_path.read_text())
        self.assertTrue(report["all_identical"])
        self.assertNotEqual(report["first_build_path_lexical"], report["first_build_path_canonical"])
        self.assertEqual(set(report["comparison"]["artifacts"]), {"khan", "khan-macro-worker"})
        self.assertTrue(all(entry["identical"] for entry in report["comparison"]["artifacts"].values()))
        self.assertTrue(all(count == 0 for entry in report["base_path_occurrences_in_outputs"].values() for count in entry.values()))
        self.assertGreaterEqual(len(report["base_path_occurrences_in_outputs"]), 4)
        a, b = report["builds"]["a"], report["builds"]["b"]
        self.assertNotEqual((a["environment"]["TZ"], a["environment"]["LANG"], a["uid_in_build"]), (b["environment"]["TZ"], b["environment"]["LANG"], b["uid_in_build"]))
        for name in ("khan", "khan-macro-worker"):
            self.assertEqual(a["outputs"][name]["sha256"], b["outputs"][name]["sha256"])


if __name__ == "__main__":
    unittest.main()
