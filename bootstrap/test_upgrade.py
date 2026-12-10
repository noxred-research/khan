#!/usr/bin/env python3
"""Behavioral tests for the LLVM pin-upgrade compatibility suite.

Record/mechanism tests run without an SDK.  `RealToolchains` needs the actual private SDKs and fails
loudly (never skips) when they are not selected:

  KHAN_MLIR_PREFIX=<baseline source-built LLVM23.1.7 SDK prefix>
  KHAN_UPGRADE_CANDIDATE_PREFIX=<previous pin: the source-built LLVM22.1.8 SDK prefix>
  KHAN_BIN=<built khan CLI>            (default: $CARGO_TARGET_DIR/debug/khan or khan/target/debug/khan)
  KHAN_LLVM_SOURCE_ARCHIVE=<llvm-project-23.1.7.src.tar.xz>   (optional archive identity check)

Synthetic wrapper candidates delegate to the real baseline tools and post-process their output; they are
test fixtures for the difference classifier, not toolchain candidates.
"""
import copy
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))
import upgrade  # noqa: E402

PINS = upgrade.load_pins()
BASELINE = PINS["compatibility"]["baseline_toolchain"]
PREVIOUS = "llvm-22.1.8-source-x86_64"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def write_executable(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    path.chmod(path.stat().st_mode | stat.S_IXUSR)
    return path


def fake_prefix(root, version="23.1.7", extra_version_line=False):
    """A prefix of two real executables that only report a version; enough for identity checks."""
    for name in ("mlir-opt", "mlir-translate"):
        lines = f"echo '  LLVM version {version}'"
        if extra_version_line:
            lines += f"; echo '  LLVM version {version}'"
        write_executable(root / "bin" / name, f"#!/bin/sh\n{lines}\n")
    (root / "lib").mkdir(exist_ok=True)
    (root / "lib" / "libfake.so").write_bytes(b"fake-library")
    return root


def fake_entry(root, version="23.1.7"):
    return {"role": "candidate", "llvm_version": version, "upstream_tag": f"llvmorg-{version}",
            "version_report": f"LLVM version {version}",
            "tools": {name: {"path": f"bin/{name}", "sha256": sha((root / "bin" / name).read_bytes())}
                      for name in ("mlir-opt", "mlir-translate")},
            "libraries": [{"path": "lib/libfake.so", "sha256": sha(b"fake-library")}],
            "library_dirs": ["lib"], "external_libraries": []}


class PinRecords(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory(prefix="khan-upgrade-test-")
        self.root = Path(self.scratch.name)

    def tearDown(self):
        self.scratch.cleanup()

    def test_committed_records_are_mutually_consistent(self):
        registry = upgrade.load_registry(PINS)
        self.assertEqual(registry["toolchains"][BASELINE]["upstream_tag"], PINS["upstream"]["tag"])
        corpus = upgrade.load_corpus()
        golden = upgrade.load_golden(PINS)
        self.assertEqual(sorted(case["id"] for case in corpus["cases"]), sorted(golden["index"]["cases"]))
        categories = {case["category"] for case in corpus["cases"]}
        self.assertTrue({"scalar-edge", "float-edge", "cfg", "resource", "runtime-trap"} <= categories)
        upgrade.check_renderer_pipeline(PINS)
        review = upgrade.load_review(PINS)
        self.assertIsNotNone(review, "the committed pin review record is required")

    def test_pipeline_drift_between_pins_and_driver_or_runner_is_refused(self):
        renderer = self.root / "mlir.rs"
        renderer.write_text("no pipeline here")
        with self.assertRaisesRegex(upgrade.PinDrift, "src/mlir.rs"):
            upgrade.check_renderer_pipeline(PINS, renderer=renderer)
        runner = self.root / "run.py"
        runner.write_text('PIPELINE = "builtin.module(other)"\n')
        with self.assertRaisesRegex(upgrade.PinDrift, "run.py"):
            upgrade.check_renderer_pipeline(PINS, runner_source=runner)

    def test_pin_file_field_drift_is_refused(self):
        for mutate, message in (
            (lambda d: d["upstream"].__setitem__("tag", "llvmorg-23.1.8"), "upstream tag"),
            (lambda d: d["compatibility"].__setitem__("version_report", "LLVM version 23.1.8"), "version_report"),
            (lambda d: d["compatibility"].pop("pass_pipeline"), "pass_pipeline"),
        ):
            pins = json.loads((ROOT / "pins.json").read_text())
            mutate(pins)
            path = self.root / "pins.json"
            path.write_text(json.dumps(pins))
            with self.assertRaisesRegex(upgrade.PinDrift, message):
                upgrade.load_pins(path)

    def test_registry_must_name_exactly_one_baseline_with_the_pinned_tag(self):
        registry = json.loads((ROOT / "upgrade/toolchains.json").read_text())
        path = self.root / "toolchains.json"
        two = copy.deepcopy(registry)
        two["toolchains"][PREVIOUS]["role"] = "baseline"
        path.write_text(json.dumps(two))
        with self.assertRaisesRegex(upgrade.PinDrift, "exactly one baseline"):
            upgrade.load_registry(PINS, path)
        wrong_tag = copy.deepcopy(registry)
        entry = wrong_tag["toolchains"][BASELINE]
        entry.update(llvm_version="23.1.8", upstream_tag="llvmorg-23.1.8", version_report="LLVM version 23.1.8")
        path.write_text(json.dumps(wrong_tag))
        with self.assertRaisesRegex(upgrade.PinDrift, "pinned tag"):
            upgrade.load_registry(PINS, path)
        extra_tool = copy.deepcopy(registry)
        extra_tool["toolchains"][PREVIOUS]["tools"]["llc"] = {"path": "x", "sha256": "0" * 64}
        path.write_text(json.dumps(extra_tool))
        with self.assertRaisesRegex(upgrade.PinDrift, "exactly mlir-opt and mlir-translate"):
            upgrade.load_registry(PINS, path)

    def test_corpus_source_drift_is_refused(self):
        corpus = json.loads(upgrade.CORPUS_PATH.read_text())
        corpus["cases"][0]["source_sha256"] = "0" * 64
        path = self.root / "manifest.json"
        path.write_text(json.dumps(corpus))
        with self.assertRaisesRegex(upgrade.PinDrift, "drifted from its recorded digest"):
            upgrade.load_corpus(path)
        corpus = json.loads(upgrade.CORPUS_PATH.read_text())
        trap = next(case for case in corpus["cases"] if case["expected_exit"] != 0)
        del trap["diagnostic_code"]
        path.write_text(json.dumps(corpus))
        with self.assertRaisesRegex(upgrade.PinDrift, "without a diagnostic code"):
            upgrade.load_corpus(path)

    def test_golden_byte_change_is_refused_even_when_regenerated_files_look_valid(self):
        golden = self.root / "golden"
        shutil.copytree(upgrade.ROOT / PINS["compatibility"]["golden_directory"], golden)
        upgrade.load_golden(PINS, golden)
        target = golden / "int64-wrap.ll"
        target.write_text(target.read_text() + "; regenerated without review\n")
        with self.assertRaisesRegex(upgrade.PinDrift, "golden file drifted"):
            upgrade.load_golden(PINS, golden)
        shutil.copyfile(upgrade.ROOT / PINS["compatibility"]["golden_directory"] / "int64-wrap.ll", target)
        index = json.loads((golden / "index.json").read_text())
        index["upstream_tag"] = "llvmorg-23.1.8"
        (golden / "index.json").write_text(json.dumps(index))
        with self.assertRaisesRegex(upgrade.PinDrift, "different pin"):
            upgrade.load_golden(PINS, golden)

    def test_source_archive_identity_is_checked_against_size_and_sha256(self):
        archive = self.root / "archive.tar.xz"
        archive.write_bytes(b"not the pinned archive")
        with self.assertRaisesRegex(upgrade.PinDrift, "size differs"):
            upgrade.check_source_archive(PINS, archive)
        pins = copy.deepcopy(PINS)
        pins["upstream"]["source_archive_bytes"] = archive.stat().st_size
        with self.assertRaisesRegex(upgrade.PinDrift, "SHA-256 differs"):
            upgrade.check_source_archive(pins, archive)
        pins["upstream"]["source_archive_sha256"] = sha(archive.read_bytes())
        self.assertEqual(upgrade.check_source_archive(pins, archive)["sha256"], sha(archive.read_bytes()))

    def test_review_record_format_rules(self):
        review = upgrade.load_review(PINS)
        self.assertEqual(review["pin"]["tag"], PINS["upstream"]["tag"])
        for mutate, message in (
            (lambda r: r["pin"].__setitem__("commit", "0" * 40), "pin.commit"),
            (lambda r: r.pop("cuda_toolkit"), "missing section cuda_toolkit"),
            (lambda r: r["rocm"].pop("release"), "rocm.release"),
            (lambda r: r.__setitem__("adapter_ownership", []), "adapter_ownership"),
            (lambda r: r["mlir"].__setitem__("pass_pipeline", "builtin.module()"), "mlir.pass_pipeline"),
            (lambda r: r["review"].__setitem__("reviewer", "someone"), "pending review must not name"),
            (lambda r: r["review"].__setitem__("status", "approved"), "review.status"),
            (lambda r: r["approved_differences"].append(
                {"toolchain": PREVIOUS, "case": "x", "stage": "llvm-ir", "hunk_sha256": "a" * 64,
                 "classification": "c", "reason": "r", "reviewer": "someone", "reviewed_at": "2026-12-10"}),
             "pending review must not name"),
        ):
            record = copy.deepcopy(review)
            mutate(record)
            with self.assertRaisesRegex(upgrade.PinDrift, message):
                upgrade.validate_review(record, PINS)
        approved = copy.deepcopy(review)
        approved["review"].update(status="human-approved")
        with self.assertRaisesRegex(upgrade.PinDrift, "needs reviewer"):
            upgrade.validate_review(approved, PINS)
        approved["review"].update(reviewer="a named reviewer", reviewed_at="2026-12-10", reviewed_release="23.1.7")
        approved["compatibility"] = [{"toolchain": PREVIOUS, "semantic_status": "pass", "unexplained_differences": 2}]
        with self.assertRaisesRegex(upgrade.PinDrift, "non-passing compatibility row"):
            upgrade.validate_review(approved, PINS)

    def test_committed_receipts_are_bound_to_the_review_and_the_current_inputs(self):
        review = upgrade.load_review(PINS)
        golden = upgrade.ROOT / PINS["compatibility"]["golden_directory"] / "index.json"
        current = {"pins_sha256": upgrade.sha_file(upgrade.PINS_PATH),
                   "registry_sha256": upgrade.sha_file(upgrade.ROOT / PINS["compatibility"]["registry"]),
                   "corpus_manifest_sha256": upgrade.sha_file(upgrade.CORPUS_PATH),
                   "golden_index_sha256": upgrade.sha_file(golden),
                   "review_consumed_sha256": upgrade.review_consumed_digest(review)}
        self.assertEqual({row["toolchain"] for row in review["compatibility"]},
                         {BASELINE, PREVIOUS})
        for row in review["compatibility"]:
            # Review records name receipts as `khan/...`; resolve them from this checkout, whatever its name.
            path = upgrade.KHAN / row["receipt"].removeprefix("khan/")
            self.assertEqual(upgrade.sha_file(path), row["receipt_sha256"], row["receipt"])
            receipt = json.loads(path.read_text())
            self.assertEqual(receipt["status"], row["receipt_status"])
            self.assertEqual(receipt["toolchain_id"], row["toolchain"])
            for field, digest in current.items():
                self.assertEqual(receipt["inputs"][field], digest, f"{row['receipt']} {field} is stale; rerun the suite")
            self.assertEqual(receipt["summary"]["unexplained_hunks"], row["unexplained_differences"])
            self.assertEqual(receipt["summary"]["semantic_pass"], row["semantic_pass"])

    def test_the_committed_review_does_not_claim_a_human_review(self):
        review = upgrade.load_review(PINS)
        self.assertEqual(review["review"]["status"], "pending-human-review")
        self.assertIsNone(review["review"]["reviewer"])
        self.assertEqual(upgrade.usable_approvals(review), [])


class Classification(unittest.TestCase):
    BASE = "a\nb\nc\nd\n"

    def test_hunk_identity_ignores_line_numbers_and_is_stable(self):
        shifted = "x\ny\n" + self.BASE
        first = upgrade.hunks("llvm-ir", self.BASE, self.BASE.replace("b", "B"))
        second = upgrade.hunks("llvm-ir", shifted, shifted.replace("b", "B"))
        self.assertEqual([h["hunk_sha256"] for h in first], [h["hunk_sha256"] for h in second])
        self.assertEqual(first[0]["text"], "-b\n+B\n")
        self.assertEqual(upgrade.hunks("llvm-ir", self.BASE, self.BASE), [])
        self.assertEqual(first[0]["stage"], "llvm-ir")
        self.assertEqual(upgrade.hunks("lowered-mlir", self.BASE, self.BASE.replace("b", "B"))[0]["stage"], "lowered-mlir")

    def test_only_an_exact_toolchain_case_stage_hunk_match_is_approved(self):
        found = upgrade.hunks("llvm-ir", self.BASE, "a\nB\nc\nD\n")
        approval = {"toolchain": "cand", "case": "k", "stage": "llvm-ir", "hunk_sha256": found[0]["hunk_sha256"],
                    "classification": "attribute-only", "reason": "reviewed", "reviewer": "r", "reviewed_at": "d"}
        approved, unexplained = upgrade.classify("k", "cand", found, [approval])
        self.assertEqual([h["hunk_sha256"] for h in approved], [found[0]["hunk_sha256"]])
        self.assertEqual([h["hunk_sha256"] for h in unexplained], [found[1]["hunk_sha256"]])
        for other in (("other", "k"), ("cand", "other-case")):
            approved, unexplained = upgrade.classify(other[1], other[0], found, [approval])
            self.assertEqual((approved, len(unexplained)), ([], 2))

    def test_pending_review_approves_nothing(self):
        pending = {"review": {"status": "pending-human-review"}, "approved_differences": [{"reviewer": "x", "reviewed_at": "y"}]}
        self.assertEqual(upgrade.usable_approvals(pending), [])
        self.assertEqual(upgrade.usable_approvals(None), [])
        approved = {"review": {"status": "human-approved"},
                    "approved_differences": [{"reviewer": "x", "reviewed_at": "y"}, {"reviewer": None, "reviewed_at": None}]}
        self.assertEqual(len(upgrade.usable_approvals(approved)), 1)


class DriftRefusal(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory(prefix="khan-upgrade-drift-")
        self.root = Path(self.scratch.name)
        self.prefix = fake_prefix(self.root / "sdk")
        self.entry = fake_entry(self.prefix)

    def tearDown(self):
        self.scratch.cleanup()

    def test_exact_identity_passes_and_records_every_digest(self):
        identity = upgrade.check_toolchain(self.entry, self.prefix)
        self.assertEqual({row["label"] for row in identity["files"]}, {"tool:mlir-opt", "tool:mlir-translate", "library"})
        self.assertEqual(set(identity["version_reports"].values()), {"LLVM version 23.1.7"})

    def test_a_changed_tool_byte_is_refused(self):
        tool = self.prefix / "bin/mlir-opt"
        tool.write_text(tool.read_text() + "# patched\n")
        with self.assertRaisesRegex(upgrade.PinDrift, "SHA-256 drift for bin/mlir-opt"):
            upgrade.check_toolchain(self.entry, self.prefix)

    def test_a_changed_library_is_refused(self):
        (self.prefix / "lib/libfake.so").write_bytes(b"other library")
        with self.assertRaisesRegex(upgrade.PinDrift, "SHA-256 drift for lib/libfake.so"):
            upgrade.check_toolchain(self.entry, self.prefix)

    def test_a_missing_or_nonfile_component_is_refused(self):
        (self.prefix / "lib/libfake.so").unlink()
        with self.assertRaisesRegex(upgrade.PinDrift, "missing lib/libfake.so"):
            upgrade.check_toolchain(self.entry, self.prefix)
        (self.prefix / "lib/libfake.so").mkdir()
        with self.assertRaisesRegex(upgrade.PinDrift, "not a regular file"):
            upgrade.check_toolchain(self.entry, self.prefix)

    def test_an_external_host_library_change_is_refused(self):
        host = self.root / "host-libLLVM.so"
        host.write_bytes(b"host llvm v1")
        entry = copy.deepcopy(self.entry)
        entry["external_libraries"] = [{"path": str(host), "sha256": sha(b"host llvm v1"), "package": "llvm-libs-test"}]
        upgrade.check_toolchain(entry, self.prefix)
        host.write_bytes(b"host llvm v2 (package update)")
        with self.assertRaisesRegex(upgrade.PinDrift, "external-library: SHA-256 drift"):
            upgrade.check_toolchain(entry, self.prefix)

    def test_a_different_or_ambiguous_version_report_is_refused_even_with_matching_digests(self):
        other = fake_prefix(self.root / "other", version="22.1.8")
        entry = fake_entry(other, version="23.1.7")
        with self.assertRaisesRegex(upgrade.PinDrift, "not exactly 'LLVM version 23.1.7'"):
            upgrade.check_toolchain(entry, other)
        doubled = fake_prefix(self.root / "doubled", extra_version_line=True)
        with self.assertRaisesRegex(upgrade.PinDrift, "not exactly"):
            upgrade.check_toolchain(fake_entry(doubled), doubled)

    def test_a_failing_version_probe_is_refused(self):
        write_executable(self.prefix / "bin/mlir-opt", "#!/bin/sh\nexit 3\n")
        self.entry["tools"]["mlir-opt"]["sha256"] = sha((self.prefix / "bin/mlir-opt").read_bytes())
        with self.assertRaisesRegex(upgrade.PinDrift, "--version failed"):
            upgrade.check_toolchain(self.entry, self.prefix)

    def test_the_command_environment_never_inherits_the_caller_library_path(self):
        os.environ["LD_LIBRARY_PATH"] = "/must/not/leak"
        try:
            command = upgrade.sdk_command(self.entry, self.prefix, "mlir-opt", "--version")
        finally:
            del os.environ["LD_LIBRARY_PATH"]
        self.assertEqual(command[:2], ["env", "-i"])
        self.assertIn(f"LD_LIBRARY_PATH={self.prefix / 'lib'}", command)
        self.assertNotIn("/must/not/leak", " ".join(command))


def khan_binary():
    explicit = os.environ.get("KHAN_BIN")
    candidates = [Path(explicit)] if explicit else [
        Path(os.environ.get("CARGO_TARGET_DIR", "")) / "debug/khan", ROOT.parent / "target/debug/khan"]
    for candidate in candidates:
        if candidate.is_file():
            return candidate.resolve()
    raise AssertionError("build the actual Khan CLI and select it with KHAN_BIN before running the real-toolchain tests")


class RealToolchains(unittest.TestCase):
    """Corpus execution through the actual private SDKs; missing inputs are failures, not skips."""

    @classmethod
    def setUpClass(cls):
        for variable in ("KHAN_MLIR_PREFIX", "KHAN_UPGRADE_CANDIDATE_PREFIX"):
            if not os.environ.get(variable):
                raise AssertionError(f"{variable} must select the private SDK for the real-toolchain tests")
        cls.baseline_prefix = Path(os.environ["KHAN_MLIR_PREFIX"]).resolve(strict=True)
        cls.candidate_prefix = Path(os.environ["KHAN_UPGRADE_CANDIDATE_PREFIX"]).resolve(strict=True)
        cls.khan = khan_binary()
        cls.archive = os.environ.get("KHAN_LLVM_SOURCE_ARCHIVE")
        cls.scratch = tempfile.TemporaryDirectory(prefix="khan-upgrade-real-")
        cls.root = Path(cls.scratch.name)
        cls.counter = 0

    @classmethod
    def tearDownClass(cls):
        cls.scratch.cleanup()

    def execute(self, mode, toolchain, prefix, *, registry=None, review=None, khan=True, archive=True):
        type(self).counter += 1
        out = self.root / f"run-{self.counter}"
        argv = [mode, "--toolchain", toolchain, "--prefix", str(prefix), "--out", str(out)]
        if khan:
            argv += ["--khan", str(self.khan)]
        if archive and self.archive:
            argv += ["--source-archive", self.archive]
        if registry:
            argv += ["--registry", str(registry)]
        if review:
            argv += ["--review", str(review)]
        argv += ["--cc", str(self.baseline_prefix / "bin/clang")]
        code = upgrade.run_suite(upgrade.parse_arguments(argv))
        receipt = json.loads((out / "receipt.json").read_text()) if (out / "receipt.json").exists() else None
        return code, receipt

    def synthetic(self, name, translate_filter, *, opt_filter=None):
        """Wrapper tools delegating to the real baseline SDK, plus a registry that names them."""
        prefix = self.root / name
        real = self.baseline_prefix / "bin"
        write_executable(prefix / "bin/mlir-opt", "#!/bin/sh\n" f"exec {real}/mlir-opt \"$@\"\n")
        write_executable(prefix / "bin/mlir-translate",
                         "#!/bin/sh\n" f"{real}/mlir-translate \"$@\" || exit $?\n"
                         "for last; do :; done\n"
                         f"[ -f \"$last\" ] && sed -i '{translate_filter}' \"$last\"\n"
                         "exit 0\n")
        registry = json.loads((upgrade.ROOT / "upgrade/toolchains.json").read_text())
        registry["toolchains"][f"synthetic-{name}"] = {
            "role": "candidate", "llvm_version": "23.1.7", "upstream_tag": "llvmorg-23.1.7",
            "version_report": "LLVM version 23.1.7", "provenance": {"kind": "test-wrapper"},
            "tools": {tool: {"path": f"bin/{tool}", "sha256": sha((prefix / "bin" / tool).read_bytes())}
                      for tool in ("mlir-opt", "mlir-translate")},
            "libraries": [], "library_dirs": [], "external_libraries": []}
        path = self.root / f"{name}-registry.json"
        path.write_text(json.dumps(registry))
        return prefix, path, f"synthetic-{name}"

    def review_with(self, toolchain, receipt, *, status="human-approved"):
        record = copy.deepcopy(upgrade.load_review(PINS))
        record["review"].update(status=status, reviewer="synthetic test reviewer", reviewed_at="2026-12-10",
                                reviewed_release="23.1.7")
        # The committed record cites receipts with unexplained differences; a synthetic approval
        # replaces those rows with the single approved candidate it covers.
        record["compatibility"] = [{"toolchain": toolchain, "semantic_status": "pass", "unexplained_differences": 0}]
        for row in receipt["cases"]:
            for hunk in row["differences"]["unexplained"]:
                record["approved_differences"].append(
                    {"toolchain": toolchain, "case": row["id"], "stage": hunk["stage"], "hunk_sha256": hunk["hunk_sha256"],
                     "classification": "synthetic-test-difference", "reason": "test fixture", "reviewer": "synthetic test reviewer",
                     "reviewed_at": "2026-12-10"})
        path = self.root / f"review-{status}-{toolchain}.json"
        path.write_text(json.dumps(record))
        return path

    def test_baseline_reproduces_every_golden_byte_and_every_oracle(self):
        code, receipt = self.execute("verify-baseline", BASELINE, self.baseline_prefix)
        self.assertEqual(code, 0, receipt.get("failure") or receipt.get("refusal"))
        self.assertEqual(receipt["status"], "passed")
        summary = receipt["summary"]
        self.assertEqual(summary["cases"], 24)
        self.assertEqual((summary["semantic_pass"], summary["identical_to_golden"]), (24, 24))
        self.assertEqual((summary["unexplained_hunks"], summary["approved_hunks"], summary["reference_failures"]), (0, 0, 0))
        self.assertEqual(receipt["qualification"], "not-qualified")
        self.assertFalse(receipt["publication_authorized"])
        if self.archive:
            self.assertEqual(receipt["source_archive"]["sha256"], PINS["upstream"]["source_archive_sha256"])
        traps = [row for row in receipt["cases"] if row["category"] == "runtime-trap"]
        self.assertEqual(len(traps), 10)
        for row in traps:
            self.assertEqual(row["execution"]["exit"], 1)

    def test_previous_release_is_semantically_equal_and_its_ir_differences_are_reported_not_hidden(self):
        code, receipt = self.execute("compare", PREVIOUS, self.candidate_prefix)
        self.assertEqual(code, upgrade.EXIT_FAILURE, receipt.get("failure") or receipt.get("refusal"))
        self.assertEqual(receipt["status"], "ir-differences-unexplained")
        summary = receipt["summary"]
        self.assertEqual((summary["cases"], summary["semantic_pass"]), (24, 24))
        self.assertEqual((summary["semantic_failures"], summary["toolchain_rejections"], summary["reference_failures"]), (0, 0, 0))
        self.assertGreater(summary["unexplained_hunks"], 0)
        self.assertEqual(summary["approved_hunks"], 0)
        for row in receipt["cases"]:
            # MLIR lowering is textually unchanged between the two releases; only LLVM IR text moved.
            self.assertEqual(row["golden"]["lowered-mlir"], "identical", row["id"])
            for hunk in row["differences"]["unexplained"]:
                self.assertEqual(hunk["stage"], "llvm-ir")
        baseline_digests = {row["sha256"] for row in upgrade.load_registry(PINS)["toolchains"][BASELINE]["tools"].values()}
        self.assertTrue(baseline_digests.isdisjoint({row["sha256"] for row in receipt["identity"]["files"]}),
                        "the candidate must be a different release, not the baseline under another name")

    def test_a_human_review_can_approve_the_previous_release_differences_without_touching_semantics(self):
        _, first = self.execute("compare", PREVIOUS, self.candidate_prefix)
        review = self.review_with(PREVIOUS, first)
        code, receipt = self.execute("compare", PREVIOUS, self.candidate_prefix, review=review)
        self.assertEqual(code, 0, receipt.get("failure") or receipt.get("refusal"))
        self.assertEqual(receipt["status"], "semantics-pass-ir-differences-approved")
        self.assertEqual(receipt["summary"]["unexplained_hunks"], 0)
        self.assertEqual(receipt["summary"]["approved_hunks"], first["summary"]["unexplained_hunks"])

    def test_roles_are_enforced(self):
        with self.assertRaisesRegex(upgrade.PinDrift, "has role candidate, not baseline"):
            self.execute("verify-baseline", PREVIOUS, self.candidate_prefix)
        with self.assertRaisesRegex(upgrade.PinDrift, "has role baseline, not candidate"):
            self.execute("compare", BASELINE, self.baseline_prefix)
        with self.assertRaisesRegex(upgrade.PinDrift, "not in the registry"):
            self.execute("compare", "llvm-23.1.8-unregistered", self.candidate_prefix)

    def test_wrong_prefix_for_a_registered_identity_is_refused_before_any_case_runs(self):
        code, receipt = self.execute("compare", PREVIOUS, self.baseline_prefix)
        self.assertEqual(code, upgrade.EXIT_REFUSED)
        self.assertEqual(receipt["status"], "refused-pin-drift")
        self.assertNotIn("cases", receipt)

    def test_unexplained_ir_difference_is_reported_not_hidden(self):
        prefix, registry, name = self.synthetic("unexplained", 's/^source_filename = .*/source_filename = "candidate"/')
        code, receipt = self.execute("compare", name, prefix, registry=registry)
        self.assertEqual(code, upgrade.EXIT_FAILURE)
        self.assertEqual(receipt["status"], "ir-differences-unexplained")
        self.assertEqual(receipt["summary"]["semantic_pass"], 24)
        self.assertEqual(receipt["summary"]["unexplained_hunks"], 24)
        self.assertEqual(receipt["summary"]["approved_hunks"], 0)
        hunk = receipt["cases"][0]["differences"]["unexplained"][0]
        self.assertEqual(hunk["stage"], "llvm-ir")
        self.assertIn('+source_filename = "candidate"', hunk["text"])

    def test_human_approved_differences_are_classified_approved_and_pass(self):
        prefix, registry, name = self.synthetic("approved", 's/^source_filename = .*/source_filename = "candidate"/')
        _, first = self.execute("compare", name, prefix, registry=registry)
        review = self.review_with(name, first)
        code, receipt = self.execute("compare", name, prefix, registry=registry, review=review)
        self.assertEqual(code, 0, receipt.get("failure") or receipt.get("refusal"))
        self.assertEqual(receipt["status"], "semantics-pass-ir-differences-approved")
        self.assertEqual((receipt["summary"]["approved_hunks"], receipt["summary"]["unexplained_hunks"]), (24, 0))
        self.assertEqual(receipt["cases"][0]["differences"]["approved"][0]["reviewer"], "synthetic test reviewer")

    def test_a_pending_review_cannot_carry_approvals(self):
        prefix, registry, name = self.synthetic("pending", 's/^source_filename = .*/source_filename = "candidate"/')
        _, first = self.execute("compare", name, prefix, registry=registry)
        review = self.review_with(name, first, status="pending-human-review")
        with self.assertRaisesRegex(upgrade.PinDrift, "pending review must not name"):
            self.execute("compare", name, prefix, registry=registry, review=review)

    def test_a_semantic_regression_fails_even_when_the_ir_difference_is_approved(self):
        prefix, registry, name = self.synthetic("semantic", 's/ = add i64 / = sub i64 /')
        code, first = self.execute("compare", name, prefix, registry=registry)
        self.assertEqual(code, upgrade.EXIT_FAILURE)
        self.assertGreater(first["summary"]["semantic_failures"], 0)
        review = self.review_with(name, first)
        code, receipt = self.execute("compare", name, prefix, registry=registry, review=review)
        self.assertEqual(code, upgrade.EXIT_FAILURE)
        self.assertEqual(receipt["status"], "failed")
        self.assertEqual(receipt["summary"]["unexplained_hunks"], 0)
        self.assertGreater(receipt["summary"]["semantic_failures"], 0)

    def test_a_candidate_edited_after_registration_is_refused(self):
        prefix, registry, name = self.synthetic("edited", 's/^source_filename = .*/source_filename = "candidate"/')
        tool = prefix / "bin/mlir-translate"
        tool.write_text(tool.read_text() + "# edited after registration\n")
        code, receipt = self.execute("compare", name, prefix, registry=registry)
        self.assertEqual(code, upgrade.EXIT_REFUSED)
        self.assertIn("SHA-256 drift", receipt["refusal"])
        self.assertNotIn("cases", receipt)

    def test_baseline_golden_is_not_replaced_by_record_golden(self):
        arguments = upgrade.parse_arguments([
            "record-golden", "--prefix", str(self.baseline_prefix), "--khan", str(self.khan),
            "--work", str(self.root / "golden-work"),
            "--golden-out", str(upgrade.ROOT / PINS["compatibility"]["golden_directory"])])
        with self.assertRaisesRegex(upgrade.PinDrift, "replacement golden needs a reviewed repository change"):
            upgrade.record_golden(arguments)
        self.assertFalse((self.root / "golden-work").exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
