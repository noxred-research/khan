#!/usr/bin/env python3
"""Bounded private correctness policy and local runner. Never deploys or publishes."""

from __future__ import annotations
import argparse, hashlib, json, os, re, shutil, signal, subprocess, sys, tempfile, time, tomllib
from pathlib import Path
from evidence import (
    EvidenceError,
    read_bounded,
    lint_text,
    require_unconfigured_environment,
)

CORE = Path(__file__).resolve().parents[1]
MAX_BYTES = 1_048_576
CRATES = {"compiler": "Cargo.toml", "vm": "vm/Cargo.toml"}
VM_CONFIGS = {
    "cpu-only": ["--no-default-features"],
    "source-mutations": ["--no-default-features", "--features", "source,mutations"],
}
VM_GATED_SUITES = {
    "source": "source",
    "source_profile": "source",
    "profile_admission": "source",
    "mutations": "mutations",
}
VM_REQUIRED_SUITES = {
    "cpu", "wire", "integration", "continuation", "differential", *VM_GATED_SUITES
}
KHAN_REPOSITORY = "khan-language/khan"
LAYOUT_REPOSITORIES = (
    KHAN_REPOSITORY,
    "khan-language/design",
    "khan-language/website",
    "khan-language/infrastructure",
)
LAYOUT_FIELDS = {
    "workflow_source",
    "name",
    "integrated_prefix",
    "required_paths",
    "tools",
    "commands",
    "report_command",
}
REPORT_JOB = "qualification-report"
# Reviewed repository workflows besides the correctness template (see inspect()).
PUBLIC_WORKFLOWS = ("ci.yml", "security.yml")
KHAN_COMMAND = {
    "name": "Exact tools, locked matrix and nonempty tests",
    "run": "python3 tools/ci.py run --out target/ci-run",
}
KHAN_REPORT_COMMAND = "python3 tools/ci.py report"
REPORT_STATEMENT = (
    "printf '%s\\n' 'qualification: not-evaluated' "
    "'remote_qualification: not-performed' 'publication_authorized: false'"
)
TOOL_PROBES = {
    "node": ("node --version", "v{}"),
    "python": ("python3 --version", "Python {}"),
}
PRIVILEGED_TRIGGERS = {
    "pull_request_target", "workflow_run", "issue_comment", "issues",
    "pull_request_review", "pull_request_review_comment", "repository_dispatch",
    "schedule", "workflow_call",
}
PUBLICATION_TRIGGERS = {
    "release", "create", "delete", "deployment", "deployment_status",
    "registry_package", "package",
}
SHA_ACTION = re.compile(
    r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_./-]+)?@[0-9a-f]{40}"
)
CREDENTIAL_TEXT = re.compile(
    r"secrets\s*[.\[]|github\s*\.\s*token|GITHUB_TOKEN|ACTIONS_(?:ID|RUNTIME)_TOKEN"
    r"|x-access-token|https?://[^/\s@]+:[^/\s@]*@|authorization\s*:|\bBearer\s+\S",
    re.I,
)
CREDENTIAL_NAME = re.compile(
    r"token|secret|passw(?:or)?d|credential|api[_-]?key|private[_-]?key|ssh[_-]?key|(?:^|[_-])key$",
    re.I,
)
PUBLISH_TEXT = re.compile(
    r"\bgh\s+release\b|\bgh\s+api\b|\bgit\s+(?:tag|push)\b"
    r"|\b(?:cargo|npm|pnpm|yarn|gem)\s+publish\b|\bnpm\s+dist-tag\b|\btwine\s+upload\b"
    r"|\bwrangler\s+(?:deploy|publish|pages|r2)\b|\bdocker\s+push\b|\bterraform\s+apply\b"
    r"|\baws\s+s3\b|\brclone\b|\bcurl\b[^\n]*\s(?:-X\s*)?(?:PUT|POST|PATCH|DELETE)\b"
    r"|refs/tags/|ref_type\s*==\s*['\"]?tag",
    re.I,
)
PUBLISH_JOB = re.compile(r"release|publish|deploy|promot|upload|(?:^|[-_])tag", re.I)
PUBLISH_ACTION = re.compile(r"release|publish|deploy|wrangler|cloudflare|pages|login|oidc", re.I)
# `cargo fmt` is not listed: it accepts no `--locked` and only runs `cargo metadata --no-deps`, which never resolves or rewrites the lock.
CARGO_INVOCATION = re.compile(
    r"\bcargo(?:\s+\+\S+)?\s+(build|test|check|clippy|run|doc|bench|metadata|fetch|tree|install)\b"
)
CARGO_INSTALL = re.compile(r"\bcargo(?:\s+\+\S+)?\s+install\b")
EXACT_INSTALL_VERSION = re.compile(r"--version[\s=]+=?[0-9]+\.[0-9]+\.[0-9]+(?![0-9.])|\b[A-Za-z0-9_-]+@[0-9]+\.[0-9]+\.[0-9]+(?![0-9.])")
FLOATING_TOOLCHAIN = re.compile(
    r"\brustup\s+(?:update|self\s+update)\b"
    r"|\brustup\s+(?:default|override\s+set|toolchain\s+install|run)\s+(?:stable|beta|nightly)\b"
    r"|\bcargo\s+\+(?:stable|beta|nightly)\b|\brustc\s+\+(?:stable|beta|nightly)\b",
    re.I,
)
DOWNLOAD_TEXT = re.compile(
    r"\b(?:curl|wget)\b|\bInvoke-WebRequest\b|\biwr\b|\bnpm\s+(?:i|install|add)\b"
    r"|\bpip3?\s+install\b|\bgo\s+install\b|\bapt(?:-get)?\s+install\b|\bbrew\s+install\b"
    r"|\bgit\s+clone\b|\bnpx\b",
    re.I,
)
DIGEST_CHECK = re.compile(
    r"\bsha(?:256|512)sum\s+(?:-c|--check)\b|\bshasum\s+(?:-a\s+(?:256|512)\s+)?(?:-c|--check)\b"
    r"|--require-hashes\b|--integrity\b",
    re.I,
)
PIPE_TO_SHELL = re.compile(r"\|\s*(?:sudo\s+)?(?:ba|z|da)?sh\b")
EXACT_SEMVER = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+")


class PolicyError(ValueError):
    def __init__(self, message, result=None):
        super().__init__(message)
        self.result = result


def require(condition, message):
    if not condition:
        raise PolicyError(message)


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def read_workflow(path):
    try:
        raw = read_bounded(path)
    except (EvidenceError, OSError) as error:
        raise PolicyError(str(error)) from error
    require(len(raw) <= MAX_BYTES, "workflow byte limit")
    tokens = re.finditer(
        rb'"(?:[^"\\]|\\.)*"|-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?|true|false|null|[{}\[\],:]',
        raw,
    )
    require(sum(1 for _ in tokens) <= 20_000, "workflow token limit")

    def pairs(items):
        result = {}
        for key, value in items:
            require(key not in result, "duplicate workflow key")
            result[key] = value
        return result

    try:
        value = json.loads(
            raw,
            object_pairs_hook=pairs,
            parse_constant=lambda x: (_ for _ in ()).throw(
                PolicyError("nonfinite workflow")
            ),
        )
    except (ValueError, RecursionError) as error:
        raise PolicyError(f"workflow must use bounded JSON syntax: {error}") from error
    count = 0
    stack = [(value, 0)]
    while stack:
        item, depth = stack.pop()
        count += 1
        require(depth <= 32 and count <= 20_000, "workflow depth/token limit")
        if isinstance(item, dict):
            stack.extend((x, depth + 1) for pair in item.items() for x in pair)
        elif isinstance(item, list):
            stack.extend((x, depth + 1) for x in item)
    return value


