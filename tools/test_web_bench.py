"""Tests for the P013-T04 web benchmark protocol, oracles, admission and scorecard rules."""
import copy
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

import vm_promotion as vp
import web_bench as wb

REPS = 30
PARAMS = {'warmups': 1, 'cv_ceiling': .75, 'minimum_timer_multiples': 100, 'minimum_region_floor_ns': 100_000_000, 'pilots_per_batch': 3, 'maximum_batch': 1 << 23,
          'region_timeout_seconds': 120, 'startup_cpu_repetitions': 5, 'startup_gpu_repetitions': 3, 'scale_repetitions': 4}


def env(name='chrome', seed=3):
    return wb.build_environment(name, REPS, seed, PARAMS)


def protocol():
    oracle = wb.build_oracle()['workloads'] if os.environ.get('KHAN_WEB_BENCH_FULL_ORACLE') else None
    workloads = {w: {'n': n} for w, n in wb.CPU_WORKLOADS.items()}
    workloads.update({f'{k}@{n}': {'n': n} for k in wb.GPU_KERNELS for n in wb.GPU_SIZES})
    return {'kind': 'khan-web-bench-preregistration', 'schema_version': wb.SCHEMA_VERSION, 'schedule_algorithm': wb.SCHEDULE_ALGORITHM, 'qualification': False,
            'publication_authorized': False, 'oracle_workloads': oracle or workloads, 'environments': {'chrome': env('chrome'), 'node': env('node', 4)}}


COST = {'khan': 1000, 'khan-wasm-opt': 900, 'rust-wrapping': 800, 'rust-checked': 1100, 'c-emscripten': 800, 'assemblyscript': 1200,
        'hand-raw': 5000, 'khan-raw': 5200, 'khan-runtime': 9000}


def rows_for(proto, name='chrome', *, controls_ok=True, noise=0.02, wrong=None, unsupported=(), skip=None, sens_ok=False):
    e = proto['environments'][name]
    rows = [{'kind': 'probe', 'timer': {'effective_resolution_ns': 100000}, 'webgpu': {'available': name == 'chrome'}}]
    for arm in wb.CPU_ARMS + wb.GPU_ARMS:
        for workload in proto['oracle_workloads']:
            gpu = '@' in workload
            if gpu != (arm in wb.GPU_ARMS) or (gpu and name != 'chrome'):
                continue
            if (arm, workload) in unsupported:
                rows.append({'kind': 'binding', 'arm': arm, 'workload': workload, 'supported': False, 'reason': 'fixture unsupported'}); continue
            rows.append({'kind': 'binding', 'arm': arm, 'workload': workload, 'supported': True})
            rows.append({'kind': 'pilot', 'arm': arm, 'workload': workload, 'status': 'calibrated', 'batch': 100, 'median_region_ns': COST[arm] * 100})
    for entry in e['schedule']:
        series = next(s for s in e['series'] if s['id'] == entry['series'])
        n = proto['oracle_workloads'][series['workload']]['n']
        for role in entry['order']:
            v = series[role]
            if (v['arm'], series['workload']) in unsupported or skip == (entry['series'], entry['repetition']):
                continue
            factor = 2 if v['transform'] == 'double' and controls_ok else 1
            wiggle = 1 + noise * (((entry['repetition'] * 7919 + len(entry['series'])) % 11) - 5) / 5
            elapsed = int(COST[v['arm']] * 100 * factor * wiggle)
            delay = 0
            if v['transform'] == 'delay':
                delay = int(0.03 * COST[v['arm']] * 100)
                elapsed += delay if sens_ok else 0
            row = {'kind': 'measurement', 'series': series['id'], 'workload': series['workload'], 'repetition': entry['repetition'], 'role': role, 'arm': v['arm'],
                   'transform': v['transform'], 'ok': True, 'elapsed_ns': elapsed, 'batch': 100, 'phases': {'execute_ns': elapsed},
                   'work': {'outer_iterations' if series['domain'] == 'cpu' else 'elements': 100 * (2 if v['transform'] == 'double' else 1) * n}, 'injected_delay_ns': delay}
            if wrong == (entry['series'], entry['repetition'], role):
                row = {'kind': 'measurement', 'series': series['id'], 'workload': series['workload'], 'repetition': entry['repetition'], 'role': role, 'arm': v['arm'],
                       'transform': v['transform'], 'ok': False, 'failure': 'wrong result 1; expected 2', 'batch': 100}
            rows.append(row)
    return rows


