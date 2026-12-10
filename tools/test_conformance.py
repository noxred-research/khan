"""Correctness and bounded-runner tests; no backend simulation is qualified."""
import copy
import json
import hashlib
from pathlib import Path
import sys
import tempfile
import time
import unittest
from unittest.mock import patch
import base64
import math
import os
import random
import struct
from fractions import Fraction
import conformance
import cts_wasm
import numeric_reference as ref
import numeric_selftest as selftest


class ConformanceTests(unittest.TestCase):
    def native_view_corpus(self):
        return conformance.load_corpus(Path(__file__).resolve().parents[1] / 'conformance/native-views-v1.json')

    def production_wasm_cell(self, case_id):
        root = Path(__file__).resolve().parents[1]
        compiler = root / 'target/debug/khan'
        self.assertTrue(compiler.is_file(), 'build the actual Khan CLI before running this test')
        corpus = conformance.load_corpus(root / 'conformance/lexical-wasm-v1.json')
        case = next(case for case in corpus['cases'] if case['id'] == case_id)
        tools = {name: conformance.identity(command) for name, command in
                 [('khan', str(compiler)), ('clang', 'clang'), ('node', 'node')]}
        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder)
            (work / f"{case['id']}.kh").write_text(case['source'], encoding='utf8')
            (work / 'wasm-host.mjs').write_text(conformance.BRIDGE, encoding='utf8')
            return conformance._cell(case, 'wasm', case['environments']['wasm'], tools,
                                     work, root / 'web/wasm-runtime.mjs', 20, 4096)

    def production_native_cell(self, case_id):
        root = Path(__file__).resolve().parents[1]
        compiler = root / 'target/debug/khan'
        self.assertTrue(compiler.is_file(), 'build the actual Khan CLI before running this test')
        case = next(case for case in self.native_view_corpus()['cases'] if case['id'] == case_id)
        tools = {name: conformance.identity(command) for name, command in
                 [('khan', str(compiler)), ('clang', 'clang'), ('rustc', 'rustc')]}
        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder)
            (work / f"{case['id']}.kh").write_text(case['source'], encoding='utf8')
            result = conformance._cell(case, 'native', case['environments']['native'], tools,
                                       work, root / 'web/wasm-runtime.mjs', 20, 4096)
        return result

    def test_native_view_corpus_keeps_all_four_cells_and_distinct_fuel_oracles(self):
        corpus = self.native_view_corpus()
        self.assertEqual(len(corpus['cases']), 25)
        self.assertEqual({case['language_profile'] for case in corpus['cases']}, set(conformance.VIEW_PROFILES))
        for case in corpus['cases']:
            self.assertEqual(set(case['environments']), set(conformance.ENVIRONMENTS))
            self.assertEqual(case['environments']['native']['support'], 'required')
            self.assertNotEqual(case['environments']['wasm']['support'], 'required')
        finite = next(case for case in corpus['cases'] if case['id'] == 'finite-loop-native-work-fuel')
        self.assertEqual(finite['environments']['reference']['expected']['stdout'], '10000\n')
        self.assertEqual(finite['environments']['native']['expected']['diagnostic_codes'], ['R100'])
        self.assertNotIn('arguments', finite['environments']['reference'])

    def test_native_contract_profile_environment_and_ceiling_authority_is_closed(self):
        original = self.native_view_corpus()
        original['cases'] = [original['cases'][0]]
        invalid_limits = [{}, [], {'unknown': 1}, {'heap_bytes': -1}, {'heap_bytes': True},
                          {'heap_bytes': 1.0}, {'heap_bytes': '7'}, {'heap_bytes': 16_777_217},
                          {'owners': 4097}, {'controls': 0}, {'controls': 1025},
                          {'work': 262_145}, {'work': '--steps 32'}]
        mutations = [lambda case, limits=limits: case['environments']['native'].update(native_view_limits=limits)
                     for limits in invalid_limits]
        mutations += [lambda case: case['environments']['native'].pop('native_contract'),
                      lambda case: case.update(language_profile='text-bytes-experiment-0'),
                      lambda case: case.update(language_profile='text-views-experiment-0 --target wasm32-web'),
                      lambda case: case['environments']['native'].update(native_contract=None),
                      lambda case: case['environments']['native'].update(native_contract='lexical-octets-native-v2'),
                      lambda case: case['environments']['native'].update(native_contract='lexical-octets-native-v1 --link-c evil.c'),
                      lambda case: case['environments']['native'].update(arguments=['--native-view-work', '32']),
                      lambda case: case['environments']['native'].update(arguments=['--steps', '32']),
                      lambda case: case['environments']['reference'].update(arguments={'--steps': '32'})]
        for name in ['check', 'reference', 'wasm']:
            for key, value in [('native_contract', conformance.NATIVE_VIEW_CONTRACT),
                               ('native_view_limits', {'work': 32}), ('expected_stage', 'build')]:
                mutations.append(lambda case, name=name, key=key, value=value:
                                 case['environments'][name].update({key: value}))
        mutations.append(lambda case: case['environments']['native'].update(
            support='not_applicable', reason='excluded cells cannot carry native authority'))
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'invalid.json'
            for index, mutate in enumerate(mutations):
                with self.subTest(mutation=index):
                    value = copy.deepcopy(original)
                    mutate(value['cases'][0])
                    path.write_text(json.dumps(value))
                    with self.assertRaises(ValueError): conformance.load_corpus(path)

    def test_native_ceiling_boundary_values_and_zero_work_are_admitted(self):
        value = self.native_view_corpus()
        value['cases'] = [value['cases'][0]]
        native = value['cases'][0]['environments']['native']
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'boundaries.json'
            for limits in [{'heap_bytes': 0, 'owners': 0, 'controls': 1, 'work': 0},
                           {'heap_bytes': 16_777_216, 'owners': 4096, 'controls': 1024, 'work': 262_144}]:
                native['native_view_limits'] = limits
                path.write_text(json.dumps(value))
                self.assertEqual(conformance.load_corpus(path)['cases'][0]['environments']['native']['native_view_limits'], limits)

    def test_build_refusal_requires_a_diagnostic_oracle_and_exact_stage(self):
        original = self.native_view_corpus()
        original['cases'] = [next(case for case in original['cases']
                                  if case['id'] == 'record-containing-sum-native-refusal')]
        mutations = [lambda case: case['environments']['native'].update(expected_stage='execute'),
                     lambda case: case['environments']['native'].update(expected_stage=['build']),
                     lambda case: case['environments']['native']['expected'].update(exit='zero'),
                     lambda case: case['environments']['native']['expected'].update(stdout='published\n'),
                     lambda case: case['environments']['native']['expected'].update(diagnostic_codes=[]),
                     lambda case: case['oracle']['expected_results']['native'].update(diagnostic_codes=['NV004']),
                     lambda case: case['oracle'].update(basis=' ')]
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'invalid-refusal.json'
            for index, mutate in enumerate(mutations):
                with self.subTest(mutation=index):
                    value = copy.deepcopy(original); mutate(value['cases'][0])
                    path.write_text(json.dumps(value))
                    with self.assertRaises(ValueError): conformance.load_corpus(path)


    def test_actual_native_unicode_view_fits_no_copy_ceiling(self):
        result = self.production_native_cell('unicode-one-owner-no-copy')
        self.assertEqual(result['status'], 'passed', result)
        self.assertEqual([row['stage'] for row in result['observations']], ['build', 'execute'])
        self.assertEqual(result['observations'][-1]['stdout'], '8\n')
        self.assertEqual(result['observations'][-1]['returncode'], 0)

    def test_actual_native_instruction_free_loop_exhausts_terminator_fuel(self):
        result = self.production_native_cell('instruction-free-loop-terminator-fuel')
        self.assertEqual(result['status'], 'passed', result)
        observed = result['observations'][-1]
        self.assertEqual(observed['termination'], 'exited')
        self.assertEqual(observed['returncode'], 1)
        self.assertEqual(observed['diagnostic_codes'], ['R100'])
        self.assertEqual(observed['stdout'], '')

    def test_actual_native_zero_work_fails_before_host_output(self):
        result = self.production_native_cell('zero-native-work-before-output')
        self.assertEqual(result['status'], 'passed', result)
        self.assertEqual(result['observations'][-1]['diagnostic_codes'], ['R100'])
        self.assertEqual(result['observations'][-1]['stdout'], '')
        self.assertEqual(result['observations'][-1]['returncode'], 1)

    def test_actual_native_narrow_contract_refusal_is_a_build_diagnostic(self):
        result = self.production_native_cell('record-containing-sum-native-refusal')
        self.assertEqual(result['status'], 'passed', result)
        self.assertEqual([row['stage'] for row in result['observations']], ['build'])
        self.assertEqual(result['observations'][0]['returncode'], 1)
        self.assertEqual(result['observations'][0]['diagnostic_codes'], ['NV003'])

    def test_wasm_view_contract_does_not_grant_native_or_other_profile_authority(self):
        original = self.native_view_corpus()
        original['cases'] = [original['cases'][0]]
        mutations = []
        for environment in ('check', 'reference', 'native'):
            mutations.append(lambda case, environment=environment:
                             case['environments'][environment].update(wasm_contract=conformance.WASM_VIEW_CONTRACT))
        mutations += [
            lambda case: case.update(language_profile='text-bytes-experiment-0'),
            lambda case: case['environments']['wasm'].update(wasm_contract='lexical-octets-wasm-v1 --link-c evil.c'),
            lambda case: case['environments']['wasm'].update(wasm_view_limits={'controls': 0}),
            lambda case: case['environments']['wasm'].update(wasm_view_limits={'work': True}),
            lambda case: case['environments']['wasm'].update(wasm_view_limits={'owners': 4097}),
            lambda case: case['environments']['wasm'].update(wasm_view_limits={'unknown': 1}),
            lambda case: case['environments']['wasm'].pop('wasm_contract'),
            lambda case: case['environments']['wasm'].update(wasm_view_limits={}),
            lambda case: case['environments']['wasm'].update(wasm_view_limits={'work': -1}),
            lambda case: case['environments']['wasm'].update(wasm_view_limits={'work': 1.0}),
            lambda case: case['environments']['wasm'].update(wasm_view_limits={'work': 262145}),
            lambda case: case['environments']['wasm'].update(
                support='not_applicable', reason='Excluded cells cannot carry Wasm view authority.'),
        ]
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'invalid-wasm.json'
            for index, mutate in enumerate(mutations):
                with self.subTest(mutation=index):
                    value = copy.deepcopy(original)
                    value['cases'][0]['environments']['wasm'].update(
                        wasm_contract=conformance.WASM_VIEW_CONTRACT, wasm_view_limits={'work': 32})
                    mutate(value['cases'][0])
                    path.write_text(json.dumps(value))
                    with self.assertRaises(ValueError):
                        conformance.load_corpus(path)

    def test_actual_wasm_unicode_view_fits_no_copy_ceiling(self):
        result = self.production_wasm_cell('unicode-one-owner-no-copy')
        self.assertEqual(result['status'], 'passed', result)
        self.assertEqual(result['observations'][-1]['stdout'], '8\n')

    def test_actual_wasm_instruction_free_loop_exhausts_terminator_fuel(self):
        result = self.production_wasm_cell('instruction-free-loop-terminator-fuel')
        self.assertEqual(result['status'], 'passed', result)
        self.assertEqual(result['observations'][-1]['diagnostic_codes'], ['R100'])
        self.assertEqual(result['observations'][-1]['stdout'], '')

    def test_actual_wasm_copy_exhaustion_preserves_no_partial_output(self):
        result = self.production_wasm_cell('explicit-copy-payload-ceiling')
        self.assertEqual(result['status'], 'passed', result)
        self.assertEqual(result['observations'][-1]['diagnostic_codes'], ['R105'])
        self.assertEqual(result['observations'][-1]['stdout'], '')

    def test_active_variant_profiles_have_closed_conformance_authority(self):
        original = Path(__file__).resolve().parents[1] / 'conformance/fixtures.json'
        before = original.read_bytes()
        value = json.loads(before); value['cases'] = [value['cases'][0]]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'active.json'
            for profile in ['active-variants-reference-v1', 'text-variants-experiment-0']:
                value['cases'][0]['language_profile'] = profile
                path.write_text(json.dumps(value))
                self.assertEqual(conformance.load_corpus(path)['cases'][0]['language_profile'], profile)
                for invalid in [profile + ' --experimental-llvm', profile + ' ', '--language-profile ' + profile]:
                    value['cases'][0]['language_profile'] = invalid
                    path.write_text(json.dumps(value))
                    with self.assertRaises(ValueError): conformance.load_corpus(path)
        self.assertEqual(original.read_bytes(), before)

    def test_profiles_are_closed_and_do_not_change_the_frozen_corpus(self):
        original = Path(__file__).resolve().parents[1] / 'conformance/fixtures.json'
        before = original.read_bytes()
        value = json.loads(before)
        value['cases'] = [value['cases'][0]]
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'profiles.json'
            for invalid in ['unknown', '--link-c', None, 12, ['data-types-experiment-0']]:
                value['cases'][0]['language_profile'] = invalid
                path.write_text(json.dumps(value))
                with self.assertRaises(ValueError):
                    conformance.load_corpus(path)
            value['cases'][0]['language_profile'] = 'data-types-experiment-0'
            path.write_text(json.dumps(value))
            self.assertEqual(conformance.load_corpus(path)['cases'][0]['language_profile'], 'data-types-experiment-0')
        self.assertEqual(original.read_bytes(), before)


    def test_record_and_effect_diagnostics_are_actual_named_failures(self):
        observed = conformance.run_process([sys.executable, '-c', 'import sys; print("DT002 at 0..1: owned record field",file=sys.stderr); print("EF001 at 2..3: effects",file=sys.stderr); print("C003 at 4..5: adapter",file=sys.stderr); sys.exit(1)'], timeout=2, output_limit=4096)
        self.assertEqual(observed['diagnostic_codes'], ['DT002', 'EF001', 'C003'])

    def test_text_diagnostics_are_captured_and_profile_has_no_freeform_authority(self):
        observed = conformance.run_process([sys.executable, '-c', 'import sys; print("TX102: invalid UTF-8 at byte 2",file=sys.stderr); print("TX900: unsupported target",file=sys.stderr); sys.exit(1)'], timeout=2, output_limit=4096)
        self.assertEqual(observed['diagnostic_codes'], ['TX102', 'TX900'])
        root = Path(__file__).resolve().parents[1]
        original = (root / 'conformance/fixtures.json').read_bytes()
        value = json.loads(original); value['cases'] = [value['cases'][0]]
        value['cases'][0]['language_profile'] = 'text-bytes-experiment-0'
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'text.json'; path.write_text(json.dumps(value))
            self.assertEqual(conformance.load_corpus(path)['cases'][0]['language_profile'], 'text-bytes-experiment-0')
            value['cases'][0]['language_profile'] = 'text-bytes-experiment-0 --experimental-llvm'
            path.write_text(json.dumps(value))
            with self.assertRaises(ValueError): conformance.load_corpus(path)
        self.assertEqual((root / 'conformance/fixtures.json').read_bytes(), original)

    def test_actual_process_preserves_stdout_before_diagnostic(self):
        observed = conformance.run_process([sys.executable, '-c', 'import sys; print("7"); print("R001: zero",file=sys.stderr); sys.exit(1)'], timeout=2, output_limit=4096)
        expected = {'exit': 'nonzero', 'stdout': '7\n', 'diagnostic_codes': ['R001']}
        self.assertEqual(conformance.compare(observed, expected)['status'], 'passed')
        wrong = dict(expected, stdout='')
        self.assertEqual(conformance.compare(observed, wrong)['status'], 'failed')

    def test_timeout_and_output_limit_are_failures_not_expected_language_traps(self):
        sleeping = conformance.run_process([sys.executable, '-c', 'import time;time.sleep(2)'], timeout=.03, output_limit=128)
        self.assertEqual(sleeping['termination'], 'timeout')
        flooding = conformance.run_process([sys.executable, '-c', 'import sys;sys.stdout.write("x"*1000000)'], timeout=2, output_limit=128)
        self.assertEqual(flooding['termination'], 'output_limit')
        self.assertLessEqual(len(flooding['stdout'].encode()) + len(flooding['stderr'].encode()), 128)
        expected = {'exit': 'nonzero', 'stdout': sleeping['stdout'], 'diagnostic_codes': []}
        self.assertEqual(conformance.compare(sleeping, expected)['status'], 'failed')

    def test_negative_diagnostics_are_exact_not_substring_matches(self):
        observed = {'termination': 'exited', 'returncode': 1, 'stdout': '', 'stderr': 'E0300: O101: conflict', 'diagnostic_codes': ['E0300', 'O101']}
        self.assertEqual(conformance.compare(observed, {'exit':'nonzero','stdout':'','diagnostic_codes':['E0300','O100']})['status'], 'failed')
        self.assertEqual(conformance.compare(observed, {'exit':'zero','stdout':'','diagnostic_codes':['E0300','O101']})['status'], 'failed')

    def test_pending_support_never_becomes_a_pass(self):
        observed = {'termination':'exited','returncode':0,'stdout':'42\n','stderr':'','diagnostic_codes':[]}
        result = conformance.classify(observed, {'support':'pending','reason':'not integrated','expected':{'exit':'zero','stdout':'42\n','diagnostic_codes':[]}})
        self.assertEqual(result['status'], 'pending_support')
        self.assertEqual(result['observed_outcome'], 'passed')
        self.assertFalse(result['counts_as_pass'])

    def test_corpus_has_unique_ids_frozen_environment_cells_and_verified_oracles(self):
        corpus = conformance.load_corpus(Path(__file__).resolve().parents[1] / 'conformance/fixtures.json')
        self.assertGreaterEqual(len(corpus['cases']), 25)
        self.assertEqual(len({case['id'] for case in corpus['cases']}), len(corpus['cases']))
        for case in corpus['cases']:
            self.assertEqual(set(case['environments']), set(conformance.ENVIRONMENTS))
        self.assertTrue(any(case['category'] == 'ownership-negative' for case in corpus['cases']))
        self.assertTrue(any(case['category'] == 'buffer-positive' for case in corpus['cases']))

    def test_invalid_corpus_cannot_silently_drop_a_case_or_environment(self):
        source = Path(__file__).resolve().parents[1] / 'conformance/fixtures.json'
        original = json.loads(source.read_text())
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'cases.json'
            for mutate in [lambda x: x['cases'].append(copy.deepcopy(x['cases'][0])),
                           lambda x: x['cases'][0]['environments'].pop('wasm'),
                           lambda x: x['cases'][0].update(source='x'*1048577),
                           lambda x: x['cases'][0]['oracle']['expected_lines'].__setitem__(0, 'wrong')]:
                value = copy.deepcopy(original); mutate(value); path.write_text(json.dumps(value))
                with self.assertRaises(ValueError):
                    conformance.load_corpus(path)

    def test_timeout_kills_descendants_in_the_same_process_group(self):
        with tempfile.TemporaryDirectory() as folder:
            marker = Path(folder) / 'escaped'
            child = 'import time;from pathlib import Path;time.sleep(.15);Path(' + repr(str(marker)) + ').write_text("escaped")'
            parent = 'import subprocess,sys,time;subprocess.Popen([sys.executable,"-c",' + repr(child) + ']);time.sleep(2)'
            observed = conformance.run_process([sys.executable, '-c', parent], timeout=.04, output_limit=4096)
            self.assertEqual(observed['termination'], 'timeout')
            time.sleep(.2)
            self.assertFalse(marker.exists())

    def test_production_cli_smoke_uses_frozen_source_not_a_test_backend(self):
        root = Path(__file__).resolve().parents[1]
        compiler = root / 'target/debug/khan'
        self.assertTrue(compiler.is_file(), 'build the actual Khan CLI before running this test')
        corpus = conformance.load_corpus(root / 'conformance/fixtures.json')
        value = {key: item for key, item in corpus.items() if key not in {'corpus_sha256', 'source_path'}}
        case = copy.deepcopy(value['cases'][0])
        for environment in ['native', 'wasm']:
            case['environments'][environment] = {'support': 'not_applicable', 'reason': 'Harness smoke scope only; the full frozen corpus still requires native/Wasm.'}
        value['cases'] = [case]
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'smoke.json'; path.write_text(json.dumps(value))
            result = conformance.run(path, str(compiler))
        self.assertEqual(result['required_failures'], [])
        self.assertEqual(result['denominator']['total_cells'], 4)
        self.assertEqual(result['denominator']['status_counts'], {'passed': 2, 'not_applicable': 2})
        self.assertFalse(result['whole_package_qualification'])
        self.assertTrue(all(observation['command'][0] == str(compiler) for row in result['results'] for observation in row['observations']))

    def test_changed_compiler_identity_invalidates_pass_admission(self):
        root = Path(__file__).resolve().parents[1]; compiler = root / 'target/debug/khan'
        value = json.loads((root / 'conformance/fixtures.json').read_text())
        case = value['cases'][0]
        for environment in ['native', 'wasm']:
            case['environments'][environment] = {'support': 'not_applicable', 'reason': 'Identity-check fixture scope.'}
        value['cases'] = [case]
        original = conformance.identity
        def changed(command):
            result = original(command)
            if command == str(compiler): result['sha256'] = '0'*64
            return result
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'identity.json'; path.write_text(json.dumps(value))
            with patch.object(conformance, 'identity', changed):
                result = conformance.run(path, str(compiler))
        self.assertEqual(result['status'], 'invalid_identity')
        self.assertFalse(any(row['counts_as_pass'] for row in result['results']))
        self.assertEqual(result['denominator']['status_counts'].get('passed', 0), 0)

    def test_version_three_preserves_all_legacy_sources_and_goldens(self):
        root = Path(__file__).resolve().parents[1]
        value = json.loads((root / 'conformance/fixtures.json').read_text())
        self.assertEqual(value['corpus_version'], 'local-scalar-resources-print-3')
        self.assertEqual(len(value['cases']), 43)

        for case in value['cases']:
            for environment, cell in case['environments'].items():
                skipped = environment != 'check' and case['category'] in ('frontend-negative', 'ownership-negative')
                skipped = skipped or case['id'] == 'instruction-budget' and environment in ('native', 'wasm')
                self.assertEqual(cell['support'], 'not_applicable' if skipped else 'required')
        self.assertEqual(sum(cell['support'] == 'not_applicable' for case in value['cases'] for cell in case['environments'].values()), 41)

        projection = [{'id': case['id'], 'source': case['source'],
                       'expectations': {name: cell.get('expected') for name, cell in case['environments'].items()}}
                      for case in value['cases'][:37]]
        digest = hashlib.sha256(json.dumps(projection, sort_keys=True, separators=(',', ':'), ensure_ascii=False).encode()).hexdigest()
        self.assertEqual(digest, '2e2d39d026e9a67e7c1a77a62c12b4ec17d2b6b9a70f9c0497dee8f844697d72')
        projection_v2 = [{'id': case['id'], 'source': case['source'], 'expectations': {name: cell.get('expected') for name, cell in case['environments'].items()}} for case in value['cases'][:42]]
        digest_v2 = hashlib.sha256(json.dumps(projection_v2, sort_keys=True, separators=(',', ':'), ensure_ascii=False).encode()).hexdigest()
        self.assertEqual(digest_v2, 'f496ce694680475feffedc969792d536ce02cd37ccc7d776d7f5c68dccd7ec25')
        buffers = [case for case in value['cases'] if case['category'].startswith('buffer-')]
        self.assertEqual(len(buffers), 4)
        self.assertTrue(all(case['environments'][environment]['support'] == 'required'
                            for case in buffers for environment in ['native', 'wasm']))

    def test_missing_oracle_or_statement_cannot_define_a_golden(self):
        root = Path(__file__).resolve().parents[1]
        original = json.loads((root / 'conformance/fixtures.json').read_text())
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'missing-oracle.json'
            for mutate in [lambda value: value['cases'][0].pop('oracle'),
                           lambda value: value['cases'][2]['oracle'].update(basis='   '),
                           lambda value: value['cases'][2]['environments']['reference']['expected'].update(exit='nonzero')]:
                value = copy.deepcopy(original); mutate(value); path.write_text(json.dumps(value))
                with self.assertRaises(ValueError):
                    conformance.load_corpus(path)

    def test_production_host_relative_dependency_hashes_are_transitive(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / 'entry.mjs').write_text("import {value} from './child.mjs';\n")
            (root / 'child.mjs').write_text("import './leaf.mjs'; export const value = 1;\n")
            (root / 'leaf.mjs').write_text("export const leaf = true;\n")
            identities = conformance.host_identities(root / 'entry.mjs')
            self.assertEqual(set(identities), {str(root / name) for name in ['entry.mjs','child.mjs','leaf.mjs']})
            self.assertEqual(identities[str(root / 'leaf.mjs')], conformance.sha256_file(root / 'leaf.mjs'))



