#!/usr/bin/env python3
"""Behavioral regressions against built native consumers, not mocked MLIR APIs."""
import argparse
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT.parent / "tools"))
from conformance import run_process

VALID = "module { llvm.func @answer() -> i32 { %v = llvm.mlir.constant(42 : i32) : i32\n llvm.return %v : i32 } }\n"
EXPANDED = "module { llvm.mlir.global private constant @expanded(dense<7> : tensor<12000000xi32>) : !llvm.array<12000000 x i32> }\n"


class Consumers(unittest.TestCase):
    binaries = {}
    observations = []

    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory(prefix="khan-bootstrap-regression-")
        self.root = Path(self.scratch.name)

    def tearDown(self):
        self.scratch.cleanup()

    def rejected(self, name, source, output, *, prefix=()):
        command = [*prefix, str(self.binaries[name]), str(source), str(output)]
        result = run_process(command, timeout=20, output_limit=4_194_304)
        self.observations.append({"case": self.id(), "consumer": name, **result})
        self.assertEqual(result["termination"], "exited", result)
        self.assertIsNotNone(result["returncode"])
        self.assertGreater(result["returncode"], 0, result)
        return result

    def test_fifo_without_writer_is_rejected_not_blocked(self):
        source = self.root / "input.fifo"
        os.mkfifo(source)
        for name in self.binaries:
            with self.subTest(consumer=name):
                output = self.root / f"{name}.ll"
                self.rejected(name, source, output)
                self.assertFalse(output.exists())

    def test_existing_outputs_and_input_hardlinks_keep_original_bytes(self):
        source = self.root / "input.mlir"
        source.write_text(VALID)
        for name in self.binaries:
            with self.subTest(consumer=name):
                output = self.root / f"{name}.ll"
                output.write_bytes(b"retained-owner-output\x00\xff")
                self.rejected(name, source, output)
                self.assertEqual(output.read_bytes(), b"retained-owner-output\x00\xff")
                alias = self.root / f"{name}-source-alias.ll"
                os.link(source, alias)
                self.rejected(name, source, alias)
                self.assertEqual(source.read_text(), VALID)
                self.assertEqual(alias.read_text(), VALID)
                for kind, target in (("live", source), ("dangling", self.root / "missing")):
                    link = self.root / f"{name}-{kind}.ll"
                    link.symlink_to(target)
                    self.rejected(name, source, link)
                    self.assertTrue(link.is_symlink())
                    self.assertEqual(os.readlink(link), str(target))
                    self.assertEqual(source.read_text(), VALID)

    def test_invalid_ir_never_installs_an_artifact(self):
        source = self.root / "invalid.mlir"
        source.write_text("module { func.func @bad() { %x = arith.constant 1 : i32\n %y = arith.addi %x, %x : f32\n return } }\n")
        for name in self.binaries:
            with self.subTest(consumer=name):
                output = self.root / f"{name}.ll"
                self.rejected(name, source, output)
                self.assertFalse(output.exists())

    def test_compact_alias_diagnostics_obey_native_cpp_quota(self):
        source = self.root / "diagnostic.mlir"
        aliases = "!a0 = tuple<i32, i32>\n" + "".join(
            f"!a{i} = tuple<!a{i-1}, !a{i-1}>\n" for i in range(1, 17))
        source.write_text(aliases + "module { func.func @bad(%x: !a16) -> !a16 { %y = arith.addi %x, %x : !a16\n return %y : !a16 } }\n")
        output = self.root / "cpp.ll"
        result = self.rejected("cpp", source, output)
        self.assertLessEqual(len(result["stderr"].encode()), 65_536 + 128)
        self.assertFalse(output.exists())

    def test_expanded_llvm_output_exhaustion_removes_owned_partials(self):
        source = self.root / "expanded.mlir"
        source.write_text(EXPANDED)
        for name in self.binaries:
            with self.subTest(consumer=name):
                output = self.root / f"{name}.ll"
                result = self.rejected(name, source, output)
                if name == "rust-capi":
                    self.assertEqual(result["returncode"], 74, result)
                self.assertFalse(os.path.lexists(output))
                self.assertEqual(source.read_text(), EXPANDED)

    def test_rust_printer_respects_inherited_file_limit(self):
        prlimit = shutil.which("prlimit")
        self.assertIsNotNone(prlimit, "Linux prlimit is required for this resource-boundary regression")
        source = self.root / "file-limit.mlir"
        source.write_text("module { llvm.mlir.global private constant @expanded(dense<7> : tensor<10000xi32>) : !llvm.array<10000 x i32> }\n")
        baseline = self.root / "baseline.ll"
        result = run_process([str(self.binaries["rust-capi"]), str(source), str(baseline)],
                             timeout=20, output_limit=4_194_304)
        self.observations.append({"case": self.id(), "consumer": "rust-capi", **result})
        self.assertEqual(result["termination"], "exited", result)
        self.assertEqual(result["returncode"], 0, result)
        expected = baseline.read_bytes()
        self.assertIn(b"@expanded = private constant [10000 x i32]", expected)
        size = len(expected)
        self.assertGreater(size, 4096)
        for quota, succeeds in ((size, True), (size - 1, False), (4096, False), (0, False)):
            with self.subTest(soft_limit=quota):
                output = self.root / f"quota-{quota}.ll"
                command = [prlimit, f"--fsize={quota}:{size + 4096}", "--",
                           str(self.binaries["rust-capi"]), str(source), str(output)]
                result = run_process(command, timeout=20, output_limit=4_194_304)
                self.observations.append({"case": self.id(), "consumer": "rust-capi", **result})
                self.assertEqual(result["termination"], "exited", result)
                self.assertEqual(result["returncode"], 0 if succeeds else 74, result)
                if succeeds:
                    self.assertEqual(output.read_bytes(), expected)
                else:
                    self.assertFalse(os.path.lexists(output))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpp", type=Path, required=True)
    parser.add_argument("--rust", type=Path, required=True)
    parser.add_argument("--mlir-prefix", type=Path, required=True)
    parser.add_argument("--receipt", type=Path, required=True)
    args = parser.parse_args()
    if args.receipt.exists():
        parser.error("receipt must be new")
    Consumers.binaries = {"cpp": args.cpp.resolve(strict=True), "rust-capi": args.rust.resolve(strict=True)}
    prefix = args.mlir_prefix.resolve(strict=True)
    os.environ["LD_LIBRARY_PATH"] = str(prefix / "lib64")
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(Consumers)
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    with args.receipt.open("x") as output:
        json.dump({"kind": "khan-bootstrap-native-regressions", "qualification": "not-qualified",
                   "publication_authorized": False, "passed": result.wasSuccessful(),
                   "tests_run": result.testsRun, "observations": Consumers.observations}, output, indent=2)
        output.write("\n")
    return int(not result.wasSuccessful())


if __name__ == "__main__":
    raise SystemExit(main())
