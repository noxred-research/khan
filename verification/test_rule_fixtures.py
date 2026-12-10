"""Mutation tests for the rule-to-fixture gate: every guard must reject a doctored copy of the real inputs."""
import copy
import hashlib
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
CORE = HERE.parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(CORE / 'tools'))
import check_ownership_proof  # noqa: E402
import check_rule_fixtures as gate  # noqa: E402
import ownership_model  # noqa: E402

INDEX = json.loads((HERE / 'rule-fixture-index.json').read_text())
DOSSIER = json.loads((HERE / 'dossier.json').read_text())
FIXED_FILES = list(check_ownership_proof.PROOF_FILES) + [
               'docs/spec/ownership-model.md', 'docs/spec/ownership-core.md', 'src/ownership.rs',
               'examples/ownership_model.rs', 'tools/ownership_model.py', 'tools/check_ownership_proof.py',
               'verification/test_rule_fixtures.py', 'docs/spec/owner-loans-proof.md', 'docs/spec/ownership-model.md']
EXTRA_SOURCES = {finding_source['path'] for finding in DOSSIER['findings'] for finding_source in finding['sources']}


class Tree:
    """A scratch copy of exactly the files the gate reads, so a test may edit one without touching the repository."""

    def __init__(self, case):
        self.temp = tempfile.TemporaryDirectory(prefix='khan-rule-fixture-')
        case.addCleanup(self.temp.cleanup)
        self.core = Path(self.temp.name) / 'khan'
        needed = set(FIXED_FILES) | {fixture['file'] for rule in INDEX['rules'] for fixture in rule.get('fixtures', [])}
        for relative in needed:
            self.copy(relative)
        for path in EXTRA_SOURCES:
            if path.startswith('khan/'):
                self.copy(path[len('khan/'):])
            elif (CORE.parent / path).is_file():  # records owned by another repository are unverified, not required, when absent
                target = Path(self.temp.name) / path
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(CORE.parent / path, target)

    def copy(self, relative):
        target = self.core / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        if not target.exists():
            shutil.copy(CORE / relative, target)

    def edit(self, relative, old, new, count=1):
        path = self.core / relative
        text = path.read_text()
        assert old in text, (relative, old)
        path.write_text(text.replace(old, new, count))