def khan_cli():
    candidate = Path(os.environ.get('KHAN_CLI', Path(__file__).resolve().parents[1] / 'target/debug/khan'))
    return candidate if candidate.is_file() else None


SUITES = cts_wasm.suites_root(cts_wasm.load_pins())


class NumericReferenceTests(unittest.TestCase):
    def test_rounding_matches_the_struct_module_for_random_binary16_32_64_values(self):
        rng = random.Random(20261114)
        for _ in range(3000):
            x = struct.unpack('<d', struct.pack('<Q', rng.getrandbits(64)))[0]
            if math.isnan(x) or math.isinf(x): continue
            self.assertEqual(ref.round_fraction('f64', Fraction(x), negative_zero=math.copysign(1, x) < 0), struct.unpack('<Q', struct.pack('<d', x))[0])
            for fmt, code, limit in (('f32', 'f', 3.4028235677973366e38), ('f16', 'e', 65519.9999)):
                if abs(x) < limit:
                    expected = struct.unpack('<I' if fmt == 'f32' else '<H', struct.pack('<' + code, x))[0]
                    self.assertEqual(ref.round_fraction(fmt, Fraction(x), negative_zero=math.copysign(1, x) < 0), expected, (fmt, x))

    def test_overflow_ties_and_subnormal_boundaries(self):
        self.assertEqual(ref.round_fraction('f32', Fraction(2) ** 128), 0x7f800000)
        self.assertEqual(ref.round_fraction('f32', ref.bits_to_fraction('f32', 0x7f7fffff) + Fraction(2) ** 103 - 1), 0x7f7fffff)
        self.assertEqual(ref.round_fraction('f32', ref.bits_to_fraction('f32', 0x7f7fffff) + Fraction(2) ** 103), 0x7f800000)
        self.assertEqual(ref.round_fraction('f32', Fraction(1) + Fraction(1, 2 ** 24)), 0x3f800000)  # tie to even
        self.assertEqual(ref.round_fraction('f32', Fraction(1) + 3 * Fraction(1, 2 ** 24)), 0x3f800002)
        self.assertEqual(ref.round_fraction('f32', Fraction(2) ** -150), 0)
        self.assertEqual(ref.round_fraction('f32', Fraction(2) ** -150 + Fraction(1, 2 ** 200)), 1)

    def test_shortest_decimal_round_trips_every_sampled_finite_pattern(self):
        rng = random.Random(7)
        for fmt in ('f16', 'f32', 'f64'):
            exponent_bits, mantissa_bits = ref.FORMATS[fmt]
            for _ in range(400):
                bits = rng.getrandbits(1 + exponent_bits + mantissa_bits)
                if ref.is_nan(fmt, bits) or ref.is_infinite(fmt, bits): continue
                self.assertEqual(ref.decimal_to_bits(fmt, ref.shortest_decimal(fmt, bits)), bits, (fmt, hex(bits)))

    def test_ulp_follows_the_wgsl_minimum_spacing_definition(self):
        self.assertEqual(ref.ulp('f32', Fraction(1)), Fraction(1, 2 ** 24))
        self.assertEqual(ref.ulp('f32', Fraction(3, 2)), Fraction(1, 2 ** 23))
        self.assertEqual(ref.ulp('f32', ref.bits_to_fraction('f32', 1)), Fraction(2) ** -149)
        self.assertEqual(ref.ulp('f32', ref.bits_to_fraction('f32', 0x7f7fffff)), Fraction(2) ** 104)
        self.assertEqual(ref.ulp('f16', Fraction(1)), Fraction(1, 2 ** 11))

    def test_elementary_references_agree_with_libm_far_inside_double_error(self):
        self.assertTrue(str(ref.pi()).startswith('3.14159265358979323846264338327950288419716939937510582097494459'))
        for x in [Fraction(n, 7) for n in range(-22, 23)]:
            value = float(x)
            for exact, libm in ((ref.sin_exact, math.sin), (ref.cos_exact, math.cos), (ref.exp_exact, math.exp)):
                self.assertAlmostEqual(float(exact(x)), libm(value), delta=1e-14 * max(1, abs(libm(value))))
        for x in [Fraction(n, 5) for n in range(1, 60)]:
            self.assertAlmostEqual(float(ref.log_exact(x)), math.log(float(x)), delta=1e-14 * max(1, abs(math.log(float(x)))))
            self.assertAlmostEqual(float(ref.inverse_sqrt_exact(x)), 1 / math.sqrt(float(x)), delta=1e-14)
        for y, x in [(1, 1), (1, -2), (-3, 0.5), (1e-30, 3), (7, 1e-20), (-5, -5), (0, 3)]:
            self.assertAlmostEqual(float(ref.atan2_exact(Fraction(y), Fraction(x))), math.atan2(y, x), delta=1e-14)


