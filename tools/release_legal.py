#!/usr/bin/env python3
"""Pinned license bytes, third-party notices and a validated CycloneDX SBOM for release packaging (P007-T05, P016-T03).

    release_legal.py generate [--llvm-archive PATH]   rebuild dependencies/license-bundle-v1.json and licenses/ (maintainer step)
    release_legal.py refresh                          update the crate and Rust toolchain components in place after a Cargo.lock or toolchain change
    release_legal.py check [--commit C]               verify the committed bundle against Cargo.lock, the inventory and the pinned sources
    release_legal.py validate-sbom FILE [--bundle FILE]

The bundle lists every component the release redistributes (statically linked crates and the Rust standard library
in the binaries; vendored third-party files in the source archive) and the toolchain components that build it.
Each shipped component resolves to exact license/notice bytes stored content-addressed under
dependencies/licenses/<sha256>.txt. Packaging fails when a shipped component has no text, when the bytes do
not contain the license they are declared to provide, or when the declared SPDX expression is not satisfied.

This is an inventory of observed licenses and bytes, not legal clearance: counsel review, the copyright holder and
any redistribution decision stay external (B-LEGAL, C-PUBLICATION). The SBOM is validated against the CycloneDX 1.5
JSON schema by a validator whose installed files are checked against a pinned digest record.
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import html
import importlib.metadata as importlib_metadata
import json
import os
import re
import subprocess
import tarfile
import tomllib
import uuid
from pathlib import Path
from typing import Callable

ROOT = Path(__file__).resolve().parents[1]
WORKSPACE = ROOT.parent  # integrated workspace holding the maintainer-only inputs (planning facts, design license texts)
BUNDLE_PATH = "dependencies/license-bundle-v1.json"
TEXT_DIR = "dependencies/licenses"
VALIDATOR_PIN_PATH = "dependencies/sbom-validator-pin-v1.json"
SHIPPED_IN = ("binaries", "source-archive")
SHA256 = re.compile(r"^[a-f0-9]{64}$")
TEXT_BEGIN = "<!-- khan-license-text-begin sha256={sha} size={size} -->"
TEXT_END = "<!-- khan-license-text-end sha256={sha} -->"
TEXT_BLOCK = re.compile(r"<!-- khan-license-text-begin sha256=([a-f0-9]{64}) size=(\d+) -->\n(.*?)\n<!-- khan-license-text-end sha256=\1 -->", re.S)
LICENSE_FILE = re.compile(r"^(licen[sc]e|copying|unlicense|notice)", re.I)

# Substrings (after HTML unescape, lowercasing and whitespace folding) that every real copy of the license contains.
SENTINELS = {
    "Apache-2.0": ["apache license", "version 2.0, january 2004", "terms and conditions for use, reproduction, and distribution"],
    "MIT": ["permission is hereby granted, free of charge, to any person obtaining a copy", 'the software is provided "as is"'],
    "LLVM-exception": ["llvm exceptions to the apache 2.0 license"],
    "Unlicense": ["this is free and unencumbered software released into the public domain"],
    "Unicode-3.0": ["unicode license v3"],
    "CC-BY-4.0": ["attribution 4.0 international", "creative commons"],
    "BSD-2-Clause": ["redistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions are met"],
    "Zlib": ["this software is provided 'as-is', without any express or implied warranty", "altered source versions must be plainly marked as such"],
}


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def canonical_json(value) -> bytes:
    return (json.dumps(value, indent=1, sort_keys=True, ensure_ascii=False) + "\n").encode("utf-8")


def classify(data: bytes) -> set[str]:
    """SPDX identifiers whose license text is actually present in `data`."""
    text = " ".join(html.unescape(data.decode("utf-8")).lower().split())
    return {spdx for spdx, needles in SENTINELS.items() if all(needle in text for needle in needles)}


# ---------------------------------------------------------------- SPDX expressions

def parse_spdx(expression: str):
    """`('or'|'and', [..])` or `('id', id, exception|None)`; ValueError on anything outside the SPDX operator subset."""
    tokens = re.findall(r"\(|\)|[^\s()]+", expression)
    position = 0

    def peek():
        return tokens[position] if position < len(tokens) else None

    def take():
        nonlocal position
        token = peek()
        if token is None:
            raise ValueError(f"unexpected end of SPDX expression {expression!r}")
        position += 1
        return token

    def atom():
        token = take()
        if token == "(":
            inner = or_expression()
            if take() != ")":
                raise ValueError(f"unbalanced parentheses in {expression!r}")
            return inner
        if token in (")", "AND", "OR", "WITH"):
            raise ValueError(f"unexpected {token!r} in {expression!r}")
        exception = take() if peek() == "WITH" and take() == "WITH" else None
        return ("id", token, exception)

    def and_expression():
        items = [atom()]
        while peek() == "AND":
            take()
            items.append(atom())
        return items[0] if len(items) == 1 else ("and", items)

    def or_expression():
        items = [and_expression()]
        while peek() == "OR":
            take()
            items.append(and_expression())
        return items[0] if len(items) == 1 else ("or", items)

    result = or_expression()
    if position != len(tokens):
        raise ValueError(f"trailing tokens in SPDX expression {expression!r}")
    return result


def spdx_satisfied(node, available: set[str]) -> bool:
    if node[0] == "or":
        return any(spdx_satisfied(item, available) for item in node[1])
    if node[0] == "and":
        return all(spdx_satisfied(item, available) for item in node[1])
    return node[1] in available and (node[2] is None or node[2] in available)


def spdx_identifiers(node) -> set[str]:
    if node[0] in ("or", "and"):
        return set().union(*(spdx_identifiers(item) for item in node[1]))
    return {node[1]} | ({node[2]} if node[2] else set())


# ---------------------------------------------------------------- bundle verification

def check_bundle(bundle: dict, *, read_text: Callable[[str], bytes | None], read_source: Callable[[str], bytes | None] | None = None,
                 lock: dict | None = None, inventory: dict | None = None, rustc_version: str | None = None) -> list[str]:
    """Every problem that must block packaging. `read_text(sha256)` returns the stored bytes or None;
    `read_source(path)` returns a committed source file's bytes; `lock`/`inventory` enable the Cargo coverage checks."""
    problems: list[str] = []
    if bundle.get("kind") != "khan-license-bundle" or bundle.get("schema_version") != 1:
        return ["bundle is not a khan-license-bundle schema 1"]
    components = bundle.get("components")
    if not isinstance(components, list) or not components:
        return ["bundle has no components"]
    ids = [c.get("id") for c in components]
    if len(set(ids)) != len(ids):
        problems.append("duplicate component id in the bundle")
    by_id = {c["id"]: c for c in components if isinstance(c.get("id"), str)}
    for required in ("pkg:generic/khan@0.1.0-experimental", "pkg:generic/khan-docs@0.1.0-experimental"):
        if required not in by_id:
            problems.append(f"required component {required} is missing")
    if rustc_version is not None and bundle.get("toolchain", {}).get("rustc") != rustc_version:
        problems.append(f"bundle pins {bundle.get('toolchain', {}).get('rustc')!r} but the build toolchain is {rustc_version!r}")
    for component in components:
        label = component.get("id", "?")
        shipped = component.get("shipped_in")
        if not isinstance(shipped, list) or any(s not in SHIPPED_IN for s in shipped):
            problems.append(f"{label}: shipped_in must be a list of {list(SHIPPED_IN)}")
            continue
        try:
            expression = parse_spdx(component["spdx"])
        except (KeyError, ValueError, TypeError) as error:
            problems.append(f"{label}: invalid SPDX expression ({error})")
            continue
        provided: set[str] = set()
        texts = component.get("texts") or []
        if shipped and not texts:
            problems.append(f"{label}: shipped component has no license/notice bytes")
        for text in texts:
            problems += _check_text(label, text, read_text, read_source, provided)
        if shipped and not spdx_satisfied(expression, provided):
            problems.append(f"{label}: SPDX expression {component['spdx']!r} is not satisfied by the bundled texts (provide {sorted(provided)})")
    if lock is not None:
        problems += _check_lock(bundle, by_id, lock, inventory or {})
    return problems


