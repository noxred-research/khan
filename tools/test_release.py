"""Tests for the release flow: contracts, signing, verification, install/upgrade/rollback, migration, policy, reproducibility."""
import copy
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from datetime import datetime, timezone
from pathlib import Path
from unittest.mock import patch
import tomllib

import release as rel
import release_contract as rc
import release_docs as rd
import release_install as ri
import release_legal as rl
import release_policy as rp
import release_repro as rr
import release_verify as rv
import release_webdist as rw

ROOT = Path(__file__).resolve().parents[1]
WORKSPACE = ROOT.parent  # optional integrated workspace: infrastructure checkout and planning files
NOW = datetime(2026, 11, 14, 12, 0, tzinfo=timezone.utc)
T0, T1, T2 = "2026-11-10T00:00:00.000Z", "2026-11-11T00:00:00.000Z", "2026-11-12T00:00:00.000Z"
FIXTURES = Path(__file__).resolve().parent / "fixtures/release"


class Keys:
    def __init__(self, directory: Path, name="release-1"):
        self.private, self.public = directory / f"{name}.key", directory / f"{name}.pub"
        rc.generate_keypair(self.private, self.public)
        self.trust = rc.trust_store_for(self.public, key_id=name, role="release", not_before="2026-01-01T00:00:00.000Z", not_after="2027-01-01T00:00:00.000Z")
        self.key_id = name


def make_release(store: Path, keys: Keys, release_id: str, *, previous=None, created=T0, payload=b"khan binary v1\n", extra_tool=False, tamper=None) -> None:
    """A complete, valid, signed release in `store` (bytes only; synthetic payloads)."""
    directory = store / "releases" / release_id
    meta = directory / "meta"
    meta.mkdir(parents=True)
    (meta / "sbom.cdx.json").write_text("{}\n")
    (meta / "provenance.json").write_text("{}\n")
    (meta / "install-notes.md").write_text("notes\n")
    (meta / "third-party-notices.md").write_text("notices\n")
    (meta / "docs-example-report.json").write_text("{}\n")
    ref = lambda n: {"path": f"releases/{release_id}/meta/{n}", "sha256": rr.sha256_file(meta / n)}
    artifacts = [("khan", rv.sha256_file, payload, ri.EXECUTABLE_MEDIA)] + ([("khan-tool", None, payload + b"tool", ri.EXECUTABLE_MEDIA)] if extra_tool else []) + [("khan-source.tar.gz", None, b"source-" + release_id.encode(), "application/gzip")]
    entries = []
    for name, _, data, media in artifacts:
        digest = rc.sha256_hex(data)
        key = f"releases/{release_id}/target-a/{name}@sha256-{digest}"
        path = store / key
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        entries.append({"name": name, "target_id": "target-a", "object_key": key, "media_type": media, "size_bytes": len(data), "sha256": digest, "license_ids": ["Apache-2.0 WITH LLVM-exception"],
                        "sbom_ref": ref("sbom.cdx.json"), "provenance_ref": ref("provenance.json"), "signature_ref": None, "signing_identity": keys.key_id, "install_notes_ref": ref("install-notes.md")})
    commit = "b" * 40
    manifest = {"schema_version": 1, "kind": "khan-release-manifest", "release_id": release_id, "created_at_utc": created, "previous_release_id": previous, "channel": "private-candidate",
                "source": {"khan_commit": commit, "spec_revision": commit, "design_revision_public_id": "d", "language_version": "0.1", "toolchain_pins": [{"name": "rustc", "version": "1.97.1", "sha256": "a" * 64}], "dependency_lock_digest": "c" * 64},
                "targets": [{"target_id": "target-a", "kind": "native-cpu", "language_profile_id": "legacy", "host_os_arch_or_browser_engine": "x86_64", "gpu_driver_or_adapter_kind": None, "support_state": "experimental",
                             "known_limitations": [], "qualification_summary_ref": None, "qualification_summary_digest": None}],
                "artifacts": entries, "claims": [], "web_dist": [],
                "docs_bundle": {"digest": "d" * 64, "schema_version": 1, "example_test_report_digest": rr.sha256_file(meta / "docs-example-report.json"), "compiler_commit": commit, "language_version": "0.1"},
                "qualification": {"conformance_corpus_ids_and_revs": [], "benchmark_protocol_rev": None, "scorecard_digest": None, "security_review_summary_ref": None, "open_release_blockers": 3},
                "legal": {"code_license_spdx": "Apache-2.0 WITH LLVM-exception", "docs_license_spdx": "CC-BY-4.0", "artwork_license": "none", "third_party_notices_digest": rr.sha256_file(meta / "third-party-notices.md")},
                "debug_policy": {"public_debug_artifacts": []}, "excluded_profiles": []}
    data = rc.canonical_bytes(manifest)
    signature = rc.sign_detached(data, key_id=keys.key_id, role="release", private_path=keys.private)
    (directory / "manifest.json").write_bytes(data)
    (directory / "manifest.sig.json").write_bytes(rc.canonical_bytes(signature))
    if tamper:
        tamper(store, directory, manifest)


class Base(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="khan-release-test-")
        self.addCleanup(self.temp.cleanup)
        self.dir = Path(self.temp.name)
        (self.dir / "keys-dir").mkdir()
        self.keys = Keys(self.dir / "keys-dir")
        self.store = self.dir / "store"
        self.prefix = self.dir / "prefix"

    def paths(self, release_id, store=None):
        directory = (store or self.store) / "releases" / release_id
        return directory / "manifest.json", directory / "manifest.sig.json"

    def install(self, release_id, **kwargs):
        m, s = self.paths(release_id)
        kwargs.setdefault("bytes_only", True)      # synthetic releases carry placeholder meta files; completeness is tested separately
        return ri.install(self.prefix, self.store, m, s, self.keys.trust, now=NOW, **kwargs)


class ContractTests(Base):
    def test_schemas_equal_the_infrastructure_producer_copies(self):
        infra = WORKSPACE / "infrastructure/schemas/v1"
        if not infra.is_dir():
            self.skipTest("infrastructure checkout absent")
        for name in ("khan-release-manifest", "khan-detached-signature", "khan-trust-store", "khan-docs-bundle", "khan-example-report"):
            self.assertEqual((rc.SCHEMA_DIR / f"{name}.schema.json").read_bytes(), (infra / f"{name}.schema.json").read_bytes(), name)

    def test_docs_bundle_manifest_and_example_report_shapes_the_khan_exporter_writes_are_checked(self):
        commit, digest = "b" * 40, "a" * 64
        report = {"schema_version": 1, "kind": "khan-example-report", "compiler_commit": commit, "status": "passed",
                  "examples": [{"id": "scalar", "status": "passed", "source_path": "examples/scalar.kh"}]}
        manifest = {"schema_version": 1, "kind": "khan-docs-bundle", "release_id": "local-language-0123456789ab", "compiler_commit": commit,
                    "language_version": "experiment-0", "files": [{"path": "intro.md", "sha256": digest}], "example_test_report": {"path": "examples.json", "sha256": digest}}
        rc.validate_contract(manifest, "khan-docs-bundle")
        rc.validate_contract({**report, "status": "not_run", "examples": []}, "khan-example-report")
        rc.validate_contract(report, "khan-example-report")
        for broken in ({**report, "examples": []}, {**report, "examples": [{**report["examples"][0], "status": "failed"}]},
                       {**report, "examples": [report["examples"][0], dict(report["examples"][0])]}):
            with self.assertRaises(rc.ContractError):
                rc.validate_contract(broken, "khan-example-report")
        mutations = {
            "unknown field": lambda m: m.update(approval={}),
            "future schema version": lambda m: m.update(schema_version=2),
            "moving ref instead of a commit": lambda m: m.update(compiler_commit="main"),
            "corrupt file digest": lambda m: m["files"][0].update(sha256="no"),
            "path escape": lambda m: m["files"][0].update(path="../secret"),
            "absolute path": lambda m: m["files"][0].update(path="/secret"),
            "missing report pin": lambda m: m.pop("example_test_report"),
            "duplicate file": lambda m: m["files"].append(dict(m["files"][0])),
        }
        for name, mutate in mutations.items():
            broken = copy.deepcopy(manifest)
            mutate(broken)
            with self.subTest(name), self.assertRaises(rc.ContractError):
                rc.validate_contract(broken, "khan-docs-bundle")

    def test_manifest_object_identity_and_blockers_are_checked(self):
        make_release(self.store, self.keys, "r1")
        manifest = json.loads(self.paths("r1")[0].read_bytes())
        rc.validate_contract(manifest)
        for edit in (lambda m: m["artifacts"][0].update(object_key="releases/r1/target-a/khan@sha256-" + "0" * 64), lambda m: m["artifacts"][0].update(target_id="nope"),
                     lambda m: m["targets"][0].update(support_state="qualified"), lambda m: m.update(extra=1), lambda m: m["docs_bundle"].update(compiler_commit="a" * 40)):
            broken = copy.deepcopy(manifest); edit(broken)
            with self.assertRaises(rc.ContractError):
                rc.validate_contract(broken)

    @unittest.skipUnless(shutil.which("node") and (WORKSPACE / "infrastructure/src/crypto.mjs").is_file(), "node and infrastructure required")
    def test_canonical_bytes_and_signatures_interoperate_with_infrastructure(self):
        make_release(self.store, self.keys, "r1")
        manifest_path, signature_path = self.paths("r1")
        manifest = json.loads(manifest_path.read_bytes())
        script = """import {readFileSync} from 'node:fs';import {freezeContract,verifyDetached,signDetached} from %s;
const [m,s,t,key]=process.argv.slice(1);const manifest=JSON.parse(readFileSync(m));const frozen=freezeContract(manifest);
const trust=JSON.parse(readFileSync(t));const out={frozen:frozen.toString('base64'),
verified:verifyDetached(frozen,JSON.parse(readFileSync(s)),trust,'release',{now:new Date('2026-11-14T12:00:00Z')}).key_id};
const sig=signDetached(frozen,{keyId:'release-1',role:'release',privateKey:readFileSync(key)});out.node_signature=sig;console.log(JSON.stringify(out));""" % json.dumps((WORKSPACE / "infrastructure/src/crypto.mjs").as_uri())
        trust_file = self.dir / "trust.json"
        trust_file.write_bytes(rc.canonical_bytes(self.keys.trust))
        result = subprocess.run(["node", "--input-type=module", "-e", script, str(manifest_path), str(signature_path), str(trust_file), str(self.keys.private)], capture_output=True, text=True, timeout=120)
        self.assertEqual(result.returncode, 0, result.stderr)
        out = json.loads(result.stdout)
        import base64
        self.assertEqual(base64.b64decode(out["frozen"]), manifest_path.read_bytes())        # byte-identical canonical form
        self.assertEqual(out["verified"], "release-1")                                       # Python signature accepted by node
        self.assertEqual(rc.verify_detached(manifest_path.read_bytes(), out["node_signature"], self.keys.trust, "release", now=NOW)["key_id"], "release-1")  # node signature accepted by Python

    def test_private_key_files_are_exclusive_and_mode_0600(self):
        mode = os.stat(self.keys.private).st_mode & 0o777
        self.assertEqual(mode, 0o600)
        with self.assertRaises(rc.ContractError):
            rc.generate_keypair(self.keys.private, self.keys.public)

    def test_keygen_refuses_a_destination_inside_the_repository(self):
        with self.assertRaises(SystemExit):
            rel.cmd_keygen(type("A", (), {"key_dir": str(ROOT / "tools/never-here"), "trust_out": "x", "not_before": "", "not_after": ""})())
        self.assertFalse((ROOT / "tools/never-here").exists())


