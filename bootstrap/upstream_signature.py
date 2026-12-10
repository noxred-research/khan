#!/usr/bin/env python3
"""Local verification of the pinned LLVM upstream signatures (P001-T06, K007-AC04).

`pins.json` records that GitHub reports a verified tag signature. This script performs
the local half with GnuPG, offline, from bytes committed under
`upgrade/upstream-signature/` for the pinned release (file names carry its version):

* the tag object `pins.upstream.tag_object` is reconstructed from the signed payload
  and the detached tag signature and must hash (git's `tag <len>\\0` SHA-1) to exactly
  that object id; the payload must name the pinned commit and tag;
* GnuPG verifies the tag signature and, when `--archive` is given, the release
  signature of the pinned source archive (whose size and SHA-256 must equal the pin);
* each signer's primary key fingerprint must be one the committed LLVM
  `release-keys.asc` lists.

What this does NOT establish: that the signer is who the release keys say. The
committed `release-keys.asc` was fetched over TLS from releases.llvm.org. When
`corroboration.json` lists independently fetched copies of the signer's public key
(a different host: the GitHub account key listing and a public OpenPGP keyserver),
each signer fingerprint must also be the primary fingerprint of every listed copy
and the receipt reports `key_authenticity: corroborated`. That is agreement of
independent TLS channels, not a web-of-trust certification or an in-person check;
without `corroboration.json` the receipt reports `key_authenticity: unconfirmed`.
`pins.json` keeps `independent_local_tag_signature_verification` false until a
human reviewer confirms the fingerprints (see the pin review record).

  python3 bootstrap/upstream_signature.py verify [--archive PATH] [--out RECEIPT.json]
Exit 0: every requested check passed. Exit 1: a check failed. Exit 2: gpg is missing.
"""
import argparse
import hashlib
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
DIRECTORY = ROOT / "upgrade" / "upstream-signature"
PINS = ROOT / "pins.json"
KEYS_FILE = "release-keys.asc"
CORROBORATION_FILE = "corroboration.json"
SOURCE = "https://releases.llvm.org/release-keys.asc"


def files_for(tag):
    """Committed input file names for a pinned tag such as `llvmorg-23.1.7`."""
    version = tag.removeprefix("llvmorg-")
    return {
        "keys": KEYS_FILE,
        "tag_payload": f"llvm-{version}.tag-payload",
        "tag_signature": f"llvm-{version}.tag-signature.asc",
        "archive_signature": f"llvm-project-{version}.src.tar.xz.sig",
    }