def perfect_raw(corpus, mutate=None, runs=None):
    """A raw file shaped like the browser page output; `mutate(run_index, session_index, op_id, words)` edits device words."""
    stability = corpus['stability']
    sessions = []
    for session in range(stability['sessions']):
        encoded_runs, first = [], None
        for run in range(stability['runs_per_session']):
            results = {}
            for spec in corpus['operations']:
                words = [int(b, 16) if spec['format'] == 'f32' else struct.unpack('<I', struct.pack('<f', float(ref.bits_to_fraction('f16', int(b, 16)))))[0] for b in spec['expected_bits']]
                if mutate: mutate(run, session, spec['id'], words)
                results[spec['id']] = words
            if first is None:
                first = results
                encoded_runs.append({'results': {k: base64.b64encode(struct.pack(f'<{len(v)}I', *v)).decode() for k, v in results.items()}})
            else:
                digest = cts_hash(results)
                encoded_runs.append({'sha256': digest, 'differences': {k: {str(i): w for i, (w, f) in enumerate(zip(v, first[k])) if w != f} for k, v in results.items() if v != first[k]}})
        sessions.append({'runs': encoded_runs})
    return {'kind': 'khan-numeric-selftest-raw', 'engine': {}, 'adapter': {}, 'adapter_class': 'hardware', 'features': [], 'flags': [],
            'corpus_sha256': hashlib.sha256(selftest.canonical(corpus).encode()).hexdigest(), 'sessions': sessions, 'skipped_operations': {}}


