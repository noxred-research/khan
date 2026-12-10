#!/usr/bin/env python3
"""Mutation tests for the P008-T03 project-wide threat model gate.

Each guard must reject a doctored copy of the real record or of the files it cites.
Run from khan/: python3 -m unittest verification.test_threat_model
"""
import copy
import json
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import check_threat_model as tm  # noqa: E402

REPO = tm.REPO
REAL = json.loads((REPO / tm.RECORD).read_text())
DOC = (REPO / tm.DOC).read_text()


def run(record, repo=REPO, doc=DOC):
    return tm.Gate(record, repo, doc).run()


def doc_for(record):
    head, rest = DOC.split(tm.BEGIN, 1)
    return f'{head}{tm.BEGIN}\n{tm.render(record)}{tm.END}{rest.split(tm.END, 1)[1]}'


def mutated():
    return copy.deepcopy(REAL)


def claim(record, cid):
    return next(c for c in record['claims'] if c['id'] == cid)


def finding(record, fid):
    return next(f for f in record['findings'] if f['id'] == fid)


def has(errors, needle):
    return any(needle in e for e in errors)


class Scratch:
    """A temporary repository root holding copies of every file the record cites."""

    def __enter__(self):
        self.root = Path(tempfile.mkdtemp(prefix='threat-model-'))
        paths = {'khan/proofs/toolchain.json', 'khan/verification/dossier.json'}
        for c in REAL['claims']:
            for e in c['evidence']:
                if e.get('file') or e.get('path'):
                    paths.add(e.get('file') or e.get('path'))
                paths.update(e.get('sources', []))
        for f in REAL['findings']:
            paths.update(s['path'] for s in f['sources'])
            for r in tm.regression_list(f):
                paths.add(r['file'])
        paths.add(REAL['vulnerability_scope_source']['path'])
        for rel in paths:
            if not (REPO / rel).is_file() and rel.startswith(tm.crf.EXTERNAL_PREFIXES):
                continue  # owned by another repository and absent here: the gate reports it as unverified
            target = self.root / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(REPO / rel, target)
        return self

    def __exit__(self, *exc):
        shutil.rmtree(self.root, ignore_errors=True)


class Baseline(unittest.TestCase):
    def test_real_record_passes(self):
        self.assertEqual(run(REAL), [])

    def test_all_six_scope_areas_and_the_inherited_area_are_covered(self):
        areas = {a['id'] for a in REAL['areas']}
        self.assertTrue(set(tm.AREAS) <= areas)
        for area in areas:
            self.assertTrue(any(c['area'] == area for c in REAL['claims']), area)
            self.assertTrue(any(t['area'] == area for t in REAL['threats']), area)

    def test_every_class_is_used_and_open_findings_without_regression_are_blockers(self):
        self.assertEqual({c['claim_class'] for c in REAL['claims']}, {'tested', 'argued', 'proved'})
        for f in REAL['findings']:
            if not tm.regression_list(f):
                self.assertEqual(f['status'], 'open')
                self.assertTrue(f['release_blocker'])

    def test_review_is_unsigned_and_the_summary_is_not_release_ready(self):
        s = tm.summary(REAL)
        self.assertEqual(s['review_status'], 'unsigned')
        self.assertFalse(s['release_ready'])
        self.assertFalse(s['independent_signature_authenticated'])
        self.assertIn('PF03', s['release_blockers'])
        self.assertIn('F001', s['release_blockers'])


