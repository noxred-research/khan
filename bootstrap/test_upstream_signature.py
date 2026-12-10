#!/usr/bin/env python3
"""Tests for the local LLVM upstream-signature verification (K007-AC04).

Each guard rejects a doctored copy of the committed inputs. Run from khan/bootstrap:
python3 -m unittest test_upstream_signature
"""
import json
import os
import shutil
import tempfile
import unittest
from pathlib import Path

import upstream_signature as us

ARCHIVE = Path(os.environ.get(
    "KHAN_LLVM_ARCHIVE",
    os.path.join(os.environ.get("KHAN_TOOLCHAINS_DIR", "/opt/khan-toolchains"), "sources/llvm-project-23.1.7.src.tar.xz")))
HAVE_GPG = shutil.which("gpg") is not None
PIN = json.loads(us.PINS.read_text())["upstream"]
FILES = us.files_for(PIN["tag"])
SIGNER = "FFB3368980F3E6BB5737145A316C56D064CACBA5"


class Scratch:
    def __enter__(self):
        self.root = Path(tempfile.mkdtemp(prefix="khan-sig-"))
        self.directory = self.root / "sig"
        shutil.copytree(us.DIRECTORY, self.directory)
        self.pins = self.root / "pins.json"
        shutil.copy2(us.PINS, self.pins)
        return self

    def __exit__(self, *exc):
        shutil.rmtree(self.root, ignore_errors=True)

    def verify(self, archive=None):
        return us.verify(self.directory, self.pins, archive)

    def edit_pins(self, **changes):
        data = json.loads(self.pins.read_text())
        data["upstream"].update(changes)
        self.pins.write_text(json.dumps(data))