class VerifyTests(Base):
    def verify(self, release_id="r1", trust=None, store=None):
        m, s = self.paths(release_id, store)
        return rv.verify_release(store or self.store, m.read_bytes(), s.read_bytes(), trust or self.keys.trust, now=NOW)

    def test_valid_release_verifies_and_the_report_makes_no_qualification_claim(self):
        make_release(self.store, self.keys, "r1")
        manifest, report = self.verify()
        self.assertTrue(report["ok"]); self.assertEqual(report["failures"], [])
        self.assertFalse(report["qualification"]); self.assertFalse(report["publication_authorized"])
        self.assertTrue(all(item["ok"] for item in report["files"]))

    def test_tampered_artifact_is_reported_with_both_digests(self):
        def tamper(store, directory, manifest):
            (store / manifest["artifacts"][0]["object_key"]).write_bytes(b"evil")
        make_release(self.store, self.keys, "r1", tamper=tamper)
        _, report = self.verify()
        self.assertFalse(report["ok"]); self.assertIn("digest mismatch", report["failures"][0])

    def test_wrong_trust_role_revocation_and_expiry_fail_closed(self):
        make_release(self.store, self.keys, "r1")
        (self.dir / "other").mkdir()
        other = Keys(self.dir / "other", "release-1")
        with self.assertRaises(rc.ContractError):
            self.verify(trust=other.trust)
        for edit in (lambda t: t["keys"][0].update(revoked=True), lambda t: t["keys"][0].update(not_after="2026-11-01T00:00:00.000Z"), lambda t: t["keys"][0].update(role="owner")):
            trust = copy.deepcopy(self.keys.trust); edit(trust)
            with self.assertRaises(rc.ContractError):
                self.verify(trust=trust)

    def test_unsupported_manifest_version_fails_closed_before_any_artifact_is_read(self):
        make_release(self.store, self.keys, "r1")
        future = FIXTURES / "manifest-future-v2.json"
        with self.assertRaisesRegex(rc.ContractError, "unsupported manifest schema_version 2"):
            rv.verify_manifest_bytes(future.read_bytes(), self.paths("r1")[1].read_bytes(), self.keys.trust, now=NOW)

    def test_noncanonical_bytes_symlinked_artifacts_and_duplicate_keys_are_refused(self):
        make_release(self.store, self.keys, "r1")
        manifest_bytes, signature_bytes = (p.read_bytes() for p in self.paths("r1"))
        spaced = json.dumps(json.loads(manifest_bytes), indent=1).encode()
        signature = rc.sign_detached(spaced, key_id=self.keys.key_id, role="release", private_path=self.keys.private)
        with self.assertRaisesRegex(rc.ContractError, "canonical"):
            rv.verify_manifest_bytes(spaced, rc.canonical_bytes(signature), self.keys.trust, now=NOW)
        with self.assertRaises(rc.ContractError):
            rc.parse_contract(b'{"schema_version":1,"schema_version":1}', "khan-release-manifest")
        manifest = json.loads(manifest_bytes)
        artifact = self.store / manifest["artifacts"][0]["object_key"]
        data = artifact.read_bytes(); artifact.unlink(); (self.dir / "elsewhere").write_bytes(data); artifact.symlink_to(self.dir / "elsewhere")
        _, report = self.verify()
        self.assertFalse(report["ok"]); self.assertIn("symlink", report["failures"][0])

    def test_missing_third_party_notices_fail_verification(self):
        make_release(self.store, self.keys, "r1")
        (self.store / "releases/r1/meta/third-party-notices.md").unlink()
        self.assertFalse(self.verify()[1]["ok"])

    def test_verification_needs_no_key_material_from_the_store(self):
        make_release(self.store, self.keys, "r1")
        self.assertFalse(any(p.suffix in (".pem", ".key") for p in self.store.rglob("*")))


class InstallTests(Base):
    def chain(self):
        make_release(self.store, self.keys, "r1", created=T0)
        make_release(self.store, self.keys, "r2", previous="r1", created=T1, payload=b"khan binary v2\n")
        make_release(self.store, self.keys, "r3", previous="r2", created=T2, payload=b"khan binary v3\n", extra_tool=True)

    def current_text(self):
        return (self.prefix / "bin/khan").read_text()

    def test_install_upgrade_rollback_uninstall_cycle(self):
        self.chain()
        self.assertEqual(self.install("r1")["operation"], "install")
        self.assertEqual(self.current_text(), "khan binary v1\n"); self.assertTrue(os.access(self.prefix / "bin/khan", os.X_OK))
        self.assertEqual(self.install("r2", upgrade=True)["previous"], "r1")
        self.assertEqual(self.current_text(), "khan binary v2\n")
        self.assertEqual(self.install("r3", upgrade=True)["operation"], "upgrade")
        self.assertTrue((self.prefix / "bin/khan-tool").is_symlink())
        self.assertEqual(ri.rollback(self.prefix, self.keys.trust, now=NOW)["release_id"], "r2")
        self.assertEqual(self.current_text(), "khan binary v2\n")
        self.assertTrue(ri.doctor(self.prefix, self.keys.trust, now=NOW)["ok"])
        ri.uninstall(self.prefix, self.keys.trust, release_id="r3", now=NOW)
        self.assertFalse((self.prefix / "releases/r3").exists())
        with self.assertRaisesRegex(ri.InstallError, "current"):
            ri.uninstall(self.prefix, self.keys.trust, release_id="r2", now=NOW)
        ri.uninstall(self.prefix, self.keys.trust, now=NOW)
        self.assertEqual(sorted(p.name for p in self.prefix.iterdir()), [])

    def test_a_failed_install_leaves_the_prefix_untouched(self):
        self.chain()
        self.install("r1")
        before = {p.relative_to(self.prefix).as_posix(): p.read_bytes() if p.is_file() and not p.is_symlink() else os.readlink(p) if p.is_symlink() else None for p in self.prefix.rglob("*")}
        with self.assertRaisesRegex(ri.InstallError, "injected"):
            self.install("r2", upgrade=True, fail_after_staging=True)
        after = {p.relative_to(self.prefix).as_posix(): p.read_bytes() if p.is_file() and not p.is_symlink() else os.readlink(p) if p.is_symlink() else None for p in self.prefix.rglob("*")}
        leftovers = {k for k in after if "partial" in k}
        self.assertEqual({k: v for k, v in after.items() if k not in leftovers and not k.startswith("releases/.r2")}, before)
        self.assertEqual(self.current_text(), "khan binary v1\n")
        self.install("r2", upgrade=True)             # a clean retry succeeds over the leftover staging directory
        self.assertEqual(self.current_text(), "khan binary v2\n")

    def test_tampered_artifact_is_refused_before_anything_is_written(self):
        def tamper(store, directory, manifest):
            (store / manifest["artifacts"][0]["object_key"]).write_bytes(b"evil")
        make_release(self.store, self.keys, "r1", tamper=tamper)
        with self.assertRaisesRegex(ri.InstallError, "verification failed"):
            self.install("r1")
        self.assertFalse((self.prefix / "releases/r1").exists()); self.assertFalse((self.prefix / "state.json").exists())

    def test_upgrade_chain_downgrade_and_replay_are_refused(self):
        self.chain()
        self.install("r1")
        with self.assertRaisesRegex(ri.InstallError, "chain broken"):
            self.install("r3", upgrade=True)
        with self.assertRaisesRegex(ri.InstallError, "use upgrade"):
            self.install("r2")
        self.install("r2", upgrade=True)
        with self.assertRaisesRegex(ri.InstallError, "already installed"):
            self.install("r2", upgrade=True)
        make_release(self.store, self.keys, "old", previous="r2", created="2026-01-01T00:00:00.000Z")
        with self.assertRaisesRegex(ri.InstallError, "not newer"):
            self.install("old", upgrade=True)

    def test_rollback_refuses_when_the_previous_release_was_modified(self):
        self.chain()
        self.install("r1"); self.install("r2", upgrade=True)
        victim = self.prefix / "releases/r1/bin/khan"
        os.chmod(victim, 0o755); victim.write_bytes(b"modified")
        with self.assertRaisesRegex(ri.InstallError, "does not match"):
            ri.rollback(self.prefix, self.keys.trust, now=NOW)
        self.assertEqual(self.current_text(), "khan binary v2\n")
        self.assertFalse(ri.doctor(self.prefix, self.keys.trust, now=NOW)["ok"])

    def test_nothing_to_roll_back_and_nothing_to_upgrade(self):
        self.chain()
        with self.assertRaisesRegex(ri.InstallError, "nothing"):
            ri.rollback(self.prefix, self.keys.trust, now=NOW)
        with self.assertRaisesRegex(ri.InstallError, "nothing is installed"):
            self.install("r2", upgrade=True)

    @unittest.skipUnless(shutil.which("unshare"), "unshare required")
    def test_installation_runs_with_no_network_namespace(self):
        self.chain()
        trust_file = self.dir / "trust.json"; trust_file.write_bytes(rc.canonical_bytes(self.keys.trust))
        probe = subprocess.run(["unshare", "--user", "--net", "--map-root-user", "true"], capture_output=True)
        if probe.returncode != 0:
            self.skipTest("user+network namespaces unavailable")
        base = ["unshare", "--user", "--net", "--map-root-user", sys.executable, str(Path(rel.__file__).resolve())]
        for command in (["install", "--release-id", "r1"], ["upgrade", "--release-id", "r2"]):
            result = subprocess.run([*base, command[0], "--prefix", str(self.prefix), "--store", str(self.store), "--release-id", command[2], "--trust", str(trust_file), "--bytes-only"], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.current_text(), "khan binary v2\n")