class Claims(unittest.TestCase):
    def test_claim_class_must_be_exactly_one_of_three(self):
        for value in ('verified', 'qualified', None, ['tested']):
            d = mutated()
            claim(d, 'PC01')['claim_class'] = value
            self.assertTrue(has(run(d), 'claim_class must be exactly one of'), value)

    def test_tested_claim_without_resolving_test_fails(self):
        d = mutated()
        claim(d, 'PC01')['evidence'] = [{'kind': 'doc', 'path': 'khan/docs/spec/grammar.md', 'quote': 'Source is UTF-8.'}]
        self.assertTrue(has(run(d), 'a tested claim needs at least one resolving executable test'))

    def test_every_evidence_kind_must_resolve(self):
        cases = [
            ({'kind': 'rust-test', 'file': 'khan/tests/diagnostics.rs', 'test': 'no_such_test'}, 'has no #[test] fn'),
            ({'kind': 'rust-test', 'file': 'khan/tests/absent.rs', 'test': 'x'}, 'does not exist'),
            ({'kind': 'python-test', 'file': 'khan/tools/test_release.py', 'test': 'test_absent'}, 'has no test function'),
            ({'kind': 'node-test', 'file': 'infrastructure/test/crypto.test.mjs', 'test': 'an invented test name'}, 'has no test named'),
            ({'kind': 'gate', 'path': 'khan/verification/check_threat_model.py'}, 'records its command'),
            ({'kind': 'oracle', 'file': 'x'}, 'is not executable test evidence'),
        ]
        for item, needle in cases:
            if str(item.get('file') or item.get('path')).startswith(tm.crf.EXTERNAL_PREFIXES) and not (REPO / (item.get('file') or item.get('path'))).is_file():
                continue  # cross-repository evidence needs the assembled workspace (khan-internal/scripts/assemble_workspace.py)
            d = mutated()
            claim(d, 'PC01')['evidence'].append(item)
            self.assertTrue(has(run(d), needle), (item, needle))

    def test_ignored_and_non_test_functions_are_not_evidence(self):
        with Scratch() as s:
            path = s.root / 'khan/tests/diagnostics.rs'
            text = path.read_text().replace('#[test]\nfn budget_exhaustion_is_distinct_and_never_validates_partial_input', '#[test]\n#[ignore]\nfn budget_exhaustion_is_distinct_and_never_validates_partial_input')
            path.write_text(text)
            errors = run(mutated(), s.root, DOC)
        self.assertTrue(has(errors, 'is #[ignore]d and cannot be evidence'), errors[:3])
        with Scratch() as s:
            path = s.root / 'khan/tests/diagnostics.rs'
            path.write_text(path.read_text().replace('#[test]\nfn budget_exhaustion_is_distinct_and_never_validates_partial_input', 'fn budget_exhaustion_is_distinct_and_never_validates_partial_input'))
            errors = run(mutated(), s.root, DOC)
        self.assertTrue(has(errors, 'has no #[test] fn budget_exhaustion'), errors[:3])

    def test_argued_claim_needs_a_real_quote_and_no_proof_wording(self):
        d = mutated()
        claim(d, 'PP04')['evidence'][0]['quote'] = 'text that is not in the file'
        errors = run(d)
        self.assertTrue(has(errors, 'quoted text not found') and has(errors, 'an argued claim needs resolving quoted source text'))
        d = mutated()
        claim(d, 'PP04')['statement'] += ' This is proved by a theorem.'
        self.assertTrue(has(run(d), 'reserved for proved claims'))

    def test_proved_claim_needs_checker_inventory_theorems_stated_in_lean(self):
        d = mutated()
        claim(d, 'PO02')['evidence'][0]['theorems'] = ['definitely_not_a_theorem']
        self.assertTrue(has(run(d), 'outside the pinned checker inventory'))
        d = mutated()
        claim(d, 'PO02')['evidence'][0]['sources'] = ['khan/proofs/toolchain.json']
        self.assertTrue(has(run(d), 'is not stated in the cited Lean sources'))
        d = mutated()
        claim(d, 'PO02')['evidence'] = [claim(d, 'PO01')['evidence'][0]]
        self.assertTrue(has(run(d), 'a proved claim needs machine-checked proof evidence'))
        d = mutated()
        claim(d, 'PC01')['evidence'].append(copy.deepcopy(claim(d, 'PO02')['evidence'][0]))
        self.assertTrue(has(run(d), 'only a proved claim may cite proof evidence'))

    def test_statement_scope_assumptions_and_exclusions_are_required(self):
        for key, needle in (('statement', 'statement is required'), ('scope', 'scope is required'), ('assumptions', 'assumptions must be listed'), ('exclusions', 'exclusions must be listed')):
            d = mutated()
            claim(d, 'PM01')[key] = '' if key in ('statement', 'scope') else []
            self.assertTrue(has(run(d), needle), key)

    def test_no_evidence_and_duplicate_ids_and_unknown_area_fail(self):
        d = mutated()
        claim(d, 'PM01')['evidence'] = []
        self.assertTrue(has(run(d), 'no evidence'))
        d = mutated()
        d['claims'].append(copy.deepcopy(d['claims'][0]))
        self.assertTrue(has(run(d), 'duplicate claim id'))
        d = mutated()
        claim(d, 'PM01')['area'] = 'astrology'
        self.assertTrue(has(run(d), 'unknown area'))

    def test_a_claim_may_not_close_an_acceptance_criterion(self):
        d = mutated()
        claim(d, 'PM01')['closes_acceptance'] = True
        self.assertTrue(has(run(d), 'closes an acceptance criterion'))

    def test_boolean_verified_literals_are_rejected(self):
        d = mutated()
        claim(d, 'PM01')['verified'] = True
        self.assertTrue(has(run(d), 'boolean verification claims are not evidence'))


