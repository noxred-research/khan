#!/usr/bin/env python3
"""Tests for the semantics register validator and the four consolidated-document generator.

Synthetic registers run in a temporary tree; the last class checks the committed register,
generated documents and cited sources of this repository.
"""
import collections
import contextlib
import io
import json
import os
import subprocess
import tempfile
import unittest

import semantic_docs as sd

SPEC_LINES = [
    '# Scalar rules',
    '',
    'Division by zero traps with R001.',
    'Shifts mask the count.',
    '',
    'Atomic cells are proposed only.',
]


def rule(rule_id, status='implemented_tested', doc='khan/docs/spec/scalar-semantics.md:3', **extra):
    row = {
        'id': rule_id, 'area': 'fixture', 'doc': doc, 'rule': f'Statement of {rule_id}.',
        'status': status, 'repro': None, 'notes': '', 'audit_agent': 'SemFixture',
        'evidence_basis': 'test',
        'evidence': [{'kind': 'test', 'ref': 'khan/tests/scalar.rs:10::division_by_zero_traps', 'result': 'ok'}],
    }
    row.update(extra)
    return row


def divergent(rule_id, **extra):
    return rule(rule_id, 'divergent', repro={'command': 'khan check x.kh', 'output': 'E0001', 'exit_code': 1},
                owner='fixture-owner', **extra)


def register(rules):
    counts = collections.Counter(r['status'] for r in rules)
    slices = collections.defaultdict(collections.Counter)
    for r in rules:
        slices[r['audit_agent']][r['status']] += 1
    return {
        'kind': 'khan-semantics-audit', 'schema_version': 1, 'task': 'P008-T01',
        'source_commit': 'HEAD', 'generated': '2026-11-14', 'total_rules': len(rules),
        'counts': {k: counts.get(k, 0) for k in sd.LABEL},
        'counts_by_audit_slice': {k: {s: v.get(s, 0) for s in sd.LABEL} for k, v in slices.items()},
        'rules': rules,
    }


class TempTree(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='khan-semantic-docs-')
        self.addCleanup(self.temp.cleanup)
        self.root = self.temp.name
        self.write('khan/docs/spec/scalar-semantics.md', '\n'.join(SPEC_LINES) + '\n')
        self.write('khan/tests/scalar.rs', '#[test]\nfn division_by_zero_traps() {}\n')

    def write(self, relative, text):
        path = os.path.join(self.root, relative)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, 'w', encoding='utf-8') as handle:
            handle.write(text)

    def anchored(self, rules):
        """Give each rule the anchor of its cited line in the fixture tree."""
        files = sd.Files(self.root)
        for row in rules:
            path, line = sd.split_doc(row['doc'])
            row['doc_anchor'] = sd.anchor_at(files.get(path), line)
            row['audit_block'] = sd.block_hash(files.get(path), line)
        return rules

    def validate(self, reg):
        return sd.validate(reg, sd.Files(self.root))