class MigrationTests(Base):
    def v1_prefix(self):
        make_release(self.store, self.keys, "r1", created=T0)
        make_release(self.store, self.keys, "r2", previous="r1", created=T1, payload=b"khan binary v2\n")
        self.install("r1"); self.install("r2", upgrade=True)
        fixture = json.loads((FIXTURES / "install-state-v1.json").read_text())
        fixture["current"], fixture["releases"] = "r2", ["r1", "r2"]
        (self.prefix / "state.json").write_text(json.dumps(fixture))

    def test_schema1_install_record_migrates_after_reverifying_stored_manifests(self):
        self.v1_prefix()
        state = ri.read_state(self.prefix, self.keys.trust, now=NOW)
        self.assertEqual((state["schema_version"], state["current"], state["history"]), (2, "r2", ["r1"]))
        self.assertTrue(all(len(r["files"]) == 2 and r["manifest_schema_version"] == 1 for r in state["releases"]))
        self.assertEqual(ri.rollback(self.prefix, self.keys.trust, now=NOW)["release_id"], "r1")
        self.assertEqual(json.loads((self.prefix / "state.json").read_text())["schema_version"], 2)

    def test_the_schema1_window_is_bounded_by_the_registry_predecessor_record(self):
        registry = WORKSPACE / "infrastructure/contracts/registry.json"
        if not registry.is_file():
            self.skipTest("infrastructure registry absent (split checkout)")
        entry = next(c for c in json.loads(registry.read_text())["contracts"] if c["kind"] == "khan-install-state")
        self.assertEqual(entry["predecessor"]["window_ends_at"], ri.V1_WINDOW_ENDS_AT)
        self.assertEqual((entry["schema_version"], entry["predecessor"]["schema_version"], entry["predecessor"]["insecure"]), (2, 1, False))

    def test_schema1_is_refused_with_a_typed_error_after_the_window_and_schema2_is_not_affected(self):
        self.v1_prefix()
        late = datetime(2027, 2, 1, 0, 0, tzinfo=timezone.utc)
        before = (self.prefix / "state.json").read_bytes()
        with self.assertRaisesRegex(ri.InstallStateWindowClosed, "transition window ended at 2027-02-01T00:00:00.000Z"):
            ri.read_state(self.prefix, self.keys.trust, now=late)
        with self.assertRaises(ri.InstallStateWindowClosed):
            ri.read_state(self.prefix, now=late)     # the window is checked before anything else, including the missing trust store
        self.assertIsInstance(ri.InstallStateWindowClosed("x"), ri.InstallError)
        self.assertEqual((self.prefix / "state.json").read_bytes(), before)
        self.assertEqual(ri.read_state(self.prefix, self.keys.trust, now=NOW)["schema_version"], 2)
        ri._write_state(self.prefix, ri.read_state(self.prefix, self.keys.trust, now=NOW))
        self.assertEqual(ri.read_state(self.prefix, self.keys.trust, now=late)["current"], "r2")     # a schema 2 record is unaffected

    def test_install_and_upgrade_refuse_a_schema1_record_after_the_window_and_leave_it_unchanged(self):
        self.v1_prefix()
        late = datetime(2027, 3, 1, tzinfo=timezone.utc)
        make_release(self.store, self.keys, "r3", previous="r2", created=T2, payload=b"khan binary v3\n")
        before = (self.prefix / "state.json").read_bytes()
        with self.assertRaises(ri.InstallStateWindowClosed):
            ri.install(self.prefix, self.store, *self.paths("r3"), self.keys.trust, upgrade=True, bytes_only=True, now=late)
        self.assertEqual((self.prefix / "state.json").read_bytes(), before)

    def test_migration_works_both_ways_inside_the_window_and_round_trips(self):
        self.v1_prefix()
        original = json.loads((self.prefix / "state.json").read_text())
        v2 = ri.read_state(self.prefix, self.keys.trust, now=NOW)
        record = ri.downgrade_state_v1(v2, now=NOW)
        self.assertEqual(record, original)                                  # v1 -> v2 -> v1 is exact
        rc_check = {"schema_version": 1, "kind": "khan-install-state", "current": "r2", "releases": ["r1", "r2"]}
        self.assertEqual(record, rc_check)
        written = ri.write_state_v1(self.prefix, self.keys.trust, now=NOW)
        self.assertEqual(json.loads((self.prefix / "state.json").read_text()), written)
        again = ri.read_state(self.prefix, self.keys.trust, now=NOW)         # v2 -> v1 -> v2 keeps identity, history and file digests
        self.assertEqual((again["current"], again["history"]), (v2["current"], v2["history"]))
        strip = lambda state: [{k: v for k, v in release.items() if k != "installed_at_utc"} for release in state["releases"]]
        self.assertEqual(strip(again), strip(v2))
        self.assertEqual(ri.rollback(self.prefix, self.keys.trust, now=NOW)["release_id"], "r1")

    def test_a_genuine_schema2_install_downgrades_and_a_state_schema1_cannot_represent_is_refused(self):
        make_release(self.store, self.keys, "r1", created=T0)
        make_release(self.store, self.keys, "r2", previous="r1", created=T1, payload=b"khan binary v2\n")
        self.install("r1"); self.install("r2", upgrade=True)
        state = ri.read_state(self.prefix, self.keys.trust, now=NOW)
        self.assertEqual(ri.downgrade_state_v1(state, now=NOW)["releases"], ["r1", "r2"])
        reordered = json.loads(json.dumps(state))
        reordered["history"] = ["r1", "r1"]
        with self.assertRaisesRegex(ri.InstallError, "cannot represent this rollback history"):
            ri.downgrade_state_v1(reordered, now=NOW)
        reordered["history"], reordered["current"] = [], "ghost"
        with self.assertRaisesRegex(ri.InstallError, "current release is not among"):
            ri.downgrade_state_v1(reordered, now=NOW)
        with self.assertRaises(rc.ContractError):
            ri.downgrade_state_v1({**state, "schema_version": 1}, now=NOW)

    def test_the_schema1_writer_is_refused_after_the_window_without_touching_the_record(self):
        make_release(self.store, self.keys, "r1", created=T0)
        self.install("r1")
        before = (self.prefix / "state.json").read_bytes()
        with self.assertRaisesRegex(ri.InstallStateWindowClosed, "writing a schema 1 install record"):
            ri.write_state_v1(self.prefix, self.keys.trust, now=datetime(2027, 2, 1, tzinfo=timezone.utc))
        self.assertEqual((self.prefix / "state.json").read_bytes(), before)

    def test_the_cli_downgrades_inside_the_window(self):
        import contextlib
        import io
        make_release(self.store, self.keys, "r1", created=T0)
        self.install("r1")
        trust = self.dir / "trust.json"
        trust.write_bytes(rc.canonical_bytes(self.keys.trust))
        out = io.StringIO()
        with contextlib.redirect_stdout(out), patch.object(ri, "V1_WINDOW_ENDS_AT", "2999-01-01T00:00:00.000Z"):
            self.assertEqual(rel.main(["downgrade-state", "--prefix", str(self.prefix), "--trust", str(trust)]), 0)
        result = json.loads(out.getvalue())
        self.assertEqual(result["record"], {"schema_version": 1, "kind": "khan-install-state", "current": "r1", "releases": ["r1"]})

    def test_schema1_migration_refuses_tampered_or_unsigned_history(self):
        self.v1_prefix()
        (self.prefix / "releases/r1/bin/khan").chmod(0o755); (self.prefix / "releases/r1/bin/khan").write_bytes(b"x")
        with self.assertRaisesRegex(ri.InstallError, "does not match its manifest"):
            ri.read_state(self.prefix, self.keys.trust, now=NOW)
        (self.prefix / "releases/r1/manifest.sig.json").unlink()
        with self.assertRaisesRegex(ri.InstallError, "missing"):
            ri.read_state(self.prefix, self.keys.trust, now=NOW)

    def test_schema1_without_trust_and_unknown_versions_are_refused(self):
        self.v1_prefix()
        with self.assertRaisesRegex(ri.InstallError, "needs a trust store"):
            ri.read_state(self.prefix, now=NOW)
        (self.prefix / "state.json").write_text(json.dumps({"schema_version": 3, "kind": "khan-install-state"}))
        with self.assertRaisesRegex(ri.InstallError, "unsupported install record"):
            ri.read_state(self.prefix, self.keys.trust)

    def test_future_manifest_fixture_cannot_be_installed(self):
        make_release(self.store, self.keys, "r1")
        directory = self.store / "releases/future"; directory.mkdir(parents=True)
        shutil.copyfile(FIXTURES / "manifest-future-v2.json", directory / "manifest.json"); shutil.copyfile(self.paths("r1")[1], directory / "manifest.sig.json")
        with self.assertRaisesRegex(rc.ContractError, "unsupported manifest schema_version"):
            ri.install(self.prefix, self.store, directory / "manifest.json", directory / "manifest.sig.json", self.keys.trust, now=NOW)
        self.assertFalse((self.prefix / "releases/future").exists())


WORKFLOW_TAG_PUBLISH = """
name: release
on:
  push:
    tags: ['v*']
jobs:
  publish:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@v4
      - run: gh release create $GITHUB_REF_NAME dist/*
"""
WORKFLOW_GUARDED = """
name: release candidate (fixture)
on:
  workflow_dispatch:
    inputs:
      qualification_report_sha256:
        required: true
        type: string
jobs:
  publish:
    if: github.ref == 'refs/heads/master'
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1
      - run: |
          curl -fsSLo tool.tgz https://example.invalid/tool.tgz
          echo "$TOOL_SHA256  tool.tgz" | sha256sum -c -
      - run: gh release create x
"""


class PolicyTests(unittest.TestCase):
    def scan(self, text):
        workflow, raw = None, text
        try:
            import yaml
            workflow = yaml.safe_load(text)
        except ImportError:
            self.skipTest("PyYAML required for YAML fixtures")
        return rp.scan_workflow(workflow, raw)

    def test_the_actual_repository_has_no_tag_publish_and_every_action_is_pinned(self):
        report = rp.scan_repository(ROOT)
        self.assertGreaterEqual(report["workflows_scanned"], 4)
        self.assertEqual(report["violations"], {})

    def test_tag_triggered_publish_is_a_violation_and_so_is_an_unpinned_action(self):
        findings = self.scan(WORKFLOW_TAG_PUBLISH)
        self.assertTrue(any(f.startswith("tag-triggered-publish") for f in findings), findings)
        self.assertTrue(any(f.startswith("unpinned-action: actions/checkout@v4") for f in findings), findings)
        self.assertTrue(any(f.startswith("tag-trigger") for f in findings))

    def test_tag_conditioned_step_publication_triggers_and_privileged_triggers_are_violations(self):
        conditioned = "on: workflow_dispatch\njobs:\n  j:\n    runs-on: x\n    steps:\n      - if: startsWith(github.ref, 'refs/tags/')\n        run: npm publish\n"
        self.assertTrue(any(f.startswith("tag-triggered-publish") for f in self.scan(conditioned)))
        self.assertTrue(any(f.startswith("publication-trigger") for f in self.scan("on: {release: {types: [published]}}\njobs: {}\n")))
        self.assertTrue(any(f.startswith("privileged-trigger") for f in self.scan("on: {workflow_run: {workflows: [a]}}\njobs: {}\n")))

    def test_guarded_release_workflow_still_flags_that_it_publishes_before_p016_t05_but_nothing_else(self):
        findings = self.scan(WORKFLOW_GUARDED)
        self.assertEqual(len(findings), 1, findings)
        self.assertIn("before P016-T05", findings[0])

    def test_release_workflow_requirements_each_fail_independently(self):
        cases = {
            "qualification_report_sha256": WORKFLOW_GUARDED.replace("qualification_report_sha256", "something_else"),
            "protected ref": WORKFLOW_GUARDED.replace("if: github.ref == 'refs/heads/master'", "if: always()"),
            "without a digest": WORKFLOW_GUARDED.replace('echo "$TOOL_SHA256  tool.tgz" | sha256sum -c -', "tar xf tool.tgz"),
            "unpinned install": WORKFLOW_GUARDED.replace("gh release create x", "gh release create x\n      - run: pip install requests"),
        }
        for needle, text in cases.items():
            self.assertTrue(any(needle in f for f in self.scan(text)), (needle, self.scan(text)))

    def test_pinned_forms_pass_and_docker_actions_need_a_digest(self):
        ok = "on: pull_request\njobs:\n  j:\n    runs-on: x\n    steps:\n      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1\n      - uses: ./local\n      - uses: docker://alpine@sha256:" + "a" * 64 + "\n"
        self.assertEqual(self.scan(ok), [])
        self.assertTrue(any("unpinned-action" in f for f in self.scan(ok.replace("@sha256:" + "a" * 64, ":3.20"))))

    def test_unparseable_workflow_fails_closed_and_directory_discovery_ignores_snapshots(self):
        self.assertTrue(any(f.startswith("unparseable-workflow") for f in rp.scan_workflow(None, "{{ not a workflow")))
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            for relative in (".github/workflows", "sub/ci/workflows", ".planning/x/ci/workflows", "node_modules/y/.github/workflows"):
                (root / relative).mkdir(parents=True); (root / relative / "w.yml").write_text(json.dumps({"on": {"push": {"tags": ["v*"]}}, "jobs": {}}))
            report = rp.scan_repository(root)
            self.assertEqual(sorted(report["violations"]), [".github/workflows/w.yml", "sub/ci/workflows/w.yml"])
            self.assertFalse(report["ok"])
            self.assertEqual(rp.main([str(root)]), 1)


