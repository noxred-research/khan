#!/usr/bin/env python3
"""Tests for tools/gpu_sched_bench.py: protocol integrity, the quiet-host rule, verdict derivation
from raw rows, independent oracles and schedule balance. No GPU is used; rows are synthetic."""
import argparse
import contextlib
import io
import json
import random
import struct
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import benchmark  # noqa: E402
import gpu_sched_bench as bench  # noqa: E402

REPS = 30


def f32(x):
    return struct.unpack('<f', struct.pack('<f', x))[0]


def protocol(pilot_status='calibrated'):
    series = bench.series_definitions()
    for entry in series:
        if entry['kind'] == 'sensitivity':
            entry['candidate']['delay_ns'] = 3000
    cells = [(entry['case'], entry['id']) for entry in series]
    pilots = {f'{arm}|{case}': {'status': pilot_status, 'iterations': 100, 'warmup': 10}
              for arm in ('khan-baseline-8x8', 'khan-heuristic-exact', 'cublas-sgemm') for case in bench.CASES}
    return {'schema_version': 1, 'repetitions': REPS, 'schedule_seed': 7, 'series': series, 'pilots': pilots, 'correctness': {},
            'quiet_rule': bench.QUIET, 'cv_ceiling': bench.CV_CEILING, 'limitations': [], 'ratio_definition': 'baseline/candidate',
            'binaries': {}, 'schedule': bench.balanced_schedule(cells, REPS, 7)}


def host(quiet):
    return {'ok': True, 'load1': 1.0 if quiet else 14.0, 'gpu_util_percent': 0 if quiet else 40}


def rows_for(proto, *, quiet=True, wrong=None, ratio_by_scope=None, noise=0.01):
    """Synthetic raw rows: baseline per-invocation 1000 ns, candidate faster by the series ratio."""
    rng = random.Random(3)
    rows = []
    ratios = ratio_by_scope or {'internal': 2.0, 'external-library-dispatch': 0.5}
    for entry in proto['schedule']:
        spec = next(s for s in proto['series'] if s['id'] == entry['series'])
        quiet_pair = quiet
        for role in entry['order']:
            side = spec[role]
            if spec['kind'] == 'double':
                per = 1_000_000 * (2 if role == 'candidate' else 1)
                work = 100
            elif spec['kind'] == 'sensitivity':
                per = 1_000_000 + (30_000 if role == 'candidate' else 0)
                work = 100
            else:
                per = 1_000_000 if role == 'baseline' else int(1_000_000 / ratios[spec['scope']])
                work = 100
            per = int(per * (1 + rng.uniform(-noise, noise)))
            elapsed = per * work // 1000
            row = {'kind': 'measurement', 'index': 0, 'series': spec['id'], 'repetition': entry['repetition'], 'role': role,
                   'arm': side['arm'], 'transform': side['transform'], 'case': spec['case'], 'order': entry['order'], 'returncode': 0,
                   'ok': not (wrong == (spec['id'], entry['repetition'], role)), 'check': {'ok': True}, 'elapsed_ns': elapsed,
                   'iterations': work, 'work_invocations': work, 'per_invocation_ps': elapsed * 1000 // work,
                   'delay_spent_ns': int(0.03 * 1_000_000 * work / 1000 * (1 + rng.uniform(-.01, .01))) if spec['kind'] == 'sensitivity' and role == 'candidate' else 0,
                   'quiet': quiet_pair, 'host_before': host(quiet_pair), 'host_after': host(quiet_pair)}
            rows.append(row)
    return rows


def write_run(directory, proto, rows):
    digest = bench.sha256_bytes(bench.canonical(proto))
    (directory / 'protocol.json').write_text(json.dumps(proto))
    (directory / 'protocol.sha256').write_text(digest + '\n')
    with open(directory / 'raw.jsonl', 'w') as stream:
        stream.write(json.dumps({'kind': 'host', 'snapshot': host(True)}) + '\n')
        for row in rows:
            stream.write(json.dumps(row) + '\n')
    return digest


def analyze(proto, rows):
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        digest = write_run(directory, proto, rows)
        with contextlib.redirect_stdout(io.StringIO()):
            bench.analyze(argparse.Namespace(dir=str(directory), protocol_sha256=digest))
        return json.loads((directory / 'report.json').read_text())


