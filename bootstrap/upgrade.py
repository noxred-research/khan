#!/usr/bin/env python3
"""LLVM/MLIR pin-upgrade compatibility suite (K007-AC04, P001-T06, P002-T02).

The suite runs one frozen corpus through the pinned text tools (`mlir-opt`, `mlir-translate`),
links the translated LLVM IR with the Khan native runtime and executes it.  Three questions are
answered separately and never merged:

* identity    - is the selected toolchain exactly the one the registry names?  Any drift is a
                refusal (exit 2) before a single corpus case runs.
* semantics   - does every executed case equal its independent oracle?  A semantic mismatch is
                a failure and can never be approved.
* IR          - how does the lowered MLIR / LLVM IR differ from the reviewed baseline golden?
                Each normalized difference hunk is either approved by a recorded human review or
                reported as unexplained.

The suite records evidence; it never approves a pin.  Regenerating goldens is not verification:
`record-golden` writes only into a new directory and a replacement golden requires a visible,
reviewed repository change.
"""
import argparse
import difflib
import hashlib
import json
from pathlib import Path
import platform
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parent
KHAN = ROOT.parent
PINS_PATH = ROOT / "pins.json"
CORPUS_PATH = ROOT / "corpus" / "manifest.json"
ENTRY = ROOT / "entry.c"
RUNTIME_SOURCE = KHAN / "runtime" / "native.rs"
RENDERER_SOURCE = KHAN / "src" / "mlir.rs"
sys.path.insert(0, str(KHAN / "tools"))
from conformance import run_process  # noqa: E402

EXIT_FAILURE, EXIT_REFUSED = 1, 2
OUTPUT_LIMIT = 4_194_304
MAX_RECORDED_HUNK_BYTES = 4096
APPROVAL_FIELDS = ("toolchain", "case", "stage", "hunk_sha256", "classification", "reason", "reviewer", "reviewed_at")
REVIEW_STATUSES = ("pending-human-review", "human-approved")
STAGES = ("lowered-mlir", "llvm-ir")
BASE_ENV = {"PATH": "/usr/bin:/bin"}


class PinDrift(ValueError):
    """The selected toolchain, pin file, corpus or runtime is not the recorded identity."""


def sha_bytes(data):
    return hashlib.sha256(data).hexdigest()


