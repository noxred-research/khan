"""Offline install, uninstall, upgrade and rollback of a signed release into a scratch prefix (P008-T04, P016-T03).

Every operation first verifies the signed manifest against a separately supplied trust store and every artifact
byte against the manifest, with no network access. Installs are staged and renamed, the `current` pointer is a
relative symlink swapped atomically, and the install record (`state.json`) is replaced atomically. Schema 1
install records (current id and release id list only) are migrated to schema 2 by re-verifying each stored
signed manifest. Rollback re-checks the target release's installed bytes before switching.
"""
from __future__ import annotations

import json
import os
import shutil
from datetime import datetime, timezone
from pathlib import Path

import release_contract as rc
import release_verify as rv

STATE = "state.json"
EXECUTABLE_MEDIA = "application/x-executable"


# Schema 1 install records: readers and the compatibility writer are accepted only until this instant (PLAN-P014-T04,
# ADR-K031-AC03: a bounded transition window for a previous schema). It must equal `window_ends_at` of the
# `khan-install-state` predecessor in infrastructure/contracts/registry.json (a test compares them). After it,
# schema 1 is refused with InstallStateWindowClosed and the predecessor record is deleted from the registry.
V1_WINDOW_ENDS_AT = "2027-02-01T00:00:00.000Z"


class InstallError(ValueError):
    pass


class InstallStateWindowClosed(InstallError):
    """The schema 1 transition window ended; the install record must already be schema 2."""