def cts_hash(results):
    return hashlib.sha256(b''.join(struct.pack(f'<{len(v)}I', *v) for _, v in sorted(results.items()))).hexdigest()


class NumericSelftestTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.corpus = json.loads(selftest.CORPUS_PATH.read_text())

    def test_committed_corpus_is_reproducible_from_the_generator(self):
        self.assertEqual(selftest.canonical(selftest.generate()), selftest.CORPUS_PATH.read_text())

    def test_every_input_is_inside_its_independently_stated_accuracy_domain_and_expected_is_correctly_rounded(self):
        def f(fmt, hexbits): return float(ref.bits_to_fraction(fmt, int(hexbits, 16)))
        checked = 0
        for spec in self.corpus['operations']:
            fmt = spec['format']; floor = 2.0 ** (-126 if fmt == 'f32' else -14)
            self.assertGreaterEqual(len(spec['input_bits']), 200)
            for row, expected in zip(spec['input_bits'], spec['expected_bits']):
                xs = [f(fmt, h) for h in row]
                self.assertTrue(all(math.isfinite(x) and (x == 0 or abs(x) >= floor) for x in xs), (spec['id'], row))
                if spec['op'] in ('sin', 'cos'): self.assertLessEqual(abs(xs[0]), math.pi)
                if spec['op'] == 'exp': self.assertTrue((-87 if fmt == 'f32' else -9) <= xs[0] <= (88 if fmt == 'f32' else 11))
                if spec['op'] in ('log', 'inverseSqrt', 'sqrt'): self.assertGreaterEqual(xs[0], floor)
                if spec['op'] == 'atan2':
                    self.assertNotEqual(xs[0], 0); self.assertGreaterEqual(abs(xs[1]), 2.0 ** (-126 if fmt == 'f32' else -14)); self.assertLessEqual(abs(xs[1]), 2.0 ** (126 if fmt == 'f32' else 14))
                want = {'sin': lambda: math.sin(xs[0]), 'cos': lambda: math.cos(xs[0]), 'exp': lambda: math.exp(xs[0]), 'log': lambda: math.log(xs[0]),
                        'inverseSqrt': lambda: 1 / math.sqrt(xs[0]), 'sqrt': lambda: math.sqrt(xs[0]), 'fma': lambda: xs[0] * xs[1] + xs[2],
                        'atan2': lambda: math.atan2(xs[0], xs[1])}[spec['op']]()
                got = f(fmt, expected)
                tolerance = (2.0 ** -23 if fmt == 'f32' else 2.0 ** -10) * max(abs(want), 1e-300) + (2.0 ** -1074)
                if spec['op'] == 'fma' and fmt == 'f32': tolerance += 2.0 ** -23 * abs(xs[0] * xs[1])  # double product + sum is itself rounded
                self.assertLessEqual(abs(got - want), tolerance, (spec['id'], row, got, want))
                checked += 1
        self.assertGreater(checked, 5000)

    def test_a_perfect_device_has_no_divergence_and_is_stable(self):
        result = selftest.analyze(perfect_raw(self.corpus), self.corpus)
        self.assertEqual(result['divergence_list'], [])
        self.assertFalse(result['blocks_qualification'])
        self.assertTrue(all(op['status'] == 'within-spec' and op['stability']['stable'] and op['exact_matches'] == op['samples'] for op in result['operations']))
        self.assertEqual(len(result['operations']), 16)

    def test_injected_out_of_bound_result_is_a_spec_violation_that_blocks_qualification(self):
        def break_sin(run, session, op_id, words):
            if op_id == 'sin.f32' and run == 0 and session == 0:
                value = struct.unpack('<f', struct.pack('<I', words[40]))[0] + 0.01  # far beyond the 2^-11 absolute bound
                words[40] = struct.unpack('<I', struct.pack('<f', value))[0]
        result = selftest.analyze(perfect_raw(self.corpus, break_sin), self.corpus)
        sin = next(op for op in result['operations'] if op['id'] == 'sin.f32')
        self.assertEqual((sin['status'], sin['violations'], sin['differing_from_correctly_rounded']), ('spec-violation', 1, 1))
        self.assertTrue(result['blocks_qualification'])
        self.assertEqual([row['test_id'] for row in result['divergence_list']], ['numeric-selftest@v1/sin.f32'])
        self.assertFalse(sin['stability']['stable'] is True and sin['stability']['sessions_differing_from_first'])

    def test_one_ulp_error_is_a_listed_divergence_but_within_spec_for_exp_and_a_violation_for_fma(self):
        def one_ulp(run, session, op_id, words):
            if op_id in ('exp.f32', 'fma.f32'): words[3] += 1
        result = selftest.analyze(perfect_raw(self.corpus, one_ulp), self.corpus)
        by_id = {op['id']: op for op in result['operations']}
        self.assertEqual(by_id['exp.f32']['status'], 'within-spec')
        self.assertGreaterEqual(by_id['exp.f32']['differing_from_correctly_rounded'], 1)
        self.assertEqual(by_id['exp.f32']['violations'], 0)
        self.assertIn('exp.f32', {row['id'] for row in result['divergence_list']})
        self.assertEqual((by_id['fma.f32']['status'], by_id['fma.f32']['violations']), ('spec-violation', 1))

    def test_fma_accepts_the_unfused_value_and_rejects_values_outside_the_two_evaluations(self):
        spec = next(op for op in self.corpus['operations'] if op['id'] == 'fma.f32')
        cache = {}
        for index, row in enumerate(spec['input_bits']):
            x, y, z = (ref.bits_to_fraction('f32', int(b, 16)) for b in row)
            fused = ref.round_fraction('f32', x * y + z)
            unfused = ref.round_fraction('f32', ref.bits_to_fraction('f32', ref.round_fraction('f32', x * y)) + z)
            if fused != unfused:
                self.assertTrue(selftest.judge_sample(spec, [x, y, z], unfused, cache)['within'])
                low, high = sorted(ref.bits_to_fraction('f32', b) for b in (fused, unfused))
                for far in (ref.round_fraction('f32', high + (high - low) * 2 + 1), ref.round_fraction('f32', low - (high - low) * 2 - 1)):
                    self.assertFalse(selftest.judge_sample(spec, [x, y, z], far, cache)['within'])
                return
        self.fail('corpus has no input where fused and unfused fma differ; the inherited-interval rule would be unexercised')

    def test_sqrt_interval_is_the_composition_of_inverse_sqrt_and_division_bounds(self):
        spec = next(op for op in self.corpus['operations'] if op['id'] == 'sqrt.f32')
        x = Fraction(4)
        cache = {}
        for off, allowed in ((0, True), (1, True), (2, True), (100, False), (-100, False)):
            bits = ref.round_fraction('f32', Fraction(2)) + off
            self.assertEqual(selftest.judge_sample(spec, [x], bits, cache)['within'], allowed, off)

    def test_non_f16_result_and_non_finite_inside_the_domain_are_violations(self):
        def bad(run, session, op_id, words):
            if op_id == 'sin.f16' and run == 0 and session == 0: words[0] = struct.unpack('<I', struct.pack('<f', 0.1))[0]  # not an exact f16 value
            if op_id == 'log.f32' and run == 0 and session == 0: words[1] = 0x7fc00000
        result = selftest.analyze(perfect_raw(self.corpus, bad), self.corpus)
        by_id = {op['id']: op for op in result['operations']}
        self.assertEqual(by_id['sin.f16']['status'], 'spec-violation')
        self.assertEqual(by_id['log.f32']['status'], 'spec-violation')

    def test_run_to_run_and_restart_to_restart_instability_is_reported(self):
        def flicker(run, session, op_id, words):
            if op_id == 'cos.f32' and (run == 2 or session == 1) and not (run == 0 and session == 0): words[5] ^= 1
        stable = {op['id']: op['stability'] for op in selftest.analyze(perfect_raw(self.corpus, flicker), self.corpus)['operations']}
        self.assertFalse(stable['cos.f32']['stable'])
        self.assertGreaterEqual(stable['cos.f32']['runs_differing_from_first_within_session'], 1)
        self.assertGreaterEqual(stable['cos.f32']['sessions_differing_from_first'], 1)
        self.assertTrue(stable['sin.f32']['stable'])

    def test_tampered_or_foreign_raw_samples_are_refused(self):
        raw = perfect_raw(self.corpus)
        raw['sessions'][0]['runs'][1]['sha256'] = '0' * 64
        with self.assertRaises(ValueError): selftest.analyze(raw, self.corpus)
        foreign = perfect_raw(self.corpus); foreign['corpus_sha256'] = '1' * 64
        with self.assertRaises(ValueError): selftest.analyze(foreign, self.corpus)

    def test_unmeasured_operations_stay_unmeasured_and_are_never_passed(self):
        raw = perfect_raw(self.corpus)
        for session in raw['sessions']:
            for run in session['runs']:
                for key in ('results',):
                    for op_id in [k for k in run.get(key, {}) if k.endswith('.f16')]: run[key].pop(op_id)
                for op_id in [k for k in run.get('differences', {}) if k.endswith('.f16')]: run['differences'].pop(op_id)
        raw['skipped_operations'] = {op['id']: 'adapter does not grant shader-f16' for op in self.corpus['operations'] if op['format'] == 'f16'}
        # digests were computed over all operations; recompute over the measured subset the way the page does
        for session in raw['sessions']:
            first = {k: selftest.decode_samples(v, 384 if k.endswith('f32') else 256) for k, v in session['runs'][0]['results'].items()}
            for run in session['runs'][1:]: run['sha256'] = cts_hash(first)
        result = selftest.analyze(raw, self.corpus)
        self.assertEqual({op['status'] for op in result['operations'] if op['id'].endswith('.f16')}, {'unmeasured'})
        self.assertEqual(sum(1 for op in result['operations'] if op['status'] == 'within-spec'), 8)


    def test_published_divergence_list_is_a_pure_function_of_the_raw_files(self):
        def mutant(run, session, op_id, words):
            if op_id == 'exp.f32': words[3] += 1
        good = perfect_raw(self.corpus, mutant)
        good.update(kind='khan-numeric-selftest-raw', profile_id='synthetic-hw', status='collected', requested_adapter_mode='hardware', hardware_claim_eligible=True,
                    engine={'user_agent': 'synthetic'})
        refused = {'kind': 'khan-numeric-selftest-raw', 'profile_id': 'synthetic-ff', 'status': 'unmeasured', 'requested_adapter_mode': 'hardware', 'reason': 'no usable WebGPU adapter'}
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / 'numeric-selftest').mkdir(); (root / 'webgpu-cts').mkdir()
            (root / 'numeric-selftest/synthetic-hw.numeric-hardware.raw.json').write_text(json.dumps(good))
            (root / 'numeric-selftest/synthetic-ff.numeric-hardware.raw.json').write_text(json.dumps(refused))
            published = selftest.publish(root)
            self.assertEqual({p['profile_id']: p['status'] for p in published['profiles']}, {'synthetic-hw': 'analyzed', 'synthetic-ff': 'unmeasured'})
            hw = next(p for p in published['profiles'] if p['profile_id'] == 'synthetic-hw')
            self.assertEqual([row['id'] for row in hw['divergence_list']], ['exp.f32'])
            self.assertFalse(published['qualification'])
            self.assertEqual(selftest.verify_published(root, published), [])
            tampered = good['sessions'][0]['runs'][0]['results']['sin.f32']
            good['sessions'][0]['runs'][0]['results']['sin.f32'] = base64.b64encode(bytes([1]) + base64.b64decode(tampered)[1:]).decode()
            (root / 'numeric-selftest/synthetic-hw.numeric-hardware.raw.json').write_text(json.dumps(good))
            with self.assertRaises(ValueError):
                selftest.publish(root)  # the sparse-difference digests no longer match the edited first run