class IndexTests(unittest.TestCase):
    def test_real_index_and_dossier_pass(self):
        summary = gate.check_index(copy.deepcopy(INDEX))
        self.assertEqual(summary['by_family']['model-rule'], 23)
        self.assertEqual(summary['by_family']['operation'], 20)
        self.assertEqual(summary['by_family']['diagnostic'], 13)
        self.assertEqual(summary['excluded_rules'], [])
        report = gate.check_dossier(copy.deepcopy(DOSSIER), INDEX)
        self.assertFalse(report['release_ready'])
        self.assertEqual(report['claims'], {'tested': 3, 'argued': 2, 'proved': 1})
        self.assertIn('F001', report['release_blockers'])

    def test_missing_fixture_fails(self):
        tree = Tree(self)
        tree.edit('tests/ownership.rs', 'fn loans_enforce_aliasing_and_end_explicitly()', 'fn loans_were_renamed()')
        with self.assertRaisesRegex(gate.GateError, 'no executable #\\[test\\] function with that name'):
            gate.check_index(copy.deepcopy(INDEX), tree.core)

    def test_ignored_fixture_is_not_a_fixture(self):
        tree = Tree(self)
        tree.edit('tests/ownership.rs', '#[test]\nfn loans_enforce_aliasing_and_end_explicitly',
                  '#[test]\n#[ignore]\nfn loans_enforce_aliasing_and_end_explicitly')
        with self.assertRaisesRegex(gate.GateError, 'no executable #\\[test\\]'):
            gate.check_index(copy.deepcopy(INDEX), tree.core)

    def test_absent_marker_fails(self):
        index = copy.deepcopy(INDEX)
        index['rules'][0]['fixtures'][0]['markers'] = ['Op::NoSuchOperation']
        with self.assertRaisesRegex(gate.GateError, 'is not in the test body'):
            gate.check_index(index)

    def test_marker_in_comment_does_not_count(self):
        tree = Tree(self)
        tree.edit('tests/ownership.rs', 'fn moves_transfer_unique_ownership_and_reject_old_owner() {',
                  'fn moves_transfer_unique_ownership_and_reject_old_owner() {\n    // Op::OnlyInAComment\n')
        index = copy.deepcopy(INDEX)
        index['rules'][1]['fixtures'][0]['markers'] = ['Op::OnlyInAComment']
        with self.assertRaisesRegex(gate.GateError, 'OnlyInAComment'):
            gate.check_index(index, tree.core)

    def test_unindexed_specification_row_fails(self):
        tree = Tree(self)
        tree.edit('docs/spec/ownership-core.md', '| Reinitialize |', '| Invented operation | Not indexed. |\n| Reinitialize |')
        with self.assertRaisesRegex(gate.GateError, "operation row 'Invented operation' has no index entry"):
            gate.check_index(copy.deepcopy(INDEX), tree.core)

    def test_unindexed_diagnostic_code_fails(self):
        tree = Tree(self)
        tree.edit('docs/spec/ownership-core.md', '| O300 |', '| O301 | Invented. |\n| O300 |')
        with self.assertRaisesRegex(gate.GateError, "diagnostic row 'O301' has no index entry"):
            gate.check_index(copy.deepcopy(INDEX), tree.core)

    def test_removed_index_rule_fails(self):
        index = copy.deepcopy(INDEX)
        index['rules'] = [rule for rule in index['rules'] if rule['id'] != 'M07']
        with self.assertRaisesRegex(gate.GateError, "model-rule row 'M07' has no index entry"):
            gate.check_index(index)

    def test_covered_rule_without_fixtures_fails(self):
        index = copy.deepcopy(INDEX)
        index['rules'][3]['fixtures'] = []
        with self.assertRaisesRegex(gate.GateError, 'covered rule has no compiler fixture'):
            gate.check_index(index)

    def test_missing_stage_correspondence_fails(self):
        index = copy.deepcopy(INDEX)
        del index['rules'][0]['stages']['lean']
        with self.assertRaisesRegex(gate.GateError, 'M01: missing stage correspondence lean'):
            gate.check_index(index)
        index = copy.deepcopy(INDEX)
        index['rules'][0]['stages']['production']['variant'] = 'NotAnOperation'
        with self.assertRaisesRegex(gate.GateError, 'not in src/ownership.rs'):
            gate.check_index(index)
        index = copy.deepcopy(INDEX)
        index['rules'][0]['stages']['lean']['constructors'] = ['notAConstructor']
        with self.assertRaisesRegex(gate.GateError, "Lean constructors entry 'notAConstructor'"):
            gate.check_index(index)

    def test_exclusions_and_trust_must_be_named(self):
        index = copy.deepcopy(INDEX)
        index['rules'][0]['exclusions'] = []
        with self.assertRaisesRegex(gate.GateError, 'exclusions must be a non-empty list'):
            gate.check_index(index)
        index = copy.deepcopy(INDEX)
        index['rules'][0]['trusted'] = ['T99']
        with self.assertRaisesRegex(gate.GateError, "unknown trusted reference 'T99'"):
            gate.check_index(index)
        index = copy.deepcopy(INDEX)
        index['exclusions'][0].pop('model_report_label')
        with self.assertRaisesRegex(gate.GateError, 'differ from the finite model report'):
            gate.check_index(index)

    def test_excluded_rule_needs_reason_and_owner(self):
        index = copy.deepcopy(INDEX)
        index['rules'][-1]['status'] = 'excluded'
        index['rules'][-1]['fixtures'] = []
        with self.assertRaisesRegex(gate.GateError, 'excluded rule needs reason and owner_task'):
            gate.check_index(index)
        index['rules'][-1].update(reason='Not implemented in this profile.', owner_task='P003-T01')
        self.assertEqual(gate.check_index(index)['excluded_rules'], ['DX-O300'])

    def test_stale_proof_identity_fails(self):
        tree = Tree(self)
        tree.edit('proofs/OwnerLoans.lean', 'theorem preservation', '-- edited\ntheorem preservation')
        with self.assertRaisesRegex(gate.GateError, 'stale proof identity: proofs/OwnerLoans.lean'):
            gate.check_index(copy.deepcopy(INDEX), tree.core)
        tree = Tree(self)
        tree.edit('examples/ownership_model.rs', 'const PLACES', '// edited\nconst PLACES')
        with self.assertRaisesRegex(gate.GateError, 'stale proof identity: examples/ownership_model.rs'):
            gate.check_index(copy.deepcopy(INDEX), tree.core)

    def test_lean_step_and_theorem_inventory_are_exact(self):
        tree = Tree(self)
        tree.edit('proofs/OwnerLoans.lean', '  | endLoan ', '  | extraStep (s : State) : Step s s\n  | endLoan ')
        index = copy.deepcopy(INDEX)
        index['proof_identity']['proofs/OwnerLoans.lean'] = gate.sha256(tree.core / 'proofs/OwnerLoans.lean')
        with self.assertRaisesRegex(gate.GateError, 'Lean OwnerLoans Step constructors and indexed rule constructors differ'):
            gate.check_index(index, tree.core)
        index = copy.deepcopy(INDEX)
        index['theorems'].pop()
        with self.assertRaisesRegex(gate.GateError, 'theorem inventory for OwnerLoans.Control must equal the proof gate set'):
            gate.check_index(index)
        index = copy.deepcopy(INDEX)
        index['rules'][11]['stages']['lean']['typed_constructors'] = ['notATypedStep']
        with self.assertRaisesRegex(gate.GateError, "Lean typed_constructors entry 'notATypedStep'"):
            gate.check_index(index)

    def test_verified_booleans_are_not_evidence(self):
        index = copy.deepcopy(INDEX)
        index['rules'][0]['verified'] = True
        with self.assertRaisesRegex(gate.GateError, 'boolean verification claims are not evidence'):
            gate.check_index(index)

    def test_brace_matching_ignores_strings_chars_and_comments(self):
        source = ('#[test]\nfn a() { let s = "}"; let c = \'}\'; let r = r#"{"#; /* } */ // }\n let marker = 1; }\n'
                  '#[test]\nfn b() { let other = 2; }\n')
        tests = gate.rust_tests(source)
        self.assertEqual(sorted(tests), ['a', 'b'])
        self.assertIn('marker', tests['a'])
        self.assertNotIn('marker', tests['b'])

    def test_checker_prefix_is_compared_by_real_path(self):
        with tempfile.TemporaryDirectory(prefix='khan-sdk-prefix-') as name:
            real = Path(name) / 'real' / 'lean-sdk'
            (real / 'bin').mkdir(parents=True)
            lean = real / 'bin' / 'lean'
            lean.write_bytes(b'checker')
            link = Path(name) / 'alias'
            link.symlink_to(Path(name) / 'real')
            manifest = Path(name) / 'identity.json'
            identity = {'kind': 'khan-private-lean-sdk-identity', 'prefix': str(link / 'lean-sdk'),
                        'files': {'bin/lean': {'size': 7, 'sha256': hashlib.sha256(b'checker').hexdigest()}}}
            manifest.write_text(json.dumps(identity))
            pin = {'sdk_manifest_sha256': hashlib.sha256(manifest.read_bytes()).hexdigest(),
                   'executable_sha256': hashlib.sha256(b'checker').hexdigest()}
            self.assertEqual(check_ownership_proof.check_sdk(lean.resolve(strict=True), manifest, pin), identity)
            identity['prefix'] = str(Path(name) / 'elsewhere')
            manifest.write_text(json.dumps(identity))
            pin['sdk_manifest_sha256'] = hashlib.sha256(manifest.read_bytes()).hexdigest()
            with self.assertRaisesRegex(ValueError, 'checker path or executable identity differs'):
                check_ownership_proof.check_sdk(lean.resolve(strict=True), manifest, pin)


