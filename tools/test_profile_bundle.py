"""Profile-bundle assembly and validation tests: every refusal rule has a killed mutant; the committed bundles are re-validated."""
import copy
import gzip
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import profile_bundle as pb

BINARY = {'commit': 'c' * 40, 'khan_sha256': 'a' * 64}
GOOD_CARGO = """   Compiling khan v0.1.0
     Running tests/alpha.rs (/nonexistent/debug/deps/alpha-1)
test one ... ok

test result: ok. 8 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 0.1s

     Running tests/beta.rs (/nonexistent/debug/deps/beta-2)
test two ... FAILED

test result: FAILED. 3 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.1s

     Running tests/gamma.rs (/nonexistent/debug/deps/gamma-3)
error: test failed
"""


class Sandbox:
    """A throw-away repository root so receipts, spec and bundles can be mutated freely."""
    def __init__(self, case):
        self.dir = tempfile.TemporaryDirectory()
        case.addCleanup(self.dir.cleanup)
        self.root = Path(self.dir.name)
        self.saved = pb.ROOT
        pb.ROOT = self.root
        case.addCleanup(lambda: setattr(pb, 'ROOT', self.saved))
        (self.root / 'receipts').mkdir()

    def receipt(self, name, text='{"ok": true}'):
        path = self.root / 'receipts' / name
        path.write_text(text)
        return pb.source(path)

    def row(self, row_id='runtime.x', dimension='runtime', status='observed-passed', **overrides):
        base = {'id': row_id, 'dimension': dimension, 'title': row_id, 'status': status, 'counts': pb.counts(executed=4, passed=4), 'reason': None,
                'sources': [self.receipt(f'{row_id}.json')], 'identity': {'artifact': {'khan_sha256': BINARY['khan_sha256']}}, 'binding': 'bundle-binary',
                'binding_note': None, 'environment_class': 'host-native', 'scope': None}
        base.update(overrides)
        return base

    def profile_rows(self, prefix='p'):
        return [self.row(f'abi.{prefix}', 'abi'), self.row(f'runtime.{prefix}', 'runtime'), self.row(f'safety.{prefix}', 'safety'),
                self.row(f'performance.{prefix}', 'performance', 'observed-recorded', binding='other-artifact', binding_note='measured earlier')]

    def write(self, rows, *, extra_profiles=(), support_state='experimental', profile_class='native-cpu'):
        spec = {'schema_version': 1, 'kind': 'x', 'profiles': [{'id': 'prof', 'class': profile_class, 'support_state': support_state, 'description': 'd', 'required_rows': [r['id'] for r in rows]}, *extra_profiles]}
        spec_path = self.root / 'spec.json'
        spec_path.write_text(json.dumps(spec))
        bundles = self.root / 'bundles'
        bundles.mkdir(exist_ok=True)
        bundle = {'schema_version': 1, 'kind': 'khan-environment-profile-bundle', 'profile': {k: spec['profiles'][0][k] for k in ('id', 'class', 'support_state', 'description')},
                  'bundle_binary': BINARY, 'qualification': 'not-qualified', 'publication_authorized': False, 'rows': rows}
        bundle['summary'] = pb.summarize(bundle)
        text = json.dumps(bundle, indent=1) + '\n'
        (bundles / 'prof.json').write_text(text)
        index = {'schema_version': 1, 'kind': 'i', 'qualification': 'not-qualified', 'publication_authorized': False, 'spec': pb.source(spec_path), 'bundle_binary': BINARY,
                 'profiles': [{'id': 'prof', 'file': 'prof.json', 'sha256': pb.sha256_bytes(text.encode()), 'support_state': support_state, 'summary': bundle['summary']}]}
        (bundles / 'index.json').write_text(json.dumps(index))
        return spec_path, bundles

    def rewrite_bundle(self, bundles, mutate, *, fix_index=True):
        bundle = json.loads((bundles / 'prof.json').read_text())
        mutate(bundle)
        bundle['summary'] = pb.summarize(bundle)
        text = json.dumps(bundle, indent=1) + '\n'
        (bundles / 'prof.json').write_text(text)
        if fix_index:
            index = json.loads((bundles / 'index.json').read_text())
            index['profiles'][0]['sha256'] = pb.sha256_bytes(text.encode())
            (bundles / 'index.json').write_text(json.dumps(index))