class GenerationTests(TempTree):
    def reg(self, extra=()):
        rules = [rule('SCALAR-001'), rule('SCALAR-002', 'proposal_only'),
                 rule('SCALAR-003', 'implemented_untested'), divergent('SCALAR-004'),
                 rule('SCALAR-005', 'unimplemented_claimed'), rule('OWNCORE-001'),
                 rule('TASKRT-001'), rule('GPU-001'), rule('MISSINGDOC-001', 'proposal_only'),
                 rule('MISSINGDOC-002', 'proposal_only'), rule('MISSINGDOC-003', 'proposal_only'), *extra]
        return register(self.anchored(rules))

    def test_every_rule_appears_in_exactly_one_row(self):
        reg = self.reg()
        outputs = sd.generate(reg)
        self.assertEqual(sorted(outputs), sorted(d['file'] for d in sd.DOCS))
        rows = collections.Counter()
        for text in outputs.values():
            for line in text.splitlines():
                if line.startswith('| `'):
                    rows[line.split('`')[1]] += 1
        self.assertEqual(rows, collections.Counter(r['id'] for r in reg['rules']))
        self.assertIn('| `MISSINGDOC-001` |', outputs['language-reference.md'])
        self.assertIn('| `MISSINGDOC-002` |', outputs['memory-model.md'])
        self.assertIn('| `MISSINGDOC-003` |', outputs['concurrency-model.md'])

    def test_per_document_counts_sum_to_the_register_counts(self):
        reg = self.reg()
        totals = collections.Counter()
        for text in sd.generate(reg).values():
            section = text.split('## Counts', 1)[1].split('\n## ', 1)[0]
            for line in section.splitlines():
                cells = [c.strip() for c in line.strip('|').split('|')]
                if len(cells) == 2 and cells[1].isdigit() and cells[0] in sd.LABEL.values():
                    totals[cells[0]] += int(cells[1])
        expected = {sd.LABEL[k]: v for k, v in reg['counts'].items() if v}
        self.assertEqual(dict(totals), expected)

    def test_a_rule_that_fits_no_section_or_two_sections_is_refused_not_dropped(self):
        with self.assertRaisesRegex(SystemExit, r'UNKNOWNDOC-001.*\[\]'):
            sd.generate(self.reg([rule('UNKNOWNDOC-001')]))
        original = sd.DOCS[1]['sections']
        sd.DOCS[1]['sections'] = original + [('Duplicate claim', [], {'SCALAR'})]
        try:
            with self.assertRaisesRegex(SystemExit, r'SCALAR-001.*language-reference.md.*memory-model.md'):
                sd.generate(self.reg())
        finally:
            sd.DOCS[1]['sections'] = original

    def test_status_labels_are_one_to_one_and_proposals_are_never_rendered_as_implemented(self):
        self.assertEqual(len(set(sd.LABEL.values())), len(sd.LABEL))
        reg = self.reg()
        text = sd.generate(reg)['language-reference.md']
        by_id = {}
        for line in text.splitlines():
            if line.startswith('| `SCALAR-'):
                cells = [c.strip() for c in line.strip('|').split('|')]
                by_id[cells[0].strip('`')] = cells[-1]
        for row in reg['rules']:
            if row['id'] in by_id:
                self.assertEqual(by_id[row['id']], sd.LABEL[row['status']])
        self.assertEqual(by_id['SCALAR-002'], 'proposal-only')
        self.assertEqual(by_id['SCALAR-005'], 'unimplemented-claimed')
        self.assertIn('**not implemented and not claimed**', text)

    def test_an_unknown_status_cannot_be_rendered(self):
        reg = self.reg([rule('SCALAR-006', 'implemented')])
        with self.assertRaises(KeyError):
            sd.generate(reg)

    def test_changed_source_text_is_marked_in_the_row(self):
        rules = self.anchored([rule('SCALAR-001'), rule('SCALAR-002', source_changed=True)])
        text = sd.generate(register(rules))['language-reference.md']
        rows = {l.split('`')[1]: l for l in text.splitlines() if l.startswith('| `SCALAR-')}
        self.assertNotIn('source text changed', rows['SCALAR-001'])
        self.assertIn('(source text changed after the audit)', rows['SCALAR-002'])

    def test_main_writes_checks_and_refuses_an_invalid_register(self):
        reg = self.reg()
        path = os.path.join(self.root, sd.REGISTER_RELATIVE)
        os.makedirs(os.path.dirname(path))
        with open(path, 'w') as handle:
            handle.write(sd.dump(reg))
        quiet = contextlib.redirect_stdout(io.StringIO())
        with quiet:
            self.assertEqual(sd.main([], root=self.root), 0)
            self.assertEqual(sd.main(['--check'], root=self.root), 0)
        stale = os.path.join(self.root, sd.SPEC_RELATIVE, 'memory-model.md')
        with open(stale, 'a') as handle:
            handle.write('hand edit\n')
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            self.assertEqual(sd.main(['--check'], root=self.root), 1)
        self.assertIn('memory-model.md is stale', output.getvalue())
        reg['counts']['implemented_tested'] += 1
        with open(path, 'w') as handle:
            handle.write(sd.dump(reg))
        before = open(os.path.join(self.root, sd.SPEC_RELATIVE, 'language-reference.md')).read()
        with contextlib.redirect_stdout(output):
            self.assertEqual(sd.main([], root=self.root), 1)
        self.assertEqual(open(os.path.join(self.root, sd.SPEC_RELATIVE, 'language-reference.md')).read(), before)
        self.assertIn('counts', output.getvalue())