def validate_policy(policy):
    require(
        isinstance(policy, dict)
        and set(policy)
        == {
            "schema_version",
            "kind",
            "publication_authorized",
            "tools",
            "checkout",
            "minimum_toolchain",
            "runner",
            "provisioning",
            "remote_qualification",
            "toolchain_contract",
            "protected_refs",
            "repository_layouts",
        },
        "closed policy fields",
    )
    require(
        type(policy["schema_version"]) is int
        and policy["schema_version"] == 1
        and policy["kind"] == "khan-private-correctness-policy"
        and policy["publication_authorized"] is False,
        "private policy identity",
    )
    require(
        set(policy["tools"])
        == {
            "rustc",
            "rustdoc",
            "cargo",
            "node",
            "python",
            "clang",
            "llvm-as",
            "llc",
            "wasm-ld",
            "naga",
        },
        "complete tool inventory",
    )
    require(
        all(
            isinstance(v, str) and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", v)
            for v in policy["tools"].values()
        ),
        "exact tool versions required",
    )
    require(
        policy["minimum_toolchain"]
        == policy["tools"]["rustc"]
        == policy["tools"]["cargo"],
        "declared minimum toolchain must be tested exactly",
    )
    require(
        policy["tools"]["rustdoc"] == policy["minimum_toolchain"],
        "matching Rust documentation compiler required",
    )
    contract = policy["toolchain_contract"]
    require(
        isinstance(contract, dict) and set(contract) == {"path", "version", "sha256"},
        "closed toolchain contract",
    )
    require(
        contract["path"] == "rust-toolchain.toml"
        and contract["version"] == policy["minimum_toolchain"]
        and isinstance(contract["sha256"], str)
        and re.fullmatch(r"[0-9a-f]{64}", contract["sha256"]),
        "independently pinned exact toolchain contract",
    )
    require(policy["runner"] == "ubuntu-24.04", "closed hosted runner")
    require(
        policy["provisioning"] == "operator-provisioned-exact-tools-required"
        and policy["remote_qualification"] == "not-performed",
        "unprovisioned remote state must stay explicit",
    )
    validate_layouts(policy)
    return policy


def validate_layouts(policy):
    """Closed admission of the four planned repository layouts and their ref policy."""
    require(
        isinstance(policy["checkout"], str)
        and re.fullmatch(r"actions/checkout@[0-9a-f]{40}", policy["checkout"]),
        "full checkout commit required",
    )
    protected = policy["protected_refs"]
    require(
        isinstance(protected, list)
        and protected
        and len(set(protected)) == len(protected)
        and all(
            isinstance(name, str) and re.fullmatch(r"[A-Za-z0-9._/-]+", name)
            for name in protected
        ),
        "protected refs must be a nonempty list of literal branch names",
    )
    layouts = policy["repository_layouts"]
    require(
        isinstance(layouts, dict) and sorted(layouts) == sorted(LAYOUT_REPOSITORIES),
        "all four planned repository layouts required",
    )
    sources = set()
    for repository, layout in layouts.items():
        require(
            isinstance(layout, dict) and set(layout) == LAYOUT_FIELDS,
            f"closed layout fields: {repository}",
        )
        source = layout["workflow_source"]
        require(
            isinstance(source, str)
            and re.fullmatch(r"ci/workflows/[a-z0-9-]+\.yml", source)
            and source not in sources,
            f"distinct reviewed workflow source: {repository}",
        )
        sources.add(source)
        require(
            isinstance(layout["name"], str) and layout["name"].strip(),
            f"workflow name: {repository}",
        )
        require(
            isinstance(layout["integrated_prefix"], str)
            and re.fullmatch(r"(?:[A-Za-z0-9_-][A-Za-z0-9._-]*/)*", layout["integrated_prefix"]),
            f"integrated workspace prefix: {repository}",
        )
        paths = layout["required_paths"]
        require(
            isinstance(paths, list)
            and paths
            and len(set(paths)) == len(paths)
            and all(
                isinstance(p, str)
                and re.fullmatch(r"(?:[A-Za-z0-9_-][A-Za-z0-9._-]*/?)+", p)
                and ".." not in p.split("/")
                for p in paths
            ),
            f"relative required paths: {repository}",
        )
        require(
            isinstance(layout["tools"], list)
            and all(t in TOOL_PROBES for t in layout["tools"])
            and len(set(layout["tools"])) == len(layout["tools"]),
            f"declared exact tool probes: {repository}",
        )
        require(
            isinstance(layout["commands"], list)
            and layout["commands"]
            and all(
                isinstance(c, dict)
                and set(c) == {"name", "run"}
                and all(isinstance(c[k], str) and c[k].strip() for k in c)
                for c in layout["commands"]
            ),
            f"reviewed command list: {repository}",
        )
        if repository == KHAN_REPOSITORY:
            require(
                source == "ci/workflows/correctness.yml"
                and layout["tools"] == []
                and layout["commands"] == [KHAN_COMMAND]
                and layout["report_command"] == KHAN_REPORT_COMMAND,
                "closed locked correctness entry point",
            )
        else:
            require(
                layout["report_command"] == REPORT_STATEMENT,
                f"qualification report must state non-qualification: {repository}",
            )
        for tool in layout["tools"]:
            require(tool in policy["tools"], f"exact version for probed tool {tool}")
        violations = workflow_violations(build_workflow(policy, repository), policy)
        require(
            not violations,
            f"layout {repository} violates workflow policy: " + "; ".join(violations),
        )


def checkout_step(policy):
    return {"uses": policy["checkout"], "with": {"persist-credentials": False}}


def build_workflow(policy, repository):
    layout = policy["repository_layouts"][repository]
    probes = [
        {
            "name": f"Exact {tool} identity",
            "run": 'test "$({})" = "{}"'.format(
                TOOL_PROBES[tool][0], TOOL_PROBES[tool][1].format(policy["tools"][tool])
            ),
        }
        for tool in layout["tools"]
    ]
    return {
        "name": layout["name"],
        "on": {
            "pull_request": {},
            "push": {"branches": list(policy["protected_refs"])},
            "workflow_dispatch": {},
        },
        "permissions": {"contents": "read"},
        "jobs": {
            "correctness": {
                "runs-on": policy["runner"],
                "timeout-minutes": 30,
                "steps": [
                    checkout_step(policy),
                    *probes,
                    *({"name": c["name"], "run": c["run"]} for c in layout["commands"]),
                ],
            },
            REPORT_JOB: {
                "needs": ["correctness"],
                "runs-on": policy["runner"],
                "timeout-minutes": 10,
                "steps": [
                    checkout_step(policy),
                    {
                        "name": "Qualification report (not evaluated)",
                        "run": layout["report_command"],
                    },
                ],
            },
        },
    }


def expected_workflow(policy, repository=KHAN_REPOSITORY):
    validate_policy(policy)
    return build_workflow(policy, repository)


def _strings(value, key=None):
    """Yield (key, string) for every key and string value in a workflow."""
    if isinstance(value, dict):
        for k, v in value.items():
            yield from _strings(k, None)
            yield from _strings(v, k)
    elif isinstance(value, list):
        for item in value:
            yield from _strings(item, key)
    elif isinstance(value, str):
        yield key, value