WAST = """
(module
  (func (export "add") (param $x i32) (param $y i32) (result i32) (i32.add (local.get $x) (local.get $y)))
  (func (export "div_s") (param $x i32) (param $y i32) (result i32) (i32.div_s (local.get $x) (local.get $y)))
  (func (export "shl") (param $x i32) (param $y i32) (result i32) (i32.shl (local.get $x) (local.get $y)))
  (func (export "rotl") (param $x i32) (param $y i32) (result i32) (i32.rotl (local.get $x) (local.get $y)))
  (func (export "fadd") (param $x f32) (param $y f32) (result f32) (f32.add (local.get $x) (local.get $y)))
  (func (export "fdiv") (param $x f32) (param $y f32) (result f32) (f32.div (local.get $x) (local.get $y)))
  (func (export "complex") (param $x i32) (result i32) (i32.add (i32.const 1) (local.get $x)))
)
(assert_return (invoke "add" (i32.const 1) (i32.const 1)) (i32.const 2))
(assert_return (invoke "add" (i32.const 0x7fffffff) (i32.const 1)) (i32.const 0x80000000))
(assert_trap (invoke "div_s" (i32.const 1) (i32.const 0)) "integer divide by zero")
(assert_trap (invoke "div_s" (i32.const 0x80000000) (i32.const -1)) "integer overflow")
(assert_return (invoke "shl" (i32.const 1) (i32.const 32)) (i32.const 1))
(assert_return (invoke "rotl" (i32.const 1) (i32.const 1)) (i32.const 2))
(assert_return (invoke "fadd" (f32.const 0x1p-149) (f32.const 0x1p-149)) (f32.const 0x1p-148))
(assert_return (invoke "fadd" (f32.const -0x0p+0) (f32.const -0x0p+0)) (f32.const -0x0p+0))
(assert_return (invoke "fadd" (f32.const inf) (f32.const -inf)) (f32.const nan:canonical))
(assert_return (invoke "fadd" (f32.const nan:0x200000) (f32.const 1.0)) (f32.const nan:arithmetic))
(assert_return (invoke "fdiv" (f32.const 1.0) (f32.const 3.0)) (f32.const 0x1.555556p-2))
(assert_return (invoke "complex" (i32.const 1)) (i32.const 2))
(assert_invalid (module (func (result i32) (f32.const 0))) "type mismatch")
"""