class Findings(unittest.TestCase):
    def test_closed_or_mitigated_finding_needs_a_resolving_regression(self):
        d = mutated()
        finding(d, 'PF07')['regression'] = None
        self.assertTrue(has(run(d), 'a closed finding needs a resolving regression test'))
        d = mutated()
        finding(d, 'PF07')['regression']['test'] = 'test_no_such_regression'
        errors = run(d)
        self.assertTrue(has(errors, 'has no test function') and has(errors, 'needs a resolving regression test'))
        d = mutated()
        finding(d, 'PF01')['status'] = 'mitigated'
        finding(d, 'PF01')['regression'] = None
        self.assertTrue(has(run(d), 'a mitigated finding needs a resolving regression test'))

    def test_a_list_of_regressions_must_all_resolve(self):
        d = mutated()
        regs = finding(d, 'PF05')['regression']
        self.assertEqual(len(regs), 5)
        regs[2]['test'] = 'an invented regression name'
        errors = run(d)
        self.assertTrue(has(errors, 'PF05 regression[2]') and has(errors, 'needs a resolving regression test'), errors[:3])
        d = mutated()
        finding(d, 'PF05')['regression'] = []
        self.assertTrue(has(run(d), 'a closed finding needs a resolving regression test'))

    def test_pf05_is_closed_with_a_regression_per_registered_defect_and_no_blocker(self):
        f = finding(REAL, 'PF05')
        self.assertEqual((f['status'], f['release_blocker']), ('closed', False))
        targets = {r['test'].split(':')[0] for r in f['regression']}
        self.assertEqual(targets, {'web-manifest', 'authority-manifest', 'host-package-imports', 'wasm-import-reader', 'wasm-feature-inspector'})
        self.assertNotIn('PF05', tm.summary(REAL)['release_blockers'])

    def test_closing_a_finding_requires_resolution_and_clears_the_blocker_flag_only_then(self):
        d = mutated()
        del finding(d, 'PF07')['resolution']
        self.assertTrue(has(run(d), 'records its resolution'))
        d = mutated()
        finding(d, 'PF07')['release_blocker'] = True
        self.assertTrue(has(run(d), 'release_blocker must be true exactly while'))
        d = mutated()
        finding(d, 'PF03')['release_blocker'] = False
        self.assertTrue(has(run(d), 'release_blocker must be true exactly while'))

    def test_open_finding_with_no_regression_cannot_be_marked_closed_without_one(self):
        d = mutated()
        f = finding(d, 'PF03')
        f['status'], f['release_blocker'], f['resolution'] = 'closed', False, 'asserted'
        self.assertTrue(has(run(d), 'a closed finding needs a resolving regression test'))

    def test_findings_must_quote_real_source_text(self):
        d = mutated()
        finding(d, 'PF01')['sources'][0]['quote'] = 'a sentence nobody wrote'
        self.assertTrue(has(run(d), 'quoted text not found'))
        d = mutated()
        finding(d, 'PF01')['sources'] = []
        self.assertTrue(has(run(d), 'a finding must quote source text'))
        d = mutated()
        finding(d, 'PF01')['sources'][0]['path'] = 'khan/docs/spec/absent.md'
        self.assertTrue(has(run(d), 'does not exist'))

    def test_finding_fields_are_validated(self):
        d = mutated()
        finding(d, 'PF01')['severity'] = 'catastrophic'
        finding(d, 'PF02')['status'] = 'wontfix'
        finding(d, 'PF04')['claim_class'] = 'verified'
        errors = run(d)
        for needle in ('invalid severity', 'status must be one of', 'claim_class must be exactly one of'):
            self.assertTrue(has(errors, needle), needle)

    def test_duplicate_finding_ids_and_unknown_area_fail(self):
        d = mutated()
        d['findings'].append(copy.deepcopy(d['findings'][0]))
        self.assertTrue(has(run(d), 'duplicate finding id'))
        d = mutated()
        finding(d, 'PF01')['area'] = 'astrology'
        self.assertTrue(has(run(d), 'unknown area'))


