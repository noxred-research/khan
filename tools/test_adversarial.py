"""Admission tests for the adversarial families. Tamper cases use temporary copies of the retained run; the live
canary test executes a real Node child against a copied tree and never edits the working tree."""
import copy
import json
from pathlib import Path
import shutil
import tempfile
import unittest

import adversarial
import evidence

ROOT = Path(__file__).resolve().parents[1]


def retained():
    return json.loads((ROOT / adversarial.ADVERSARIAL_RUNS).read_text())


class RetainedRunTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.contract, cls.sha = adversarial.load_adversarial_contract(ROOT)

    def admit(self, record):
        return adversarial.admit_adversarial_runs(record, self.contract, self.sha, ROOT)

    def test_retained_run_is_admitted_with_exact_accounting_and_every_canary_killed(self):
        verdict = self.admit(retained())
        tests = sum(len(f['tests']) for f in self.contract['families'])
        canaries = sum(len(f['canaries']) for f in self.contract['families'])
        self.assertEqual(verdict['counts'], {'discovered': tests, 'executed': tests, 'passed': tests, 'failed': 0, 'skipped': 0, 'vacuous': 0})
        self.assertEqual((verdict['canaries']['killed'], verdict['canaries']['survived']), (canaries, 0))
        self.assertEqual((verdict['criterion_state'], verdict['profile_state']), ('not-qualified', 'experimental'))
        self.assertGreaterEqual(tests, 15)
        self.assertEqual({t['environment_class'] for f in self.contract['families'] for t in f['tests']}, {'fake-adapter', 'host-native'})

    def test_every_registered_family_the_plan_names_is_present(self):
        names = {f['id'] for f in self.contract['families']}
        for family in ('gpu-handles-and-exfiltration', 'gpu-hooked-create-buffer', 'gpu-consumed-and-expired-adapter', 'forged-environment-downgrade',
                       'vm-continuation-replay', 'vm-lane-ownership', 'known-answer-harness', 'validator-fuzzing'):
            self.assertIn(family, names)

    def test_zero_missing_skipped_failed_and_miscounted_executions_are_refused(self):
        record = retained()
        node = next(f for f in record['families'] if f['runner'] == 'node')
        text = node['tests'][0]['execution']['stdout']
        skipped = copy.deepcopy(record)
        skipped_family = next(f for f in skipped['families'] if f['id'] == node['id'])
        skipped_family['tests'][0]['execution']['stdout'] = text.replace('ok 1 - ', 'ok 1 - ', 1).replace('\n# pass 1\n', '\n# pass 0\n').replace('\n# skipped 0\n', '\n# skipped 1\n').replace(' (', ' # SKIP (', 1)
        failed = copy.deepcopy(record)
        next(f for f in failed['families'] if f['id'] == node['id'])['tests'][0]['execution']['stdout'] = text.replace('\nok 1 - ', '\nnot ok 1 - ', 1)
        miscounted = copy.deepcopy(record)
        next(f for f in miscounted['families'] if f['id'] == node['id'])['tests'][0]['execution']['stdout'] = text.replace('\n# pass 1\n', '\n# pass 2\n')
        empty = copy.deepcopy(record)
        next(f for f in empty['families'] if f['id'] == node['id'])['tests'] = []
        missing_family = copy.deepcopy(record)
        missing_family['families'].pop()
        for name, bad in [('skipped', skipped), ('failed', failed), ('miscounted', miscounted), ('empty', empty), ('missing family', missing_family)]:
            with self.assertRaises(evidence.EvidenceError, msg=name):
                self.admit(bad)

    def test_a_surviving_or_nonassertion_canary_is_refused(self):
        record = retained()
        family = next(f for f in record['families'] if f['runner'] == 'node')
        survivor = copy.deepcopy(record)
        target = next(f for f in survivor['families'] if f['id'] == family['id'])
        target['canaries'][0]['execution']['stdout'] = target['tests'][0]['execution']['stdout']
        target['canaries'][0]['execution']['exit_code'] = 0
        with self.assertRaisesRegex(evidence.EvidenceError, 'canary'):
            self.admit(survivor)
        setup_error = copy.deepcopy(record)
        execution = next(f for f in setup_error['families'] if f['id'] == family['id'])['canaries'][0]['execution']
        execution['stdout'] = 'TAP version 13\nnot ok 1 - x\n  ---\n  code: ERR_MODULE_NOT_FOUND\n  failureType: testCodeFailure\n  ...\n1..1\n'
        with self.assertRaises(evidence.EvidenceError):
            self.admit(setup_error)
        cargo = next(f for f in record['families'] if f['runner'] == 'cargo-vm')
        compile_error = copy.deepcopy(record)
        execution = next(f for f in compile_error['families'] if f['id'] == cargo['id'])['canaries'][0]['execution']
        execution['stdout'] = 'error[E0425]: cannot find value\n'
        with self.assertRaises(evidence.EvidenceError):
            self.admit(compile_error)

    def test_changed_inputs_contract_and_forged_fields_are_refused(self):
        record = retained()
        stale = copy.deepcopy(record)
        path = next(iter(stale['inputs']))
        stale['inputs'][path] = '0' * 64
        with self.assertRaisesRegex(evidence.EvidenceError, 'stale'):
            self.admit(stale)
        other = copy.deepcopy(record)
        other['contract']['sha256'] = '0' * 64
        with self.assertRaisesRegex(evidence.EvidenceError, 'different contract'):
            self.admit(other)
        forged = copy.deepcopy(record)
        forged['verified'] = True
        with self.assertRaises(evidence.EvidenceError):
            self.admit(forged)
        published = copy.deepcopy(record)
        published['publication_authorized'] = True
        with self.assertRaises(evidence.EvidenceError):
            self.admit(published)
        moved = copy.deepcopy(record)
        next(f for f in moved['families'] if f['runner'] == 'node')['tests'][0]['execution']['command'][-2] = '--test-name-pattern=^other$'
        with self.assertRaisesRegex(evidence.EvidenceError, 'selector'):
            self.admit(moved)

    def test_a_test_without_a_targeting_canary_cannot_enter_the_contract(self):
        with tempfile.TemporaryDirectory(prefix='khan-adversarial-contract-') as name:
            root = Path(name)
            (root / adversarial.ADVERSARIAL_CONTRACT).parent.mkdir(parents=True)
            broken = json.loads((ROOT / adversarial.ADVERSARIAL_CONTRACT).read_text())
            family = broken['families'][0]
            family['canaries'][0]['test_id'] = 'KSEC-unknown-001'
            (root / adversarial.ADVERSARIAL_CONTRACT).write_text(json.dumps(broken))
            with self.assertRaises(evidence.EvidenceError):
                adversarial.load_adversarial_contract(root)
            broken = json.loads((ROOT / adversarial.ADVERSARIAL_CONTRACT).read_text())
            broken['families'][0]['canaries'] = []
            (root / adversarial.ADVERSARIAL_CONTRACT).write_text(json.dumps(broken))
            with self.assertRaises(evidence.EvidenceError):
                adversarial.load_adversarial_contract(root)

    def test_registry_rows_and_pins_follow_the_contract(self):
        current = json.loads((ROOT / 'evidence/registry.json').read_text())
        self.assertEqual(adversarial.validate_adversarial_evidence(ROOT, current)['admission'], 'accepted-local-evidence')
        by_id = {t['id']: t for t in current['tests']}
        for entry in adversarial.registry_test_entries(self.contract):
            self.assertEqual(by_id[entry['id']], entry)
        for mutate in (lambda r: r.pop('adversarial'), lambda r: r['adversarial']['runs'].update(sha256='0' * 64),
                       lambda r: r['adversarial']['contract'].update(sha256='0' * 64),
                       lambda r: next(t for t in r['tests'] if t['id'] == 'KSEC-vm-lane-001').update(oracle_class='accounting-contract')):
            broken = copy.deepcopy(current)
            mutate(broken)
            with self.assertRaises(evidence.EvidenceError):
                adversarial.validate_adversarial_evidence(ROOT, broken)