class CargoLogTests(unittest.TestCase):
    def test_each_binary_is_recorded_and_a_missing_result_is_never_a_pass(self):
        entries = pb.parse_cargo_log(GOOD_CARGO, None)
        self.assertEqual([(e['target'], e['result'], e['passed'], e['failed'], e['ignored']) for e in entries],
                         [('alpha', 'ok', 8, 0, 2), ('beta', 'failed', 3, 1, 0), ('gamma', 'no-result', 0, 0, 0)])
        self.assertEqual({e['executable_sha256'] for e in entries}, {None})

    def test_cargo_row_counts_failures_and_no_result_binaries(self):
        with tempfile.TemporaryDirectory() as folder:
            fresh = Path(folder)
            (fresh / 'cargo-tests.json').write_text(json.dumps({'source_commit': 'c', 'tools': {'rustc': 'x'}, 'targets': pb.parse_cargo_log(GOOD_CARGO, None)}))
            (fresh / 'cargo-tests.log.gz').write_bytes(gzip.compress(b'log'))
            saved = pb.ROOT
            pb.ROOT = fresh
            try:
                ctx = pb.Context.__new__(pb.Context)
                ctx.fresh, ctx.cache, ctx.binary = fresh, {}, BINARY
                good = pb.cargo_rows(ctx, 'safety', 'safety.t', 't', ['alpha'])
                bad = pb.cargo_rows(ctx, 'safety', 'safety.t', 't', ['alpha', 'beta', 'gamma'])
                with self.assertRaises(pb.BundleError):
                    pb.cargo_rows(ctx, 'safety', 'safety.t', 't', ['alpha', 'missing'])
            finally:
                pb.ROOT = saved
        self.assertEqual((good['status'], good['counts']['executed'], good['counts']['skipped']), ('observed-passed', 8, 2))
        self.assertEqual((bad['status'], bad['counts']['failed']), ('observed-failures', 2))