def sha_file(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as source:
        for chunk in iter(lambda: source.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def load_json(path):
    return json.loads(Path(path).read_text(encoding="utf8"))


# ---------------------------------------------------------------------------------------------
# Pin, registry and corpus records
# ---------------------------------------------------------------------------------------------

def load_pins(path=PINS_PATH):
    pins = load_json(path)
    compat = pins.get("compatibility")
    if not isinstance(compat, dict):
        raise PinDrift("pins.json has no compatibility block")
    for field in ("llvm_version", "version_report", "pass_pipeline", "baseline_toolchain",
                  "pin_id", "corpus_manifest", "registry", "golden_directory", "review_record"):
        if not isinstance(compat.get(field), str) or not compat[field]:
            raise PinDrift(f"pins.json compatibility.{field} missing")
    upstream = pins["upstream"]
    if upstream["tag"] != f"llvmorg-{compat['llvm_version']}":
        raise PinDrift("pins.json upstream tag disagrees with compatibility.llvm_version")
    if compat["version_report"] != f"LLVM version {compat['llvm_version']}":
        raise PinDrift("pins.json version_report disagrees with compatibility.llvm_version")
    return pins


def check_renderer_pipeline(pins, renderer=RENDERER_SOURCE, runner_source=ROOT / "run.py"):
    """The suite's pass pipeline must be the pipeline the Rust driver and the bootstrap runner really invoke."""
    pipeline = pins["compatibility"]["pass_pipeline"]
    if pipeline not in Path(renderer).read_text(encoding="utf8"):
        raise PinDrift("pins.json pass_pipeline is not the pipeline embedded in src/mlir.rs")
    if f'PIPELINE = "{pipeline}"' not in Path(runner_source).read_text(encoding="utf8"):
        raise PinDrift("pins.json pass_pipeline is not the pipeline in bootstrap/run.py")


def check_source_archive(pins, archive):
    upstream = pins["upstream"]
    archive = Path(archive)
    if archive.stat().st_size != upstream["source_archive_bytes"]:
        raise PinDrift(f"source archive size differs from pin: {archive}")
    if sha_file(archive) != upstream["source_archive_sha256"]:
        raise PinDrift(f"source archive SHA-256 differs from pin: {archive}")
    return {"path": str(archive), "bytes": upstream["source_archive_bytes"],
            "sha256": upstream["source_archive_sha256"]}


def load_registry(pins, path=None):
    path = Path(path) if path else ROOT / pins["compatibility"]["registry"]
    registry = load_json(path)
    if registry.get("kind") != "khan-bootstrap-toolchain-registry" or registry.get("schema_version") != 1:
        raise PinDrift("toolchain registry kind/schema mismatch")
    toolchains = registry["toolchains"]
    baseline = pins["compatibility"]["baseline_toolchain"]
    if sum(1 for entry in toolchains.values() if entry["role"] == "baseline") != 1:
        raise PinDrift("registry must name exactly one baseline toolchain")
    if toolchains.get(baseline, {}).get("role") != "baseline":
        raise PinDrift("pins.json baseline_toolchain is not the registry baseline")
    if toolchains[baseline]["upstream_tag"] != pins["upstream"]["tag"]:
        raise PinDrift("baseline toolchain upstream tag is not the pinned tag")
    for name, entry in toolchains.items():
        if entry["role"] not in ("baseline", "candidate"):
            raise PinDrift(f"{name}: unknown role")
        if entry["version_report"] != f"LLVM version {entry['llvm_version']}":
            raise PinDrift(f"{name}: version_report disagrees with llvm_version")
        if entry["upstream_tag"] != f"llvmorg-{entry['llvm_version']}":
            raise PinDrift(f"{name}: upstream_tag disagrees with llvm_version")
        if set(entry["tools"]) != {"mlir-opt", "mlir-translate"}:
            raise PinDrift(f"{name}: tools must be exactly mlir-opt and mlir-translate")
    return registry


def load_corpus(path=CORPUS_PATH):
    corpus = load_json(path)
    if corpus.get("kind") != "khan-bootstrap-upgrade-corpus" or corpus.get("schema_version") != 1:
        raise PinDrift("corpus manifest kind/schema mismatch")
    seen = set()
    for case in corpus["cases"]:
        for field in ("id", "source", "source_sha256", "category", "expected_stdout", "expected_exit"):
            if field not in case:
                raise PinDrift(f"corpus case missing {field}: {case}")
        if case["id"] in seen:
            raise PinDrift(f"duplicate corpus case {case['id']}")
        seen.add(case["id"])
        source = KHAN / case["source"]
        if sha_file(source) != case["source_sha256"]:
            raise PinDrift(f"corpus source drifted from its recorded digest: {case['source']}")
        if case["expected_exit"] == 0 and case.get("diagnostic_code"):
            raise PinDrift(f"{case['id']}: successful case with a diagnostic")
        if case["expected_exit"] != 0 and not case.get("diagnostic_code"):
            raise PinDrift(f"{case['id']}: failing case without a diagnostic code")
    return corpus


# ---------------------------------------------------------------------------------------------
# Toolchain identity (drift refusal)
# ---------------------------------------------------------------------------------------------

def sdk_command(entry, prefix, tool, *arguments):
    """Run an SDK tool in a scrubbed environment whose only library path is the registry's."""
    prefix = Path(prefix)
    library_path = ":".join(str(prefix / directory) for directory in entry["library_dirs"])
    resolved = (prefix / entry["tools"][tool]["path"]).resolve(strict=True)
    return ["env", "-i", f"PATH={BASE_ENV['PATH']}", f"LD_LIBRARY_PATH={library_path}",
            str(resolved), *[str(a) for a in arguments]]


def _file_identity(label, prefix, relative, expected):
    path = (Path(prefix) / relative) if not Path(relative).is_absolute() else Path(relative)
    try:
        resolved = path.resolve(strict=True)
    except OSError as error:
        raise PinDrift(f"{label}: missing {relative}: {error}") from None
    if not resolved.is_file():
        raise PinDrift(f"{label}: not a regular file: {resolved}")
    observed = sha_file(resolved)
    if observed != expected:
        raise PinDrift(f"{label}: SHA-256 drift for {relative}: expected {expected}, observed {observed}")
    return {"label": label, "path": relative, "resolved_path": str(resolved),
            "bytes": resolved.stat().st_size, "sha256": observed}


def version_lines(report):
    return [line.strip() for line in report.splitlines() if "LLVM version" in line]


def check_toolchain(entry, prefix, *, runner=run_process):
    """Verify every recorded file digest and exact version report; raise PinDrift on any drift."""
    prefix = Path(prefix)
    if not prefix.is_dir():
        raise PinDrift(f"toolchain prefix is not a directory: {prefix}")
    files = []
    for name, tool in sorted(entry["tools"].items()):
        files.append(_file_identity(f"tool:{name}", prefix, tool["path"], tool["sha256"]))
    for library in entry["libraries"]:
        files.append(_file_identity("library", prefix, library["path"], library["sha256"]))
    for library in entry.get("external_libraries", []):
        row = _file_identity("external-library", prefix, library["path"], library["sha256"])
        row["package"] = library["package"]
        files.append(row)
    reports = {}
    for name in sorted(entry["tools"]):
        result = runner(sdk_command(entry, prefix, name, "--version"), timeout=30, output_limit=OUTPUT_LIMIT)
        if result["termination"] != "exited" or result["returncode"] != 0:
            raise PinDrift(f"{name} --version failed: {result['termination']} exit={result['returncode']}")
        lines = version_lines(result["stdout"] + result["stderr"])
        if lines != [entry["version_report"]]:
            raise PinDrift(f"{name} reports {lines!r}, not exactly {entry['version_report']!r}")
        reports[name] = lines[0]
    return {"prefix": str(prefix), "files": files, "version_reports": reports,
            "library_dirs": entry["library_dirs"]}


# ---------------------------------------------------------------------------------------------
# Corpus execution
# ---------------------------------------------------------------------------------------------

def build_runtime(out, rustc="rustc", runner=run_process):
    runtime = out / "libkhan_runtime.a"
    result = runner([rustc, str(RUNTIME_SOURCE), "--crate-type=staticlib", "--edition=2024",
                     "-C", "panic=abort", "-O", "-o", str(runtime)], timeout=60, output_limit=OUTPUT_LIMIT)
    if result["termination"] != "exited" or result["returncode"] != 0 or not runtime.is_file():
        raise ValueError(f"runtime build failed: {result['termination']} {result['stderr'][:400]}")
    version = runner([rustc, "--version"], timeout=30, output_limit=OUTPUT_LIMIT)["stdout"].strip()
    sources = hashlib.sha256()
    for source in sorted(RUNTIME_SOURCE.parent.glob("*.rs")):
        sources.update(source.name.encode() + b"\0" + source.read_bytes() + b"\0")
    return {"library": str(runtime), "sha256": sha_file(runtime), "rustc": version,
            "runtime_sources_sha256": sources.hexdigest(), "entry_sha256": sha_file(ENTRY)}


def expected_stderr(case):
    code = case.get("diagnostic_code")
    return f"{code}: {case['diagnostic_message']}\n" if code else ""


def semantic_result(case, run):
    """Compare one native/reference execution to the independent oracle."""
    problems = []
    if run["termination"] != "exited":
        problems.append(f"termination {run['termination']}")
    if run["returncode"] != case["expected_exit"]:
        problems.append(f"exit {run['returncode']} != {case['expected_exit']}")
    if run["stdout"] != case["expected_stdout"]:
        problems.append("stdout differs from the oracle")
    return problems


def hunks(stage, baseline, candidate):
    """Normalized difference hunks: line numbers are excluded so identical edits share an identity."""
    rows = []
    matcher = difflib.SequenceMatcher(None, baseline.splitlines(), candidate.splitlines(), autojunk=False)
    old, new = baseline.splitlines(), candidate.splitlines()
    for tag, i1, i2, j1, j2 in matcher.get_opcodes():
        if tag == "equal":
            continue
        text = "".join(f"-{line}\n" for line in old[i1:i2]) + "".join(f"+{line}\n" for line in new[j1:j2])
        rows.append({"stage": stage, "hunk_sha256": sha_bytes(text.encode()), "removed_lines": i2 - i1,
                     "added_lines": j2 - j1, "text": text[:MAX_RECORDED_HUNK_BYTES],
                     "text_truncated": len(text) > MAX_RECORDED_HUNK_BYTES})
    return rows


def classify(case_id, toolchain_id, found, approvals):
    """Split difference hunks into approved (a recorded human approval matches) and unexplained."""
    approved, unexplained = [], []
    index = {(a["toolchain"], a["case"], a["stage"], a["hunk_sha256"]): a for a in approvals}
    for hunk in found:
        approval = index.get((toolchain_id, case_id, hunk["stage"], hunk["hunk_sha256"]))
        if approval is None:
            unexplained.append(hunk)
        else:
            approved.append({**hunk, "classification": approval["classification"],
                             "reviewer": approval["reviewer"], "reviewed_at": approval["reviewed_at"]})
    return approved, unexplained


def review_consumed_digest(review):
    """Digest of the only review fields the suite consumes (status and approvals), so a review record
    may cite this receipt's digest without a circular file hash."""
    if review is None:
        return None
    consumed = {"status": review["review"]["status"], "approved_differences": review["approved_differences"]}
    return sha_bytes(json.dumps(consumed, sort_keys=True).encode())


def usable_approvals(review):
    """Only a human-approved review record can approve a difference; pending records approve nothing."""
    if review is None or review["review"]["status"] != "human-approved":
        return []
    return [a for a in review["approved_differences"] if a["reviewer"] and a["reviewed_at"]]


def run_case(case, entry, prefix, work, runtime, golden, *, cc, runner=run_process):
    """Lower one frozen MLIR input through the toolchain, link, execute and record every stage."""
    pins_pipeline = golden["pipeline"]
    stem = case["id"]
    source_mlir = golden["inputs"] / f"{stem}.mlir"
    lowered, llvm = work / f"{stem}.lowered.mlir", work / f"{stem}.ll"
    record = {"id": stem, "category": case["category"], "input_mlir_sha256": sha_file(source_mlir),
              "stages": {}, "problems": []}
    opt = runner(sdk_command(entry, prefix, "mlir-opt", source_mlir, "--verify-each",
                             "--pass-pipeline=" + pins_pipeline, "-o", lowered),
                 timeout=60, output_limit=OUTPUT_LIMIT)
    record["mlir_opt"] = {"exit": opt["returncode"], "termination": opt["termination"],
                          "stderr_sha256": opt["stderr_sha256"] if "stderr_sha256" in opt else sha_bytes(opt["stderr"].encode())}
    if opt["termination"] != "exited" or opt["returncode"] != 0 or not lowered.is_file():
        record["status"] = "toolchain-rejected-input"
        record["problems"].append("mlir-opt rejected the frozen input: " + opt["stderr"][:300])
        return record
    translate = runner(sdk_command(entry, prefix, "mlir-translate", lowered, "--mlir-to-llvmir", "-o", llvm),
                       timeout=60, output_limit=OUTPUT_LIMIT)
    record["mlir_translate"] = {"exit": translate["returncode"], "termination": translate["termination"]}
    if translate["termination"] != "exited" or translate["returncode"] != 0 or not llvm.is_file():
        record["status"] = "toolchain-rejected-input"
        record["problems"].append("mlir-translate failed: " + translate["stderr"][:300])
        return record
    record["stages"] = {"lowered-mlir": {"sha256": sha_file(lowered), "bytes": lowered.stat().st_size},
                        "llvm-ir": {"sha256": sha_file(llvm), "bytes": llvm.stat().st_size}}
    executable = work / f"{stem}.bin"
    link = runner([cc, str(llvm), str(ENTRY), runtime["library"], "-ldl", "-lpthread", "-lm", "-o", str(executable)],
                  timeout=60, output_limit=OUTPUT_LIMIT)
    if link["termination"] != "exited" or link["returncode"] != 0 or not executable.is_file():
        record["status"] = "link-failed"
        record["problems"].append("host linker rejected the translated LLVM IR: " + link["stderr"][:300])
        return record
    run = runner([str(executable)], timeout=30, output_limit=OUTPUT_LIMIT)
    record["execution"] = {"exit": run["returncode"], "termination": run["termination"],
                           "stdout_sha256": sha_bytes(run["stdout"].encode()),
                           "stderr_sha256": sha_bytes(run["stderr"].encode())}
    record["problems"].extend(semantic_result(case, run))
    if run["stderr"] != expected_stderr(case):
        record["problems"].append("native diagnostic differs from the recorded one")
    record["status"] = "semantic-pass" if not record["problems"] else "semantic-mismatch"
    return record


def load_golden(pins, directory=None):
    directory = Path(directory) if directory else ROOT / pins["compatibility"]["golden_directory"]
    index = load_json(directory / "index.json")
    if index.get("kind") != "khan-bootstrap-golden-index" or index.get("pass_pipeline") != pins["compatibility"]["pass_pipeline"]:
        raise PinDrift("golden index kind or pass pipeline mismatch")
    if index["pin_id"] != pins["compatibility"]["pin_id"] or index["upstream_tag"] != pins["upstream"]["tag"]:
        raise PinDrift("golden index belongs to a different pin")
    for stem, row in index["cases"].items():
        for kind, suffix in (("input_mlir", "mlir"), ("lowered_mlir", "lowered.mlir"), ("llvm_ir", "ll")):
            path = directory / f"{stem}.{suffix}"
            if not path.is_file() or sha_file(path) != row[f"{kind}_sha256"]:
                raise PinDrift(f"golden file drifted from its index digest: {path.name}")
    return {"directory": directory, "index": index, "inputs": directory, "pipeline": index["pass_pipeline"]}


def load_review(pins, path=None):
    path = Path(path) if path else ROOT / pins["compatibility"]["review_record"]
    if not path.is_file():
        return None
    record = load_json(path)
    validate_review(record, pins)
    return record


def validate_review(record, pins):
    """Enforce the per-pin review record format (docs/spec/mlir.md "Pin review record")."""
    problems = []
    if record.get("kind") != "khan-llvm-pin-review" or record.get("schema_version") != 1:
        problems.append("kind/schema_version")
    upstream = pins["upstream"]
    pin = record.get("pin", {})
    for field in ("tag", "tag_object", "commit", "source_archive_sha256", "source_archive_bytes"):
        if pin.get(field) != upstream[field]:
            problems.append(f"pin.{field} differs from pins.json")
    if pin.get("id") != pins["compatibility"]["pin_id"]:
        problems.append("pin.id differs from pins.json")
    for section, fields in (("llvm", ("release", "tag")), ("mlir", ("release", "pass_pipeline", "mlir_sys")),
                            ("cuda_toolkit", ("release", "components", "source")),
                            ("rocm", ("release", "source")),
                            ("review", ("status", "reviewer", "reviewed_at", "trigger", "reviewed_release"))):
        block = record.get(section)
        if not isinstance(block, dict):
            problems.append(f"missing section {section}")
            continue
        problems.extend(f"{section}.{field} missing" for field in fields if field not in block)
    if record.get("mlir", {}).get("pass_pipeline") != pins["compatibility"]["pass_pipeline"]:
        problems.append("mlir.pass_pipeline differs from pins.json")
    owners = record.get("adapter_ownership")
    if not isinstance(owners, list) or not owners or not all(o.get("adapter") and o.get("owner_role") and o.get("paths") for o in owners):
        problems.append("adapter_ownership needs adapter, owner_role and paths rows")
    if not isinstance(record.get("compatibility"), list):
        problems.append("compatibility rows missing")
    approvals = record.get("approved_differences")
    if not isinstance(approvals, list):
        problems.append("approved_differences missing")
        approvals = []
    for approval in approvals:
        missing = [f for f in APPROVAL_FIELDS if not approval.get(f)]
        if missing:
            problems.append(f"approved difference lacks {missing}")
        if approval.get("stage") not in STAGES:
            problems.append(f"approved difference stage {approval.get('stage')!r}")
    review = record.get("review", {})
    if review.get("status") not in REVIEW_STATUSES:
        problems.append("review.status")
    if review.get("status") == "pending-human-review" and (review.get("reviewer") or review.get("reviewed_at") or approvals):
        problems.append("a pending review must not name a reviewer, a date or approvals")
    if review.get("status") == "human-approved":
        if not review.get("reviewer") or not review.get("reviewed_at") or not review.get("reviewed_release"):
            problems.append("a human-approved review needs reviewer, reviewed_at and reviewed_release")
        for row in record.get("compatibility", []):
            if row.get("unexplained_differences") or row.get("semantic_status") != "pass":
                problems.append(f"approved review over a non-passing compatibility row: {row.get('toolchain')}")
    if problems:
        raise PinDrift("pin review record invalid: " + "; ".join(problems))
    return record


# ---------------------------------------------------------------------------------------------
# Suite
# ---------------------------------------------------------------------------------------------

def host_identity(cc, runner=run_process):
    resolved = shutil.which(cc)
    if not resolved:
        raise ValueError(f"host C compiler unavailable: {cc}")
    version = runner([resolved, "--version"], timeout=30, output_limit=OUTPUT_LIMIT)["stdout"].splitlines()[:1]
    path = Path(resolved).resolve(strict=True)
    return {"command": cc, "resolved_path": str(path), "sha256": sha_file(path), "version": version[0] if version else ""}


def reference_checks(corpus, golden, khan, work, runner=run_process):
    """Renderer currency (frozen input still equals current emission) and reference equals oracle."""
    rows = []
    for case in corpus["cases"]:
        source = KHAN / case["source"]
        emitted = work / f"{case['id']}.current.mlir"
        build = runner([str(khan), "build", str(source), "--emit", "mlir", "-o", str(emitted)], timeout=60, output_limit=OUTPUT_LIMIT)
        problems = []
        if build["returncode"] != 0 or not emitted.is_file():
            problems.append("khan could not emit MLIR")
        elif sha_file(emitted) != sha_file(golden["inputs"] / f"{case['id']}.mlir"):
            problems.append("renderer-drift: current MLIR differs from the frozen golden input")
        reference = runner([str(khan), "run", str(source)], timeout=60, output_limit=OUTPUT_LIMIT)
        problems.extend("reference: " + p for p in semantic_result(case, reference))
        if case.get("diagnostic_code") and case["diagnostic_code"] not in reference["stderr"]:
            problems.append("reference: diagnostic code missing")
        # The direct LLVM native route is the independent native side of the text-MLIR/native parity check.
        direct = work / f"{case['id']}.direct"
        built = runner([str(khan), "build", str(source), "--experimental-llvm", "-o", str(direct)],
                       timeout=60, output_limit=OUTPUT_LIMIT)
        if built["returncode"] != 0 or not direct.is_file():
            problems.append("direct-llvm: build failed")
        else:
            native = runner([str(direct)], timeout=30, output_limit=OUTPUT_LIMIT)
            problems.extend("direct-llvm: " + p for p in semantic_result(case, native))
            if native["stderr"] != expected_stderr(case):
                problems.append("direct-llvm: native diagnostic differs from the recorded one")
        rows.append({"id": case["id"], "status": "pass" if not problems else "fail", "problems": problems})
    return rows


def run_suite(args, *, runner=run_process):
    pins = load_pins()
    check_renderer_pipeline(pins)
    registry_path = Path(args.registry) if args.registry else ROOT / pins["compatibility"]["registry"]
    review_path = Path(args.review) if args.review else ROOT / pins["compatibility"]["review_record"]
    registry = load_registry(pins, registry_path)
    corpus = load_corpus()
    entry = registry["toolchains"].get(args.toolchain)
    if entry is None:
        raise PinDrift(f"toolchain {args.toolchain!r} is not in the registry; register its identity first")
    if args.expect_role and entry["role"] != args.expect_role:
        raise PinDrift(f"{args.toolchain} has role {entry['role']}, not {args.expect_role}")
    golden = load_golden(pins)
    review = load_review(pins, review_path)
    out = args.out.absolute()
    out.mkdir(parents=True, exist_ok=False)
    receipt = {"schema_version": 1, "kind": "khan-llvm-upgrade-suite-receipt", "mode": args.mode,
               "pin_id": pins["compatibility"]["pin_id"], "toolchain_id": args.toolchain,
               "toolchain_role": entry["role"], "qualification": "not-qualified",
               "publication_authorized": False,
               "inputs": {"pins_sha256": sha_file(PINS_PATH), "registry_sha256": sha_file(registry_path),
                          "corpus_manifest_sha256": sha_file(CORPUS_PATH),
                          "golden_index_sha256": sha_file(golden["directory"] / "index.json"),
                          "review_consumed_sha256": review_consumed_digest(review),
                          "suite_sha256": sha_file(Path(__file__))}}
    try:
        if args.source_archive:
            receipt["source_archive"] = check_source_archive(pins, args.source_archive)
        receipt["identity"] = check_toolchain(entry, args.prefix, runner=runner)
        receipt["host_linker"] = host_identity(args.cc, runner)
        receipt["runtime"] = build_runtime(out, args.rustc, runner)
        work = out / "work"
        work.mkdir()
        approvals = usable_approvals(review)
        results, summary = [], {"cases": 0, "semantic_pass": 0, "semantic_failures": 0, "toolchain_rejections": 0,
                                "identical_to_golden": 0, "approved_hunks": 0, "unexplained_hunks": 0}
        for case in corpus["cases"]:
            row = run_case(case, entry, args.prefix, work, receipt["runtime"], golden, cc=args.cc, runner=runner)
            summary["cases"] += 1
            if row["status"] == "semantic-pass":
                summary["semantic_pass"] += 1
            elif row["status"] == "semantic-mismatch":
                summary["semantic_failures"] += 1
            else:
                summary["toolchain_rejections"] += 1
            differences = {"approved": [], "unexplained": []}
            row["golden"] = {}
            row_golden = golden["index"]["cases"][case["id"]]
            for stage, golden_key, suffix in (("lowered-mlir", "lowered_mlir", "lowered.mlir"), ("llvm-ir", "llvm_ir", "ll")):
                observed = row["stages"].get(stage)
                if observed is None:
                    continue
                identical = observed["sha256"] == row_golden[f"{golden_key}_sha256"]
                row["golden"][stage] = "identical" if identical else "different"
                if not identical:
                    baseline = (golden["directory"] / f"{case['id']}.{suffix}").read_text(encoding="utf8")
                    current = (work / f"{case['id']}.{suffix}").read_text(encoding="utf8")
                    approved, unexplained = classify(case["id"], args.toolchain, hunks(stage, baseline, current), approvals)
                    differences["approved"] += approved
                    differences["unexplained"] += unexplained
            row["differences"] = differences
            summary["approved_hunks"] += len(differences["approved"])
            summary["unexplained_hunks"] += len(differences["unexplained"])
            if row["golden"] and all(v == "identical" for v in row["golden"].values()) and len(row["golden"]) == 2:
                summary["identical_to_golden"] += 1
            results.append(row)
        receipt["cases"] = results
        receipt["summary"] = summary
        if args.khan:
            receipt["reference"] = reference_checks(corpus, golden, args.khan, work, runner)
            summary["reference_failures"] = sum(1 for r in receipt["reference"] if r["status"] != "pass")
        identity_after = check_toolchain(entry, args.prefix, runner=runner)
        if identity_after["files"] != receipt["identity"]["files"]:
            raise PinDrift("toolchain files changed while the corpus ran")
        failures = summary["semantic_failures"] + summary["toolchain_rejections"] + summary.get("reference_failures", 0)
        if entry["role"] == "baseline":
            failures += summary["approved_hunks"] + summary["unexplained_hunks"]
        receipt["status"] = "failed" if failures else (
            "ir-differences-unexplained" if summary["unexplained_hunks"] else "passed")
        if entry["role"] == "candidate" and receipt["status"] == "passed":
            receipt["status"] = "semantics-pass-ir-identical" if summary["approved_hunks"] == 0 else "semantics-pass-ir-differences-approved"
        receipt["targets"] = {
            "host": platform.machine(), "x86_64-linux": "executed" if platform.machine() == "x86_64" else "not-executed",
            "aarch64-linux": "unqualified: no native AArch64 execution in this suite; cross-compilation would not satisfy K007-AC02",
            "excluded_backends": ["GPU (NVPTX/AMDGPU)", "Wasm", "direct LLVM backend IR (compared only by output, not by IR)"]}
        receipt["limitations"] = [
            "Evidence only: no pin is approved; human pin review is recorded separately and may remain pending.",
            "A candidate built from the same upstream tag is not a second-version upgrade qualification.",
            "Host x86-64 execution only; AArch64 execution is not exercised by this suite.",
            "Golden identity depends on the corpus, the frozen MLIR inputs and the registered pass pipeline.",
        ]
        code = 0 if receipt["status"] in ("passed", "semantics-pass-ir-identical", "semantics-pass-ir-differences-approved") else EXIT_FAILURE
    except PinDrift as drift:
        receipt["status"] = "refused-pin-drift"
        receipt["refusal"] = str(drift)
        print(f"pin refused: {drift}", file=sys.stderr)
        code = EXIT_REFUSED
    except (OSError, ValueError, subprocess.SubprocessError) as failure:
        receipt["status"] = "failed"
        receipt["failure"] = str(failure)
        print(f"upgrade suite failed: {failure}", file=sys.stderr)
        code = EXIT_FAILURE
    target = args.receipt or out / "receipt.json"
    Path(target).write_text(json.dumps(receipt, indent=2, sort_keys=True) + "\n", encoding="utf8")
    print(target)
    return code


def record_golden(args, *, runner=run_process):
    """Write a new golden directory from the baseline toolchain; refuses to replace an existing one."""
    if args.khan is None:
        raise ValueError("record-golden needs --khan to emit the frozen MLIR inputs")
    pins = load_pins()
    check_renderer_pipeline(pins)
    registry = load_registry(pins)
    corpus = load_corpus()
    entry = registry["toolchains"][pins["compatibility"]["baseline_toolchain"]]
    target = args.golden_out.absolute()
    if target.exists():
        raise PinDrift(f"golden directory exists; a replacement golden needs a reviewed repository change: {target}")
    check_toolchain(entry, args.prefix, runner=runner)
    runtime_out = args.work.absolute()
    runtime_out.mkdir(parents=True, exist_ok=False)
    runtime = build_runtime(runtime_out, args.rustc, runner)
    target.mkdir(parents=True)
    index = {"schema_version": 1, "kind": "khan-bootstrap-golden-index", "pin_id": pins["compatibility"]["pin_id"],
             "upstream_tag": pins["upstream"]["tag"], "toolchain_id": pins["compatibility"]["baseline_toolchain"],
             "pass_pipeline": pins["compatibility"]["pass_pipeline"], "cases": {}}
    golden = {"inputs": target, "pipeline": pins["compatibility"]["pass_pipeline"]}
    for case in corpus["cases"]:
        emitted = target / f"{case['id']}.mlir"
        build = runner([str(args.khan), "build", str(KHAN / case["source"]), "--emit", "mlir", "-o", str(emitted)],
                       timeout=60, output_limit=OUTPUT_LIMIT)
        if build["returncode"] != 0 or not emitted.is_file():
            raise ValueError(f"cannot emit MLIR for {case['id']}: {build['stderr'][:300]}")
        row = run_case(case, entry, args.prefix, runtime_out, runtime, golden, cc=args.cc, runner=runner)
        if row["status"] != "semantic-pass":
            raise ValueError(f"baseline case {case['id']} is not a semantic pass: {row['problems']}")
        shutil.copyfile(runtime_out / f"{case['id']}.lowered.mlir", target / f"{case['id']}.lowered.mlir")
        shutil.copyfile(runtime_out / f"{case['id']}.ll", target / f"{case['id']}.ll")
        index["cases"][case["id"]] = {"input_mlir_sha256": sha_file(emitted),
                                      "lowered_mlir_sha256": row["stages"]["lowered-mlir"]["sha256"],
                                      "llvm_ir_sha256": row["stages"]["llvm-ir"]["sha256"]}
    (target / "index.json").write_text(json.dumps(index, indent=2, sort_keys=True) + "\n", encoding="utf8")
    print(target / "index.json")
    return 0


def check_review(args):
    pins = load_pins()
    record = load_review(pins, args.record)
    if record is None:
        raise PinDrift("pin review record missing")
    print(f"pin review record valid: status={record['review']['status']}")
    return 0


def parse_arguments(argv):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="mode", required=True)

    def common(sub):
        sub.add_argument("--prefix", type=Path, required=True, help="toolchain prefix containing the registry's relative paths")
        sub.add_argument("--cc", default="clang")
        sub.add_argument("--rustc", default="rustc")
        sub.add_argument("--khan", type=Path, help="Khan CLI; adds renderer-currency and reference-oracle checks")

    for name, role in (("verify-baseline", "baseline"), ("compare", "candidate")):
        sub = commands.add_parser(name)
        common(sub)
        sub.add_argument("--toolchain", required=True, help="registry toolchain id")
        sub.add_argument("--out", type=Path, required=True, help="new work directory")
        sub.add_argument("--receipt", type=Path, help="receipt path (default OUT/receipt.json)")
        sub.add_argument("--source-archive", type=Path, help="local upstream source archive to verify against the pin")
        sub.add_argument("--registry", type=Path, help="evaluate an uncommitted toolchain registry (default: the committed one)")
        sub.add_argument("--review", type=Path, help="evaluate an uncommitted pin review record (default: the committed one)")
        sub.set_defaults(expect_role=role)
    record = commands.add_parser("record-golden")
    common(record)
    record.add_argument("--work", type=Path, required=True)
    record.add_argument("--golden-out", type=Path, required=True)
    review = commands.add_parser("check-review")
    review.add_argument("--record", type=Path)
    return parser.parse_args(argv)


def main(argv=None):
    args = parse_arguments(sys.argv[1:] if argv is None else argv)
    try:
        if args.mode == "record-golden":
            return record_golden(args)
        if args.mode == "check-review":
            return check_review(args)
        return run_suite(args)
    except PinDrift as drift:
        print(f"pin refused: {drift}", file=sys.stderr)
        return EXIT_REFUSED


if __name__ == "__main__":
    raise SystemExit(main())