class QuietRule(unittest.TestCase):
    def test_snapshot_quiet_requires_load_and_idle_gpu(self):
        quiet = bench.QUIET
        self.assertTrue(bench.snapshot_quiet({'ok': True, 'load1': 6.0, 'gpu_util_percent': 5}, quiet))
        self.assertFalse(bench.snapshot_quiet({'ok': True, 'load1': 6.01, 'gpu_util_percent': 0}, quiet))
        self.assertFalse(bench.snapshot_quiet({'ok': True, 'load1': 0.0, 'gpu_util_percent': 6}, quiet))
        self.assertFalse(bench.snapshot_quiet({'ok': False, 'load1': 0.0}, quiet))


class Verdicts(unittest.TestCase):
    def test_quiet_stable_run_is_measured_and_thresholds_follow_the_interval(self):
        proto = protocol()
        report = analyze(proto, rows_for(proto))
        self.assertTrue(report['environment']['quiet'] and report['environment']['controls_valid'])
        for series in report['series'].values():
            self.assertEqual(series['state'], 'measured', series['id'])
        internal = report['series']['khan-heuristic-vs-khan-baseline@sq1024']
        self.assertAlmostEqual(internal['ratio']['efficiency'], 2.0, delta=0.05)
        self.assertNotIn('threshold', internal)
        external = report['series']['khan-heuristic-vs-cublas-sgemm@sq1024']
        self.assertAlmostEqual(external['ratio']['efficiency'], 0.5, delta=0.02)
        self.assertEqual(external['threshold']['verdict'], 'failed')
        better = analyze(proto, rows_for(proto, ratio_by_scope={'internal': 2.0, 'external-library-dispatch': 0.95}))
        self.assertEqual(better['series']['khan-heuristic-vs-cublas-sgemm@sq1024']['threshold']['verdict'], 'met')

    def test_one_non_quiet_pair_makes_every_comparison_unmeasured_but_keeps_the_observation(self):
        proto = protocol()
        report = analyze(proto, rows_for(proto, quiet=False))
        self.assertFalse(report['environment']['quiet'])
        for series in report['series'].values():
            if series['kind'] == 'comparison':
                self.assertEqual(series['state'], 'unmeasured')
                self.assertIn('not quiet', series['reason'])
                self.assertIn('no performance claim', series['reason'])
                self.assertIn('ratio', series)
                if series.get('threshold'):
                    self.assertEqual(series['threshold']['verdict'], 'unmeasured')

    def test_an_incorrect_output_fails_the_series_instead_of_timing_it(self):
        proto = protocol()
        sid = 'khan-heuristic-vs-khan-baseline@ragged1000'
        report = analyze(proto, rows_for(proto, wrong=(sid, 4, 'candidate')))
        self.assertEqual(report['series'][sid]['state'], 'failed')
        self.assertEqual(report['series'][sid]['failures'][0]['repetition'], 4)
        self.assertNotIn('ratio', report['series'][sid])

    def test_unvalidated_arms_stay_in_the_denominator_as_unmeasured(self):
        proto = protocol(pilot_status='incorrect')
        report = analyze(proto, [])
        for series in report['series'].values():
            self.assertEqual(series['state'], 'unmeasured')
            self.assertEqual(series['support'][0]['class'], 'incorrect')

    def test_a_failing_control_blocks_every_comparison(self):
        proto = protocol()
        rows = rows_for(proto)
        for row in rows:
            if row['series'] == 'control-double' and row['role'] == 'candidate':
                row['elapsed_ns'] = row['elapsed_ns'] // 2  # the 2x canary no longer shows
                row['per_invocation_ps'] = row['elapsed_ns'] * 1000 // row['work_invocations']
        report = analyze(proto, rows)
        self.assertFalse(report['environment']['controls_valid'])
        self.assertEqual(report['series']['khan-heuristic-vs-khan-baseline@sq1024']['state'], 'unmeasured')

    def test_a_missing_repetition_is_an_incomplete_denominator(self):
        proto = protocol()
        rows = [r for r in rows_for(proto) if not (r['series'] == 'khan-heuristic-vs-khan-baseline@sq1024' and r['repetition'] == 3)]
        report = analyze(proto, rows)
        self.assertEqual(report['series']['khan-heuristic-vs-khan-baseline@sq1024']['state'], 'unmeasured')
        self.assertEqual(report['series']['khan-heuristic-vs-khan-baseline@sq1024']['missing_repetitions'], [3])

    def test_variance_above_the_ceiling_is_unmeasured(self):
        proto = protocol()
        report = analyze(proto, rows_for(proto, noise=0.5))
        self.assertTrue(any(s.get('state_inputs', {}).get('stable') is False for s in report['series'].values()))
        for series in report['series'].values():
            if series.get('state_inputs', {}).get('stable') is False:
                self.assertNotEqual(series['state'], 'measured')


