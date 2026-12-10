"""Importer tests for the browser evidence matrix. Tamper cases work on temporary copies of the
real receipts; nothing here executes a browser or marks anything qualified."""
import contextlib
import copy
import io
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest
import unittest.mock

import browser_matrix
import evidence

ROOT = Path(__file__).resolve().parents[1]
COPIED = ('evidence/web', 'web/qualification/policies')
COPIED_FILES = ('conformance/lexical-wasm-v1.json', 'web/qualification/budgets-v1.json')


def registry():
    return json.loads((ROOT / 'evidence/registry.json').read_text())


def spec_and_receipt(family, profile='system-chrome'):
    contract, _ = browser_matrix.load_browser_contract(ROOT)
    spec = next(s for s in contract['families'] if s['id'] == family)
    index = json.loads((ROOT / spec['directory'] / 'index.json').read_text())
    entry = next(e for e in index['receipts'] if e['profile_id'] == profile)
    receipt = json.loads((ROOT / spec['directory'] / entry['file']).read_text())
    return spec, receipt, entry, index


class TemporaryTree(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='khan-browser-matrix-')
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for folder in COPIED:
            shutil.copytree(ROOT / folder, self.root / folder)
        for name in COPIED_FILES:
            (self.root / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, self.root / name)
        self.registry = registry()

    def validate(self):
        return browser_matrix.validate_browser_evidence(self.root, self.registry)

    def rewrite(self, relative, mutate):
        path = self.root / relative
        value = json.loads(path.read_text())
        mutate(value)
        path.write_text(json.dumps(value, indent=2) + '\n')


class MatrixTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.contract, cls.contract_sha = browser_matrix.load_browser_contract(ROOT)
        cls.matrix = browser_matrix.build_browser_matrix(ROOT, cls.contract, cls.contract_sha)

    def test_matrix_records_exact_identities_and_never_qualifies(self):
        matrix = browser_matrix.validate_browser_evidence(ROOT, registry())
        self.assertEqual(matrix, json.loads((ROOT / browser_matrix.BROWSER_MATRIX).read_text()))
        self.assertEqual((matrix['qualification'], matrix['publication_authorized']), ('not-qualified', False))
        self.assertEqual(sorted(f for build in matrix['compiler_builds'] for f in build['families']), sorted(f['id'] for f in matrix['families']))
        profiles = {p['id']: p for p in matrix['profiles']}
        self.assertEqual(set(profiles), {'playwright-chromium-1255', 'playwright-firefox-1572', 'playwright-webkit-2388', 'system-chrome', 'system-chrome-sw-adapter', 'system-edge', 'system-epiphany', 'system-firefox'})
        self.assertEqual(profiles['system-chrome']['engine']['version_output'], 'Google Chrome 158.0.8127.107')
        self.assertEqual(profiles['system-chrome']['engine']['major'], 158)
        self.assertTrue(all(p['support_state'] in {'experimental-unqualified', 'unsupported'} for p in profiles.values()))
        self.assertEqual(profiles['playwright-webkit-2388']['support_state'], 'unsupported')
        self.assertEqual(profiles['playwright-webkit-2388']['admitted_families'], [])
        for family in matrix['families']:
            for record in family['receipts']:
                self.assertEqual(record['sha256'], evidence.digest((ROOT / record['file']).read_bytes()))
                self.assertEqual(record['size_bytes'], (ROOT / record['file']).stat().st_size)
                if record['state'] != 'unsupported':
                    self.assertTrue(record['artifacts'] and record['flags'] and record['engine']['version_output'])
                    self.assertEqual(record['counts']['discovered'], record['counts']['executed'] + record['counts']['skipped'])
                    self.assertEqual(record['counts']['vacuous'], 0)
        gates = {gate['id'] for gate in matrix['unmeasured_gates']}
        for required in self.contract['required_unmeasured']:
            self.assertIn(required, gates)
        historical = {item['path']: item['sha256'] for item in matrix['historical_views']}
        self.assertEqual(historical['evidence/web/environments-v1.json'], evidence.digest((ROOT / 'evidence/web/environments-v1.json').read_bytes()))
        old = json.loads((ROOT / 'evidence/web/environments-v1.json').read_text())
        self.assertEqual(old['superseded_for_current_evidence_by'], browser_matrix.BROWSER_MATRIX)
        self.assertEqual(len(old['profiles']), 7)

    def test_software_and_hardware_classes_are_separate(self):
        wgsl = next(f for f in self.matrix['families'] if f['id'] == 'webgpu-wgsl')
        classes = {r['profile_id']: r['environment_class'] for r in wgsl['receipts']}
        self.assertEqual(classes['system-chrome-sw-adapter'], 'real-browser-sw')
        for hardware in ('system-chrome', 'system-edge', 'playwright-chromium-1255'):
            self.assertEqual(classes[hardware], 'real-browser-hw')
        for unavailable in ('system-firefox', 'system-epiphany', 'playwright-firefox-1572', 'playwright-webkit-2388'):
            self.assertIsNone(classes[unavailable])
        by_test = {c['test_id']: c for c in self.matrix['contributions']}
        self.assertEqual(by_test['KSEC-browser-wgsl-002']['profiles'], ['system-chrome-sw-adapter'])
        self.assertNotIn('system-chrome-sw-adapter', by_test['KSEC-browser-wgsl-001']['profiles'])
        with self.assertRaisesRegex(evidence.EvidenceError, 'required environment unavailable'):
            browser_matrix.admit_browser_matrix(ROOT, registry(), required_environment='real-browser-hw', criterion='K019-AC01')
        verdict = browser_matrix.admit_browser_matrix(ROOT, registry(), required_environment='real-browser-hw')
        self.assertEqual({c['environment_class'] for c in verdict['contributions']}, {'real-browser-hw'})
        self.assertEqual((verdict['criterion_state'], verdict['profile_state']), ('not-qualified', 'experimental'))

    def test_vacuous_zero_skipped_and_failing_executions_are_refused_or_retained(self):
        for family in ('cpu-handoff', 'host-authority', 'web-dist', 'bundlers', 'offline-update', 'policy', 'budgets', 'webgpu-wgsl'):
            spec, receipt, entry, index = spec_and_receipt(family)
            canary = spec['canary']
            rows = browser_matrix._dig(receipt, canary['rows'])
            at = next(i for i, row in enumerate(rows) if any(browser_matrix._present(row.get(k)) for k in canary['erase']))
            vacuous, emptied, skipped = copy.deepcopy(receipt), copy.deepcopy(receipt), copy.deepcopy(receipt)
            for key in canary['erase']:
                browser_matrix._dig(vacuous, canary['rows'])[at].pop(key, None)
            browser_matrix._dig(emptied, canary['rows']).clear()
            browser_matrix._dig(skipped, canary['rows'])[at][canary['status_key']] = canary['skip']
            with self.assertRaisesRegex(evidence.EvidenceError, 'vacuous required execution|disagrees with itemized rows', msg=family):
                browser_matrix.import_browser_receipt(spec, vacuous, entry, index, ROOT)
            for bad in (emptied, skipped):
                with self.assertRaises(evidence.EvidenceError, msg=family):
                    browser_matrix.import_browser_receipt(spec, bad, entry, index, ROOT)
        records = {(f['id'], r['profile_id']): r for f in self.matrix['families'] for r in f['receipts']}
        webkit = records[('cpu-handoff', 'playwright-webkit-2388')]
        self.assertEqual((webkit['state'], webkit['counts']['executed'], webkit['environment_class']), ('unsupported', 0, None))
        self.assertIn('launch failure', webkit['reason'])
        policy = records[('policy', 'system-epiphany')]
        self.assertEqual(policy['state'], 'observed-failures')
        self.assertEqual(policy['counts']['failed'], 11)
        self.assertEqual(len(policy['failed_rows']), 11)
        budgets = records[('budgets', 'playwright-chromium-1255')]
        self.assertEqual(budgets['state'], 'observed-failures')
        self.assertTrue(all('/' in row for row in budgets['failed_rows']) and budgets['failed_rows'])
        self.assertEqual(records[('budgets', 'system-chrome')]['state'], 'observed-failures')
        firefox_gpu = records[('webgpu-wgsl', 'system-firefox')]
        self.assertEqual((firefox_gpu['state'], firefox_gpu['adapter']['kind']), ('unsupported', 'unavailable'))
        contributions = {c['test_id']: c for c in self.matrix['contributions']}
        self.assertEqual(contributions['KPERF-002']['profiles'], [])
        self.assertNotIn('system-epiphany', contributions['KSEC-browser-policy-001']['profiles'])

    def test_every_family_kills_its_seeded_mutants_through_the_importer(self):
        kills = self.matrix['canaries']
        self.assertEqual(kills['seed'], 29)
        self.assertEqual(set(kills['families']), {f['id'] for f in self.contract['families']})
        for family, results in kills['families'].items():
            self.assertGreaterEqual(len(results), 13, family)
            self.assertTrue(all(item['outcome'] == 'killed' for item in results), (family, results))
        self.assertIn('hardware-substitution', {c['id'] for c in kills['families']['webgpu-wgsl']})
        self.assertEqual(browser_matrix._run_browser_canaries(ROOT, self.contract), kills)

    def test_a_weakened_importer_lets_a_canary_survive(self):
        original = browser_matrix._observed
        browser_matrix._observed = lambda spec, cls, row: True
        self.addCleanup(setattr, browser_matrix, '_observed', original)
        survived = {family for family, results in browser_matrix._run_browser_canaries(ROOT, self.contract)['families'].items()
                    for item in results if item['outcome'] == 'survived'}
        self.assertTrue(survived, 'the vacuity canary must detect an importer that stops checking observations')

    def test_requalification_triggers_name_the_changed_input_and_owner(self):
        changed = copy.deepcopy(self.matrix)
        profile = next(p for p in changed['profiles'] if p['id'] == 'system-chrome')
        inputs = profile['requalification']['inputs']
        inputs['browser-major'] = 159
        inputs['compiler']['cpu-handoff.compiler_sha256'] = '0' * 64
        inputs['launch-flags']['cpu-handoff']['plain'].append('--enable-unsafe-webgpu')
        inputs['device-profile']['adapters']['webgpu-wgsl']['vendor'] = 'amd'
        found = browser_matrix.requalification_triggers(self.matrix, changed, self.contract)
        self.assertEqual({(f['profile'], f['trigger']) for f in found}, {('system-chrome', t) for t in ('browser-major', 'compiler', 'launch-flags', 'device-profile')})
        self.assertTrue(all(f['owner_role'] for f in found))
        changed['profiles'] = [p for p in changed['profiles'] if p['id'] != 'system-edge']
        self.assertIn({'profile': 'system-edge', 'trigger': 'profile-set', 'change': 'removed', 'owner_role': next(t['owner_role'] for t in self.contract['triggers'] if t['id'] == 'profile-set')},
                      browser_matrix.requalification_triggers(self.matrix, changed, self.contract))
        self.assertEqual(browser_matrix.requalification_triggers(self.matrix, self.matrix, self.contract), [])

    def test_registry_rows_derive_from_the_contract_without_identity_drift(self):
        current = registry()
        tests = {t['id']: t for t in current['tests']}
        for entry in browser_matrix.registry_test_entries(self.contract):
            self.assertEqual(tests[entry['id']], entry)
        for test in self.contract['tests']:
            criterion = next(c for c in current['criteria'] if c['id'] == test['criterion_id'])
            self.assertIn(test['id'], criterion['test_ids'])
            self.assertEqual(criterion['coverage'], 'partial')
        self.assertTrue(all(c['coverage'] == 'partial' for c in current['criteria'] if c['test_ids']))
        for mutate in (lambda r: r['tests'].pop(next(i for i, t in enumerate(r['tests']) if t['id'] == 'KPERF-002')),
                       lambda r: next(t for t in r['tests'] if t['id'] == 'KSEC-browser-cpu-001').update(oracle_class='accounting-contract'),
                       lambda r: r.pop('browser_matrix')):
            broken = registry()
            mutate(broken)
            with self.assertRaises(evidence.EvidenceError):
                browser_matrix.validate_browser_evidence(ROOT, broken)

    def run_cli(self, *arguments):
        output = io.StringIO()
        with unittest.mock.patch.object(sys, 'argv', ['evidence.py', '--root', str(ROOT), *arguments]), contextlib.redirect_stdout(output):
            code = evidence.main()
        return code, json.loads(output.getvalue())

    def test_command_line_admits_only_matching_environment_class(self):
        code, verdict = self.run_cli('admit-browser', '--required-environment', 'real-browser-hw')
        self.assertEqual((code, verdict['criterion_state']), (0, 'not-qualified'))
        code, verdict = self.run_cli('admit-browser', '--required-environment', 'real-browser-hw', '--criterion', 'K028-AC01')
        self.assertEqual((code, verdict['admission']), (1, 'rejected'))