class ImageReproductionAndBindingTests(unittest.TestCase):
    def cubin(self, built, reproduced, *, nondeterministic=0, gap=None):
        """`reproduced` of the receipt's four images (a, b, c, d); `gap` maps image letters to the reason the CLI cannot express them."""
        box = Sandbox(self)
        receipt = box.receipt('rtx5080-atomic-receipt-2026-12-10.json')
        images = {letter: letter * 64 for letter in 'abcd'}
        got = {images[letter]: {} for letter in 'abcd'[:reproduced]}
        entry = {'receipt': receipt, 'expected_cubins': sorted(images.values()), 'reproduced': got, 'not_reproduced': sorted(set(images.values()) - set(got)), 'images_built': built,
                 'nondeterministic_images': [{'source': 'k.kh', 'workgroup_size': 1, 'first_sha256': 'e' * 64, 'second_sha256': 'f' * 64}] * nondeterministic, 'build_failures': []}
        (box.root / 'cubin-reproduction.json').write_text(json.dumps({'khan_binary_sha256': BINARY['khan_sha256'], 'receipts': [entry]}))
        (box.root / 'host-capabilities.json').write_text(json.dumps({'observed': {'nvidia': {'output': 'GPU 0: NVIDIA GeForce RTX 5080 (UUID: GPU-00000000-0000-0000-0000-000000000000)'}}}))
        gap_path = None
        if gap is not None:
            gap_path = box.root / 'cli-gap.json'
            gap_path.write_text(json.dumps({'matchedByCli': sorted(images[l] for l in 'abcd'[:reproduced]), 'expectedCubinSha256': sorted(images.values()),
                                            'unmatched': [{'sha256': images[l], 'reason': reason} for l, reason in gap.items()]}))
        ctx = pb.Context.__new__(pb.Context)
        ctx.fresh, ctx.cache, ctx.binary = box.root, {}, BINARY
        return pb.cubin_row(ctx, 'abi.x', 't', ('atomic-receipt',), gap_path)

    def test_images_the_binary_emits_with_other_digests_are_failures_not_unmeasured(self):
        row = self.cubin(built=4, reproduced=0)
        self.assertEqual((row['status'], row['counts']['executed'], row['counts']['passed'], row['counts']['failed'], row['binding']), ('observed-failures', 4, 0, 4, 'other-artifact'))
        self.assertTrue(row['binding_note'])

    def test_a_binary_that_emits_no_image_is_unmeasured(self):
        row = self.cubin(built=0, reproduced=0)
        self.assertEqual(row['status'], 'unmeasured')
        self.assertTrue(row['reason'])

    def test_every_image_reproduced_and_emitted_twice_identically_is_a_pass_on_the_observed_device(self):
        row = self.cubin(built=4, reproduced=4)
        self.assertEqual((row['status'], row['binding'], row['counts']['nondeterministic']), ('observed-passed', 'reproduced-artifact', 0))
        self.assertEqual(row['identity']['device'], 'NVIDIA GeForce RTX 5080, sm_120')

    def test_an_image_that_differs_between_two_emissions_fails_the_row_even_when_its_digest_matches(self):
        row = self.cubin(built=4, reproduced=4, nondeterministic=1)
        self.assertEqual((row['status'], row['counts']['nondeterministic']), ('observed-failures', 1))
        self.assertIn('differed between two emissions', row['binding_note'])

    def test_images_no_cli_source_expresses_are_skipped_with_their_reason_and_never_counted_as_passes(self):
        row = self.cubin(built=4, reproduced=2, gap={'c': 'IR-only layout', 'd': 'IR-only layout'})
        self.assertEqual((row['status'], row['counts']['executed'], row['counts']['passed'], row['counts']['skipped']), ('observed-passed', 2, 2, 2))
        self.assertIn('IR-only layout', row['scope'])

    def test_a_gap_receipt_that_does_not_account_for_every_unreproduced_image_is_refused(self):
        with self.assertRaises(pb.BundleError):
            self.cubin(built=4, reproduced=2, gap={'c': 'IR-only layout'})

    def test_a_second_emission_runs_in_another_directory_time_zone_and_locale_and_reports_a_differing_digest(self):
        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder)
            first = work / 'image.bin'
            probe = [sys.executable, '-c', 'import os,sys;open(sys.argv[1],"w").write(os.environ.get("TZ","")+"|"+os.getcwd())', str(first)]
            subprocess.run(probe, check=True, env={**os.environ, 'TZ': 'UTC'}, cwd=work)
            self.assertNotEqual(pb.emit_again(probe, first, work), pb.sha256_file(first))
            stable = [sys.executable, '-c', 'import sys;open(sys.argv[1],"w").write("same")', str(first)]
            subprocess.run(stable, check=True)
            self.assertEqual(pb.emit_again(stable, first, work), pb.sha256_file(first))
            failing = [sys.executable, '-c', 'raise SystemExit(3)', str(first)]
            self.assertIsNone(pb.emit_again(failing, first, work))

    def test_an_engine_build_without_a_binding_receipt_is_unmeasured_not_an_error(self):
        box = Sandbox(self)
        (box.root / 'evidence/web/registry').mkdir(parents=True)
        (box.root / 'evidence/web/registry/matrix-v1.json').write_text('{}')
        ctx = pb.Context.__new__(pb.Context)
        ctx.fresh, ctx.cache, ctx.binary = box.root, {}, BINARY
        row = pb.bindings_row(ctx, 'playwright-chromium-9999')
        self.assertEqual((row['status'], row['binding']), ('unmeasured', 'not-applicable'))
        self.assertIn('playwright-chromium-9999', row['reason'])