class Integrity(unittest.TestCase):
    def test_protocol_digest_must_match_before_anything_runs(self):
        proto = protocol()
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            digest = write_run(directory, proto, [])
            self.assertEqual(bench.load_protocol(directory, digest)['repetitions'], REPS)
            with self.assertRaises(SystemExit):
                bench.load_protocol(directory, '0' * 64)
            proto['repetitions'] = 31
            (directory / 'protocol.json').write_text(json.dumps(proto))
            with self.assertRaises(SystemExit):
                bench.load_protocol(directory, digest)

    def test_schedule_is_balanced_pairs_per_series(self):
        proto = protocol()
        by_series = {}
        for entry in proto['schedule']:
            by_series.setdefault(entry['series'], []).append(tuple(entry['order']))
        self.assertEqual(len(by_series), len(proto['series']))
        for orders in by_series.values():
            self.assertEqual(len(orders), REPS)
            self.assertEqual(orders.count(('baseline', 'candidate')), REPS // 2)
        self.assertNotEqual([e['series'] for e in proto['schedule']], sorted(e['series'] for e in proto['schedule']))

    def test_series_cover_three_cases_two_pairs_and_both_controls(self):
        series = bench.series_definitions()
        self.assertEqual(len(series), 2 * len(bench.CASES) + 2)
        self.assertEqual({s['kind'] for s in series}, {'comparison', 'double', 'sensitivity'})
        external = [s for s in series if s['scope'] == 'external-library-dispatch']
        self.assertTrue(all(s['threshold']['id'] == 'PERF-GPU-SPEC' and s['threshold']['status'] == 'proposed-not-approved' for s in external))
        self.assertTrue(all(s['threshold'] is None for s in series if s['scope'] == 'internal'))


class Oracles(unittest.TestCase):
    def test_sequential_f32_oracle_matches_scalar_float32_arithmetic(self):
        import numpy as np
        rng = np.random.default_rng(5)
        a = rng.uniform(-1, 1, (1, 3, 7)).astype(np.float32)
        b = rng.uniform(-1, 1, (1, 7, 2)).astype(np.float32)
        got = bench.sequential_f32_oracle(a, b)
        for i in range(3):
            for j in range(2):
                acc = f32(0.0)
                for k in range(7):
                    acc = f32(acc + f32(float(a[0, i, k]) * float(b[0, k, j])))
                self.assertEqual(struct.pack('<f', acc), got[0, i, j].tobytes())

    def test_tolerance_accepts_reordered_sums_and_rejects_wrong_values(self):
        import numpy as np
        rng = np.random.default_rng(6)
        a = rng.uniform(-1, 1, (1, 16, 64)).astype(np.float32)
        b = rng.uniform(-1, 1, (1, 64, 16)).astype(np.float32)
        reference = bench.f64_reference(a, b)
        self.assertTrue(bench.within_tolerance(bench.sequential_f32_oracle(a, b), reference, 64)[0])
        wrong = bench.sequential_f32_oracle(a, b).copy()
        wrong[0, 0, 0] += 0.01
        self.assertFalse(bench.within_tolerance(wrong, reference, 64)[0])

    def test_operands_are_deterministic_per_seed_and_case(self):
        import numpy as np
        first = bench.operands('sq1024', 1)
        second = bench.operands('sq1024', 1)
        other = bench.operands('ragged1000', 1)
        self.assertTrue(np.array_equal(first[0], second[0]))
        self.assertNotEqual(first[0].shape, other[0].shape)
        self.assertFalse(np.array_equal(first[0], bench.operands('sq1024', 2)[0]))


if __name__ == '__main__':
    unittest.main()