def _check_text(label: str, text: dict, read_text, read_source, provided: set[str]) -> list[str]:
    problems = []
    sha = text.get("sha256")
    if not isinstance(sha, str) or not SHA256.match(sha):
        return [f"{label}: text {text.get('name')!r} has no valid sha256"]
    data = read_text(sha)
    if data is None:
        return [f"{label}: license bytes {sha} ({text.get('name')}) are not bundled"]
    if sha256_hex(data) != sha:
        return [f"{label}: license bytes for {text.get('name')} do not hash to {sha}"]
    try:
        present = classify(data)
    except UnicodeDecodeError:
        return [f"{label}: {text.get('name')} is not UTF-8"]
    claimed = set(text.get("provides") or [])
    if not claimed <= present:
        problems.append(f"{label}: {text.get('name')} is declared to provide {sorted(claimed - present)} but its bytes do not contain that license")
    provided |= claimed & present
    source = text.get("source")
    if source is not None:
        if read_source is None:
            return problems
        committed = read_source(source["path"])
        if committed is None:
            problems.append(f"{label}: pinned source {source['path']} is missing")
        elif source["match"] == "exact" and committed != data:
            problems.append(f"{label}: {source['path']} no longer equals the pinned {text.get('name')} bytes")
        elif source["match"] == "contained" and data not in committed:
            problems.append(f"{label}: the pinned notice is no longer contained in {source['path']}")
    return problems