class CleanRunTests(unittest.TestCase):
    def test_file_list_assertion_rejects_extra_and_compiler_files(self):
        import release_clean_run as crr
        libs = [Path("/lib64/libc.so.6"), Path("/lib64/ld-linux-x86-64.so.2")]
        crr.assert_file_list(["app/fixture", "lib64/libc.so.6", "lib64/ld-linux-x86-64.so.2"], libs)
        for extra in ("usr/lib/libLLVM-22.so", "usr/bin/khan", "etc/passwd", "lib64/libm.so.6"):
            with self.assertRaises(AssertionError):
                crr.assert_file_list(["app/fixture", "lib64/libc.so.6", extra], libs)

    @unittest.skipUnless(os.environ.get("KHAN_RELEASE_CLEAN_RUN_KHAN") and shutil.which("docker"), "set KHAN_RELEASE_CLEAN_RUN_KHAN to a khan binary (Docker and clang required)")
    def test_aot_fixture_runs_in_a_clean_container_image(self):
        import release_clean_run as crr
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(crr.main(["--khan", os.environ["KHAN_RELEASE_CLEAN_RUN_KHAN"], "--out", str(Path(d) / "r.json")]), 0)
            receipt = json.loads((Path(d) / "r.json").read_text())
            self.assertEqual(receipt["container_run"]["stdout"].strip(), "3816")
            self.assertTrue(receipt["ok"])


class ReproTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("clang") and shutil.which("readelf"), "clang required")
    def test_diff_report_localises_a_difference_to_the_section_and_strings(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            outputs = []
            for index, path in enumerate(("/home/alice/build/src", "/tmp/other/place/src")):
                source = root / f"p{index}.c"
                source.write_text(f'const char *where(void){{return "{path}";}}\nint main(void){{return where()[0];}}\n')
                output = root / f"p{index}"
                subprocess.run(["clang", "-O1", "-o", str(output), str(source)], check=True, capture_output=True)
                outputs.append(output)
            same = rr.diff_report(outputs[0], outputs[0])
            self.assertTrue(same["identical"])
            report = rr.diff_report(*outputs)
            self.assertFalse(report["identical"])
            sections = {s["section"]: s for s in report["elf"]["differing_sections"]}
            self.assertIn(".rodata", sections)
            self.assertIn("/home/alice/build/src", sections[".rodata"]["strings_only_in_a"])
            self.assertIn("/tmp/other/place/src", sections[".rodata"]["strings_only_in_b"])
            self.assertGreater(report["differing_byte_ranges"], 0)

    def test_source_archive_is_deterministic_across_time_and_location(self):
        with tempfile.TemporaryDirectory() as d:
            repo = Path(d) / "repo"; (repo / "src").mkdir(parents=True)
            (repo / "src/a.rs").write_text("fn main(){}\n"); (repo / "Cargo.toml").write_text("[package]\n")
            env = dict(os.environ, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@example.invalid", GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@example.invalid")
            for cmd in (["git", "init", "-q"], ["git", "add", "."], ["git", "commit", "-q", "-m", "x"]):
                subprocess.run(cmd, cwd=repo, env=env, check=True, capture_output=True)
            with patch.object(rr, "ROOT", repo):
                commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=repo, capture_output=True, text=True, check=True).stdout.strip()
                a = rr.source_archive(commit, Path(d) / "a.tar.gz", 1700000000)
                os.utime(repo / "src/a.rs", (5, 5))
                import time; time.sleep(1.1)
                b = rr.source_archive(commit, Path(d) / "b.tar.gz", 1700000000)
            self.assertEqual(rr.sha256_file(a), rr.sha256_file(b))

    def test_packaging_refuses_builds_that_are_not_identical(self):
        with tempfile.TemporaryDirectory() as d:
            repro = Path(d) / "repro.json"
            repro.write_text(json.dumps({"commit": {"commit": "a" * 40, "source_date_epoch": 1}, "all_identical": False}))
            args = type("A", (), {"repro": str(repro), "store": str(Path(d) / "s"), "work": d, "key": "k", "release_id": "x", "previous": None, "created_at": None})()
            with self.assertRaisesRegex(SystemExit, "not bit-for-bit identical"):
                rel.cmd_package(args)
            self.assertFalse((Path(d) / "s").exists())

    def test_committed_signed_manifests_verify_against_the_committed_trust_store(self):
        receipts = ROOT / "release/receipts-2026-11-14/releases"
        if not receipts.is_dir():
            self.skipTest("receipts not recorded yet")
        trust = rc.parse_contract((ROOT / "release/trust/private-test-trust-store.json").read_bytes(), "khan-trust-store")
        verified = 0
        for directory in sorted(receipts.iterdir()):
            manifest, signer = rv.verify_manifest_bytes((directory / "manifest.json").read_bytes(), (directory / "manifest.sig.json").read_bytes(), trust, now=NOW)
            self.assertEqual(signer["key_id"], "khan-private-test-release-1")
            self.assertEqual(manifest["claims"], []); self.assertEqual(manifest["targets"][0]["support_state"], "experimental")
            for ref in ("sbom.cdx.json", "provenance.json", "install-notes.md", "third-party-notices.md", "docs-example-report.json"):
                self.assertTrue((directory / "meta" / ref).is_file(), ref)
            self.assertEqual(manifest["legal"]["third_party_notices_digest"], rr.sha256_file(directory / "meta/third-party-notices.md"))
            verified += 1
        self.assertGreaterEqual(verified, 2)
        with self.assertRaises(rc.ContractError):          # the committed trust store must not accept a flipped byte
            first = next(iter(sorted(receipts.iterdir())))
            data = bytearray((first / "manifest.json").read_bytes()); data[20] ^= 1
            rv.verify_manifest_bytes(bytes(data), (first / "manifest.sig.json").read_bytes(), trust, now=NOW)

    def test_recorded_receipts_are_internally_consistent_if_present(self):
        receipts = ROOT / "release/receipts-2026-11-14"
        report = receipts / "reproducibility-after-fix.json"
        if not report.is_file():
            self.skipTest("receipts not recorded yet")
        data = json.loads(report.read_text())
        for name, entry in data["comparison"]["artifacts"].items():
            self.assertEqual(entry["identical"], entry["a_sha256"] == entry["b_sha256"], name)
        self.assertEqual(data["all_identical"], data["comparison"]["all_identical"] and data["source_archive"]["identical"])


# ---------------------------------------------------------------- license bundle, SBOM, executable docs, completeness (P007-T05, P008-T04, P016-T03)

COMMIT = "b" * 40
SPEC = ROOT / "docs/spec"
SAMPLE_PAGES = ("grammar.md", "tooling.md", "ci.md", "gpu.md")


def bundle_texts() -> callable:
    return lambda sha: (ROOT / rl.TEXT_DIR / f"{sha}.txt").read_bytes() if (ROOT / rl.TEXT_DIR / f"{sha}.txt").is_file() else None


def committed_bundle() -> dict:
    return json.loads((ROOT / rl.BUNDLE_PATH).read_bytes())


def real_documents() -> tuple[dict, dict]:
    bundle = committed_bundle()
    return bundle, rl.package_documents(COMMIT, created_at="2026-11-14T00:00:00.000Z", rustc_version=bundle["toolchain"]["rustc"], read=rl.reader(None))


def component(bundle: dict, name: str) -> dict:
    return next(c for c in bundle["components"] if c["name"] == name)


