"""Tests for the P012-T06 promotion protocol, admission and scorecard rules."""
import copy
import json
import math
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import benchmark
import vm_promotion as vp

REPS = 30
RECEIPTS = Path(__file__).resolve().parents[1] / 'benchmarks/vm-promotion/receipts-2026-11-14'


def protocol_environment(name='chrome', seed=7):
    return vp.build_environment(name, REPS, seed, {'warmups': 1, 'cv_ceiling': .2, 'minimum_timer_multiples': 100, 'minimum_region_floor_ns': 100_000_000,
                                                    'pilots_per_batch': 3, 'maximum_batch': 65536, 'region_timeout_seconds': 120, 'repetitions': REPS})


def protocol(seed=7):
    return {'kind': 'khan-vm-promotion-preregistration', 'schema_version': vp.SCHEMA_VERSION, 'schedule_algorithm': vp.SCHEDULE_ALGORITHM,
            'qualification': False, 'publication_authorized': False,
            'corpus': {'workloads': [{'id': w, 'n': n, 'expected': vp.independent_oracle(w, n)} for w, n in (('square-sum', 1000), ('gcd-sum', 1000), ('triangular-sum', 500))]},
            'environments': {'chrome': protocol_environment('chrome', seed)}}


def synthetic_rows(proto, *, controls_ok=True, noise=0.01, wrong=None, unsupported=(), skip=None):
    """Rows shaped like the in-engine runner's output; durations come from fixed per-arm costs."""
    env = proto['environments']['chrome']
    cost = {'compiled-wasm': 1_000_000, 'cpu-vm': 8_000_000, 'compiled-wgsl': 4_000_000, 'gpu-vm-switch': 20_000_000, 'gpu-vm-select': 22_000_000}
    rows = [{'kind': 'probe', 'timer': {'effective_resolution_ns': 100000}, 'webgpu': {'available': True}}]
    batches = {}
    for arm in vp.ARMS:
        for workload in vp.WORKLOADS:
            if (arm, workload) in unsupported:
                rows.append({'kind': 'binding', 'arm': arm, 'workload': workload, 'supported': False, 'reason': 'fixture says unsupported'}); continue
            rows.append({'kind': 'binding', 'arm': arm, 'workload': workload, 'supported': True})
            batches[(arm, workload)] = 100
            rows.append({'kind': 'pilot', 'arm': arm, 'workload': workload, 'status': 'calibrated', 'batch': 100, 'median_region_ns': cost[arm] * 100, 'attempts': []})
    for entry in env['schedule']:
        series = next(s for s in env['series'] if s['id'] == entry['series'])
        for role in entry['order']:
            variant = series[role]
            if (variant['arm'], series['workload']) in unsupported:
                continue
            if skip == (entry['series'], entry['repetition']):
                continue
            base_cost = cost[variant['arm']]
            factor = 2 if variant['transform'] == 'double' else 1
            wiggle = 1 + noise * (((entry['repetition'] * 7919 + len(entry['series'])) % 11) - 5) / 5
            elapsed = int(base_cost * 100 * factor * wiggle)
            delay = 0
            if variant['transform'] == 'delay':
                delay = int(0.03 * cost['compiled-wasm'] * 100) if controls_ok else 0
                elapsed += delay if controls_ok else 0
            row = {'kind': 'measurement', 'series': series['id'], 'workload': series['workload'], 'repetition': entry['repetition'], 'role': role,
                   'arm': variant['arm'], 'transform': variant['transform'], 'ok': True, 'elapsed_ns': elapsed, 'batch': 100,
                   'phases': {'execute_ns': elapsed}, 'work': {'elements': 100 * (2 if factor == 2 else 1) * next(w['n'] for w in proto['corpus']['workloads'] if w['id'] == series['workload'])},
                   'injected_delay_ns': delay}
            if variant['transform'] == 'double' and not controls_ok:
                row['elapsed_ns'] = int(base_cost * 100 * wiggle)
            if wrong == (entry['series'], entry['repetition'], role):
                row = {'kind': 'measurement', 'series': series['id'], 'workload': series['workload'], 'repetition': entry['repetition'], 'role': role,
                       'arm': variant['arm'], 'transform': variant['transform'], 'ok': False, 'failure': 'wrong result 1; expected 2', 'batch': 100}
            rows.append(row)
    return rows