def _check_lock(bundle: dict, by_id: dict, lock: dict, inventory: dict) -> list[str]:
    problems = []
    seen = set()
    for package in lock["package"]:
        if package["name"] == "khan":
            continue
        key = f"{package['name']}@{package['version']}"
        ident = f"pkg:cargo/{key}"
        seen.add(ident)
        component = by_id.get(ident)
        if component is None:
            problems.append(f"{ident}: locked crate has no bundle component")
            continue
        if component.get("origin", {}).get("registry_checksum") != package.get("checksum"):
            problems.append(f"{ident}: bundle checksum differs from Cargo.lock")
        declared = inventory.get(key)
        if declared is None:
            problems.append(f"{ident}: crate is absent from the dependency inventory")
        elif component.get("spdx") != declared:
            problems.append(f"{ident}: bundle SPDX {component.get('spdx')!r} differs from the inventory {declared!r}")
    for ident, component in by_id.items():
        if ident.startswith("pkg:cargo/") and ident not in seen:
            problems.append(f"{ident}: bundle crate is not in Cargo.lock")
    return problems


# ---------------------------------------------------------------- notices

def render_notices(bundle: dict, read_text: Callable[[str], bytes]) -> bytes:
    """Deterministic third-party notices: an inventory table followed by every distinct license text, byte-exact."""
    components = sorted(bundle["components"], key=lambda c: (not c["shipped_in"], c["id"]))
    lines = ["# Third-party notices (private candidate)", "",
             "Exact license and notice texts for every component this release redistributes, plus an inventory of the toolchain that builds it.",
             "Observed locally by tooling; this is not legal clearance, was not reviewed by counsel, and names no copyright holder for Khan itself (owner decision pending).",
             "Components marked `build tool` are not redistributed; their entries are an inventory only.", "",
             "## Components", "", "| component | version | SPDX | distributed in | text sha256 |", "|---|---|---|---|---|"]
    for component in components:
        where = ", ".join(component["shipped_in"]) or "build tool"
        shas = ", ".join(f"{t['name']}={t['sha256'][:12]}" for t in component.get("texts", [])) or "none"
        lines.append(f"| {component['name']} | {component['version']} | {component['spdx']} | {where} | {shas} |")
    lines += ["", "## Statements", ""] + [f"- {statement}" for statement in bundle.get("statements", [])] + ["", "## License texts", ""]
    emitted: set[str] = set()
    for component in components:
        for text in component.get("texts", []):
            if text["sha256"] in emitted:
                continue
            emitted.add(text["sha256"])
            data = read_text(text["sha256"])
            owners = sorted(c["id"] for c in components if any(t["sha256"] == text["sha256"] for t in c.get("texts", [])))
            lines += [f"### {text['name']} (sha256 {text['sha256']})", "", "Used by: " + ", ".join(owners), "",
                      TEXT_BEGIN.format(sha=text["sha256"], size=len(data)), data.decode("utf-8"), TEXT_END.format(sha=text["sha256"]), ""]
    return ("\n".join(lines) + "\n").encode("utf-8")


def parse_notices(data: bytes) -> dict[str, bytes]:
    """The byte-exact texts embedded in a notices file, keyed by the sha256 they claim; a block whose bytes do not hash to its key is dropped."""
    found = {}
    for match in TEXT_BLOCK.finditer(data.decode("utf-8")):
        payload = match.group(3).encode("utf-8")
        if sha256_hex(payload) == match.group(1) and len(payload) == int(match.group(2)):
            found[match.group(1)] = payload
    return found


# ---------------------------------------------------------------- SBOM

CYCLONEDX_TYPES = {"cargo-crate": "library", "rust-std": "library", "own-code": "application", "documentation": "data", "vendored-source": "library",
                   "test-fixture": "file", "build-tool": "application"}


def component_purl(component: dict) -> str:
    return component["id"]


def build_sbom(bundle: dict, *, commit: str, created_at: str, bundle_sha256: str, notices_sha256: str, lock_sha256: str, edges: dict[str, list[str]]) -> dict:
    components = []
    for component in sorted(bundle["components"], key=lambda c: c["id"]):
        entry = {"type": CYCLONEDX_TYPES[component["kind"]], "bom-ref": component["id"], "name": component["name"], "version": component["version"], "purl": component["id"],
                 "scope": "required" if component["shipped_in"] else "excluded", "licenses": [{"expression": component["spdx"]}],
                 "properties": [{"name": "khan:shipped-in", "value": ",".join(component["shipped_in"]) or "none"},
                                *({"name": "khan:license-text-sha256", "value": f"{t['name']}={t['sha256']}"} for t in component.get("texts", []))]}
        checksum = component.get("origin", {}).get("registry_checksum")
        if checksum:
            entry["hashes"] = [{"alg": "SHA-256", "content": checksum}]
        components.append(entry)
    present = {c["bom-ref"] for c in components}
    dependencies = [{"ref": "pkg:generic/khan@0.1.0-experimental",
                     "dependsOn": sorted(c["bom-ref"] for c in components if c["scope"] == "required" and c["bom-ref"].startswith(("pkg:cargo/", "pkg:generic/rust-std")))}]
    for key, targets in sorted(edges.items()):
        ref = f"pkg:cargo/{key}"
        if ref in present:
            dependencies.append({"ref": ref, "dependsOn": sorted(f"pkg:cargo/{e}" for e in targets if f"pkg:cargo/{e}" in present)})
    return {"bomFormat": "CycloneDX", "specVersion": "1.5", "version": 1, "serialNumber": "urn:uuid:" + str(uuid.uuid5(uuid.NAMESPACE_URL, f"khan-sbom:{commit}")),
            "metadata": {"timestamp": created_at,
                         "tools": {"components": [{"type": "application", "name": "khan release tooling", "version": "release.py package"}]},
                         "component": {"type": "application", "bom-ref": "pkg:generic/khan@0.1.0-experimental", "name": "khan", "version": "0.1.0-experimental",
                                       "licenses": [{"expression": "Apache-2.0 WITH LLVM-exception"}]},
                         "properties": [{"name": "khan:commit", "value": commit}, {"name": "khan:license-bundle-sha256", "value": bundle_sha256},
                                        {"name": "khan:third-party-notices-sha256", "value": notices_sha256}, {"name": "khan:cargo-lock-sha256", "value": lock_sha256},
                                        {"name": "khan:scope", "value": "inventory of observed licenses and bytes; not legal clearance, not a vulnerability audit, no qualification claim"}]},
            "components": components, "dependencies": dependencies}


