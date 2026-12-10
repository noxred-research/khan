#!/usr/bin/env python3
"""Mutation tests for the P008-T05 scorecard validator.

Each guard must reject a doctored copy of the real scorecard or of the receipts it
cites. Run from khan/: python3 -m unittest tools.test_scorecard
"""
import copy
import json
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import scorecard as sc  # noqa: E402

KHAN = sc.KHAN
REAL = json.loads((KHAN / sc.DATA).read_text())


def run(data, root=KHAN):
    return sc.Check(data, root).run()


def mutated():
    return copy.deepcopy(REAL)


def first(data, **match):
    for r in data['rows']:
        if all(r.get(k) == v for k, v in match.items()):
            return r
    raise AssertionError(f'no row {match}')




def has(errors, needle):
    return any(needle in e for e in errors)


class Scratch:
    """A temporary khan/ root with copies of every file the scorecard cites."""

    def __enter__(self):
        self.base = Path(tempfile.mkdtemp(prefix='scorecard-'))
        self.root = self.base / 'khan'
        files = {sc.SCHEMA}
        files |= {r['path'] for r in REAL['reports']}
        for r in REAL['reports']:
            files |= {x['path'] for x in ([r['raw_file']] if r.get('raw_file') else []) + r.get('raw_files', [])}
        files |= {p['path'] for p in REAL['known_limitations']['profile_bundles']}
        for rel in files:
            (self.root / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(KHAN / rel, self.root / rel)
        for path in (KHAN / sc.BUNDLES).glob('*.json'):
            target = self.root / sc.BUNDLES / path.name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(path, target)
        shutil.copy2(KHAN / sc.EXTRACT, self.root / sc.EXTRACT)
        return self

    def __exit__(self, *exc):
        shutil.rmtree(self.base, ignore_errors=True)


class Baseline(unittest.TestCase):
    def test_real_scorecard_passes(self):
        self.assertEqual(run(REAL), [])
        self.assertEqual(sc.check_view(REAL), [])

    def test_failures_unmeasured_unsupported_wins_and_regressions_are_all_retained(self):
        states = {(r['suite'], r['state']) for r in REAL['rows']}
        for need in (('cpu-ports', 'failed'), ('cpu-ports', 'unmeasured'), ('cpu-ports', 'unsupported'), ('cpu-ports', 'baseline-unavailable'),
                     ('vm-promotion', 'unmeasured'), ('vm-promotion', 'unsupported'), ('web', 'measured'), ('scalar-process', 'measured')):
            self.assertIn(need, states)
        verdicts = {r['verdict'] for r in REAL['rows'] if r['suite'] == 'web'}
        self.assertTrue({'candidate_faster', 'candidate_slower', 'unresolved'} <= verdicts)
        self.assertEqual(REAL['universal_claims'], 'none')

    def test_every_measured_row_has_raw_evidence(self):
        measured = [r for r in REAL['rows'] if r['state'] == 'measured']
        self.assertTrue(measured)
        self.assertTrue(all(r['raw'] for r in measured))

    def test_known_limitations_cover_the_audit_and_every_bundle_gap(self):
        audit = REAL['known_limitations']['semantics_audit']
        self.assertEqual(len(audit['open_divergences']), audit['counts']['divergent'])
        self.assertTrue(REAL['known_limitations']['profile_bundles'])


class RowsAndDigests(unittest.TestCase):
    def test_dropping_a_failed_unmeasured_or_unsupported_row_is_drift(self):
        for suite, state in (('cpu-ports', 'failed'), ('vm-promotion', 'unmeasured'), ('vm-promotion', 'unsupported'), ('cpu-ports', 'baseline-unavailable')):
            d = mutated()
            victim = first(d, suite=suite, state=state)
            d['rows'].remove(victim)
            errors = run(d)
            self.assertTrue(has(errors, 'differ from a fresh derivation') and has(errors, victim['id']), (suite, state, errors[:2]))

    def test_measured_row_without_raw_digest_fails(self):
        d = mutated()
        first(d, suite='web', state='measured')['raw'] = None
        self.assertTrue(has(run(d), 'is measured but cites no raw receipt digest'))

    def test_series_digest_that_does_not_resolve_fails(self):
        d = mutated()
        first(d, suite='web', state='measured')['raw']['sha256'] = '0' * 64
        errors = run(d)
        self.assertTrue(has(errors, 'does not resolve against'), errors)

    def test_series_digest_resolves_for_unmeasured_rows_too(self):
        d = mutated()
        r = next(x for x in d['rows'] if x['suite'] == 'vm-promotion' and x['state'] == 'unmeasured' and x['raw'])
        r['raw']['sha256'] = 'f' * 64
        self.assertTrue(has(run(d), 'does not resolve against'))

    def test_paired_observation_count_must_match_the_raw_file(self):
        d = mutated()
        first(d, suite='cpu-ports', state='measured')['raw']['records'] = 29
        self.assertTrue(has(run(d), 'paired observations'))

    def test_embedded_warm_samples_must_match_observations(self):
        d = mutated()
        r = first(d, suite='scalar-process', state='measured')
        r['raw']['warm_raw_ns'] = [1, 2, 3]
        self.assertTrue(has(run(d), 'embedded warm samples differ'))

    def test_pinned_report_or_raw_file_tampering_fails(self):
        with Scratch() as s:
            path = s.root / REAL['reports'][2]['raw_files'][0]['path']
            path.write_bytes(path.read_bytes() + b'\n')
            errors = run(mutated(), s.root)
        self.assertTrue(has(errors, 'differs from the pinned'), errors[:3])

    def test_consistent_tampering_of_raw_rows_and_pins_still_fails_recomputation(self):
        with Scratch() as s:
            d = mutated()
            entry = d['reports'][2]
            raw = entry['raw_files'][1]  # node raw
            path = s.root / raw['path']
            lines = path.read_text().splitlines()
            for i, line in enumerate(lines):
                record = json.loads(line)
                if record['kind'] == 'measurement' and record['ok']:
                    record['elapsed_ns'] += 7
                    lines[i] = json.dumps(record)
                    break
            path.write_text('\n'.join(lines) + '\n')
            new = sc.sha256_file(path)
            raw['sha256'] = new
            for r in d['rows']:
                if r['raw'] and r['raw']['file'] == raw['path']:
                    r['raw']['file_sha256'] = new
            errors = run(d, s.root)
        self.assertTrue(has(errors, 'does not resolve against'), errors[:3])

    def test_report_pin_mismatch_and_qualified_report_fail(self):
        d = mutated()
        d['reports'][0]['sha256'] = '1' * 64
        self.assertTrue(has(run(d), 'differs from the pinned'))
        d = mutated()
        d['reports'][0]['qualification'] = 'qualified'
        self.assertTrue(has(run(d), 'claims qualification'))

    def test_state_and_verdict_must_equal_the_cited_report_entry(self):
        d = mutated()
        first(d, suite='cpu-ports', state='failed', kind='group')['state'] = 'measured'
        errors = run(d)
        self.assertTrue(has(errors, 'differs from the cited report entry'), errors[:3])
        d = mutated()
        r = first(d, suite='web', verdict='unresolved')
        r['verdict'] = 'candidate_faster'
        self.assertTrue(has(run(d), 'differs from the cited report entry'))

    def test_fastest_verdict_on_unadmitted_row_fails(self):
        d = mutated()
        r = next(x for x in d['rows'] if x['suite'] == 'cpu-ports' and x['state'] == 'failed' and x['kind'] == 'group')
        r['verdict'] = 'win'
        errors = run(d)
        self.assertTrue(has(errors, 'was not admitted as measured'), errors[:3])

    def test_numbers_must_equal_the_report(self):
        d = mutated()
        first(d, suite='web', verdict='candidate_faster')['result']['efficiency'] = 9.9
        self.assertTrue(has(run(d), 'numbers differ'))

    def test_pointer_to_nowhere_and_unknown_state_fail(self):
        d = mutated()
        first(d, suite='vm-promotion', state='unsupported')['report_pointer'] = '/environments/node/support_matrix/absent'
        self.assertTrue(has(run(d), 'does not exist in'))
        d = mutated()
        first(d, suite='web', state='measured')['state'] = 'superb'
        self.assertTrue(has(run(d), 'not in'))

    def test_duplicate_row_ids_fail(self):
        d = mutated()
        d['rows'].append(copy.deepcopy(d['rows'][0]))
        self.assertTrue(has(run(d), 'duplicate row ids'))


class Claims(unittest.TestCase):
    PHRASES = ['Khan is the fastest compiler.', 'Khan is faster than all baselines.', 'Khan outperforms every competitor.', 'best-in-class performance',
               'universally faster on every target', 'This target is production-ready.', 'The path is qualified.', 'state-of-the-art results', 'Khan always wins.']

    def test_universal_superiority_text_is_rejected_in_any_narrative_field(self):
        for phrase in self.PHRASES:
            for where in ('summary', 'benchmark', 'row-reason'):
                d = mutated()
                if where == 'summary':
                    d['summary'] += ' ' + phrase
                elif where == 'benchmark':
                    d['known_limitations']['benchmark'][0]['text'] += ' ' + phrase
                else:
                    first(d, suite='web', state='measured')['reason'] = phrase
                self.assertTrue(has(run(d), 'disallowed claim'), (phrase, where))

    def test_factual_wording_is_not_rejected(self):
        for phrase in ['The path is not qualified.', 'The Khan arm was 12% slower on one host.', 'unsupported on this host', 'Claims are unresolved.']:
            self.assertEqual(sc.claim_errors({'summary': phrase}), [], phrase)

    def test_verdict_enumerations_are_not_prose(self):
        self.assertEqual(sc.claim_errors({'verdict': 'candidate_faster', 'state': 'measured'}), [])


class Limitations(unittest.TestCase):
    def test_omitting_an_open_divergence_fails(self):
        d = mutated()
        d['known_limitations']['semantics_audit']['open_divergences'].pop()
        self.assertTrue(has(run(d), 'omits open divergence'))

    def test_extra_divergence_and_changed_counts_fail(self):
        d = mutated()
        extra = copy.deepcopy(d['known_limitations']['semantics_audit']['open_divergences'][0])
        extra['id'] = 'NOT-DIVERGENT-1'
        d['known_limitations']['semantics_audit']['open_divergences'].append(extra)
        self.assertTrue(has(run(d), 'which the audit does not mark divergent'))
        d = mutated()
        d['known_limitations']['semantics_audit']['counts']['divergent'] = 0
        self.assertTrue(has(run(d), 'audit counts differ'))

    def test_omitting_a_profile_bundle_gap_fails(self):
        d = mutated()
        d['known_limitations']['profile_bundles'][0]['rows'].pop()
        self.assertTrue(has(run(d), 'omits profile-bundle row'))
        d = mutated()
        d['known_limitations']['profile_bundles'].pop()
        self.assertTrue(has(run(d), 'omits profile-bundle row'))

    def test_changed_bundle_status_fails(self):
        d = mutated()
        d['known_limitations']['profile_bundles'][0]['rows'][0]['status'] = 'unmeasured'
        self.assertTrue(has(run(d), 'differs from the bundle'))

    def register(self, folder, mutate=None):
        """A register shaped like khan-internal's, carrying exactly the committed extract's statements."""
        ex = json.loads((KHAN / sc.EXTRACT).read_text())
        doc = {'kind': 'khan-semantics-audit', 'task': ex['task'], 'source_commit': ex['source']['audited_commit'], 'total_rules': ex['total_rules'], 'counts': ex['counts'],
               'rules': [{'id': d['id'], 'rule': d['rule'], 'status': 'divergent', 'repro': {'command': d['repro_command']}} for d in ex['open_divergences']],
               'refresh_pass': {'divergent_results': {d['id']: d['refresh_note'] for d in ex['open_divergences']}}, 'head_test_failures': ex['head_test_failures']}
        if mutate:
            mutate(doc)
        path = Path(folder) / 'register.json'
        path.write_text(json.dumps(doc))
        return path

    def limitation_errors(self, root, register=None):
        saved = sc.os.environ.pop(sc.REGISTER_ENV, None)
        if register is not None:
            sc.os.environ[sc.REGISTER_ENV] = str(register)
        try:
            checker = sc.Check(copy.deepcopy(REAL), root)
            checker.check_limitations()
            return checker.errors, checker.notes
        finally:
            sc.os.environ.pop(sc.REGISTER_ENV, None)
            if saved is not None:
                sc.os.environ[sc.REGISTER_ENV] = saved

    def test_a_register_that_reproduces_the_extract_statements_is_extracted_deterministically(self):
        with Scratch() as s:
            register = self.register(s.base)
            first_pass = sc.seal(sc.extract_register(register))
            self.assertEqual(sc.extract_problems(first_pass), [])
            self.assertEqual(first_pass, sc.seal(sc.extract_register(register)))
            self.assertEqual(first_pass['open_divergences'], REAL['known_limitations']['semantics_audit']['open_divergences'])

    def test_register_edit_is_detected_against_the_committed_extract(self):
        with Scratch() as s:
            def undiverge(doc):
                doc['rules'][0]['status'] = 'implemented_tested'
            errors, _ = self.limitation_errors(s.root, self.register(s.base, undiverge))
        self.assertTrue(has(errors, 'differs from the register'), errors)

    def test_without_a_register_the_extract_is_checked_for_itself_and_the_run_says_so(self):
        with Scratch() as s:
            errors, notes = self.limitation_errors(s.root)
            self.assertEqual([e for e in errors if 'semantics' in e or 'audit' in e], [])
            self.assertTrue(any('register not available' in n for n in notes), notes)
            # a named but missing register is a configuration error, never a silent skip
            errors, _ = self.limitation_errors(s.root, s.base / 'absent.json')
        self.assertTrue(has(errors, 'does not exist'), errors)

    def test_an_extract_edited_without_regeneration_is_refused(self):
        with Scratch() as s:
            path = s.root / sc.EXTRACT
            doc = json.loads(path.read_text())
            doc['counts']['divergent'] += 1
            doc['counts']['implemented_tested'] -= 1
            path.write_text(json.dumps(doc))
            errors, _ = self.limitation_errors(s.root)
        self.assertTrue(has(errors, 'seal does not match'), errors)

    def test_a_missing_extract_fails_closed(self):
        with Scratch() as s:
            (s.root / sc.EXTRACT).unlink()
            errors, _ = self.limitation_errors(s.root)
        self.assertTrue(has(errors, 'extract unusable'), errors)


class SchemaAndView(unittest.TestCase):
    def test_schema_constants_and_required_fields_are_enforced(self):
        d = mutated()
        d['universal_claims'] = 'some'
        self.assertTrue(has(run(d), 'must equal'))
        d = mutated()
        d['publication_authorized'] = True
        self.assertTrue(has(run(d), 'must equal'))
        d = mutated()
        del d['known_limitations']
        self.assertTrue(has(run(d), 'missing known_limitations'))
        d = mutated()
        d['rows'][0]['surprise'] = 1
        self.assertTrue(has(run(d), 'unexpected surprise'))

    def test_stale_view_fails(self):
        d = mutated()
        d['summary'] = 'changed'
        d['counts']['web'] = {}
        errors = sc.check_view(d)
        self.assertTrue(has(errors, 'stale'))

    def test_schema_subset_validator(self):
        schema = {'type': 'object', 'required': ['a'], 'properties': {'a': {'type': 'integer'}, 'b': {'enum': ['x']}}}
        self.assertEqual(sc.schema_errors({'a': 1, 'b': 'x'}, schema), [])
        self.assertTrue(sc.schema_errors({'a': True}, schema))
        self.assertTrue(sc.schema_errors({'b': 'y'}, schema))


if __name__ == '__main__':
    unittest.main()
