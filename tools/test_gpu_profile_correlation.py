"""Tests for the nsys launch-record correlation and the ncu denial receipt.

Synthetic bundles and a synthetic nsys-schema SQLite file cover every relation and every failure
mode; the final class re-verifies the retained 2026-11-15 evidence offline (bundle hashes and the
launch rows of the receipt against the sealed images)."""
import copy
import hashlib
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest

import gpu_profile_correlation as gpc

ROOT = Path(__file__).resolve().parents[1]
EVIDENCE = ROOT / "evidence" / "gpu-debug" / "2026-11-15"

REPORT = """ptxas info    : 0 bytes gmem
ptxas info    : Compiling entry function '{entry}' for 'sm_120'
ptxas info    : Function properties for {entry}
    {stack} bytes stack frame, 0 bytes spill stores, 0 bytes spill loads
ptxas info    : Used {registers} registers, used {barriers} barriers{smem}
ptxas info    : Compile time = 1.0 ms
"""


def sha(data):
    return hashlib.sha256(data).hexdigest()


def write_bundle(root, name, kernels, passes):
    """kernels: (entry, registers, smem, workgroup); passes: (kernel, grid)."""
    bundle = root / name
    rows = []
    for index, (entry, registers, smem, workgroup) in enumerate(kernels):
        directory = f"kernel-{index:02d}-{entry}"
        (bundle / directory).mkdir(parents=True)
        cubin = f"cubin {name} {entry}".encode()
        report = REPORT.format(
            entry=entry,
            stack=0,
            registers=registers,
            barriers=1 if smem else 0,
            smem=f", {smem} bytes smem" if smem else "",
        )
        (bundle / directory / "kernel.cubin").write_bytes(cubin)
        (bundle / directory / "ptxas-report.txt").write_text(report)
        rows.append({
            "index": index,
            "directory": directory,
            "workgroupSize": workgroup,
            "entryPoint": entry,
            "cubinSha256": sha(cubin),
            "assemblerReportSha256": sha(report.encode()),
            "resources": {"registers": registers},
        })
    receipt = {
        "kind": "khan-private-native-program-debug-bundle",
        "profile": "native-program-lines-v1",
        "programSha256": sha(name.encode()),
        "kernels": rows,
        "passes": [
            {"index": i, "kernel": kernel, "grid": grid}
            for i, (kernel, grid) in enumerate(passes)
        ],
    }
    (bundle / "program-receipt.json").write_text(json.dumps(receipt))


def write_trace(path, launches):
    """launches: (name, grid, block, registers, static smem, dynamic smem, local)."""
    connection = sqlite3.connect(path)
    connection.executescript(
        "CREATE TABLE StringIds (id INTEGER PRIMARY KEY, value TEXT);"
        "CREATE TABLE TARGET_INFO_GPU (name TEXT);"
        "CREATE TABLE CUPTI_ACTIVITY_KIND_KERNEL (start INTEGER, correlationId INTEGER, "
        "demangledName INTEGER, registersPerThread INTEGER, gridX INTEGER, gridY INTEGER, "
        "gridZ INTEGER, blockX INTEGER, blockY INTEGER, blockZ INTEGER, staticSharedMemory INTEGER, "
        "dynamicSharedMemory INTEGER, localMemoryPerThread INTEGER, deviceId INTEGER);"
    )
    connection.execute("INSERT INTO TARGET_INFO_GPU VALUES ('NVIDIA GeForce RTX 5090')")
    for ordinal, (name, grid, block, registers, static, dynamic, local) in enumerate(launches):
        connection.execute("INSERT OR IGNORE INTO StringIds VALUES (?, ?)", (hash(name) % 10**6, name))
        connection.execute(
            "INSERT INTO CUPTI_ACTIVITY_KIND_KERNEL VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            (ordinal * 10, ordinal, hash(name) % 10**6, registers, *grid, *block, static, dynamic, local, 0),
        )
    connection.commit()
    connection.close()