def load_validator_pin(path: Path | None = None) -> dict:
    return json.loads((path or ROOT / VALIDATOR_PIN_PATH).read_text())


def verify_validator_installation(pin: dict) -> list[str]:
    """The installed validator distributions must match the pinned versions and the pinned digest of their wheel RECORD,
    and every installed file must hash to its RECORD entry (which records the wheel's own file hashes)."""
    problems = []
    for entry in pin["distributions"]:
        try:
            dist = importlib_metadata.distribution(entry["name"])
        except importlib_metadata.PackageNotFoundError:
            problems.append(f"validator distribution {entry['name']} is not installed")
            continue
        if dist.version != entry["version"]:
            problems.append(f"{entry['name']} is {dist.version}, pinned {entry['version']}")
            continue
        record = next((f for f in dist.files or [] if f.name == "RECORD" and len(f.parts) == 2), None)
        if record is None or sha256_hex(Path(dist.locate_file(record)).read_bytes()) != entry["record_sha256"]:
            problems.append(f"{entry['name']} RECORD differs from the pinned digest")
            continue
        for file in dist.files:
            if file.hash is None or file.name == "RECORD" or "__pycache__" in file.parts:
                continue
            path = Path(dist.locate_file(file))
            digest = base64.urlsafe_b64encode(hashlib.sha256(path.read_bytes()).digest()).rstrip(b"=").decode()
            if file.hash.mode != "sha256" or file.hash.value != digest:
                problems.append(f"{entry['name']}: {file} differs from its RECORD hash")
                break
    return problems


def validate_sbom(text: str, *, bundle: dict | None = None, bundle_sha256: str | None = None, pin: dict | None = None) -> list[str]:
    """Schema validation by the pinned CycloneDX validator plus the cross-checks the schema cannot express."""
    pin = pin or load_validator_pin()
    problems = verify_validator_installation(pin)
    if problems:
        return problems
    from cyclonedx.schema import SchemaVersion
    from cyclonedx.validation.json import JsonStrictValidator
    error = JsonStrictValidator(SchemaVersion.V1_5).validate_str(text)
    if error is not None:
        return [f"CycloneDX 1.5 schema validation failed: {str(error).splitlines()[0]}"]
    document = json.loads(text)
    if document.get("specVersion") != "1.5":
        problems.append("SBOM specVersion must be 1.5")
    refs = [c["bom-ref"] for c in document["components"]]
    if len(set(refs)) != len(refs):
        problems.append("SBOM has duplicate bom-ref values")
    known = set(refs) | {document["metadata"]["component"]["bom-ref"]}
    for dependency in document.get("dependencies", []):
        for ref in [dependency["ref"], *dependency.get("dependsOn", [])]:
            if ref not in known:
                problems.append(f"SBOM dependency references unknown component {ref}")
    properties = {p["name"]: p["value"] for p in document["metadata"].get("properties", [])}
    if bundle is not None:
        expected = {c["id"]: c for c in bundle["components"]}
        if set(refs) != set(expected):
            problems.append(f"SBOM components differ from the license bundle (missing {sorted(set(expected) - set(refs))}, extra {sorted(set(refs) - set(expected))})")
        for component in document["components"]:
            wanted = expected.get(component["bom-ref"])
            if wanted is None:
                continue
            if component.get("licenses") != [{"expression": wanted["spdx"]}]:
                problems.append(f"{component['bom-ref']}: SBOM license differs from the bundle")
            if (component["scope"] == "required") != bool(wanted["shipped_in"]):
                problems.append(f"{component['bom-ref']}: SBOM scope disagrees with shipped_in")
            listed = sorted(p["value"] for p in component.get("properties", []) if p["name"] == "khan:license-text-sha256")
            if listed != sorted(f"{t['name']}={t['sha256']}" for t in wanted.get("texts", [])):
                problems.append(f"{component['bom-ref']}: SBOM license-text digests differ from the bundle")
    if bundle_sha256 is not None and properties.get("khan:license-bundle-sha256") != bundle_sha256:
        problems.append("SBOM does not name this license bundle's digest")
    return problems