class OracleTests(unittest.TestCase):
    def test_cpu_oracles_match_closed_forms_and_fit_i32(self):
        n = 1000
        self.assertEqual(wb.cpu_oracle('square-sum', n), n * (n + 1) * (2 * n + 1) // 6)
        self.assertEqual(wb.cpu_oracle('gcd-sum', n), 3816)            # khan/benchmarks/corpus.json gcd-sum-1000
        self.assertEqual(wb.cpu_oracle('collatz-sum', 10), 67)         # steps 0,1,7,2,5,8,16,3,19,6
        for workload, size in wb.CPU_WORKLOADS.items():
            self.assertLess(wb.cpu_oracle(workload, size), 2 ** 31)

    def test_gpu_formulas_are_integer_exact_and_checksums_are_order_sensitive(self):
        self.assertEqual(wb.gpu_output_words('vector-add-u32', 3), [(0 + 4294967295) % 2 ** 32, (2654435761 + 4294967294) % 2 ** 32, ((2 * 2654435761) % 2 ** 32 + 4294967293) % 2 ** 32])
        saxpy = wb.gpu_output_words('saxpy-relu-f32', 4)
        self.assertEqual(saxpy, wb.f32_bits([0.0, 0.0, 0.0, 0.0]))     # 3*x + (i%613 - 300) is negative for tiny i -> relu 0
        self.assertEqual(wb.f32_bits([1.0]), [0x3f800000])
        self.assertNotEqual(wb.checksum_words([1, 2]), wb.checksum_words([2, 1]))

    def test_oracle_rejects_an_overflowing_workload(self):
        with self.assertRaises(ValueError):
            saved = dict(wb.CPU_WORKLOADS); wb.CPU_WORKLOADS['square-sum'] = 30000
            try:
                wb.build_oracle()
            finally:
                wb.CPU_WORKLOADS.clear(); wb.CPU_WORKLOADS.update(saved)

    def test_node_js_inputs_match_python_formulas(self):
        script = """import {makeInputs} from './khan/benchmarks/web/runner.mjs';
const out = {};
for (const [k, n] of [['vector-add-f32', 3000], ['vector-add-u32', 3000], ['saxpy-relu-f32', 3000]]) {
  const {inputs} = makeInputs(k, n);
  out[k] = [Array.from(inputs[0].slice(0, 5)), Array.from(inputs[1].slice(2995)), Array.from(inputs[0].slice(2995, 3000))];
}
console.log(JSON.stringify(out));"""
        result = subprocess.run(['node', '--input-type=module', '-e', script], cwd=wb.ROOT, capture_output=True, text=True, timeout=120)
        self.assertEqual(result.returncode, 0, result.stderr)
        got = json.loads(result.stdout)
        self.assertEqual(got['vector-add-f32'][0], [float(i % 1021) for i in range(5)])
        self.assertEqual(got['vector-add-f32'][1], [float((i * 7) % 509) for i in range(2995, 3000)])
        self.assertEqual(got['vector-add-u32'][0], [(i * 2654435761) % 2 ** 32 for i in range(5)])
        self.assertEqual(got['vector-add-u32'][1], [(4294967295 - i) % 2 ** 32 for i in range(2995, 3000)])
        self.assertEqual(got['saxpy-relu-f32'][1], [float((i % 613) - 300) for i in range(2995, 3000)])


class ProtocolTests(unittest.TestCase):
    def test_schedule_validates_and_tampering_is_rejected(self):
        proto = protocol(); wb.validate_protocol(proto)
        bad = copy.deepcopy(proto); bad['environments']['node']['schedule'][0]['order'].reverse()
        with self.assertRaises(ValueError):
            wb.validate_protocol(bad)
        for field in ('qualification', 'publication_authorized'):
            changed = copy.deepcopy(proto); changed[field] = True
            with self.assertRaises(ValueError):
                wb.validate_protocol(changed)

    def test_series_cover_every_rival_workload_and_gpu_decomposition(self):
        ids = {s['id'] for s in env('chrome')['series']}
        for rival in wb.CPU_RIVALS:
            for workload in wb.CPU_WORKLOADS:
                self.assertIn(f'khan-vs-{rival}@{workload}', ids)
        for kernel in wb.GPU_KERNELS:
            for n in wb.GPU_SIZES:
                self.assertIn(f'khan-raw-vs-hand-raw@{kernel}@{n}', ids)
                self.assertIn(f'khan-runtime-vs-khan-raw@{kernel}@{n}', ids)
        node_ids = {s['id'] for s in env('node')['series']}
        self.assertFalse(any('gpu' in s for s in node_ids) or any('@vector' in s for s in node_ids))
        self.assertEqual(len(env('chrome')['series']), 15 + 12 + 4)
        self.assertEqual(len(env('node')['series']), 15 + 2)

    def test_balanced_ab_ba_counts_and_gpu_controls_present(self):
        e = env('chrome')
        for sid in {s['id'] for s in e['series']}:
            entries = [x for x in e['schedule'] if x['series'] == sid]
            first = sum(x['order'][0] == 'baseline' for x in entries)
            self.assertLessEqual(abs(first - (len(entries) - first)), REPS % 2)
        self.assertTrue({'control-double-gpu', 'control-sensitivity-gpu'} <= {s['id'] for s in e['series']})

    def test_load_protocol_requires_the_recorded_digest(self):
        data = json.dumps(protocol(), indent=1, sort_keys=True).encode() + b'\n'
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / 'p.json'; path.write_bytes(data)
            self.assertEqual(wb.load_protocol(path, vp.sha256_bytes(data))['task' if False else 'kind'], 'khan-web-bench-preregistration')
            with self.assertRaises(ValueError):
                wb.load_protocol(path, '0' * 64)


class AnalysisTests(unittest.TestCase):
    def analyze(self, name='chrome', **kwargs):
        proto = protocol()
        return wb.analyze_environment(name, proto, rows_for(proto, name, **kwargs))

    def test_stable_complete_series_are_measured_with_verdict_ratio_and_digest(self):
        result = self.analyze()
        s = result['series']['khan-vs-rust-wrapping@gcd-sum']
        self.assertEqual(s['state'], 'measured'); self.assertEqual(s['verdict'], 'candidate_slower')
        self.assertAlmostEqual(s['ratio']['efficiency'], 0.8, delta=.05)
        self.assertEqual(len(s['raw_samples_sha256']), 64)
        self.assertTrue(s['completed_work']['candidate']['completed_equals_requested'])
        self.assertEqual(s['completed_work']['candidate']['numerator_kind'], 'algorithm outer-loop iterations')
        g = result['series']['khan-runtime-vs-khan-raw@vector-add-f32@65536']
        self.assertEqual(g['completed_work']['baseline']['numerator_kind'], 'array elements processed')

    def test_unsupported_arm_is_never_scored(self):
        result = self.analyze(unsupported={('assemblyscript', 'collatz-sum')})
        s = result['series']['khan-vs-assemblyscript@collatz-sum']
        self.assertEqual(s['state'], 'unmeasured'); self.assertNotIn('ratio', s); self.assertIsNone(s.get('verdict'))

    def test_wrong_result_fails_only_its_series(self):
        result = self.analyze(wrong=('khan-vs-c-emscripten@gcd-sum', 2, 'candidate'))
        self.assertEqual(result['series']['khan-vs-c-emscripten@gcd-sum']['state'], 'failed')
        self.assertEqual(result['series']['khan-vs-rust-checked@gcd-sum']['state'], 'measured')

    def test_missing_repetition_is_unmeasured_not_shrunk(self):
        result = self.analyze(skip=('khan-vs-c-emscripten@gcd-sum', 5))
        s = result['series']['khan-vs-c-emscripten@gcd-sum']
        self.assertEqual((s['state'], s['missing_repetitions']), ('unmeasured', [5]))

    def test_variance_ceiling_blocks_admission(self):
        proto = protocol(); proto['environments']['chrome']['cv_ceiling'] = 0.01
        s = wb.analyze_environment('chrome', proto, rows_for(proto, noise=0.5))['series']['khan-vs-rust-wrapping@gcd-sum']
        self.assertEqual(s['state'], 'unmeasured'); self.assertIn('variance ceiling', s['reason'])

    def test_nonpositive_durations_fail_the_series_instead_of_crashing(self):
        proto = protocol(); rows = rows_for(proto)
        for r in rows:
            if r['kind'] == 'measurement' and r['series'] == 'khan-vs-rust-wrapping@gcd-sum' and r['repetition'] == 3 and r['role'] == 'baseline':
                r['elapsed_ns'] = 0
        self.assertEqual(wb.analyze_environment('chrome', proto, rows)['series']['khan-vs-rust-wrapping@gcd-sum']['state'], 'failed')

    def test_failed_double_control_blocks_only_its_domain(self):
        proto = protocol()
        rows = rows_for(proto, controls_ok=True)
        # Make only the GPU double control fail: candidate takes the same time as baseline.
        for r in rows:
            if r['kind'] == 'measurement' and r['series'] == 'control-double-gpu' and r['role'] == 'candidate':
                r['elapsed_ns'] //= 2
        result = wb.analyze_environment('chrome', proto, rows)
        self.assertEqual(result['series']['control-double-gpu']['state'], 'failed')
        self.assertEqual(result['series']['khan-vs-rust-wrapping@gcd-sum']['state'], 'measured')
        g = result['series']['khan-raw-vs-hand-raw@vector-add-f32@65536']
        self.assertEqual((g['state'], g['state_before_controls']), ('unmeasured', 'measured'))
        self.assertIn('ratio', g)

    def test_sensitivity_control_does_not_gate_ratios_but_gates_null_claims(self):
        result = self.analyze(sens_ok=False)
        self.assertFalse(result['null_claims_permitted'])
        self.assertEqual(result['series']['khan-vs-rust-wrapping@gcd-sum']['state'], 'measured')
        self.assertTrue(self.analyze(sens_ok=True)['null_claims_permitted'])

    def test_scorecard_lint_and_states(self):
        result = self.analyze()
        rows = wb.scorecard({'chrome': result}); vp.lint_scorecard(rows)
        self.assertTrue(all(r['support_maturity'] == 'experimental' for r in rows))
        broken = copy.deepcopy(rows); next(r for r in broken if r['state'] == 'measured')['raw_samples_sha256'] = None
        with self.assertRaises(ValueError):
            vp.lint_scorecard(broken)

    def test_scale_probe_labels_loop_elimination(self):
        rows = []
        for variant, ns in (('half', 100), ('full', 100), ('half', 100), ('full', 100)):
            rows.append({'kind': 'scale', 'arm': 'a', 'workload': 'w', 'ok': True, 'variant': variant, 'elapsed_ns': ns * 10, 'batch': 10})
        self.assertIn('does-not-scale', wb.analyze_scale(rows)['a|w']['label'])
        rows = [{**r, 'elapsed_ns': r['elapsed_ns'] * (2 if r['variant'] == 'full' else 1)} for r in rows]
        self.assertEqual(wb.analyze_scale(rows)['a|w']['label'], 'scales')


class WasmInspectionTests(unittest.TestCase):
    def test_section_parser_reads_custom_sections_and_features(self):
        features = bytes([1, ord('+'), 4]) + b'sign'
        name = bytes([15]) + b'target_features'
        body = name + features
        module = b'\0asm\x01\0\0\0' + bytes([0, len(body)]) + body
        info = wb.wasm_sections(module)
        self.assertEqual(info['custom_sections'], ['target_features']); self.assertEqual(info['target_features'], ['+sign'])
        with self.assertRaises(ValueError):
            wb.wasm_sections(b'nope')


@unittest.skipUnless(os.environ.get('KHAN_WEB_BENCH_ARTIFACTS'), 'set KHAN_WEB_BENCH_ARTIFACTS to prepared artifacts to run the Node integration check')
class NodeIntegrationTests(unittest.TestCase):
    def test_every_cpu_module_runs_under_node_and_matches_the_oracle(self):
        artifacts = Path(os.environ['KHAN_WEB_BENCH_ARTIFACTS'])
        oracle = json.loads((artifacts / 'oracle.json').read_text())['workloads']
        self.assertEqual(oracle, wb.build_oracle()['workloads'])
        manifest = json.loads((artifacts / 'cpu-manifest.json').read_text())['modules']
        self.assertEqual(len(manifest), len(wb.CPU_ARMS) * len(wb.CPU_WORKLOADS))
        script = """const fs=require('fs');const [dir,key,file,exp,n]=process.argv.slice(1);
const m=new WebAssembly.Module(fs.readFileSync(dir+'/'+file));const imp={};for(const i of WebAssembly.Module.imports(m))(imp[i.module]??={})[i.name]=()=>0;
const inst=new WebAssembly.Instance(m,imp);if(inst.exports._initialize)inst.exports._initialize();console.log(inst.exports[exp](Number(n))>>>0);"""
        for key, entry in manifest.items():
            workload = key.split('|')[1]
            result = subprocess.run(['node', '-e', script, str(artifacts), key, entry['file'], entry['export'], str(oracle[workload]['n'])], capture_output=True, text=True, timeout=60)
            self.assertEqual(result.returncode, 0, f'{key}: {result.stderr}')
            self.assertEqual(int(result.stdout), oracle[workload]['expected'], key)


if __name__ == '__main__':
    unittest.main()