def job_credential_refs(job):
    """Every credential-bearing construct in one job, for reachability accounting."""
    refs = []
    if not isinstance(job, dict):
        return refs
    if "permissions" in job and job["permissions"] != {"contents": "read"}:
        refs.append("permissions beyond contents: read")
    for key in ("env", "secrets"):
        if key in job:
            refs.append(f"job {key}")
    for index, step in enumerate(job.get("steps", []) if isinstance(job.get("steps"), list) else []):
        if not isinstance(step, dict):
            continue
        if isinstance(step.get("env"), dict) and step["env"]:
            refs.append(f"step {index} env")
        options = step.get("with", {})
        if isinstance(options, dict):
            refs.extend(
                f"step {index} with.{name}"
                for name in options
                if name != "persist-credentials" and CREDENTIAL_NAME.search(str(name))
            )
        action = step.get("uses")
        if (
            isinstance(action, str)
            and re.match(r"actions/checkout@", action)
            and not (isinstance(options, dict) and options.get("persist-credentials") is False)
        ):
            refs.append(f"step {index} persisted checkout credentials")
    for _, text in _strings(job):
        if CREDENTIAL_TEXT.search(text):
            refs.append(f"credential text {text[:40]!r}")
    return refs


def untrusted_input_reachability(workflow):
    """Which jobs each input-bearing trigger reaches and which credentials they touch.

    Every accepted trigger carries input an outside contributor controls (a pull
    request's merge commit, a pushed branch, dispatch inputs), and a job without an
    `if` runs for all of them, so this lists the credential constructs reachable
    from each trigger. A job needing a credential-bearing job inherits its reach.
    """
    jobs = workflow.get("jobs") if isinstance(workflow, dict) else None
    jobs = jobs if isinstance(jobs, dict) else {}
    own = {job_id: job_credential_refs(job) for job_id, job in jobs.items()}

    def closure(job_id, seen):
        if job_id in seen or job_id not in jobs:
            return []
        seen.add(job_id)
        needs = jobs[job_id].get("needs", []) if isinstance(jobs[job_id], dict) else []
        needs = [needs] if isinstance(needs, str) else needs if isinstance(needs, list) else []
        refs = [f"{job_id}: {ref}" for ref in own[job_id]]
        for need in needs:
            if isinstance(need, str):
                refs.extend(closure(need, seen))
        return refs

    triggers = workflow.get("on") if isinstance(workflow, dict) else None
    if isinstance(triggers, str):
        triggers = [triggers]
    names = sorted(triggers) if isinstance(triggers, (dict, list)) else []
    reach = {}
    for name in names:
        seen = set()
        refs = []
        for job_id in sorted(jobs):
            refs.extend(closure(job_id, seen) if job_id not in seen else [])
        reach[str(name)] = {"jobs": sorted(jobs), "credential_refs": sorted(set(refs))}
    return reach


def workflow_violations(workflow, policy):
    """Seeded release-policy rules; returns sorted, deduplicated violation strings."""
    found = set()

    def flag(code, detail):
        found.add(f"{code}: {detail}")

    if not isinstance(workflow, dict):
        return ["unreviewed-structure: workflow must be an object"]
    protected = policy["protected_refs"]
    triggers = workflow.get("on")
    if isinstance(triggers, str):
        triggers = {triggers: {}}
    elif isinstance(triggers, list) and all(isinstance(t, str) for t in triggers):
        triggers = {t: {} for t in triggers}
    if not isinstance(triggers, dict):
        flag("unreviewed-trigger", "triggers must be an object")
        triggers = {}
    for name, config in triggers.items():
        config = {} if config is None else config
        if name in PUBLICATION_TRIGGERS:
            flag("premature-tag-publication", f"trigger {name} publishes or releases")
        elif name in PRIVILEGED_TRIGGERS:
            flag("privileged-trigger", f"trigger {name} runs with caller-controlled refs or content")
        elif name not in {"pull_request", "push", "workflow_dispatch"}:
            flag("unreviewed-trigger", f"trigger {name}")
        if not isinstance(config, dict):
            flag("unreviewed-trigger", f"trigger {name} configuration")
            continue
        if name == "push":
            if "tags" in config or "tags-ignore" in config:
                flag("premature-tag-publication", "tag-triggered workflow before qualification")
            branches = config.get("branches")
            if (
                not isinstance(branches, list)
                or not branches
                or any(not isinstance(b, str) or b not in protected for b in branches)
            ):
                flag("unprotected-ref", "push must name only protected literal branches")
            if set(config) - {"branches"}:
                flag("unprotected-ref", "push filters other than literal protected branches")
        elif name == "pull_request" and "branches" in config:
            branches = config["branches"]
            if not isinstance(branches, list) or any(
                not isinstance(b, str) or b not in protected for b in branches
            ):
                flag("unprotected-ref", "pull_request must target only protected literal branches")
    if workflow.get("permissions") != {"contents": "read"}:
        flag("credential-exposure", "workflow permissions must be exactly contents: read")
    for key, text in _strings(workflow):
        if CREDENTIAL_TEXT.search(text):
            flag("credential-exposure", f"credential reference in {text[:60]!r}")
        if PUBLISH_TEXT.search(text):
            flag("premature-tag-publication", f"publication command or tag ref in {text[:60]!r}")
        if key in {"secrets", "environment"}:
            flag(
                "credential-exposure" if key == "secrets" else "premature-tag-publication",
                f"{key} are forbidden",
            )
    jobs = workflow.get("jobs")
    if not isinstance(jobs, dict) or not jobs:
        flag("unreviewed-structure", "jobs must be a nonempty object")
        jobs = {}
    for job_id, job in jobs.items():
        if PUBLISH_JOB.search(str(job_id)):
            flag("premature-tag-publication", f"job {job_id} publishes or promotes")
        if not isinstance(job, dict):
            flag("unreviewed-structure", f"job {job_id}")
            continue
        if "permissions" in job and job["permissions"] != {"contents": "read"}:
            flag("credential-exposure", f"job {job_id} permissions must be exactly contents: read")
        if "continue-on-error" in job:
            flag("error-suppression", f"job {job_id}")
        runner = job.get("runs-on")
        if "uses" not in job:
            if "self-hosted" in json.dumps(runner):
                flag("self-hosted-runner", f"job {job_id} runs on {runner!r}")
            elif runner != policy["runner"]:
                flag("unpinned-runner", f"job {job_id} must run on {policy['runner']}, not {runner!r}")
        if "environment" in job:
            flag("premature-tag-publication", f"job {job_id} environment")
        for key in ("env", "secrets"):
            if isinstance(job.get(key), dict):
                for name in job[key]:
                    flag("credential-exposure", f"job {job_id} {key} variable {name}")
        if "uses" in job and not (
            isinstance(job["uses"], str) and SHA_ACTION.fullmatch(job["uses"])
        ):
            flag("unpinned-action", f"reusable workflow in job {job_id}")
        steps = job.get("steps", [])
        if not isinstance(steps, list):
            flag("unreviewed-structure", f"job {job_id} steps")
            steps = []
        for index, step in enumerate(steps):
            where = f"job {job_id} step {index}"
            if not isinstance(step, dict):
                flag("unreviewed-structure", where)
                continue
            if "continue-on-error" in step:
                flag("error-suppression", where)
            command = step.get("run")
            if isinstance(command, str):
                command_violations(command, where, flag)
            if isinstance(step.get("with"), dict):
                for name, value in step["with"].items():
                    if re.fullmatch(r"(?:rust-)?toolchain(?:-version)?|channel", str(name)) and not (
                        isinstance(value, str) and EXACT_SEMVER.fullmatch(value)
                    ):
                        flag("floating-toolchain", f"{where} with.{name} must be an exact x.y.z version")
            if isinstance(step.get("env"), dict):
                for name in step["env"]:
                    flag("credential-exposure", f"{where} env variable {name}")
            options = step.get("with", {})
            if isinstance(options, dict):
                for name in options:
                    if name != "persist-credentials" and CREDENTIAL_NAME.search(str(name)):
                        flag("credential-exposure", f"{where} with.{name}")
            if "uses" in step:
                action = step["uses"]
                if not (isinstance(action, str) and SHA_ACTION.fullmatch(action)):
                    flag("unpinned-action", f"{where} must use owner/repo@<40-hex commit>")
                    continue
                if PUBLISH_ACTION.search(action):
                    flag("premature-tag-publication", f"{where} uses publishing action {action}")
                if re.match(r"actions/checkout@", action) and not (
                    isinstance(options, dict) and options.get("persist-credentials") is False
                ):
                    flag("credential-exposure", f"{where} must set persist-credentials: false")
    needs = {}
    for job_id, job in jobs.items():
        value = job.get("needs", []) if isinstance(job, dict) else []
        if isinstance(value, str):
            value = [value]
        if not isinstance(value, list) or any(not isinstance(n, str) for n in value):
            flag("unreviewed-structure", f"job {job_id} needs")
            value = []
        needs[job_id] = set(value)
    if jobs:
        report = jobs.get(REPORT_JOB)
        if not isinstance(report, dict):
            flag("missing-qualification-report", f"job {REPORT_JOB} is required")
        else:
            if "correctness" not in jobs or "correctness" not in needs[REPORT_JOB]:
                flag("missing-qualification-report", f"{REPORT_JOB} must need correctness")
            if "if" in report:
                flag("missing-qualification-report", f"{REPORT_JOB} cannot be conditional")
            for job_id in jobs:
                if job_id not in {"correctness", REPORT_JOB} and REPORT_JOB not in needs[job_id]:
                    flag(
                        "missing-qualification-report",
                        f"job {job_id} must depend on {REPORT_JOB}",
                    )
    for trigger, reach in untrusted_input_reachability(workflow).items():
        for ref in reach["credential_refs"]:
            flag("untrusted-input-credentials", f"trigger {trigger} reaches {ref}")
    return sorted(found)