# ---------------------------------------------------------------- generation (maintainer step)

def git_show(commit: str, path: str) -> bytes | None:
    result = subprocess.run(["git", "-C", str(ROOT), "show", f"{commit}:{path}"], capture_output=True)
    return result.stdout if result.returncode == 0 else None


def inventory_licenses(inventory: dict) -> dict[str, str]:
    return {f"{d['name']}@{d['version']}": d["license_declared"] for d in inventory["dependencies"]}


def inventory_edges(inventory: dict) -> dict[str, list[str]]:
    return {f"{d['name']}@{d['version']}": list(d["resolved_dependencies"]) for d in inventory["dependencies"]}


def store_text(data: bytes, destination: Path) -> str:
    sha = sha256_hex(data)
    destination.mkdir(parents=True, exist_ok=True)
    (destination / f"{sha}.txt").write_bytes(data)
    return sha


def linked_crates() -> set[str]:
    """Crates reachable from khan through normal dependency edges that are not proc-macro crates."""
    metadata = json.loads(subprocess.run(["cargo", "metadata", "--locked", "--offline", "--format-version", "1"], capture_output=True, check=True, cwd=ROOT).stdout)
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    start = metadata["resolve"]["root"]
    linked, queue = set(), [start]
    while queue:
        current = queue.pop()
        if current in linked:
            continue
        package = packages[current]
        if any("proc-macro" in t["kind"] for t in package["targets"]):
            continue
        linked.add(current)
        for dep in nodes[current]["deps"]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                queue.append(dep["pkg"])
    return {f"{packages[i]['name']}@{packages[i]['version']}" for i in linked}


def registry_crate(name: str, version: str) -> Path:
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    matches = sorted((home / "registry/cache").glob(f"*/{name}-{version}.crate"))
    if not matches:
        raise SystemExit(f"{name}-{version}.crate is not in the local cargo registry cache; cannot extract its license bytes")
    return matches[0]


def crate_texts(name: str, version: str, checksum: str, destination: Path) -> list[dict]:
    archive = registry_crate(name, version)
    if sha256_hex(archive.read_bytes()) != checksum:
        raise SystemExit(f"{archive} does not match the Cargo.lock checksum")
    texts = []
    with tarfile.open(archive) as tar:
        for member in sorted((m for m in tar.getmembers() if m.isfile() and m.name.count("/") == 1), key=lambda m: m.name):
            base = member.name.split("/", 1)[1]
            if not LICENSE_FILE.match(base):
                continue
            data = tar.extractfile(member).read()
            provided = classify(data)
            if provided:
                texts.append({"name": base, "sha256": store_text(data, destination), "provides": sorted(provided)})
    return texts


def toolchain_texts(destination: Path) -> tuple[str, list[dict]]:
    sysroot = Path(subprocess.run(["rustc", "--print", "sysroot"], capture_output=True, text=True, check=True).stdout.strip())
    version = subprocess.run(["rustc", "--version"], capture_output=True, text=True, check=True).stdout.strip()
    docs = sysroot / "share/doc/rust"
    wanted = {"COPYRIGHT-library.html": ["Zlib"], "licenses/Apache-2.0.txt": ["Apache-2.0"], "licenses/MIT.txt": ["MIT"],
              "licenses/Unicode-3.0.txt": ["Unicode-3.0"], "licenses/BSD-2-Clause.txt": ["BSD-2-Clause"]}
    texts = []
    for relative, provides in wanted.items():
        data = (docs / relative).read_bytes()
        texts.append({"name": relative.rsplit("/", 1)[-1], "sha256": store_text(data, destination), "provides": provides,
                      "origin": f"{version} sysroot share/doc/rust/{relative}"})
    return version, texts


def llvm_license(archive: Path, pins: dict, destination: Path) -> dict:
    if sha256_hex(archive.read_bytes()) != pins["upstream"]["source_archive_sha256"]:
        raise SystemExit("LLVM source archive does not match bootstrap/pins.json")
    with tarfile.open(archive, "r|xz") as tar:
        for member in tar:
            if member.name == "llvm-project-23.1.7.src/LICENSE.TXT":
                data = tar.extractfile(member).read()
                return {"name": "LICENSE.TXT", "sha256": store_text(data, destination), "provides": sorted(classify(data) & {"Apache-2.0", "LLVM-exception"}),
                        "origin": "llvm-project-23.1.7.src.tar.xz (sha256 from bootstrap/pins.json)"}
    raise SystemExit("LICENSE.TXT not found in the LLVM source archive")


def crate_components(lock: dict, licenses: dict[str, str], linked: set[str], destination: Path) -> list[dict]:
    components = []
    for package in lock["package"]:
        if package["name"] == "khan":
            continue
        key = f"{package['name']}@{package['version']}"
        components.append({"id": f"pkg:cargo/{key}", "name": package["name"], "version": package["version"], "kind": "cargo-crate", "spdx": licenses[key],
                           "shipped_in": ["binaries"] if key in linked else [], "origin": {"registry_checksum": package["checksum"]},
                           "texts": crate_texts(package["name"], package["version"], package["checksum"], destination),
                           "basis": "license files copied byte-for-byte from the crates.io archive whose sha256 equals the Cargo.lock checksum"
                                    + ("" if key in linked else "; build-time only (proc-macro or its helper), not linked into the binaries")})
    return components