class ScheduleTests(unittest.TestCase):
    def test_schedule_is_benchmark_py_balanced_pair_shuffle_v2(self):
        cases, names = ['a', 'b'], ['s1', 's2', 's3']
        # The series are passed explicitly: statistical_schedule binds its STAT_SERIES default at definition
        # time, so patching the module attribute (as an earlier version of this test did) selects nothing.
        reference = benchmark.statistical_schedule(cases, REPS, 11, series=tuple(names))
        ours = vp.balanced_schedule([(c, s) for c in cases for s in names], REPS, 11)
        # Same generator draws, so the block order and arm orders are identical.
        self.assertEqual([(e['case_id'], e['series'], e['repetition'], e['order']) for e in reference],
                         [(e['workload'], e['series'], e['repetition'], e['order']) for e in ours])

    def test_retained_preregistered_schedules_are_reproduced_by_the_current_generator(self):
        retained = json.loads((RECEIPTS / 'protocol.json').read_text())
        for name, environment in retained['environments'].items():
            regenerated = vp.balanced_schedule([(s['workload'], s['id']) for s in environment['series']],
                                               environment['repetitions'], environment['schedule_seed'])
            self.assertEqual(regenerated, environment['schedule'], name)
            startup = environment['startup']
            self.assertEqual(vp.startup_schedule(startup['repetitions'], startup['seed']), startup['schedule'], name)

    def test_retained_receipts_reanalyze_to_the_retained_report_byte_for_byte(self):
        # analyze never re-checks harness digests, so later edits to benchmark.py or the runtime cannot
        # change the historical result; this pins that property against the retained raw files.
        protocol_digest = (RECEIPTS / 'protocol.sha256').read_text().split()[0]
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp) / 'report.json'
            done = subprocess.run([sys.executable, str(Path(vp.__file__)), 'analyze', '--protocol', str(RECEIPTS / 'protocol.json'),
                                   '--protocol-sha256', protocol_digest, '--raw', f'node={RECEIPTS / "raw-node.jsonl"}',
                                   f'chrome={RECEIPTS / "raw-chrome.jsonl"}', '--output', str(output)],
                                  capture_output=True, text=True)
            self.assertEqual(done.returncode, 0, done.stderr)
            self.assertEqual(output.read_bytes(), (RECEIPTS / 'report.json').read_bytes())

    def test_ab_and_ba_counts_are_balanced_per_series(self):
        for repetitions in (30, 31):
            schedule = vp.balanced_schedule([('w', 's')], repetitions, 3)
            first = sum(e['order'][0] == 'baseline' for e in schedule)
            self.assertLessEqual(abs(first - (repetitions - first)), repetitions % 2)
            self.assertEqual(sorted(e['repetition'] for e in schedule), list(range(repetitions)))

    def test_schedule_rejects_fewer_than_thirty_repetitions(self):
        with self.assertRaises(ValueError):
            vp.balanced_schedule([('w', 's')], 29, 1)

    def test_series_cover_every_pair_and_both_controls_with_unique_ids(self):
        series = vp.comparison_series() + vp.control_series()
        self.assertEqual(len(series), 20)
        self.assertEqual(len({s['id'] for s in series}), 20)
        for s in series:
            for role in ('baseline', 'candidate'):
                self.assertIn(s[role]['arm'], vp.ARMS)
        both_forms = {s['id'] for s in series if s['id'].startswith('gpu-vm-select-vs-gpu-vm-switch@')}
        self.assertEqual(both_forms, {f'gpu-vm-select-vs-gpu-vm-switch@{w}' for w in vp.WORKLOADS})
        self.assertEqual({s['kind'] for s in series}, {'comparison', 'double', 'sensitivity'})

    def test_startup_schedule_covers_every_arm_workload_repetition_once(self):
        entries = vp.startup_schedule(REPS, 5)
        self.assertEqual(len(entries), len(vp.ARMS) * len(vp.WORKLOADS) * REPS)
        self.assertEqual(len({(e['arm'], e['workload'], e['repetition']) for e in entries}), len(entries))


