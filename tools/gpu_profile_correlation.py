#!/usr/bin/env python3
"""Launch-record correlation of an Nsight Systems CUDA trace with sealed native-program debug bundles.

SCOPE (kept in every receipt): this correlates per-kernel *launch records* (entry name, grid, block,
registersPerThread, static/dynamic shared memory, local memory, instance counts) recorded by
`nsys profile --trace=cuda` with the images of the `native-program-lines-v1` bundles whose
`program-receipt.json` and `ptxas-report.txt` pinned the same cubins. It is NOT counter, SASS-metric
or source-level profiling: no hardware performance counter permission is involved. The Nsight
Compute counter denial (ERR_NVGPUCTRPERM) is recorded separately by `ncu-denial`.

Fail closed: any missing, duplicated, reordered or unequal row makes the receipt `result: fail`
and the process exit 1.
"""
import argparse
import hashlib
import json
import re
import sqlite3
import sys
from pathlib import Path

SCHEMA_VERSION = 1
SCOPE = (
    "launch-record correlation only; not counter, SASS-metric or source-level profiling; "
    "no performance claim"
)
# Observed on this host (RTX 5090 sm_120, driver 13.5): CUPTI reports 16 registersPerThread for
# kernels whose ptxas report and cubin REGCOUNT say fewer. This is an observation recorded with
# the receipt, not a documented guarantee, so the allowed relation is explicit and bounded.
DEFAULT_REGISTER_FLOOR = 16


class CorrelationError(Exception):
    """A bundle, trace or relation is missing, malformed, duplicated or unequal."""