def toolchain_components(rust_version: str, rust_texts: list[dict]) -> list[dict]:
    return [
        {"id": f"pkg:generic/rust-std@{rust_version.split()[1]}", "name": "rust-std", "version": rust_version.split()[1], "kind": "rust-std", "spdx": "(Apache-2.0 OR MIT) AND Unicode-3.0 AND BSD-2-Clause AND Zlib",
         "shipped_in": ["binaries"], "texts": rust_texts,
         "basis": f"statically linked standard library of {rust_version}; texts are the toolchain's own COPYRIGHT-library.html and licenses/ files. Its out-of-tree dependency list names further licenses (MPL-2.0 fortanix-sgx-abi, an LGPL option on r-efi) for targets other than x86_64 Linux; the expression covers the x86_64-unknown-linux-gnu build and counsel has not reviewed the applicability."},
        {"id": f"pkg:generic/rustc@{rust_version.split()[1]}", "name": "rustc", "version": rust_version.split()[1], "kind": "build-tool", "spdx": "Apache-2.0 OR MIT", "shipped_in": [],
         "texts": [t for t in rust_texts if t["name"] in ("Apache-2.0.txt", "MIT.txt")], "basis": "compiler and cargo that build the binaries; not redistributed"},
    ]


def generate(llvm_archive: Path) -> dict:
    destination = ROOT / TEXT_DIR
    if destination.exists():
        for stale in destination.glob("*.txt"):
            stale.unlink()
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    inventory = json.loads((ROOT / "dependencies/rust-inventory-v2.json").read_text())
    licenses, linked = inventory_licenses(inventory), linked_crates()
    pins = json.loads((ROOT / "bootstrap/pins.json").read_text())
    components = crate_components(lock, licenses, linked, destination)
    facts = json.loads((WORKSPACE / ".planning/implementation/license-facts.json").read_text())
    own = [{"name": name, "sha256": store_text((WORKSPACE / "repo-roots/design/LICENSES" / name).read_bytes(), destination), "provides": [spdx]}
           for name, spdx in (("Apache-2.0.txt", "Apache-2.0"), ("LLVM-exception.txt", "LLVM-exception"))]
    for text in own:
        if facts["texts"][text["name"]]["sha256"] != text["sha256"]:
            raise SystemExit(f"{text['name']} differs from the digest recorded in license-facts.json")
    docs_text = store_text((WORKSPACE / "repo-roots/design/LICENSES/CC-BY-4.0.txt").read_bytes(), destination)
    if facts["texts"]["CC-BY-4.0.txt"]["sha256"] != docs_text:
        raise SystemExit("CC-BY-4.0.txt differs from the digest recorded in license-facts.json")
    quick = (ROOT / "quickjs/LICENSE.quickjs").read_bytes()
    quick_manifest = json.loads((ROOT / "quickjs/manifest.json").read_text())["engine"]
    hip = (ROOT / "tests/fixtures/hip_driver.c").read_bytes().decode("utf-8")
    start = hip.index("/*\nCopyright")
    hip_notice = hip[start + 3:hip.index("\n*/", start)].encode("utf-8")
    rust_version, rust_texts = toolchain_texts(destination)
    llvm = llvm_license(llvm_archive, pins, destination)
    openssl = subprocess.run(["openssl", "version"], capture_output=True, text=True, check=True).stdout.strip()
    apache = next(t for t in own if t["name"] == "Apache-2.0.txt")
    components += [
        {"id": "pkg:generic/khan@0.1.0-experimental", "name": "khan", "version": "0.1.0-experimental", "kind": "own-code", "spdx": "Apache-2.0 WITH LLVM-exception",
         "shipped_in": ["binaries", "source-archive"], "texts": own,
         "basis": "project license decision in LICENSING_AND_GOVERNANCE; the copyright holder is not named (owner decision C-PUBLICATION). Covers the compiler, runtime, web, VM and editor integrations in the source archive."},
        {"id": "pkg:generic/khan-docs@0.1.0-experimental", "name": "khan-docs", "version": "0.1.0-experimental", "kind": "documentation", "spdx": "CC-BY-4.0",
         "shipped_in": ["source-archive"], "texts": [{"name": "CC-BY-4.0.txt", "sha256": docs_text, "provides": ["CC-BY-4.0"]}],
         "basis": "documentation under docs; license decision as recorded in license-facts.json"},
        {"id": f"pkg:generic/quickjs@{quick_manifest['version']}", "name": "quickjs", "version": quick_manifest["version"], "kind": "vendored-source", "spdx": quick_manifest["license"],
         "shipped_in": ["source-archive"], "origin": {"archive": f"quickjs/{quick_manifest['archive']}", "archive_sha256": quick_manifest["sha256"]},
         "texts": [{"name": "LICENSE.quickjs", "sha256": store_text(quick, destination), "provides": ["MIT"], "source": {"path": "quickjs/LICENSE.quickjs", "match": "exact"}}],
         "basis": "Bellard QuickJS source tarball vendored in the source archive (not linked into the compiler binaries); license text equals quickjs/LICENSE.quickjs"},
        {"id": "pkg:generic/amd-hip-driver-test-fixture@2023", "name": "amd-hip-driver-test-fixture", "version": "2023", "kind": "test-fixture", "spdx": "MIT",
         "shipped_in": ["source-archive"],
         "texts": [{"name": "hip_driver.c notice", "sha256": store_text(hip_notice, destination), "provides": ["MIT"], "source": {"path": "tests/fixtures/hip_driver.c", "match": "contained"}}],
         "basis": "test fixture whose header carries an AMD MIT notice; the notice bytes are taken from the file itself"},
        {"id": "pkg:generic/llvm-project@23.1.7", "name": "llvm-project", "version": "23.1.7", "kind": "build-tool", "spdx": "Apache-2.0 WITH LLVM-exception", "shipped_in": [],
         "origin": {"archive_sha256": pins["upstream"]["source_archive_sha256"], "commit": pins["upstream"]["commit"]}, "texts": [llvm],
         "basis": "LLVM/MLIR source pin used by the native and MLIR build tools; neither the source nor any LLVM library is part of this release"},
        {"id": "pkg:generic/openssl@" + openssl.split()[1], "name": "openssl", "version": openssl.split()[1], "kind": "build-tool", "spdx": "Apache-2.0", "shipped_in": [],
         "texts": [{"name": apache["name"], "sha256": apache["sha256"], "provides": ["Apache-2.0"]}],
         "basis": "command line used by release tooling to sign and verify manifests; not redistributed (OpenSSL 3 is Apache-2.0)"},
    ]
    components += toolchain_components(rust_version, rust_texts)
    components.sort(key=lambda c: c["id"])
    bundle = {"kind": "khan-license-bundle", "schema_version": 1,
              "statements": [
                  "Observed locally; not legal clearance and not reviewed by counsel (B-LEGAL stays external).",
                  "No copyright holder is named for Khan itself; the owner decision is pending (C-PUBLICATION).",
                  "The host C linker and glibc are used to link and run the binaries but are not redistributed.",
                  "vm and browser-compiler carry Cargo.lock files naming further crates; those crates are not vendored and are not part of the binaries.",
                  "Benchmark receipt wasm files were produced by third-party toolchains from project-authored sources; each is under 1 KiB and no third-party library bytes were identified in them (agent observation, not clearance).",
                  "License files are crates.io archive bytes verified against Cargo.lock checksums; nothing was normalized or rewritten."],
              "toolchain": {"rustc": rust_version, "cargo_lock_sha256": sha256_hex((ROOT / "Cargo.lock").read_bytes())},
              "components": components}
    problems = check_bundle(bundle, read_text=lambda sha: (destination / f"{sha}.txt").read_bytes() if (destination / f"{sha}.txt").exists() else None,
                            read_source=lambda path: (ROOT / path).read_bytes() if (ROOT / path).exists() else None, lock=lock,
                            inventory=inventory_licenses(inventory), rustc_version=rust_version)
    if problems:
        raise SystemExit("generated bundle is not valid:\n" + "\n".join(problems))
    (ROOT / BUNDLE_PATH).write_bytes(canonical_json(bundle))
    return bundle