class LiveCanaryTests(unittest.TestCase):
    def execute(self, canary, test, family):
        with tempfile.TemporaryDirectory(prefix='khan-adversarial-live-') as name:
            copied = adversarial._copied_tree(ROOT, family, Path(name))
            (copied / canary['source']).write_bytes(adversarial.mutate_source((ROOT / canary['source']).read_bytes(), canary))
            node = adversarial._tools('node')['node']['path']
            return adversarial._capture(evidence.node_command(node, test, copied))['stdout']

    def test_a_registered_mutation_fails_its_test_by_assertion_and_a_neutral_mutation_does_not(self):
        contract, _ = adversarial.load_adversarial_contract(ROOT)
        family = next(f for f in contract['families'] if f['id'] == 'known-answer-harness')
        canary = next(c for c in family['canaries'] if c['id'] == 'comparison-bypassed')
        test = next(t for t in family['tests'] if t['id'] == canary['test_id'])
        adversarial._node_failure(self.execute(canary, test, family), test['selector'])
        neutral = dict(canary, replacement=canary['needle'] + ' // neutral')
        with self.assertRaises(evidence.EvidenceError):
            adversarial._node_failure(self.execute(neutral, test, family), test['selector'])

    def test_a_mutation_that_no_longer_matches_exactly_once_is_refused(self):
        canary = {'id': 'x', 'needle': 'definitely-not-in-this-file', 'replacement': 'y'}
        with self.assertRaises(evidence.EvidenceError):
            adversarial.mutate_source(b'abc', canary)
        with self.assertRaises(evidence.EvidenceError):
            adversarial.mutate_source(b'aa', {'id': 'x', 'needle': 'a', 'replacement': 'b'})

    def test_the_copied_vm_manifest_drops_only_the_optional_parent_dependency(self):
        stripped = adversarial._strip_optional_source((ROOT / 'vm/Cargo.toml').read_text())
        self.assertNotIn('khan =', stripped)
        self.assertNotIn('dep:khan', stripped)
        self.assertNotIn('[[bin]]', stripped)
        self.assertIn('sha2 = "=0.11.3"', stripped)
        self.assertIn('crate-type', stripped)


if __name__ == '__main__':
    unittest.main()