class ValidationTests(unittest.TestCase):
    def check(self, mutate, expect, *, raw_row=None):
        box = Sandbox(self)
        rows = box.profile_rows()
        spec_path, bundles = box.write(rows)
        self.assertEqual(pb.validate(spec_path, bundles), [], 'the unmutated bundle must be complete')
        box.rewrite_bundle(bundles, mutate)
        problems = pb.validate(spec_path, bundles)
        self.assertTrue(any(expect in p for p in problems), (expect, problems))

    def test_complete_bundle_validates(self):
        box = Sandbox(self)
        spec_path, bundles = box.write(box.profile_rows())
        self.assertEqual(pb.validate(spec_path, bundles), [])

    def test_dropped_required_row_is_refused(self):
        self.check(lambda b: b['rows'].pop(1), 'required row runtime.p is missing')

    def test_dimension_without_any_row_is_refused(self):
        self.check(lambda b: b.update(rows=[r for r in b['rows'] if r['dimension'] != 'safety']), 'no safety row')

    def test_vacuous_observation_is_refused(self):
        self.check(lambda b: b['rows'][1].update(counts=pb.counts(executed=0)), 'zero executed')

    def test_status_contradicting_counts_is_refused(self):
        self.check(lambda b: b['rows'][1]['counts'].update(passed=3, failed=1), 'observed-passed contradicts')
        self.check(lambda b: b['rows'][1].update(status='observed-failures'), 'observed-failures without failures')
        self.check(lambda b: b['rows'][3]['counts'].update(passed=2, failed=2), 'failures present but status')

    def test_unmeasured_and_unsupported_rows_need_a_reason_and_cannot_carry_passes(self):
        self.check(lambda b: b['rows'][1].update(status='unmeasured', counts=None, reason=''), 'without a reason')
        self.check(lambda b: b['rows'][1].update(status='unsupported', reason='no device'), 'carries passing counts')

    def test_observed_row_without_identity_or_receipt_is_refused(self):
        self.check(lambda b: b['rows'][1].update(identity={}), 'without artifact/tool identity')
        self.check(lambda b: b['rows'][1].update(sources=[]), 'consumes no receipt')

    def test_binding_labels_must_be_true(self):
        self.check(lambda b: b['rows'][1].update(identity={'artifact': {'khan_sha256': 'b' * 64}}), 'labelled bundle-binary but')
        self.check(lambda b: b['rows'][3].update(binding_note=None), 'other-artifact row without a binding note')
        self.check(lambda b: b['rows'][1].update(binding='verified'), 'unknown binding')

    def test_software_adapter_cannot_sit_in_a_hardware_row(self):
        self.check(lambda b: b['rows'][1].update(environment_class='real-browser-hw', identity={'artifact': {'khan_sha256': BINARY['khan_sha256']}, 'adapter': {'vendor': 'google', 'architecture': 'swiftshader'}}),
                   'names a software adapter')

    def test_stale_or_missing_receipt_digest_is_refused(self):
        box = Sandbox(self)
        spec_path, bundles = box.write(box.profile_rows())
        target = box.root / 'receipts/runtime.p.json'
        target.write_text('{"ok": false}')
        self.assertTrue(any('stale digest' in p for p in pb.validate(spec_path, bundles)))
        target.unlink()
        self.assertTrue(any('is missing' in p for p in pb.validate(spec_path, bundles)))

    def test_qualification_claims_are_refused_everywhere(self):
        self.check(lambda b: b['profile'].update(support_state='qualified'), 'cannot issue')
        self.check(lambda b: b.update(qualification='qualified'), 'cannot issue')
        self.check(lambda b: b.update(publication_authorized=True), 'cannot issue')
        box = Sandbox(self)
        spec_path, bundles = box.write(box.profile_rows(), support_state='qualified')
        self.assertTrue(any('not issued by this tool' in p for p in pb.validate(spec_path, bundles)))

    def test_tampered_bundle_bytes_summary_and_spec_are_refused(self):
        box = Sandbox(self)
        spec_path, bundles = box.write(box.profile_rows())
        box.rewrite_bundle(bundles, lambda b: b['rows'][1]['counts'].update(passed=4), fix_index=False)
        text = (bundles / 'prof.json').read_text().replace('"passed": 4', '"passed": 3', 1)
        (bundles / 'prof.json').write_text(text)
        self.assertTrue(any('differ from the index digest' in p for p in pb.validate(spec_path, bundles)))
        box2 = Sandbox(self)
        spec2, bundles2 = box2.write(box2.profile_rows())
        bundle = json.loads((bundles2 / 'prof.json').read_text()); bundle['summary']['runtime']['rows'] = 9
        text2 = json.dumps(bundle, indent=1) + '\n'; (bundles2 / 'prof.json').write_text(text2)
        index = json.loads((bundles2 / 'index.json').read_text()); index['profiles'][0]['sha256'] = pb.sha256_bytes(text2.encode()); (bundles2 / 'index.json').write_text(json.dumps(index))
        self.assertTrue(any('summary does not match' in p for p in pb.validate(spec2, bundles2)))
        spec2.write_text(spec2.read_text().replace('"description": "d"', '"description": "changed"'))
        self.assertTrue(any('profile spec changed' in p for p in pb.validate(spec2, bundles2)))

    def test_missing_profile_and_unavailable_profile_with_observed_rows_are_refused(self):
        box = Sandbox(self)
        extra = {'id': 'ghost', 'class': 'unavailable', 'support_state': 'unsupported', 'description': 'd', 'required_rows': []}
        spec_path, bundles = box.write(box.profile_rows(), extra_profiles=[extra])
        self.assertTrue(any('ghost: profile has no bundle' in p for p in pb.validate(spec_path, bundles)))
        box2 = Sandbox(self)
        spec2, bundles2 = box2.write(box2.profile_rows(), profile_class='unavailable', support_state='unsupported')
        self.assertTrue(any('unavailable profile carries observed rows' in p for p in pb.validate(spec2, bundles2)))

    def test_unavailable_rows_are_explicit_unsupported_with_a_reason_and_a_receipt(self):
        box = Sandbox(self)
        profile = {'id': 'arm', 'unavailable': {'reason': 'no AArch64 machine', 'sources': [box.receipt('host.json')['path']]}}
        rows = pb.unsupported_rows(profile)
        self.assertEqual([r['dimension'] for r in rows], list(pb.DIMENSIONS))
        self.assertTrue(all(r['status'] == 'unsupported' and r['reason'] and r['sources'] for r in rows))