def sha256_file(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def sha256_text(text):
    return hashlib.sha256(text.encode()).hexdigest()


def parse_ptxas_report(text, entry):
    """Return the resources of exactly one compilation of `entry`; duplicates or absence fail."""
    compiling = [
        line for line in text.splitlines()
        if line.startswith("ptxas info") and "Compiling entry function" in line
    ]
    if len(compiling) != 1 or f"'{entry}'" not in compiling[0]:
        raise CorrelationError(f"ptxas report does not hold exactly one compilation of {entry}")
    used = re.findall(r"Used (\d+) registers(?:, used (\d+) barriers)?(?:, (\d+) bytes smem)?", text)
    stack = re.findall(r"(\d+) bytes stack frame", text)
    if len(used) != 1 or len(stack) != 1:
        raise CorrelationError(f"ptxas report resource fields for {entry} are missing or duplicated")
    registers, barriers, smem = used[0]
    return {
        "registers": int(registers),
        "barriers": int(barriers or 0),
        "staticSharedBytes": int(smem or 0),
        "stackFrameBytes": int(stack[0]),
    }


def load_programs(bundles, names):
    """Read each bundle's program receipt and verify the files it hashes before trusting it."""
    bundles = Path(bundles)
    programs = []
    for name in names:
        root = bundles / name
        try:
            receipt = json.loads((root / "program-receipt.json").read_text())
        except (OSError, ValueError) as error:
            raise CorrelationError(f"{name}: unreadable program receipt: {error}")
        if receipt.get("kind") != "khan-private-native-program-debug-bundle":
            raise CorrelationError(f"{name}: not a native program debug bundle receipt")
        if receipt.get("profile") != "native-program-lines-v1":
            raise CorrelationError(f"{name}: unexpected debug profile")
        kernels = []
        for row in receipt["kernels"]:
            directory = root / row["directory"]
            report_path = directory / "ptxas-report.txt"
            if sha256_file(directory / "kernel.cubin") != row["cubinSha256"]:
                raise CorrelationError(f"{name}: cubin digest differs from the program receipt")
            if sha256_file(report_path) != row["assemblerReportSha256"]:
                raise CorrelationError(f"{name}: ptxas report digest differs from the program receipt")
            resources = parse_ptxas_report(report_path.read_text(), row["entryPoint"])
            if resources["registers"] != row["resources"]["registers"]:
                raise CorrelationError(f"{name}: receipt registers differ from the ptxas report")
            kernels.append({
                "index": row["index"],
                "entryPoint": row["entryPoint"],
                "cubinSha256": row["cubinSha256"],
                "workgroupSize": row["workgroupSize"],
                "ptxas": resources,
            })
        passes = receipt["passes"]
        for index, row in enumerate(passes):
            if row["index"] != index or not 0 <= row["kernel"] < len(kernels):
                raise CorrelationError(f"{name}: pass table is not a dense kernel-indexed plan")
        programs.append({
            "name": name,
            "programSha256": receipt["programSha256"],
            "kernels": kernels,
            "passes": passes,
        })
    return programs


def read_launches(sqlite_path):
    """Per-kernel launch rows of an `nsys export --type sqlite` file, in start order."""
    connection = sqlite3.connect(f"file:{sqlite_path}?mode=ro", uri=True)
    try:
        rows = connection.execute(
            "SELECT s.value, k.gridX, k.gridY, k.gridZ, k.blockX, k.blockY, k.blockZ, "
            "k.registersPerThread, k.staticSharedMemory, k.dynamicSharedMemory, "
            "k.localMemoryPerThread, k.deviceId, k.start "
            "FROM CUPTI_ACTIVITY_KIND_KERNEL k JOIN StringIds s ON s.id = k.demangledName "
            "ORDER BY k.start, k.correlationId"
        ).fetchall()
        gpus = [row[0] for row in connection.execute("SELECT name FROM TARGET_INFO_GPU")]
    except sqlite3.Error as error:
        raise CorrelationError(f"unreadable nsys export: {error}")
    finally:
        connection.close()
    launches = [
        {
            "ordinal": ordinal,
            "kernel": row[0],
            "grid": list(row[1:4]),
            "block": list(row[4:7]),
            "registersPerThread": row[7],
            "staticSharedMemory": row[8],
            "dynamicSharedMemory": row[9],
            "localMemoryPerThread": row[10],
            "deviceId": row[11],
        }
        for ordinal, row in enumerate(rows)
    ]
    return launches, gpus


def correlate(launches, programs, register_floor=DEFAULT_REGISTER_FLOOR):
    """Match the ordered launch rows against the ordered passes of the sealed programs."""
    expected = []
    for program in programs:
        for index, plan in enumerate(program["passes"]):
            kernel = program["kernels"][plan["kernel"]]
            expected.append((program, index, kernel, plan))
    failures = []
    if len(launches) != len(expected):
        failures.append(f"{len(launches)} launch records but {len(expected)} sealed passes")
    matched = []
    for launch, (program, index, kernel, plan) in zip(launches, expected):
        where = f"launch {launch['ordinal']} ({launch['kernel']})"
        if launch["kernel"] != kernel["entryPoint"]:
            failures.append(f"{where}: kernel name differs from sealed entry {kernel['entryPoint']}")
        if launch["grid"] != plan["grid"]:
            failures.append(f"{where}: grid {launch['grid']} differs from the sealed pass {plan['grid']}")
        if launch["block"] != [kernel["workgroupSize"], 1, 1]:
            failures.append(f"{where}: block {launch['block']} differs from the sealed workgroup size")
        ptxas = kernel["ptxas"]
        registers = launch["registersPerThread"]
        if registers == ptxas["registers"]:
            relation = "equal"
        elif ptxas["registers"] < register_floor and registers == register_floor:
            relation = "raised-to-observed-floor"
        else:
            relation = "mismatch"
            failures.append(
                f"{where}: registersPerThread {registers} vs ptxas {ptxas['registers']} "
                f"(allowed: equal, or {register_floor} when ptxas reports fewer)"
            )
        if launch["staticSharedMemory"] != ptxas["staticSharedBytes"]:
            failures.append(f"{where}: static shared memory differs from the ptxas report")
        if launch["dynamicSharedMemory"] != 0:
            failures.append(f"{where}: unexpected dynamic shared memory")
        if launch["localMemoryPerThread"] != ptxas["stackFrameBytes"]:
            failures.append(f"{where}: local memory per thread differs from the ptxas stack frame")
        matched.append({
            "ordinal": launch["ordinal"],
            "program": program["name"],
            "pass": index,
            "kernelIndex": plan["kernel"],
            "kernel": launch["kernel"],
            "grid": launch["grid"],
            "block": launch["block"],
            "registersPerThread": registers,
            "ptxasRegisters": ptxas["registers"],
            "registerRelation": relation,
            "staticSharedMemory": launch["staticSharedMemory"],
            "ptxasStaticSharedBytes": ptxas["staticSharedBytes"],
            "dynamicSharedMemory": launch["dynamicSharedMemory"],
            "localMemoryPerThread": launch["localMemoryPerThread"],
            "cubinSha256": kernel["cubinSha256"],
        })
    instances = {}
    for row in matched:
        key = (row["program"], row["kernelIndex"], row["kernel"], row["cubinSha256"])
        instances[key] = instances.get(key, 0) + 1
    per_image = [
        {
            "program": key[0],
            "kernelIndex": key[1],
            "kernel": key[2],
            "cubinSha256": key[3],
            "instances": count,
            "sealedPasses": sum(
                1 for program, _, kernel, _ in expected
                if program["name"] == key[0] and kernel["index"] == key[1]
            ),
        }
        for key, count in sorted(instances.items())
    ]
    for row in per_image:
        if row["instances"] != row["sealedPasses"]:
            failures.append(f"{row['program']}/{row['kernel']}: instance count differs from the pass plan")
    return {
        "result": "fail" if failures else "pass",
        "failures": failures,
        "launches": matched,
        "images": per_image,
        "registerFloor": register_floor,
    }


def run_correlate(args):
    names = [name for name in args.programs.split(",") if name]
    programs = load_programs(args.bundles, names)
    launches, gpus = read_launches(args.sqlite)
    outcome = correlate(launches, programs, args.register_floor)
    receipt = {
        "schemaVersion": SCHEMA_VERSION,
        "kind": "khan-nsys-launch-record-correlation",
        "scope": SCOPE,
        "counterProfiling": False,
        "command": args.command,
        "nsysVersion": args.nsys_version,
        "devices": gpus,
        "traceSqliteSha256": sha256_file(args.sqlite),
        "programs": [
            {"name": p["name"], "programSha256": p["programSha256"]} for p in programs
        ],
        "launchCount": len(launches),
        **outcome,
    }
    Path(args.out).write_text(json.dumps(receipt, indent=2, sort_keys=True) + "\n")
    return 0 if receipt["result"] == "pass" else 1


NCU_DENIAL = "ERR_NVGPUCTRPERM"


def ncu_denial_receipt(output, exit_code, command, ncu_version, driver, device):
    """Record an Nsight Compute counter denial verbatim; anything else is not a denial."""
    lines = [line for line in output.splitlines() if NCU_DENIAL in line]
    denied = exit_code != 0 and bool(lines)
    return {
        "schemaVersion": SCHEMA_VERSION,
        "kind": "khan-ncu-counter-permission-denial",
        "result": "denied" if denied else "unexpected",
        "scope": "permission denial retained as evidence; no counter data was collected",
        "counterProfiling": False,
        "permissionBypass": False,
        "command": command,
        "exitCode": exit_code,
        "ncuVersion": ncu_version,
        "driver": driver,
        "device": device,
        "denialLines": lines,
        "outputSha256": sha256_text(output),
        "output": output,
    }


def run_ncu_denial(args):
    output = Path(args.output).read_text()
    receipt = ncu_denial_receipt(
        output, args.exit_code, args.command, args.ncu_version, args.driver, args.device
    )
    Path(args.out).write_text(json.dumps(receipt, indent=2, sort_keys=True) + "\n")
    return 0 if receipt["result"] == "denied" else 1


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command_name", required=True)
    correlate_parser = commands.add_parser("correlate")
    correlate_parser.add_argument("--sqlite", required=True, help="nsys export --type sqlite file")
    correlate_parser.add_argument("--bundles", required=True, help="directory of program bundles")
    correlate_parser.add_argument("--programs", required=True, help="bundle names in execution order")
    correlate_parser.add_argument("--out", required=True)
    correlate_parser.add_argument("--command", required=True, help="exact profiled command")
    correlate_parser.add_argument("--nsys-version", required=True)
    correlate_parser.add_argument("--register-floor", type=int, default=DEFAULT_REGISTER_FLOOR)
    correlate_parser.set_defaults(run=run_correlate)
    denial = commands.add_parser("ncu-denial")
    denial.add_argument("--output", required=True, help="captured ncu stdout+stderr")
    denial.add_argument("--exit-code", type=int, required=True)
    denial.add_argument("--command", required=True)
    denial.add_argument("--ncu-version", required=True)
    denial.add_argument("--driver", required=True)
    denial.add_argument("--device", required=True)
    denial.add_argument("--out", required=True)
    denial.set_defaults(run=run_ncu_denial)
    args = parser.parse_args(argv)
    try:
        return args.run(args)
    except CorrelationError as error:
        print(f"gpu_profile_correlation: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