class Refused(Exception):
    pass


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def sha256_file(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as source:
        for chunk in iter(lambda: source.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def git_tag_object_id(payload, signature):
    body = payload + signature
    return hashlib.sha1(b"tag %d\0" % len(body) + body).hexdigest()


def gpg(home, *args, stdin=None):
    result = subprocess.run(
        ["gpg", "--batch", "--no-tty", "--homedir", str(home), "--status-fd", "1", *args],
        input=stdin, capture_output=True, check=False)
    return result.returncode, result.stdout.decode(errors="replace")


def key_fingerprints(home):
    result = subprocess.run(
        ["gpg", "--batch", "--no-tty", "--homedir", str(home), "--with-colons", "--list-keys"],
        capture_output=True, check=False)
    primaries, current, expect_primary = {}, None, False
    for line in result.stdout.decode().splitlines():
        fields = line.split(":")
        if fields[0] == "pub":
            current, expect_primary = None, True
        elif fields[0] == "fpr" and expect_primary:
            current = fields[9]
            primaries[current] = None
            expect_primary = False
        elif fields[0] == "uid" and current and primaries[current] is None:
            primaries[current] = fields[9]
    return primaries


def file_primary_fingerprints(home, path):
    """Primary key fingerprints in a key file, listed without importing it (keyserver copies that
    strip unverified user IDs are not listable after an import)."""
    result = subprocess.run(
        ["gpg", "--batch", "--no-tty", "--homedir", str(home), "--with-colons",
         "--import-options", "show-only", "--import", str(path)],
        capture_output=True, check=False)
    if result.returncode != 0:
        return None
    primaries, expect_primary = [], False
    for line in result.stdout.decode().splitlines():
        fields = line.split(":")
        if fields[0] == "pub":
            expect_primary = True
        elif fields[0] == "fpr" and expect_primary:
            primaries.append(fields[9])
            expect_primary = False
    return primaries


def parse_signature_status(status):
    """(good, signer primary fingerprint, signer user id) from gpg --status-fd output."""
    good = re.search(r"^\[GNUPG:\] GOODSIG \S+ (.+)$", status, re.M)
    valid = re.search(r"^\[GNUPG:\] VALIDSIG \S+ \S+ \S+ \S+ \S+ \S+ \S+ \S+ \S+ ([0-9A-F]{40})$", status, re.M)
    bad = re.search(r"^\[GNUPG:\] (BADSIG|ERRSIG|NO_PUBKEY|EXPKEYSIG|REVKEYSIG)", status, re.M)
    if bad or not good or not valid:
        return False, None, None
    return True, valid.group(1), good.group(1)


def check_signature(home, signature_path, data_path, primaries):
    code, status = gpg(home, "--verify", str(signature_path), str(data_path))
    good, fingerprint, uid = parse_signature_status(status)
    if code != 0 or not good:
        raise Refused(f"gpg rejected {Path(signature_path).name} over {Path(data_path).name} (exit {code})")
    if fingerprint not in primaries:
        raise Refused(f"signer {fingerprint} is not a primary key listed in release-keys.asc")
    return {"signer_fingerprint": fingerprint, "signer": primaries[fingerprint], "gpg_user_id": uid}


def corroborate(directory, signers):
    """Check every signer fingerprint against independently fetched copies of the signer key.

    Returns None when no corroboration manifest is committed (pins from before the manifest)."""
    manifest_path = Path(directory) / CORROBORATION_FILE
    if not manifest_path.is_file():
        return None
    manifest = json.loads(manifest_path.read_text())
    if manifest.get("kind") != "khan-llvm-signer-key-corroboration" or manifest.get("schema_version") != 1:
        raise Refused(f"{CORROBORATION_FILE} kind/schema mismatch")
    sources = manifest.get("sources")
    if not isinstance(sources, list) or len(sources) < 2:
        raise Refused("key corroboration needs at least two independently fetched key sources")
    rows = []
    for source in sources:
        path = Path(directory) / source["file"]
        if not path.is_file():
            raise Refused(f"missing corroborating key file {path}")
        digest = sha256_file(path)
        if digest != source["sha256"]:
            raise Refused(f"corroborating key file {path.name} differs from its recorded SHA-256")
        with tempfile.TemporaryDirectory(prefix="khan-llvm-corroboration-") as home:
            Path(home).chmod(0o700)
            primaries = file_primary_fingerprints(home, path)
        if not primaries:
            raise Refused(f"gpg found no primary key in corroborating key file {path.name}")
        for signer in signers:
            if signer not in primaries:
                raise Refused(f"signer {signer} is not a primary key in {path.name} ({source['url']})")
        rows.append({"url": source["url"], "file": source["file"], "sha256": digest,
                     "primary_fingerprints": sorted(primaries)})
    return {"fetched_at": manifest["fetched_at"], "sources": rows}


def verify(directory=DIRECTORY, pins_path=PINS, archive=None):
    if shutil.which("gpg") is None:
        raise FileNotFoundError("gpg")
    pins = json.loads(Path(pins_path).read_text())["upstream"]
    blobs = {}
    files = files_for(pins["tag"])
    for name, filename in files.items():
        path = Path(directory) / filename
        if not path.is_file():
            raise Refused(f"missing {path}")
        blobs[name] = path.read_bytes()
    payload, signature = blobs["tag_payload"], blobs["tag_signature"]
    object_id = git_tag_object_id(payload, signature)
    if object_id != pins["tag_object"]:
        raise Refused(f"payload and signature hash to tag object {object_id}, not the pinned {pins['tag_object']}")
    lines = payload.decode().split("\n")
    if lines[0] != f"object {pins['commit']}" or f"tag {pins['tag']}" not in lines:
        raise Refused("signed tag payload does not name the pinned commit and tag")
    receipt = {
        "schema_version": 1,
        "kind": "khan-llvm-upstream-signature-receipt",
        "pin": {"tag": pins["tag"], "tag_object": pins["tag_object"], "commit": pins["commit"]},
        "inputs": {name: {"file": files[name], "sha256": sha256(blobs[name])} for name in files},
        "keys_source": SOURCE,
        "tag_object_reconstruction": {"git_sha1": object_id, "equals_pin": True},
        "key_authenticity": "unconfirmed: release-keys.asc was fetched over TLS from releases.llvm.org; fingerprints are not certified or compared out of band",
        "independent_local_tag_signature_verification": "performed-with-unconfirmed-key-authenticity",
    }
    with tempfile.TemporaryDirectory(prefix="khan-llvm-gnupg-") as home:
        Path(home).chmod(0o700)
        code, _ = gpg(home, "--import", str(Path(directory) / files["keys"]))
        if code != 0:
            raise Refused("gpg could not import release-keys.asc")
        primaries = key_fingerprints(home)
        if not primaries:
            raise Refused("release-keys.asc listed no keys")
        receipt["listed_primary_keys"] = [{"fingerprint": f, "user_id": u} for f, u in sorted(primaries.items())]
        with tempfile.TemporaryDirectory(prefix="khan-llvm-tag-") as work:
            tag_payload = Path(work) / "payload"
            tag_payload.write_bytes(payload)
            tag_signature = Path(work) / "payload.asc"
            tag_signature.write_bytes(signature)
            receipt["tag_signature"] = check_signature(home, tag_signature, tag_payload, primaries)
        if archive is not None:
            archive = Path(archive)
            size = archive.stat().st_size
            digest = sha256_file(archive)
            if size != pins["source_archive_bytes"] or digest != pins["source_archive_sha256"]:
                raise Refused(f"archive {archive} is {size} bytes / {digest}, not the pinned {pins['source_archive_bytes']} / {pins['source_archive_sha256']}")
            receipt["archive_signature"] = {
                "archive_bytes": size, "archive_sha256": digest,
                **check_signature(home, Path(directory) / files["archive_signature"], archive, primaries)}
        else:
            receipt["archive_signature"] = "not-checked: no --archive supplied"
        signers = {receipt["tag_signature"]["signer_fingerprint"]}
        if isinstance(receipt["archive_signature"], dict):
            signers.add(receipt["archive_signature"]["signer_fingerprint"])
        corroboration = corroborate(directory, sorted(signers))
        if corroboration is not None:
            receipt["key_corroboration"] = corroboration
            receipt["key_authenticity"] = (
                "corroborated: every signer primary fingerprint is also the primary key fingerprint of "
                f"{len(corroboration['sources'])} independently fetched copies of the signer key "
                "(different hosts, TLS only); not a web-of-trust certification or an out-of-band human check")
            receipt["independent_local_tag_signature_verification"] = "performed-with-corroborated-key-authenticity"
    return receipt


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="command", required=True)
    v = sub.add_parser("verify")
    v.add_argument("--archive", help="local llvm-project source archive to verify against the release signature")
    v.add_argument("--out", help="write the JSON receipt here")
    args = ap.parse_args(argv)
    try:
        receipt = verify(archive=args.archive)
    except FileNotFoundError:
        print("gpg is not installed; nothing verified", file=sys.stderr)
        return 2
    except Refused as exc:
        print(f"REFUSED: {exc}", file=sys.stderr)
        return 1
    text = json.dumps(receipt, indent=2) + "\n"
    if args.out:
        Path(args.out).write_text(text)
    print(text, end="")
    return 0


if __name__ == "__main__":
    sys.exit(main())