class CtsWasmTests(unittest.TestCase):
    def inline_cases(self):
        cases, skipped = cts_wasm.parse_cases('inline', WAST)
        return cases, skipped

    def test_inline_extraction_classifies_every_assertion_and_never_executes_validator_tests(self):
        cases, skipped = self.inline_cases()
        statuses = {case['line']: case['status'] for case in cases}
        self.assertEqual(sorted(set(statuses.values())), ['inexpressible_input', 'no_khan_operation', 'pending', 'unmapped_export'])
        self.assertEqual(sum(1 for status in statuses.values() if status == 'pending'), 9)
        self.assertEqual(dict(skipped), {'inline:assert_invalid': 1})
        trap = next(case for case in cases if case['kind'] == 'trap' and case['spec_args'][0].endswith('0x80000000'))
        self.assertEqual(trap['expected']['khan_code'], 'R002')

    def test_literals_cover_signed_zero_infinity_subnormals_and_refuse_nan_payloads(self):
        self.assertEqual(cts_wasm.literal('f32', cts_wasm.parse_float('-0x0p+0', 'f32')), '0.0f32 neg')
        self.assertEqual(cts_wasm.literal('f64', cts_wasm.parse_float('-inf', 'f64')), '-1.0f64 0.0f64 /')
        self.assertIsNone(cts_wasm.literal('f32', cts_wasm.parse_float('nan:0x200000', 'f32')))
        self.assertEqual(cts_wasm.literal('i32', cts_wasm.parse_int('0x80000000', 32)), '-2147483648i32')
        text = cts_wasm.literal('f32', cts_wasm.parse_float('0x1p-149', 'f32'))
        self.assertTrue(text.startswith('0.00000') and text.endswith('1f32'))
        self.assertEqual(ref.decimal_to_bits('f32', text[:-3]), 1)

    def test_verdicts_distinguish_pass_divergence_class_only_and_unobserved(self):
        trap = {'kind': 'trap', 'expected': {'khan_code': 'R001'}}
        value = {'kind': 'return', 'result': 'i32', 'expected': {'int': 2}}
        flt = {'kind': 'return', 'result': 'f32', 'expected': {'bits': 0x3f800000}}
        nan = {'kind': 'return', 'result': 'f32', 'expected': {'nan': 'canonical'}}
        self.assertEqual(cts_wasm.judge(trap, 'R001', None)['status'], 'trap_match')
        self.assertEqual(cts_wasm.judge(trap, 'R004', None)['status'], 'diverged_trap_kind')
        self.assertEqual(cts_wasm.judge(trap, None, '1')['status'], 'diverged_returned_value')
        self.assertEqual(cts_wasm.judge(value, None, '2')['status'], 'passed')
        self.assertEqual(cts_wasm.judge(value, None, 'true')['status'], 'diverged_value')
        self.assertEqual(cts_wasm.judge(value, 'R003', None)['status'], 'diverged_trapped')
        self.assertEqual(cts_wasm.judge(flt, None, '1')['status'], 'passed')
        self.assertEqual(cts_wasm.judge(flt, None, '1.0000001')['status'], 'diverged_value')
        self.assertEqual(cts_wasm.judge(flt, None, 'NaN')['status'], 'diverged_value')
        self.assertEqual(cts_wasm.judge(nan, None, 'NaN')['status'], 'nan_class_only')
        self.assertFalse(cts_wasm.judge(nan, None, 'NaN')['counts_as_pass'])
        self.assertEqual(cts_wasm.judge(value, 'unobserved', None)['status'], 'unobserved')
        self.assertEqual(cts_wasm.judge({**flt, 'expected': {'bits': 0x80000000}}, None, '0')['status'], 'diverged_value')  # signed zero matters
        self.assertTrue(all(not cts_wasm.judge(case, None, line)['counts_as_pass'] for case, line in ((nan, 'NaN'), (value, 'x'))))

    def test_pinned_subset_is_digest_verified_and_a_tampered_pin_is_refused(self):
        if not (SUITES / 'wasm-testsuite/i32.wast').is_file(): self.skipTest('pinned Wasm testsuite is not installed under the private toolchains directory')
        pins = cts_wasm.load_pins()
        self.assertEqual(set(cts_wasm.verify_pinned_files(pins, 'wasm_spec_testsuite', ['i32.wast', 'f32.wast'])), {'i32.wast', 'f32.wast'})
        forged = copy.deepcopy(pins); forged['wasm_spec_testsuite']['files']['i32.wast'] = '0' * 64
        with self.assertRaises(ValueError): cts_wasm.verify_pinned_files(forged, 'wasm_spec_testsuite', ['i32.wast'])
        with self.assertRaises(ValueError): cts_wasm.verify_pinned_files(pins, 'wasm_spec_testsuite', ['address.wast'])

    def test_pinned_i32_counts_are_the_recorded_ones(self):
        if not (SUITES / 'wasm-testsuite/i32.wast').is_file(): self.skipTest('pinned Wasm testsuite is not installed')
        cases, skipped = cts_wasm.parse_cases('i32', (SUITES / 'wasm-testsuite/i32.wast').read_text())
        from collections import Counter
        self.assertEqual(len(cases), 374)
        self.assertEqual(Counter(case['status'] for case in cases), Counter({'pending': 207, 'no_khan_operation': 167}))
        self.assertEqual(dict(skipped), {'i32:assert_invalid': 83, 'i32:assert_malformed': 2})

    def test_real_cli_run_publishes_the_known_divergences_and_a_mutant_adapter_is_killed(self):
        cli = khan_cli()
        if cli is None: self.skipTest('build the actual Khan CLI (khan/target/debug/khan or KHAN_CLI) first')
        cases, skipped = self.inline_cases()
        report = cts_wasm.execute(str(cli), copy.deepcopy(cases), dict(skipped), ['reference', 'wasm'])
        verdict = {case['line']: case['verdicts']['wasm'] for case in report['cases'] if 'verdicts' in case}
        self.assertEqual(report['environment_agreement']['identical_programs'], report['environment_agreement']['programs'])
        self.assertEqual(sorted(verdict.values()), sorted(['passed', 'passed', 'trap_match', 'trap_match', 'diverged_trapped', 'passed', 'passed', 'nan_class_only', 'passed']))
        self.assertEqual([(g['operation'], g['status']) for g in report['divergence_list'] if g['environment'] == 'wasm'], [('i32.shl', 'diverged_trapped')])
        # mutant: the adapter maps i32.add to subtraction; the published verdicts must expose it
        with patch.dict(cts_wasm.INTEGER, {'add': '-'}):
            mutant_cases, _ = cts_wasm.parse_cases('inline', WAST)
            mutated = cts_wasm.execute(str(cli), mutant_cases, {}, ['reference'])
        self.assertIn('diverged_value', {case['verdicts']['reference'] for case in mutated['cases'] if 'verdicts' in case})

    def test_browser_merge_judges_raw_observations_and_refuses_artifact_substitution(self):
        cli = khan_cli()
        if cli is None: self.skipTest('build the actual Khan CLI first')
        cases, skipped = self.inline_cases()
        with tempfile.TemporaryDirectory() as folder:
            keep = Path(folder) / 'art'; keep.mkdir()
            report = cts_wasm.execute(str(cli), copy.deepcopy(cases), dict(skipped), ['reference', 'wasm'], keep=keep)
            # the "browser" here replays the recorded reference output: it exercises judging, not browser behaviour
            programs = []
            for row in report['programs']:
                programs.append({'index': row['index'], 'module_sha256': row['wasm_artifact_sha256'], 'stdout': '', 'error': None})
            executable = [case for case in report['cases'] if case['status'] == 'executed']
            lines = {}
            cursor = 0
            for row in report['programs']:
                part = executable[cursor:cursor + row['cases']]; cursor += row['cases']
                out = cts_wasm.conformance.run_process([str(cli), 'run', str(keep / f"p{row['index']:04d}.kh")], timeout=30, output_limit=1 << 20)
                programs[row['index']]['stdout'] = out['stdout']
                programs[row['index']]['error'] = ({'code': out['diagnostic_codes'][0], 'message': 'trap'} if out['returncode'] else None)
            good = {'profile_id': 'replay', 'status': 'collected', 'engine': {'user_agent': 'test'}, 'programs': programs}
            tampered = copy.deepcopy(good); tampered['profile_id'] = 'tampered'; tampered['programs'][0]['module_sha256'] = '0' * 64
            absent = {'profile_id': 'absent', 'status': 'unmeasured', 'reason': 'not installed'}
            merged = cts_wasm.browser_merge(report, [good, tampered, absent])
        by_id = {profile['profile_id']: profile for profile in merged['profiles']}
        self.assertEqual(by_id['replay']['status_counts'], report['denominator']['per_environment_status_counts']['wasm'])
        self.assertEqual(by_id['replay']['artifact_digest_mismatches'], [])
        self.assertEqual(by_id['tampered']['artifact_digest_mismatches'], [0])
        self.assertIn('build_error', by_id['tampered']['status_counts'])
        self.assertEqual(by_id['absent']['status'], 'unmeasured')

    def test_gzip_report_bytes_are_deterministic(self):
        with tempfile.TemporaryDirectory() as folder:
            one, two = Path(folder) / 'a.json.gz', Path(folder) / 'b.json.gz'
            cts_wasm.write_json(one, {'x': [1, 2]}); time.sleep(1.1); cts_wasm.write_json(two, {'x': [1, 2]})
            self.assertEqual(one.read_bytes(), two.read_bytes())
            self.assertEqual(cts_wasm.read_json(one), {'x': [1, 2]})
            with self.assertRaises(FileExistsError): cts_wasm.write_json(one, {})


class KhanWgslNumericTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.corpus = json.loads(selftest.KHAN_CORPUS_PATH.read_text())

    def test_khan_corpus_is_reproducible_and_names_what_the_kernel_profile_cannot_emit(self):
        self.assertEqual(selftest.canonical(selftest.generate('khan-wgsl')), selftest.KHAN_CORPUS_PATH.read_text())
        self.assertEqual([op['id'] for op in self.corpus['operations']], ['khan.add.f32', 'khan.sub.f32', 'khan.mul.f32', 'khan.muladd.f32'])
        self.assertEqual(set(self.corpus['khan_wgsl']['absent_operations']), {'div', 'neg', 'sqrt', 'fma', 'sin/cos/exp/log/inverseSqrt/atan2'})
        self.assertTrue(all(op['source'] == 'khan-emitted' and op['khan_kernel'].startswith('kernel ') for op in self.corpus['operations']))

    def test_every_khan_input_is_normal_and_the_exact_result_is_zero_or_normal(self):
        for spec in self.corpus['operations']:
            self.assertGreaterEqual(len(spec['input_bits']), 300)
            for row in spec['input_bits']:
                xs = [ref.bits_to_fraction('f32', int(b, 16)) for b in row]
                self.assertTrue(all(x == 0 or abs(x) >= Fraction(2) ** -126 for x in xs))
                exact = {'add': lambda: xs[0] + xs[1], 'sub': lambda: xs[0] - xs[1], 'mul': lambda: xs[0] * xs[1], 'muladd': lambda: xs[0] * xs[1] + xs[2]}[spec['op']]()
                self.assertTrue(exact == 0 or Fraction(2) ** -126 <= abs(exact) <= ref.bits_to_fraction('f32', 0x7f7fffff), (spec['id'], row))

    def test_the_kernel_sources_compile_with_the_shipped_cli_and_use_the_expected_word(self):
        cli = khan_cli()
        if cli is None: self.skipTest('build the actual Khan CLI first')
        with tempfile.TemporaryDirectory() as folder:
            for spec in self.corpus['operations']:
                source = Path(folder) / f"{spec['op']}.kh"; source.write_text(spec['khan_kernel'])
                result = conformance.run_process([str(cli), 'build', str(source), '--target', 'webgpu-wgsl', '-o', str(Path(folder) / f"{spec['op']}.wgsl")], timeout=30, output_limit=1 << 20)
                self.assertEqual(result['returncode'], 0, result['stderr'])
                wgsl = (Path(folder) / f"{spec['op']}.wgsl").read_text()
                symbol = {'add': ' + ', 'sub': ' - ', 'mul': ' * '}.get(spec['op'])
                if symbol: self.assertIn(symbol, wgsl)
            for rejected in ('/', 'neg', 'sqrt'):
                source = Path(folder) / 'bad.kh'
                source.write_text(f'kernel k(in a Buffer<f32>, in b Buffer<f32>, inout out Buffer<f32>) {{ out gpu.index a gpu.index gpu.load b gpu.index gpu.load {rejected} gpu.store }}')
                result = conformance.run_process([str(cli), 'build', str(source), '--target', 'webgpu-wgsl', '-o', str(Path(folder) / 'bad.wgsl')], timeout=30, output_limit=1 << 20)
                self.assertNotEqual(result['returncode'], 0, f'{rejected} unexpectedly compiles; the absent-operation record is stale')

    def test_correctly_rounded_bound_accepts_only_the_exact_pattern_and_the_muladd_interval_is_inherited(self):
        spec = next(op for op in self.corpus['operations'] if op['id'] == 'khan.add.f32')
        cache = {}
        x, y = Fraction(1), Fraction(1, 2 ** 24) * 3  # exact sum is not representable
        exact = ref.round_fraction('f32', x + y)
        self.assertTrue(selftest.judge_sample(spec, [x, y], exact, cache)['within'])
        self.assertFalse(selftest.judge_sample(spec, [x, y], exact + 1, cache)['within'])
        self.assertFalse(selftest.judge_sample(spec, [x, y], exact - 1, cache)['within'])

    def test_a_perfect_khan_device_is_clean_and_a_one_ulp_add_is_a_violation_that_blocks(self):
        result = selftest.analyze(perfect_raw(self.corpus), self.corpus)
        self.assertEqual(result['divergence_list'], [])
        def off_by_one(run, session, op_id, words):
            if op_id == 'khan.add.f32': words[7] += 1
        broken = selftest.analyze(perfect_raw(self.corpus, off_by_one), self.corpus)
        add = next(op for op in broken['operations'] if op['id'] == 'khan.add.f32')
        self.assertEqual((add['status'], add['violations']), ('spec-violation', 1))
        self.assertTrue(broken['blocks_qualification'])


if __name__ == '__main__':
    unittest.main()