class ValidationTests(TempTree):
    def test_a_consistent_register_has_no_errors(self):
        rules = self.anchored([rule('SCALAR-001'), divergent('SCALAR-002'), rule('SCALAR-003', 'proposal_only')])
        self.assertEqual(self.validate(register(rules)), [])

    def test_count_id_and_status_errors(self):
        rules = self.anchored([rule('SCALAR-001'), rule('SCALAR-001'), rule('SCALAR-002', 'bogus')])
        reg = register(rules)
        reg['total_rules'] = 7
        errors = '\n'.join(self.validate(reg))
        self.assertIn('duplicate rule ids: SCALAR-001', errors)
        self.assertIn('total_rules 7 != 3 rules', errors)
        self.assertIn("SCALAR-002: unknown status 'bogus'", errors)

    def test_status_requires_its_evidence(self):
        rules = self.anchored([
            rule('SCALAR-001', evidence=[], evidence_basis='none'),
            rule('SCALAR-002', 'divergent', repro=None),
            rule('SCALAR-003', 'divergent', repro={'output': 'x'}),
            rule('SCALAR-004', 'unimplemented_claimed', resolution={'previous_status': 'divergent'})])
        errors = '\n'.join(self.validate(register(rules)))
        self.assertIn('SCALAR-001: tested without a test or command evidence', errors)
        self.assertIn('SCALAR-002: divergent without an executed repro and an owner', errors)
        self.assertIn('SCALAR-003: divergent without an executed repro and an owner', errors)
        self.assertIn('SCALAR-004: unimplemented_claimed carries a resolution', errors)

    def test_source_resolution(self):
        rules = self.anchored([rule('SCALAR-001'), rule('SCALAR-002', doc='khan/docs/spec/scalar-semantics.md:6')])
        reg = register(rules)
        self.assertEqual(self.validate(reg), [])
        # Lines added above the cited text shift it: still resolved (reported as shifted), not an error.
        self.write('khan/docs/spec/scalar-semantics.md', 'New intro line.\n\n' + '\n'.join(SPEC_LINES) + '\n')
        files = sd.Files(self.root)
        self.assertEqual(sd.source_state(rules[0], files), ('shifted', 5))
        self.assertEqual(self.validate(reg), [])
        # The cited sentence rewritten: the row no longer resolves.
        self.write('khan/docs/spec/scalar-semantics.md', '\n'.join(SPEC_LINES).replace('R001', 'R002') + '\n')
        errors = '\n'.join(self.validate(reg))
        self.assertIn('SCALAR-001: source khan/docs/spec/scalar-semantics.md:3 anchor-absent', errors)
        self.assertNotIn('SCALAR-002: source', errors)
        os.remove(os.path.join(self.root, 'khan/docs/spec/scalar-semantics.md'))
        self.assertIn('missing-file', '\n'.join(self.validate(reg)))
        self.write('khan/docs/spec/scalar-semantics.md', '\n'.join(SPEC_LINES) + '\n')
        unanchored = register([rule('SCALAR-001')])
        self.assertIn('no-anchor', '\n'.join(self.validate(unanchored)))

    def test_test_references_must_resolve(self):
        def with_ref(rid, ref):
            return rule(rid, evidence=[{'kind': 'test', 'ref': ref, 'result': 'ok'}])
        self.write('khan/src/ownership.rs', 'mod tests { fn moved_values_are_rejected_everywhere() {} }\n')
        rules = self.anchored([
            with_ref('SCALAR-001', 'khan/tests/scalar.rs:10::division_by_zero_traps'),
            with_ref('SCALAR-002', 'khan/tests/scalar.rs:10::deleted_test_name'),
            with_ref('SCALAR-003', 'khan/tests/gone.rs:3::division_by_zero_traps'),
            with_ref('SCALAR-004', 'ownership::tests::moved_values_are_rejected_everywhere'),
            with_ref('SCALAR-005', 'ownership::tests::missing_test_that_was_deleted'),
            with_ref('SCALAR-006', 'khan/tests/scalar.rs:10::module::division_by_zero_traps'),
            with_ref('SCALAR-007', 'khan/tests/scalar.rs'),
            with_ref('SCALAR-008', 'khan/tests/scalar.rs:1::a description of the checks')])
        errors = '\n'.join(self.validate(register(rules)))
        self.assertIn('SCALAR-002: evidence khan/tests/scalar.rs:10::deleted_test_name: khan/tests/scalar.rs has no deleted_test_name', errors)
        self.assertIn('SCALAR-003: evidence khan/tests/gone.rs:3::division_by_zero_traps: khan/tests/gone.rs does not exist', errors)
        self.assertIn('SCALAR-005: evidence ownership::tests::missing_test_that_was_deleted: no missing_test_that_was_deleted in the code tree', errors)
        for fine in ('SCALAR-001', 'SCALAR-004', 'SCALAR-006', 'SCALAR-007', 'SCALAR-008'):
            self.assertNotIn(f'{fine}: evidence', errors)