class Structure(unittest.TestCase):
    def test_missing_area_claim_or_threat_fails(self):
        d = mutated()
        d['areas'] = [a for a in d['areas'] if a['id'] != 'infrastructure']
        self.assertTrue(has(run(d), 'missing required area infrastructure'))
        d = mutated()
        d['claims'] = [c for c in d['claims'] if c['area'] != 'macros']
        d['threats'] = [t for t in d['threats'] if t['area'] != 'macros' or False]
        self.assertTrue(has(run(d), 'area macros: has no claim') or has(run(d), 'unknown claim'))
        d = mutated()
        d['threats'] = [t for t in d['threats'] if t['area'] != 'unsafe-operations']
        self.assertTrue(has(run(d), 'area unsafe-operations: has no threat'))

    def test_threat_links_must_resolve_and_every_claim_must_be_cited(self):
        d = mutated()
        d['threats'][0]['claims'].append('PX99')
        d['threats'][0]['findings'].append('PFXX')
        errors = run(d)
        self.assertTrue(has(errors, 'unknown claim PX99') and has(errors, 'unknown finding PFXX'))
        d = mutated()
        d['threats'][0]['claims'] = []
        self.assertTrue(has(run(d), 'a threat must cite at least one claim'))
        d = mutated()
        for t in d['threats']:
            t['claims'] = [c for c in t['claims'] if c != 'PU02']
        self.assertTrue(has(run(d), 'PU02: is not cited by any threat'))

    def test_scope_source_and_header_fields_are_checked(self):
        d = mutated()
        d['vulnerability_scope_source']['quote'] = 'Scope everything explicitly.'
        if (REPO / d['vulnerability_scope_source']['path']).is_file():  # the design record lives in khan-internal
            self.assertTrue(has(run(d), 'quoted text not found'))
        d = mutated()
        d['qualification'] = 'qualified'
        d['publication_authorized'] = True
        errors = run(d)
        self.assertTrue(has(errors, "qualification must be 'not-qualified'") and has(errors, 'publication_authorized must be False'))

    def test_area_boundaries_must_be_listed(self):
        d = mutated()
        d['areas'][0]['trust_boundaries'] = []
        self.assertTrue(has(run(d), 'trust_boundaries must be listed'))


