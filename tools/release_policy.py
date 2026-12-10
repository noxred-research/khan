#!/usr/bin/env python3
"""Release workflow policy scan (P016-T03 local part).

Fails (non-zero exit) for any repository tree that contains a tag-triggered or tag-conditioned publish step, a
publishing trigger event, an action not pinned by a 40-hex commit, or - for a workflow that publishes - a release
workflow that lacks a declared qualification-report dependency, a protected-ref guard, or that downloads
an executable without a digest check. Applies to every workflow file found, not only the reviewed correctness
graph in ci.py. This is a static check of workflow text and structure; it neither runs nor deploys anything, and
it does not replace the reviewed-graph check in ci.py.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import sys
from pathlib import Path

WORKFLOW_DIR_PATTERNS = (".github/workflows", "ci/workflows")
EXCLUDED_DIRS = {".git", "target", "node_modules", ".planning", ".omp.bkp", ".local", "__pycache__", "dist", "fixtures"}
PUBLICATION_TRIGGERS = {"release", "create", "delete", "deployment", "deployment_status", "registry_package", "package"}
PRIVILEGED_TRIGGERS = {"pull_request_target", "workflow_run", "issue_comment", "repository_dispatch"}
SHA_ACTION = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_./-]+)?@[0-9a-f]{40}$")
DOCKER_ACTION = re.compile(r"^docker://[^@\s]+@sha256:[0-9a-f]{64}$")
TAG_REF = re.compile(r"refs/tags/|ref_type\s*==\s*['\"]?tag|startsWith\s*\(\s*github\.ref\s*,\s*['\"]refs/tags", re.I)
PUBLISH_COMMAND = re.compile(
    r"\bgh\s+release\b|\bgh\s+api\b.*\b(?:releases|packages)\b|\bgit\s+push\b[^\n]*\btags?\b|\bgit\s+tag\b"
    r"|\b(?:cargo|npm|pnpm|yarn|gem)\s+publish\b|\bnpm\s+dist-tag\b|\btwine\s+upload\b|\bwrangler\s+(?:deploy|publish|pages|r2)\b"
    r"|\bdocker\s+push\b|\bterraform\s+apply\b|\baws\s+s3\s+(?:cp|sync)\b|\bgsutil\s+cp\b", re.I)
PUBLISH_ACTION = re.compile(
    r"action-gh-release|create-release|upload-release-asset|gh-action-pypi-publish|npm-publish|wrangler-action|deploy-pages|"
    r"cloudflare/pages|publish|release-action|build-push-action|goreleaser", re.I)
DOWNLOAD = re.compile(r"\b(?:curl|wget)\b|Invoke-WebRequest|\biwr\b", re.I)
DIGEST_CHECK = re.compile(r"sha256sum\s+(?:-c|--check)|shasum\s+(?:-a\s+256\s+)?-c|openssl\s+dgst\s+-sha256|--checksum|--require-hashes|\bminisign\s+-V|gpg\s+--verify", re.I)
UNPINNED_INSTALL = re.compile(r"\bnpm\s+(?:install|i)\b(?!\s+--package-lock-only)|\bpip3?\s+install\b(?!.*--require-hashes)|\bcargo\s+install\b(?!.*--locked)|\bcurl\b[^|\n]*\|\s*(?:sudo\s+)?(?:ba)?sh\b", re.I)
QUALIFICATION_INPUT = "qualification_report_sha256"


class PolicyFinding(str):
    pass


def load_workflow(path: Path):
    text = path.read_text(encoding="utf-8")
    try:
        return json.loads(text), text
    except ValueError:
        pass
    try:
        import yaml  # optional; JSON-syntax workflows (the repository's own) never need it
    except ImportError:
        return None, text
    try:
        return yaml.safe_load(text), text
    except yaml.YAMLError:
        return None, text


def find_workflows(root: Path) -> list[Path]:
    found = []
    for current, dirs, files in os.walk(root):
        dirs[:] = sorted(d for d in dirs if d not in EXCLUDED_DIRS)
        relative = Path(current).relative_to(root).as_posix()
        if any(relative == p or relative.endswith("/" + p) for p in WORKFLOW_DIR_PATTERNS):
            found.extend(Path(current) / name for name in sorted(files) if name.endswith((".yml", ".yaml")))
    return sorted(found)


def _triggers(workflow: dict) -> dict:
    raw = workflow.get("on", workflow.get(True))
    if isinstance(raw, str):
        return {raw: {}}
    if isinstance(raw, list):
        return {name: {} for name in raw if isinstance(name, str)}
    return raw if isinstance(raw, dict) else {}


def _steps(workflow: dict):
    jobs = workflow.get("jobs")
    if not isinstance(jobs, dict):
        return
    for job_id, job in jobs.items():
        if not isinstance(job, dict):
            continue
        if "uses" in job:
            yield job_id, job, {"uses": job["uses"]}
        for step in job.get("steps", []) if isinstance(job.get("steps"), list) else []:
            if isinstance(step, dict):
                yield job_id, job, step


def _publishing(step: dict) -> bool:
    uses = step.get("uses")
    if isinstance(uses, str) and PUBLISH_ACTION.search(uses):
        return True
    run = step.get("run")
    return isinstance(run, str) and bool(PUBLISH_COMMAND.search(run))


def scan_workflow(workflow, text: str) -> list[str]:
    findings: set[str] = set()
    if workflow is None or not isinstance(workflow, dict):
        findings.add("unparseable-workflow: cannot be parsed as JSON or YAML; failing closed")
        if TAG_REF.search(text) and PUBLISH_COMMAND.search(text):
            findings.add("tag-triggered-publish: tag reference and publish command in unparsed text")
        return sorted(findings)
    triggers = _triggers(workflow)
    tag_trigger = False
    for name, config in triggers.items():
        config = config if isinstance(config, dict) else {}
        if name in PUBLICATION_TRIGGERS:
            findings.add(f"publication-trigger: event {name}")
            tag_trigger = tag_trigger or name in ("create", "release")
        if name in PRIVILEGED_TRIGGERS:
            findings.add(f"privileged-trigger: event {name}")
        if name == "push" and ("tags" in config or "tags-ignore" in config):
            findings.add("tag-trigger: push on tags")
            tag_trigger = True
    publishing_steps = []
    for job_id, job, step in _steps(workflow):
        uses = step.get("uses")
        if isinstance(uses, str) and not (uses.startswith("./") or SHA_ACTION.match(uses) or DOCKER_ACTION.match(uses)):
            findings.add(f"unpinned-action: {uses}")
        for holder, label in ((job, f"job {job_id}"), (step, f"step in job {job_id}")):
            condition = holder.get("if")
            if isinstance(condition, str) and TAG_REF.search(condition):
                findings.add(f"tag-conditioned: {label} is conditioned on a tag ref")
                tag_trigger = True
        if _publishing(step):
            publishing_steps.append((job_id, job, step))
    if tag_trigger and publishing_steps:
        findings.add("tag-triggered-publish: publish step in a tag-triggered or tag-conditioned workflow")
    for job_id, job, step in publishing_steps:
        findings.update(check_release_job(workflow, triggers, job_id, job))
        break
    return sorted(findings)


def check_release_job(workflow: dict, triggers: dict, job_id: str, job: dict) -> set[str]:
    """A workflow with any publish step must be a guarded release workflow."""
    findings = {f"release-workflow: job {job_id} publishes; before P016-T05 no repository may carry a publish step (a guarded form is only reviewable as a fixture)"}
    dispatch = triggers.get("workflow_dispatch")
    inputs = dispatch.get("inputs") if isinstance(dispatch, dict) else None
    if not isinstance(inputs, dict) or QUALIFICATION_INPUT not in inputs:
        findings.add(f"release-workflow: no declared {QUALIFICATION_INPUT} dependency")
    guard = job.get("if")
    if not (isinstance(guard, str) and re.search(r"github\.ref\s*==\s*['\"]refs/heads/(?:main|master)['\"]|github\.ref_protected", guard)):
        findings.add("release-workflow: job is not guarded to run only from a protected ref")
    steps = job.get("steps", []) if isinstance(job.get("steps"), list) else []
    for step in steps:
        run = step.get("run") if isinstance(step, dict) else None
        if isinstance(run, str):
            if DOWNLOAD.search(run) and not DIGEST_CHECK.search(run):
                findings.add("release-workflow: downloads a file without a digest or signature check in the same step")
            if UNPINNED_INSTALL.search(run):
                findings.add("release-workflow: unpinned install (npm install, pip without --require-hashes, cargo install without --locked, or curl|sh)")
    return findings


def scan_repository(root: Path) -> dict:
    results = {}
    workflows = find_workflows(root)
    for path in workflows:
        workflow, text = load_workflow(path)
        results[str(path.relative_to(root))] = scan_workflow(workflow, text)
    violations = {k: v for k, v in results.items() if v}
    return {"root": str(root), "workflows_scanned": len(workflows), "excluded_directories": sorted(EXCLUDED_DIRS), "violations": violations, "ok": not violations,
            "scope": "static workflow text/structure; no network, no execution"}


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", nargs="*", default=["."])
    args = parser.parse_args(argv)
    reports = [scan_repository(Path(r).resolve()) for r in args.root]
    json.dump(reports if len(reports) > 1 else reports[0], sys.stdout, indent=1, sort_keys=True)
    sys.stdout.write("\n")
    return 0 if all(r["ok"] for r in reports) else 1


if __name__ == "__main__":
    raise SystemExit(main())
