"""Executable documentation report for release packaging (P008-T04, P016-T03).

The packaged `khan` binary runs `khan test <page> --doc` over every specification page of the release commit.
Each Khan fence declares how it is handled (`run` with an expected output fence, `check`, or `nonexec reason="..."`);
the report records every example's declared mode and its real outcome. The verifier independently counts the Khan
fences in the released source archive and refuses a report that hides an example, a failure, or a page.
"""
from __future__ import annotations

import hashlib
import io
import json
import re
import subprocess
import tarfile
from pathlib import Path

SPEC_DIR = "khan/docs/spec"
EXAMPLE_LINE = re.compile(r"^(PASS|CHECKED|NOT-EXECUTED) (doc-example-\d+) line (\d+) profile=(\S+?)(?: \((\d+) steps\))?(?:: (.+))?$")
FAIL_LINE = re.compile(r"^FAIL (doc-example-\d+) line (\d+) profile=(\S+?): ")
SUMMARY_LINE = re.compile(r"^doc examples: declared=(\d+) run-passed=(\d+) check-passed=(\d+) not-executed=(\d+) failed=(\d+)$")
NO_EXAMPLES = "no executable documentation examples found"
PAGE_STATUSES = ("passed", "non-executable-only", "no-examples")
REPORT_KIND = "khan-doc-example-run"
REPORT_SCHEMA = 2


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def bundle_digest(bundle_files: list[dict]) -> str:
    return sha256_hex(json.dumps(bundle_files, sort_keys=True).encode())


def parse_page_output(stdout: str, stderr: str, exit_code: int) -> dict:
    """Turns one `khan test <page> --doc` run into a page record; anything not understood is a failure, never a pass."""
    lines = [line for line in stdout.splitlines() if line.strip()]
    failures = [FAIL_LINE.match(line) for line in stderr.splitlines() if line.startswith("FAIL ")]
    summary = next((SUMMARY_LINE.match(line) for line in lines if SUMMARY_LINE.match(line)), None)
    if exit_code != 0 and NO_EXAMPLES in stderr and summary is None:
        return {"status": "no-examples", "exit": exit_code, "examples": [], "summary": None, "last_line": stderr.strip().splitlines()[-1][:200]}
    examples = []
    for line in lines:
        match = EXAMPLE_LINE.match(line)
        if match is None:
            continue
        kind, name, at, profile, steps, text = match.groups()
        example = {"name": name, "line": int(at), "profile": profile,
                   "mode": {"PASS": "run", "CHECKED": "check", "NOT-EXECUTED": "not-executed"}[kind],
                   "status": "not-executed" if kind == "NOT-EXECUTED" else "passed"}
        if kind == "NOT-EXECUTED":
            example["reason"] = text
        examples.append(example)
    for match in failures:
        if match is not None:
            examples.append({"name": match.group(1), "line": int(match.group(2)), "profile": match.group(3), "mode": "unknown", "status": "failed"})
    record = {"exit": exit_code, "examples": sorted(examples, key=lambda e: e["name"]), "last_line": (lines or stderr.strip().splitlines() or [""])[-1][:200]}
    if summary is None:
        return {**record, "status": "failed", "summary": None, "error": "no summary line in the khan output"}
    declared, run_passed, check_passed, not_executed, failed = map(int, summary.groups())
    record["summary"] = {"declared": declared, "run_passed": run_passed, "check_passed": check_passed, "not_executed": not_executed, "failed": failed}
    consistent = (len(examples) == declared and sum(e["status"] == "failed" for e in examples) == failed
                  and sum(e["mode"] == "run" and e["status"] == "passed" for e in examples) == run_passed
                  and sum(e["mode"] == "check" and e["status"] == "passed" for e in examples) == check_passed
                  and sum(e["status"] == "not-executed" for e in examples) == not_executed)
    if not consistent or failed or exit_code != 0:
        return {**record, "status": "failed", **({} if consistent else {"error": "example lines disagree with the summary line"})}
    return {**record, "status": "passed" if run_passed + check_passed else "non-executable-only"}


def docs_example_report(commit: str, khan_binary: Path, scratch: Path, root: Path) -> dict:
    """Runs `khan test --doc` over every specification page of `commit` with the packaged binary; records each real outcome."""
    docs = scratch / "docs"
    docs.mkdir(parents=True)
    archive = subprocess.run(["git", "-C", str(root), "archive", "--format=tar", "--prefix=khan/", commit, SPEC_DIR.removeprefix("khan/")], capture_output=True, check=True).stdout
    subprocess.run(["tar", "-x", "-C", str(docs), "-f", "-"], input=archive, check=True)
    pages = sorted((docs / SPEC_DIR).glob("*.md"))
    bundle = [{"path": f"{SPEC_DIR}/{p.name}", "sha256": sha256_hex(p.read_bytes())} for p in pages]
    results = []
    for page in pages:
        try:
            run = subprocess.run([str(khan_binary), "test", str(page), "--doc"], capture_output=True, text=True, timeout=120)
            record = parse_page_output(run.stdout, run.stderr, run.returncode)
        except subprocess.TimeoutExpired:
            record = {"status": "failed", "exit": None, "examples": [], "summary": None, "last_line": "", "error": "timed out after 120 s"}
        results.append({"page": f"{SPEC_DIR}/{page.name}", **record})
    return report_from_results(commit, sha256_hex(khan_binary.read_bytes()), results, bundle)