def command_violations(command, where, flag):
    """Rules over one `run` command text: locked cargo, exact installs, pinned downloads."""
    for part in re.split(r"&&|;|\n|\|\|", command):
        if CARGO_INSTALL.search(part):
            if "--locked" not in part or not EXACT_INSTALL_VERSION.search(part):
                flag("unpinned-install", f"{where} cargo install needs an exact version and --locked")
        elif CARGO_INVOCATION.search(part) and "--locked" not in part:
            flag("unlocked-cargo", f"{where} cargo command without --locked")
    if FLOATING_TOOLCHAIN.search(command):
        flag("floating-toolchain", f"{where} selects or updates a floating toolchain")
    if PIPE_TO_SHELL.search(command):
        flag("unpinned-download", f"{where} pipes a download into a shell")
    if DOWNLOAD_TEXT.search(command) and not DIGEST_CHECK.search(command):
        flag("unpinned-download", f"{where} downloads without verifying a pinned digest")


# Every locally enforced rule, the plan clause it implements and where it fires.
# `workflow` rules are coded violations of `workflow_violations`; `policy` rules
# raise PolicyError whose message contains `message`. tools/test_ci.py keeps one
# seeded violating fixture per rule and fails if a rule has none, a fixture does
# not trip its own rule, or a code emitted by the workflow rules is unregistered.
POLICY_RULES = {
    "unreviewed-structure": ("workflow", "closed workflow graph"),
    "unreviewed-trigger": ("workflow", "closed workflow graph"),
    "privileged-trigger": ("workflow", "no caller-controlled privileged trigger"),
    "unprotected-ref": ("workflow", "release/push only from protected refs"),
    "premature-tag-publication": ("workflow", "no tag-triggered publish step before P016-T06"),
    "credential-exposure": ("workflow", "credential-free jobs"),
    "untrusted-input-credentials": ("workflow", "no credential reachable from untrusted input"),
    "error-suppression": ("workflow", "failures are not suppressed"),
    "unpinned-action": ("workflow", "third-party actions pinned by commit SHA"),
    "missing-qualification-report": ("workflow", "release path depends on the qualification report"),
    "self-hosted-runner": ("workflow", "hosted runner only"),
    "unpinned-runner": ("workflow", "exact runner image"),
    "unlocked-cargo": ("workflow", "`--locked` builds"),
    "unpinned-install": ("workflow", "`cargo install` exact version with `--locked`"),
    "floating-toolchain": ("workflow", "exact toolchain pin, no bare `stable`"),
    "unpinned-download": ("workflow", "downloaded binaries carry a pinned digest"),
    "minimum-toolchain": ("policy", "a job at the declared minimum toolchain", "declared minimum toolchain must be tested exactly"),
    "exact-tool-versions": ("policy", "exact tool pins", "exact tool versions required"),
    "toolchain-file": ("policy", "exact toolchain pin, no bare `stable`", "exact toolchain file required"),
    "manifest-pins": ("policy", "declared minimum and private publication", "minimum version/private manifest drift"),
    "lockfile": ("policy", "committed lockfile", "regular crate lockfile required"),
    "required-targets": ("policy", "required targets are nonempty", "relative required paths"),
    "required-commands": ("policy", "required commands are nonempty", "reviewed command list"),
    "reachability": ("policy", "every test file reachable from a build target; no shadowed test ID", "orphan"),
    "zero-test-target": ("policy", "a zero-test target fails", "no reachable integration test target"),
    "test-counts": ("policy", "per-target test counts printed, zero-test target fails", "test"),
    "feature-matrix": ("policy", "every feature compiles alone and with all features", "feature"),
    "vacuous-assertions": ("policy", "lints reject tautological assertions", "vacuous"),
}
# Required by P007-T06 but not decidable from this repository checkout.
EXTERNAL_RULES = {
    "protected-ref-enforcement": "B-GITHUB: whether main is actually protected is GitHub account state",
    "blocking-lint-green-default-branch": "B-GITHUB: needs the hosted default-branch check state",
    "clean-checkout-run": "needs a clean checkout on a provisioned runner; the local tree is not one",
    "committed-lockfile-tracking": "the preflight records `lockfile_tracked` but a committed state is not a local fact",
    "browser-wasm-runner-provisioning": "no job in the closed graph needs a browser runner yet; the first must provision it",
    "mutually-exclusive-profiles": "inapplicable until the crate declares exclusive features (none today)",
    "benchmark-observations": "no benchmark target exists under benches/; accounting covers it once one is declared",
}


def policy_rules_report():
    return {
        "kind": "khan-policy-rule-registry",
        "local": {
            code: {"scope": entry[0], "clause": entry[1]} for code, entry in sorted(POLICY_RULES.items())
        },
        "external": dict(sorted(EXTERNAL_RULES.items())),
        "publication_authorized": False,
        "remote_qualification": "not-performed",
    }