def refresh() -> dict:
    """Update the cargo-crate, rust-std and rustc components of the committed bundle from Cargo.lock, the inventory, the local cargo
    registry cache and the active toolchain. Every other component keeps its pinned bytes; use `generate` for the full maintainer rebuild."""
    destination = ROOT / TEXT_DIR
    bundle = json.loads((ROOT / BUNDLE_PATH).read_text())
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    inventory = json.loads((ROOT / "dependencies/rust-inventory-v2.json").read_text())
    kept = [c for c in bundle["components"] if c["kind"] != "cargo-crate" and not c["id"].startswith(("pkg:generic/rust-std@", "pkg:generic/rustc@"))]
    rust_version, rust_texts = toolchain_texts(destination)
    components = kept + crate_components(lock, inventory_licenses(inventory), linked_crates(), destination) + toolchain_components(rust_version, rust_texts)
    components.sort(key=lambda c: c["id"])
    bundle["components"] = components
    bundle["toolchain"] = {"rustc": rust_version, "cargo_lock_sha256": sha256_hex((ROOT / "Cargo.lock").read_bytes())}
    problems = check_bundle(bundle, read_text=lambda sha: (destination / f"{sha}.txt").read_bytes() if (destination / f"{sha}.txt").exists() else None,
                            read_source=lambda path: (ROOT / path).read_bytes() if (ROOT / path).exists() else None, lock=lock,
                            inventory=inventory_licenses(inventory), rustc_version=rust_version)
    if problems:
        raise SystemExit("refreshed bundle is not valid:\n" + "\n".join(problems))
    referenced = {text["sha256"] for component in components for text in component["texts"]}
    for stale in destination.glob("*.txt"):
        if stale.stem not in referenced:
            stale.unlink()
    (ROOT / BUNDLE_PATH).write_bytes(canonical_json(bundle))
    return bundle