def proof_receipt():
    pins = INDEX['proof_identity']
    extensions = [{'name': extension['name'], 'theorems': {name: [] for name in extension['theorems']},
                   'mutants': [{'file': f'proofs/{module}.lean', 'exit_code': 1, 'witnesses': {name: [] for name in witnesses}}
                               for module, _, witnesses, _ in extension['mutants']]}
                  for extension in check_ownership_proof.EXTENSIONS]
    return {'kind': 'khan-scoped-owner-loans-proof', 'claim_class': 'proved', 'qualification': 'not-qualified',
            'publication_authorized': False, 'extensions': extensions,
            'inputs': {path: pins[path] for path in check_ownership_proof.PROOF_FILES},
            'checker': {'independent_signature_verified': False, 'version': 'Lean (version 4.35.0)'},
            'positive': {'theorems': {name: [] for name in check_ownership_proof.THEOREMS}},
            'mutant': {'exit_code': 1, 'witnesses': {name: [] for name in check_ownership_proof.WITNESSES}}}


def model_receipt():
    replica = copy.deepcopy(ownership_model.replica())
    typed = copy.deepcopy(ownership_model.typed_replica())
    control = copy.deepcopy(ownership_model.control_replica(ownership_model.replica()['witnesses']))
    source = copy.deepcopy(ownership_model.source_join_replica())
    pinned = INDEX['proof_identity']['examples/ownership_model.rs']
    return {'kind': 'khan-finite-ownership-model-gate', 'claim_class': 'tested', 'qualification': 'not-qualified',
            'publication_authorized': False, 'inputs': {'model_sha256': pinned, 'verifier_sha256': '0' * 64},
            'model': {'states': replica['states'], 'accepted_transitions': replica['accepted_transitions'],
                      'rejected_transitions': replica['rejected_transitions'],
                      'compiled_source_sha256': {'model': pinned, 'verifier': '0' * 64},
                      'typed_model': {'states': typed['states'], 'accepted_transitions': typed['accepted_transitions'],
                                      'rejected_transitions': typed['rejected_transitions']},
                      'control_flow': dict(control)},
            'independent_model': {key: value for key, value in replica.items() if key != 'witnesses'}
            | {'typed': typed, 'control_flow': control, 'returned_loan_joins': source,
               'control_rules': {'J01': {'accepted': control['diamond_joins_accepted'], 'rejected': control['diamond_joins_rejected']},
                                 'J02': {'accepted': source['accepted'], 'rejected': source['rejected']},
                                 'L01': {'accepted': control['loop_backedges_accepted'], 'rejected': control['loop_backedges_rejected']}}},
            'canaries': [{'flag': flag, 'killed': True, 'exit_code': 1} for flag, _ in ownership_model.CANARIES]}