class Inherited(unittest.TestCase):
    def test_inherited_findings_must_match_the_cited_dossier(self):
        d = mutated()
        d['inherited'][0]['findings'][0]['status'] = 'closed'
        self.assertTrue(has(run(d), 'differs from khan/verification/dossier.json'))
        d = mutated()
        d['inherited'][0]['findings'].pop()
        self.assertTrue(has(run(d), 'omits khan/verification/dossier.json finding'))
        d = mutated()
        d['inherited'][0]['findings'].append({'id': 'F999', 'claim_class': 'argued', 'status': 'open', 'release_blocker': True})
        self.assertTrue(has(run(d), 'is not a finding of'))

    def test_inherited_dossier_digest_is_pinned(self):
        d = mutated()
        d['inherited'][0]['sha256'] = '0' * 64
        self.assertTrue(has(run(d), 'differs from the pinned digest'))

    def test_inherited_blockers_stay_blockers_in_the_summary(self):
        s = tm.summary(REAL)
        for fid in ('F001', 'F004', 'F005'):
            self.assertIn(fid, s['release_blockers'])

    def test_edited_inherited_dossier_is_detected_in_a_scratch_copy(self):
        with Scratch() as s:
            path = s.root / 'khan/verification/dossier.json'
            doc = json.loads(path.read_text())
            doc['findings'][0]['status'] = 'closed'
            path.write_text(json.dumps(doc))
            errors = run(mutated(), s.root, DOC)
        self.assertTrue(has(errors, 'differs from the pinned digest'), errors[:3])


class Review(unittest.TestCase):
    def test_unsigned_review_cannot_name_a_reviewer_or_signature(self):
        d = mutated()
        d['review']['reviewer'] = 'someone'
        self.assertTrue(has(run(d), 'an unsigned review must not name a reviewer or carry a signature'))
        d = mutated()
        d['review']['signature'] = {'dossier_sha256': 'x'}
        self.assertTrue(has(run(d), 'an unsigned review must not name a reviewer or carry a signature'))

    def test_signature_must_cover_current_content_and_come_from_an_independent_reviewer(self):
        d = mutated()
        d['review'].update({'status': 'signed', 'reviewer': 'implementation-coordinator', 'signature': {'dossier_sha256': '0' * 64, 'artifact_sha256': 'f' * 64}})
        errors = run(d)
        self.assertTrue(has(errors, 'independent of the authors') and has(errors, 'does not cover the current dossier contents'))
        d = mutated()
        d['review'].update({'status': 'signed', 'reviewer': 'independent-reviewer', 'signature': {'dossier_sha256': tm.crf.dossier_digest(d), 'artifact_sha256': 'bad'}})
        self.assertTrue(has(run(d), 'signature artifact digest is required'))

    def test_signature_is_invalidated_by_any_content_change(self):
        d = mutated()
        digest = tm.crf.dossier_digest(d)
        d['review'].update({'status': 'signed', 'reviewer': 'independent-reviewer', 'signature': {'dossier_sha256': digest, 'artifact_sha256': 'f' * 64}})
        self.assertEqual(run(d, doc=doc_for(d)), [])
        claim(d, 'PM01')['statement'] += ' extra'
        self.assertTrue(has(run(d, doc=doc_for(d)), 'does not cover the current dossier contents'))

    def test_review_status_vocabulary(self):
        d = mutated()
        d['review']['status'] = 'approved'
        self.assertTrue(has(run(d), 'status must be unsigned or signed'))

    def test_signed_review_still_has_release_blockers(self):
        d = mutated()
        d['review'].update({'status': 'signed', 'reviewer': 'independent-reviewer', 'signature': {'dossier_sha256': tm.crf.dossier_digest(d), 'artifact_sha256': 'f' * 64}})
        s = tm.summary(d)
        self.assertFalse(s['release_ready'])
        self.assertFalse(s['independent_signature_authenticated'])


class Document(unittest.TestCase):
    def test_stale_table_or_missing_block_fails(self):
        self.assertTrue(has(run(REAL, doc=DOC.replace('release blockers', 'x').replace('Release blockers:', 'Release blockers: none')), 'stale'))
        self.assertTrue(has(run(REAL, doc='# nothing\n'), 'generated block'))
        self.assertTrue(has(tm.Gate(REAL, REPO, None).run(), 'document is missing'))

    def test_table_follows_the_record(self):
        d = mutated()
        finding(d, 'PF07')['title'] = 'Changed title'
        self.assertTrue(has(run(d), 'stale'))

    def test_distinct_tests_enumerates_every_kind(self):
        kinds = {k for k, _, _ in tm.distinct_tests(REAL)}
        self.assertEqual(kinds, {'rust-test', 'python-test', 'node-test'})


if __name__ == '__main__':
    unittest.main()