class LegalBundleTests(unittest.TestCase):
    def test_spdx_expressions_evaluate_and_or_with_and_parentheses(self):
        ok = lambda expr, *have: rl.spdx_satisfied(rl.parse_spdx(expr), set(have))
        self.assertTrue(ok("MIT OR Apache-2.0", "MIT"))
        self.assertFalse(ok("MIT AND Apache-2.0", "MIT"))
        self.assertTrue(ok("(MIT OR Apache-2.0) AND Unicode-3.0", "Apache-2.0", "Unicode-3.0"))
        self.assertFalse(ok("(MIT OR Apache-2.0) AND Unicode-3.0", "MIT"))
        self.assertTrue(ok("Apache-2.0 WITH LLVM-exception", "Apache-2.0", "LLVM-exception"))
        self.assertFalse(ok("Apache-2.0 WITH LLVM-exception", "Apache-2.0"))
        self.assertEqual(rl.spdx_identifiers(rl.parse_spdx("A OR (B AND C WITH D)")), {"A", "B", "C", "D"})
        for bad in ("", "MIT OR", "(MIT", "MIT AND AND X", "MIT WITH", ") MIT", "MIT Apache-2.0"):
            with self.assertRaises(ValueError, msg=bad):
                rl.parse_spdx(bad)

    def test_committed_bundle_is_valid_and_every_locked_crate_is_covered(self):
        self.assertEqual(rl.check_committed(None), [])
        bundle = committed_bundle()
        shipped = [c for c in bundle["components"] if c["shipped_in"]]
        self.assertGreaterEqual(len(shipped), 20)
        self.assertTrue(all(c["texts"] for c in shipped))
        self.assertEqual(sorted(c["name"] for c in bundle["components"] if c["kind"] == "build-tool"), ["llvm-project", "openssl", "rustc"])
        self.assertTrue(all(c["shipped_in"] == [] for c in bundle["components"] if c["name"] in ("serde_derive", "syn", "quote", "proc-macro2", "unicode-ident")))

    def test_every_stored_text_is_content_addressed_and_contains_a_known_license(self):
        files = sorted((ROOT / rl.TEXT_DIR).glob("*.txt"))
        self.assertGreaterEqual(len(files), 20)
        referenced = {t["sha256"] for c in committed_bundle()["components"] for t in c["texts"]}
        self.assertEqual({f.stem for f in files}, referenced, "unreferenced or missing license files")
        for file in files:
            self.assertEqual(rc.sha256_hex(file.read_bytes()), file.stem)
            self.assertTrue(rl.classify(file.read_bytes()), file.name)

    def test_project_license_texts_equal_the_spdx_pinned_bytes(self):
        facts = WORKSPACE / ".planning/implementation/license-facts.json"
        if not facts.is_file():
            self.skipTest("license facts absent")
        pinned = json.loads(facts.read_text())["texts"]
        own = {t["name"]: t["sha256"] for t in component(committed_bundle(), "khan")["texts"]}
        self.assertEqual(own["Apache-2.0.txt"], pinned["Apache-2.0.txt"]["sha256"])
        self.assertEqual(own["LLVM-exception.txt"], pinned["LLVM-exception.txt"]["sha256"])
        self.assertEqual(component(committed_bundle(), "khan-docs")["texts"][0]["sha256"], pinned["CC-BY-4.0.txt"]["sha256"])

    def check(self, bundle, *, read_text=None, **kwargs):
        return rl.check_bundle(bundle, read_text=read_text or bundle_texts(), read_source=lambda path: (ROOT / path).read_bytes(), **kwargs)

    def test_a_missing_or_altered_license_text_blocks_packaging(self):
        bundle = committed_bundle()
        sha = component(bundle, "zmij")["texts"][0]["sha256"]
        real = bundle_texts()
        missing = self.check(bundle, read_text=lambda s: None if s == sha else real(s))
        self.assertTrue(any("zmij" in p and "not bundled" in p for p in missing), missing)
        altered = self.check(bundle, read_text=lambda s: b"X" + real(s)[1:] if s == sha else real(s))
        self.assertTrue(any("zmij" in p and "do not hash" in p for p in altered), altered)

    def test_declared_licenses_must_actually_be_in_the_bytes_and_satisfy_the_expression(self):
        bundle = copy.deepcopy(committed_bundle())
        component(bundle, "zmij")["texts"][0]["provides"] = ["Zlib"]
        self.assertTrue(any("zmij" in p and "do not contain that license" in p for p in self.check(bundle)))
        bundle = copy.deepcopy(committed_bundle())
        component(bundle, "zmij")["spdx"] = "MIT AND Apache-2.0"
        self.assertTrue(any("zmij" in p and "not satisfied" in p for p in self.check(bundle)))
        bundle = copy.deepcopy(committed_bundle())
        component(bundle, "zmij")["spdx"] = "MIT AND"
        self.assertTrue(any("invalid SPDX" in p for p in self.check(bundle)))
        bundle = copy.deepcopy(committed_bundle())
        component(bundle, "zmij")["texts"] = []
        self.assertTrue(any("zmij" in p and "no license/notice bytes" in p for p in self.check(bundle)))
        bundle = copy.deepcopy(committed_bundle())
        bundle["components"] = [c for c in bundle["components"] if c["name"] != "khan"]
        self.assertTrue(any("required component" in p for p in self.check(bundle)))

    def test_cargo_lock_and_inventory_coverage_is_enforced(self):
        lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
        inventory = rl.inventory_licenses(json.loads((ROOT / "dependencies/rust-inventory-v2.json").read_text()))
        self.assertEqual(self.check(committed_bundle(), lock=lock, inventory=inventory), [])
        bundle = copy.deepcopy(committed_bundle())
        bundle["components"] = [c for c in bundle["components"] if c["name"] != "serde"]
        self.assertTrue(any("serde" in p and "no bundle component" in p for p in self.check(bundle, lock=lock, inventory=inventory)))
        bundle = copy.deepcopy(committed_bundle())
        component(bundle, "serde")["origin"]["registry_checksum"] = "0" * 64
        self.assertTrue(any("checksum differs" in p for p in self.check(bundle, lock=lock, inventory=inventory)))
        bundle = copy.deepcopy(committed_bundle())
        component(bundle, "serde")["spdx"] = "MIT"
        self.assertTrue(any("differs from the inventory" in p for p in self.check(bundle, lock=lock, inventory=inventory)))
        shrunk = {**inventory}
        del shrunk["serde@1.0.230"]
        self.assertTrue(any("absent from the dependency inventory" in p for p in self.check(committed_bundle(), lock=lock, inventory=shrunk)))
        extra = copy.deepcopy(committed_bundle())
        extra["components"].append({**component(extra, "serde"), "id": "pkg:cargo/ghost@1.0.0", "name": "ghost", "version": "1.0.0"})
        self.assertTrue(any("ghost" in p and "not in Cargo.lock" in p for p in self.check(extra, lock=lock, inventory=inventory)))

    def test_a_bundle_for_another_lock_or_toolchain_is_refused(self):
        stale = committed_bundle()
        stale["toolchain"]["cargo_lock_sha256"] = "0" * 64
        base = rl.reader(None)
        read = lambda path: rl.canonical_json(stale) if path == rl.BUNDLE_PATH else base(path)
        self.assertTrue(any("different Cargo.lock" in p for p in rl.check_committed(None, read)))
        with self.assertRaises(rl.PackagingBlocked):
            rl.package_documents(COMMIT, created_at="2026-11-14T00:00:00.000Z", rustc_version="rustc 0.0.0", read=base)

    def test_vendored_source_pins_follow_the_committed_files(self):
        bundle = committed_bundle()
        quick = lambda path: b"changed" if path == "quickjs/LICENSE.quickjs" else (ROOT / path).read_bytes()
        self.assertTrue(any("quickjs" in p and "no longer equals" in p for p in rl.check_bundle(bundle, read_text=bundle_texts(), read_source=quick)))
        hip = lambda path: b"no notice" if path == "tests/fixtures/hip_driver.c" else (ROOT / path).read_bytes()
        self.assertTrue(any("hip" in p and "no longer contained" in p for p in rl.check_bundle(bundle, read_text=bundle_texts(), read_source=hip)))
        gone = lambda path: None if path == "quickjs/LICENSE.quickjs" else (ROOT / path).read_bytes()
        self.assertTrue(any("is missing" in p for p in rl.check_bundle(bundle, read_text=bundle_texts(), read_source=gone)))

    def test_notices_embed_every_text_byte_exactly_and_drop_tampered_blocks(self):
        bundle, legal = real_documents()
        embedded = rl.parse_notices(legal["third-party-notices.md"])
        referenced = {t["sha256"] for c in bundle["components"] for t in c["texts"]}
        self.assertEqual(set(embedded), referenced)
        for sha, data in embedded.items():
            self.assertEqual(rc.sha256_hex(data), sha)
        self.assertEqual(self.check(bundle, read_text=embedded.get), [])
        victim = component(bundle, "zmij")["texts"][0]["sha256"]
        block = f"<!-- khan-license-text-begin sha256={victim} size="
        text = legal["third-party-notices.md"].decode()
        at = text.index(block)
        start = text.index("\n", at) + 1
        tampered = (text[:start] + "X" + text[start + 1:]).encode()
        self.assertNotIn(victim, rl.parse_notices(tampered))
        self.assertTrue(any("zmij" in p and "not bundled" in p for p in self.check(bundle, read_text=rl.parse_notices(tampered).get)))
        self.assertIn(b"not legal clearance", legal["third-party-notices.md"])


class SbomTests(unittest.TestCase):
    def validate(self, sbom: dict, bundle: dict, **kwargs):
        raw = (ROOT / rl.BUNDLE_PATH).read_bytes()
        return rl.validate_sbom(json.dumps(sbom), bundle=bundle, bundle_sha256=kwargs.get("bundle_sha256", rc.sha256_hex(raw)))

    def sbom(self):
        bundle, legal = real_documents()
        return bundle, json.loads(legal["sbom.cdx.json"])

    def test_generated_sbom_validates_against_the_pinned_cyclonedx_validator(self):
        bundle, sbom = self.sbom()
        self.assertEqual(self.validate(sbom, bundle), [])
        self.assertEqual(sbom["specVersion"], "1.5")
        by_ref = {c["bom-ref"]: c for c in sbom["components"]}
        self.assertEqual(len(by_ref), len(bundle["components"]))
        self.assertEqual(by_ref["pkg:generic/llvm-project@23.1.7"]["scope"], "excluded")
        self.assertEqual(by_ref["pkg:cargo/serde@1.0.230"]["scope"], "required")
        self.assertEqual(by_ref["pkg:cargo/serde@1.0.230"]["hashes"][0]["alg"], "SHA-256")
        self.assertTrue(any(d["ref"] == "pkg:cargo/serde_json@1.0.157" and "pkg:cargo/memchr@2.8.4" in d["dependsOn"] for d in sbom["dependencies"]))

    def test_the_validator_rejects_schema_violations_and_inconsistent_content(self):
        bundle, sbom = self.sbom()
        for edit, expected in (
                (lambda s: s.pop("bomFormat"), "schema validation failed"),
                (lambda s: s["components"][0].update(type="nonsense"), "schema validation failed"),
                (lambda s: s.update(specVersion="1.4"), "specVersion must be 1.5"),
                (lambda s: s["components"][0].update(licenses=[{"expression": "GPL-3.0-only"}]), "license differs"),
                (lambda s: s["components"].pop(), "differ from the license bundle"),
                (lambda s: s["components"].append({**s["components"][0], "bom-ref": "pkg:cargo/ghost@1.0.0"}), "differ from the license bundle"),
                (lambda s: s["dependencies"].append({"ref": "pkg:cargo/ghost@1.0.0"}), "unknown component"),
                (lambda s: s["components"][0].update(scope="excluded" if s["components"][0]["scope"] == "required" else "required"), "scope disagrees"),
                (lambda s: s["components"][0]["properties"].append({"name": "khan:license-text-sha256", "value": "x=" + "0" * 64}), "digests differ")):
            broken = copy.deepcopy(sbom)
            edit(broken)
            problems = self.validate(broken, bundle)
            self.assertTrue(any(expected in p for p in problems), (expected, problems))
        self.assertTrue(any("bundle's digest" in p for p in self.validate(sbom, bundle, bundle_sha256="0" * 64)))
        self.assertTrue(rl.validate_sbom('{"bomFormat":"CycloneDX","specVersion":"1.5","version":"x"}'))

    def test_validator_installation_must_match_the_pinned_digests(self):
        pin = rl.load_validator_pin()
        self.assertEqual(rl.verify_validator_installation(pin), [])
        self.assertGreaterEqual(len(pin["distributions"]), 5)
        for edit in (lambda p: p["distributions"][0].update(record_sha256="0" * 64), lambda p: p["distributions"][0].update(version="0.0.1"),
                     lambda p: p["distributions"].append({"name": "not-installed-validator", "version": "1", "record_sha256": "0" * 64})):
            broken = copy.deepcopy(pin)
            edit(broken)
            self.assertTrue(rl.verify_validator_installation(broken))
            _, sbom = self.sbom()
            self.assertTrue(rl.validate_sbom(json.dumps(sbom), pin=broken))


def canned_page_output(name: str, text: str) -> tuple[str, str, int]:
    """Output shaped like `khan test <page> --doc` for a page (the real binary is exercised by RealCompilerDocsTests)."""
    fences = rd.count_khan_fences(text)
    if fences == 0:
        return "", "T020: no executable documentation examples found\n", 1
    if name == "gpu.md":
        lines = [f"NOT-EXECUTED doc-example-{i + 1} line {10 * i + 1} profile=legacy: kernel source" for i in range(fences)]
        return "\n".join(lines + [f"doc examples: declared={fences} run-passed=0 check-passed=0 not-executed={fences} failed=0"]) + "\n", "", 0
    lines = [f"PASS doc-example-{i + 1} line {10 * i + 1} profile=legacy ({i + 3} steps)" for i in range(fences)]
    return "\n".join(lines + [f"doc examples: declared={fences} run-passed={fences} check-passed=0 not-executed=0 failed=0"]) + "\n", "", 0


def spec_archive(pages=SAMPLE_PAGES) -> bytes:
    import io
    import tarfile
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as tar:
        for name in pages:
            data = (SPEC / name).read_bytes()
            info = tarfile.TarInfo(f"khan/docs/spec/{name}")
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return buffer.getvalue()


def docs_report(khan_sha: str, pages=SAMPLE_PAGES) -> dict:
    results, bundle = [], []
    for name in sorted(pages):
        data = (SPEC / name).read_bytes()
        out, err, code = canned_page_output(name, data.decode())
        results.append({"page": f"khan/docs/spec/{name}", **rd.parse_page_output(out, err, code)})
        bundle.append({"path": f"khan/docs/spec/{name}", "sha256": rc.sha256_hex(data)})
    return rd.report_from_results(COMMIT, khan_sha, results, bundle)


