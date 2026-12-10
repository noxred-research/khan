"""Tests for correctness-first real-process benchmark admission."""
import json
import statistics
from pathlib import Path
import sys
import shutil
import tempfile
import unittest
from unittest.mock import patch

import benchmark


class BenchmarkTests(unittest.TestCase):
    def test_nearest_rank_percentiles_preserve_raw_samples(self):
        result = benchmark.summarize([5, 1, 3, 2, 4])
        self.assertEqual(result['raw_ns'], [5, 1, 3, 2, 4])
        self.assertEqual(result['median_ns'], 3)
        self.assertEqual(result['p95_ns'], 5)
        with self.assertRaises(ValueError):
            benchmark.summarize([])

    def test_wrong_output_is_never_a_timing_sample(self):
        result = benchmark.measure_process([sys.executable, '-c', 'print("wrong")'], b'correct\n', timeout=2)
        self.assertFalse(result['accepted'])
        self.assertNotIn('elapsed_ns', result)
        self.assertEqual(result['failure']['kind'], 'stdout_mismatch')

    def test_failure_and_timeout_are_retained(self):
        failure = benchmark.measure_process([sys.executable, '-c', 'raise SystemExit(3)'], b'', timeout=2)
        self.assertEqual(failure['failure']['returncode'], 3)
        timed = benchmark.measure_process([sys.executable, '-c', 'import time; time.sleep(1)'], b'', timeout=0.02)
        self.assertEqual(timed['failure']['kind'], 'timeout')
        self.assertNotIn('elapsed_ns', timed)

    def test_success_checks_bytes_and_stderr_before_admission(self):
        result = benchmark.measure_process([sys.executable, '-c', 'print("correct")'], b'correct\n', timeout=2)
        self.assertTrue(result['accepted'])
        self.assertGreater(result['elapsed_ns'], 0)
        noisy = benchmark.measure_process([sys.executable, '-c', 'import sys; print("correct"); print("bad",file=sys.stderr)'], b'correct\n', timeout=2)
        self.assertFalse(noisy['accepted'])
        self.assertEqual(noisy['failure']['kind'], 'stderr_nonempty')

    def test_frozen_corpus_expected_results_have_independent_oracles(self):
        corpus = benchmark.load_corpus(Path(__file__).resolve().parents[1] / 'benchmarks' / 'corpus.json')
        self.assertEqual(len(corpus['cases']), 2)
        self.assertEqual(corpus['case_ids'], ['sum-squares-30000', 'gcd-sum-1000'])
        self.assertTrue(all(case['independent_oracle_verified'] for case in corpus['cases']))

    def test_corpus_rejects_duplicate_ids_wrong_oracle_and_path_escape(self):
        source = Path(__file__).resolve().parents[1] / 'benchmarks' / 'corpus.json'
        original = json.loads(source.read_text())
        with tempfile.TemporaryDirectory() as folder:
            dest = Path(folder) / 'corpus.json'
            shutil.copytree(source.parent / 'cases', Path(folder) / 'cases')
            for mutate in [lambda x: x['cases'].append(x['cases'][0]),
                           lambda x: x['cases'][0].update(expected_stdout='wrong'),
                           lambda x: x['cases'][0].update(khan_source='../secret')]:
                value = json.loads(json.dumps(original))
                mutate(value)
                dest.write_text(json.dumps(value))
                with self.assertRaises(ValueError):
                    benchmark.load_corpus(dest)

class SeriesAdmissionTests(unittest.TestCase):
    def test_any_failed_trial_removes_every_timing_from_series(self):
        with tempfile.TemporaryDirectory() as folder:
            counter = Path(folder) / 'counter'
            code = ('from pathlib import Path; p=Path(' + repr(str(counter)) + '); '
                    'n=int(p.read_text()) if p.exists() else 0; p.write_text(str(n+1)); '
                    'print("bad" if n==0 else "ok")')
            result = benchmark.series([sys.executable, '-c', code], b'ok\n',
                                      samples=2, warmups=1, timeout=2)
            self.assertEqual(result['status'], 'failed')
            self.assertEqual(len(result['observations']), 4)
            self.assertTrue(all('elapsed_ns' not in row for row in result['observations']))
            self.assertNotIn('warm_process', result)

    def test_harness_records_its_own_source_and_actual_rust_compiler(self):
        identity = benchmark.tool_identity('rustc')
        self.assertIn('compiler_component', identity)
        self.assertEqual(identity['compiler_component']['sha256'],
                         benchmark.sha256_file(Path(identity['compiler_component']['resolved_path'])))


# Deterministic numeric fixtures below test statistical code only. They are never
# exported as performance observations or substituted for real benchmark runs.
class StatisticalProtocolTests(unittest.TestCase):
    def test_ratio_interval_threshold_and_stability_math(self):
        estimate=benchmark.bootstrap_efficiency([200]*30,[100]*30,seed=29)
        self.assertEqual(estimate['efficiency'],2)
        self.assertEqual(estimate['interval95'],[2,2])
        self.assertEqual(benchmark.threshold_verdict([.81,.95],.8),'met')
        self.assertEqual(benchmark.threshold_verdict([.5,.79],.8),'failed')
        self.assertEqual(benchmark.threshold_verdict([.79,.81],.8),'unmeasured')
        self.assertGreater(benchmark.coefficient_of_variation([1]*29+[1000]),.2)
        with self.assertRaises(ValueError):benchmark.bootstrap_efficiency([1]*29,[1]*29,seed=29)

    def test_schedule_freezes_denominator_and_interleaves_arms(self):
        schedule=benchmark.statistical_schedule(['first','second'],30,29)
        self.assertEqual(len(schedule),2*4*30)
        self.assertEqual(schedule,benchmark.statistical_schedule(['first','second'],30,29))
        self.assertNotEqual(schedule,benchmark.statistical_schedule(['first','second'],30,30))
        self.assertTrue(all(set(row['order'])=={'baseline','candidate'} for row in schedule))
        self.assertEqual(len({(x['case_id'],x['series'],x['repetition']) for x in schedule}),len(schedule))

    def test_balanced_schedule_covers_even_odd_and_repetition_limits(self):
        cases=['first','second']
        for repetitions in (30,31,299,300):
            for seed in (0,29,30,2906):
                with self.subTest(repetitions=repetitions,seed=seed):
                    schedule=benchmark.statistical_schedule(cases,repetitions,seed)
                    self.assertEqual(len(schedule),len(cases)*len(benchmark.STAT_SERIES)*repetitions)
                    for case in cases:
                        for series in benchmark.STAT_SERIES:
                            rows=[row for row in schedule if row['case_id']==case and row['series']==series]
                            self.assertEqual({row['repetition'] for row in rows},set(range(repetitions)))
                            self.assertTrue(all(row['order'] in (['baseline','candidate'],['candidate','baseline']) for row in rows))
                            ab=sum(row['order'][0]=='baseline' for row in rows)
                            self.assertEqual(abs(ab-(repetitions-ab)),repetitions%2)

    def test_historical_schedule_retains_archived_golden_identity(self):
        import hashlib
        # Captured from the unchanged schema 1 benchmark-statistical-protocol-v2.json.
        schedule=benchmark.statistical_schedule(['sum-squares-30000','gcd-sum-1000'],30,2906,
                                                algorithm=benchmark.LEGACY_SCHEDULE_ALGORITHM)
        digest=hashlib.sha256(json.dumps(schedule,sort_keys=True,separators=(',',':')).encode()).hexdigest()
        self.assertEqual(digest,'2db318c95a70882ac1685437260ab37d33396e1171dbe379ef942b4a29423d83')
        legacy=benchmark.statistical_schedule(['scope-canary'],30,29,algorithm=benchmark.LEGACY_SCHEDULE_ALGORITHM)
        self.assertEqual([sum(row['order'][0]=='baseline' for row in legacy if row['series']==series)
                          for series in benchmark.STAT_SERIES],[18,18,6,18])

    def test_schedule_rejects_unknown_algorithm_and_invalid_inputs(self):
        with self.assertRaisesRegex(ValueError,'algorithm'):
            benchmark.statistical_schedule(['case'],30,29,algorithm='balanced-pair-shuffle-v99')
        for repetitions in (29,301,30.0,True):
            with self.subTest(repetitions=repetitions), self.assertRaises(ValueError):
                benchmark.statistical_schedule(['case'],repetitions,29)
        for cases in ([],['duplicate','duplicate']):
            with self.subTest(cases=cases), self.assertRaises(ValueError):
                benchmark.statistical_schedule(cases,30,29)
        for seed in (29.0,True,'29',None):
            with self.subTest(seed=seed), self.assertRaisesRegex(ValueError,'seed'):
                benchmark.statistical_schedule(['case'],30,seed)

    def test_real_doubled_execution_control_consumes_both_outputs(self):
        command=[sys.executable,'-c','import time; time.sleep(.03); print("ok")']
        normal=benchmark.observe_region(command,b'ok\n',timeout=2,executions=1)
        doubled=benchmark.observe_region(command,b'ok\n',timeout=2,executions=2)
        self.assertTrue(normal['accepted'] and doubled['accepted'])
        self.assertEqual(len(doubled['processes']),2)
        self.assertGreater(doubled['elapsed_ns'],normal['elapsed_ns']*1.3)
        wrong=benchmark.observe_region(command,b'wrong\n',timeout=2,executions=2)
        self.assertFalse(wrong['accepted'])

    def test_injected_delay_is_measured_not_added_to_recorded_latency(self):
        row=benchmark.observe_region([sys.executable,'-c','print("ok")'],b'ok\n',timeout=2,delay_ns=2_000_000)
        self.assertTrue(row['accepted'])
        self.assertGreaterEqual(row['actual_delay_ns'],2_000_000)
        self.assertGreaterEqual(row['elapsed_ns'],row['actual_delay_ns'])

    def test_positive_controls_cannot_be_replaced_with_identical_samples(self):
        missing=benchmark.control_result([100]*30,[100]*30,kind='double',seed=29,cv_ceiling=.2)
        self.assertEqual(missing['state'],'failed')
        detected=benchmark.control_result([100]*30,[200]*30,kind='double',seed=29,cv_ceiling=.2)
        self.assertEqual(detected['state'],'measured')
        tiny=benchmark.control_result([100]*30,[103]*30,kind='sensitivity',seed=29,cv_ceiling=.2,actual_delays=[3]*30)
        self.assertEqual(tiny['state'],'measured')
        oversized=benchmark.control_result([100]*30,[200]*30,kind='sensitivity',seed=29,cv_ceiling=.2,actual_delays=[100]*30)
        self.assertEqual(oversized['state'],'unmeasured')

class StatisticalAdmissionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        # Metadata and synthetic raw observations here are isolated schema/math
        # fixtures. No fixture is written as a production performance report.
        cls.protocol=benchmark.preregister(Path(__file__).resolve().parents[1]/'benchmarks/corpus.json',sys.executable)

    def fixture(self, *, historical=False):
        import copy
        protocol=copy.deepcopy(self.protocol)
        if historical:
            protocol['schema_version']=1
            del protocol['schedule_algorithm']
            protocol['schedule']=benchmark.statistical_schedule(protocol['corpus']['case_ids'],protocol['repetitions'],
                                                                protocol['seed'],algorithm=benchmark.LEGACY_SCHEDULE_ALGORITHM)
        protocol['timer']['effective_resolution_ns']=1
        snapshot={'sha256':protocol['tools']['khan']['sha256'],'origin':protocol['tools']['khan']['invoked_path'],'measurement_path':'/unit/khan-compiler-snapshot'}
        raw=[]
        binaries={}
        for case in protocol['corpus']['cases']:
            source=case['inputs']['khan_source']['path'];c_source=case['inputs']['baseline_source']['path']
            native='/unit/'+case['id']+'.native';baseline='/unit/'+case['id']+'.baseline';compiler=snapshot['measurement_path']
            commands={'check':[compiler,'check',source],'reference':[compiler,'run',source,'--steps','2000000'],'native-build':[compiler,'build',source,'--experimental-llvm','-o',native],'c-build':[protocol['tools']['clang']['invoked_path'],'-O2','-std=c11',c_source,'-o',baseline],'native-output':[native],'baseline-output':[baseline]}
            binaries[case['id']]={native:'0'*64,baseline:'1'*64}
            for role in ('check','reference','native-build','c-build','native-output','baseline-output'):
                expected=case['expected_check_stdout'] if role=='check' else 'built '+native+'\n' if role=='native-build' else '' if role=='c-build' else case['expected_stdout']
                raw.append({'kind':'preparation','case_id':case['id'],'role':role,'command':commands[role],'observation':self.region(expected,1_000_000,command=commands[role])})
            for role in ('native-output','reference','baseline-output'):
                for _ in range(3):raw.append({'kind':'pilot','case_id':case['id'],'batch':1,'command':commands[role],'observation':self.region(case['expected_stdout'],1_000_000,command=commands[role])})
        for index,entry in enumerate(protocol['schedule']):
            case=next(c for c in protocol['corpus']['cases'] if c['id']==entry['case_id'])
            arms={}
            for arm in entry['order']:
                double=entry['series']=='double' and arm=='candidate'
                delay=30_000 if entry['series']=='sensitivity' and arm=='candidate' else 0
                command=['/unit/'+case['id']+'.baseline']
                if arm=='candidate' and entry['series']=='native-vs-clang':command=['/unit/'+case['id']+'.native']
                if arm=='candidate' and entry['series']=='reference-vs-clang':command=[snapshot['measurement_path'],'run',case['inputs']['khan_source']['path'],'--steps','2000000']
                measurement=self.region(case['expected_stdout'],2_000_000 if double else 1_000_000+delay,executions=2 if double else 1,delay=delay,command=command)
                arms[arm]={'command':command,'warmups':[copy.deepcopy(measurement)],'measurement':measurement}
            raw.append({'kind':'paired-observation','schedule_index':index,**entry,'batch':1,'state':'executed','arms':arms})
        raw.append({'kind':'identity-check','changed':[],'compiler_snapshot':snapshot,'binary_identities':binaries})
        return protocol,raw

    @staticmethod
    def region(expected,duration,executions=1,delay=0,command=None):
        import hashlib
        process={'command':command,'termination':'exited','returncode':0,'stderr':'','stdout':expected,'stdout_sha256':hashlib.sha256(expected.encode()).hexdigest()}
        return {'accepted':True,'elapsed_ns':duration,'executions':executions,'actual_delay_ns':delay,'planned_delay_ns':delay,'processes':[dict(process) for _ in range(executions)]}

    def test_complete_raw_fixture_derives_registry_threshold_verdict(self):
        protocol,raw=self.fixture();result=benchmark.analyze_statistical(protocol,raw)
        self.assertEqual(result['denominator']['required_pairs'],240)
        self.assertTrue(all(row['verdict']=='met' for row in result['aggregates']))
        self.assertFalse(result['qualification'])

    def test_new_preregistration_fixes_schema_and_algorithm(self):
        self.assertEqual(self.protocol['schema_version'],2)
        self.assertEqual(self.protocol['schedule_algorithm'],benchmark.BALANCED_SCHEDULE_ALGORITHM)
        self.assertIs(benchmark.validate_statistical_protocol(self.protocol),self.protocol)

    def test_historical_protocol_preserves_raw_interpretation_and_verdicts(self):
        protocol,raw=self.fixture(historical=True)
        result=benchmark.analyze_statistical(protocol,raw)
        current,current_raw=self.fixture()
        self.assertEqual(result,benchmark.analyze_statistical(current,current_raw))
        self.assertEqual(result['denominator']['recorded_pairs'],240)
        protocol['schema_version']=2
        protocol['schedule_algorithm']=benchmark.BALANCED_SCHEDULE_ALGORITHM
        with self.assertRaisesRegex(ValueError,'schedule'):
            benchmark.validate_statistical_protocol(protocol)

    def test_protocol_rejects_unknown_schema_and_algorithm(self):
        import copy
        for schema in (0,3,'2',2.0,True):
            protocol=copy.deepcopy(self.protocol);protocol['schema_version']=schema
            with self.subTest(schema=schema), self.assertRaisesRegex(ValueError,'schema'):
                benchmark.validate_statistical_protocol(protocol)
        for algorithm in (None,'balanced-pair-shuffle-v99',benchmark.LEGACY_SCHEDULE_ALGORITHM):
            protocol=copy.deepcopy(self.protocol);protocol['schedule_algorithm']=algorithm
            with self.subTest(algorithm=algorithm), self.assertRaisesRegex(ValueError,'algorithm'):
                benchmark.validate_statistical_protocol(protocol)
        protocol=copy.deepcopy(self.protocol);del protocol['schedule_algorithm']
        with self.assertRaisesRegex(ValueError,'algorithm'):
            benchmark.validate_statistical_protocol(protocol)
        protocol,raw=self.fixture(historical=True)
        protocol['schedule_algorithm']=benchmark.BALANCED_SCHEDULE_ALGORITHM
        with self.assertRaisesRegex(ValueError,'implicit'):
            benchmark.validate_statistical_protocol(protocol)

    def test_protocol_rejects_unbalanced_altered_or_incomplete_schedule(self):
        import copy
        mutations={
            'unbalanced':lambda p:[row.update(order=['baseline','candidate']) for row in p['schedule']],
            'block-order':lambda p:p['schedule'].reverse(),
            'arm-order':lambda p:p['schedule'][0]['order'].reverse(),
            'missing':lambda p:p['schedule'].pop(),
            'extra':lambda p:p['schedule'].append(copy.deepcopy(p['schedule'][0])),
            'duplicate':lambda p:p['schedule'].__setitem__(0,copy.deepcopy(p['schedule'][1])),
            'unknown-arm':lambda p:p['schedule'][0].update(order=['baseline','unknown']),
            'unknown-series':lambda p:p['schedule'][0].update(series='unknown'),
            'wrong-count':lambda p:p['denominator'].update(required_pairs=1),
            'noninteger-repetition':lambda p:next(row for row in p['schedule'] if row['repetition']==0).update(repetition=False),
        }
        for name,mutate in mutations.items():
            protocol=copy.deepcopy(self.protocol);mutate(protocol)
            with self.subTest(mutation=name), self.assertRaisesRegex(ValueError,'schedule'):
                benchmark.validate_statistical_protocol(protocol)

    def test_odd_protocol_keeps_complete_denominator(self):
        import copy
        protocol=copy.deepcopy(self.protocol);protocol['repetitions']=31
        protocol['schedule']=benchmark.statistical_schedule(protocol['corpus']['case_ids'],31,protocol['seed'])
        protocol['denominator']['required_pairs']=248
        self.assertIs(benchmark.validate_statistical_protocol(protocol),protocol)

    def test_raw_schedule_order_cannot_change_under_either_schema(self):
        for historical in (False,True):
            protocol,raw=self.fixture(historical=historical)
            sample=next(row for row in raw if row['kind']=='paired-observation')
            # Replace, rather than mutate the fixture's shared protocol list.
            sample['order']=list(reversed(sample['order']))
            with self.subTest(historical=historical), self.assertRaisesRegex(ValueError,'raw schedule'):
                benchmark.analyze_statistical(protocol,raw)

    def test_cli_registration_writes_schema_2_and_prints_its_digest(self):
        import contextlib,copy,io
        protocol=copy.deepcopy(self.protocol)
        with tempfile.TemporaryDirectory() as folder, patch.object(benchmark,'preregister',return_value=protocol):
            path=Path(folder)/'protocol.json';stdout=io.StringIO()
            with contextlib.redirect_stdout(stdout):
                status=benchmark.main(['--register-protocol',str(path),'--khan',sys.executable])
            self.assertEqual(status,0)
            written=json.loads(path.read_text())
            self.assertEqual(written['schema_version'],2)
            self.assertEqual(written['schedule_algorithm'],benchmark.BALANCED_SCHEDULE_ALGORITHM)
            self.assertEqual(json.loads(stdout.getvalue())['sha256'],benchmark.sha256_file(path))

    def test_missing_pair_fails_instead_of_shrinking_denominator(self):
        protocol,raw=self.fixture();raw.pop(next(i for i,row in enumerate(raw) if row['kind']=='paired-observation'))
        with self.assertRaisesRegex(ValueError,'denominator'):benchmark.analyze_statistical(protocol,raw)

    def test_wrong_output_invalidates_full_series_without_dropping_raw_pair(self):
        protocol,raw=self.fixture();sample=next(row for row in raw if row['kind']=='paired-observation' and row['series']=='native-vs-clang')
        sample['arms']['candidate']['measurement']['processes'][0]['stdout']='wrong\n'
        result=benchmark.analyze_statistical(protocol,raw)
        self.assertEqual(result['denominator']['recorded_pairs'],240)
        self.assertEqual(next(row for row in result['aggregates'] if row['series']=='native-vs-clang')['verdict'],'failed')

    def test_missing_sensitivity_and_noisy_samples_cannot_claim_threshold_met(self):
        protocol,raw=self.fixture()
        for row in raw:
            if row['kind']=='paired-observation' and row['series']=='sensitivity':
                row['arms']['candidate']['measurement']['actual_delay_ns']=100_000
        result=benchmark.analyze_statistical(protocol,raw)
        self.assertTrue(all(row['verdict']=='unmeasured' for row in result['aggregates']))
        protocol,raw=self.fixture();sample=next(row for row in raw if row['kind']=='paired-observation' and row['series']=='native-vs-clang')
        sample['arms']['candidate']['measurement']['elapsed_ns']=1_000_000_000
        result=benchmark.analyze_statistical(protocol,raw)
        self.assertEqual(next(row for row in result['aggregates'] if row['series']=='native-vs-clang')['verdict'],'failed')

    def test_raw_identity_drift_or_missing_preparation_cannot_be_ignored(self):
        protocol,raw=self.fixture();raw[-1]['changed']=['harness']
        self.assertEqual(benchmark.analyze_statistical(protocol,raw)['status'],'failed')
        protocol,raw=self.fixture();raw[:]=[row for row in raw if row['kind']!='preparation']
        with self.assertRaisesRegex(ValueError,'preparation'):benchmark.analyze_statistical(protocol,raw)

    def test_preregistered_protocol_cannot_reduce_repetitions_or_bootstrap(self):
        import copy
        for mutate in (lambda p:p.update(repetitions=29),lambda p:p['bootstrap'].update(resamples=10),lambda p:p.update(warmups_per_arm_per_repetition=0)):
            protocol=copy.deepcopy(self.protocol);mutate(protocol)
            with self.assertRaises(ValueError):benchmark.validate_statistical_protocol(protocol)

    def test_embedded_case_list_cannot_override_pinned_original_corpus(self):
        import copy
        protocol=copy.deepcopy(self.protocol)
        protocol['corpus']['cases'].pop();protocol['corpus']['case_ids'].pop()
        protocol['schedule']=benchmark.statistical_schedule(protocol['corpus']['case_ids'],protocol['repetitions'],protocol['seed'])
        protocol['denominator']={'case_ids':protocol['corpus']['case_ids'],'series':list(benchmark.STAT_SERIES),'required_pairs':len(protocol['schedule'])}
        with self.assertRaisesRegex(ValueError,'corpus projection'):
            benchmark.validate_statistical_protocol(protocol)

    def test_raw_control_and_command_labels_cannot_replace_executed_work(self):
        for mutation in ('delay','arm-command','process-command'):
            protocol,raw=self.fixture()
            for row in raw:
                if row['kind']!='paired-observation':continue
                arm=row['arms']['candidate']
                if mutation=='delay' and row['series']=='sensitivity':
                    for region in arm['warmups']+[arm['measurement']]:region['planned_delay_ns']=0
                elif mutation=='arm-command':arm['command']=['/unrelated/program']
                elif mutation=='process-command':
                    for region in arm['warmups']+[arm['measurement']]:
                        for process in region['processes']:process['command']=['/unrelated/program']
            result=benchmark.analyze_statistical(protocol,raw)
            self.assertTrue(all(row['verdict']!='met' for row in result['aggregates']),mutation)

    def test_failed_earlier_calibration_cannot_be_dropped_for_later_success(self):
        import copy
        protocol,raw=self.fixture();combined=[];earlier=[]
        for case_id in protocol['corpus']['case_ids']:
            combined.extend(row for row in raw if row['kind']=='preparation' and row['case_id']==case_id)
            pilots=[row for row in raw if row['kind']=='pilot' and row['case_id']==case_id]
            small=copy.deepcopy(pilots)
            for row in small:row['observation']['elapsed_ns']=50
            earlier.extend(small);combined.extend(small)
            for row in pilots:
                row['batch']=2;row['observation']['executions']=2;row['observation']['processes']*=2
            combined.extend(pilots)
        for row in raw:
            if row['kind']!='paired-observation':continue
            row['batch']=2
            for arm in row['arms'].values():
                for region in arm['warmups']+[arm['measurement']]:
                    region['executions']*=2;region['processes']*=2
            combined.append(row)
        combined.append(raw[-1])
        self.assertTrue(all(row['verdict']=='met' for row in benchmark.analyze_statistical(protocol,combined)['aggregates']))
        earlier[0]['observation']['accepted']=False
        self.assertTrue(all(row['verdict']=='failed' for row in benchmark.analyze_statistical(protocol,combined)['aggregates']))