def validate_workflow(workflow, policy, repository=KHAN_REPOSITORY):
    expected = expected_workflow(policy, repository)
    violations = workflow_violations(workflow, policy)
    require(not violations, "workflow policy violations: " + "; ".join(violations))
    require(
        json.dumps(workflow, sort_keys=True, allow_nan=False)
        == json.dumps(expected, sort_keys=True, allow_nan=False),
        "workflow differs from reviewed closed correctness graph; credentials, arbitrary commands, unpinned actions, self-hosted jobs and publication are forbidden",
    )
    return {"publication_authorized": False, "policy": "passed"}


def validate_repository_map(policy, repo_map, workspace=None):
    """Cross-check the four planned layouts against infrastructure/repo-map.json."""
    policy = validate_policy(policy)
    layouts = policy["repository_layouts"]
    require(
        isinstance(repo_map, dict)
        and repo_map.get("schema_version") == 1
        and repo_map.get("kind") == "khan-local-repository-map"
        and repo_map.get("publication_authorized") is False
        and repo_map.get("current_branch_only") is True
        and repo_map.get("worktrees_allowed") is False
        and repo_map.get("nested_git_allowed") is False
        and isinstance(repo_map.get("repositories"), list),
        "repository map must stay local, private, single-branch and unpublished",
    )
    entries = {}
    for entry in repo_map["repositories"]:
        require(isinstance(entry, dict) and isinstance(entry.get("name"), str), "repository entry")
        require(entry["name"] not in entries, f"duplicate repository {entry['name']}")
        entries[entry["name"]] = entry
    require(
        sorted(entries) == sorted(layouts),
        "repository map and policy must name the same four repositories",
    )
    for repository, layout in layouts.items():
        entry = entries[repository]
        locals_ = entry.get("local_paths")
        require(
            entry.get("planned_visibility") == "private"
            and isinstance(locals_, list)
            and locals_
            and all(isinstance(p, str) and p for p in locals_),
            f"private repository with local paths: {repository}",
        )
        for relative in layout["required_paths"]:
            full = layout["integrated_prefix"] + relative
            require(
                any(
                    full.rstrip("/") == base or full.startswith(base + "/")
                    for base in (p.rstrip("/") for p in locals_)
                ),
                f"required path {full} outside {repository} local paths",
            )
            if workspace is not None:
                path = Path(workspace) / full
                require(
                    path.exists() and not path.is_symlink(),
                    f"required layout path missing or symlinked: {full}",
                )
    return {
        "repositories": sorted(entries),
        "paths": "checked" if workspace is not None else "not-checked",
    }


def check_repository_layouts(policy, workflows, repo_map=None, workspace=None):
    policy = validate_policy(policy)
    admitted = {}
    for repository, layout in policy["repository_layouts"].items():
        path = Path(workflows) / Path(layout["workflow_source"]).name
        admitted[repository] = validate_workflow(read_workflow(path), policy, repository)
    result = {"workflows": admitted, "repository_map": "not-checked"}
    if repo_map is not None:
        result["repository_map"] = validate_repository_map(policy, repo_map, workspace)
    return result


def parse_discovery(text, *, nonapplicable=False):
    names = re.findall(r"^(.+): test$", text, re.M)
    summary = re.findall(r"^(\d+) tests?, (\d+) benchmarks?$", text, re.M)
    require(
        len(summary) == 1
        and (int(summary[0][0]) > 0 or nonapplicable)
        and int(summary[0][1]) == 0,
        "nonempty test framework target required",
    )
    require(
        len(names) == int(summary[0][0]) and len(set(names)) == len(names),
        "discovered framework count/IDs disagree",
    )
    return names


def isolated_target_directory(root, crate):
    require(crate in CRATES, "unreviewed Cargo crate")
    target_dir = Path(os.path.abspath(root)) / "target/private-ci" / crate
    for path in (target_dir, *target_dir.parents):
        require(not path.is_symlink() and (not path.exists() or path.is_dir()),
                "target directory ancestors must be ordinary directories, never symlinks")
    require(target_dir.resolve() == target_dir, "target directory redirection forbidden")
    return target_dir


def cargo_command(root, cargo, crate, operation, config=None):
    """Admit only the reviewed manifests, modes and operations, never caller argv."""
    require(crate in CRATES, "unreviewed Cargo crate")
    isolated_target_directory(root, crate)
    root = Path(root).resolve()
    manifest = root / CRATES[crate]
    require(
        manifest.is_file() and not manifest.is_symlink()
        and manifest.resolve() == manifest,
        "canonical regular Cargo manifest required",
    )
    boundary = ["--manifest-path", str(manifest)]
    if operation == "metadata":
        require(config is None, "metadata configuration forbidden")
        return [cargo, operation, "--locked", "--offline", *boundary,
                "--no-deps", "--format-version", "1"]
    if operation == "fmt":
        require(config is None, "format configuration forbidden")
        return [cargo, operation, *boundary, "--", "--check"]
    require(operation in {"check", "clippy", "test-build", "doc"}, "unreviewed Cargo operation")
    if crate == "vm":
        require(config in VM_CONFIGS, "unreviewed VM feature configuration")
        mode = VM_CONFIGS[config]
    else:
        manifest_data = tomllib.loads(read_bounded(manifest).decode("utf8"))
        modes = feature_matrix({"features": manifest_data.get("features", {})})
        require(type(config) is int and 0 <= config < len(modes), "unreviewed compiler feature configuration")
        mode = modes[config]
    action = "test" if operation in {"test-build", "doc"} else operation
    argv = [cargo, action, "--locked", "--offline", *boundary, *mode]
    if operation == "clippy":
        argv += ["--all-targets", "--", "-D", "warnings"]
    elif operation == "test-build":
        argv += ["--no-run", "--message-format", "json"]
    elif operation == "doc":
        argv += ["--doc"]
    return argv


def feature_matrix(package):
    features = package["features"]
    require(isinstance(features, dict) and len(features) <= 64, "feature matrix limit")
    require(
        all(re.fullmatch(r"[A-Za-z0-9_-]+", name) for name in features), "feature names"
    )
    return (
        [[], ["--no-default-features"]]
        + [
            ["--no-default-features", "--features", name]
            for name in sorted(features)
            if name != "default"
        ]
        + [["--all-features"]]
    )