def reader(commit: str | None) -> Callable[[str], bytes | None]:
    """Reads repository files from `commit`, or from the working tree when `commit` is None."""
    def read(path: str) -> bytes | None:
        if commit is None:
            target = ROOT / path
            return target.read_bytes() if target.is_file() else None
        return git_show(commit, path)
    return read


def check_committed(commit: str | None, read: Callable[[str], bytes | None] | None = None) -> list[str]:
    """Verify the bundle as committed (or the working tree when `commit` is None) against Cargo.lock, the inventory and its pinned sources."""
    read = read or reader(commit)
    raw = read(BUNDLE_PATH)
    if raw is None:
        return [f"{BUNDLE_PATH} is missing"]
    bundle = json.loads(raw)
    lock, inventory = read("Cargo.lock"), read("dependencies/rust-inventory-v2.json")
    if lock is None or inventory is None:
        return ["Cargo.lock or the dependency inventory is missing"]
    problems = check_bundle(bundle, read_text=lambda sha: read(f"{TEXT_DIR}/{sha}.txt"), read_source=read, lock=tomllib.loads(lock.decode()),
                            inventory=inventory_licenses(json.loads(inventory)))
    if bundle.get("toolchain", {}).get("cargo_lock_sha256") != sha256_hex(lock):
        problems.append("the bundle was generated for a different Cargo.lock; regenerate it")
    return problems


class PackagingBlocked(Exception):
    """Raised with every reason when notices or the SBOM cannot be produced from pinned bytes."""


def package_documents(commit: str, *, created_at: str, rustc_version: str, read: Callable[[str], bytes | None] | None = None) -> dict[str, bytes]:
    """The notices, license bundle and validated SBOM for a release of `commit`; raises PackagingBlocked when any shipped
    component lacks pinned license bytes or the SBOM does not validate. `read` overrides where repository files come from."""
    read = read or reader(commit)
    problems = check_committed(commit, read)
    raw = read(BUNDLE_PATH)
    if raw is None:
        raise PackagingBlocked(problems)
    bundle = json.loads(raw)
    if bundle.get("toolchain", {}).get("rustc") != rustc_version:
        problems.append(f"the bundle pins {bundle.get('toolchain', {}).get('rustc')!r} but the build toolchain is {rustc_version!r}")
    if problems:
        raise PackagingBlocked(problems)
    notices = render_notices(bundle, lambda sha: read(f"{TEXT_DIR}/{sha}.txt"))
    sbom = build_sbom(bundle, commit=commit, created_at=created_at, bundle_sha256=sha256_hex(raw), notices_sha256=sha256_hex(notices),
                      lock_sha256=sha256_hex(read("Cargo.lock")), edges=inventory_edges(json.loads(read("dependencies/rust-inventory-v2.json"))))
    sbom_bytes = canonical_json(sbom)
    problems = validate_sbom(sbom_bytes.decode("utf-8"), bundle=bundle, bundle_sha256=sha256_hex(raw))
    if problems:
        raise PackagingBlocked(problems)
    return {"license-bundle.json": raw, "third-party-notices.md": notices, "sbom.cdx.json": sbom_bytes}


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    p = sub.add_parser("generate")
    p.add_argument("--llvm-archive", default=os.path.join(os.environ.get("KHAN_TOOLCHAINS_DIR", "/opt/khan-toolchains"), "sources/llvm-project-23.1.7.src.tar.xz"))
    sub.add_parser("refresh")
    p = sub.add_parser("check")
    p.add_argument("--commit")
    p = sub.add_parser("validate-sbom")
    p.add_argument("file")
    p.add_argument("--bundle")
    args = parser.parse_args(argv)
    if args.command == "generate":
        bundle = generate(Path(args.llvm_archive))
        print(json.dumps({"components": len(bundle["components"]), "shipped": sum(1 for c in bundle["components"] if c["shipped_in"]), "bundle": BUNDLE_PATH}))
        return 0
    if args.command == "refresh":
        bundle = refresh()
        print(json.dumps({"components": len(bundle["components"]), "shipped": sum(1 for c in bundle["components"] if c["shipped_in"]), "bundle": BUNDLE_PATH}))
        return 0
    if args.command == "check":
        problems = check_committed(args.commit)
    else:
        bundle_bytes = Path(args.bundle).read_bytes() if args.bundle else None
        problems = validate_sbom(Path(args.file).read_text(), bundle=json.loads(bundle_bytes) if bundle_bytes else None,
                                 bundle_sha256=sha256_hex(bundle_bytes) if bundle_bytes else None)
    print(json.dumps({"ok": not problems, "problems": problems}, indent=1))
    return 0 if not problems else 1


if __name__ == "__main__":
    raise SystemExit(main())