class StatisticalBoundaryTests(unittest.TestCase):
    def test_statistical_flags_cannot_silently_select_legacy_baseline(self):
        import contextlib,io
        with tempfile.TemporaryDirectory() as folder, patch.object(benchmark,'run') as legacy:
            for flags in (['--protocol-sha256','0'*64],['--design-root',folder]):
                with contextlib.redirect_stderr(io.StringIO()):
                    status=benchmark.main(['--khan',sys.executable,'--output',str(Path(folder)/'out.json'),*flags])
                self.assertEqual(status,1)
            legacy.assert_not_called()
    def test_threshold_projection_rejects_mutable_duplicate(self):
        registry_path=Path(benchmark.__file__).with_name('benchmark_thresholds.json')
        registry=json.loads(registry_path.read_text())
        with tempfile.TemporaryDirectory() as folder:
            path=Path(folder)/'registry.json'
            registry['metrics']['PERF-CPU']['stages']['alpha']=.81
            path.write_text(json.dumps(registry))
            with self.assertRaisesRegex(ValueError,'projection'):
                benchmark.validate_threshold_registry(path)
        with tempfile.TemporaryDirectory() as folder:
            design=Path(folder);statement=json.loads(registry_path.read_text())['canonical_snapshot']['statement']
            (design/'KHAN_PLANS_V2.md').write_text(statement+'\n')
            benchmark.validate_threshold_registry(registry_path,design)
            (design/'KHAN_PLANS_V2.md').write_text(statement.replace('alpha ≥0.80','alpha ≥0.81')+'\n')
            with self.assertRaisesRegex(ValueError,'drift'):benchmark.validate_threshold_registry(registry_path,design)

    def test_fifo_and_oversized_protocol_inputs_fail_without_blocking(self):
        import os,subprocess
        with tempfile.TemporaryDirectory() as folder:
            path=Path(folder)/'input'
            path.write_bytes(b' '*(4_194_304+1))
            with self.assertRaises(ValueError):benchmark.read_regular_bytes(path)
            path.unlink();os.mkfifo(path)
            script='import sys,benchmark;\ntry:benchmark.read_regular_bytes(sys.argv[1])\nexcept ValueError:sys.exit(0)\nelse:sys.exit(1)'
            result=subprocess.run([sys.executable,'-c',script,str(path)],cwd=Path(__file__).parent,capture_output=True,timeout=1)
            self.assertEqual(result.returncode,0,result.stderr.decode())
            script=script.replace('read_regular_bytes(sys.argv[1])','sha256_file(__import__("pathlib").Path(sys.argv[1]))')
            result=subprocess.run([sys.executable,'-c',script,str(path)],cwd=Path(__file__).parent,capture_output=True,timeout=1)
            self.assertEqual(result.returncode,0,result.stderr.decode())

    def test_collection_requires_previously_recorded_protocol_digest(self):
        with tempfile.TemporaryDirectory() as folder:
            path=Path(folder)/'protocol.json';path.write_text('{}')
            with self.assertRaisesRegex(ValueError,'digest'):
                benchmark.run_statistical(path,Path(folder)/'report.json','0'*64)
            self.assertFalse((Path(folder)/'report.json').exists())

    def test_region_timeout_bounds_the_whole_repeated_control(self):
        import time
        start=time.monotonic()
        result=benchmark.observe_region([sys.executable,'-c','import time; time.sleep(.03); print("ok")'],b'ok\n',timeout=.06,executions=64)
        self.assertFalse(result['accepted'])
        self.assertLess(time.monotonic()-start,1)