class RelocationTests(TempTree):
    def git(self, *args):
        subprocess.run(['git', '-C', self.root, '-c', 'user.name=t', '-c', 'user.email=t@example.invalid', *args],
                       check=True, capture_output=True)

    def test_relocation_follows_moved_lines_flags_changed_blocks_and_reports_lost_text(self):
        self.git('init', '-q')
        self.git('add', '.')
        self.git('commit', '-q', '-m', 'audited')
        rules = [rule('SCALAR-001', rule='Division by zero traps with R001.'),
                 rule('SCALAR-002', doc='khan/docs/spec/scalar-semantics.md:4', rule='Shifts mask the count.'),
                 rule('SCALAR-003', doc='khan/docs/spec/scalar-semantics.md:6', rule='Atomic cells are proposed only.'),
                 rule('SCALAR-004', doc='khan/docs/spec/scalar-semantics.md:99', rule='Division by zero traps with R001.')]
        reg = register(rules)
        reg['source_commit'] = 'HEAD'
        # Edited: a line is inserted above (everything shifts) and the shift sentence is rewritten.
        edited = list(SPEC_LINES)
        edited[3] = 'Shifts reduce the count modulo the width.'
        self.write('khan/docs/spec/scalar-semantics.md', 'Inserted line.\n\n' + '\n'.join(edited) + '\n')
        unresolved = sd.relocate(reg, sd.Files(self.root), sd.Files(self.root, rev='HEAD'))
        by_id = {r['id']: r for r in reg['rules']}
        # The reworded sentence shares SCALAR-001's paragraph: it follows the line and is flagged for re-review.
        self.assertEqual(by_id['SCALAR-001']['doc'], 'khan/docs/spec/scalar-semantics.md:5')
        self.assertEqual(by_id['SCALAR-001']['doc_resolution'], 'matched-by-text')
        self.assertTrue(by_id['SCALAR-001']['source_changed'])
        self.assertEqual(by_id['SCALAR-001']['audit_doc'], 'khan/docs/spec/scalar-semantics.md:3')
        # An untouched paragraph follows its line and is not flagged.
        self.assertEqual(by_id['SCALAR-003']['doc'], 'khan/docs/spec/scalar-semantics.md:8')
        self.assertNotIn('source_changed', by_id['SCALAR-003'])
        # An audited pointer beyond the file is matched by the paraphrase.
        self.assertEqual(by_id['SCALAR-004']['doc'], 'khan/docs/spec/scalar-semantics.md:5')
        # A rewritten sentence the paraphrase no longer matches is reported, not guessed.
        self.assertEqual(unresolved, ['SCALAR-002'])
        reg['rules'].remove(by_id['SCALAR-002'])
        self.assertEqual(self.validate(reg)[:0], [])
        self.assertNotIn('SCALAR-001: source', '\n'.join(self.validate(reg)))
        # A second run is stable.
        before = json.dumps(reg, sort_keys=True)
        sd.relocate(reg, sd.Files(self.root), sd.Files(self.root, rev='HEAD'))
        self.assertEqual(json.dumps(reg, sort_keys=True), before)

    def test_text_that_exists_nowhere_is_unresolved(self):
        self.git('init', '-q')
        self.git('add', '.')
        self.git('commit', '-q', '-m', 'audited')
        reg = register([rule('SCALAR-001')])
        reg['source_commit'] = 'HEAD'
        self.write('khan/docs/spec/scalar-semantics.md', 'Completely different text.\n')
        self.assertEqual(sd.relocate(reg, sd.Files(self.root), sd.Files(self.root, rev='HEAD')), ['SCALAR-001'])


