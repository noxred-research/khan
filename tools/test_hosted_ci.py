#!/usr/bin/env python3
import json
import shutil
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import hosted_ci_tests as h  # noqa: E402


class HostedSkipList(unittest.TestCase):
    def test_every_group_has_a_reason_and_unique_names(self):
        self.assertTrue(h.skipped())

    @unittest.skipUnless(shutil.which("cargo"), "needs cargo to list the unit tests")
    def test_skip_list_only_names_tests_that_exist(self):
        self.assertEqual(h.check(), [])

    def test_the_workflow_runs_the_list_and_not_an_inline_filter(self):
        text = (h.ROOT / ".github/workflows/ci.yml").read_text()
        self.assertIn("tools/hosted_ci_tests.py", text)
        self.assertNotIn("--skip", text)

    def test_the_workflow_runs_the_evidence_gates(self):
        text = (h.ROOT / ".github/workflows/ci.yml").read_text()
        self.assertIn("python3 tools/profile_bundle.py validate --bundles evidence/profiles/bundles-v1", text)
        self.assertIn("python3 tools/test_profile_bundle.py", text)
        for gate in ("feasibility_dossier.py", "test_feasibility_dossier.py", "scorecard.py", "test_scorecard.py"):
            self.assertIn(f"python3 tools/{gate}", text)


if __name__ == "__main__":
    unittest.main()