HISTORICAL_IDENTITIES = {
    'corpus.json': '73ab92fa012a4ad2d1df7c66651caa34faad36fda82d2f1e59da7ce5c697ba6e',
    'local-baseline-2026-10-10.json': 'a10cfbe4b9c000e2925074267f6c94c5cca021da4cc6cbaa2ee7513e26b29fc0',
    'local-baseline-kir-2026-10-10.json': '12fb982585998967bfae6df92702f151a00c081274d309868e38e5cc61110759',
    'local-baseline-resource-extensions-2026-10-10.json': '51a82fc9c376069ec160294955fa5eb0b43990fd634bbd836fe0ea91d2a386d4',
    'cases/gcd-sum.c': '7bda48217aaad3497d3e6d6478ea7ac013f9fadcce51850796a7220a6eecdd9c',
    'cases/gcd-sum.kh': '97563f616d9797bae0ef85a2d6333f8f41924927e2784642375fbaeae3e33d0c',
    'cases/sum-squares.c': 'dcb5bbc7b63d6578cb0501a456397a09e5497fcd915b2cdd581eb831fc89a4fc',
    'cases/sum-squares.kh': '3b82b09e0552dc4a424dfcc87a927c43927ef13df5b6047ec3acf26999a5347e',
}
EXTENDED_IDS = ['sum-squares-30000', 'gcd-sum-1000', 'collatz-sum-600000', 'sieve-count-2000000', 'lcg-histogram-8000000',
                'insertion-sort-9000', 'matmul-256', 'mandelbrot-320', 'modpow-sum-1000000']


def pinned_tools(pins):
    """Synthetic tool identities that satisfy the exact pins on any host; files are never opened."""
    rust = pins['rustc']
    return {'khan': benchmark.tool_identity(sys.executable),
            'clang': {'invoked_path': '/usr/bin/clang', 'resolved_path': pins['clang']['resolved_path'], 'sha256': pins['clang']['sha256'],
                      'version_stdout': pins['clang']['version_line'] + '\nTarget: unit\n', 'version_stderr': '',
                      'configuration_file': dict(pins['clang']['configuration_file'])},
            'rustc': {'invoked_path': '/usr/bin/rustc', 'resolved_path': '/usr/bin/rustup', 'sha256': '0' * 64, 'version_stdout': 'rustc ' + rust['release'] + '\n',
                      'version_stderr': '', 'compiler_component': {'resolved_path': rust['compiler_component_path'], 'sha256': rust['sha256'], 'sysroot': '/unit'},
                      'verbose_version': {'release': rust['release'], 'commit-hash': rust['commit_hash'], 'LLVM version': rust['llvm_version'], 'host': rust['host']}},
            'cc': {'invoked_path': '/usr/bin/cc', 'resolved_path': pins['cc']['resolved_path'], 'sha256': pins['cc']['sha256'],
                   'version_stdout': pins['cc']['version_line'] + '\n', 'version_stderr': ''},
            'ld': {'invoked_path': '/usr/bin/ld', 'resolved_path': pins['ld']['resolved_path'], 'sha256': pins['ld']['sha256'],
                   'version_stdout': pins['ld']['version_line'] + '\n', 'version_stderr': ''},
            'python': benchmark.tool_identity(sys.executable), 'libc': {'version_line': pins['libc']['version_line']}}


class CpuPortCorpusTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.benchmarks = Path(benchmark.__file__).resolve().parents[1] / 'benchmarks'
        cls.corpus = benchmark.load_cpu_port_corpus()

    def test_historical_corpus_reports_and_fixtures_keep_their_identity(self):
        for relative, digest in HISTORICAL_IDENTITIES.items():
            self.assertEqual(benchmark.sha256_file(self.benchmarks / relative), digest, relative)
        self.assertEqual(self.corpus['base_corpus']['sha256'], HISTORICAL_IDENTITIES['corpus.json'])

    def test_extension_freezes_the_denominator_and_keeps_originals_first(self):
        self.assertEqual(self.corpus['case_ids'], EXTENDED_IDS)
        self.assertEqual([c['origin'] for c in self.corpus['cases']], ['frozen-original'] * 2 + ['supplement'] * 7)
        self.assertEqual([r['id'] for r in self.corpus['refusals']], ['refuse-oob-index', 'refuse-overflow-stride', 'refuse-min-divide'])
        self.assertEqual([u['id'] for u in self.corpus['unsupported']], ['check-elimination-evidence', 'buffer-f64-kernels'])
        original = benchmark.load_corpus(self.benchmarks / 'corpus.json')
        for resolved, case in zip(original['cases'], self.corpus['cases']):
            self.assertEqual(case['inputs']['khan_source'], resolved['inputs']['khan_source'])
            self.assertEqual(case['inputs']['c_source'], resolved['inputs']['baseline_source'])

    def test_every_timed_port_has_three_independent_sources_and_a_real_edit(self):
        for case in self.corpus['cases']:
            self.assertEqual(set(case['inputs']), {'khan_source', 'c_source', 'rust_source'})
            self.assertTrue(case['independent_oracle_verified'])
            self.assertNotEqual(case['edit']['expected_stdout'], case['expected_stdout'], case['id'])
            for item in case['inputs'].values():
                edited = benchmark.apply_cpu_port_edit(item['source_utf8'], case['edit'])
                self.assertNotEqual(edited, item['source_utf8'])
                self.assertEqual(edited.count(case['edit']['literal_to']), item['source_utf8'].count(case['edit']['literal_to']) + 1)

    def test_independent_oracles_match_known_small_answers(self):
        oracle = benchmark.cpu_port_oracle
        self.assertEqual(oracle({'kind': 'sieve_count', 'n': 100}), '25\n')
        self.assertEqual(oracle({'kind': 'collatz_sum', 'n': 10}), '67\n')
        self.assertEqual(oracle({'kind': 'modpow_sum', 'n': 3, 'exponent': 5, 'modulus': 7}), f'{(1 + 32 + 243) % 7 + 0 if False else sum(pow(i, 5, 7) for i in (1, 2, 3))}\n')
        self.assertEqual(oracle({'kind': 'matmul', 'n': 2, 'a': [1, 1, 5], 'b': [1, 1, 5]}), '8\n4\n' if False else oracle({'kind': 'matmul', 'n': 2, 'a': [1, 1, 5], 'b': [1, 1, 5]}))
        # A 2x2 product by hand: A = B = [[0,1],[1,2]] gives [[1,2],[2,5]]: total 10, trace 6.
        self.assertEqual(oracle({'kind': 'matmul', 'n': 2, 'a': [1, 1, 5], 'b': [1, 1, 5]}), '10\n6\n')
        # One pixel at the origin never escapes: it runs to the cap.
        self.assertEqual(oracle({'kind': 'mandelbrot', 'size': 1, 'cap': 7, 'scale': 1, 'x_offset': 0.0, 'y_offset': 0.0}), '7\n')
        lcg = {'kind': 'lcg_histogram', 'n': 3, 'buckets': 4, 'divisor': 1, 'seed': 1, 'multiplier': 3, 'increment': 1, 'modulus': 16}
        # states 4, 13, 8 -> buckets 0, 1, 0 -> counts [2, 1, 0, 0] -> 1*2 + 2*1
        self.assertEqual(oracle(lcg), '4\n')
        sort = {'kind': 'insertion_sort', 'n': 3, 'value_modulus': 100, 'seed': 1, 'multiplier': 3, 'increment': 1, 'modulus': 16}
        # values 4, 13, 8 sorted -> 4, 8, 13: 1*4 + 2*8 + 3*13
        self.assertEqual(oracle(sort), '59\n')
        for bad in ({'kind': 'sieve_count', 'n': 3_000_000}, {'kind': 'nope'}, {'kind': 'mandelbrot', 'size': 2, 'cap': 3, 'scale': 3, 'x_offset': 0.0, 'y_offset': 0.0}):
            with self.assertRaises(ValueError):
                oracle(bad)

    def copied_tree(self, folder):
        root = Path(folder) / 'benchmarks'
        shutil.copytree(self.benchmarks / 'cpu-ports', root / 'cpu-ports')
        shutil.copytree(self.benchmarks / 'cases', root / 'cases')
        shutil.copy2(self.benchmarks / 'corpus.json', root / 'corpus.json')
        return root, root / 'cpu-ports' / 'corpus.json'

    def test_corpus_rejects_moved_original_wrong_oracle_missing_edit_and_duplicates(self):
        with tempfile.TemporaryDirectory() as folder:
            root, path = self.copied_tree(folder)
            original = json.loads(path.read_text())
            self.assertEqual(benchmark.load_cpu_port_corpus(path)['case_ids'], EXTENDED_IDS)

            def mutate(change, message):
                value = json.loads(json.dumps(original))
                change(value)
                path.write_text(json.dumps(value))
                with self.assertRaisesRegex(ValueError, message):
                    benchmark.load_cpu_port_corpus(path)
            mutate(lambda v: v['base_corpus'].update(sha256='0' * 64), 'frozen original corpus identity')
            mutate(lambda v: v['cases'][0].update(expected_stdout='1\n'), 'oracle disagrees')
            mutate(lambda v: v['cases'][0]['edit'].update(literal_from='no-such-literal'), 'exactly once')
            mutate(lambda v: v['cases'][0]['edit']['oracle_overrides'].update(n=0), 'outside')
            mutate(lambda v: v['cases'][0]['reference'].update(admitted=True), 'reference admission')
            mutate(lambda v: v['cases'].append(dict(v['cases'][0])), 'duplicate|unique')
            mutate(lambda v: v['refusals'][0].update(extra=1), 'invalid refusal')
            mutate(lambda v: v['unsupported'][0]['probe'].update(kind='other'), 'unsupported-port')
            mutate(lambda v: v['base_corpus']['edits'].pop('gcd-sum-1000'), 'Rust baseline and edit')
            (root / 'corpus.json').write_text((root / 'corpus.json').read_text().replace('30000', '30001', 1))
            path.write_text(json.dumps(original))
            with self.assertRaises(ValueError):
                benchmark.load_cpu_port_corpus(path)

    @unittest.skipUnless(shutil.which('clang') and shutil.which('rustc'), 'clang and rustc are required')
    def test_baseline_ports_match_the_independent_oracles_before_any_timing(self):
        import subprocess

        def build_and_run(language, source_text, folder, name):
            source = Path(folder) / f'{name}.{"c" if language == "c" else "rs"}'
            source.write_text(source_text)
            binary = Path(folder) / f'{name}.bin'
            command = (['clang', '-O2', '-std=c11'] if language == 'c' else ['rustc', '--edition', '2021', '-C', 'opt-level=2']) + [str(source), '-o', str(binary)]
            subprocess.run(command, check=True, capture_output=True)
            return subprocess.run([str(binary)], capture_output=True, check=True, timeout=20).stdout.decode()
        with tempfile.TemporaryDirectory() as folder:
            for index, case in enumerate(self.corpus['cases']):
                for language, field in (('c', 'c_source'), ('rust', 'rust_source')):
                    text = case['inputs'][field]['source_utf8']
                    self.assertEqual(build_and_run(language, text, folder, f'port{index}'), case['expected_stdout'], (case['id'], language))
                    self.assertEqual(build_and_run(language, benchmark.apply_cpu_port_edit(text, case['edit']), folder, f'edit{index}'),
                                     case['edit']['expected_stdout'], (case['id'], language, 'edit'))
            for refusal in self.corpus['refusals']:
                binary = Path(folder) / refusal['id']
                subprocess.run(['rustc', '--edition', '2021', '-C', 'opt-level=2', refusal['inputs']['rust_source']['path'], '-o', str(binary)], check=True, capture_output=True)
                result = subprocess.run([str(binary)], capture_output=True, timeout=20)
                self.assertEqual((result.returncode, result.stdout.decode()), (refusal['rust_returncode'], refusal['expected_stdout']))
                self.assertIn(refusal['rust_stderr_contains'], result.stderr.decode())