@unittest.skipUnless(HAVE_GPG, "gpg is not installed")
class TagSignature(unittest.TestCase):
    def test_committed_inputs_verify_without_the_archive(self):
        with Scratch() as s:
            receipt = s.verify()
        self.assertEqual(receipt["tag_object_reconstruction"]["git_sha1"], PIN["tag_object"])
        self.assertEqual(receipt["tag_signature"]["signer_fingerprint"], SIGNER)
        self.assertTrue(receipt["archive_signature"].startswith("not-checked"))
        self.assertTrue(receipt["key_authenticity"].startswith("corroborated"))
        self.assertEqual(receipt["independent_local_tag_signature_verification"],
                         "performed-with-corroborated-key-authenticity")

    def test_committed_receipt_matches_a_fresh_verification(self):
        committed = json.loads((us.ROOT / "upgrade/receipts/2026-12-10/upstream-signature.json").read_text())
        with Scratch() as s:
            fresh = s.verify()
        for key in ("pin", "inputs", "tag_object_reconstruction", "tag_signature", "listed_primary_keys",
                    "key_corroboration", "key_authenticity"):
            self.assertEqual(committed[key], fresh[key], key)

    def test_previous_pin_inputs_remain_as_history_and_verify_against_their_own_pin(self):
        # The 22.1.8 inputs stay committed; reconstructing its tag object from them still yields the
        # id the earlier pin recorded, and its tag signature still verifies with the same key list.
        history_pin = {"upstream": {
            "tag": "llvmorg-22.1.8", "tag_object": "e013073558445169e8732e25fa86e9913bfdd24e",
            "commit": "ca7933e47d3a3451d81e72ac174dcb5aa28b59d1",
            "source_archive_bytes": 167061596,
            "source_archive_sha256": "922f1817a0df7b1489272d18134ee0087a8b068828f87ac63b9861b1a9965888"}}
        with Scratch() as s:
            s.pins.write_text(json.dumps(history_pin))
            receipt = s.verify()
        self.assertEqual(receipt["tag_signature"]["signer_fingerprint"], SIGNER)
        self.assertEqual(receipt["tag_object_reconstruction"]["git_sha1"], history_pin["upstream"]["tag_object"])

    def test_edited_payload_is_refused(self):
        with Scratch() as s:
            path = s.directory / FILES["tag_payload"]
            path.write_bytes(path.read_bytes().replace(b"LLVM 23.1.7", b"LLVM 23.1.8"))
            with self.assertRaisesRegex(us.Refused, "hash to tag object"):
                s.verify()

    def test_edited_payload_with_matching_pin_still_fails_gpg(self):
        with Scratch() as s:
            path = s.directory / FILES["tag_payload"]
            payload = path.read_bytes().replace(b"LLVM 23.1.7", b"LLVM 23.1.8")
            path.write_bytes(payload)
            sig = (s.directory / FILES["tag_signature"]).read_bytes()
            s.edit_pins(tag_object=us.git_tag_object_id(payload, sig))
            with self.assertRaisesRegex(us.Refused, "gpg rejected"):
                s.verify()

    def test_pin_naming_another_commit_or_tag_is_refused(self):
        with Scratch() as s:
            s.edit_pins(commit="0" * 40)
            with self.assertRaisesRegex(us.Refused, "does not name the pinned commit"):
                s.verify()

    def test_signature_by_a_key_not_in_the_release_keys_is_refused(self):
        with Scratch() as s:
            keys = (s.directory / FILES["keys"]).read_text()
            block = keys.split("# Douglas Yung")[0]
            (s.directory / FILES["keys"]).write_text(block)
            with self.assertRaisesRegex(us.Refused, "gpg rejected"):
                s.verify()

    def test_missing_file_and_empty_key_file_are_refused(self):
        with Scratch() as s:
            (s.directory / FILES["archive_signature"]).unlink()
            with self.assertRaisesRegex(us.Refused, "missing"):
                s.verify()
        with Scratch() as s:
            (s.directory / FILES["keys"]).write_text("")
            with self.assertRaises(us.Refused):
                s.verify()

    def test_a_corroborating_copy_of_another_key_is_refused(self):
        with Scratch() as s:
            manifest = json.loads((s.directory / us.CORROBORATION_FILE).read_text())
            other = s.directory / "other-key.asc"
            # A different release signer's key block (Hans Wennborg) in place of the signer's key.
            keys = (s.directory / FILES["keys"]).read_text()
            other.write_text(keys.split("# Douglas Yung")[0])
            manifest["sources"][0].update(file=other.name, sha256=us.sha256_file(other))
            (s.directory / us.CORROBORATION_FILE).write_text(json.dumps(manifest))
            with self.assertRaisesRegex(us.Refused, "not a primary key"):
                s.verify()

    def test_an_edited_corroborating_key_file_is_refused(self):
        with Scratch() as s:
            manifest = json.loads((s.directory / us.CORROBORATION_FILE).read_text())
            path = s.directory / manifest["sources"][0]["file"]
            path.write_bytes(path.read_bytes() + b"\n")
            with self.assertRaisesRegex(us.Refused, "differs from its recorded SHA-256"):
                s.verify()

    def test_a_single_corroboration_source_is_not_enough(self):
        with Scratch() as s:
            manifest = json.loads((s.directory / us.CORROBORATION_FILE).read_text())
            manifest["sources"] = manifest["sources"][:1]
            (s.directory / us.CORROBORATION_FILE).write_text(json.dumps(manifest))
            with self.assertRaisesRegex(us.Refused, "at least two"):
                s.verify()

    def test_without_a_corroboration_manifest_authenticity_stays_unconfirmed(self):
        with Scratch() as s:
            (s.directory / us.CORROBORATION_FILE).unlink()
            receipt = s.verify()
        self.assertTrue(receipt["key_authenticity"].startswith("unconfirmed"))
        self.assertEqual(receipt["independent_local_tag_signature_verification"],
                         "performed-with-unconfirmed-key-authenticity")
        self.assertNotIn("key_corroboration", receipt)

    def test_archive_that_differs_from_the_pin_is_refused(self):
        with Scratch() as s:
            fake = s.root / "fake.tar.xz"
            fake.write_bytes(b"not llvm")
            with self.assertRaisesRegex(us.Refused, "not the pinned"):
                s.verify(fake)

    def test_archive_signature_over_other_bytes_fails_even_with_a_forged_pin(self):
        with Scratch() as s:
            fake = s.root / "fake.tar.xz"
            fake.write_bytes(b"not llvm")
            s.edit_pins(source_archive_bytes=fake.stat().st_size, source_archive_sha256=us.sha256(b"not llvm"))
            with self.assertRaisesRegex(us.Refused, "gpg rejected"):
                s.verify(fake)

    @unittest.skipUnless(ARCHIVE.is_file(), "pinned archive not available locally")
    def test_real_archive_verifies(self):
        with Scratch() as s:
            receipt = s.verify(ARCHIVE)
        self.assertEqual(receipt["archive_signature"]["signer_fingerprint"], SIGNER)

    def test_status_parser_rejects_partial_output(self):
        self.assertEqual(us.parse_signature_status("[GNUPG:] BADSIG ABC x\n"), (False, None, None))
        good = ("[GNUPG:] GOODSIG ABC Someone <s@x>\n[GNUPG:] VALIDSIG " + "A" * 40 + " 2026-01-01 1 0 4 0 22 10 00 " + "B" * 40 + "\n")
        self.assertEqual(us.parse_signature_status(good), (True, "B" * 40, "Someone <s@x>"))
        self.assertEqual(us.parse_signature_status(good + "[GNUPG:] NO_PUBKEY X\n"), (False, None, None))


if __name__ == "__main__":
    unittest.main()