class OracleTests(unittest.TestCase):
    def test_independent_oracles_match_closed_forms_and_the_scalar_corpus(self):
        n = 1000
        self.assertEqual(vp.independent_oracle('square-sum', n), n * (n + 1) * (2 * n + 1) // 6)
        self.assertEqual(vp.independent_oracle('gcd-sum', n), 3816)  # khan/benchmarks/corpus.json gcd-sum-1000
        self.assertEqual(vp.independent_oracle('triangular-sum', 500), 500 * 501 * 502 // 6)
        for workload, size in (('square-sum', 1000), ('gcd-sum', 1000), ('triangular-sum', 500)):
            self.assertLess(vp.independent_oracle(workload, size), 2 ** 31)


class ProtocolTests(unittest.TestCase):
    def full(self):
        return {**protocol(), 'environments': {name: protocol_environment(name, 7 + i) for i, name in enumerate(('node', 'chrome'))}}

    def test_valid_protocol_passes_and_tampering_is_rejected(self):
        proto = self.full()
        vp.validate_protocol(proto)
        tampered = copy.deepcopy(proto)
        tampered['environments']['node']['schedule'][0]['order'].reverse()
        with self.assertRaises(ValueError):
            vp.validate_protocol(tampered)
        for field in ('qualification', 'publication_authorized'):
            changed = copy.deepcopy(proto); changed[field] = True
            with self.assertRaises(ValueError):
                vp.validate_protocol(changed)

    def test_load_protocol_requires_the_recorded_digest(self):
        proto = self.full()
        data = json.dumps(proto, indent=1, sort_keys=True).encode() + b'\n'
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'p.json'
            path.write_bytes(data)
            self.assertEqual(vp.load_protocol(path, vp.sha256_bytes(data))['kind'], 'khan-vm-promotion-preregistration')
            with self.assertRaises(ValueError):
                vp.load_protocol(path, '0' * 64)


class AnalysisTests(unittest.TestCase):
    def analyze(self, **kwargs):
        proto = protocol()
        return vp.analyze_environment('chrome', proto, synthetic_rows(proto, **kwargs))

    def test_complete_stable_series_are_measured_with_ratio_and_raw_digest(self):
        result = self.analyze()
        series = result['series']['cpu-vm-vs-compiled-wasm@gcd-sum']
        self.assertEqual(series['state'], 'measured')
        self.assertTrue(result['controls_valid'])
        self.assertAlmostEqual(series['ratio']['efficiency'], 1 / 8, delta=.02)
        self.assertLess(series['ratio']['interval95'][1], 1)
        self.assertEqual(len(series['raw_samples_sha256']), 64)
        work = series['completed_work']['candidate']
        self.assertTrue(work['completed_equals_requested'])

    def test_unsupported_arms_stay_visible_and_are_never_scored(self):
        unsupported = {('compiled-wgsl', 'gcd-sum'), ('compiled-wgsl', 'triangular-sum')}
        result = self.analyze(unsupported=unsupported)
        series = result['series']['gpu-vm-switch-vs-compiled-wgsl@gcd-sum']
        self.assertEqual(series['state'], 'unmeasured')
        self.assertEqual(series['support'][0]['class'], 'unsupported')
        self.assertNotIn('ratio', series)
        self.assertEqual(result['support_matrix']['compiled-wgsl|gcd-sum']['supported'], False)

    def test_a_wrong_result_fails_the_series_and_leaves_others_alone(self):
        result = self.analyze(wrong=('cpu-vm-vs-compiled-wasm@square-sum', 3, 'candidate'))
        self.assertEqual(result['series']['cpu-vm-vs-compiled-wasm@square-sum']['state'], 'failed')
        self.assertEqual(result['series']['cpu-vm-vs-compiled-wasm@gcd-sum']['state'], 'measured')

    def test_an_incomplete_denominator_is_unmeasured_not_shrunk(self):
        result = self.analyze(skip=('cpu-vm-vs-compiled-wasm@gcd-sum', 4))
        series = result['series']['cpu-vm-vs-compiled-wasm@gcd-sum']
        self.assertEqual(series['state'], 'unmeasured')
        self.assertEqual(series['missing_repetitions'], [4])

    def test_variance_ceiling_blocks_admission(self):
        result = self.analyze(noise=0.9)
        series = result['series']['cpu-vm-vs-compiled-wasm@gcd-sum']
        self.assertEqual(series['state'], 'unmeasured')
        self.assertIn('variance ceiling', series['reason'])

    def test_failed_controls_invalidate_every_comparison_but_keep_the_numbers(self):
        result = self.analyze(controls_ok=False)
        self.assertFalse(result['controls_valid'])
        series = result['series']['cpu-vm-vs-compiled-wasm@gcd-sum']
        self.assertEqual(series['state'], 'unmeasured')
        self.assertEqual(series['state_before_controls'], 'measured')
        self.assertIn('ratio', series)

    def test_scorecard_lint_rejects_measured_rows_without_raw_digest(self):
        result = self.analyze()
        rows = vp.scorecard({'chrome': {**result}})
        vp.lint_scorecard(rows)
        broken = copy.deepcopy(rows)
        next(r for r in broken if r['state'] == 'measured')['raw_samples_sha256'] = None
        with self.assertRaises(ValueError):
            vp.lint_scorecard(broken)
        with self.assertRaises(ValueError):
            vp.lint_scorecard([{**rows[0], 'state': 'won'}])
        self.assertTrue(all(r['support_maturity'] == 'experimental' for r in rows))


class SourceRepinTests(unittest.TestCase):
    retained = json.loads((RECEIPTS / 'protocol.json').read_text())
    # Only the generator is in scope: the other harness files were edited after the run and analyze never re-checks them.
    protocol = {**retained, 'harness': {'corpus_generator': retained['harness']['corpus_generator']}}
    artifacts = RECEIPTS / 'artifacts'

    def test_retained_inputs_verify_with_the_documented_repin(self):
        vp.verify_inputs(self.protocol, self.artifacts)
        repins = vp.documented_repins()
        self.assertEqual([path for path, _ in repins], ['khan/vm/examples/promotion_corpus.rs'])
        entry = self.protocol['harness']['corpus_generator']
        self.assertNotEqual(vp.sha256_path(vp.ROOT / entry['path']), entry['sha256'])

    def test_without_the_repin_or_with_a_different_digest_the_change_is_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            document = json.loads(vp.SOURCE_REPINS.read_text())
            for label, mutate in (('absent', None), ('other-current', lambda d: d['repins'][0].__setitem__('current_sha256', '0' * 64)),
                                  ('other-preregistered', lambda d: d['repins'][0].__setitem__('preregistered_sha256', '1' * 64))):
                path = Path(directory) / label
                if mutate:
                    mutate(document)
                    path.write_text(json.dumps(document))
                    document = json.loads(vp.SOURCE_REPINS.read_text())
                with self.assertRaisesRegex(ValueError, 'changed after preregistration', msg=label):
                    vp.verify_inputs(self.protocol, self.artifacts, path)



class RawReaderTests(unittest.TestCase):
    def test_noncontiguous_sequence_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'raw.jsonl'
            path.write_text('{"sequence":0,"kind":"probe"}\n{"sequence":2,"kind":"done"}\n')
            with self.assertRaises(ValueError):
                vp.read_rows(path)


@unittest.skipUnless(os.environ.get('KHAN_VM_PROMOTION_ARTIFACTS'), 'set KHAN_VM_PROMOTION_ARTIFACTS to a prepared artifact directory to run the Node integration check')
class NodeIntegrationTests(unittest.TestCase):
    def test_node_environment_executes_real_artifacts_and_records_missing_webgpu(self):
        artifacts = Path(os.environ['KHAN_VM_PROMOTION_ARTIFACTS'])
        corpus = json.loads((artifacts / 'promotion-corpus.json').read_text())
        for workload in corpus['workloads']:
            self.assertEqual(workload['expected'], vp.independent_oracle(workload['id'], workload['n']))
        proto = protocol_environment('node')
        proto['schedule'] = proto['schedule'][:20]
        proto['startup']['schedule'] = proto['startup']['schedule'][:20]
        proto['minimum_region_floor_ns'] = 2_000_000
        proto['max_collection_seconds'] = 120
        with tempfile.TemporaryDirectory() as directory:
            protocol_path = Path(directory) / 'p.json'
            protocol_path.write_text(json.dumps({'environments': {'node': proto}}))
            out = Path(directory) / 'raw.jsonl'
            node = os.environ.get('KHAN_NODE', 'node')
            subprocess.run([node, str(vp.WEB / 'promotion-node.mjs'), str(artifacts), str(protocol_path), str(out)], check=True, capture_output=True, timeout=300)
            rows = [json.loads(line) for line in out.read_text().splitlines()]
        bindings = {(r['arm'], r['workload']): r for r in rows if r['kind'] == 'binding'}
        self.assertTrue(bindings[('compiled-wasm', 'gcd-sum')]['supported'])
        self.assertTrue(bindings[('cpu-vm', 'triangular-sum')]['supported'])
        self.assertFalse(bindings[('gpu-vm-switch', 'square-sum')]['supported'])
        self.assertIn('navigator.gpu is undefined', bindings[('gpu-vm-switch', 'square-sum')]['reason'])
        self.assertIn('E0503', bindings[('compiled-wgsl', 'gcd-sum')]['reason'])
        self.assertTrue(all(r['ok'] for r in rows if r['kind'] == 'measurement' and r['arm'] in ('compiled-wasm', 'cpu-vm')))


if __name__ == '__main__':
    unittest.main()
