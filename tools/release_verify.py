"""Release verification (P016-T03 local parts): signed manifest, trust, every artifact and referenced byte.

The verifier never reads a key from the release store: trust comes only from the separately supplied trust
store. A checksum or signature proves the bytes match what the holder of a trusted key signed; it does not
establish who that holder is (the real signer and independent trust-root delivery are external gates).
"""
from __future__ import annotations

import hashlib
import json
import os
from datetime import datetime
from pathlib import Path

import release_contract as rc
import release_docs as rd
import release_legal as rl
import release_webdist as rw

SUPPORTED_MANIFEST_VERSIONS = (1,)
MAX_ARTIFACT_BYTES = 4 * 1024 * 1024 * 1024


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as stream:
        for block in iter(lambda: stream.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def report_bytes(report: dict) -> bytes:
    return (json.dumps(report, indent=1, sort_keys=True, ensure_ascii=False) + "\n").encode()


def verify_manifest_bytes(manifest_bytes: bytes, signature_bytes: bytes, trust: dict, *, now: datetime | None = None) -> tuple[dict, dict]:
    """Checks version, schema, canonical form and the detached release signature. Raises ContractError."""
    try:
        raw = json.loads(manifest_bytes)
    except ValueError as error:
        raise rc.ContractError(f"manifest is not valid JSON: {error}") from error
    version = raw.get("schema_version") if isinstance(raw, dict) else None
    if version not in SUPPORTED_MANIFEST_VERSIONS:
        raise rc.ContractError(f"unsupported manifest schema_version {version!r}; this verifier reads {list(SUPPORTED_MANIFEST_VERSIONS)} (fail closed, no best-effort read)")
    manifest = rc.parse_contract(manifest_bytes, "khan-release-manifest")
    if rc.canonical_bytes(manifest) != manifest_bytes:
        raise rc.ContractError("manifest bytes are not the frozen canonical form")
    envelope = rc.parse_contract(signature_bytes, "khan-detached-signature")
    signer = rc.verify_detached(manifest_bytes, envelope, trust, "release", now=now)
    return manifest, signer


def _inside(store: Path, relative: str) -> Path:
    if not rc.safe_path(relative):
        raise rc.ContractError(f"{relative} is not a safe relative path")
    current = store
    for part in relative.split("/"):
        current = current / part
        if current.is_symlink():
            raise rc.ContractError(f"{relative} is or traverses a symlink")
    return current


def _check_file(store: Path, relative: str, sha256: str, size: int | None, label: str, failures: list[str]) -> dict:
    item = {"label": label, "path": relative, "expected_sha256": sha256}
    try:
        path = _inside(store, relative)
        if not path.is_file():
            raise rc.ContractError("missing or not a regular file")
        if path.stat().st_size > MAX_ARTIFACT_BYTES:
            raise rc.ContractError("exceeds artifact size ceiling")
        actual = sha256_file(path)
        item["actual_sha256"] = actual
        if actual != sha256:
            raise rc.ContractError("digest mismatch")
        if size is not None and path.stat().st_size != size:
            raise rc.ContractError(f"size {path.stat().st_size} differs from declared {size}")
        item["ok"] = True
    except (rc.ContractError, OSError) as error:
        item["ok"] = False
        item["error"] = str(error)
        failures.append(f"{label}: {error}")
    return item


def _read_meta(store: Path, manifest: dict, name: str, failures: list[str]) -> bytes | None:
    relative = f"releases/{manifest['release_id']}/meta/{name}"
    try:
        path = _inside(store, relative)
        if path.is_file():
            return path.read_bytes()
    except (rc.ContractError, OSError):
        pass
    failures.append(f"completeness: {relative} is missing")
    return None


def _json_meta(data: bytes | None, name: str, failures: list[str]):
    if data is None:
        return None
    try:
        return json.loads(data)
    except ValueError as error:
        failures.append(f"completeness: {name} is not valid JSON ({error})")
        return None


def completeness_failures(store: Path, manifest: dict) -> list[str]:
    """What a signed manifest still lacks to be a complete release candidate: pinned license bytes for every shipped
    component, a schema-validated SBOM generated from the same bundle, executable-documentation evidence produced by
    the packaged compiler, provenance that names the manifest's artifact bytes, and qualification digests that match
    the bytes they name. Nothing here grants qualification."""
    failures: list[str] = []
    notices = _read_meta(store, manifest, "third-party-notices.md", failures)
    bundle_bytes = _read_meta(store, manifest, "license-bundle.json", failures)
    sbom_bytes = _read_meta(store, manifest, "sbom.cdx.json", failures)
    docs_bytes = _read_meta(store, manifest, "docs-example-report.json", failures)
    provenance_bytes = _read_meta(store, manifest, "provenance.json", failures)
    bundle = _json_meta(bundle_bytes, "license-bundle.json", failures)
    if bundle is not None and notices is not None:
        texts = rl.parse_notices(notices)
        failures += [f"completeness: {p}" for p in rl.check_bundle(bundle, read_text=texts.get)]
        own = next((c for c in bundle.get("components", []) if c.get("id") == "pkg:generic/khan@0.1.0-experimental"), None)
        if own is not None and own.get("spdx") != manifest["legal"]["code_license_spdx"]:
            failures.append("completeness: the manifest code license differs from the license bundle")
    if bundle is not None and sbom_bytes is not None and bundle_bytes is not None:
        try:
            problems = rl.validate_sbom(sbom_bytes.decode("utf-8"), bundle=bundle, bundle_sha256=rc.sha256_hex(bundle_bytes))
        except (UnicodeDecodeError, ValueError) as error:
            problems = [f"SBOM is not readable JSON ({error})"]
        failures += [f"completeness: {p}" for p in problems]
        properties = {p["name"]: p["value"] for p in (_json_meta(sbom_bytes, "sbom.cdx.json", []) or {}).get("metadata", {}).get("properties", [])}
        if notices is not None and properties.get("khan:third-party-notices-sha256") != rc.sha256_hex(notices):
            failures.append("completeness: the SBOM does not name this release's third-party notices digest")
        if properties.get("khan:commit") != manifest["source"]["khan_commit"]:
            failures.append("completeness: the SBOM names a different commit than the manifest")
    khan = next((a for a in manifest["artifacts"] if a["name"] == "khan"), None)
    source = next((a for a in manifest["artifacts"] if a["media_type"] == "application/gzip"), None)
    report = _json_meta(docs_bytes, "docs-example-report.json", failures)
    if report is not None:
        if rc.sha256_hex(docs_bytes) != manifest["docs_bundle"]["example_test_report_digest"]:
            failures.append("completeness: the docs example report differs from the manifest digest")
        if khan is None or source is None:
            failures.append("completeness: the manifest names no khan binary or no source archive for the docs examples")
        else:
            try:
                archive = _inside(store, source["object_key"]).read_bytes()
                failures += [f"completeness: {p}" for p in rd.verify_report(report, manifest=manifest, khan_sha256=khan["sha256"], source_archive=archive)]
            except (rc.ContractError, OSError, ValueError, KeyError) as error:
                failures.append(f"completeness: cannot verify the docs examples against the source archive ({error})")
    provenance = _json_meta(provenance_bytes, "provenance.json", failures)
    if provenance is not None:
        if provenance.get("artifact_digests") != {a["name"]: a["sha256"] for a in manifest["artifacts"]}:
            failures.append("completeness: provenance artifact digests differ from the manifest artifacts")
        if not isinstance(provenance.get("reproducibility_report_sha256"), str) or len(provenance["reproducibility_report_sha256"]) != 64:
            failures.append("completeness: provenance names no reproducibility report digest")
    for target in manifest["targets"]:
        ref, digest = target["qualification_summary_ref"], target["qualification_summary_digest"]
        if (ref is None) != (digest is None):
            failures.append(f"completeness: target {target['target_id']} names a qualification summary without both path and digest")
        elif ref is not None:
            try:
                actual = sha256_file(_inside(store, ref))
            except (rc.ContractError, OSError):
                actual = None
            if actual != digest:
                failures.append(f"completeness: target {target['target_id']} qualification summary bytes do not match the recorded digest")
    failures += [f"completeness: {p}" for p in rw.linkage_failures(manifest, lambda artifact: _inside(store, artifact["object_key"]).read_bytes())]
    return failures


def verify_release(store: Path, manifest_bytes: bytes, signature_bytes: bytes, trust: dict, *, now: datetime | None = None,
                   require_complete: bool = False) -> tuple[dict, dict]:
    """Full verification. Returns (manifest, report); report['ok'] is False on any byte or reference mismatch.
    With `require_complete`, missing or inconsistent notices, SBOM, documentation, provenance or qualification digests
    also fail the report. Signature, schema or version failures raise rc.ContractError before any artifact is read."""
    manifest, signer = verify_manifest_bytes(manifest_bytes, signature_bytes, trust, now=now)
    failures: list[str] = []
    checked = []
    for artifact in manifest["artifacts"]:
        checked.append(_check_file(store, artifact["object_key"], artifact["sha256"], artifact["size_bytes"], f"artifact {artifact['name']}", failures))
        for field in ("sbom_ref", "provenance_ref", "install_notes_ref", "signature_ref"):
            ref = artifact[field]
            if ref is not None:
                checked.append(_check_file(store, ref["path"], ref["sha256"], None, f"{field} of {artifact['name']}", failures))
    notices = f"releases/{manifest['release_id']}/meta/third-party-notices.md"
    checked.append(_check_file(store, notices, manifest["legal"]["third_party_notices_digest"], None, "third-party notices", failures))
    incomplete = completeness_failures(store, manifest) if require_complete and not failures else None
    blockers = manifest["qualification"]["open_release_blockers"]
    report = {
        "kind": "khan-release-verification-report", "schema_version": 1, "release_id": manifest["release_id"], "manifest_sha256": rc.sha256_hex(manifest_bytes),
        "signature_sha256": rc.sha256_hex(signature_bytes), "signer": signer, "trust_store_sha256": rc.sha256_hex(json.dumps(trust, sort_keys=True).encode()),
        "targets": [{"target_id": t["target_id"], "support_state": t["support_state"]} for t in manifest["targets"]],
        "open_release_blockers": blockers, "files": checked, "failures": failures + (incomplete or []), "ok": not failures and not incomplete,
        "completeness_checked": require_complete, "complete": None if incomplete is None else not incomplete,
        "scope": "bytes and signature only; the manifest makes no performance, support or qualification claim beyond its declared target states",
        "qualification": False, "publication_authorized": False,
    }
    return manifest, report