def _now() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.") + f"{datetime.now(timezone.utc).microsecond // 1000:03d}Z"


def _fsync_dir(path: Path) -> None:
    fd = os.open(path, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def _atomic_write(path: Path, data: bytes) -> None:
    scratch = path.with_name(path.name + ".tmp")
    with open(scratch, "wb") as stream:
        stream.write(data)
        stream.flush()
        os.fsync(stream.fileno())
    os.replace(scratch, path)
    _fsync_dir(path.parent)


def _swap_symlink(link: Path, target: str) -> None:
    scratch = link.with_name(link.name + ".swap")
    if scratch.is_symlink() or scratch.exists():
        scratch.unlink()
    os.symlink(target, scratch)
    os.replace(scratch, link)
    _fsync_dir(link.parent)


def _sha256_file(path: Path) -> str:
    return rv.sha256_file(path)


# ---------------------------------------------------------------- state and migration

def empty_state() -> dict:
    return {"schema_version": 2, "kind": "khan-install-state", "current": None, "history": [], "releases": []}


def _require_v1_window(now, operation: str) -> None:
    moment = now or datetime.now(timezone.utc)
    if moment >= datetime.fromisoformat(V1_WINDOW_ENDS_AT.replace("Z", "+00:00")):
        raise InstallStateWindowClosed(f"{operation}: the schema 1 install record transition window ended at {V1_WINDOW_ENDS_AT}; schema 2 is the only accepted install record")


def downgrade_state_v1(state: dict, *, now=None) -> dict:
    """The schema 1 record (current id and release id list) for an older tool, only inside the transition window.

    Refuses a state schema 1 cannot represent: its rollback history must be exactly the non-current releases in
    install order, which is all a schema 1 reader reconstructs. Nothing is written here."""
    _require_v1_window(now, "writing a schema 1 install record")
    rc.validate_contract(state, "khan-install-state")
    ids = [release["release_id"] for release in state["releases"]]
    if state["current"] is not None and state["current"] not in ids:
        raise InstallError("the install record's current release is not among its releases")
    if state["history"] != [i for i in ids if i != state["current"]]:
        raise InstallError("schema 1 cannot represent this rollback history (it keeps only the release list in install order)")
    return {"schema_version": 1, "kind": "khan-install-state", "current": state["current"], "releases": ids}


def write_state_v1(prefix: Path, trust: dict, *, now=None) -> dict:
    """Replace a schema 2 record with its schema 1 equivalent for an older tool; verified, atomic and reversible within the window."""
    record = downgrade_state_v1(read_state(prefix, trust, now=now), now=now)
    _atomic_write(prefix / STATE, (json.dumps(record, indent=1, sort_keys=True) + "\n").encode())
    return record


def read_state(prefix: Path, trust: dict | None = None, *, now=None) -> dict:
    path = prefix / STATE
    if not path.exists():
        return empty_state()
    try:
        value = json.loads(path.read_text())
    except ValueError as error:
        raise InstallError(f"install record is not valid JSON: {error}") from error
    version = value.get("schema_version") if isinstance(value, dict) else None
    if version == 2:
        return rc.validate_contract(value, "khan-install-state")
    if version == 1:
        _require_v1_window(now, "reading a schema 1 install record")
        if trust is None:
            raise InstallError("install record schema 1 needs a trust store to migrate")
        return migrate_v1(prefix, value, trust, now=now)
    raise InstallError(f"unsupported install record schema_version {version!r}; this tool reads 1 (migrated) and 2")


def migrate_v1(prefix: Path, old: dict, trust: dict, *, now=None) -> dict:
    """Schema 1: {schema_version:1, kind, current, releases:[id,...]}. Each stored signed manifest is re-verified."""
    if set(old) != {"schema_version", "kind", "current", "releases"} or old["kind"] != "khan-install-state" or not isinstance(old["releases"], list):
        raise InstallError("malformed schema 1 install record")
    state = empty_state()
    for release_id in old["releases"]:
        directory = prefix / "releases" / release_id
        manifest_bytes = (directory / "manifest.json").read_bytes() if (directory / "manifest.json").is_file() else None
        signature_bytes = (directory / "manifest.sig.json").read_bytes() if (directory / "manifest.sig.json").is_file() else None
        if manifest_bytes is None or signature_bytes is None:
            raise InstallError(f"cannot migrate {release_id}: stored signed manifest is missing")
        manifest, _ = rv.verify_manifest_bytes(manifest_bytes, signature_bytes, trust, now=now)
        files = []
        for artifact in manifest["artifacts"]:
            installed = directory / _install_subpath(artifact)
            if not installed.is_file() or _sha256_file(installed) != artifact["sha256"]:
                raise InstallError(f"cannot migrate {release_id}: installed {artifact['name']} does not match its manifest")
            files.append({"path": f"releases/{release_id}/{_install_subpath(artifact)}", "sha256": artifact["sha256"], "size_bytes": artifact["size_bytes"]})
        state["releases"].append({"release_id": release_id, "manifest_sha256": rc.sha256_hex(manifest_bytes), "signature_sha256": rc.sha256_hex(signature_bytes),
                                  "manifest_schema_version": manifest["schema_version"], "installed_at_utc": manifest["created_at_utc"], "files": files})
    if old["current"] is not None and old["current"] not in old["releases"]:
        raise InstallError("schema 1 current release is not in its release list")
    state["current"] = old["current"]
    state["history"] = [r for r in old["releases"] if r != old["current"]]
    return rc.validate_contract(state, "khan-install-state")


def _write_state(prefix: Path, state: dict) -> None:
    rc.validate_contract(state, "khan-install-state")
    _atomic_write(prefix / STATE, (json.dumps(state, indent=1, sort_keys=True) + "\n").encode())


# ---------------------------------------------------------------- layout

def _install_subpath(artifact: dict) -> str:
    return f"{'bin' if artifact['media_type'] == EXECUTABLE_MEDIA else 'share'}/{artifact['name']}"


def _link_commands(prefix: Path, manifest: dict, *, remove_only: bool = False, current: str | None = None) -> None:
    bin_dir = prefix / "bin"
    bin_dir.mkdir(exist_ok=True)
    for artifact in manifest["artifacts"]:
        if artifact["media_type"] != EXECUTABLE_MEDIA:
            continue
        link = bin_dir / artifact["name"]
        if remove_only:
            if link.is_symlink():
                link.unlink()
        else:
            _swap_symlink(link, f"../current/bin/{artifact['name']}")


def _release_entry(state: dict, release_id: str) -> dict | None:
    return next((r for r in state["releases"] if r["release_id"] == release_id), None)


def check_installed_files(prefix: Path, entry: dict) -> None:
    for item in entry["files"]:
        path = prefix / item["path"]
        if not path.is_file() or path.is_symlink() or _sha256_file(path) != item["sha256"] or path.stat().st_size != item["size_bytes"]:
            raise InstallError(f"installed file {item['path']} of {entry['release_id']} does not match its recorded digest")


def _stage(store: Path, prefix: Path, manifest: dict, manifest_bytes: bytes, signature_bytes: bytes, *, fail_after_staging: bool) -> list[dict]:
    release_id = manifest["release_id"]
    final = prefix / "releases" / release_id
    if final.exists():
        raise InstallError(f"release {release_id} is already installed")
    staging = prefix / "releases" / f".{release_id}.partial"
    if staging.exists():
        shutil.rmtree(staging)
    (staging / "bin").mkdir(parents=True)
    (staging / "share").mkdir()
    files = []
    for artifact in manifest["artifacts"]:
        source = store / artifact["object_key"]
        destination = staging / _install_subpath(artifact)
        shutil.copyfile(source, destination)
        os.chmod(destination, 0o755 if artifact["media_type"] == EXECUTABLE_MEDIA else 0o644)
        if _sha256_file(destination) != artifact["sha256"]:
            shutil.rmtree(staging)
            raise InstallError(f"{artifact['name']} changed while it was being copied")
        files.append({"path": f"releases/{release_id}/{_install_subpath(artifact)}", "sha256": artifact["sha256"], "size_bytes": artifact["size_bytes"]})
    (staging / "manifest.json").write_bytes(manifest_bytes)
    (staging / "manifest.sig.json").write_bytes(signature_bytes)
    if fail_after_staging:
        raise InstallError("injected failure after staging")
    os.rename(staging, final)
    _fsync_dir(final.parent)
    return files


# ---------------------------------------------------------------- operations

def install(prefix: Path, store: Path, manifest_path: Path, signature_path: Path, trust: dict, *, now=None, upgrade: bool = False,
            fail_after_staging: bool = False, bytes_only: bool = False) -> dict:
    """Installs a verified release. By default the release must also be complete (license notices, SBOM, docs report, provenance,
    qualification digests); `bytes_only` skips that check for rehearsals of historical candidates and reports what was skipped."""
    prefix.mkdir(parents=True, exist_ok=True)
    (prefix / "releases").mkdir(exist_ok=True)
    state = read_state(prefix, trust, now=now)
    manifest_bytes, signature_bytes = manifest_path.read_bytes(), signature_path.read_bytes()
    manifest, report = rv.verify_release(store, manifest_bytes, signature_bytes, trust, now=now, require_complete=not bytes_only)
    if not report["ok"]:
        raise InstallError("release verification failed: " + "; ".join(report["failures"]))
    release_id = manifest["release_id"]
    if _release_entry(state, release_id):
        raise InstallError(f"release {release_id} is already installed")
    if state["current"] is None:
        if upgrade:
            raise InstallError("nothing is installed; use install, not upgrade")
        if manifest["previous_release_id"] is not None:
            raise InstallError(f"release {release_id} declares previous release {manifest['previous_release_id']}, which is not installed")
    else:
        if not upgrade:
            raise InstallError("a release is already installed; use upgrade")
        if manifest["previous_release_id"] != state["current"]:
            raise InstallError(f"upgrade chain broken: {release_id} declares previous release {manifest['previous_release_id']!r} but {state['current']!r} is current")
        current_entry = _release_entry(state, state["current"])
        current_manifest = json.loads((prefix / "releases" / state["current"] / "manifest.json").read_text())
        if manifest["created_at_utc"] <= current_manifest["created_at_utc"]:
            raise InstallError("upgrade refused: the new manifest is not newer than the current release")
        check_installed_files(prefix, current_entry)
    files = _stage(store, prefix, manifest, manifest_bytes, signature_bytes, fail_after_staging=fail_after_staging)
    previous = state["current"]
    state["releases"].append({"release_id": release_id, "manifest_sha256": rc.sha256_hex(manifest_bytes), "signature_sha256": rc.sha256_hex(signature_bytes),
                              "manifest_schema_version": manifest["schema_version"], "installed_at_utc": _now(), "files": files})
    if previous is not None:
        state["history"].append(previous)
    state["current"] = release_id
    _swap_symlink(prefix / "current", f"releases/{release_id}")
    _link_commands(prefix, manifest)
    _write_state(prefix, state)
    result = {"operation": "upgrade" if upgrade else "install", "release_id": release_id, "previous": previous, "verification_report_sha256": rc.sha256_hex(rv.report_bytes(report)),
              "bytes_only": bytes_only}
    if bytes_only:
        result["completeness_failures"] = rv.completeness_failures(store, manifest)
    return result


def rollback(prefix: Path, trust: dict, *, now=None) -> dict:
    state = read_state(prefix, trust, now=now)
    if state["current"] is None or not state["history"]:
        raise InstallError("nothing to roll back to")
    target = state["history"][-1]
    entry = _release_entry(state, target)
    if entry is None:
        raise InstallError(f"previous release {target} has no install record")
    directory = prefix / "releases" / target
    manifest_bytes, signature_bytes = (directory / "manifest.json").read_bytes(), (directory / "manifest.sig.json").read_bytes()
    if rc.sha256_hex(manifest_bytes) != entry["manifest_sha256"] or rc.sha256_hex(signature_bytes) != entry["signature_sha256"]:
        raise InstallError(f"stored manifest of {target} changed since installation")
    manifest, _ = rv.verify_manifest_bytes(manifest_bytes, signature_bytes, trust, now=now)
    check_installed_files(prefix, entry)
    from_release = state["current"]
    state["history"].pop()
    state["current"] = target
    _swap_symlink(prefix / "current", f"releases/{target}")
    _link_commands(prefix, manifest)
    _write_state(prefix, state)
    return {"operation": "rollback", "release_id": target, "from": from_release}


def uninstall(prefix: Path, trust: dict | None = None, *, release_id: str | None = None, now=None) -> dict:
    """Without release_id removes every release and the prefix scaffolding; with one, removes a non-current release."""
    state = read_state(prefix, trust, now=now)
    if release_id is not None:
        if release_id == state["current"]:
            raise InstallError("refusing to uninstall the current release; roll back or uninstall everything")
        entry = _release_entry(state, release_id)
        if entry is None:
            raise InstallError(f"release {release_id} is not installed")
        shutil.rmtree(prefix / "releases" / release_id)
        state["releases"].remove(entry)
        state["history"] = [r for r in state["history"] if r != release_id]
        _write_state(prefix, state)
        return {"operation": "uninstall", "release_id": release_id}
    bin_dir = prefix / "bin"
    if bin_dir.is_dir():
        for link in bin_dir.iterdir():
            if link.is_symlink() and os.readlink(link).startswith("../current/"):
                link.unlink()
        if not any(bin_dir.iterdir()):
            bin_dir.rmdir()
    for name in ("current", "current.swap"):
        if (prefix / name).is_symlink():
            (prefix / name).unlink()
    removed = [r["release_id"] for r in state["releases"]]
    if (prefix / "releases").is_dir():
        shutil.rmtree(prefix / "releases")
    if (prefix / STATE).exists():
        (prefix / STATE).unlink()
    return {"operation": "uninstall", "removed_releases": removed}


def doctor(prefix: Path, trust: dict, *, now=None) -> dict:
    """Read-only consistency check of the prefix against its install record."""
    state = read_state(prefix, trust, now=now)
    problems = []
    for entry in state["releases"]:
        try:
            check_installed_files(prefix, entry)
        except InstallError as error:
            problems.append(str(error))
    current = prefix / "current"
    if state["current"] is not None and (not current.is_symlink() or os.readlink(current) != f"releases/{state['current']}"):
        problems.append("current pointer does not match the install record")
    return {"ok": not problems, "current": state["current"], "problems": problems}