class TamperTests(TemporaryTree):
    def test_untouched_copy_validates(self):
        self.assertEqual(self.validate()['kind'], 'khan-browser-evidence-matrix')

    def test_tampered_receipt_makes_the_matrix_stale(self):
        self.rewrite('evidence/web/web-dist/system-chrome.json', lambda r: r.update(measured_at_utc='2026-11-14T01:00:00.000Z'))
        with self.assertRaisesRegex(evidence.EvidenceError, 'stale'):
            self.validate()

    def test_forged_counts_and_failed_rows_are_refused_not_just_stale(self):
        self.rewrite('evidence/web/host-authority/system-edge.json', lambda r: r['passes']['plain']['counts'].update(passed=15, cells=15))
        with self.assertRaisesRegex(evidence.EvidenceError, 'disagrees with itemized rows'):
            self.validate()

    def test_changed_browser_build_or_artifact_digest_invalidates_with_named_triggers(self):
        compiler = json.loads((ROOT / 'evidence/web/cpu-handoff/index.json').read_text())['compiler_sha256']
        for path in (self.root / 'evidence/web/cpu-handoff').glob('*.json'):
            path.write_text(path.read_text().replace(compiler, '9' * 64))
        with self.assertRaisesRegex(evidence.EvidenceError, r'stale.*compiler'):
            self.validate()

    def test_browser_build_change_must_be_consistent_across_the_index(self):
        self.rewrite('evidence/web/offline-update/system-firefox.json', lambda r: r['engine'].update(version_output='Mozilla Firefox 160.0'))
        with self.assertRaisesRegex(evidence.EvidenceError, 'index engine label'):
            self.validate()

    def test_browser_build_differing_between_families_is_refused(self):
        for family in ('offline-update',):
            def retarget(value):
                for entry in value['receipts']:
                    if entry['profile_id'] == 'system-firefox':
                        entry['engine'] = 'Mozilla Firefox 160.0'
            self.rewrite(f'evidence/web/{family}/index.json', retarget)
            self.rewrite(f'evidence/web/{family}/system-firefox.json', lambda r: r['engine'].update(version_output='Mozilla Firefox 160.0'))
        with self.assertRaisesRegex(evidence.EvidenceError, 'differs between families'):
            self.validate()

    def test_missing_and_unindexed_receipts_are_refused(self):
        (self.root / 'evidence/web/policy/system-edge.json').unlink()
        with self.assertRaisesRegex(evidence.EvidenceError, 'missing or unindexed'):
            self.validate()
        shutil.copyfile(ROOT / 'evidence/web/policy/system-edge.json', self.root / 'evidence/web/policy/system-edge.json')
        shutil.copyfile(ROOT / 'evidence/web/policy/system-edge.json', self.root / 'evidence/web/policy/stray.json')
        with self.assertRaisesRegex(evidence.EvidenceError, 'missing or unindexed'):
            self.validate()

    def test_contract_and_matrix_bytes_are_pinned_by_the_registry(self):
        for relative, message in (('evidence/web/registry/contract-v1.json', 'contract digest'), ('evidence/web/registry/matrix-v1.json', 'matrix digest')):
            with self.subTest(relative):
                path = self.root / relative
                original = path.read_bytes()
                path.write_bytes(original + b' ')
                with self.assertRaisesRegex(evidence.EvidenceError, message):
                    self.validate()
                path.write_bytes(original)

    def test_software_adapter_relabelled_as_hardware_is_refused(self):
        self.rewrite('evidence/web/webgpu-wgsl/system-chrome-sw-adapter.json', lambda r: r.update(adapter_kind='hardware-or-driver-reported'))
        with self.assertRaisesRegex(evidence.EvidenceError, 'hardware label contradicts'):
            self.validate()

    def test_hardware_adapter_relabelled_as_software_is_refused(self):
        self.rewrite('evidence/web/webgpu-wgsl/system-chrome.json', lambda r: r.update(adapter_kind='sw-adapter'))
        with self.assertRaisesRegex(evidence.EvidenceError, 'software-adapter label'):
            self.validate()

    def test_budget_file_changed_after_results_is_refused(self):
        self.rewrite('web/qualification/budgets-v1.json', lambda b: b.update(tampered_after_measuring=True))
        with self.assertRaisesRegex(evidence.EvidenceError, 'differs from the current'):
            self.validate()

    def test_shipped_policy_bytes_must_match_the_recorded_policy_digest(self):
        policy = next((self.root / 'web/qualification/policies').glob('*.policy.json'))
        policy.write_bytes(policy.read_bytes() + b' ')
        with self.assertRaisesRegex(evidence.EvidenceError, 'policy bytes differ'):
            self.validate()

    def test_a_canary_that_survives_blocks_the_matrix(self):
        original = browser_matrix._observed
        browser_matrix._observed = lambda spec, cls, row: True
        self.addCleanup(setattr, browser_matrix, '_observed', original)
        browser_matrix._CANARY_CACHE.clear()
        self.addCleanup(browser_matrix._CANARY_CACHE.clear)
        with self.assertRaisesRegex(evidence.EvidenceError, 'stale|canary survived'):
            self.validate()

    def test_qualified_boolean_and_unmeasured_relabels_are_refused(self):
        spec, receipt, entry, index = spec_and_receipt('cpu-handoff')
        for mutate in (lambda r: r.update(qualification='qualified'), lambda r: r.update(verified=True),
                       lambda r: r.update(publication_authorized=True), lambda r: r.update(kind='khan-browser-web-dist-receipt')):
            bad = copy.deepcopy(receipt)
            mutate(bad)
            with self.assertRaises(evidence.EvidenceError):
                browser_matrix.import_browser_receipt(spec, bad, entry, index, ROOT)
        webkit_spec, webkit, webkit_entry, webkit_index = spec_and_receipt('cpu-handoff', 'playwright-webkit-2388')
        webkit['status'] = 'observed-all-passed'
        with self.assertRaises(evidence.EvidenceError):
            browser_matrix.import_browser_receipt(webkit_spec, webkit, webkit_entry, webkit_index, ROOT)


if __name__ == '__main__':
    unittest.main()