class ReceiptTests(unittest.TestCase):
    def test_matching_receipts_are_accepted(self):
        summary = gate.check_proof_receipt(proof_receipt(), INDEX)
        self.assertEqual(summary['theorems'], 22 + 29 + 12)
        self.assertEqual(summary['mutants'], 5)
        summary = gate.check_model_receipt(model_receipt(), INDEX)
        self.assertEqual(summary['states'], 637)
        self.assertEqual(len(summary['rules_with_evidence']), 23)
        self.assertEqual(summary['typed_states'], 14635)

    def test_stale_proof_receipt_fails(self):
        receipt = proof_receipt()
        receipt['inputs']['proofs/OwnerLoans.lean'] = '1' * 64
        with self.assertRaisesRegex(gate.GateError, 'stale proof identity: receipt input proofs/OwnerLoans.lean'):
            gate.check_proof_receipt(receipt, INDEX)

    def test_proof_receipt_needs_every_theorem_and_the_killed_mutant(self):
        receipt = proof_receipt()
        receipt['positive']['theorems'].pop('preservation')
        with self.assertRaisesRegex(gate.GateError, 'does not report every required theorem'):
            gate.check_proof_receipt(receipt, INDEX)
        receipt = proof_receipt()
        receipt['mutant']['exit_code'] = 0
        with self.assertRaisesRegex(gate.GateError, 'lacks the killed conflicting-loan mutant'):
            gate.check_proof_receipt(receipt, INDEX)

    def test_proof_receipt_needs_every_extension_theorem_and_mutant(self):
        receipt = proof_receipt()
        receipt['extensions'][0]['theorems'].pop('preservation')
        with self.assertRaisesRegex(gate.GateError, 'does not report every typed theorem'):
            gate.check_proof_receipt(receipt, INDEX)
        receipt = proof_receipt()
        receipt['extensions'][1]['mutants'][0]['exit_code'] = 0
        with self.assertRaisesRegex(gate.GateError, 'lacks the killed OwnerLoansJoinMutant mutant'):
            gate.check_proof_receipt(receipt, INDEX)
        receipt = proof_receipt()
        receipt['inputs']['proofs/OwnerLoansTyped.lean'] = '5' * 64
        with self.assertRaisesRegex(gate.GateError, 'stale proof identity: receipt input proofs/OwnerLoansTyped.lean'):
            gate.check_proof_receipt(receipt, INDEX)

    def test_signature_claim_in_a_receipt_is_rejected(self):
        receipt = proof_receipt()
        receipt['checker']['independent_signature_verified'] = True
        with self.assertRaisesRegex(gate.GateError, 'boolean verification claims|no independent signature'):
            gate.check_proof_receipt(receipt, INDEX)

    def test_stale_model_receipt_and_vacuous_rule_fail(self):
        receipt = model_receipt()
        receipt['inputs']['model_sha256'] = '2' * 64
        with self.assertRaisesRegex(gate.GateError, 'model receipt was produced from a different finite-model source'):
            gate.check_model_receipt(receipt, INDEX)
        receipt = model_receipt()
        receipt['independent_model']['rules']['M06']['rejected'] = 0
        with self.assertRaisesRegex(gate.GateError, 'rule M06 has a vacuous accepted/rejected denominator'):
            gate.check_model_receipt(receipt, INDEX)
        receipt = model_receipt()
        receipt['independent_model']['typed']['rules']['V02']['accepted'] = 0
        with self.assertRaisesRegex(gate.GateError, 'rule V02 has a vacuous accepted/rejected denominator'):
            gate.check_model_receipt(receipt, INDEX)
        receipt = model_receipt()
        receipt['independent_model']['control_rules']['J01']['rejected'] = 0
        with self.assertRaisesRegex(gate.GateError, 'rule J01 has a vacuous accepted/rejected denominator'):
            gate.check_model_receipt(receipt, INDEX)
        receipt = model_receipt()
        receipt['canaries'][0]['killed'] = False
        with self.assertRaisesRegex(gate.GateError, 'every new-construct canary killed'):
            gate.check_model_receipt(receipt, INDEX)
        receipt = model_receipt()
        receipt['independent_model']['states'] += 1
        with self.assertRaisesRegex(gate.GateError, 'disagree on states'):
            gate.check_model_receipt(receipt, INDEX)


