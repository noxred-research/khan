"""Web-dist linkage in a release manifest (PLAN-P014-T04, ADR-K031-AC03).

A `web_dist` entry names one real web package by the SHA-256 of its `khan.web.json`, its ABI version and its feature
sets. This module produces the matching artifact (a deterministic tar of the exact directory, which the producer's own
validator `web_dist_check.mjs` has accepted) and checks, from the signed manifest and the stored artifact bytes alone,
that every entry resolves to exactly one such artifact whose contents say what the entry says. A stale ABI, a wrong
manifest digest, an altered or extra file and an entry without bytes (or bytes without an entry) are all refusals.
Nothing here qualifies a browser, an engine or a feature set.
"""
from __future__ import annotations

import io
import json
import posixpath
import subprocess
import tarfile
from pathlib import Path

import release_contract as rc

WEB_MANIFEST = "khan.web.json"
WEB_DIST_MEDIA = "application/x-tar"
MAX_MEMBERS = 4096
MAX_ARCHIVE_BYTES = 256 * 1024 * 1024
CHECKER = Path(__file__).resolve().with_name("web_dist_check.mjs")


class WebDistError(ValueError):
    pass


def validate_directory(directory: Path, node: str = "node") -> dict:
    """Run the producer's validator over a real directory; returns its identity record."""
    result = subprocess.run([node, str(CHECKER), str(directory)], capture_output=True, text=True, timeout=120, check=False)
    if result.returncode:
        raise WebDistError((result.stderr or "web-dist validator failed").strip().splitlines()[-1])
    return json.loads(result.stdout)


def archive_name(manifest_digest: str) -> str:
    return f"khan-web-dist-{manifest_digest[:16]}.tar"


def pack(directory: Path, out: Path, *, node: str = "node") -> dict:
    """Validate `directory` and write its deterministic archive to `out`. Returns the identity plus archive facts."""
    identity = validate_directory(directory, node)
    paths = sorted(p for p in directory.rglob("*") if p.is_file())
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w", format=tarfile.USTAR_FORMAT) as archive:
        for path in paths:
            relative = path.relative_to(directory).as_posix()
            data = path.read_bytes()
            info = tarfile.TarInfo(relative)
            info.size, info.mtime, info.mode, info.uid, info.gid, info.uname, info.gname = len(data), 0, 0o644, 0, 0, "", ""
            archive.addfile(info, io.BytesIO(data))
    data = buffer.getvalue()
    out.write_bytes(data)
    return {**identity, "archive_name": archive_name(identity["web_package_manifest_digest"]), "sha256": rc.sha256_hex(data), "size": len(data)}


def read_archive(data: bytes) -> dict[str, bytes]:
    """Regular, uniquely named, safely rooted members only; bounded."""
    if len(data) > MAX_ARCHIVE_BYTES:
        raise WebDistError("web-dist archive exceeds its byte limit")
    files: dict[str, bytes] = {}
    try:
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:") as archive:
            members = archive.getmembers()
            if len(members) > MAX_MEMBERS:
                raise WebDistError("web-dist archive has too many members")
            for member in members:
                name = member.name
                if not member.isreg() or not rc.safe_path(name) or posixpath.normpath(name) != name or name in files:
                    raise WebDistError(f"web-dist archive member refused: {name!r}")
                extracted = archive.extractfile(member)
                files[name] = extracted.read() if extracted else b""
    except tarfile.TarError as error:
        raise WebDistError(f"web-dist archive is not a readable tar ({error})") from None
    return files


def check_archive(data: bytes, entry: dict) -> list[str]:
    """Problems between one `web_dist` entry and the archive bytes it must resolve to."""
    try:
        files = read_archive(data)
    except WebDistError as error:
        return [str(error)]
    problems = []
    manifest_bytes = files.get(WEB_MANIFEST)
    if manifest_bytes is None:
        return [f"archive has no {WEB_MANIFEST}"]
    if rc.sha256_hex(manifest_bytes) != entry["web_package_manifest_digest"]:
        problems.append("the archived khan.web.json differs from web_package_manifest_digest")
    try:
        manifest = json.loads(manifest_bytes)
        package = manifest["package"]
        listed = {item["path"]: item for item in manifest["files"]}
        feature_sets = [module["feature_set"] for module in package["modules"]]
        abi = package["abi_version"]
    except (ValueError, KeyError, TypeError):
        return problems + ["the archived khan.web.json is not a web package manifest"]
    if abi != entry["abi_version"]:
        problems.append(f"abi_version {entry['abi_version']!r} differs from the archived package ABI {abi!r}")
    if sorted(feature_sets) != sorted(entry["feature_sets"]):
        problems.append("feature_sets differ from the archived package modules")
    unlisted = sorted(set(files) - set(listed) - {WEB_MANIFEST})
    if unlisted:
        problems.append("archive holds files the manifest does not list: " + ", ".join(unlisted[:5]))
    for path, item in sorted(listed.items()):
        content = files.get(path)
        if content is None:
            problems.append(f"manifest-listed file is missing from the archive: {path}")
        elif len(content) != item.get("size") or rc.sha256_hex(content) != item.get("sha256"):
            problems.append(f"archived file differs from its manifest digest: {path}")
    return problems


def linkage_failures(manifest: dict, read_artifact) -> list[str]:
    """Every `web_dist` entry resolves to exactly one archive artifact on a browser target, and none is unreferenced.

    `read_artifact(artifact) -> bytes` returns the stored bytes (already digest-checked by the caller)."""
    failures = []
    browser = {t["target_id"] for t in manifest["targets"] if t["kind"] == "browser"}
    archives = [a for a in manifest["artifacts"] if a["media_type"] == WEB_DIST_MEDIA]
    entries = manifest["web_dist"]
    digests = [e["web_package_manifest_digest"] for e in entries]
    if len(set(digests)) != len(digests):
        failures.append("web_dist lists the same web package manifest digest twice")
    if entries and not browser:
        failures.append("web_dist entries need a browser target")
    expected = {archive_name(d): d for d in digests}
    for artifact in archives:
        if artifact["target_id"] not in browser:
            failures.append(f"web-dist archive {artifact['name']} is not on a browser target")
        if artifact["name"] not in expected:
            failures.append(f"web-dist archive {artifact['name']} has no web_dist entry")
    by_name = {a["name"]: a for a in archives}
    for entry in entries:
        name = archive_name(entry["web_package_manifest_digest"])
        artifact = by_name.get(name)
        if artifact is None:
            failures.append(f"web_dist entry {entry['web_package_manifest_digest'][:12]} has no archive artifact {name}")
            continue
        try:
            data = read_artifact(artifact)
        except (OSError, rc.ContractError) as error:
            failures.append(f"web-dist archive {name} cannot be read ({error})")
            continue
        failures += [f"web-dist {name}: {p}" for p in check_archive(data, entry)]
    return failures