def report_from_results(commit: str, khan_sha256: str, results: list[dict], bundle: list[dict]) -> dict:
    counts = {status: sum(r["status"] == status for r in results) for status in (*PAGE_STATUSES, "failed")}
    totals = {key: sum((r["summary"] or {}).get(key, 0) for r in results) for key in ("declared", "run_passed", "check_passed", "not_executed", "failed")}
    return {"kind": REPORT_KIND, "schema_version": REPORT_SCHEMA, "commit": commit, "tool": "khan test <page> --doc", "khan_binary_sha256": khan_sha256,
            "pages": results, "counts": counts, "example_counts": totals, "bundle_files": bundle, "bundle_digest": bundle_digest(bundle),
            "claim": "records the declared mode and actual outcome of every Khan fence in every specification page, executed by the packaged compiler; "
                     "examples marked nonexec are listed with their reasons and were not executed; prose is not certified"}


# ---------------------------------------------------------------- verification

def count_khan_fences(markdown: str) -> int:
    """Independent count of top-level Khan fences (same fence rules as tooling::extract_doc_examples)."""
    lines = markdown.splitlines()
    at, count = 0, 0

    def text(line: str) -> str:
        spaces = len(line) - len(line.lstrip(" "))
        return line[spaces:].rstrip() if spaces <= 3 else line
    while at < len(lines):
        current = text(lines[at])
        if re.match(r"^```khan(?:[ \t]|$)", current):
            count += 1
            at += 1
            while at < len(lines) and text(lines[at]) != "```":
                at += 1
        else:
            match = re.match(r"^(`{3,}|~{3,})", current)
            if match:
                marker, width = match.group(1)[0], len(match.group(1))
                at += 1
                while at < len(lines):
                    closing = text(lines[at])
                    if closing and set(closing) == {marker} and len(closing) >= width:
                        break
                    at += 1
        at += 1
    return count


def verify_report(report: dict, *, manifest: dict, khan_sha256: str, source_archive: bytes) -> list[str]:
    """Every reason the executable-documentation evidence of a release is incomplete or untrustworthy."""
    problems = []
    if report.get("kind") != REPORT_KIND or report.get("schema_version") != REPORT_SCHEMA:
        return [f"docs example report is not a {REPORT_KIND} schema {REPORT_SCHEMA} report (older reports never recorded declared modes)"]
    if report.get("commit") != manifest["source"]["khan_commit"]:
        problems.append("docs example report names a different commit than the manifest")
    if report.get("khan_binary_sha256") != khan_sha256:
        problems.append("docs examples were not executed by the packaged khan binary (digest differs from the manifest artifact)")
    bundle = report.get("bundle_files", [])
    if report.get("bundle_digest") != bundle_digest(bundle) or manifest["docs_bundle"]["digest"] != report.get("bundle_digest"):
        problems.append("docs bundle digest differs between the report, its files and the manifest")
    pages = {p["page"]: p for p in report.get("pages", [])}
    with tarfile.open(fileobj=io.BytesIO(source_archive), mode="r:gz") as tar:
        archived = {m.name: tar.extractfile(m).read() for m in tar.getmembers() if m.isfile() and m.name.startswith(f"{SPEC_DIR}/") and m.name.endswith(".md")}
    if {f["path"]: f["sha256"] for f in bundle} != {name: sha256_hex(data) for name, data in archived.items()}:
        problems.append("docs bundle files differ from the specification pages in the source archive")
    if set(pages) != set(archived):
        problems.append(f"docs report pages differ from the archive pages (missing {sorted(set(archived) - set(pages))}, extra {sorted(set(pages) - set(archived))})")
    executed = 0
    for name, data in sorted(archived.items()):
        page = pages.get(name)
        if page is None:
            continue
        fences = count_khan_fences(data.decode("utf-8"))
        declared = (page.get("summary") or {}).get("declared", 0)
        if page["status"] not in PAGE_STATUSES:
            problems.append(f"{name}: status {page['status']!r} (failed or unrecognised pages block a release)")
        if fences != declared or len(page.get("examples", [])) != declared:
            problems.append(f"{name}: the page holds {fences} Khan fences but the report accounts for {declared}")
        for example in page.get("examples", []):
            if example["status"] == "not-executed" and not example.get("reason"):
                problems.append(f"{name}: {example['name']} is not executed and gives no reason")
            if example["status"] == "failed":
                problems.append(f"{name}: {example['name']} failed")
        executed += (page.get("summary") or {}).get("run_passed", 0)
    if executed == 0:
        problems.append("no documentation example was executed with a compared output")
    return problems
