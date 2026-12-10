#!/usr/bin/env python3
"""Private-period release candidate flow: reproducible builds, signed manifest, verify, install (P008-T04, P016-T03).

    release.py keygen   --key-dir DIR --trust-out FILE      new Ed25519 test key (private part stays outside the repository)
    release.py repro    --commit C --work DIR --out FILE    two clean builds under different environments and a comparison
    release.py package  --repro FILE --store DIR --work DIR --key KEY --release-id ID [--previous ID] [--web-dist DIR ...]
                                                            blocks without pinned license bytes, a valid SBOM and passing doc examples
    release.py verify   --store DIR --release-id ID --trust FILE [--bytes-only]
    release.py install|upgrade --prefix P --store DIR --release-id ID --trust FILE
    release.py rollback|uninstall|doctor --prefix P --trust FILE
    release.py downgrade-state --prefix P --trust FILE      schema 1 install record for an older tool; refused after the schema 1 window
    release.py policy   ROOT...                             tag-publish and action-pinning scan

The manifest describes bytes only (digests, sizes, declared licenses, source and tool pins); it makes no
performance, support or qualification claim. `verify` also requires complete notices (exact license texts), a
schema-validated SBOM, doc examples executed by the packaged compiler, matching provenance and qualification digests
unless `--bytes-only`. The real signer, key custody, recovery and the independent delivery
of the trust root are external gates; the key created here is a private-period test key.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import release_contract as rc  # noqa: E402
import release_docs as rd  # noqa: E402
import release_install as ri  # noqa: E402
import release_legal as rl  # noqa: E402
import release_policy as rp  # noqa: E402
import release_repro as rr  # noqa: E402
import release_verify as rv  # noqa: E402
import release_webdist as rw  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
TARGET_ID = "x86_64-linux-gnu-cpu"
WEB_TARGET_ID = "wasm32-web-browser"
EXECUTABLE_MEDIA = ri.EXECUTABLE_MEDIA
KEY_ID = "khan-private-test-release-1"
CODE_LICENSE = "Apache-2.0 WITH LLVM-exception"
DOCS_LICENSE = "CC-BY-4.0"


def git_show(commit: str, path: str) -> bytes:
    return subprocess.run(["git", "-C", str(ROOT), "show", f"{commit}:{path}"], capture_output=True, check=True).stdout


def tool_pin(name: str, command: list[str], binary: str) -> dict:
    output = subprocess.run(command, capture_output=True, text=True, check=True).stdout.strip().splitlines()[0]
    path = shutil.which(binary)
    return {"name": name, "version": output, "sha256": rr.sha256_file(Path(path).resolve())}


# ---------------------------------------------------------------- keygen / repro

def cmd_keygen(args) -> int:
    key_dir = Path(args.key_dir).resolve()
    if ROOT in key_dir.parents or key_dir == ROOT:
        raise SystemExit("refusing to create a private key inside the repository")
    private, public = key_dir / f"{KEY_ID}.key.pem", key_dir / f"{KEY_ID}.pub.pem"
    rc.generate_keypair(private, public)
    trust = rc.trust_store_for(public, key_id=KEY_ID, role="release", not_before=args.not_before, not_after=args.not_after)
    Path(args.trust_out).write_bytes(rc.canonical_bytes(trust))
    print(json.dumps({"private_key": str(private), "public_key": str(public), "trust_store": args.trust_out, "key_id": KEY_ID}))
    return 0


def cmd_repro(args) -> int:
    info = rr.commit_info(args.commit)
    work = Path(args.work).resolve()
    cargo_home = Path.home() / ".cargo"
    results: dict[str, dict] = {}
    plans = {
        "a": (work / "build-a", dict(label="a", tz="UTC", lang="C", jobs=4, userns=False)),
        "b": (work / "other/deeper/path/build-b", dict(label="b", tz="America/Los_Angeles", lang="C.UTF-8", jobs=16, userns=True)),
    }

    def go(key: str, delay: float) -> None:
        time.sleep(delay)
        base, options = plans[key]
        try:
            results[key] = rr.build_one(info["commit"], base, epoch=info["source_date_epoch"], remap_toolchain=True, cargo_home_for_vendor=cargo_home, **options)
        except subprocess.CalledProcessError as error:
            results[key] = {"error": str(error), "stderr_tail": (error.stderr or "")[-4000:]}
    threads = [threading.Thread(target=go, args=("a", 0)), threading.Thread(target=go, args=("b", args.stagger_seconds))]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    if any("error" in r for r in results.values()):
        Path(args.out).write_text(json.dumps({"commit": info, "builds": results}, indent=1, sort_keys=True) + "\n")
        print("build failed; see", args.out)
        return 1
    comparison = rr.compare_builds(results["a"], results["b"])
    archive_a = rr.source_archive(info["commit"], work / "source-a.tar.gz", info["source_date_epoch"])
    time.sleep(1.1)  # a different wall-clock second for the second archive
    archive_b = rr.source_archive(info["commit"], work / "source-b.tar.gz", info["source_date_epoch"])
    source = {"a_sha256": rr.sha256_file(archive_a), "b_sha256": rr.sha256_file(archive_b), "identical": rr.sha256_file(archive_a) == rr.sha256_file(archive_b), "path": str(archive_a)}
    out = {"kind": "khan-reproducibility-comparison", "schema_version": 1, "commit": info, "builds": results, "comparison": comparison, "source_archive": source,
           "all_identical": comparison["all_identical"] and source["identical"], "limitations": [
               "One physical user: the second build runs in a user namespace (uid 0 inside) rather than as another account.",
               "Same host, kernel, glibc and Rust toolchain; the toolchain path inside the build is remapped but the toolchain itself is the same.",
               "Wall-clock times differ by construction (staggered start) but no faked clock is used; SOURCE_DATE_EPOCH is the commit time.",
               "Reproducibility is measured for this profile only (x86_64 Linux, release profile, default features)."]}
    Path(args.out).write_text(json.dumps(out, indent=1, sort_keys=True) + "\n")
    print(json.dumps({"all_identical": out["all_identical"], "binaries": {k: v["identical"] for k, v in comparison["artifacts"].items()}, "source_archive_identical": source["identical"]}))
    return 0 if out["all_identical"] else 2


# ---------------------------------------------------------------- package


def build_manifest(commit: str, release_id: str, previous: str | None, store_release: Path, artifacts: list[dict], key_id: str, *, created_at: str, web_dists: list[dict] = ()) -> dict:
    meta = f"releases/{release_id}/meta"
    ref = lambda name: {"path": f"{meta}/{name}", "sha256": rr.sha256_file(store_release / "meta" / name)}
    lock = git_show(commit, "Cargo.lock")
    registry = json.loads(git_show(commit, "evidence/registry.json"))
    open_blockers = sum(1 for c in registry["criteria"] if c["coverage"] != "covered")
    pins = json.loads(git_show(commit, "bootstrap/pins.json"))
    toolchain = [tool_pin("rustc", ["rustc", "--version"], "rustc"), tool_pin("cargo", ["cargo", "--version"], "cargo"), tool_pin("openssl", ["openssl", "version"], "openssl"),
                 {"name": "llvm-source", "version": f"{pins['upstream']['tag']} commit {pins['upstream']['commit']}", "sha256": pins["upstream"]["source_archive_sha256"]}]
    entries = []
    for item in artifacts:
        entries.append({
            "name": item["name"], "target_id": item.get("target_id", TARGET_ID), "object_key": f"releases/{release_id}/{item.get('target_id', TARGET_ID)}/{item['name']}@sha256-{item['sha256']}", "media_type": item["media_type"],
            "size_bytes": item["size"], "sha256": item["sha256"], "license_ids": [CODE_LICENSE], "sbom_ref": ref("sbom.cdx.json"), "provenance_ref": ref("provenance.json"),
            "signature_ref": None, "signing_identity": key_id, "install_notes_ref": ref("install-notes.md")})
    manifest = {
        "schema_version": 1, "kind": "khan-release-manifest", "release_id": release_id, "created_at_utc": created_at, "previous_release_id": previous, "channel": "private-candidate",
        "source": {"khan_commit": commit, "spec_revision": commit, "design_revision_public_id": f"private-design-{commit[:12]}", "language_version": "0.1.0-experimental",
                   "toolchain_pins": toolchain, "dependency_lock_digest": rc.sha256_hex(lock)},
        "targets": [{"target_id": TARGET_ID, "kind": "native-cpu", "language_profile_id": "legacy", "host_os_arch_or_browser_engine": "x86_64-unknown-linux-gnu (glibc)",
                     "gpu_driver_or_adapter_kind": None, "support_state": "experimental",
                     "known_limitations": ["Private candidate: no profile is qualified; every Proposed ADR criterion not registered as covered counts as an open blocker.",
                                           "Reproducibility measured for this profile only on one host; the second build ran in a user namespace, not as another account.",
                                           "License texts are bundled byte-for-byte for every shipped component, but this is an inventory of observed licenses, not legal clearance: counsel review and the copyright holder are open."],
                     "qualification_summary_ref": None, "qualification_summary_digest": None}],
        "artifacts": entries, "claims": [], "web_dist": [],
        "docs_bundle": {"digest": json.loads((store_release / "meta/docs-example-report.json").read_text())["bundle_digest"], "schema_version": 1,
                        "example_test_report_digest": rc.sha256_hex((store_release / "meta/docs-example-report.json").read_bytes()), "compiler_commit": commit, "language_version": "0.1.0-experimental"},
        "qualification": {"conformance_corpus_ids_and_revs": [], "benchmark_protocol_rev": None, "scorecard_digest": None, "security_review_summary_ref": None, "open_release_blockers": open_blockers},
        "legal": {"code_license_spdx": CODE_LICENSE, "docs_license_spdx": DOCS_LICENSE, "artwork_license": "not-included-in-this-release",
                  "third_party_notices_digest": rr.sha256_file(store_release / "meta/third-party-notices.md")},
        "debug_policy": {"public_debug_artifacts": []}, "excluded_profiles": [
            {"target_id": "browser", "reason": "not part of this private native-CPU candidate"}, {"target_id": "native-gpu", "reason": "not part of this private native-CPU candidate"}],
    }
    if web_dists:
        manifest["targets"].append({
            "target_id": WEB_TARGET_ID, "kind": "browser", "language_profile_id": "legacy", "host_os_arch_or_browser_engine": "no browser engine is named or qualified by this entry",
            "gpu_driver_or_adapter_kind": None, "support_state": "experimental",
            "known_limitations": ["The web package bytes validate with the producer's own checks (manifest, file digests, Wasm modules against their declared feature sets); no browser, engine, feature set or host is qualified by this release.",
                                  "The web package directory is supplied by the packager: the manifest records its compiler version but cannot prove which compiler binary built it, and it is not covered by the two clean builds compared for the native binaries."],
            "qualification_summary_ref": None, "qualification_summary_digest": None})
        manifest["web_dist"] = [{"web_package_manifest_digest": d["web_package_manifest_digest"], "abi_version": d["abi_version"], "feature_sets": d["feature_sets"]} for d in web_dists]
        manifest["excluded_profiles"] = [p for p in manifest["excluded_profiles"] if p["target_id"] != "browser"]
    return manifest


def cmd_package(args) -> int:
    repro = json.loads(Path(args.repro).read_text())
    info = repro["commit"]
    if not repro.get("all_identical"):
        raise SystemExit("refusing to package: the two clean builds are not bit-for-bit identical (see the comparison in the reproducibility report)")
    commit = info["commit"]
    created_at = time.strftime("%Y-%m-%dT%H:%M:%S.000Z", time.gmtime(info["source_date_epoch"])) if args.created_at is None else args.created_at
    try:
        legal = rl.package_documents(commit, created_at=created_at, rustc_version=tool_pin("rustc", ["rustc", "--version"], "rustc")["version"])
    except rl.PackagingBlocked as blocked:
        raise SystemExit("refusing to package: license notices or SBOM cannot be produced from pinned bytes:\n  " + "\n  ".join(blocked.args[0])) from None
    store = Path(args.store).resolve()
    release_id = args.release_id
    release_dir = store / "releases" / release_id
    if release_dir.exists():
        raise SystemExit(f"release {release_id} already exists in the store")
    (release_dir / "meta").mkdir(parents=True)
    try:
        return package_into(args, repro, info, commit, created_at, legal, store, release_id, release_dir)
    except BaseException:
        shutil.rmtree(release_dir, ignore_errors=True)
        raise


def package_into(args, repro: dict, info: dict, commit: str, created_at: str, legal: dict[str, bytes], store: Path, release_id: str, release_dir: Path) -> int:
    artifacts = []
    build_a = repro["builds"]["a"]
    for name in rr.ARTIFACT_BINARIES:
        source = Path(build_a["outputs"][name]["path"])
        digest = rr.sha256_file(source)
        if digest != build_a["outputs"][name]["sha256"] or digest != repro["builds"]["b"]["outputs"][name]["sha256"]:
            raise SystemExit(f"{name} no longer matches the compared builds")
        artifacts.append({"name": name, "path": source, "media_type": EXECUTABLE_MEDIA, "sha256": digest, "size": source.stat().st_size})
    source = Path(repro["source_archive"]["path"])
    artifacts.append({"name": f"khan-source-{commit[:12]}.tar.gz", "path": source, "media_type": "application/gzip", "sha256": rr.sha256_file(source), "size": source.stat().st_size})
    web_dists = []
    staging = Path(args.work) / f"web-dist-archives-{release_id}"
    for directory in args.web_dist or []:
        staging.mkdir(parents=True, exist_ok=True)
        try:
            packed = rw.pack(Path(directory).resolve(), staging / f"pending-{len(web_dists)}.tar")
        except rw.WebDistError as error:
            raise SystemExit(f"refusing to package: web-dist {directory}: {error}") from None
        if any(d["web_package_manifest_digest"] == packed["web_package_manifest_digest"] for d in web_dists):
            raise SystemExit("refusing to package: the same web package was given twice")
        final = staging / packed["archive_name"]
        (staging / f"pending-{len(web_dists)}.tar").rename(final)
        web_dists.append(packed)
        artifacts.append({"name": packed["archive_name"], "path": final, "media_type": rw.WEB_DIST_MEDIA, "sha256": packed["sha256"], "size": packed["size"], "target_id": WEB_TARGET_ID})
    for item in artifacts:
        destination = release_dir.parent.parent / f"releases/{release_id}/{item.get('target_id', TARGET_ID)}/{item['name']}@sha256-{item['sha256']}"
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(item["path"], destination)
    meta = release_dir / "meta"
    for name, data in legal.items():
        (meta / name).write_bytes(data)
    (meta / "install-notes.md").write_text("# Install notes (private candidate)\n\nVerify with `tools/release.py verify` against a separately delivered trust store, then install into a scratch prefix with\n`release.py install --prefix P --store S --release-id ID --trust T`. Installation is offline. `khan` locates its source checkout for the shared Wasm runtime\nbuild through `KHAN_SOURCE_ROOT`; the installed binary does not embed the build checkout path. No network access and no compiler\nor LLVM library is needed to run AOT output (see docs/spec/release-qualification.md).\n")
    khan_binary = Path(build_a["outputs"]["khan"]["path"])
    docs = rd.docs_example_report(commit, khan_binary, Path(args.work) / "docs-run", ROOT)
    (meta / "docs-example-report.json").write_text(json.dumps(docs, indent=1, sort_keys=True) + "\n")
    (meta / "provenance.json").write_text(json.dumps({
        "kind": "khan-build-provenance", "schema_version": 1, "builder": "local private-period builder on one host; no isolated or hosted builder, no SLSA level is claimed",
        "source": {"khan_commit": commit, "source_date_epoch": info["source_date_epoch"]}, "reproducibility_report_sha256": rc.sha256_hex(Path(args.repro).read_bytes()),
        "build_environments": {k: {"base": v["base"], "environment": v["environment"], "command": v["command"], "uid_in_build": v["uid_in_build"]} for k, v in repro["builds"].items()},
        "web_dists": [{"web_package_manifest_digest": d["web_package_manifest_digest"], "build_id": d["build_id"], "package_name": d["package_name"], "compiler_version": d["compiler_version"], "archive": d["archive_name"]} for d in web_dists],
        "artifact_digests": {i["name"]: i["sha256"] for i in artifacts}}, indent=1, sort_keys=True) + "\n")
    manifest = build_manifest(commit, release_id, args.previous, release_dir, artifacts, KEY_ID, created_at=created_at, web_dists=web_dists)
    incomplete = rv.completeness_failures(store, manifest)
    if incomplete:
        raise SystemExit("refusing to package: the release is incomplete:\n  " + "\n  ".join(incomplete))
    manifest_bytes = rc.canonical_bytes(manifest)
    signature = rc.sign_detached(manifest_bytes, key_id=KEY_ID, role="release", private_path=Path(args.key))
    (release_dir / "manifest.json").write_bytes(manifest_bytes)
    (release_dir / "manifest.sig.json").write_bytes(rc.canonical_bytes(signature))
    print(json.dumps({"release_id": release_id, "manifest_sha256": rc.sha256_hex(manifest_bytes), "artifacts": {i["name"]: i["sha256"] for i in artifacts}, "open_release_blockers": manifest["qualification"]["open_release_blockers"]}))
    return 0


# ---------------------------------------------------------------- verify / install

def load_release(store: Path, release_id: str) -> tuple[Path, Path]:
    directory = store / "releases" / release_id
    return directory / "manifest.json", directory / "manifest.sig.json"


def load_trust(path: str) -> dict:
    return rc.parse_contract(Path(path).read_bytes(), "khan-trust-store")


def cmd_verify(args) -> int:
    store = Path(args.store).resolve()
    manifest_path, signature_path = load_release(store, args.release_id)
    try:
        _, report = rv.verify_release(store, manifest_path.read_bytes(), signature_path.read_bytes(), load_trust(args.trust), require_complete=not args.bytes_only)
    except rc.ContractError as error:
        print(json.dumps({"ok": False, "error": str(error)}))
        return 1
    sys.stdout.write(rv.report_bytes(report).decode())
    return 0 if report["ok"] else 1


def cmd_install(args) -> int:
    store = Path(args.store).resolve()
    manifest_path, signature_path = load_release(store, args.release_id)
    try:
        result = ri.install(Path(args.prefix), store, manifest_path, signature_path, load_trust(args.trust), upgrade=args.command == "upgrade", bytes_only=args.bytes_only)
    except (ri.InstallError, rc.ContractError) as error:
        print(json.dumps({"ok": False, "error": str(error)}))
        return 1
    if result["bytes_only"]:
        sys.stderr.write(f"WARNING: --bytes-only: {result['release_id']} was installed without completeness checks; {len(result['completeness_failures'])} completeness failure(s) were bypassed\n")
    print(json.dumps(result))
    return 0


def cmd_prefix(args) -> int:
    trust = load_trust(args.trust)
    try:
        if args.command == "rollback":
            result = ri.rollback(Path(args.prefix), trust)
        elif args.command == "uninstall":
            result = ri.uninstall(Path(args.prefix), trust, release_id=args.release_id)
        elif args.command == "downgrade-state":
            result = {"ok": True, "record": ri.write_state_v1(Path(args.prefix), trust), "window_ends_at": ri.V1_WINDOW_ENDS_AT}
        else:
            result = ri.doctor(Path(args.prefix), trust)
    except (ri.InstallError, rc.ContractError) as error:
        print(json.dumps({"ok": False, "error": str(error)}))
        return 1
    print(json.dumps(result))
    return 0 if result.get("ok", True) else 1


def cmd_policy(args) -> int:
    return rp.main(args.roots)


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    p = sub.add_parser("keygen"); p.add_argument("--key-dir", required=True); p.add_argument("--trust-out", required=True)
    p.add_argument("--not-before", default="2026-11-01T00:00:00.000Z"); p.add_argument("--not-after", default="2027-11-01T00:00:00.000Z"); p.set_defaults(fn=cmd_keygen)
    p = sub.add_parser("repro"); p.add_argument("--commit", required=True); p.add_argument("--work", required=True); p.add_argument("--out", required=True)
    p.add_argument("--stagger-seconds", type=float, default=45.0); p.set_defaults(fn=cmd_repro)
    p = sub.add_parser("package"); p.add_argument("--repro", required=True); p.add_argument("--store", required=True); p.add_argument("--work", required=True)
    p.add_argument("--key", required=True); p.add_argument("--release-id", required=True); p.add_argument("--previous"); p.add_argument("--created-at")
    p.add_argument("--web-dist", action="append", help="a built web-dist directory (khan build --target wasm32-web --wasm-feature-sets); repeatable; validated and linked into web_dist"); p.set_defaults(fn=cmd_package)
    p = sub.add_parser("verify"); p.add_argument("--store", required=True); p.add_argument("--release-id", required=True); p.add_argument("--trust", required=True)
    p.add_argument("--bytes-only", action="store_true", help="check signature and bytes only; skip the notices/SBOM/docs/provenance completeness checks"); p.set_defaults(fn=cmd_verify)
    for name in ("install", "upgrade"):
        p = sub.add_parser(name); p.add_argument("--prefix", required=True); p.add_argument("--store", required=True); p.add_argument("--release-id", required=True); p.add_argument("--trust", required=True)
        p.add_argument("--bytes-only", action="store_true", help="rehearsal of a historical candidate only: accept a release that is signed and byte-correct but incomplete (logged)"); p.set_defaults(fn=cmd_install)
    for name in ("rollback", "uninstall", "doctor", "downgrade-state"):
        p = sub.add_parser(name); p.add_argument("--prefix", required=True); p.add_argument("--trust", required=True)
        if name == "uninstall":
            p.add_argument("--release-id")
        p.set_defaults(fn=cmd_prefix)
    p = sub.add_parser("policy"); p.add_argument("roots", nargs="+"); p.set_defaults(fn=cmd_policy)
    args = parser.parse_args(argv)
    return args.fn(args)


if __name__ == "__main__":
    raise SystemExit(main())