class DocsReportTests(unittest.TestCase):
    def test_page_output_parsing_distinguishes_every_outcome(self):
        passed = rd.parse_page_output("PASS doc-example-1 line 3 profile=legacy (12 steps)\nCHECKED doc-example-2 line 9 profile=returned-loans-experiment-0\n"
                                      "doc examples: declared=2 run-passed=1 check-passed=1 not-executed=0 failed=0\n", "", 0)
        self.assertEqual((passed["status"], [e["mode"] for e in passed["examples"]]), ("passed", ["run", "check"]))
        only = rd.parse_page_output("NOT-EXECUTED doc-example-1 line 3 profile=legacy: needs a package\ndoc examples: declared=1 run-passed=0 check-passed=0 not-executed=1 failed=0\n", "", 0)
        self.assertEqual((only["status"], only["examples"][0]["reason"]), ("non-executable-only", "needs a package"))
        none = rd.parse_page_output("", "T020: no executable documentation examples found\n", 1)
        self.assertEqual(none["status"], "no-examples")
        failed = rd.parse_page_output("PASS doc-example-1 line 3 profile=legacy (1 steps)\ndoc examples: declared=2 run-passed=1 check-passed=0 not-executed=0 failed=1\n",
                                      "FAIL doc-example-2 line 9 profile=legacy: T100\n", 1)
        self.assertEqual(failed["status"], "failed")
        self.assertEqual([e["status"] for e in failed["examples"]], ["passed", "failed"])
        for stdout, stderr, code in (("", "T020 at 0..0: Khan example requires an immediately following output fence\n", 1), ("", "", 0), ("garbage\n", "", 0),
                                     ("PASS doc-example-1 line 3 profile=legacy (1 steps)\ndoc examples: declared=3 run-passed=1 check-passed=0 not-executed=0 failed=0\n", "", 0),
                                     ("PASS doc-example-1 line 3 profile=legacy (1 steps)\ndoc examples: declared=1 run-passed=1 check-passed=0 not-executed=0 failed=0\n", "", 1)):
            self.assertEqual(rd.parse_page_output(stdout, stderr, code)["status"], "failed", (stdout, stderr, code))

    def test_independent_fence_counter_follows_the_extractor_rules(self):
        text = "````markdown\n```khan\nfn main() {}\n```\n````\n\n```khan\nfn main() {}\n```\n\n```output\n\n```\n\n~~~khan\nx\n~~~\n```khanx\ny\n```\n\n```khan check profile=legacy\nfn f() {}\n```\n   ```khan nonexec reason=\"r\"\nfn\n   ```\n"
        self.assertEqual(rd.count_khan_fences(text), 3)
        self.assertEqual(rd.count_khan_fences("# none\n```sh\nkhan test\n```\n"), 0)

    def verify(self, report: dict, *, khan_sha="a" * 64, archive=None, bundle_digest=None):
        manifest = {"source": {"khan_commit": COMMIT}, "docs_bundle": {"digest": bundle_digest or report.get("bundle_digest")}}
        return rd.verify_report(report, manifest=manifest, khan_sha256=khan_sha, source_archive=archive or spec_archive())

    def test_a_complete_report_verifies_and_every_gap_is_reported(self):
        report = docs_report("a" * 64)
        self.assertEqual(self.verify(report), [])
        self.assertEqual(report["counts"], {"passed": 1, "non-executable-only": 1, "no-examples": 2, "failed": 0})
        cases = {
            "schema": (lambda r: r.update(schema_version=1), "older reports never recorded"),
            "commit": (lambda r: r.update(commit="c" * 40), "different commit"),
            "binary": (lambda r: r.update(khan_binary_sha256="c" * 64), "packaged khan binary"),
            "hidden page": (lambda r: r["pages"].pop(0), "pages differ"),
            "fence count": (lambda r: r["pages"][2]["summary"].update(declared=0), "accounts for"),
            "page failed": (lambda r: r["pages"][2].update(status="failed"), "failed or unrecognised"),
            "example failed": (lambda r: r["pages"][2]["examples"][0].update(status="failed"), "failed"),
            "no reason": (lambda r: [e.pop("reason") for e in r["pages"][1]["examples"]], "gives no reason"),
            "bundle": (lambda r: r["bundle_files"][0].update(sha256="0" * 64), "bundle"),
        }
        for label, (edit, expected) in cases.items():
            broken = copy.deepcopy(report)
            edit(broken)
            problems = self.verify(broken)
            self.assertTrue(any(expected in p for p in problems), (label, problems))
        self.assertTrue(self.verify(report, khan_sha="c" * 64))
        self.assertTrue(any("source archive" in p for p in self.verify(report, archive=spec_archive(("grammar.md", "tooling.md", "ci.md")))))
        hidden = docs_report("a" * 64, pages=("tooling.md", "ci.md", "gpu.md"))
        self.assertTrue(any("accounts for" in p or "pages differ" in p or "source archive" in p for p in self.verify(hidden)))

    def test_a_report_that_executed_nothing_with_compared_output_is_incomplete(self):
        report = docs_report("a" * 64, pages=("tooling.md", "ci.md", "gpu.md"))
        archive = spec_archive(("tooling.md", "ci.md", "gpu.md"))
        self.assertTrue(any("no documentation example was executed" in p for p in self.verify(report, archive=archive)))


def real_khan_binary() -> Path | None:
    for candidate in (os.environ.get("KHAN_BINARY"), "/tmp/khan-tgt-wave/debug/khan", str(ROOT / "target/debug/khan")):
        if candidate and Path(candidate).is_file():
            return Path(candidate)
    return None


class RealCompilerDocsTests(unittest.TestCase):
    @unittest.skipUnless(real_khan_binary(), "built khan binary required (set KHAN_BINARY)")
    def test_the_built_compiler_executes_every_declared_example_of_every_spec_page(self):
        binary = real_khan_binary()
        counts = {"passed": 0, "non-executable-only": 0, "no-examples": 0}
        executed = 0
        for page in sorted(SPEC.glob("*.md")):
            run = subprocess.run([str(binary), "test", str(page), "--doc"], capture_output=True, text=True, timeout=120)
            record = rd.parse_page_output(run.stdout, run.stderr, run.returncode)
            self.assertIn(record["status"], counts, f"{page.name}: {record.get('last_line')} {record.get('error')}")
            self.assertEqual((record["summary"] or {}).get("declared", 0), rd.count_khan_fences(page.read_text()), page.name)
            counts[record["status"]] += 1
            executed += (record["summary"] or {}).get("run_passed", 0)
        self.assertGreaterEqual(counts["passed"], 7)
        self.assertGreaterEqual(executed, 5)

    @unittest.skipUnless(real_khan_binary(), "built khan binary required (set KHAN_BINARY)")
    def test_wrong_expected_output_still_fails_in_the_built_compiler(self):
        with tempfile.TemporaryDirectory() as scratch:
            page = Path(scratch) / "wrong.md"
            page.write_text("```khan\nfn main() { 42 println }\n```\n\n```output\n43\n```\n")
            run = subprocess.run([str(real_khan_binary()), "test", str(page), "--doc"], capture_output=True, text=True, timeout=60)
            self.assertEqual(rd.parse_page_output(run.stdout, run.stderr, run.returncode)["status"], "failed")
            self.assertNotEqual(run.returncode, 0)
            page.write_text("```khan nonexec reason=\"shown only\"\nnot even khan\n```\n")
            run = subprocess.run([str(real_khan_binary()), "test", str(page), "--doc"], capture_output=True, text=True, timeout=60)
            self.assertEqual(run.returncode, 0)
            self.assertEqual(rd.parse_page_output(run.stdout, run.stderr, run.returncode)["status"], "non-executable-only")


def make_complete_release(store: Path, keys: Keys, release_id: str, *, meta_edit=None, report_edit=None, provenance_edit=None, manifest_edit=None) -> None:
    """A signed release whose meta files are the real license bundle, notices and SBOM plus a docs report over sample pages."""
    bundle, legal = real_documents()
    payload, archive = b"khan binary v1\n", spec_archive()
    digests = {"khan": rc.sha256_hex(payload), "khan-source.tar.gz": rc.sha256_hex(archive)}
    report = docs_report(digests["khan"])
    if report_edit:
        report_edit(report)
    provenance = {"kind": "khan-build-provenance", "schema_version": 1, "reproducibility_report_sha256": "e" * 64, "artifact_digests": dict(digests)}
    if provenance_edit:
        provenance_edit(provenance)
    meta = {**legal, "docs-example-report.json": json.dumps(report, indent=1, sort_keys=True).encode() + b"\n",
            "provenance.json": json.dumps(provenance, indent=1, sort_keys=True).encode() + b"\n", "install-notes.md": b"notes\n"}
    if meta_edit:
        meta_edit(meta)
    directory = store / "releases" / release_id
    (directory / "meta").mkdir(parents=True)
    for name, data in meta.items():
        (directory / "meta" / name).write_bytes(data)
    ref = lambda n: {"path": f"releases/{release_id}/meta/{n}", "sha256": rc.sha256_hex(meta[n])}
    entries = []
    for name, data, media in (("khan", payload, ri.EXECUTABLE_MEDIA), ("khan-source.tar.gz", archive, "application/gzip")):
        digest = rc.sha256_hex(data)
        key = f"releases/{release_id}/target-a/{name}@sha256-{digest}"
        (store / key).parent.mkdir(parents=True, exist_ok=True)
        (store / key).write_bytes(data)
        entries.append({"name": name, "target_id": "target-a", "object_key": key, "media_type": media, "size_bytes": len(data), "sha256": digest, "license_ids": ["Apache-2.0 WITH LLVM-exception"],
                        "sbom_ref": ref("sbom.cdx.json"), "provenance_ref": ref("provenance.json"), "signature_ref": None, "signing_identity": keys.key_id, "install_notes_ref": ref("install-notes.md")})
    manifest = {"schema_version": 1, "kind": "khan-release-manifest", "release_id": release_id, "created_at_utc": T0, "previous_release_id": None, "channel": "private-candidate",
                "source": {"khan_commit": COMMIT, "spec_revision": COMMIT, "design_revision_public_id": "d", "language_version": "0.1", "toolchain_pins": [{"name": "rustc", "version": "1.97.1", "sha256": "a" * 64}], "dependency_lock_digest": "c" * 64},
                "targets": [{"target_id": "target-a", "kind": "native-cpu", "language_profile_id": "legacy", "host_os_arch_or_browser_engine": "x86_64", "gpu_driver_or_adapter_kind": None, "support_state": "experimental",
                             "known_limitations": [], "qualification_summary_ref": None, "qualification_summary_digest": None}],
                "artifacts": entries, "claims": [], "web_dist": [],
                "docs_bundle": {"digest": report["bundle_digest"], "schema_version": 1, "example_test_report_digest": rc.sha256_hex(meta["docs-example-report.json"]), "compiler_commit": COMMIT, "language_version": "0.1"},
                "qualification": {"conformance_corpus_ids_and_revs": [], "benchmark_protocol_rev": None, "scorecard_digest": None, "security_review_summary_ref": None, "open_release_blockers": 3},
                "legal": {"code_license_spdx": "Apache-2.0 WITH LLVM-exception", "docs_license_spdx": "CC-BY-4.0", "artwork_license": "none", "third_party_notices_digest": rc.sha256_hex(meta["third-party-notices.md"])},
                "debug_policy": {"public_debug_artifacts": []}, "excluded_profiles": []}
    if manifest_edit:
        manifest_edit(manifest, directory)
    data = rc.canonical_bytes(manifest)
    (directory / "manifest.json").write_bytes(data)
    (directory / "manifest.sig.json").write_bytes(rc.canonical_bytes(rc.sign_detached(data, key_id=keys.key_id, role="release", private_path=keys.private)))