def invoke(argv, *, cwd=CORE, timeout=180, env=None):
    import selectors

    process = subprocess.Popen(
        argv,
        cwd=cwd,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        start_new_session=True,
        env=env,
    )
    selector = selectors.DefaultSelector()
    buffers = {"stdout": bytearray(), "stderr": bytearray()}
    truncated = {"stdout": False, "stderr": False}
    for name in buffers:
        stream = getattr(process, name)
        os.set_blocking(stream.fileno(), False)
        selector.register(stream, selectors.EVENT_READ, name)
    deadline = time.monotonic() + timeout
    termination = "exited"
    try:
        while selector.get_map():
            if time.monotonic() >= deadline:
                termination = "timed-out"
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                break
            for key, _ in selector.select(
                min(0.1, max(0, deadline - time.monotonic()))
            ):
                raw = os.read(key.fileobj.fileno(), 65_536)
                if not raw:
                    selector.unregister(key.fileobj)
                    continue
                name = key.data
                available = MAX_BYTES - len(buffers[name])
                buffers[name].extend(raw[:available])
                if len(raw) > available:
                    truncated[name] = True
                    termination = "output-limit"
                    try:
                        os.killpg(process.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    break
            if termination != "exited":
                break
        try:
            code = process.wait(timeout=max(0.1, deadline - time.monotonic()))
        except subprocess.TimeoutExpired:
            termination = "timed-out"
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            code = process.wait()
    finally:
        selector.close()
        process.stdout.close()
        process.stderr.close()
    stdout, stderr = bytes(buffers["stdout"]), bytes(buffers["stderr"])
    return {
        "command": list(map(str, argv)),
        "exit_code": code,
        "termination": termination,
        "stdout": stdout.decode("utf8", errors="replace"),
        "stderr": stderr.decode("utf8", errors="replace"),
        "stdout_sha256": sha(stdout),
        "stderr_sha256": sha(stderr),
        "stdout_truncated": truncated["stdout"],
        "stderr_truncated": truncated["stderr"],
    }


def compiler_environment(preflight):
    # Preserve only required operator configuration; never forward credential variables.
    environment = {
        name: os.environ[name]
        for name in (
            "PATH",
            "HOME",
            "CARGO_HOME",
            "RUSTUP_HOME",
            "TMPDIR",
            "LANG",
            "LC_ALL",
        )
        if name in os.environ
    }
    rustc = preflight["tools"]["rustc"]["path"]
    environment["RUSTC"] = rustc
    environment["RUSTDOC"] = preflight["tools"]["rustdoc"]["path"]
    environment["PATH"] = (
        str(Path(rustc).parent) + os.pathsep + environment.get("PATH", "")
    )
    return environment


def successful(argv, *, record_context=None, **kwargs):
    result = invoke(argv, **kwargs)
    if record_context is not None:
        result.update(record_context)
    if result["exit_code"] != 0 or result["termination"] != "exited":
        raise PolicyError(f"command failed: {argv}: {result['stderr'][:1000]}", result)
    return result


def tool_identity(name, path, version=None, *, cwd=CORE):
    invoked = Path(os.path.abspath(path))
    resolved = invoked.resolve(strict=True)
    require(resolved.is_file(), "regular tool executable required")
    digest = file_digest(resolved)
    probe = successful([str(invoked), "--version"], cwd=cwd, timeout=10)
    reported = probe["stdout"] + probe["stderr"]
    if version is not None:
        versions = re.findall(r"(?<![0-9.])([0-9]+\.[0-9]+\.[0-9]+)(?![0-9.])", reported)
        require(versions and versions[0] == version, f"exact {name} version drift: required {version}")
    require(invoked.resolve(strict=True) == resolved and file_digest(resolved) == digest,
            "tool drift during version probe")
    return {
        "path": str(invoked), "resolved_path": str(resolved),
        "version": version if version is not None else reported.strip(),
        "sha256": digest, "probe": probe,
    }


def check_tool_inventory(tools):
    require(
        all(Path(info["path"]).resolve(strict=True) == Path(info["resolved_path"])
            and file_digest(info["resolved_path"]) == info["sha256"]
            for info in tools.values()),
        "tool drift during CI",
    )


def check_build_environment(root, policy):
    try:
        require_unconfigured_environment(root, policy["toolchain_contract"])
    except EvidenceError as error:
        raise PolicyError(str(error)) from error
    for relative in ("vm/.cargo", "vm/rust-toolchain.toml", "vm/rust-toolchain"):
        path = Path(root) / relative
        require(not path.exists() and not path.is_symlink(), "VM build configuration override forbidden")


def check_lockfile(crate_root):
    """A committed-shape lockfile: present, regular and not a symlink."""
    lock = Path(crate_root) / "Cargo.lock"
    require(lock.is_file() and not lock.is_symlink(), "regular crate lockfile required")


def check_manifest_pins(manifest, policy):
    package = manifest.get("package")
    require(
        isinstance(package, dict)
        and package.get("rust-version") == policy["minimum_toolchain"]
        and package.get("publish") is False,
        "minimum version/private manifest drift",
    )


def check_toolchain_file(toolchain, policy):
    """The toolchain file selects the exact declared version, never a floating channel."""
    require(
        toolchain
        == {
            "toolchain": {
                "channel": policy["minimum_toolchain"],
                "profile": "minimal",
                "components": ["rustfmt", "clippy"],
            }
        },
        "exact toolchain file required",
    )


def check_vacuous(text, name):
    require(not lint_text(text), f"obvious vacuous assertion: {name}")


def source_ids(directory, kind):
    """Cargo's automatic target sources of one kind: `NAME.rs` and `NAME/main.rs`."""
    directory = Path(directory)
    found = {}
    if directory.is_dir():
        for path in sorted(directory.glob("*.rs")):
            found.setdefault(path.stem, []).append(path)
        for path in sorted(directory.glob("*/main.rs")):
            found.setdefault(path.parent.name, []).append(path)
    return found


def reachability_accounting(crate_root, targets):
    """Account for every test/bench/example source against the declared Cargo targets.

    A source is reachable only when a Cargo target of that kind names it. The
    result lists unreachable (orphan) sources, declared targets whose source is not
    a conventional one, IDs that two sources claim (a failing test
    shadowed by a second file of the same ID) and the target counts. Violations
    are not raised here; `check_reachability` rejects them.
    """
    crate_root = Path(crate_root).resolve()
    report = {}
    for kind, directory in (("test", "tests"), ("bench", "benches"), ("example", "examples")):
        declared = {
            Path(t["src_path"]).resolve(): t["name"] for t in targets if t["kind"] == [kind]
        }
        sources = source_ids(crate_root / directory, kind)
        files = {path.resolve() for paths in sources.values() for path in paths}
        report[kind] = {
            "sources": len(files),
            "targets": len(declared),
            "orphans": sorted(str(p.relative_to(crate_root)) for p in files - declared.keys()),
            "foreign_targets": sorted(
                name for path, name in declared.items() if path not in files
            ),
            "shadowed_ids": sorted(
                name for name, paths in sources.items() if len(paths) > 1
            ),
        }
    return report


def check_reachability(report):
    tests = report["test"]
    require(tests["targets"] > 0 and tests["sources"] > 0, "no reachable integration test target")
    for kind, entry in report.items():
        require(not entry["orphans"], f"orphan {kind} source without a Cargo target: {entry['orphans'][:3]}")
        require(
            not entry["shadowed_ids"],
            f"{kind} ID claimed by two sources, one would be shadowed: {entry['shadowed_ids'][:3]}",
        )
        require(
            not entry["foreign_targets"],
            f"declared {kind} target outside the conventional source layout: {entry['foreign_targets'][:3]}",
        )
    return report


def inspect(root=CORE, policy=None):
    root = Path(root).resolve()
    policy = validate_policy(policy or read_workflow(root / "ci/policy.json"))
    check_build_environment(root, policy)
    check_repository_layouts(policy, root / "ci/workflows")
    workflows = root / ".github/workflows"
    require(not workflows.is_symlink(), "workflow directory symlink forbidden")
    if workflows.exists():
        for path in workflows.iterdir():
            require(
                path.is_file()
                and not path.is_symlink()
                and path.name in {"correctness.yml", *PUBLIC_WORKFLOWS},
                "unreviewed active workflow forbidden",
            )
            workflow = read_workflow(path)
            if path.name == "correctness.yml":
                validate_workflow(workflow, policy)
            else:
                # The public repository workflows run the checks a hosted runner can run (no external
                # toolchain, GPU or browser). They obey every workflow rule but are not the exact template.
                violations = workflow_violations(workflow, policy)
                require(not violations, f"{path.name} policy violations: " + "; ".join(violations))
    for relative in CRATES.values():
        crate_root = (root / relative).parent
        check_lockfile(crate_root)
        manifest = tomllib.loads(read_bounded(root / relative).decode("utf8"))
        check_manifest_pins(manifest, policy)
    check_toolchain_file(
        tomllib.loads(read_bounded(root / "rust-toolchain.toml").decode("utf8")), policy
    )
    tools = {}
    for name, version in policy["tools"].items():
        program = "python3" if name == "python" else name
        path = shutil.which(program)
        require(path is not None, f"missing provisioned tool {name}")
        path = str(Path(os.path.abspath(path)))
        result = successful([path, "--version"], cwd=root, timeout=10)
        reported = result["stdout"] + result["stderr"]
        found = re.findall(r"(?<![0-9.])([0-9]+\.[0-9]+\.[0-9]+)(?![0-9.])", reported)
        require(
            found and found[0] == version,
            f"exact {name} version drift: required {version}",
        )
        if name in {"rustc", "cargo", "rustdoc"}:
            selected = successful(
                ["rustup", "which", "--toolchain", version, name], cwd=root, timeout=10
            )
            resolved = Path(selected["stdout"].strip()).resolve()
            require(
                resolved.is_absolute() and resolved.is_file(),
                "Rust toolchain executable required",
            )
            invoked = resolved
        else:
            invoked = Path(path)
        tools[name] = tool_identity(name, invoked, version, cwd=root)
    for name in ("cargo-clippy", "clippy-driver", "rustfmt"):
        selected = successful(
            ["rustup", "which", "--toolchain", policy["minimum_toolchain"], name],
            cwd=root, timeout=10,
        )
        resolved = Path(selected["stdout"].strip()).resolve()
        require(resolved.is_file() and resolved.parent == Path(tools["rustc"]["path"]).parent,
                "matching provisioned Rust component executable required")
        tools[name] = tool_identity(name, resolved, cwd=root)
    crates = {}
    for crate, relative in CRATES.items():
        metadata = successful(
            cargo_command(root, tools["cargo"]["path"], crate, "metadata"),
            cwd=root, env=compiler_environment({"tools": tools}),
        )
        data = json.loads(metadata["stdout"])
        packages = [p for p in data["packages"] if Path(p["manifest_path"]) == root / relative]
        require(len(packages) == 1, "metadata must identify exactly the admitted crate")
        package = packages[0]
        targets = package["targets"]
        for target in targets:
            path = Path(target["src_path"])
            require(path.is_file() and not path.is_symlink()
                    and path.resolve().is_relative_to((root / relative).parent),
                    "missing or external crate target source")
        reachability = check_reachability(
            reachability_accounting((root / relative).parent, targets)
        )
        files = set((root / relative).parent.joinpath("tests").glob("*.rs"))
        for path in files:
            check_vacuous(read_bounded(path).decode("utf8"), path.name)
        if crate == "vm":
            require({"source", "mutations"} <= package["features"].keys(), "required VM features missing")
            require(VM_REQUIRED_SUITES <= {t["name"] for t in targets if t["kind"] == ["test"] and t["test"]},
                    "required VM test target missing or disabled")
        lock = (root / relative).parent / "Cargo.lock"
        tracked = invoke(["git", "ls-files", "--error-unmatch", str(lock)], cwd=root, timeout=10)
        crates[crate] = {
            "manifest_path": str(root / relative), "package_id": package["id"],
            "cargo_targets": targets,
            "reachability": reachability,
            "feature_matrix": feature_matrix(package) if crate == "compiler" else VM_CONFIGS,
            "metadata": metadata, "lockfile_sha256": sha(read_bounded(lock)),
            "lockfile_tracked": tracked["exit_code"] == 0,
        }
    return {
        "kind": "khan-local-ci-preflight",
        "tools": tools,
        "policy_sha256": sha(read_bounded(root / "ci/policy.json")),
        "lockfile_sha256": crates["compiler"]["lockfile_sha256"],
        "lockfile_tracked": crates["compiler"]["lockfile_tracked"],
        "cargo_targets": crates["compiler"]["cargo_targets"],
        "feature_matrix": crates["compiler"]["feature_matrix"],
        "crates": crates,
        "publication_authorized": False,
        "remote_qualification": "not-performed",
        "qualification": "not-evaluated",
    }


def file_digest(path):
    result = hashlib.sha256()
    with Path(path).open("rb") as stream:
        while raw := stream.read(1_048_576):
            result.update(raw)
    return result.hexdigest()


def source_inventory(root):
    root = Path(root)
    paths = {
        root / name for name in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"]
    }
    for directory in [
        "src",
        "runtime",
        "tests",
        "tools",
        "ci",
        "evidence",
        "web",
        "examples",
        "conformance",
        "editors",
        "benchmarks/cases",
        ".github/workflows",
    ]:
        paths.update(
            p
            for p in (root / directory).rglob("*")
            if p.is_file() and not {"target", "__pycache__", ".cache", "node_modules"}.intersection(p.relative_to(root).parts)
        )
    vm = root / "vm"
    paths.update(vm / name for name in ("Cargo.toml", "Cargo.lock", "src/lib.rs"))
    source_suffixes = {
        ".rs", ".py", ".json", ".toml", ".lock", ".md", ".js", ".mjs",
        ".cjs", ".ts", ".sh", ".html", ".css", ".kh", ".wat", ".txt",
        ".yml", ".yaml", ".c", ".h",
    }
    for directory in ("src", "tests", "schema", "generated", "examples", "tools", "scripts", "web", "wasm"):
        paths.update(
            p for p in (vm / directory).rglob("*")
            if p.is_file() and p.suffix in source_suffixes
            and not {"target", "__pycache__", ".cache", "node_modules"}.intersection(p.relative_to(vm).parts)
        )
    if vm.is_dir():
        paths.update(p for p in vm.iterdir() if p.is_file() and p.suffix in source_suffixes)
    paths.update(
        p for p in root.iterdir() if p.is_file() and p.suffix in {".rs", ".c", ".h"}
    )
    require(len(paths) <= 4096, "CI source inventory count limit")
    result = []
    for p in sorted(paths):
        require(
            not p.is_symlink() and p.resolve().is_relative_to(root.resolve()),
            "source symlink escape forbidden",
        )
        result.append(
            {"path": str(p.relative_to(root)), "sha256": sha(read_bounded(p))}
        )
    return result


def target_identity(target):
    return (tuple(target["kind"]), target["name"])


def check_source_inventory(root, recorded):
    require(source_inventory(root) == recorded, "source drift during CI")


def nonapplicable_suite(crate, config, target):
    return (
        crate == "vm" and config == "cpu-only"
        and target["kind"] == ["test"] and target["name"] in VM_GATED_SUITES
    )


def run_test_artifacts(root, preflight, crate, config, build, environment, report):
    """Match actual Cargo artifacts to every applicable metadata harness before execution."""
    require(crate in CRATES, "unreviewed Cargo crate")
    require(config in VM_CONFIGS if crate == "vm" else type(config) is int and config == 0,
            "unreviewed test configuration")
    target_dir = isolated_target_directory(root, crate)
    info = preflight["crates"][crate]
    enabled = set() if crate == "vm" and config == "cpu-only" else {"source", "mutations"}
    expected = {}
    for target in info["cargo_targets"]:
        if not target["test"] or target["kind"] == ["custom-build"]:
            continue
        identity = target_identity(target)
        required = set(target.get("required-features", []))
        if crate == "vm" and not required <= enabled:
            gate = VM_GATED_SUITES.get(target["name"]) if target["kind"] == ["test"] else None
            if target["kind"] == ["bin"] and target["name"] == "common-vm":
                gate = "source"
            require(config == "cpu-only" and gate is not None and required == {gate},
                    "unreviewed feature-gated VM target")
            report["target_counts"].append({
                "crate": crate, "config": config, "target": target["name"],
                "kind": target["kind"], "discovered": 0, "executed": 0,
                "passed": 0, "ignored": 0, "skipped": "required-features-disabled",
            })
            continue
        require(identity not in expected, "duplicate metadata test target")
        expected[identity] = target
    require(expected, "no required Cargo test targets")
    artifacts = {}
    for line in build["stdout"].splitlines():
        item = json.loads(line)
        if item.get("reason") != "compiler-artifact" or not item["profile"]["test"] or not item.get("executable"):
            continue
        require(item["package_id"] == info["package_id"], "test artifact from wrong crate")
        identity = target_identity(item["target"])
        require(identity in expected and identity not in artifacts, "unexpected or duplicate Cargo test artifact")
        require(Path(item["target"]["src_path"]).resolve() == Path(expected[identity]["src_path"]).resolve(),
                "Cargo test artifact source drift")
        artifacts[identity] = item
    require(artifacts.keys() == expected.keys(), "missing required Cargo test artifact")
    for identity, item in artifacts.items():
        binary = Path(item["executable"])
        require(binary.is_file() and not binary.is_symlink() and binary.resolve().is_relative_to(target_dir),
                "test executable outside isolated crate target directory")
        binary_hash = file_digest(binary)
        discovery = successful([str(binary), "--list"], cwd=root, env=environment,
                               record_context={"crate": crate, "config": config, "phase": "discovery"})
        report["commands"].append(discovery)
        names = parse_discovery(discovery["stdout"], nonapplicable=nonapplicable_suite(crate, config, item["target"]))
        count = {
            "crate": crate, "config": config, "target": item["target"]["name"],
            "kind": item["target"]["kind"], "binary_sha256": binary_hash,
            "discovered": len(names), "executed": 0, "passed": 0, "ignored": 0,
            "skipped": None,
        }
        report["target_counts"].append(count)
        if not names:
            count["skipped"] = "feature-disabled-empty-harness"
        else:
            execution = successful([str(binary), "--nocapture"], cwd=root, env=environment,
                                   record_context={"crate": crate, "config": config, "phase": "execution"})
            report["commands"].append(execution)
            summaries = re.findall(
                r"test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out;",
                execution["stdout"],
            )
            require(len(summaries) == 1, "one actual test framework summary required")
            passed, failed, ignored, measured, filtered = map(int, summaries[0])
            require(passed + ignored == len(names) and not (failed or measured or filtered),
                    "test discovery/execution counts disagree")
            count.update(executed=passed, passed=passed, ignored=ignored)
            require(crate != "vm" or nonapplicable_suite(crate, config, item["target"]) or passed > 0,
                    "applicable VM suite must execute at least one passing test")
        require(file_digest(binary) == binary_hash, "test executable changed during discovery/execution")


def run(destination):
    destination = Path(destination)
    destination.mkdir(parents=True, exist_ok=False)
    report = {
        "kind": "khan-local-ci-run",
        "publication_authorized": False,
        "qualification": "not-evaluated",
        "remote_qualification": "not-performed",
        "target_counts": [],
        "commands": [],
        "status": "failed",
    }
    try:
        preflight = inspect()
        report["preflight"] = preflight
        report["source_inventory"] = source_inventory(CORE)
        cargo = preflight["tools"]["cargo"]["path"]
        child_environment = compiler_environment(preflight)
        report["compiler_environment"] = child_environment
        inventory = {(CORE / item["path"]).resolve() for item in report["source_inventory"]}
        for crate, info in preflight["crates"].items():
            for target in info["cargo_targets"]:
                require(Path(target["src_path"]).resolve() in inventory, "unrecorded Cargo target source")
            environment = dict(child_environment, CARGO_TARGET_DIR=str(isolated_target_directory(CORE, crate)))
            report.setdefault("crate_environments", {})[crate] = environment

            def execute_cargo(operation, config=None):
                result = successful(
                    cargo_command(CORE, cargo, crate, operation, config),
                    cwd=CORE, env=environment,
                    record_context={"crate": crate, "config": config, "phase": operation},
                )
                report["commands"].append(result)
                return result

            execute_cargo("fmt")
            configs = range(len(info["feature_matrix"])) if crate == "compiler" else VM_CONFIGS
            for config in configs:
                execute_cargo("check", config)
            test_configs = [0] if crate == "compiler" else VM_CONFIGS
            for config in test_configs:
                execute_cargo("clippy", config)
                build = execute_cargo("test-build", config)
                run_test_artifacts(CORE, preflight, crate, config, build, environment, report)
                execute_cargo("doc", config)
            lock = Path(info["manifest_path"]).parent / "Cargo.lock"
            require(info["lockfile_sha256"] == sha(read_bounded(lock)), "lockfile drift during CI")
        check_tool_inventory(preflight["tools"])
        check_source_inventory(CORE, report["source_inventory"])
        check_build_environment(CORE, read_workflow(CORE / "ci/policy.json"))
        report["status"] = "passed"
    except (PolicyError, OSError, ValueError, subprocess.SubprocessError) as error:
        report["error"] = str(error)
        if getattr(error, "result", None) is not None:
            report["failed_command"] = error.result
    finally:
        (destination / "run.json").write_text(json.dumps(report, indent=2) + "\n")
    require(report["status"] == "passed", report.get("error", "CI failed"))
    return report


def layout_report(root=CORE, *, require_repo_map=False):
    """Admit every layout workflow; cross-check the repository map when present.

    The report never claims qualification: publication and remote execution
    stay explicitly unperformed. A standalone checkout has no repository map;
    that is reported as not checked, and `layouts` fails closed without it.
    """
    root = Path(root).resolve()
    policy = validate_policy(read_workflow(root / "ci/policy.json"))
    map_path = root.parent / "infrastructure/repo-map.json"
    integrated = root.name == "khan" and map_path.is_file() and not map_path.is_symlink()
    require(
        integrated or not require_repo_map,
        "integrated workspace repository map required: infrastructure/repo-map.json",
    )
    result = check_repository_layouts(
        policy,
        root / "ci/workflows",
        read_workflow(map_path) if integrated else None,
        root.parent if integrated else None,
    )
    return {
        "policy": "passed",
        "repositories": sorted(result["workflows"]),
        "repository_map": result["repository_map"],
        "publication_authorized": False,
        "qualification": "not-evaluated",
        "remote_qualification": policy["remote_qualification"],
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["inspect", "run", "layouts", "report", "rules"])
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    try:
        if args.command == "run":
            require(args.out is not None, "run requires a new output directory")
            result = run(args.out)
            print(
                json.dumps(
                    {
                        "status": result["status"],
                        "targets": result["target_counts"],
                        "qualification": "not-evaluated",
                    }
                )
            )
        elif args.command == "layouts":
            print(json.dumps(layout_report(require_repo_map=True), indent=2))
        elif args.command == "report":
            print(json.dumps(layout_report(), indent=2))
        elif args.command == "rules":
            print(json.dumps(policy_rules_report(), indent=2))
        else:
            print(json.dumps(inspect(), indent=2))
    except (PolicyError, EvidenceError, OSError, ValueError) as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