class CommittedBundleTests(unittest.TestCase):
    bundles = pb.ROOT / 'evidence/profiles/bundles-v1'

    def committed(self):
        done = subprocess.run(['git', '-C', str(pb.ROOT), 'cat-file', '-e', 'HEAD:evidence/profiles/bundles-v1/index.json'], capture_output=True)
        if done.returncode != 0:
            self.skipTest('profile bundles are not committed at HEAD yet')

    def test_committed_bundles_are_complete_and_their_receipts_match_head(self):
        self.committed()
        self.assertEqual(pb.validate(pb.SPEC_PATH, self.bundles, rev='HEAD'), [])

    def test_committed_bundles_cover_every_spec_profile_and_unavailable_ones_are_unsupported(self):
        self.committed()
        spec = pb.load(pb.SPEC_PATH)
        index = json.loads((self.bundles / 'index.json').read_text())
        self.assertEqual([p['id'] for p in index['profiles']], [p['id'] for p in spec['profiles']])
        for profile in spec['profiles']:
            bundle = json.loads((self.bundles / f'{profile["id"]}.json').read_text())
            self.assertIn(bundle['profile']['support_state'], pb.SUPPORT_STATES)
            if profile['class'] == 'unavailable':
                self.assertEqual({r['status'] for r in bundle['rows']}, {'unsupported'})
            else:
                self.assertEqual({r['dimension'] for r in bundle['rows']}, set(pb.DIMENSIONS))

    def test_a_mutated_copy_of_a_real_bundle_is_refused(self):
        self.committed()
        with tempfile.TemporaryDirectory() as folder:
            copy_dir = Path(folder) / 'b'
            copy_dir.mkdir()
            for path in self.bundles.glob('*.json'):
                (copy_dir / path.name).write_text(path.read_text())
            name = 'x86_64-linux-glibc-native-cpu.json'
            bundle = json.loads((copy_dir / name).read_text())
            bundle['rows'] = [r for r in bundle['rows'] if r['dimension'] != 'performance']
            bundle['summary'] = pb.summarize(bundle)
            text = json.dumps(bundle, indent=1) + '\n'
            (copy_dir / name).write_text(text)
            index = json.loads((copy_dir / 'index.json').read_text())
            next(p for p in index['profiles'] if p['file'] == name)['sha256'] = pb.sha256_bytes(text.encode())
            (copy_dir / 'index.json').write_text(json.dumps(index))
            problems = pb.validate(pb.SPEC_PATH, copy_dir, rev='HEAD')
        self.assertTrue(any('no performance row' in p for p in problems), problems)


if __name__ == '__main__':
    unittest.main()
