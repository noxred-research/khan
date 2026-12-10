#!/usr/bin/env python3
"""Mutation tests for the P001-T05 feasibility dossier gate.

Each guard must reject a doctored copy of the real dossier or of the receipts it
pins. Run from khan/: python3 -m unittest tools.test_feasibility_dossier
"""
import copy
import json
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import feasibility_dossier as fd  # noqa: E402

KHAN = fd.KHAN
REAL = json.loads((KHAN / fd.DOSSIER).read_text())
DOC = (KHAN / fd.DOC).read_text()


def run(dossier, root=KHAN, doc=DOC):
    return fd.Gate(dossier, root, doc).run()


def row(dossier, rid):
    return next(r for r in dossier['rows'] if r['id'] == rid)


def mutated():
    return copy.deepcopy(REAL)


class Scratch:
    """A temporary root holding copies of every file the dossier cites."""

    def __enter__(self):
        self.dir = Path(tempfile.mkdtemp(prefix='feasibility-'))
        paths = {r['path'] for r in REAL['receipts'].values()}
        paths |= {a['path'] for r in REAL['rows'] for a in r['artifacts'] if a['kind'] == 'file'}
        paths |= {r['reproduction']['test_file'] for r in REAL['rows'] if r.get('reproduction')}
        for rel in paths:
            target = self.dir / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(KHAN / rel, target)
        return self.dir

    def __exit__(self, *exc):
        shutil.rmtree(self.dir, ignore_errors=True)


class Baseline(unittest.TestCase):
    def test_real_dossier_passes(self):
        self.assertEqual(run(REAL), [])

    def test_every_vendor_row_cites_digests_and_assumptions(self):
        self.assertEqual({r['id'] for r in REAL['rows']}, set(fd.REQUIRED_ROWS))
        for r in REAL['rows']:
            self.assertTrue(r['artifacts'] and r['specialization'] and r['not_claimed'], r['id'])
        self.assertEqual(row(REAL, 'amd')['claim'], 'device-absent')
        self.assertEqual(row(REAL, 'amd')['execution'], [])

    def test_pointer_and_assertion_semantics(self):
        doc = {'a': [1, {'b/c': True}], 'n': 3}
        self.assertEqual(fd.pointer(doc, '/a/1/b~1c'), True)
        self.assertIs(fd.pointer(doc, '/a/2'), fd.MISSING)
        self.assertIs(fd.pointer(doc, 'a'), fd.MISSING)
        self.assertFalse(fd.holds(True, 'eq', 1))  # bool is not the integer 1
        self.assertFalse(fd.holds(True, 'ge', 1))
        self.assertTrue(fd.holds([12, 0], 'eq', [12, 0]))
        self.assertTrue(fd.holds('x y', 'contains', 'y'))
        self.assertTrue(fd.holds([1, 2], 'contains', 2))
        self.assertFalse(fd.holds(3, 'len_ge', 1))