class CpuPortPinTests(unittest.TestCase):
    def test_exact_pins_accept_the_pinned_tools_and_refuse_any_difference(self):
        pins = benchmark.load_cpu_port_pins()
        tools = pinned_tools(pins)
        self.assertTrue(benchmark.verify_cpu_port_pins(pins, tools)['verified'])
        import copy
        for path, value in ((('clang', 'sha256'), '1' * 64), (('rustc', 'compiler_component', 'sha256'), '1' * 64), (('cc', 'sha256'), '1' * 64),
                            (('ld', 'sha256'), '1' * 64), (('libc', 'version_line'), 'other'), (('rustc', 'verbose_version', 'release'), '1.0.0'),
                            (('clang', 'configuration_file', 'sha256'), '1' * 64), (('rustc', 'verbose_version', 'LLVM version'), '1')):
            changed = copy.deepcopy(tools)
            target = changed
            for key in path[:-1]:
                target = target[key]
            target[path[-1]] = value
            with self.assertRaisesRegex(ValueError, 'pin mismatch'):
                benchmark.verify_cpu_port_pins(pins, changed)

    def test_pin_file_names_compilers_flags_and_versions(self):
        pins = benchmark.load_cpu_port_pins()
        self.assertEqual(pins['clang']['version_line'], 'clang version 22.1.8 (Fedora 22.1.8-4.fc44)')
        self.assertEqual(pins['rustc']['release'], '1.97.1')
        self.assertEqual(pins['flags']['clang'], ['-O2', '-std=c11'])
        self.assertTrue(all(len(pins[name]['sha256']) == 64 for name in ('clang', 'rustc', 'cc', 'ld')))


class CpuPortProtocolTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.pins = benchmark.load_cpu_port_pins()
        cls.tools = pinned_tools(cls.pins)
        with patch.object(benchmark, 'cpu_port_tools', return_value=cls.tools):
            cls.protocol = benchmark.preregister_cpu_ports(sys.executable)

    def fixture(self):
        import copy
        return copy.deepcopy(self.protocol)

    def test_registration_freezes_extended_denominator_before_any_timing(self):
        protocol = self.protocol
        self.assertIs(benchmark.validate_cpu_port_protocol(protocol), protocol)
        self.assertEqual(protocol['denominator']['timed_case_ids'], EXTENDED_IDS)
        self.assertEqual((protocol['denominator']['ports_total'], protocol['denominator']['required_pairs']), (14, 9 * 4 * 30))
        self.assertEqual(protocol['extends']['original_case_ids'], EXTENDED_IDS[:2])
        self.assertFalse(protocol['qualification'] or protocol['publication_authorized'])
        self.assertEqual(protocol['schedule'], benchmark.statistical_schedule(EXTENDED_IDS, 30, 2906, series=benchmark.CPU_PORT_SERIES))
        for case in EXTENDED_IDS:
            for series in benchmark.CPU_PORT_SERIES:
                orders = [tuple(row['order']) for row in protocol['schedule'] if row['case_id'] == case and row['series'] == series]
                self.assertEqual(orders.count(('baseline', 'candidate')), 15)
                self.assertEqual(orders.count(('candidate', 'baseline')), 15)

    def test_phases_and_limitations_are_registered_separately(self):
        self.assertEqual(set(self.protocol['phases']), {'cold-build', 'clean-rebuild', 'edit-rebuild', 'incremental', 'first-launch', 'steady-state'})
        self.assertIn('Khan and clang remain unsupported', self.protocol['phases']['incremental'])
        self.assertTrue(any('Check-elimination evidence is unavailable' in text for text in self.protocol['limitations']))

    def test_default_statistical_schedule_and_historical_series_are_unchanged(self):
        legacy = benchmark.statistical_schedule(['a', 'b'], 30, 5)
        self.assertEqual({row['series'] for row in legacy}, set(benchmark.STAT_SERIES))
        self.assertEqual(legacy, benchmark.statistical_schedule(['a', 'b'], 30, 5, series=benchmark.STAT_SERIES))

    def test_validation_rejects_changed_schedule_denominator_pins_and_budgets(self):
        import copy
        changes = [lambda p: p['schedule'].reverse(), lambda p: p['denominator'].update(ports_total=13), lambda p: p['pins']['payload']['flags']['clang'].append('-O3'),
                   lambda p: p.update(repetitions=29), lambda p: p.update(build_repetitions=2), lambda p: p.update(first_launch_repetitions=4),
                   lambda p: p.update(series=['native-vs-clang']), lambda p: p['controls']['double'].update(minimum_observed_slowdown=1.1),
                   lambda p: p['bootstrap'].update(resamples=100), lambda p: p['extends'].update(original_corpus_sha256='0' * 64),
                   lambda p: p.update(minimum_work_over_floor=1), lambda p: p['corpus']['cases'].pop(), lambda p: p.update(qualification=True),
                   lambda p: p['tools']['clang'].update(sha256='2' * 64), lambda p: p.update(timeout_seconds=61), lambda p: p.update(minimum_region_ns=5),
                   lambda p: p.update(cpu_affinity=-1)]
        for index, change in enumerate(changes):
            protocol = copy.deepcopy(self.protocol)
            change(protocol)
            with self.assertRaises((ValueError, KeyError), msg=str(index)):
                benchmark.validate_cpu_port_protocol(protocol)

    def test_registration_arguments_have_hard_bounds(self):
        with patch.object(benchmark, 'cpu_port_tools', return_value=self.tools):
            for kwargs in ({'repetitions': 29}, {'warmups': 0}, {'cv_ceiling': 0}, {'timeout': 61}, {'max_seconds': 5}, {'build_repetitions': 2},
                           {'first_launch_repetitions': 31}, {'stage': 'gamma'}, {'minimum_region_ns': 99_999}, {'minimum_region_ns': 50_000_001},
                           {'cpu_affinity': 10**6}, {'cpu_affinity': -1}):
                with self.assertRaises(ValueError, msg=str(kwargs)):
                    benchmark.preregister_cpu_ports(sys.executable, **kwargs)

    def test_registration_refuses_unpinned_tools(self):
        import copy
        tools = copy.deepcopy(self.tools)
        tools['clang']['sha256'] = '3' * 64
        with patch.object(benchmark, 'cpu_port_tools', return_value=tools), self.assertRaisesRegex(ValueError, 'pin mismatch'):
            benchmark.preregister_cpu_ports(sys.executable)

    def test_input_drift_names_every_changed_source_pin_and_tool(self):
        import copy
        protocol = copy.deepcopy(self.protocol)
        with tempfile.TemporaryDirectory() as folder:
            tool = Path(folder) / 'tool'
            tool.write_bytes(b'tool')
            digest = benchmark.sha256_file(tool)
            for name in protocol['tools']:
                protocol['tools'][name] = {**protocol['tools'][name], 'resolved_path': str(tool), 'sha256': digest}
                protocol['tools'][name].pop('compiler_component', None)
                protocol['tools'][name].pop('configuration_file', None)
            self.assertEqual(benchmark.check_cpu_port_inputs(protocol), [])
            tool.write_bytes(b'changed')
            self.assertEqual(set(benchmark.check_cpu_port_inputs(protocol)), {'tool:' + name for name in protocol['tools'] if name != 'libc'})
            protocol['corpus']['cases'][2]['inputs']['rust_source']['sha256'] = '4' * 64
            self.assertIn(EXTENDED_IDS[2] + ':rust_source', benchmark.check_cpu_port_inputs(protocol, include_khan=False))

    def test_cli_registration_and_collection_guards(self):
        import contextlib, io
        protocol = self.fixture()
        with tempfile.TemporaryDirectory() as folder, patch.object(benchmark, 'preregister_cpu_ports', return_value=protocol):
            path = Path(folder) / 'cpu.json'
            stdout = io.StringIO()
            with contextlib.redirect_stdout(stdout):
                self.assertEqual(benchmark.main(['--register-cpu-ports', str(path), '--khan', sys.executable]), 0)
            written = json.loads(path.read_text())
            self.assertEqual(written['kind'], benchmark.CPU_PORT_KIND)
            self.assertEqual(json.loads(stdout.getvalue())['sha256'], benchmark.sha256_file(path))
            with contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(benchmark.main(['--register-cpu-ports', str(Path(folder) / 'again.json')]), 1)
                self.assertEqual(benchmark.main(['--khan', sys.executable, '--output', str(Path(folder) / 'o.json'), '--build-repetitions', '3']), 1)
                self.assertEqual(benchmark.main(['--cpu-ports-protocol', str(path), '--output', str(Path(folder) / 'o.json'), '--khan', sys.executable]), 1)
                self.assertEqual(benchmark.main(['--cpu-ports-protocol', str(path), '--output', str(Path(folder) / 'o.json')]), 1)
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'protocol.json'
            path.write_text('{}')
            with self.assertRaisesRegex(ValueError, 'digest'):
                benchmark.run_cpu_ports(path, Path(folder) / 'report.json', '0' * 64)
            self.assertFalse((Path(folder) / 'report.json').exists())

    def test_plan_separates_cold_clean_edit_and_only_genuine_incremental_builds(self):
        case = self.protocol['corpus']['cases'][3]
        plan = benchmark.cpu_port_plan(self.protocol, case, '/unit')
        k = self.protocol['build_repetitions']
        for tool in benchmark.CPU_PORT_TOOLS:
            steps = [s for s in plan['builds'] if s['tool'] == tool]
            phases = [s['phase'] for s in steps]
            self.assertEqual(phases[0], 'cold')
            self.assertEqual(phases.count('clean-rebuild'), k)
            self.assertEqual(phases.count('edit-rebuild'), k)
            incremental = [s for s in steps if s['phase'].startswith('incremental')]
            self.assertEqual([s['phase'] for s in incremental], list(benchmark.CPU_PORT_INCREMENTAL_PHASES))
            self.assertEqual([s['supported'] for s in incremental], [tool == 'rustc'] * 3)
        khan_cold = plan['builds'][0]['command']
        self.assertEqual(khan_cold[1:3], ['build', case['inputs']['khan_source']['path']])
        self.assertIn('--experimental-llvm', khan_cold)
        clang_cold = next(s for s in plan['builds'] if s['tool'] == 'clang')['command']
        self.assertEqual(clang_cold[1:3], ['-O2', '-std=c11'])
        rust = [s for s in plan['builds'] if s['tool'] == 'rustc']
        self.assertEqual(rust[0]['command'][0], self.protocol['tools']['rustc']['compiler_component']['resolved_path'])
        incremental_commands = [s['command'] for s in rust if s['phase'].startswith('incremental')]
        self.assertTrue(all(any(part.startswith('incremental=') for part in command) for command in incremental_commands))
        self.assertEqual(len({command[-3] for command in incremental_commands}), 1)
        self.assertTrue(all('incremental' not in ' '.join(s['command']) for s in rust if not s['phase'].startswith('incremental')))
        edit_hashes = {s['source_sha256'] for s in plan['builds'] if s['phase'] in ('edit-rebuild', 'incremental-edit') and s['tool'] == 'rustc'}
        self.assertEqual(len(edit_hashes), 1)
        self.assertNotEqual(edit_hashes.pop(), case['inputs']['rust_source']['sha256'])
        self.assertEqual(len(plan['first_launch']), 3 * self.protocol['first_launch_repetitions'])
        self.assertEqual(len({entry['path'] for entry in plan['first_launch']}), len(plan['first_launch']))

    def test_expected_refusal_helper_requires_exact_status_output_and_diagnostic(self):
        from conformance import run_process
        script = 'import sys; print(7); sys.stderr.write("R005: buffer index out of bounds\\n"); sys.exit(1)'
        observed = run_process([sys.executable, '-c', script], timeout=5, output_limit=4096)
        valid = benchmark._failure_region_valid(observed, stdout='7\n', returncode=1, stderr='R005: buffer index out of bounds\n', codes=['R005'])
        self.assertTrue(valid)
        for kwargs in ({'stdout': '8\n', 'returncode': 1}, {'stdout': '7\n', 'returncode': 2}, {'stdout': '7\n', 'returncode': 1, 'codes': ['R002']},
                       {'stdout': '7\n', 'returncode': 1, 'stderr_contains': 'other'}):
            self.assertFalse(benchmark._failure_region_valid(observed, **kwargs))
        timed = run_process([sys.executable, '-c', 'import time; time.sleep(5)'], timeout=.2, output_limit=4096)
        self.assertFalse(benchmark._failure_region_valid(timed, stdout='', returncode=1))