class CompleteReleaseTests(Base):
    def verify(self, release_id="r1", complete=True):
        m, s = self.paths(release_id)
        return rv.verify_release(self.store, m.read_bytes(), s.read_bytes(), self.keys.trust, now=NOW, require_complete=complete)

    def assert_incomplete(self, expected: str, **edits):
        shutil.rmtree(self.store, ignore_errors=True)
        make_complete_release(self.store, self.keys, "r1", **edits)
        self.assertTrue(self.verify(complete=False)[1]["ok"], "the bytes and signature must still verify; only completeness may fail")
        report = self.verify()[1]
        self.assertFalse(report["ok"])
        self.assertFalse(report["complete"])
        self.assertTrue(any(expected in f for f in report["failures"]), (expected, report["failures"]))

    def test_a_complete_release_verifies_without_granting_qualification(self):
        make_complete_release(self.store, self.keys, "r1")
        _, report = self.verify()
        self.assertEqual(report["failures"], [])
        self.assertTrue(report["ok"] and report["complete"] and report["completeness_checked"])
        self.assertFalse(report["qualification"])
        self.assertFalse(report["publication_authorized"])

    def test_the_default_cli_verification_requires_completeness(self):
        import contextlib
        import io
        make_release(self.store, self.keys, "r2")
        trust = self.dir / "trust.json"
        trust.write_bytes(rc.canonical_bytes(self.keys.trust))
        argv = lambda *extra: ["verify", "--store", str(self.store), "--release-id", "r2", "--trust", str(trust), *extra]
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(rel.main(argv()), 1)
            self.assertEqual(rel.main(argv("--bytes-only")), 0)
        self.assertIn("completeness", out.getvalue())

    def test_missing_notice_texts_block_completeness(self):
        victim = component(committed_bundle(), "zmij")["texts"][0]["sha256"]
        def drop_block(meta):
            text = meta["third-party-notices.md"].decode()
            start = text.index(f"<!-- khan-license-text-begin sha256={victim} ")
            closing = f"<!-- khan-license-text-end sha256={victim} -->"
            meta["third-party-notices.md"] = (text[:start] + text[text.index(closing) + len(closing):]).encode()
        self.assert_incomplete("zmij", meta_edit=drop_block)

    def test_a_missing_license_bundle_file_blocks_completeness(self):
        self.assert_incomplete("license-bundle.json is missing", meta_edit=lambda meta: meta.pop("license-bundle.json"))

    def test_a_bundle_without_shipped_texts_blocks_completeness(self):
        def strip(meta):
            bundle = json.loads(meta["license-bundle.json"])
            component(bundle, "serde")["texts"] = []
            meta["license-bundle.json"] = rl.canonical_json(bundle)
        self.assert_incomplete("serde", meta_edit=strip)

    def test_an_sbom_that_fails_validation_or_names_another_bundle_blocks_completeness(self):
        def break_schema(meta):
            sbom = json.loads(meta["sbom.cdx.json"])
            sbom["components"][0]["type"] = "nonsense"
            meta["sbom.cdx.json"] = rl.canonical_json(sbom)
        self.assert_incomplete("CycloneDX 1.5 schema validation failed", meta_edit=break_schema)
        self.assert_incomplete("bundle's digest", meta_edit=lambda meta: meta.update({"license-bundle.json": meta["license-bundle.json"] + b" "}))

    def test_docs_example_gaps_block_completeness(self):
        self.assert_incomplete("failed or unrecognised", report_edit=lambda r: r["pages"][2].update(status="failed"))
        self.assert_incomplete("pages differ", report_edit=lambda r: r["pages"].pop(0))
        self.assert_incomplete("packaged khan binary", report_edit=lambda r: r.update(khan_binary_sha256="c" * 64))
        self.assert_incomplete("older reports never recorded", report_edit=lambda r: r.update(schema_version=1))

    def test_provenance_must_name_the_manifest_artifact_bytes(self):
        self.assert_incomplete("provenance artifact digests", provenance_edit=lambda p: p["artifact_digests"].update(khan="0" * 64))
        self.assert_incomplete("reproducibility report digest", provenance_edit=lambda p: p.pop("reproducibility_report_sha256"))

    def test_qualification_digests_must_match_their_bytes_and_a_signature_never_qualifies(self):
        def qualify(summary, digest):
            def edit(manifest, directory):
                if summary is not None:
                    (directory / "meta/qualification.json").write_bytes(summary)
                manifest["targets"][0].update(qualification_summary_ref="releases/r1/meta/qualification.json", qualification_summary_digest=digest)
            return edit
        self.assert_incomplete("qualification summary bytes", manifest_edit=qualify(b"{}\n", "0" * 64))
        self.assert_incomplete("qualification summary bytes", manifest_edit=qualify(None, "0" * 64))
        self.assert_incomplete("without both path and digest",
                               manifest_edit=lambda manifest, directory: manifest["targets"][0].update(qualification_summary_ref="releases/r1/meta/qualification.json"))
        shutil.rmtree(self.store)
        make_complete_release(self.store, self.keys, "r1", manifest_edit=qualify(b"{}\n", rc.sha256_hex(b"{}\n")))
        _, report = self.verify()
        self.assertTrue(report["ok"] and report["complete"])
        self.assertFalse(report["qualification"])      # a consistent digest and a valid signature still grant nothing

    def test_earlier_candidates_with_failing_doc_reports_are_not_complete(self):
        receipts = ROOT / "release/receipts-rc3-2026-11-14/releases"
        if not receipts.is_dir():
            self.skipTest("rc3 receipts absent")
        directory = next(iter(sorted(receipts.iterdir())))
        report = json.loads((directory / "meta/docs-example-report.json").read_text())
        self.assertEqual(report["counts"]["passed"], 0)
        self.assertGreater(report["counts"]["failed"], 0)
        manifest = rc.parse_contract((directory / "manifest.json").read_bytes(), "khan-release-manifest")
        failures = rv.completeness_failures(directory.parent.parent, manifest)
        self.assertEqual(report["schema_version"], 1)
        self.assertTrue(any("older reports never recorded" in p for p in rd.verify_report(
            report, manifest=manifest, khan_sha256=manifest["artifacts"][0]["sha256"], source_archive=spec_archive())))
        self.assertTrue(any("license-bundle.json is missing" in f for f in failures), failures)

    def test_packaging_a_commit_without_pinned_license_bytes_is_refused_and_leaves_no_release(self):
        before_bundle = subprocess.run(["git", "-C", str(ROOT), "cat-file", "-e", f"5e3b55dea5325788c9960979d826dd16886d5ed1:{rl.BUNDLE_PATH}"], capture_output=True)
        if subprocess.run(["git", "-C", str(ROOT), "cat-file", "-t", "5e3b55dea5325788c9960979d826dd16886d5ed1"], capture_output=True).returncode != 0:
            self.skipTest("rc3 commit absent")
        self.assertNotEqual(before_bundle.returncode, 0, "the rc3 commit predates the license bundle")
        repro = self.dir / "repro.json"
        repro.write_text(json.dumps({"all_identical": True, "commit": {"commit": "5e3b55dea5325788c9960979d826dd16886d5ed1", "source_date_epoch": 1}}))
        args = type("A", (), {"repro": str(repro), "store": str(self.store), "work": str(self.dir / "work"), "key": str(self.keys.private), "release_id": "r9", "previous": None, "created_at": None})()
        with self.assertRaises(SystemExit) as refused:
            rel.cmd_package(args)
        self.assertIn("pinned bytes", str(refused.exception))
        self.assertFalse((self.store / "releases/r9").exists())

    def default_install(self, release_id, **kwargs):
        m, s = self.paths(release_id)
        return ri.install(self.prefix, self.store, m, s, self.keys.trust, now=NOW, **kwargs)

    def test_install_and_upgrade_refuse_an_incomplete_signed_release_by_default(self):
        make_release(self.store, self.keys, "r1")           # signed and byte-correct, but synthetic meta: no notices, SBOM or docs report
        with self.assertRaisesRegex(ri.InstallError, "completeness"):
            self.default_install("r1")
        self.assertFalse((self.prefix / "state.json").exists())
        result = self.default_install("r1", bytes_only=True)
        self.assertTrue(result["bytes_only"])
        self.assertTrue(any("license-bundle.json" in f for f in result["completeness_failures"]), result)
        make_release(self.store, self.keys, "r2", previous="r1", created=T1, payload=b"khan binary v2\n")
        before = (self.prefix / "state.json").read_bytes()
        with self.assertRaisesRegex(ri.InstallError, "completeness"):
            self.default_install("r2", upgrade=True)
        self.assertEqual((self.prefix / "state.json").read_bytes(), before)
        self.assertEqual(self.default_install("r2", upgrade=True, bytes_only=True)["previous"], "r1")

    def test_a_complete_release_installs_by_default_and_the_escape_is_logged_on_the_cli(self):
        import contextlib
        import io
        make_complete_release(self.store, self.keys, "r1")
        result = self.default_install("r1")
        self.assertFalse(result["bytes_only"])
        self.assertNotIn("completeness_failures", result)
        shutil.rmtree(self.prefix)
        make_release(self.store, self.keys, "r2")
        trust = self.dir / "trust.json"
        trust.write_bytes(rc.canonical_bytes(self.keys.trust))
        argv = lambda *extra: ["install", "--prefix", str(self.prefix), "--store", str(self.store), "--release-id", "r2", "--trust", str(trust), *extra]
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            self.assertEqual(rel.main(argv()), 1)
            self.assertEqual(rel.main(argv("--bytes-only")), 0)
        self.assertIn("completeness", out.getvalue())
        self.assertIn("WARNING: --bytes-only", err.getvalue())
        self.assertTrue(json.loads(out.getvalue().strip().splitlines()[-1])["bytes_only"])


def synthetic_web_dist(directory: Path, *, abi="scalar-wasm-0", feature_sets=("mvp", "simd128")) -> None:
    """A minimal directory with the fields linkage reads; it is not a valid web package (the producer validator needs a real one)."""
    files = {}
    for index, name in enumerate(("wasm/a.wasm", "js/loader.mjs")):
        data = f"synthetic bytes {index}\n".encode()
        (directory / name).parent.mkdir(parents=True, exist_ok=True)
        (directory / name).write_bytes(data)
        files[name] = {"path": name, "sha256": rc.sha256_hex(data), "size": len(data), "role": "module", "media_type": "text/plain"}
    manifest = {"kind": "khan-web-manifest", "files": list(files.values()), "package": {"abi_version": abi, "modules": [{"feature_set": f, "file": "wasm/a.wasm"} for f in feature_sets]}}
    (directory / "khan.web.json").write_text(json.dumps(manifest, sort_keys=True))


def pack_without_validation(directory: Path, out: Path) -> dict:
    with patch.object(rw, "validate_directory", lambda d, node="node": {"web_package_manifest_digest": rc.sha256_hex((d / "khan.web.json").read_bytes()), "build_id": "0" * 64,
                                                                         "package_name": "synthetic", "abi_version": "x", "feature_sets": [], "files": 2, "compiler_version": "0.1.0"}):
        return rw.pack(directory, out)