@unittest.skipUnless(os.path.isfile(os.path.join(sd.ROOT, sd.REGISTER_RELATIVE)),
                     "needs .planning/implementation/semantics-audit.json from noxred-research/khan-internal in the workspace (see khan-internal/scripts/assemble_workspace.py)")
class RepositoryRegisterTests(unittest.TestCase):
    """The committed register, generated documents and cited sources agree."""

    @classmethod
    def setUpClass(cls):
        with open(os.path.join(sd.ROOT, sd.REGISTER_RELATIVE), encoding='utf-8') as handle:
            cls.register = json.load(handle)
        cls.files = sd.Files(sd.ROOT)

    def test_register_validates_against_the_working_tree(self):
        self.assertEqual(sd.validate(self.register, self.files), [])

    def test_generated_documents_equal_the_committed_documents_and_cover_every_rule(self):
        outputs = sd.generate(self.register)
        ids = collections.Counter()
        for name, text in outputs.items():
            with open(os.path.join(sd.ROOT, sd.SPEC_RELATIVE, name), encoding='utf-8') as handle:
                self.assertEqual(handle.read(), text, name)
            ids.update(l.split('`')[1] for l in text.splitlines() if l.startswith('| `'))
        self.assertEqual(ids, collections.Counter(r['id'] for r in self.register['rules']))

    def test_open_rows_name_an_owner_and_carry_an_executed_repro(self):
        for row in self.register['rules']:
            if row['status'] == 'divergent':
                self.assertTrue(row['owner'], row['id'])
                self.assertTrue(row['repro']['command'] and row['repro']['output'], row['id'])
            if row['status'] == 'unimplemented_claimed':
                self.assertTrue(row.get('owner'), row['id'])

    def test_refresh_pass_is_recorded_with_the_audited_and_the_refreshed_revision(self):
        refresh = self.register['refresh_pass']
        self.assertEqual(refresh['audited_commit'], self.register['source_commit'])
        self.assertRegex(refresh['refreshed_at_head'], r'^[0-9a-f]{7,40}$')
        ids = {r['id']: r for r in self.register['rules']}
        self.assertEqual(len(refresh['divergent_rechecked']), 9)
        self.assertEqual(sorted(refresh['divergent_results']), sorted(refresh['divergent_rechecked']))
        for rid in refresh['divergent_rechecked']:
            self.assertIn(rid, ids)
        # A row that is still divergent must have been rechecked in the refresh; none can appear unrecorded.
        for row in self.register['rules']:
            if row['status'] == 'divergent':
                self.assertIn(row['id'], refresh['divergent_rechecked'])
                self.assertEqual(row['refresh']['head'], refresh['refreshed_at_head'])

    def test_superseded_vm_promotion_rows_are_no_longer_claimed_without_receipts(self):
        ids = {r['id']: r for r in self.register['rules']}
        for rid in ('VMPROMO-001', 'VMPROMO-015'):
            self.assertEqual(ids[rid]['status'], 'implemented_tested', rid)
        receipts = os.path.join(sd.ROOT, 'khan/benchmarks/vm-promotion/receipts-2026-11-14')
        for name in ('report.json', 'raw-node.jsonl', 'raw-chrome.jsonl', 'protocol.json'):
            self.assertTrue(os.path.isfile(os.path.join(receipts, name)), name)


if __name__ == '__main__':
    unittest.main()