class ReplicaTests(unittest.TestCase):
    def test_independent_replica_matches_recorded_denominators(self):
        report = ownership_model.replica()
        self.assertEqual((report['states'], report['actions_per_state'], report['accepted_transitions'],
                          report['rejected_transitions'], report['maximum_witness_length']),
                         (637, 39, 6141, 18702, 7))
        self.assertTrue(report['canary_violates_invariant'])
        for rule, counts in report['rules'].items():
            self.assertGreater(counts['accepted'], 0, rule)
            self.assertGreater(counts['rejected'], 0, rule)

    def test_replica_rule_inventory_is_the_specification_rule_table(self):
        self.assertEqual(gate.spec_inventories(CORE)['model'], ownership_model.ALL_RULES)

    def test_replica_without_the_conflict_guard_violates_an_invariant(self):
        state = ((0, None, None), (None, None))
        shared = ownership_model.successor(state, 'M06', (0, 0))
        self.assertIsNone(ownership_model.successor(shared, 'M07', (1, 0)))
        conflicting = ownership_model.successor(shared, 'M07', (1, 0), canary=True)
        self.assertFalse(ownership_model.invariant(conflicting))


def finding(dossier, identifier):
    return next(item for item in dossier['findings'] if item['id'] == identifier)


class DossierTests(unittest.TestCase):
    def check(self, mutate, message, release=False):
        dossier = copy.deepcopy(DOSSIER)
        mutate(dossier)
        with self.assertRaisesRegex(gate.GateError, message):
            gate.check_dossier(dossier, INDEX, release=release)

    def test_claim_class_is_exactly_one_of_three(self):
        self.check(lambda d: d['claims'][0].update(claim_class='verified'), 'claim_class must be exactly one of')

    def test_argued_claim_never_closes_an_acceptance_criterion(self):
        self.check(lambda d: d['claims'][4].update(closes_acceptance=True), 'argued claim never closes')

    def test_proof_wording_is_reserved_for_proved_claims(self):
        self.check(lambda d: d['claims'][0].update(statement='This is a theorem about the model.'), 'reserved for proved claims')

    def test_proved_claim_needs_checker_evidence_and_known_theorems(self):
        def untested(d):
            d['claims'][2]['evidence'] = [d['claims'][0]['evidence'][0]]
        self.check(untested, 'proved claim needs machine-checked proof evidence')
        self.check(lambda d: d['claims'][2]['evidence'][0].update(theorems=['invented_theorem']), 'outside the pinned checker inventory')

    def test_tested_claim_needs_an_executed_fixture_or_gate(self):
        self.check(lambda d: d['claims'][0].update(evidence=[{'kind': 'review', 'path': 'x'}]), 'tested claim needs an executed fixture or gate')
        self.check(lambda d: d['claims'][0]['evidence'].append({'kind': 'fixture', 'file': 'tests/ownership.rs', 'test': 'nope'}),
                   'is not in the rule-fixture index')

    def test_finding_quotes_must_exist(self):
        self.check(lambda d: d['findings'][0]['sources'][0].update(quote='invented sentence'), 'quoted source text not found')

    def test_closed_finding_needs_regression_and_resolution(self):
        def close(d):
            d['findings'][1].update(status='closed', release_blocker=False)
        self.check(close, 'a closed finding needs a regression fixture')
        def close_without_resolution(d):
            d['findings'][0].update(status='closed', release_blocker=False)
        self.check(close_without_resolution, 'a closed finding records its resolution')

    def test_release_blocker_flag_must_follow_status(self):
        self.check(lambda d: d['findings'][0].update(release_blocker=False), 'release_blocker must be true exactly while')

    def test_regression_must_be_a_real_test(self):
        self.check(lambda d: d['findings'][0].update(regression={'file': 'tests/ownership.rs', 'test': 'nope'}),
                   'regression fixture is not in the rule-fixture index')
        self.check(lambda d: finding(d, 'F007')['regression'].update(python_test='test_missing'), 'Python test test_missing not found')

    def test_unresolved_findings_and_missing_signature_block_release(self):
        with self.assertRaisesRegex(gate.GateError, 'unresolved findings are release blockers'):
            gate.check_dossier(copy.deepcopy(DOSSIER), INDEX, release=True)
        dossier = copy.deepcopy(DOSSIER)
        for finding in dossier['findings']:
            finding.update(status='closed', release_blocker=False, resolution='Test-only resolution.',
                           regression={'file': 'tests/ownership.rs', 'test': 'loans_enforce_aliasing_and_end_explicitly'})
        with self.assertRaisesRegex(gate.GateError, 'independent reviewer signature is absent'):
            gate.check_dossier(dossier, INDEX, release=True)

    def test_reviewer_signature_must_be_independent_and_cover_current_contents(self):
        def sign(d, reviewer, digest=None):
            d['review'].update(status='signed', reviewer=reviewer,
                               signature={'dossier_sha256': digest or gate.dossier_digest(d), 'artifact_sha256': '3' * 64})
        self.check(lambda d: sign(d, 'implementation-coordinator'), 'independent of the authors')
        self.check(lambda d: sign(d, 'External Reviewer', '4' * 64), 'does not cover the current dossier contents')
        self.check(lambda d: d['review'].update(reviewer='Someone'), 'unsigned review must not name a reviewer')
        dossier = copy.deepcopy(DOSSIER)
        sign(dossier, 'External Reviewer')
        report = gate.check_dossier(dossier, INDEX)
        self.assertEqual(report['review_status'], 'signed')
        self.assertFalse(report['independent_signature_authenticated'])
        dossier['claims'][0]['statement'] += ' Edited after signing.'
        with self.assertRaisesRegex(gate.GateError, 'does not cover the current dossier contents'):
            gate.check_dossier(dossier, INDEX)

    def test_threat_evidence_must_exist(self):
        self.check(lambda d: d['threats'][0]['evidence'][1].update(doctest_marker='no_such_marker'), 'doctest marker not found')
        self.check(lambda d: d['threats'][0]['evidence'][0].update(test='nope'), 'no executable #\\[test\\]')
        self.check(lambda d: d['threats'][2]['evidence'][0].update(python_test='nope'), 'Python test nope not found')

    def test_verified_booleans_are_not_evidence(self):
        self.check(lambda d: d['claims'][0].update(verified=True), 'boolean verification claims are not evidence')


if __name__ == '__main__':
    unittest.main()