class ExecutionClaims(unittest.TestCase):
    def test_execution_claim_without_receipt_fails(self):
        d = mutated()
        row(d, 'nvidia')['execution'] = []
        self.assertTrue(any('claims execution without an execution receipt' in e for e in run(d)))

    def test_execution_assertion_contradicted_by_receipt_fails(self):
        d = mutated()
        row(d, 'nvidia')['execution'][0]['assertions'][3]['value'] = 501
        errors = run(d)
        self.assertTrue(any('/cellsPassed' in e and 'expected eq 501' in e for e in errors), errors)

    def test_execution_entry_needs_device_and_two_assertions(self):
        d = mutated()
        entry = row(d, 'cpu-native')['execution'][0]
        entry['device'] = ''
        entry['assertions'] = entry['assertions'][:1]
        errors = run(d)
        self.assertTrue(any('must name the recorded device' in e for e in errors))
        self.assertTrue(any('at least 2 assertion' in e for e in errors))

    def test_device_absent_row_may_not_cite_execution(self):
        d = mutated()
        row(d, 'amd')['execution'] = copy.deepcopy(row(d, 'nvidia')['execution'])
        self.assertTrue(any('device-absent but cites execution receipts' in e for e in run(d)))

    def test_amd_row_flipped_to_executed_without_receipt_fails(self):
        d = mutated()
        row(d, 'amd')['claim'] = 'executed'
        row(d, 'amd')['absences'] = []
        self.assertTrue(any('claims execution without an execution receipt' in e for e in run(d)))

    def test_device_absent_row_needs_a_statement_and_assertions(self):
        d = mutated()
        row(d, 'amd')['absences'] = []
        self.assertTrue(any('without an absence statement' in e for e in run(d)))
        d = mutated()
        row(d, 'amd')['absences'][0]['assertions'] = []
        self.assertTrue(any('at least 1 assertion' in e for e in run(d)))

    def test_absence_contradicted_when_environment_receipt_reports_a_device(self):
        with Scratch() as root:
            d = mutated()
            path = root / d['receipts']['amd-environment']['path']
            doc = json.loads(path.read_text())
            doc['profiles'][0]['executed'] = True
            path.write_text(json.dumps(doc, indent=2) + '\n')
            d['receipts']['amd-environment']['sha256'] = fd.sha256_file(path)
            errors = run(d, root)
        self.assertTrue(any('/profiles/0/executed' in e for e in errors), errors)

    def test_unknown_claim_value_fails(self):
        d = mutated()
        row(d, 'cpu-native')['claim'] = 'supported'
        self.assertTrue(any('claim must be one of' in e for e in run(d)))


class DigestResolution(unittest.TestCase):
    def test_recorded_digest_that_differs_from_receipt_fails(self):
        d = mutated()
        art = next(a for a in row(d, 'nvidia')['artifacts'] if a['kind'] == 'recorded')
        art['sha256'] = '0' * 64
        self.assertTrue(any('records' in e for e in run(d)))

    def test_recorded_pointer_that_does_not_exist_fails(self):
        d = mutated()
        art = next(a for a in row(d, 'amd')['artifacts'] if a['kind'] == 'recorded')
        art['pointer'] = '/entries/9999/codeObjectSha256'
        self.assertTrue(any('does not exist' in e for e in run(d)))

    def test_file_digest_that_differs_fails(self):
        d = mutated()
        art = next(a for a in row(d, 'nvidia')['artifacts'] if a['kind'] == 'file')
        art['sha256'] = 'f' * 64
        self.assertTrue(any('hashes to' in e for e in run(d)))

    def test_missing_artifact_file_fails(self):
        d = mutated()
        art = next(a for a in row(d, 'webgpu-wgsl')['artifacts'] if a['kind'] == 'file')
        art['path'] = 'benchmarks/web/absent.wgsl'
        self.assertTrue(any('does not exist' in e for e in run(d)))

    def test_malformed_digest_and_duplicate_citation_fail(self):
        d = mutated()
        row(d, 'cpu-native')['artifacts'][0]['sha256'] = 'abc'
        self.assertTrue(any('64-digit' in e for e in run(d)))
        d = mutated()
        arts = row(d, 'nvidia')['artifacts']
        arts.append(copy.deepcopy(arts[-1]))
        self.assertTrue(any('duplicates another artifact' in e for e in run(d)))

    def test_required_role_must_have_an_artifact(self):
        d = mutated()
        r = row(d, 'cpu-native')
        r['artifacts'] = [a for a in r['artifacts'] if a['role'] != 'corpus']
        self.assertTrue(any("required role 'corpus'" in e for e in run(d)))

    def test_tampered_receipt_bytes_fail_the_pin(self):
        with Scratch() as root:
            path = root / REAL['receipts']['nvidia-native-aot']['path']
            path.write_text(path.read_text().replace('"cellsPassed": 500', '"cellsPassed": 501'))
            errors = run(mutated(), root)
        self.assertTrue(any('differs from the pinned' in e for e in errors), errors)

    def test_missing_receipt_and_unknown_receipt_fail(self):
        d = mutated()
        d['receipts']['amd-isa']['path'] = 'evidence/amd-ports/absent.json'
        self.assertTrue(any('does not exist' in e for e in run(d)))
        d = mutated()
        row(d, 'cpu-native')['loader']['receipt'] = 'no-such-receipt'
        self.assertTrue(any('unknown receipt' in e for e in run(d)))

    def test_qualified_or_publishing_receipt_is_refused(self):
        for key, value, needle in (('qualification', 'qualified', 'marks itself'), ('publication_authorized', True, 'authorizes publication')):
            with Scratch() as root:
                d = mutated()
                path = root / d['receipts']['cpu-native-bundle']['path']
                doc = json.loads(path.read_text())
                doc[key] = value
                path.write_text(json.dumps(doc))
                d['receipts']['cpu-native-bundle']['sha256'] = fd.sha256_file(path)
                errors = run(d, root)
            self.assertTrue(any(needle in e for e in errors), errors)