KERNELS = [("khan_native_fill_u32", 8, 0, 64), ("khan_native_scan_u32_w64", 22, 256, 64)]
PASSES = [(0, [1, 1, 1]), (1, [79, 1, 1]), (1, [2, 1, 1])]
GOOD = [
    ("khan_native_fill_u32", [1, 1, 1], [64, 1, 1], 16, 0, 0, 0),
    ("khan_native_scan_u32_w64", [79, 1, 1], [64, 1, 1], 22, 256, 0, 0),
    ("khan_native_scan_u32_w64", [2, 1, 1], [64, 1, 1], 22, 256, 0, 0),
]


class Fixture(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        write_bundle(self.root, "prog", KERNELS, PASSES)

    def programs(self):
        return gpc.load_programs(self.root, ["prog"])

    def launches(self, rows):
        trace = self.root / "trace.sqlite"
        trace.unlink(missing_ok=True)
        write_trace(trace, rows)
        return gpc.read_launches(trace)[0]


class PtxasReportTests(unittest.TestCase):
    def test_parses_the_exact_entry_resources(self):
        text = REPORT.format(entry="k", stack=8, registers=22, barriers=1, smem=", 256 bytes smem")
        self.assertEqual(
            gpc.parse_ptxas_report(text, "k"),
            {"registers": 22, "barriers": 1, "staticSharedBytes": 256, "stackFrameBytes": 8},
        )
        no_smem = REPORT.format(entry="k", stack=0, registers=8, barriers=0, smem="")
        self.assertEqual(gpc.parse_ptxas_report(no_smem, "k")["staticSharedBytes"], 0)

    def test_rejects_other_entries_duplicates_and_missing_fields(self):
        text = REPORT.format(entry="k", stack=0, registers=8, barriers=0, smem="")
        for bad in (
            text.replace("'k'", "'other'"),
            text + text,
            text.replace("Used 8 registers", "Used registers"),
            text.replace("0 bytes stack frame", "stack frame"),
            "",
        ):
            with self.assertRaises(gpc.CorrelationError):
                gpc.parse_ptxas_report(bad, "k")


class BundleTests(Fixture):
    def test_loads_a_hash_bound_bundle(self):
        [program] = self.programs()
        self.assertEqual([k["entryPoint"] for k in program["kernels"]], [k[0] for k in KERNELS])
        self.assertEqual(program["kernels"][1]["ptxas"]["staticSharedBytes"], 256)

    def test_rejects_a_substituted_cubin_report_receipt_or_profile(self):
        kernel = self.root / "prog" / "kernel-01-khan_native_scan_u32_w64"
        original = (kernel / "kernel.cubin").read_bytes()
        (kernel / "kernel.cubin").write_bytes(original + b"x")
        with self.assertRaises(gpc.CorrelationError):
            self.programs()
        (kernel / "kernel.cubin").write_bytes(original)
        report = (kernel / "ptxas-report.txt").read_text()
        (kernel / "ptxas-report.txt").write_text(report.replace("22 registers", "21 registers"))
        with self.assertRaises(gpc.CorrelationError):
            self.programs()
        (kernel / "ptxas-report.txt").write_text(report)
        receipt_path = self.root / "prog" / "program-receipt.json"
        receipt = json.loads(receipt_path.read_text())
        for tamper in (
            lambda r: r.update(profile="native-lines-v1"),
            lambda r: r.update(kind="other"),
            lambda r: r["kernels"][0]["resources"].update(registers=9),
            lambda r: r["passes"][0].update(kernel=7),
        ):
            changed = copy.deepcopy(receipt)
            tamper(changed)
            receipt_path.write_text(json.dumps(changed))
            with self.assertRaises(gpc.CorrelationError):
                self.programs()
        receipt_path.unlink()
        with self.assertRaises(gpc.CorrelationError):
            self.programs()


class CorrelateTests(Fixture):
    def correlate(self, rows, **kwargs):
        return gpc.correlate(self.launches(rows), self.programs(), **kwargs)

    def test_equal_and_floor_raised_registers_pass_with_exact_instances(self):
        outcome = self.correlate(GOOD)
        self.assertEqual(outcome["result"], "pass", outcome["failures"])
        self.assertEqual(
            [row["registerRelation"] for row in outcome["launches"]],
            ["raised-to-observed-floor", "equal", "equal"],
        )
        self.assertEqual(
            {row["kernel"]: (row["instances"], row["sealedPasses"]) for row in outcome["images"]},
            {"khan_native_fill_u32": (1, 1), "khan_native_scan_u32_w64": (2, 2)},
        )

    def test_every_mismatch_fails_closed(self):
        def change(index, field, value):
            rows = [list(row) for row in GOOD]
            rows[index][field] = value
            return [tuple(row) for row in rows]

        cases = {
            "renamed kernel": change(0, 0, "khan_native_other"),
            "grid": change(1, 1, [80, 1, 1]),
            "block": change(1, 2, [128, 1, 1]),
            "registers above ptxas": change(1, 3, 24),
            "registers below the floor but not the floor": change(0, 3, 12),
            "registers below ptxas": change(1, 3, 20),
            "static shared": change(1, 4, 512),
            "dynamic shared": change(1, 5, 16),
            "local memory": change(1, 6, 8),
            "missing launch": GOOD[:2],
            "extra launch": GOOD + [GOOD[2]],
            "reordered": [GOOD[1], GOOD[0], GOOD[2]],
        }
        for name, rows in cases.items():
            outcome = self.correlate(rows)
            self.assertEqual(outcome["result"], "fail", name)
            self.assertTrue(outcome["failures"], name)

    def test_the_register_floor_is_an_explicit_bounded_relation(self):
        rows = [list(row) for row in GOOD]
        rows[0][3] = 12
        self.assertEqual(self.correlate([tuple(r) for r in rows], register_floor=12)["result"], "pass")
        # A floor does not excuse a count above the ptxas report for kernels at or above it.
        rows = [list(row) for row in GOOD]
        rows[1][3] = 16
        self.assertEqual(self.correlate([tuple(r) for r in rows])["result"], "fail")

    def test_instance_counts_come_from_the_pass_plan(self):
        write_bundle(self.root, "prog2", KERNELS, [(0, [1, 1, 1])])
        programs = gpc.load_programs(self.root, ["prog", "prog2"])
        launches = self.launches(GOOD + [GOOD[0]])
        self.assertEqual(gpc.correlate(launches, programs)["result"], "pass")
        self.assertEqual(gpc.correlate(launches[:-1], programs)["result"], "fail")


class CommandTests(Fixture):
    def run_cli(self, rows):
        trace = self.root / "trace.sqlite"
        trace.unlink(missing_ok=True)
        write_trace(trace, rows)
        out = self.root / "receipt.json"
        code = gpc.main([
            "correlate", "--sqlite", str(trace), "--bundles", str(self.root), "--programs", "prog",
            "--out", str(out), "--command", "nsys profile --trace=cuda ./test", "--nsys-version", "test-version",
        ])
        return code, json.loads(out.read_text())

    def test_receipt_is_labelled_launch_record_correlation_only(self):
        code, receipt = self.run_cli(GOOD)
        self.assertEqual(code, 0)
        self.assertEqual(receipt["result"], "pass")
        self.assertFalse(receipt["counterProfiling"])
        self.assertIn("not counter", receipt["scope"])
        self.assertEqual(receipt["devices"], ["NVIDIA GeForce RTX 5090"])
        self.assertEqual(receipt["launchCount"], 3)
        self.assertEqual(receipt["traceSqliteSha256"], sha((self.root / "trace.sqlite").read_bytes()))

    def test_a_failed_correlation_exits_nonzero_and_still_records_the_failure(self):
        bad = [GOOD[0], GOOD[1], GOOD[1][:1] + ([3, 1, 1],) + GOOD[1][2:]]
        code, receipt = self.run_cli(bad)
        self.assertEqual(code, 1)
        self.assertEqual(receipt["result"], "fail")

    def test_unreadable_trace_fails_closed(self):
        bogus = self.root / "bogus.sqlite"
        bogus.write_bytes(b"not sqlite")
        code = gpc.main([
            "correlate", "--sqlite", str(bogus), "--bundles", str(self.root), "--programs", "prog",
            "--out", str(self.root / "r.json"), "--command", "c", "--nsys-version", "v",
        ])
        self.assertEqual(code, 1)


class NcuDenialTests(unittest.TestCase):
    TEXT = (
        "==PROF== Connected to process 1 (/x)\n"
        "==ERROR== ERR_NVGPUCTRPERM - The user does not have permission to access NVIDIA GPU "
        "Performance Counters on the target device 0.\n"
    )

    def test_records_the_denial_verbatim_without_claiming_counters(self):
        receipt = gpc.ncu_denial_receipt(self.TEXT, 1, "ncu ...", "2025.2.1.0", "13.5", "RTX 5090")
        self.assertEqual(receipt["result"], "denied")
        self.assertEqual(receipt["exitCode"], 1)
        self.assertEqual(len(receipt["denialLines"]), 1)
        self.assertIn("ERR_NVGPUCTRPERM", receipt["denialLines"][0])
        self.assertFalse(receipt["counterProfiling"])
        self.assertFalse(receipt["permissionBypass"])
        self.assertEqual(receipt["output"], self.TEXT)
        self.assertEqual(receipt["outputSha256"], sha(self.TEXT.encode()))

    def test_anything_else_is_not_a_denial(self):
        for text, code in ((self.TEXT, 0), ("==PROF== Disconnected\n", 1), ("", 1)):
            receipt = gpc.ncu_denial_receipt(text, code, "ncu", "v", "d", "g")
            self.assertEqual(receipt["result"], "unexpected")

    def test_command_exit_code_follows_the_denial(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "ncu.txt"
            for text, exit_code, expected in ((self.TEXT, 1, 0), ("ok\n", 0, 1)):
                output.write_text(text)
                code = gpc.main([
                    "ncu-denial", "--output", str(output), "--exit-code", str(exit_code),
                    "--command", "ncu", "--ncu-version", "v", "--driver", "d", "--device", "g",
                    "--out", str(Path(directory) / "r.json"),
                ])
                self.assertEqual(code, expected)


class RetainedEvidenceTests(unittest.TestCase):
    """The committed 2026-11-15 evidence still verifies offline."""

    def test_retained_bundles_and_nsys_launch_rows_recorrelate(self):
        receipt = json.loads((EVIDENCE / "nsys-launch-correlation.json").read_text())
        names = [program["name"] for program in receipt["programs"]]
        programs = gpc.load_programs(EVIDENCE / "bundles", names)
        launches = [
            {key: row[key] for key in ("ordinal", "kernel", "grid", "block", "registersPerThread",
                                       "staticSharedMemory", "dynamicSharedMemory", "localMemoryPerThread")}
            for row in receipt["launches"]
        ]
        outcome = gpc.correlate(launches, programs, receipt["registerFloor"])
        self.assertEqual(outcome["result"], "pass", outcome["failures"])
        self.assertEqual(receipt["result"], "pass")
        self.assertEqual(outcome["launches"], receipt["launches"])
        self.assertFalse(receipt["counterProfiling"])
        for program in receipt["programs"]:
            bundle = json.loads((EVIDENCE / "bundles" / program["name"] / "program-receipt.json").read_text())
            self.assertEqual(bundle["programSha256"], program["programSha256"])

    def test_retained_ncu_receipt_records_the_counter_permission_denial(self):
        receipt = json.loads((EVIDENCE / "ncu-counter-denial.json").read_text())
        self.assertEqual(receipt["result"], "denied")
        self.assertNotEqual(receipt["exitCode"], 0)
        self.assertTrue(any("ERR_NVGPUCTRPERM" in line for line in receipt["denialLines"]))
        self.assertEqual(receipt["outputSha256"], sha(receipt["output"].encode()))
        self.assertFalse(receipt["permissionBypass"])
        self.assertFalse(receipt["counterProfiling"])


if __name__ == "__main__":
    unittest.main()