def web_edit(info: dict, *, entry_edit=None, target_edit=None, artifact_edit=None, keep_entry=True, keep_archive=True):
    """manifest_edit hook for make_complete_release: add a browser target, the archive artifact and the web_dist entry."""
    def edit(manifest, directory):
        store = directory.parent.parent
        target = {"target_id": "web-a", "kind": "browser", "language_profile_id": "legacy", "host_os_arch_or_browser_engine": "none named", "gpu_driver_or_adapter_kind": None,
                  "support_state": "experimental", "known_limitations": [], "qualification_summary_ref": None, "qualification_summary_digest": None}
        if target_edit:
            target_edit(target)
        manifest["targets"].append(target)
        key = f"releases/{manifest['release_id']}/web-a/{info['archive_name']}@sha256-{info['sha256']}"
        if keep_archive:
            (store / key).parent.mkdir(parents=True, exist_ok=True)
            (store / key).write_bytes(info["bytes"])
            first = manifest["artifacts"][0]
            artifact = {**first, "name": info["archive_name"], "target_id": "web-a", "object_key": key, "media_type": rw.WEB_DIST_MEDIA, "size_bytes": len(info["bytes"]), "sha256": info["sha256"]}
            if artifact_edit:
                artifact_edit(artifact)
            manifest["artifacts"].append(artifact)
        entry = {"web_package_manifest_digest": info["web_package_manifest_digest"], "abi_version": info["abi_version"], "feature_sets": list(info["feature_sets"])}
        if entry_edit:
            entry_edit(entry)
        if keep_entry:
            manifest["web_dist"].append(entry)
    return edit


class WebDistLinkageTests(Base):
    def synthetic(self, **kwargs):
        directory = self.dir / "dist"
        directory.mkdir()
        synthetic_web_dist(directory, **kwargs)
        out = self.dir / "dist.tar"
        info = pack_without_validation(directory, out)
        info.update(abi_version=kwargs.get("abi", "scalar-wasm-0"), feature_sets=list(kwargs.get("feature_sets", ("mvp", "simd128"))), bytes=out.read_bytes())
        return info

    def release(self, info, **edits):
        shutil.rmtree(self.store, ignore_errors=True)
        make_complete_release(self.store, self.keys, "r1", manifest_edit=web_edit(info, **edits),
                              provenance_edit=lambda p: p["artifact_digests"].update({info["archive_name"]: info["sha256"]}))
        m, s = self.paths("r1")
        return rv.verify_release(self.store, m.read_bytes(), s.read_bytes(), self.keys.trust, now=NOW, require_complete=True)[1]

    def failures(self, report, text):
        self.assertFalse(report["ok"], report["failures"])
        self.assertTrue(any(text in f for f in report["failures"]), (text, report["failures"]))

    def test_a_matching_archive_and_entry_link_and_the_manifest_passes_the_registry_schema(self):
        info = self.synthetic()
        report = self.release(info)
        self.assertEqual(report["failures"], [])
        manifest = json.loads(self.paths("r1")[0].read_bytes())
        rc.validate_contract(manifest, "khan-release-manifest")
        self.assertEqual(manifest["web_dist"], [{"web_package_manifest_digest": info["web_package_manifest_digest"], "abi_version": "scalar-wasm-0", "feature_sets": ["mvp", "simd128"]}])

    def test_the_archive_is_deterministic_and_its_digest_depends_only_on_the_bytes(self):
        directory = self.dir / "dist"
        directory.mkdir()
        synthetic_web_dist(directory)
        first = pack_without_validation(directory, self.dir / "one.tar")
        os.utime(directory / "wasm/a.wasm", (1, 1))
        second = pack_without_validation(directory, self.dir / "two.tar")
        self.assertEqual(first["sha256"], second["sha256"])
        (directory / "wasm/a.wasm").write_bytes(b"changed")
        self.assertNotEqual(first["sha256"], pack_without_validation(directory, self.dir / "three.tar")["sha256"])

    def test_stale_incompatible_or_hash_mismatched_web_dist_entries_are_refused(self):
        info = self.synthetic()
        self.failures(self.release(info, entry_edit=lambda e: e.update(abi_version="scalar-wasm-1")), "abi_version")
        self.failures(self.release(info, entry_edit=lambda e: e.update(feature_sets=["mvp"])), "feature_sets differ")
        self.failures(self.release(info, entry_edit=lambda e: e.update(web_package_manifest_digest="1" * 64)), "has no archive artifact")
        self.failures(self.release(info, keep_archive=False), "has no archive artifact")
        self.failures(self.release(info, keep_entry=False), "has no web_dist entry")
        self.failures(self.release(info, target_edit=lambda t: t.update(kind="native-cpu")), "browser target")

    def test_changed_extra_or_missing_archive_members_are_refused(self):
        directory = self.dir / "dist"
        directory.mkdir()
        synthetic_web_dist(directory)
        base = pack_without_validation(directory, self.dir / "dist.tar")
        def with_members(edit):
            import io, tarfile
            members = rw.read_archive(base_bytes := (self.dir / "dist.tar").read_bytes())
            edit(members)
            buffer = io.BytesIO()
            with tarfile.open(fileobj=buffer, mode="w", format=tarfile.USTAR_FORMAT) as archive:
                for name, data in sorted(members.items()):
                    info = tarfile.TarInfo(name); info.size = len(data); archive.addfile(info, io.BytesIO(data))
            data = buffer.getvalue()
            return {**base, "archive_name": base["archive_name"], "sha256": rc.sha256_hex(data), "bytes": data, "abi_version": "scalar-wasm-0", "feature_sets": ["mvp", "simd128"]}
        self.failures(self.release(with_members(lambda m: m.update({"wasm/a.wasm": b"other"}))), "differs from its manifest digest")
        self.failures(self.release(with_members(lambda m: m.update({"extra.js": b"x"}))), "does not list")
        self.failures(self.release(with_members(lambda m: m.pop("js/loader.mjs"))), "missing from the archive")
        self.failures(self.release(with_members(lambda m: m.pop("khan.web.json"))), "no khan.web.json")
        self.failures(self.release(with_members(lambda m: m.update({"khan.web.json": b"{}"}))), "differs from web_package_manifest_digest")

    def test_unsafe_archives_are_refused_before_any_member_is_used(self):
        import io, tarfile
        for name in ("../escape", "/abs", "a//b", "./a"):
            buffer = io.BytesIO()
            with tarfile.open(fileobj=buffer, mode="w") as archive:
                info = tarfile.TarInfo(name); info.size = 1; archive.addfile(info, io.BytesIO(b"x"))
            with self.assertRaises(rw.WebDistError, msg=name):
                rw.read_archive(buffer.getvalue())
        buffer = io.BytesIO()
        with tarfile.open(fileobj=buffer, mode="w") as archive:
            link = tarfile.TarInfo("link"); link.type = tarfile.SYMTYPE; link.linkname = "/etc/passwd"; archive.addfile(link)
        with self.assertRaises(rw.WebDistError):
            rw.read_archive(buffer.getvalue())
        with self.assertRaises(rw.WebDistError):
            rw.read_archive(b"not a tar at all" * 100)

    def test_a_release_without_web_dist_is_unchanged(self):
        make_complete_release(self.store, self.keys, "r1")
        m, s = self.paths("r1")
        self.assertEqual(rv.verify_release(self.store, m.read_bytes(), s.read_bytes(), self.keys.trust, now=NOW, require_complete=True)[1]["failures"], [])


class RealWebDistTests(Base):
    """A web-dist built by the production compiler, validated by the producer's own checks, packed and linked."""

    @classmethod
    def setUpClass(cls):
        cls.binary = real_khan_binary()
        cls.node = shutil.which("node")
        cls.scratch = tempfile.TemporaryDirectory(prefix="khan-webdist-real-")
        cls.dist = Path(cls.scratch.name) / "dist"
        if cls.binary and cls.node:
            run = subprocess.run([str(cls.binary), "build", str(ROOT / "web/qualification/programs/add-a.kh"), "--target", "wasm32-web", "--wasm-feature-sets", "-o", str(cls.dist)],
                                 capture_output=True, text=True, timeout=180)
            cls.built = run.returncode == 0
        else:
            cls.built = False

    @classmethod
    def tearDownClass(cls):
        cls.scratch.cleanup()

    def setUp(self):
        if not self.built:
            self.skipTest("a built khan binary (KHAN_BINARY) and node are required to build a real web-dist")
        super().setUp()

    def copy_dist(self):
        target = self.dir / "dist-copy"
        shutil.copytree(self.dist, target)
        return target

    def test_the_real_dist_validates_packs_and_links_into_a_release_that_passes_the_schema(self):
        info = rw.pack(self.dist, self.dir / "pack.tar")
        self.assertEqual(info["feature_sets"], ["mvp", "simd128", "threads"])
        self.assertEqual(info["abi_version"], "scalar-wasm-0")
        self.assertEqual(info["web_package_manifest_digest"], rc.sha256_hex((self.dist / "khan.web.json").read_bytes()))
        info["bytes"] = (self.dir / "pack.tar").read_bytes()
        shutil.rmtree(self.store, ignore_errors=True)
        make_complete_release(self.store, self.keys, "r1", manifest_edit=web_edit(info), provenance_edit=lambda p: p["artifact_digests"].update({info["archive_name"]: info["sha256"]}))
        m, s = self.paths("r1")
        report = rv.verify_release(self.store, m.read_bytes(), s.read_bytes(), self.keys.trust, now=NOW, require_complete=True)[1]
        self.assertEqual(report["failures"], [])
        rc.validate_contract(json.loads(m.read_bytes()), "khan-release-manifest")

    def test_the_producer_validator_refuses_a_tampered_extra_or_incompatible_dist(self):
        for name, mutate, text in [
            ("altered module byte", lambda d: (lambda f: f.write_bytes(f.read_bytes()[:-1] + bytes([f.read_bytes()[-1] ^ 1])))(next((d / "wasm").glob("*.mvp.*.wasm"))), "does not match its manifest digest"),
            ("truncated module", lambda d: next((d / "wasm").glob("*.mvp.*.wasm")).write_bytes(b"\0asm\1\0\0\0"), "bytes, the manifest lists"),
            ("extra file", lambda d: (d / "stray.js").write_text("x"), "not listed"),
            ("deleted listed file", lambda d: next((d / "js").glob("loader.*.mjs")).unlink(), ""),
            ("abi downgrade in the manifest", lambda d: (d / "khan.web.json").write_text((d / "khan.web.json").read_text().replace("scalar-wasm-0", "scalar-wasm-9", 1)), ""),
            ("debug profile", lambda d: (d / "khan.web.json").write_text((d / "khan.web.json").read_text().replace('"profile": "release"', '"profile": "debug"').replace('"profile":"release"', '"profile":"debug"')), ""),
        ]:
            target = self.copy_dist()
            self.addCleanup(shutil.rmtree, target, True)
            mutate(target)
            with self.subTest(name), self.assertRaisesRegex(rw.WebDistError, text or "refused|ENOENT|no such"):
                rw.validate_directory(target)
            shutil.rmtree(target)

    def test_package_refuses_a_directory_the_producer_validator_refuses_and_a_duplicate(self):
        bad = self.copy_dist()
        (bad / "stray.js").write_text("x")
        with self.assertRaises(rw.WebDistError):
            rw.pack(bad, self.dir / "bad.tar")
        self.assertFalse((self.dir / "bad.tar").exists())


if __name__ == "__main__":
    unittest.main()