class RowStructure(unittest.TestCase):
    def test_missing_vendor_row_fails(self):
        d = mutated()
        d['rows'] = [r for r in d['rows'] if r['id'] != 'amd']
        self.assertTrue(any('missing required row amd' in e for e in run(d)))

    def test_specialization_assumptions_are_required_and_checked(self):
        d = mutated()
        row(d, 'nvidia')['specialization'] = []
        self.assertTrue(any('no specialization assumptions' in e for e in run(d)))
        d = mutated()
        spec = row(d, 'amd')['specialization'][0]
        spec['assertions'][1]['value'] = 32
        self.assertTrue(any('wavefrontSize' in e for e in run(d)))
        d = mutated()
        row(d, 'amd')['specialization'][0]['assertions'] = []
        self.assertTrue(any('at least 1 assertion' in e for e in run(d)))

    def test_loader_and_not_claimed_are_required(self):
        d = mutated()
        row(d, 'webgpu-wgsl')['loader']['outcome'] = ''
        row(d, 'webgpu-wgsl')['not_claimed'] = []
        errors = run(d)
        self.assertTrue(any('loader api and outcome' in e for e in errors))
        self.assertTrue(any('what is not claimed' in e for e in errors))

    def test_loader_assertion_must_hold(self):
        d = mutated()
        row(d, 'amd')['loader']['assertions'][0]['value'] = 'return code 0'
        self.assertTrue(any('/observations/5/result' in e for e in run(d)))

    def test_header_fields_are_checked(self):
        d = mutated()
        d['schema'] = 'other'
        d['qualification'] = 'qualified'
        errors = run(d)
        self.assertTrue(any('schema must be' in e for e in errors))
        self.assertTrue(any('qualification must be not-qualified' in e for e in errors))

    def test_malformed_assertion_is_reported(self):
        d = mutated()
        row(d, 'cpu-native')['execution'][0]['assertions'].append({'receipt': 'cpu-native-bundle', 'pointer': '/profile/id', 'op': 'matches', 'value': 'x'})
        self.assertTrue(any('needs a value and op' in e for e in run(d)))

    def test_reproduction_must_name_a_real_test(self):
        d = mutated()
        row(d, 'amd')['reproduction']['test'] = 'no_such_test'
        self.assertTrue(any('has no #[test] fn no_such_test' in e for e in run(d)))
        d = mutated()
        row(d, 'amd')['reproduction']['ignored'] = True
        self.assertTrue(any('ignored flag' in e for e in run(d)))
        d = mutated()
        row(d, 'cpu-native')['reproduction_absent'] = ''
        self.assertTrue(any('reproduction_absent' in e for e in run(d)))
        d = mutated()
        row(d, 'nvidia')['reproduction']['test_file'] = 'tests/absent.rs'
        self.assertTrue(any('does not exist' in e for e in run(d)))


class Document(unittest.TestCase):
    def test_stale_table_fails(self):
        self.assertTrue(any('stale' in e for e in run(REAL, doc=DOC.replace('device-absent', 'executed', 1))))

    def test_missing_block_or_document_fails(self):
        self.assertTrue(any('generated block' in e for e in run(REAL, doc='# no table\n')))
        self.assertTrue(any('document is missing' in e for e in fd.Gate(REAL, KHAN, None).run()))

    def test_table_is_derived_from_the_dossier(self):
        d = mutated()
        row(d, 'amd')['absences'][0]['statement'] = 'changed statement'
        self.assertTrue(any('stale' in e for e in run(d)))


if __name__ == '__main__':
    unittest.main()