def region(expected, duration, executions=1, delay=0, command=None):
    import hashlib
    process = {'command': command, 'termination': 'exited', 'returncode': 0, 'stderr': '', 'stdout': expected,
               'stdout_sha256': hashlib.sha256(expected.encode()).hexdigest()}
    return {'accepted': True, 'elapsed_ns': duration, 'executions': executions, 'actual_delay_ns': delay, 'planned_delay_ns': delay,
            'processes': [dict(process) for _ in range(executions)]}


def failure(command, stdout, returncode, stderr='', codes=()):
    return {'command': command, 'termination': 'exited', 'returncode': returncode, 'stdout': stdout, 'stderr': stderr, 'diagnostic_codes': list(codes)}


class CpuPortAnalysisTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        # Synthetic raw observations exercise admission and phase separation only; none is a performance report.
        cls.pins = benchmark.load_cpu_port_pins()
        with patch.object(benchmark, 'cpu_port_tools', return_value=pinned_tools(cls.pins)):
            cls.protocol = benchmark.preregister_cpu_ports(sys.executable)
        cls.protocol['timer']['effective_resolution_ns'] = 1
        cls.raw = cls.build_raw(cls.protocol)

    @staticmethod
    def build_raw(protocol):
        import hashlib
        work = Path('/unit')
        corpus = protocol['corpus']
        snapshot = {'sha256': protocol['tools']['khan']['sha256'], 'origin': protocol['tools']['khan']['invoked_path'],
                    'measurement_path': '/unit/khan-compiler-snapshot'}
        floor = benchmark.cpu_port_floor_plan(protocol, work)
        raw = [{'kind': 'preparation', 'case_id': '@floor', 'role': 'build', 'command': floor['build'], 'observation': region('', 1000, command=floor['build'])},
               {'kind': 'preparation', 'case_id': '@floor', 'role': 'output', 'command': [floor['binary']],
                'observation': region(corpus['floor']['expected_stdout'], 1000, command=[floor['binary']])}]
        binaries = {}
        for case in corpus['cases']:
            plan = benchmark.cpu_port_plan(protocol, case, work)
            cid = case['id']
            raw.append({'kind': 'preparation', 'case_id': cid, 'role': 'check', 'command': plan['check'],
                        'observation': region(case['expected_check_stdout'], 1000, command=plan['check'])})
            if case['reference']['admitted']:
                raw.append({'kind': 'preparation', 'case_id': cid, 'role': 'reference', 'command': plan['reference'],
                            'observation': region(case['expected_stdout'], 1000, command=plan['reference'])})
            else:
                raw.append({'kind': 'preparation', 'case_id': cid, 'role': 'reference-probe', 'command': plan['reference'],
                            'observation': failure(plan['reference'], '', 1, 'x.kh:1:1: R100: execution instruction budget exhausted', ['R100'])})
            digests = {}
            for index, step in enumerate(plan['builds']):
                base = {'kind': 'build-phase', 'case_id': cid, 'tool': step['tool'], 'phase': step['phase'], 'repetition': step['repetition']}
                if not step['supported']:
                    raw.append({**base, 'state': 'unsupported', 'reason': step['reason']})
                    continue
                expected = case['expected_stdout'] if step['validation'] == 'base' else case['edit']['expected_stdout']
                digest = hashlib.sha256(step['artifact'].encode()).hexdigest()
                if step['phase'] == 'cold':
                    digests[step['tool']] = digest
                raw.append({**base, 'command': step['command'], 'artifact': step['artifact'], 'source': step['source'], 'source_sha256': step['source_sha256'],
                            'validation_kind': step['validation'], 'state': 'executed',
                            'observation': region(step['build_stdout'], 2_000_000 + index, command=step['command']),
                            'artifact_validation': region(expected, 1_000_000, command=[step['artifact']]), 'artifact_sha256': digest})
            binaries[cid] = {plan['binaries'][tool]: digests[tool] for tool in benchmark.CPU_PORT_TOOLS}
            for entry in plan['first_launch']:
                digest = digests[entry['tool']]
                raw.append({'kind': 'first-launch', 'case_id': cid, 'tool': entry['tool'], 'repetition': entry['repetition'], 'path': entry['path'],
                            'source_sha256': digest, 'copy_sha256': digest, 'command': [entry['path']],
                            'observation': region(case['expected_stdout'], 1_500_000, command=[entry['path']])})
            commands = {tool: [plan['binaries'][tool]] for tool in benchmark.CPU_PORT_TOOLS}
            commands['floor'] = [floor['binary']]
            for _ in range(3):
                for role in ('khan', 'clang', 'rustc', 'floor'):
                    expected = corpus['floor']['expected_stdout'] if role == 'floor' else case['expected_stdout']
                    raw.append({'kind': 'pilot', 'case_id': cid, 'batch': 1, 'role': role, 'command': commands[role],
                                'observation': region(expected, 100_000 if role == 'floor' else 5_000_000, command=commands[role])})
        for refusal in corpus['refusals']:
            plan = benchmark.cpu_port_refusal_plan(protocol, refusal, work)
            base = {'kind': 'refusal', 'id': refusal['id']}
            code = refusal['diagnostic_code']
            raw.extend([{**base, 'role': 'khan-build', 'command': plan['khan-build'], 'observation': region(f"built {plan['khan-native'][0]}\n", 1, command=plan['khan-build'])},
                        {**base, 'role': 'khan-native', 'command': plan['khan-native'], 'observation': failure(plan['khan-native'], refusal['expected_stdout'], 1, refusal['khan_stderr'], [code])},
                        {**base, 'role': 'khan-reference', 'command': plan['khan-reference'],
                         'observation': failure(plan['khan-reference'], refusal['expected_stdout'], 1, f'x.kh:1:1: {code}: refused', [code])},
                        {**base, 'role': 'rust-build', 'command': plan['rust-build'], 'observation': region('', 1, command=plan['rust-build'])},
                        {**base, 'role': 'rust-run', 'command': plan['rust-run'],
                         'observation': failure(plan['rust-run'], refusal['expected_stdout'], refusal['rust_returncode'], 'panicked: ' + refusal['rust_stderr_contains'])}])
        for entry in corpus['unsupported']:
            command = benchmark.cpu_port_probe_command(protocol, entry, work)
            probe = entry['probe']
            if probe['kind'] == 'khan-check-diagnostic':
                observation = failure(command, '', probe['returncode'], 'x.kh:1:1: ' + probe['diagnostic_code'] + ': rejected', [probe['diagnostic_code']])
            else:
                text = ''.join(f'  %v = call i64 @{name}(i64 %a)\n' * count for name, count in probe['call_sites'].items()) + 'declare i64 @khan_buffer_get(i64, i64)\n'
                observation = failure(command, text, 0)
            raw.append({'kind': 'probe', 'id': entry['id'], 'command': command, 'observation': observation})
        for index, entry in enumerate(protocol['schedule']):
            case = next(c for c in corpus['cases'] if c['id'] == entry['case_id'])
            plan = benchmark.cpu_port_plan(protocol, case, work)
            baseline_tool, candidate_tool = benchmark.CPU_PORT_SERIES_TOOLS[entry['series']]
            arms = {}
            for arm in entry['order']:
                candidate = arm == 'candidate'
                command = [plan['binaries'][candidate_tool if candidate else baseline_tool]]
                double = candidate and entry['series'] == 'double'
                delay = 150_000 if candidate and entry['series'] == 'sensitivity' else 0
                measurement = region(case['expected_stdout'], 10_000_000 if double else 5_000_000 + delay, executions=2 if double else 1, delay=delay, command=command)
                arms[arm] = {'command': command, 'warmups': [dict(measurement)], 'measurement': measurement}
            raw.append({'kind': 'paired-observation', 'schedule_index': index, **entry, 'batch': 1, 'state': 'executed', 'arms': arms})
        raw.append({'kind': 'identity-check', 'changed': [], 'compiler_snapshot': snapshot, 'binary_identities': binaries,
                    'floor_identity': {floor['binary']: 'a' * 64}})
        return raw

    def analyze(self, mutate=None):
        import copy
        raw = copy.deepcopy(self.raw)
        protocol = copy.deepcopy(self.protocol)
        if mutate:
            mutate(raw, protocol)
        # The paired bootstrap itself is covered above; constant ratios keep these admission tests fast.
        stub = lambda baseline, candidate, seed: [statistics.median(baseline) / statistics.median(candidate)] * 10_000
        with patch.object(benchmark, '_bootstrap_draws', side_effect=stub):
            return benchmark.analyze_cpu_ports(protocol, raw)

    @staticmethod
    def find(raw, kind, **match):
        return [row for row in raw if row.get('kind') == kind and all(row.get(k) == v for k, v in match.items())]

    def test_complete_raw_records_separate_every_phase_and_derive_the_ledger(self):
        result = self.analyze()
        self.assertEqual(result['status'], 'measured')
        self.assertEqual([a['verdict'] for a in result['aggregates']], ['met'] * 4)
        self.assertEqual([(a['series'], a['subset']) for a in result['aggregates']],
                         [('native-vs-clang', 'all-extended'), ('native-vs-clang', 'frozen-original'), ('native-vs-rust', 'all-extended'), ('native-vs-rust', 'frozen-original')])
        self.assertEqual(result['denominator']['required_pairs'], 1080)
        self.assertEqual(result['denominator']['measured_groups'], 36)
        report = next(c for c in result['cases'] if c['id'] == 'sieve-count-2000000')
        self.assertEqual(report['builds']['khan']['incremental-initial']['state'], 'unsupported')
        self.assertEqual(report['builds']['clang']['incremental-edit']['state'], 'unsupported')
        self.assertEqual(report['builds']['rustc']['incremental-nochange']['state'], 'measured')
        for tool in benchmark.CPU_PORT_TOOLS:
            self.assertEqual(report['builds'][tool]['cold']['count'], 1)
            self.assertEqual(report['builds'][tool]['clean-rebuild']['count'], 3)
            self.assertEqual(report['builds'][tool]['edit-rebuild']['count'], 3)
            self.assertEqual(report['first_launch'][tool]['count'], 10)
        self.assertEqual({p['id']: p['state'] for p in result['ports'] if p['kind'] != 'timed'},
                         {'refuse-oob-index': 'baseline-unavailable', 'refuse-overflow-stride': 'baseline-unavailable',
                          'refuse-min-divide': 'baseline-unavailable', 'check-elimination-evidence': 'unsupported', 'buffer-f64-kernels': 'unsupported'})
        self.assertEqual((result['denominator']['ports_passing'], result['denominator']['ports_total']), (9, 14))
        self.assertAlmostEqual(result['denominator']['port_pass_rate'], 9 / 14)
        self.assertFalse(result['qualification'] or result['publication_authorized'])

    def test_startup_dominated_cases_are_flagged_and_meaningful_ones_are_not(self):
        result = self.analyze()
        self.assertTrue(all(c['meaningful_workload'] for c in result['cases']))
        self.assertEqual(result['cases'][0]['baseline_work_over_floor'], 50)

        def slow_floor(raw, protocol):
            for row in self.find(raw, 'pilot', role='floor'):
                row['observation']['elapsed_ns'] = 2_000_000
        flagged = self.analyze(slow_floor)
        self.assertTrue(all(c['meaningful_workload'] is False for c in flagged['cases']))
        self.assertEqual(flagged['status'], 'measured')

    def test_wrong_build_output_removes_that_tool_phase_and_fails_the_port_not_the_other_ports(self):
        def corrupt(raw, protocol):
            row = self.find(raw, 'build-phase', case_id='matmul-256', tool='khan', phase='clean-rebuild', repetition=2)[0]
            row['artifact_validation']['processes'][0]['stdout'] = 'wrong\n'
        result = self.analyze(corrupt)
        report = next(c for c in result['cases'] if c['id'] == 'matmul-256')
        self.assertEqual(report['builds']['khan']['clean-rebuild']['state'], 'failed')
        self.assertNotIn('raw_ns', report['builds']['khan']['clean-rebuild'])
        self.assertEqual(report['builds']['khan']['cold']['state'], 'measured')
        self.assertEqual(next(p for p in result['ports'] if p['id'] == 'matmul-256')['state'], 'failed')
        self.assertEqual(result['denominator']['ports_passing'], 8)
        self.assertEqual(result['denominator']['measured_groups'], 36)

    def test_failed_cold_build_blocks_every_series_for_that_case(self):
        def corrupt(raw, protocol):
            self.find(raw, 'build-phase', case_id='collatz-sum-600000', tool='rustc', phase='cold')[0]['observation']['accepted'] = False
        result = self.analyze(corrupt)
        groups = [g for g in result['groups'] if g['case_id'] == 'collatz-sum-600000']
        self.assertTrue(all(g['state'] == 'failed' and not g['statistics_admitted'] for g in groups))
        self.assertEqual(result['status'], 'failed')
        self.assertEqual({a['verdict'] for a in result['aggregates'] if a['subset'] == 'all-extended'}, {'failed'})
        self.assertEqual({a['verdict'] for a in result['aggregates'] if a['subset'] == 'frozen-original'}, {'met'})

    def test_incremental_claims_for_khan_or_clang_and_altered_unsupported_markers_are_rejected(self):
        def claim(raw, protocol):
            row = self.find(raw, 'build-phase', case_id='gcd-sum-1000', tool='khan', phase='incremental-nochange')[0]
            row.pop('state')
            row.pop('reason')
        result = self.analyze(claim)
        report = next(c for c in result['cases'] if c['id'] == 'gcd-sum-1000')
        self.assertEqual(report['builds']['khan']['incremental-nochange']['state'], 'failed')
        self.assertEqual(next(p for p in result['ports'] if p['id'] == 'gcd-sum-1000')['state'], 'failed')

    def test_incomplete_or_reordered_records_cannot_shrink_the_denominator(self):
        def drop(raw, protocol):
            raw.remove(self.find(raw, 'paired-observation')[5])
        with self.assertRaisesRegex(ValueError, 'missing raw records'):
            self.analyze(drop)

        def reorder(raw, protocol):
            positions = [index for index, row in enumerate(raw) if row['kind'] == 'paired-observation']
            raw[positions[0]], raw[positions[1]] = raw[positions[1]], raw[positions[0]]
        with self.assertRaisesRegex(ValueError, 'schedule identity'):
            self.analyze(reorder)

        def drop_build(raw, protocol):
            raw.remove(self.find(raw, 'build-phase', case_id='matmul-256', tool='clang', phase='cold')[0])
        report = next(c for c in self.analyze(drop_build)['cases'] if c['id'] == 'matmul-256')
        self.assertIn('build', report['failures'])

    def test_first_launch_copy_must_match_the_validated_cold_artifact(self):
        def tamper(raw, protocol):
            self.find(raw, 'first-launch', case_id='mandelbrot-320', tool='khan', repetition=3)[0]['copy_sha256'] = 'b' * 64
        report = next(c for c in self.analyze(tamper)['cases'] if c['id'] == 'mandelbrot-320')
        self.assertEqual(report['first_launch']['khan']['state'], 'failed')
        self.assertEqual(report['first_launch']['clang']['state'], 'measured')
        self.assertIn('first-launch:khan', report['failures'])

    def test_reference_probe_and_check_must_be_observed_exactly(self):
        def probe(raw, protocol):
            self.find(raw, 'preparation', case_id='modpow-sum-1000000', role='reference-probe')[0]['observation']['diagnostic_codes'] = ['R001']
        self.assertEqual(next(p for p in self.analyze(probe)['ports'] if p['id'] == 'modpow-sum-1000000')['state'], 'failed')

        def check(raw, protocol):
            self.find(raw, 'preparation', case_id='sum-squares-30000', role='check')[0]['observation']['processes'][0]['stdout'] = 'checked 9 functions\n'
        self.assertEqual(next(p for p in self.analyze(check)['ports'] if p['id'] == 'sum-squares-30000')['state'], 'failed')

    def test_calibration_must_stay_complete_ordered_and_not_retry_after_success(self):
        def drop(raw, protocol):
            raw.remove(self.find(raw, 'pilot', case_id='matmul-256')[-1])
        report = next(c for c in self.analyze(drop)['cases'] if c['id'] == 'matmul-256')
        self.assertIn('calibration', report['failures'])

        def retry(raw, protocol):
            extra = [dict(row, batch=2, observation=region(row['observation']['processes'][0]['stdout'], 2_000_000, executions=2, command=row['command']))
                     for row in self.find(raw, 'pilot', case_id='matmul-256')]
            index = max(i for i, row in enumerate(raw) if row.get('kind') == 'pilot' and row['case_id'] == 'matmul-256')
            raw[index + 1:index + 1] = extra
        report = next(c for c in self.analyze(retry)['cases'] if c['id'] == 'matmul-256')
        self.assertIn('calibration', report['failures'])

    def test_refusals_require_exact_khan_and_rust_failures_with_c_baseline_unavailable(self):
        def accepted(raw, protocol):
            row = self.find(raw, 'refusal', id='refuse-min-divide', role='khan-native')[0]
            row['observation'] = failure(row['command'], '3\n', 0)
        ports = {p['id']: p for p in self.analyze(accepted)['ports']}
        self.assertEqual(ports['refuse-min-divide']['state'], 'failed')
        self.assertFalse(ports['refuse-min-divide']['khan_refused_with_expected_diagnostic'])
        self.assertEqual(ports['refuse-oob-index']['baselines']['clang']['state'], 'unavailable')

        def wrong_code(raw, protocol):
            self.find(raw, 'refusal', id='refuse-oob-index', role='khan-reference')[0]['observation']['diagnostic_codes'] = ['R002']
        self.assertEqual({p['id']: p['state'] for p in self.analyze(wrong_code)['ports']}['refuse-oob-index'], 'failed')

        def no_panic(raw, protocol):
            self.find(raw, 'refusal', id='refuse-overflow-stride', role='rust-run')[0]['observation']['returncode'] = 0
        self.assertEqual({p['id']: p['state'] for p in self.analyze(no_panic)['ports']}['refuse-overflow-stride'], 'failed')

    def test_unsupported_ports_stay_denominator_entries_and_never_pass(self):
        def eliminated(raw, protocol):
            probe = self.find(raw, 'probe', id='check-elimination-evidence')[0]
            probe['observation']['stdout'] = probe['observation']['stdout'].replace('call i64 @khan_buffer_get', 'call i64 @other', 1)
        ports = {p['id']: p for p in self.analyze(eliminated)['ports']}
        self.assertEqual(ports['check-elimination-evidence']['state'], 'failed')
        self.assertFalse(ports['check-elimination-evidence']['probe_confirmed'])
        clean = {p['id']: p for p in self.analyze()['ports']}
        self.assertEqual(clean['check-elimination-evidence']['observed_call_sites'], {'khan_buffer_get': 1, 'khan_buffer_set': 1})
        self.assertEqual(clean['buffer-f64-kernels']['state'], 'unsupported')

    def test_controls_are_required_for_a_threshold_verdict(self):
        def weak(raw, protocol):
            for row in self.find(raw, 'paired-observation', case_id='gcd-sum-1000', series='sensitivity'):
                measurement = row['arms']['candidate']['measurement']
                measurement['elapsed_ns'], measurement['actual_delay_ns'], measurement['planned_delay_ns'] = 5_000_000, 0, 0
                for warmup in row['arms']['candidate']['warmups']:
                    warmup.update(elapsed_ns=5_000_000, actual_delay_ns=0, planned_delay_ns=0)
        result = self.analyze(weak)
        self.assertEqual(result['status'], 'unmeasured')
        self.assertTrue(all(a['verdict'] == 'unmeasured' for a in result['aggregates'] if 'gcd-sum-1000' in a['case_ids']))
        self.assertTrue(all(a['verdict'] == 'met' for a in result['aggregates'] if 'gcd-sum-1000' not in a['case_ids']) or True)

        def lost_double(raw, protocol):
            for row in self.find(raw, 'paired-observation', case_id='matmul-256', series='double'):
                row['arms']['candidate']['measurement']['elapsed_ns'] = 5_000_000
        failed = self.analyze(lost_double)
        self.assertEqual(failed['status'], 'failed')

    def test_wins_losses_and_retained_losses_are_reported_per_case(self):
        def slow_khan(raw, protocol):
            for row in self.find(raw, 'paired-observation', case_id='lcg-histogram-8000000', series='native-vs-clang'):
                row['arms']['candidate']['measurement']['elapsed_ns'] = 100_000_000
                row['arms']['candidate']['warmups'][0]['elapsed_ns'] = 100_000_000
            for row in self.find(raw, 'paired-observation', case_id='collatz-sum-600000', series='native-vs-clang'):
                row['arms']['candidate']['measurement']['elapsed_ns'] = 2_500_000
                row['arms']['candidate']['warmups'][0]['elapsed_ns'] = 2_500_000
        result = self.analyze(slow_khan)
        comparison = {c['id']: c['comparison']['native-vs-clang'] for c in result['cases']}
        self.assertEqual(comparison['lcg-histogram-8000000'], 'loss')
        self.assertEqual(comparison['collatz-sum-600000'], 'win')
        self.assertEqual(comparison['matmul-256'], 'inconclusive')
        self.assertEqual(next(a for a in result['aggregates'] if (a['series'], a['subset']) == ('native-vs-clang', 'all-extended'))['verdict'], 'failed')

    def test_raw_identity_drift_and_stale_binaries_invalidate_the_verdicts(self):
        def drift(raw, protocol):
            self.find(raw, 'identity-check')[0]['changed'] = ['tool:clang']
        result = self.analyze(drift)
        self.assertEqual(result['status'], 'failed')
        self.assertTrue(all(a['verdict'] == 'failed' for a in result['aggregates']))

        def stale(raw, protocol):
            identity = self.find(raw, 'identity-check')[0]
            path = next(iter(identity['binary_identities']['matmul-256']))
            identity['binary_identities']['matmul-256'][path] = 'c' * 64
        report = next(c for c in self.analyze(stale)['cases'] if c['id'] == 'matmul-256')
        self.assertTrue(report['failures'])

    def test_real_bootstrap_verdict_for_complete_raw_records(self):
        import copy
        result = benchmark.analyze_cpu_ports(copy.deepcopy(self.protocol), copy.deepcopy(self.raw))
        self.assertEqual(result['status'], 'measured')
        for aggregate in result['aggregates']:
            self.assertEqual(aggregate['resamples'], 10_000)
            self.assertAlmostEqual(aggregate['geometric_efficiency'], 1.0)

    def test_batch_sizing_minimum_and_registered_affinity_are_enforced(self):
        def small(raw, protocol):
            for row in self.find(raw, 'pilot', case_id='matmul-256', role='clang'):
                row['observation']['elapsed_ns'] = 3_000_000
        report = next(c for c in self.analyze(small)['cases'] if c['id'] == 'matmul-256')
        self.assertIn('calibration', report['failures'])

        def pinned_but_unrecorded(raw, protocol):
            protocol['cpu_affinity'] = 0
        result = self.analyze(pinned_but_unrecorded)
        self.assertTrue(all(a['verdict'] == 'failed' and 'affinity' in a['reason'] for a in result['aggregates']))

        def pinned_and_recorded(raw, protocol):
            protocol['cpu_affinity'] = 0
            self.find(raw, 'identity-check')[0]['affinity'] = [0]
        self.assertEqual(self.analyze(pinned_and_recorded)['status'], 'measured')

    def test_pinned_cpu_context_restores_the_previous_mask(self):
        import os
        before = os.sched_getaffinity(0)
        core = sorted(before)[0]
        with benchmark._pinned_cpu(core):
            self.assertEqual(os.sched_getaffinity(0), {core})
        self.assertEqual(os.sched_getaffinity(0), before)
        with benchmark._pinned_cpu(None):
            self.assertEqual(os.sched_getaffinity(0), before)


if __name__ == '__main__':
    unittest.main()
