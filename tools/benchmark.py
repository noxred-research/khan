#!/usr/bin/env python3
"""Correctness-first scalar process benchmark; local only, standard library only."""
from __future__ import annotations

import argparse
import contextlib
import functools
import hashlib
import json
import math
import operator
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import statistics
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    descriptor=os.open(path,os.O_RDONLY|os.O_NONBLOCK|os.O_NOFOLLOW)
    try:
        metadata=os.fstat(descriptor)
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_size>1_073_741_824:raise ValueError('hash input must be a regular file at most 1 GiB')
        size=0
        with os.fdopen(descriptor,'rb',closefd=False) as file:
            for block in iter(lambda: file.read(1024 * 1024), b''):
                size+=len(block)
                if size>1_073_741_824:raise ValueError('hash input grew beyond 1 GiB')
                digest.update(block)
    finally:os.close(descriptor)
    return digest.hexdigest()


def summarize(samples: list[int]) -> dict:
    if not samples or any(type(n) is not int or n < 0 for n in samples):
        raise ValueError('statistics require nonnegative integer nanosecond samples')
    ordered = sorted(samples)
    return {'raw_ns': list(samples), 'count': len(samples),
            'median_ns': statistics.median(samples),
            'p95_ns': ordered[math.ceil(.95 * len(samples)) - 1],
            'minimum_ns': ordered[0], 'maximum_ns': ordered[-1],
            'percentile_method': 'nearest rank; descriptive only at this sample size'}


def measure_process(command: list[str], expected_stdout: bytes | None, *, timeout: float) -> dict:
    """Only correctness-admitted samples expose an elapsed_ns measurement."""
    start = time.perf_counter_ns()
    try:
        result = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True,
                                timeout=timeout, check=False)
    except subprocess.TimeoutExpired:
        return {'accepted': False, 'failure': {'kind': 'timeout', 'timeout_seconds': timeout}}
    except OSError as error:
        return {'accepted': False, 'failure': {'kind': 'process_error', 'message': str(error)}}
    elapsed = time.perf_counter_ns() - start
    common = {'returncode': result.returncode,
              'stdout_sha256': hashlib.sha256(result.stdout).hexdigest(),
              'stderr_sha256': hashlib.sha256(result.stderr).hexdigest()}
    if result.returncode != 0:
        return {'accepted': False, 'failure': {'kind': 'nonzero_exit', **common,
                'stderr_excerpt': result.stderr[:2048].decode('utf8', errors='replace')}}
    if result.stderr:
        return {'accepted': False, 'failure': {'kind': 'stderr_nonempty', **common,
                'stderr_excerpt': result.stderr[:2048].decode('utf8', errors='replace')}}
    if expected_stdout is not None and result.stdout != expected_stdout:
        return {'accepted': False, 'failure': {'kind': 'stdout_mismatch', **common,
                'expected_stdout_sha256': hashlib.sha256(expected_stdout).hexdigest()}}
    return {'accepted': True, 'elapsed_ns': elapsed, **common}


def _case_path(root: Path, value: str) -> Path:
    if not isinstance(value, str) or not value or '\\' in value:
        raise ValueError('invalid corpus path')
    relative = Path(value)
    if relative.is_absolute() or '..' in relative.parts:
        raise ValueError('corpus path escapes its root')
    path = root / relative
    if path.is_symlink() or not path.resolve().is_relative_to(root.resolve()):
        raise ValueError('corpus path is a symlink or escapes root')
    if not path.is_file():
        raise FileNotFoundError(path)
    return path


def _oracle(oracle: dict) -> str:
    n = oracle.get('n')
    if type(n) is not int or not 1 <= n <= 100_000:
        raise ValueError('oracle workload outside bounded range')
    if oracle.get('kind') == 'sum_squares':
        result = n * (n + 1) * (2 * n + 1) // 6
    elif oracle.get('kind') == 'gcd_sum':
        modulus = oracle.get('modulus')
        if type(modulus) is not int or not 1 <= modulus <= 1_000_000:
            raise ValueError('invalid gcd modulus')
        result = sum(math.gcd(i, modulus) for i in range(1, n + 1))
    else:
        raise ValueError('unknown independent oracle')
    return f'{result}\n'


def load_corpus(path: Path) -> dict:
    payload = json.loads(read_regular_bytes(path))
    if payload.get('schema_version') != 1 or payload.get('kind') != 'khan-scalar-benchmark-corpus':
        raise ValueError('unknown corpus schema')
    cases = payload.get('cases')
    if not isinstance(cases, list) or not 1 <= len(cases) <= 20:
        raise ValueError('corpus needs 1..20 frozen cases')
    ids = [case['id'] for case in cases]
    if len(set(ids)) != len(ids):
        raise ValueError('duplicate case id')
    resolved = []
    for case in cases:
        if not isinstance(case.get('id'), str) or not case['id'].replace('-', '').isalnum():
            raise ValueError('invalid case id')
        if _oracle(case['oracle']) != case['expected_stdout']:
            raise ValueError(f"independent oracle disagrees with {case['id']}")
        item = dict(case)
        item['independent_oracle_verified'] = True
        item['inputs'] = {}
        for field in ('khan_source', 'baseline_source'):
            source = _case_path(path.parent, case[field])
            item['inputs'][field] = {'path': str(source.resolve()), 'sha256': sha256_file(source),
                                     'source_utf8': read_regular_bytes(source).decode('utf8')}
        resolved.append(item)
    return {'schema_version': 1, 'path': str(path.resolve()), 'sha256': sha256_file(path),
            'case_ids': ids, 'numeric_contract': payload['numeric_contract'], 'cases': resolved}


def tool_identity(command: str) -> dict:
    resolved = shutil.which(command) if not Path(command).is_file() else str(Path(command).resolve())
    if not resolved:
        raise FileNotFoundError(f'tool not found: {command}')
    invoked = Path(resolved).absolute()
    actual = invoked.resolve()
    probe = subprocess.run([str(invoked), '--version'], stdin=subprocess.DEVNULL,
                           capture_output=True, timeout=5, check=False)
    if probe.returncode:
        raise RuntimeError(f'version probe failed: {command}')
    identity = {'invoked_path': str(invoked), 'resolved_path': str(actual),
                'sha256': sha256_file(actual), 'version_stdout': probe.stdout.decode('utf8', errors='replace'),
                'version_stderr': probe.stderr.decode('utf8', errors='replace')}
    if invoked.name == 'rustc':
        sysroot = subprocess.run([str(invoked), '--print', 'sysroot'], stdin=subprocess.DEVNULL,
                                 capture_output=True, timeout=5, check=True).stdout.decode().strip()
        compiler = (Path(sysroot) / 'bin' / 'rustc').resolve()
        identity['compiler_component'] = {'resolved_path': str(compiler), 'sha256': sha256_file(compiler), 'sysroot': sysroot}
    return identity


def series(command: list[str], expected: bytes | None, *, samples: int, warmups: int,
           timeout: float, validate_artifact=None) -> dict:
    observations = []
    for phase, ordinal in [('cold_process', 0)] + [('warmup', i) for i in range(warmups)] + [('warm_process', i) for i in range(samples)]:
        measured = measure_process(command, expected, timeout=timeout)
        if measured['accepted'] and validate_artifact is not None:
            validation = validate_artifact()
            if not validation['accepted']:
                measured = {'accepted': False, 'failure': {'kind': 'built_artifact_failed', 'validation': validation}}
            else:
                measured['built_artifact_sha256'] = validation['artifact_sha256']
        observations.append({'phase': phase, 'ordinal': ordinal, **measured})
    # A failed trial invalidates the entire series: never summarize only survivors.
    failed = [row for row in observations if not row['accepted']]
    if failed:
        for row in observations:
            row.pop('elapsed_ns', None)
        return {'status': 'failed', 'command': command, 'observations': observations,
                'excluded_from_statistics': True, 'failure_count': len(failed)}
    warm = [row['elapsed_ns'] for row in observations if row['phase'] == 'warm_process']
    return {'status': 'measured', 'command': command, 'observations': observations,
            'cold_process_ns': observations[0]['elapsed_ns'], 'warm_process': summarize(warm),
            'excluded_from_statistics': False}


def _validate_binary(binary: Path, expected: bytes, timeout: float) -> dict:
    result = measure_process([str(binary)], expected, timeout=timeout)
    result.pop('elapsed_ns', None)
    if result['accepted']:
        result['artifact_sha256'] = sha256_file(binary)
    return result


def run(corpus_path: Path, khan: str, *, samples=3, warmups=1, timeout=5.0) -> dict:
    if type(samples) is not int or not 1 <= samples <= 100 or type(warmups) is not int or not 0 <= warmups <= 10:
        raise ValueError('samples must be 1..100 and warmups 0..10')
    if not 0 < timeout <= 30:
        raise ValueError('timeout must be greater than 0 and at most 30 seconds')
    corpus = load_corpus(corpus_path)
    tools = {'khan': tool_identity(khan), 'clang': tool_identity('clang'),
             'rustc': tool_identity('rustc'), 'python': tool_identity(sys.executable)}
    compiler = tools['khan']['invoked_path']
    clang = tools['clang']['invoked_path']
    report = {'schema_version': 1, 'kind': 'khan-scalar-process-benchmark',
              'created_at_utc': datetime.now(timezone.utc).isoformat(),
              'measurement_scope': 'real CLI compilation and whole-process startup+CPU-runtime+stdout capture; not device/GPU time',
              'qualification': False, 'publication_authorized': False,
              'environment': {'platform': platform.platform(), 'machine': platform.machine(),
                              'python': platform.python_version(), 'logical_cpu_count': os.cpu_count(),
                              'clock': vars(time.get_clock_info('perf_counter'))},
              'protocol': {'samples': samples, 'warmups': warmups, 'timeout_seconds': timeout,
                           'cold_definition': 'first process invocation per stage; filesystem/CPU caches not flushed',
                           'warm_definition': 'new processes after warmups; OS caches may be warm, process state is not reused',
                           'case_order': corpus['case_ids'], 'stage_order': ['khan_check', 'khan_reference', 'khan_native_build', 'clang_c_build', 'khan_native_run', 'clang_c_run'],
                           'native_flags': ['--experimental-llvm'], 'c_flags': ['-O2', '-std=c11'],
                           'denominator_policy': 'all frozen cases times all six stages; failures never disappear',
                           'comparison_policy': 'raw descriptive baselines only; no speedup or outperformance claim'},
              'tools': tools, 'harness': {'path': str(Path(__file__).resolve()), 'sha256': sha256_file(Path(__file__))},
              'corpus': corpus, 'results': [], 'failures': [], 'exclusions': []}
    with tempfile.TemporaryDirectory(prefix='khan-bench-') as work:
        work = Path(work)
        for case in corpus['cases']:
            source = case['inputs']['khan_source']['path']
            c_source = case['inputs']['baseline_source']['path']
            native = work / f"{case['id']}.khan"
            baseline = work / f"{case['id']}.c"
            expected = case['expected_stdout'].encode()
            stages = [
                ('khan_check', [compiler, 'check', source], case['expected_check_stdout'].encode(), None),
                ('khan_reference', [compiler, 'run', source, '--steps', '2000000'], expected, None),
                ('khan_native_build', [compiler, 'build', source, '--experimental-llvm', '-o', str(native)], f'built {native}\n'.encode(), lambda: _validate_binary(native, expected, timeout)),
                ('clang_c_build', [clang, '-O2', '-std=c11', c_source, '-o', str(baseline)], b'', lambda: _validate_binary(baseline, expected, timeout)),
                ('khan_native_run', [str(native)], expected, None),
                ('clang_c_run', [str(baseline)], expected, None),
            ]
            for stage, command, expected_output, validator in stages:
                result = series(command, expected_output, samples=samples, warmups=warmups,
                                timeout=timeout, validate_artifact=validator)
                result.update(case_id=case['id'], stage=stage)
                result['command_template'] = [part.replace(str(work), '${WORK_DIR}') for part in command]
                report['results'].append(result)
                if result['status'] != 'measured':
                    report['failures'].append({'case_id': case['id'], 'stage': stage})
                    report['exclusions'].append({'case_id': case['id'], 'stage': stage,
                                                 'reason': 'correctness/process failure; all timings rejected'})
    changed = []
    if sha256_file(Path(__file__)) != report['harness']['sha256']:
        changed.append('harness')
    if sha256_file(corpus_path) != corpus['sha256']:
        changed.append('corpus')
    for case in corpus['cases']:
        for field, source in case['inputs'].items():
            if sha256_file(Path(source['path'])) != source['sha256']:
                changed.append(f"{case['id']}:{field}")
    for name, tool in tools.items():
        if sha256_file(Path(tool['resolved_path'])) != tool['sha256']:
            changed.append(f'tool:{name}')
        if 'compiler_component' in tool:
            component = tool['compiler_component']
            if sha256_file(Path(component['resolved_path'])) != component['sha256']:
                changed.append(f'tool:{name}:compiler_component')
    report['identity_changes'] = changed
    if changed:
        # Do not present timings measured against a moving source/tool identity.
        for row in report['results']:
            row.pop('warm_process', None)
            row.pop('cold_process_ns', None)
            for observation in row['observations']:
                observation.pop('elapsed_ns', None)
            row.update(status='invalid_identity', excluded_from_statistics=True)
        report['exclusions'].append({'reason': 'source/tool identity changed', 'identities': changed})
    report['denominator'] = {'cases': len(corpus['cases']), 'stages_per_case': 6,
                             'total_case_stages': len(corpus['cases']) * 6,
                             'measured_case_stages': sum(r['status'] == 'measured' for r in report['results']),
                             'failed_case_stages': len(report['failures'])}
    report['status'] = 'measured' if not report['failures'] and not changed else 'failed'
    report['limitations'] = ['No affinity, frequency, governor or OS-cache control; process capture overhead included.',
                            'Small descriptive sample set; p95 is not a stable tail-latency estimate.',
                            'Fixed inputs are visible to optimizers; constant folding is permitted and can remove loops.',
                            'C baseline has the same algorithm/input/output and no overflowing chosen intermediates; it is not the full Khan safety contract.',
                            'Native is the explicit experimental LLVM path, not the planned MLIR or GPU implementation.',
                            'Dynamic libraries, microcode, kernel and transitive toolchain binaries are not fully hashed; no hermetic-build claim.',
                            'Compiler binary build profile is caller-selected and must be held fixed for before/after comparisons.',
                            'Recorded command templates replace temporary build paths; source texts and digests are embedded for reproduction.']
    return report


# Supplemental protocol: legacy descriptive baselines above stay unchanged.
STAT_SERIES = ('native-vs-clang', 'reference-vs-clang', 'double', 'sensitivity')
LEGACY_SCHEDULE_ALGORITHM = 'independent-pair-shuffle-v1'
BALANCED_SCHEDULE_ALGORITHM = 'balanced-pair-shuffle-v2'


def read_regular_bytes(path, maximum=4_194_304):
    if os.name!='posix' or not hasattr(os,'O_NOFOLLOW'):raise ValueError('bounded statistical reader requires POSIX no-follow support')
    descriptor=os.open(path,os.O_RDONLY|os.O_NONBLOCK|os.O_NOFOLLOW)
    try:
        metadata=os.fstat(descriptor)
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_size>maximum:raise ValueError('input must be a bounded regular file')
        with os.fdopen(descriptor,'rb',closefd=False) as stream:raw=stream.read(maximum+1)
    finally:os.close(descriptor)
    if len(raw)>maximum:raise ValueError('input byte budget exceeded')
    return raw


def validate_threshold_registry(path, design_root=None):
    registry=json.loads(read_regular_bytes(path))
    if registry.get('schema_version')!=1 or registry.get('kind')!='khan-proposed-performance-threshold-registry' or registry.get('status')!='proposed-not-approved-for-qualification':raise ValueError('threshold registry schema/status')
    snapshot=registry['canonical_snapshot'];statement=snapshot['statement']
    if hashlib.sha256(statement.encode()).hexdigest()!=snapshot['statement_sha256'] or not re.fullmatch('[0-9a-f]{64}',snapshot['source_file_sha256']):raise ValueError('canonical threshold snapshot digest')
    match=re.search(r'PERF-CPU:.*?alpha ≥([0-9]+(?:\.[0-9]+)?), beta ≥([0-9]+(?:\.[0-9]+)?), 1\.0 ≥([0-9]+(?:\.[0-9]+)?)',statement)
    if not match:raise ValueError('canonical CPU threshold statement missing')
    projection=dict(zip(('alpha','beta','1.0'),map(float,match.groups())))
    if registry['metrics']['PERF-CPU']['stages']!=projection:raise ValueError('threshold projection differs from canonical snapshot')
    if design_root is not None:
        lines=read_regular_bytes(Path(design_root)/'KHAN_PLANS_V2.md').decode().splitlines()
        actual=[line for line in lines if line.startswith('**Threshold registry.**')]
        if actual!=[statement]:raise ValueError('live design threshold statement drift')
    return registry


def _json_bytes(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':'), allow_nan=False).encode()


def threshold_verdict(interval, threshold):
    if not len(interval) == 2 or not 0 < interval[0] <= interval[1] or not 0 < threshold:
        raise ValueError('invalid threshold interval')
    return 'met' if interval[0] >= threshold else 'failed' if interval[1] < threshold else 'unmeasured'


def coefficient_of_variation(samples):
    if len(samples) < 2 or any(type(x) is not int or x <= 0 for x in samples):
        raise ValueError('positive integer samples required')
    return statistics.stdev(samples) / statistics.mean(samples)


def _bootstrap_draws(baseline, candidate, seed):
    import random
    if len(baseline) != len(candidate) or not 30 <= len(baseline) <= 300:
        raise ValueError('paired bootstrap requires 30..300 repetitions')
    if any(type(x) is not int or x <= 0 for x in baseline + candidate):
        raise ValueError('positive integer nanoseconds required')
    rng = random.Random(seed)
    draws = []
    for _ in range(10_000):
        indexes = [rng.randrange(len(baseline)) for _ in baseline]
        draws.append(statistics.median([baseline[i] for i in indexes]) /
                     statistics.median([candidate[i] for i in indexes]))
    return draws


def _interval(draws):
    ordered = sorted(draws)
    return [ordered[math.floor(.025 * (len(draws)-1))], ordered[math.ceil(.975 * (len(draws)-1))]]


def bootstrap_efficiency(baseline, candidate, *, seed):
    draws = _bootstrap_draws(baseline,candidate,seed)
    return {'efficiency':statistics.median(baseline)/statistics.median(candidate),
            'median_baseline_ns':statistics.median(baseline),'median_candidate_ns':statistics.median(candidate),
            'interval95':_interval(draws),'resamples':10_000,
            'method':'paired percentile bootstrap of ratio of medians; no outlier removal'}


def statistical_schedule(case_ids, repetitions, seed, *, algorithm=BALANCED_SCHEDULE_ALGORITHM, series=STAT_SERIES):
    import random
    if algorithm not in (LEGACY_SCHEDULE_ALGORITHM, BALANCED_SCHEDULE_ALGORITHM):
        raise ValueError('unknown schedule algorithm')
    if type(repetitions) is not int or not 30 <= repetitions <= 300 or len(case_ids) != len(set(case_ids)) or not case_ids:
        raise ValueError('fixed unique cases and 30..300 repetitions required')
    if type(seed) is not int:
        raise ValueError('integer schedule seed required')
    rng = random.Random(seed)
    schedule = []
    for case in case_ids:
        for series_id in series:
            if algorithm == LEGACY_SCHEDULE_ALGORITHM:
                # Preserve schema 1's random draws and shuffle order exactly.
                orders = []
                for _ in range(repetitions):
                    order = ['baseline','candidate']; rng.shuffle(order)
                    orders.append(order)
            else:
                # AB and BA have equal counts; choose an odd surplus at random.
                directions = [0] * (repetitions // 2) + [1] * (repetitions // 2)
                if repetitions % 2:
                    directions.append(rng.randrange(2))
                rng.shuffle(directions)
                orders = [['baseline','candidate'] if direction == 0 else ['candidate','baseline']
                          for direction in directions]
            for repetition, order in enumerate(orders):
                schedule.append({'case_id':case,'series':series_id,'repetition':repetition,'order':order})
    rng.shuffle(schedule)
    return schedule


def observe_region(command, expected, *, timeout, executions=1, delay_ns=0):
    # Local import avoids an import cycle: conformance imports sha256_file above.
    from conformance import run_process
    if type(executions) is not int or not 1 <= executions <= 64 or type(delay_ns) is not int or not 0 <= delay_ns <= 100_000_000:
        raise ValueError('region execution/delay budget')
    if not 0 < timeout <= 30 or type(expected) is not bytes:
        raise ValueError('region timeout/oracle contract')
    observations=[]; start=time.perf_counter_ns();deadline=time.monotonic()+timeout
    for _ in range(executions):
        remaining=deadline-time.monotonic()
        if remaining<=0:break
        observed=run_process(command,timeout=remaining,output_limit=65_536)
        output=observed['stdout'].encode()
        accepted=observed['termination']=='exited' and observed['returncode']==0 and not observed['stderr'] and output==expected
        observations.append({'accepted':accepted,**observed})
        if not accepted:break
    delay_start=time.perf_counter_ns()
    if delay_ns and all(x['accepted'] for x in observations):
        # Actual elapsed work, not a multiplication or invented timestamp.
        while time.perf_counter_ns()-delay_start < delay_ns and time.monotonic()<deadline:pass
    delay_end=time.perf_counter_ns()
    return {'accepted':len(observations)==executions and all(x['accepted'] for x in observations) and (not delay_ns or delay_end-delay_start>=delay_ns),
            'elapsed_ns':delay_end-start,'executions':executions,'planned_delay_ns':delay_ns,
            'actual_delay_ns':delay_end-delay_start if delay_ns else 0,'processes':observations}


def control_result(baseline, injected, *, kind, seed, cv_ceiling, actual_delays=None):
    ratio=bootstrap_efficiency(injected,baseline,seed=seed)
    cvs=[coefficient_of_variation(x) for x in (baseline,injected)]
    stable=max(cvs)<=cv_ceiling
    state='failed' if kind=='double' else 'unmeasured'
    calibrated=True
    if kind=='sensitivity':
        if actual_delays is None or len(actual_delays)!=len(baseline):raise ValueError('actual injected delays required')
        fraction=statistics.median(actual_delays)/statistics.median(baseline)
        calibrated=.027<=fraction<=.033
    elif kind!='double':raise ValueError('unknown control')
    detected=ratio['interval95'][0]>1 and (kind!='double' or ratio['efficiency']>=1.5)
    if stable and calibrated and detected:state='measured'
    return {'state':state,'slowdown':ratio,'cv':cvs,'calibrated':calibrated,'detected':detected,
            'actual_delay_fraction':fraction if kind=='sensitivity' else None,
            'scope':'real whole-process control; no device timing or timing-independence claim'}


def _timer_profile():
    last=time.perf_counter_ns(); steps=[]
    for _ in range(10_000):
        current=time.perf_counter_ns()
        if current>last:steps.append(current-last)
        last=current
    if not steps:raise ValueError('timer did not advance')
    nominal=math.ceil(time.get_clock_info('perf_counter').resolution*1e9)
    return {'clock':'perf_counter_ns','nominal_resolution_ns':nominal,'observed_min_positive_step_ns':min(steps),
            'effective_resolution_ns':max(nominal,min(steps)),
            'method':'minimum positive observed step, conservatively includes clock-call overhead'}


def preregister(corpus_path, khan, *, repetitions=30, warmups=1, seed=2906, cv_ceiling=.2, timeout=5, max_seconds=120, stage='alpha', design_root=None):
    if type(warmups) is not int or not 1<=warmups<=5 or type(seed) is not int:
        raise ValueError('each repetition needs 1..5 own warmups and an integer seed')
    if not math.isfinite(cv_ceiling) or not 0<cv_ceiling<=1 or not 0<timeout<=30 or not 10<=max_seconds<=600:
        raise ValueError('invalid preregistered variance/time budget')
    corpus=load_corpus(corpus_path)
    registry_path=Path(__file__).with_name('benchmark_thresholds.json')
    registry=validate_threshold_registry(registry_path,design_root)
    if stage not in registry['metrics']['PERF-CPU']['stages']:raise ValueError('unknown stage')
    root=Path(__file__).parent
    tools={'khan':tool_identity(khan),'clang':tool_identity('clang'),'rustc':tool_identity('rustc'),'python':tool_identity(sys.executable)}
    return {'schema_version':2,'schedule_algorithm':BALANCED_SCHEDULE_ALGORITHM,'kind':'khan-statistical-preregistration','created_at_utc':datetime.now(timezone.utc).isoformat(),
            'protocol_status':'proposed-local-experiment','qualification':False,'publication_authorized':False,
            'measurement_scope':'whole CPU processes including startup/output capture; not GPU, kernel throughput or complete language comparison',
            'corpus':corpus,'tools':tools,'evidence_class':'E-exec','environment':{'class':'host-native','profile_id':'scalar-process-statistical-v1','platform':platform.platform(),'machine':platform.machine(),'cpu_count':os.cpu_count()},
            'harness':{'path':str(Path(__file__).resolve()),'sha256':sha256_file(Path(__file__))},
            'process_runner':{'path':str(root/'conformance.py'),'sha256':sha256_file(root/'conformance.py')},
            'threshold_registry':{'path':str(registry_path),'sha256':sha256_file(registry_path),'payload':registry},
            'threshold_id':'PERF-CPU','stage':stage,'repetitions':repetitions,'warmups_per_arm_per_repetition':warmups,
            'seed':seed,'cv_ceiling':cv_ceiling,'timeout_seconds':timeout,'max_collection_seconds':max_seconds,
            'raw_byte_limit':67_108_864,'native_flags':['--experimental-llvm'],'c_flags':['-O2','-std=c11'],
            'timer':_timer_profile(),'minimum_timer_multiples':100,'maximum_batch_executions':32,
            'calibration':{'pilots_per_batch':3,'batch_rule':'double paired batch until every pilot >= minimum region; same batch for both candidates/baseline/controls'},
            'bootstrap':{'resamples':10_000,'confidence':.95,'method':'paired percentile ratio-of-medians, independently resampled cases for geometric aggregate'},
            'controls':{'double':{'method':'execute identical production command twice','minimum_observed_slowdown':1.5},
                        'sensitivity':{'method':'real busy-wait after consumed production output','minimum_detectable_effect':.03,'actual_delay_fraction_range':[.027,.033]},
                        'alpha':.05,'null':'CI lower bound <= 1 means not detected'},
            'schedule':statistical_schedule(corpus['case_ids'],repetitions,seed),
            'denominator':{'case_ids':corpus['case_ids'],'series':list(STAT_SERIES),'required_pairs':len(corpus['cases'])*len(STAT_SERIES)*repetitions},
            'baseline_coverage':{'clang':'registered','rust':'unavailable: no Rust fixture in original frozen corpus'},
            'limitations':['No affinity/governor/cache control; CV is a stability gate, never a distribution-equivalence test.',
                           'The fixed corpus permits constant folding; no arithmetic-throughput or competitor-outperformance claim.',
                           'P006 full Rust/GPU port sets and clean-checkout qualification remain open.']}


def validate_statistical_protocol(protocol):
    schema = protocol.get('schema_version')
    if type(schema) is not int or schema not in (1,2) or protocol.get('kind')!='khan-statistical-preregistration' or protocol.get('qualification') is not False or protocol.get('publication_authorized') is not False:
        raise ValueError('invalid preregistration schema/authority')
    if schema == 1:
        if 'schedule_algorithm' in protocol:
            raise ValueError('schema 1 schedule algorithm is implicit and cannot be overridden')
        algorithm = LEGACY_SCHEDULE_ALGORITHM
    else:
        if protocol.get('schedule_algorithm') != BALANCED_SCHEDULE_ALGORITHM:
            raise ValueError('unknown schema 2 schedule algorithm')
        algorithm = BALANCED_SCHEDULE_ALGORITHM
    if protocol['corpus']!=load_corpus(Path(protocol['corpus']['path'])):
        raise ValueError('embedded corpus projection differs from pinned original corpus')
    expected=statistical_schedule(protocol['corpus']['case_ids'],protocol['repetitions'],protocol['seed'],algorithm=algorithm)
    schedule=protocol['schedule']
    if not isinstance(schedule,list) or any(not isinstance(row,dict) or type(row.get('repetition')) is not int or not isinstance(row.get('order'),list) for row in schedule):
        raise ValueError('invalid frozen schedule entries')
    if protocol['schedule']!=expected or protocol['denominator']!={'case_ids':protocol['corpus']['case_ids'],'series':list(STAT_SERIES),'required_pairs':len(expected)}:
        raise ValueError('frozen denominator/schedule changed')
    if protocol['bootstrap']!={'resamples':10_000,'confidence':.95,'method':'paired percentile ratio-of-medians, independently resampled cases for geometric aggregate'}:
        raise ValueError('fixed bootstrap protocol changed')
    if not 1<=protocol['warmups_per_arm_per_repetition']<=5 or not 0<protocol['cv_ceiling']<=1 or not 0<protocol['timeout_seconds']<=30 or not 10<=protocol['max_collection_seconds']<=600:
        raise ValueError('preregistered resource/statistical bounds')
    if protocol['minimum_timer_multiples']!=100 or protocol['maximum_batch_executions']!=32 or protocol['controls']!={'double':{'method':'execute identical production command twice','minimum_observed_slowdown':1.5},'sensitivity':{'method':'real busy-wait after consumed production output','minimum_detectable_effect':.03,'actual_delay_fraction_range':[.027,.033]},'alpha':.05,'null':'CI lower bound <= 1 means not detected'}:
        raise ValueError('timer or positive-control protocol changed')
    if protocol['calibration']!={'pilots_per_batch':3,'batch_rule':'double paired batch until every pilot >= minimum region; same batch for both candidates/baseline/controls'}:
        raise ValueError('pilot/batching rule changed')
    if protocol.get('raw_byte_limit')!=67_108_864 or protocol.get('native_flags')!=['--experimental-llvm'] or protocol.get('c_flags')!=['-O2','-std=c11'] or protocol.get('evidence_class')!='E-exec' or protocol.get('environment',{}).get('class')!='host-native':
        raise ValueError('raw budget, flags or environment/evidence class changed')
    if type(protocol['timer']['effective_resolution_ns']) is not int or protocol['timer']['effective_resolution_ns']<=0:
        raise ValueError('timer resolution required')
    registry=protocol['threshold_registry']
    if validate_threshold_registry(Path(registry['path']))!=registry['payload'] or sha256_file(Path(registry['path']))!=registry['sha256']:
        raise ValueError('threshold registry drift')
    threshold=registry['payload']['metrics'][protocol['threshold_id']]['stages'][protocol['stage']]
    if type(threshold) not in (int,float) or not math.isfinite(threshold) or threshold<=0:raise ValueError('invalid registry threshold')
    return protocol


def _check_registered_inputs(protocol, *, include_khan=True):
    changed=[]
    for name in ('harness','process_runner'):
        identity=protocol[name]
        if sha256_file(Path(identity['path']))!=identity['sha256']:changed.append(name)
    corpus=protocol['corpus']
    if sha256_file(Path(corpus['path']))!=corpus['sha256']:changed.append('corpus')
    for case in corpus['cases']:
        for field,item in case['inputs'].items():
            if sha256_file(Path(item['path']))!=item['sha256']:changed.append(case['id']+':'+field)
    for name,identity in protocol['tools'].items():
        if name=='khan' and not include_khan:continue
        if sha256_file(Path(identity['resolved_path']))!=identity['sha256']:changed.append('tool:'+name)
        if 'compiler_component' in identity:
            item=identity['compiler_component']
            if sha256_file(Path(item['resolved_path']))!=item['sha256']:changed.append('tool:'+name+':component')
    return changed


def _region_valid(row, expected, minimum_ns, command=None, planned_delay=0):
    if not isinstance(row,dict) or row.get('accepted') is not True or type(row.get('elapsed_ns')) is not int or row['elapsed_ns']<minimum_ns:
        return False
    processes=row.get('processes',[])
    if len(processes)!=row.get('executions') or not processes:return False
    actual=row.get('actual_delay_ns');planned=row.get('planned_delay_ns')
    if type(actual) is not int or type(planned) is not int or planned!=planned_delay or not 0<=actual<=row['elapsed_ns'] or actual<planned or (not planned and actual):return False
    for process in processes:
        if command is not None and process.get('command')!=command:return False
        if process.get('termination')!='exited' or process.get('returncode')!=0 or process.get('stderr') or process.get('stdout')!=expected:
            return False
        if process.get('stdout_sha256')!=hashlib.sha256(expected.encode()).hexdigest():return False
    return True


def _statistical_commands(protocol,case,snapshot):
    compiler=snapshot['measurement_path'];work=Path(compiler).parent
    if not Path(compiler).is_absolute() or Path(compiler).name!='khan-compiler-snapshot':raise ValueError('compiler snapshot path contract')
    native=str(work/(case['id']+'.native'));baseline=str(work/(case['id']+'.baseline'))
    source=case['inputs']['khan_source']['path'];c_source=case['inputs']['baseline_source']['path']
    return {'check':[compiler,'check',source],
            'reference':[compiler,'run',source,'--steps','2000000'],
            'native-build':[compiler,'build',source,*protocol['native_flags'],'-o',native],
            'c-build':[protocol['tools']['clang']['invoked_path'],*protocol['c_flags'],c_source,'-o',baseline],
            'native-output':[native],'baseline-output':[baseline]}


def analyze_statistical(protocol, raw):
    """Derive all verdicts from complete raw records; never use only survivors."""
    validate_statistical_protocol(protocol)
    samples=[r for r in raw if r.get('kind')=='paired-observation']
    schedule=protocol['schedule']
    if len(samples)!=len(schedule):raise ValueError('missing raw records: frozen denominator incomplete')
    for index,(expected,row) in enumerate(zip(schedule,samples)):
        if row.get('schedule_index')!=index or any(row.get(key)!=value for key,value in expected.items()):
            raise ValueError('raw schedule identity/order mismatch')
    by_case={case['id']:case for case in protocol['corpus']['cases']}
    minimum=protocol['minimum_timer_multiples']*protocol['timer']['effective_resolution_ns']
    identity_rows=[row for row in raw if row.get('kind')=='identity-check']
    if len(identity_rows)!=1 or not isinstance(identity_rows[0].get('changed'),list):raise ValueError('one raw identity-check record required')
    identity=identity_rows[0];snapshot=identity['compiler_snapshot']
    if snapshot['sha256']!=protocol['tools']['khan']['sha256'] or snapshot['origin']!=protocol['tools']['khan']['invoked_path']:raise ValueError('compiler snapshot identity mismatch')
    if set(identity['binary_identities'])!=set(by_case):raise ValueError('binary identity denominator mismatch')
    preflight_failures={};expected_commands={};planned_delays={}
    required_roles={'check','reference','native-build','c-build','native-output','baseline-output'}
    for case_id,case in by_case.items():
        commands=_statistical_commands(protocol,case,snapshot);expected_commands[case_id]=commands;planned_delays[case_id]=0
        preparation=[row for row in raw if row.get('kind')=='preparation' and row.get('case_id')==case_id]
        if len(preparation)!=6 or {row['role'] for row in preparation}!=required_roles:raise ValueError('complete preparation evidence required')
        failures=[]
        for row in preparation:
            expected=case['expected_check_stdout'] if row['role']=='check' else '' if row['role']=='c-build' else f"built {row.get('command',['missing'])[-1]}\n" if row['role']=='native-build' else case['expected_stdout']
            if row.get('command')!=commands[row['role']] or not _region_valid(row.get('observation'),expected,0,commands[row['role']]):failures.append('production preparation failed: '+row['role'])
        binaries=identity['binary_identities'][case_id]
        if set(binaries)!={commands['native-output'][0],commands['baseline-output'][0]} or any(not isinstance(sha,str) or not re.fullmatch('[0-9a-f]{64}',sha) for sha in binaries.values()):failures.append('built artifact identity missing/mismatched')
        pilots=[row for row in raw if row.get('kind')=='pilot' and row.get('case_id')==case_id]
        if not failures:
            command_order=[commands[role] for role in ('native-output','reference','baseline-output') for _ in range(3)]
            expected_batch=1
            if not pilots or len(pilots)%9:failures.append('incomplete calibration attempt')
            for offset in range(0,len(pilots),9):
                if expected_batch>protocol['maximum_batch_executions']:
                    failures.append('calibration batch budget exceeded');break
                attempt=pilots[offset:offset+9]
                if len(attempt)!=9 or [row['command'] for row in attempt]!=command_order or any(row['batch']!=expected_batch or not _region_valid(row['observation'],case['expected_stdout'],0,row['command']) or row['observation']['executions']!=expected_batch for row in attempt):
                    failures.append('earlier calibration correctness/command/batch failure');break
                if offset+9<len(pilots) and all(row['observation']['elapsed_ns']>=minimum for row in attempt):
                    failures.append('calibration retried after successful timer sizing');break
                expected_batch*=2
            last_batch=max((row['batch'] for row in pilots),default=0)
            final_pilots=[row for row in pilots if row['batch']==last_batch]
            if not 1<=last_batch<=protocol['maximum_batch_executions'] or len(final_pilots)!=9 or [row['command'] for row in final_pilots]!=command_order or not all(_region_valid(row['observation'],case['expected_stdout'],minimum,row['command']) and row['observation']['executions']==last_batch for row in final_pilots):failures.append('timer calibration failed or missing')
            else:planned_delays[case_id]=round(statistics.median(row['observation']['elapsed_ns'] for row in final_pilots[-3:])*.03)
            if any(row.get('batch')!=last_batch for row in samples if row['case_id']==case_id):failures.append('sample batch changed after calibration')
        preflight_failures[case_id]=failures
    groups=[]; sequences={}
    for case_id in protocol['corpus']['case_ids']:
        for series_id in STAT_SERIES:
            rows=[r for r in samples if r['case_id']==case_id and r['series']==series_id]
            failure=list(preflight_failures[case_id]); values={'baseline':[],'candidate':[]};delays=[]
            for row in rows:
                if row.get('state')!='executed':failure.append(row.get('reason','not executed'));continue
                for arm in ('baseline','candidate'):
                    observed=row['arms'][arm]
                    role='native-output' if arm=='candidate' and series_id=='native-vs-clang' else 'reference' if arm=='candidate' and series_id=='reference-vs-clang' else 'baseline-output'
                    command=expected_commands[case_id][role]
                    delay=planned_delays[case_id] if arm=='candidate' and series_id=='sensitivity' else 0
                    if observed.get('command')!=command:failure.append('process command does not bind registered role')
                    warmups=observed.get('warmups',[])
                    if len(warmups)!=protocol['warmups_per_arm_per_repetition'] or not all(_region_valid(w,by_case[case_id]['expected_stdout'],0,command,delay) for w in warmups):failure.append('warmup correctness/coverage/command/control')
                    measured=observed.get('measurement')
                    if not _region_valid(measured,by_case[case_id]['expected_stdout'],minimum,command,delay):failure.append('correctness/timer-resolution/process/control failure');continue
                    expected_executions=row['batch']*(2 if series_id=='double' and arm=='candidate' else 1)
                    if measured['executions']!=expected_executions or any(w['executions']!=expected_executions for w in warmups):failure.append('execution count changed')
                    values[arm].append(measured['elapsed_ns'])
                    if series_id=='sensitivity' and arm=='candidate':delays.append(measured['actual_delay_ns'])
            base={'case_id':case_id,'series':series_id,'required_repetitions':protocol['repetitions'],'observed_repetitions':len(rows),'support_state':'experimental'}
            if failure:
                state='unsupported' if not preflight_failures[case_id] and all(row.get('state')=='unsupported' for row in rows) else 'failed'
                groups.append({**base,'state':state,'reasons':list(dict.fromkeys(failure)),'statistics_admitted':False});continue
            if series_id in ('double','sensitivity'):
                control=control_result(values['baseline'],values['candidate'],kind=series_id,seed=protocol['seed'],cv_ceiling=protocol['cv_ceiling'],actual_delays=delays if series_id=='sensitivity' else None)
                groups.append({**base,**control,'statistics_admitted':control['state']=='measured'});continue
            estimate=bootstrap_efficiency(values['baseline'],values['candidate'],seed=protocol['seed'])
            cvs=[coefficient_of_variation(values[arm]) for arm in ('baseline','candidate')]
            stable=max(cvs)<=protocol['cv_ceiling']
            groups.append({**base,'state':'measured' if stable else 'failed','reason':None if stable else 'preregistered CV ceiling exceeded','cv':cvs,'estimate':estimate,'statistics_admitted':stable})
            sequences[(case_id,series_id)]=values
    lookup={(g['case_id'],g['series']):g for g in groups}
    aggregates=[];threshold=protocol['threshold_registry']['payload']['metrics'][protocol['threshold_id']]['stages'][protocol['stage']]
    for series_id in STAT_SERIES[:2]:
        rows=[lookup[(case,series_id)] for case in protocol['corpus']['case_ids']]
        double=[lookup[(case,'double')] for case in protocol['corpus']['case_ids']]
        sensitivity=[lookup[(case,'sensitivity')] for case in protocol['corpus']['case_ids']]
        result={'series':series_id,'threshold_id':protocol['threshold_id'],'stage':protocol['stage'],'case_ids':protocol['corpus']['case_ids'],'qualification':False}
        if any(r['state']!='measured' for r in rows+double):
            result.update(verdict='failed',reason='frozen comparable set incomplete/unstable or doubled-execution control failed')
        else:
            draws=[]
            for index,case in enumerate(protocol['corpus']['case_ids']):
                pair=sequences[(case,series_id)]
                draws.append(_bootstrap_draws(pair['baseline'],pair['candidate'],protocol['seed']+index+1))
            geo=[math.exp(statistics.mean(math.log(draw[i]) for draw in draws)) for i in range(10_000)]
            point=math.exp(statistics.mean(math.log(r['estimate']['efficiency']) for r in rows))
            ci=_interval(geo);result.update(geometric_efficiency=point,interval95=ci,resamples=10_000)
            if any(r['state']!='measured' for r in sensitivity):result.update(verdict='unmeasured',reason='3% positive sensitivity control not established')
            else:result.update(verdict=threshold_verdict(ci,threshold),reason='derived from complete raw paired samples and both positive controls')
        aggregates.append(result)
    if identity_rows[0]['changed']:
        for aggregate in aggregates:aggregate.update(verdict='failed',reason='raw identity-check records input/tool drift')
    return {'groups':groups,'aggregates':aggregates,'denominator':{'cases':len(by_case),'series_per_case':len(STAT_SERIES),'required_pairs':len(schedule),'recorded_pairs':len(samples),'measured_groups':sum(g['state']=='measured' for g in groups),'failed_groups':sum(g['state']=='failed' for g in groups),'unmeasured_groups':sum(g['state']=='unmeasured' for g in groups),'unsupported_groups':sum(g['state']=='unsupported' for g in groups)},'qualification':False,'publication_authorized':False,'status':'failed' if any(x['verdict']=='failed' for x in aggregates) else 'unmeasured' if any(x['verdict']=='unmeasured' for x in aggregates) else 'measured'}


def run_statistical(protocol_path, output, expected_protocol_sha256):
    protocol_path=Path(protocol_path);output=Path(output)
    protocol_bytes=read_regular_bytes(protocol_path);protocol=json.loads(protocol_bytes)
    if not re.fullmatch('[0-9a-f]{64}',expected_protocol_sha256) or hashlib.sha256(protocol_bytes).hexdigest()!=expected_protocol_sha256:
        raise ValueError('preregistered protocol digest mismatch')
    validate_statistical_protocol(protocol)
    changed=_check_registered_inputs(protocol)
    if changed:raise ValueError('preregistered input identity changed: '+', '.join(changed))
    raw_path=output.with_suffix(output.suffix+'.raw.jsonl')
    if output.exists() or raw_path.exists():raise FileExistsError('statistical output/raw path already exists')
    start=time.monotonic();deadline=start+protocol['max_collection_seconds']
    limit=protocol['timeout_seconds']; minimum=protocol['minimum_timer_multiples']*protocol['timer']['effective_resolution_ns']
    prepared={}; raw_count=0;raw_budget_exhausted=False
    with tempfile.TemporaryDirectory(prefix='khan-statistical-') as folder, raw_path.open('xb') as raw_file:
        work=Path(folder)
        def save(value):
            nonlocal raw_count,raw_budget_exhausted
            encoded=_json_bytes(value)+b'\n'
            reserve=(len(protocol['schedule'])+200)*1024
            if value.get('kind')!='identity-check' and raw_file.tell()+len(encoded)>protocol['raw_byte_limit']-reserve:
                raw_budget_exhausted=True
                value={key:value[key] for key in ('kind','case_id','role','schedule_index','series','repetition','order','batch') if key in value}
                value.update(state='not-run',reason='raw capture budget exceeded; observations not admitted')
                encoded=_json_bytes(value)+b'\n'
            if raw_file.tell()+len(encoded)>protocol['raw_byte_limit']:raise ValueError('raw record byte budget exhausted')
            raw_file.write(encoded);raw_file.flush();raw_count+=1
        compiler=work/'khan-compiler-snapshot';shutil.copy2(protocol['tools']['khan']['invoked_path'],compiler)
        if sha256_file(compiler)!=protocol['tools']['khan']['sha256']:raise ValueError('compiler snapshot changed during copy')
        snapshot_identity={'sha256':sha256_file(compiler),'origin':protocol['tools']['khan']['invoked_path'],'measurement_path':str(compiler)}
        clang=protocol['tools']['clang']['invoked_path']
        for case in protocol['corpus']['cases']:
            expected=case['expected_stdout'].encode();source=case['inputs']['khan_source']['path'];c_source=case['inputs']['baseline_source']['path']
            native=work/(case['id']+'.native');baseline=work/(case['id']+'.baseline')
            preparation=[('check',[str(compiler),'check',source],case['expected_check_stdout'].encode()),('reference',[str(compiler),'run',source,'--steps','2000000'],expected),('native-build',[str(compiler),'build',source,'--experimental-llvm','-o',str(native)],f'built {native}\n'.encode()),('c-build',[clang,'-O2','-std=c11',c_source,'-o',str(baseline)],b''),('native-output',[str(native)],expected),('baseline-output',[str(baseline)],expected)]
            ok=True
            for role,command,want in preparation:
                if raw_budget_exhausted or time.monotonic()>=deadline:ok=False;save({'kind':'preparation','case_id':case['id'],'role':role,'state':'not-run','reason':'collection wall/raw budget'});continue
                observed=observe_region(command,want,timeout=min(limit,max(.001,deadline-time.monotonic())))
                save({'kind':'preparation','case_id':case['id'],'role':role,'command':command,'observation':observed});ok=ok and observed['accepted']
            commands={'native-vs-clang':[str(native)],'reference-vs-clang':[str(compiler),'run',source,'--steps','2000000'],'baseline':[str(baseline)]}
            batch=1;calibration=[]
            while ok:
                pilot=[]
                for command in commands.values():
                    for _ in range(protocol['calibration']['pilots_per_batch']):
                        if raw_budget_exhausted or time.monotonic()>=deadline:ok=False;break
                        measured=observe_region(command,expected,timeout=min(limit,max(.001,deadline-time.monotonic())),executions=batch)
                        pilot.append(measured);save({'kind':'pilot','case_id':case['id'],'batch':batch,'command':command,'observation':measured})
                        if not measured['accepted']:ok=False;break
                    if not ok:break
                if not ok:break
                calibration=pilot[-protocol['calibration']['pilots_per_batch']:]
                if all(x['elapsed_ns']>=minimum for x in pilot):break
                batch*=2
                if batch>protocol['maximum_batch_executions']:ok=False;break
            baseline_pilot=statistics.median([x['elapsed_ns'] for x in calibration]) if calibration else 0
            prepared[case['id']]={'ok':ok,'commands':commands,'expected':expected,'batch':batch,'delay_ns':round(baseline_pilot*.03),'identities':{str(p):sha256_file(p) for p in (native,baseline) if p.is_file()}}
        for index,entry in enumerate(protocol['schedule']):
            case=prepared[entry['case_id']];row={'kind':'paired-observation','schedule_index':index,**entry,'batch':case['batch']}
            if raw_budget_exhausted or not case['ok'] or case['delay_ns']>100_000_000 or time.monotonic()>=deadline:
                save({**row,'state':'unsupported' if not case['ok'] else 'not-run','reason':'preparation/calibration failed' if not case['ok'] else 'collection wall/delay budget'});continue
            arms={}
            for arm in entry['order']:
                candidate=arm=='candidate';series_id=entry['series']
                command=case['commands'].get(series_id,case['commands']['baseline']) if candidate else case['commands']['baseline']
                executions=case['batch']*(2 if candidate and series_id=='double' else 1)
                delay=case['delay_ns'] if candidate and series_id=='sensitivity' else 0
                warmups=[]
                for _ in range(protocol['warmups_per_arm_per_repetition']):
                    if time.monotonic()>=deadline:break
                    warmups.append(observe_region(command,case['expected'],timeout=min(limit,max(.001,deadline-time.monotonic())),executions=executions,delay_ns=delay))
                measurement=observe_region(command,case['expected'],timeout=min(limit,max(.001,deadline-time.monotonic())),executions=executions,delay_ns=delay) if time.monotonic()<deadline else None
                arms[arm]={'command':command,'warmups':warmups,'measurement':measurement}
            save({**row,'state':'executed','arms':arms})
        changed=_check_registered_inputs(protocol,include_khan=False)
        if read_regular_bytes(protocol_path)!=protocol_bytes:changed.append('preregistration')
        if raw_budget_exhausted:changed.append('raw-output-budget')
        if sha256_file(compiler)!=snapshot_identity['sha256']:changed.append('compiler-snapshot')
        for case in prepared.values():
            for path,sha in case['identities'].items():
                if sha256_file(Path(path))!=sha:changed.append(path)
        origin_changed=sha256_file(Path(protocol['tools']['khan']['resolved_path']))!=protocol['tools']['khan']['sha256']
        save({'kind':'identity-check','changed':changed,'compiler_snapshot':snapshot_identity,'compiler_origin_changed_after_snapshot':origin_changed,'binary_identities':{case_id:case['identities'] for case_id,case in prepared.items()}})
        os.fsync(raw_file.fileno())
    raw_bytes=read_regular_bytes(raw_path,protocol['raw_byte_limit'])
    raw=[json.loads(line) for line in raw_bytes.splitlines()]
    result=analyze_statistical(protocol,raw)
    if changed:
        result['status']='failed'
        for row in result['aggregates']:row.update(verdict='failed',reason='input/tool identity drift')
    report={'schema_version':1,'kind':'khan-statistical-process-report','created_at_utc':datetime.now(timezone.utc).isoformat(),'protocol':{'path':str(protocol_path),'sha256':hashlib.sha256(protocol_bytes).hexdigest()},'raw_samples':{'path':str(raw_path),'sha256':hashlib.sha256(raw_bytes).hexdigest(),'records':raw_count,'size_bytes':len(raw_bytes)},'measurement_scope':protocol['measurement_scope'],'identity_changes':changed,'compiler_snapshot':snapshot_identity,'compiler_origin_changed_after_snapshot':origin_changed,**result}
    with output.open('x') as stream:json.dump(report,stream,indent=2);stream.write('\n')
    return report

# ---------------------------------------------------------------------------------------------------
# CPU competitor-port extension (P002-T06, P006-T05).
#
# This section extends, and never re-baselines, the frozen two-case corpus: benchmarks/corpus.json, its three
# historical reports and the schema 1/2 protocols above are untouched. The supplemental workloads, independent
# Rust baselines, exact toolchain pins, separated build/launch phases, refusal cases and recorded unsupported
# ports live under benchmarks/cpu-ports/ and use their own protocol kind, so existing identities keep meaning.
# ---------------------------------------------------------------------------------------------------
CPU_PORT_ROOT = Path(__file__).resolve().parents[1] / 'benchmarks' / 'cpu-ports'
CPU_PORT_CORPUS = CPU_PORT_ROOT / 'corpus.json'
CPU_PORT_PINS = CPU_PORT_ROOT / 'toolchains.json'
CPU_PORT_SERIES = ('native-vs-clang', 'native-vs-rust', 'double', 'sensitivity')
CPU_PORT_TOOLS = ('khan', 'clang', 'rustc')
CPU_PORT_KIND = 'khan-cpu-port-extension-protocol'
CPU_PORT_REPORT_KIND = 'khan-cpu-port-extension-report'
CPU_PORT_CORPUS_KIND = 'khan-cpu-port-extension-corpus'
CPU_PORT_REFERENCE_STEPS = 2_000_000
CPU_PORT_MINIMUM_WORK_OVER_FLOOR = 5
CPU_PORT_CONTROLS = {'double': {'method': 'execute identical production command twice', 'minimum_observed_slowdown': 1.5},
                     'sensitivity': {'method': 'real busy-wait after consumed production output', 'minimum_detectable_effect': .03,
                                     'actual_delay_fraction_range': [.027, .033]},
                     'alpha': .05, 'null': 'CI lower bound <= 1 means not detected'}
CPU_PORT_BOOTSTRAP = {'resamples': 10_000, 'confidence': .95,
                      'method': 'paired percentile ratio-of-medians, independently resampled cases for geometric aggregate'}
CPU_PORT_DEFAULT_MINIMUM_REGION_NS = 4_000_000
CPU_PORT_CALIBRATION = {'pilots_per_batch': 3, 'commands': ['khan', 'clang', 'rustc', 'floor'],
                        'order': 'round-robin: every command once per round so pilots see the cache state of interleaved samples',
                        'batch_rule': 'double the paired batch until every non-floor pilot >= max(100 timer resolutions, minimum_region_ns) and the '
                                      'floor pilot >= 100 timer resolutions; same batch for every arm/control'}
# Incremental builds exist only where the toolchain really has an incremental mode: rustc -C incremental.
# The Khan CLI rebuilds from scratch (the JIT's incremental cache is a different execution path) and clang
# compiles one translation unit; both stay denominator entries instead of being relabelled full rebuilds.
CPU_PORT_INCREMENTAL_PHASES = ('incremental-initial', 'incremental-nochange', 'incremental-edit')
CPU_PORT_INCREMENTAL_UNSUPPORTED = {
    'khan': 'khan build always compiles the whole program; the checked-JIT incremental cache is a REPL/library path, not an AOT build option',
    'clang': 'clang has no incremental mode for one translation unit; object reuse needs multi-unit fixtures that this corpus does not contain'}


def _port_int(oracle, name, low, high):
    value = oracle.get(name)
    if type(value) is not int or not low <= value <= high:
        raise ValueError(f'oracle parameter {name} outside {low}..{high}')
    return value


def _port_lcg(oracle):
    """Validated linear-congruential parameters; products stay below 2^62 so every i64 port is overflow free."""
    return (_port_int(oracle, 'seed', 0, 2**31), _port_int(oracle, 'multiplier', 1, 2**31),
            _port_int(oracle, 'increment', 0, 2**31), _port_int(oracle, 'modulus', 1, 2**31))


@functools.lru_cache(maxsize=None)
def _cpu_port_oracle_cached(key):
    oracle = json.loads(key)
    kind = oracle.get('kind')
    if kind in ('sum_squares', 'gcd_sum'):
        return _oracle(oracle)
    if kind == 'collatz_sum':
        # Memoized stopping times: an algorithm unrelated to the ports' direct step counting.
        n = _port_int(oracle, 'n', 1, 2_000_000)
        steps = [0] * (n + 1)
        total = 0
        for start in range(2, n + 1):
            value, count = start, 0
            while value >= start:
                value = value // 2 if value % 2 == 0 else 3 * value + 1
                count += 1
            steps[start] = count + steps[value]
            total += steps[start]
        return f'{total}\n'
    if kind == 'sieve_count':
        n = _port_int(oracle, 'n', 2, 2_097_151)
        composite = bytearray(n + 1)
        for p in range(2, math.isqrt(n) + 1):
            if not composite[p]:
                composite[p * p::p] = b'\x01' * len(range(p * p, n + 1, p))
        return f'{n - 1 - sum(composite[2:])}\n'
    if kind == 'lcg_histogram':
        n = _port_int(oracle, 'n', 1, 20_000_000)
        buckets = _port_int(oracle, 'buckets', 1, 65_536)
        divisor = _port_int(oracle, 'divisor', 1, 2**31)
        state, multiplier, increment, modulus = _port_lcg(oracle)
        counts = [0] * buckets
        for _ in range(n):
            state = (state * multiplier + increment) % modulus
            counts[state // divisor % buckets] += 1
        return f"{sum((index + 1) * count for index, count in enumerate(counts))}\n"
    if kind == 'insertion_sort':
        n = _port_int(oracle, 'n', 1, 100_000)
        value_modulus = _port_int(oracle, 'value_modulus', 1, 2**31)
        state, multiplier, increment, modulus = _port_lcg(oracle)
        values = []
        for _ in range(n):
            state = (state * multiplier + increment) % modulus
            values.append(state % value_modulus)
        # The ports insertion-sort; the oracle uses the library sort, an independent algorithm.
        return f"{sum((index + 1) * value for index, value in enumerate(sorted(values)))}\n"
    if kind == 'matmul':
        n = _port_int(oracle, 'n', 1, 512)
        a, b = oracle.get('a'), oracle.get('b')
        for factors in (a, b):
            if not isinstance(factors, list) or len(factors) != 3 or any(type(x) is not int or x < 1 or x > 1_000_000 for x in factors):
                raise ValueError('matmul oracle needs [row factor, column factor, modulus] lists')
        rows = [[(i * a[0] + j * a[1]) % a[2] for j in range(n)] for i in range(n)]
        columns = [[(i * b[0] + j * b[1]) % b[2] for i in range(n)] for j in range(n)]
        total = trace = 0
        for i, row in enumerate(rows):
            for j, column in enumerate(columns):
                value = sum(map(operator.mul, row, column))
                total += value
                if i == j:
                    trace += value
        return f'{total}\n{trace}\n'
    if kind == 'mandelbrot':
        size = _port_int(oracle, 'size', 1, 1024)
        cap = _port_int(oracle, 'cap', 1, 1000)
        scale = _port_int(oracle, 'scale', 1, 1024)
        if scale & (scale - 1):
            raise ValueError('mandelbrot scale must be a power of two so grid points are exact')
        x_offset, y_offset = oracle.get('x_offset'), oracle.get('y_offset')
        if type(x_offset) is not float or type(y_offset) is not float:
            raise ValueError('mandelbrot offsets must be exact binary floats')
        total = 0
        for py in range(size):
            cy = py / scale - y_offset
            for px in range(size):
                cx = px / scale - x_offset
                x = y = 0.0
                count = 0
                while count < cap and x * x + y * y <= 4.0:
                    x, y = x * x - y * y + cx, 2.0 * x * y + cy
                    count += 1
                total += count
        return f'{total}\n'
    if kind == 'modpow_sum':
        n = _port_int(oracle, 'n', 1, 5_000_000)
        exponent = _port_int(oracle, 'exponent', 1, 2**31)
        modulus = _port_int(oracle, 'modulus', 2, 2**31)
        return f'{sum(pow(i, exponent, modulus) for i in range(1, n + 1))}\n'
    raise ValueError('unknown independent oracle')


def cpu_port_oracle(oracle):
    if not isinstance(oracle, dict):
        raise ValueError('oracle must be an object')
    return _cpu_port_oracle_cached(json.dumps(oracle, sort_keys=True, allow_nan=False))


def apply_cpu_port_edit(text, edit):
    """The deterministic one-literal source edit used by edit-rebuild and incremental phases."""
    if text.count(edit['literal_from']) != 1 or edit['literal_from'] == edit['literal_to']:
        raise ValueError('edit literal must occur exactly once and change the text')
    return text.replace(edit['literal_from'], edit['literal_to'], 1)


def _port_source(root, relative):
    path = _case_path(root, relative)
    return {'path': str(path.resolve()), 'sha256': sha256_file(path), 'source_utf8': read_regular_bytes(path).decode('utf8')}


def _port_edit(edit, oracle, inputs):
    if not isinstance(edit, dict) or set(edit) != {'literal_from', 'literal_to', 'oracle_overrides', 'expected_stdout'}:
        raise ValueError('edit needs literal_from, literal_to, oracle_overrides and expected_stdout')
    for field in ('khan_source', 'c_source', 'rust_source'):
        apply_cpu_port_edit(inputs[field]['source_utf8'], edit)
    overrides = edit['oracle_overrides']
    if not isinstance(overrides, dict) or not overrides or 'kind' in overrides:
        raise ValueError('edit must override at least one oracle parameter and never its kind')
    if cpu_port_oracle({**oracle, **overrides}) != edit['expected_stdout']:
        raise ValueError('independent oracle disagrees with the edited workload')
    return dict(edit)


def load_cpu_port_corpus(path=CPU_PORT_CORPUS):
    """Resolve the extension corpus: frozen original cases first, then the supplemental ports."""
    path = Path(path)
    payload = json.loads(read_regular_bytes(path))
    if payload.get('schema_version') != 1 or payload.get('kind') != CPU_PORT_CORPUS_KIND:
        raise ValueError('unknown CPU port corpus schema')
    root = path.parent
    base_meta = payload['base_corpus']
    if base_meta['path'] != '../corpus.json':
        raise ValueError('the frozen original corpus must be the sibling benchmarks/corpus.json')
    base = load_corpus(root.parent / 'corpus.json')
    if base['sha256'] != base_meta['sha256'] or base['case_ids'] != base_meta['case_ids']:
        raise ValueError('the frozen original corpus identity or case list changed')
    if set(base_meta['rust_sources']) != set(base['case_ids']) or set(base_meta['edits']) != set(base['case_ids']):
        raise ValueError('every frozen original case needs exactly one Rust baseline and edit')
    cases = []
    for case in base['cases']:
        inputs = {'khan_source': case['inputs']['khan_source'], 'c_source': case['inputs']['baseline_source'],
                  'rust_source': _port_source(root, base_meta['rust_sources'][case['id']])}
        cases.append({'id': case['id'], 'origin': 'frozen-original', 'description': case['description'],
                      'expected_stdout': case['expected_stdout'], 'expected_check_stdout': case['expected_check_stdout'],
                      'oracle': case['oracle'], 'reference': {'admitted': True, 'steps': CPU_PORT_REFERENCE_STEPS},
                      'edit': _port_edit(base_meta['edits'][case['id']], case['oracle'], inputs), 'inputs': inputs,
                      'independent_oracle_verified': True})
    for case in payload['cases']:
        if not isinstance(case.get('id'), str) or not case['id'].replace('-', '').isalnum():
            raise ValueError('invalid supplemental case id')
        if cpu_port_oracle(case['oracle']) != case['expected_stdout']:
            raise ValueError(f"independent oracle disagrees with {case['id']}")
        inputs = {field: _port_source(root, case[field]) for field in ('khan_source', 'c_source', 'rust_source')}
        if case.get('reference') != {'admitted': False, 'steps': CPU_PORT_REFERENCE_STEPS, 'returncode': 1, 'diagnostic_codes': ['R100']}:
            raise ValueError('supplemental reference admission must be the recorded step-budget refusal')
        cases.append({'id': case['id'], 'origin': 'supplement', 'description': case['description'], 'size_rationale': case['size_rationale'],
                      'expected_stdout': case['expected_stdout'], 'expected_check_stdout': case['expected_check_stdout'],
                      'oracle': case['oracle'], 'reference': case['reference'], 'edit': _port_edit(case['edit'], case['oracle'], inputs),
                      'inputs': inputs, 'independent_oracle_verified': True})
    ids = [case['id'] for case in cases]
    if len(set(ids)) != len(ids) or ids[:len(base['case_ids'])] != base['case_ids']:
        raise ValueError('duplicate case id or reordered frozen originals')
    refusals = []
    for refusal in payload['refusals']:
        if set(refusal) != {'id', 'khan_source', 'rust_source', 'expected_stdout', 'khan_stderr', 'diagnostic_code',
                            'rust_returncode', 'rust_stderr_contains', 'c_baseline', 'description'}:
            raise ValueError('invalid refusal entry')
        refusals.append({**refusal, 'inputs': {field: _port_source(root, refusal[field]) for field in ('khan_source', 'rust_source')}})
    unsupported = []
    for entry in payload['unsupported']:
        if set(entry) != {'id', 'reason', 'probe'} or entry['probe'].get('kind') not in ('khan-check-diagnostic', 'llvm-runtime-check-sites'):
            raise ValueError('invalid unsupported-port entry')
        probe = dict(entry['probe'])
        probe['source'] = _port_source(root, probe.pop('source_path'))
        unsupported.append({'id': entry['id'], 'reason': entry['reason'], 'probe': probe})
    floor = _port_source(root, payload['floor']['c_source'])
    names = [*ids, *(r['id'] for r in refusals), *(u['id'] for u in unsupported)]
    if len(set(names)) != len(names):
        raise ValueError('port ids must be unique across timed, refusal and unsupported entries')
    return {'schema_version': 1, 'kind': CPU_PORT_CORPUS_KIND, 'path': str(path.resolve()), 'sha256': sha256_file(path),
            'set_id': payload['set_id'], 'numeric_contract': payload['numeric_contract'],
            'base_corpus': {'path': base['path'], 'sha256': base['sha256'], 'case_ids': base['case_ids']},
            'case_ids': ids, 'cases': cases, 'floor': {'c_source': floor, 'expected_stdout': payload['floor']['expected_stdout']},
            'refusals': refusals, 'unsupported': unsupported}


def load_cpu_port_pins(path=CPU_PORT_PINS):
    pins = json.loads(read_regular_bytes(path))
    if pins.get('schema_version') != 1 or pins.get('kind') != 'khan-cpu-port-toolchain-pins':
        raise ValueError('unknown toolchain pin schema')
    return pins


def _first_line(text):
    return text.splitlines()[0] if text else ''


def cpu_port_tools(khan):
    """Resolve Khan, both baseline compilers and the linkers they invoke; verification against the pins is separate."""
    tools = {'khan': tool_identity(khan), 'clang': tool_identity('clang'), 'rustc': tool_identity('rustc'),
             'cc': tool_identity('cc'), 'ld': tool_identity('ld'), 'python': tool_identity(sys.executable)}
    clang_config = re.search(r'Configuration file: (\S+)', tools['clang']['version_stdout'])
    if clang_config:
        tools['clang']['configuration_file'] = {'path': clang_config.group(1), 'sha256': sha256_file(Path(clang_config.group(1)))}
    verbose = subprocess.run([tools['rustc']['compiler_component']['resolved_path'], '-vV'], stdin=subprocess.DEVNULL,
                             capture_output=True, timeout=10, check=True).stdout.decode()
    tools['rustc']['verbose_version'] = dict(line.split(': ', 1) for line in verbose.splitlines() if ': ' in line)
    libc = subprocess.run(['ldd', '--version'], stdin=subprocess.DEVNULL, capture_output=True, timeout=10, check=False)
    tools['libc'] = {'version_line': _first_line(libc.stdout.decode('utf8', errors='replace'))}
    return tools


def verify_cpu_port_pins(pins, tools):
    """Exact pins: any digest/version difference refuses registration instead of silently re-pinning."""
    problems = []
    clang, pinned = tools['clang'], pins['clang']
    if clang['resolved_path'] != pinned['resolved_path'] or clang['sha256'] != pinned['sha256'] or _first_line(clang['version_stdout']) != pinned['version_line']:
        problems.append('clang')
    if clang.get('configuration_file') != pinned.get('configuration_file'):
        problems.append('clang configuration file')
    rust, pinned = tools['rustc'], pins['rustc']
    verbose = rust['verbose_version']
    if (rust['compiler_component']['resolved_path'] != pinned['compiler_component_path'] or rust['compiler_component']['sha256'] != pinned['sha256']
            or verbose.get('release') != pinned['release'] or verbose.get('commit-hash') != pinned['commit_hash']
            or verbose.get('LLVM version') != pinned['llvm_version'] or verbose.get('host') != pinned['host']):
        problems.append('rustc')
    for name in ('cc', 'ld'):
        if (tools[name]['resolved_path'] != pins[name]['resolved_path'] or tools[name]['sha256'] != pins[name]['sha256']
                or _first_line(tools[name]['version_stdout']) != pins[name]['version_line']):
            problems.append(name)
    if tools['libc']['version_line'] != pins['libc']['version_line']:
        problems.append('libc')
    if problems:
        raise ValueError('toolchain pin mismatch: ' + ', '.join(problems))
    return {'verified': True, 'pins_sha256': hashlib.sha256(_json_bytes(pins)).hexdigest()}


def _text_sha256(text):
    return hashlib.sha256(text.encode('utf8')).hexdigest()


def cpu_port_plan(protocol, case, work):
    """Deterministic commands for every check, build and first-launch step of one timed case under `work`."""
    work = Path(work)
    folder = work / case['id']
    flags = protocol['toolchain_flags']
    compilers = {'khan': str(work / 'khan-compiler-snapshot'), 'clang': protocol['tools']['clang']['invoked_path'],
                 'rustc': protocol['tools']['rustc']['compiler_component']['resolved_path']}
    fields = {'khan': 'khan_source', 'clang': 'c_source', 'rustc': 'rust_source'}
    suffix = {'khan': 'kh', 'clang': 'c', 'rustc': 'rs'}
    original = {tool: case['inputs'][fields[tool]] for tool in CPU_PORT_TOOLS}
    edited = {tool: apply_cpu_port_edit(original[tool]['source_utf8'], case['edit']) for tool in CPU_PORT_TOOLS}

    def build(tool, phase, repetition, source, source_sha, output, validation, extra=()):
        output = str(output)
        if tool == 'khan':
            command = [compilers[tool], 'build', source, *flags['khan'], '-o', output]
        else:
            command = [compilers[tool], *flags[tool], *extra, source, '-o', output]
        return {'tool': tool, 'phase': phase, 'repetition': repetition, 'supported': True, 'command': command, 'artifact': output,
                'source': source, 'source_sha256': source_sha, 'validation': validation,
                'build_stdout': f'built {output}\n' if tool == 'khan' else ''}

    steps = []
    edit_files = {}
    for tool in CPU_PORT_TOOLS:
        steps.append(build(tool, 'cold', 0, original[tool]['path'], original[tool]['sha256'], folder / f'{tool}.cold', 'base'))
        for repetition in range(1, protocol['build_repetitions'] + 1):
            steps.append(build(tool, 'clean-rebuild', repetition, original[tool]['path'], original[tool]['sha256'],
                               folder / f'{tool}.clean-{repetition}', 'base'))
        edit_path = str(folder / f'edit.{suffix[tool]}')
        edit_files[edit_path] = edited[tool]
        for repetition in range(1, protocol['build_repetitions'] + 1):
            steps.append(build(tool, 'edit-rebuild', repetition, edit_path, _text_sha256(edited[tool]),
                               folder / f'{tool}.edit-{repetition}', 'edit'))
        if tool != 'rustc':
            for phase in CPU_PORT_INCREMENTAL_PHASES:
                steps.append({'tool': tool, 'phase': phase, 'repetition': 0, 'supported': False,
                              'reason': CPU_PORT_INCREMENTAL_UNSUPPORTED[tool]})
            continue
        incremental = folder / 'incr'
        source, cache = str(incremental / 'main.rs'), str(incremental / 'cache')
        incremental_texts = {'incremental-initial': original['rustc']['source_utf8'], 'incremental-nochange': original['rustc']['source_utf8'],
                             'incremental-edit': edited['rustc']}
        for phase, text, validation in (('incremental-initial', incremental_texts['incremental-initial'], 'base'),
                                        ('incremental-nochange', incremental_texts['incremental-nochange'], 'base'),
                                        ('incremental-edit', incremental_texts['incremental-edit'], 'edit')):
            steps.append(build(tool, phase, 0, source, _text_sha256(text), incremental / f'out-{phase}', validation,
                               ('-C', 'incremental=' + cache)))
    first_launch = [{'tool': tool, 'repetition': repetition, 'path': str(folder / 'first' / f'{tool}-{repetition}'),
                     'source': str(folder / f'{tool}.cold')}
                    for tool in CPU_PORT_TOOLS for repetition in range(protocol['first_launch_repetitions'])]
    return {'check': [compilers['khan'], 'check', original['khan']['path']],
            'reference': [compilers['khan'], 'run', original['khan']['path'], '--steps', str(case['reference']['steps'])],
            'builds': steps, 'edit_files': edit_files, 'incremental_texts': incremental_texts, 'first_launch': first_launch,
            'binaries': {tool: str(folder / f'{tool}.cold') for tool in CPU_PORT_TOOLS}}


def cpu_port_floor_plan(protocol, work):
    source = protocol['corpus']['floor']['c_source']['path']
    binary = str(Path(work) / 'startup-floor.bin')
    return {'build': [protocol['tools']['clang']['invoked_path'], *protocol['toolchain_flags']['clang'], source, '-o', binary],
            'binary': binary}


def cpu_port_refusal_plan(protocol, refusal, work):
    work = Path(work)
    flags = protocol['toolchain_flags']
    khan, rustc = str(work / 'khan-compiler-snapshot'), protocol['tools']['rustc']['compiler_component']['resolved_path']
    khan_binary, rust_binary = str(work / (refusal['id'] + '.khan')), str(work / (refusal['id'] + '.rust'))
    source, rust_source = refusal['inputs']['khan_source']['path'], refusal['inputs']['rust_source']['path']
    return {'khan-build': [khan, 'build', source, *flags['khan'], '-o', khan_binary],
            'khan-native': [khan_binary],
            'khan-reference': [khan, 'run', source, '--steps', str(CPU_PORT_REFERENCE_STEPS)],
            'rust-build': [rustc, *flags['rustc'], rust_source, '-o', rust_binary],
            'rust-run': [rust_binary]}


def cpu_port_probe_command(protocol, entry, work):
    khan = str(Path(work) / 'khan-compiler-snapshot')
    source = entry['probe']['source']['path']
    if entry['probe']['kind'] == 'khan-check-diagnostic':
        return [khan, 'check', source]
    return [khan, 'inspect', source, '--llvm']


def preregister_cpu_ports(khan, *, corpus_path=CPU_PORT_CORPUS, pins_path=CPU_PORT_PINS, repetitions=30, warmups=1, seed=2906,
                          cv_ceiling=.2, timeout=20, max_seconds=3600, stage='alpha', build_repetitions=3,
                          first_launch_repetitions=10, design_root=None, minimum_region_ns=CPU_PORT_DEFAULT_MINIMUM_REGION_NS, cpu_affinity=None):
    """Freeze the extended denominator, exact tools, phases and randomized schedule before any timing."""
    if type(warmups) is not int or not 1 <= warmups <= 5 or type(seed) is not int:
        raise ValueError('each repetition needs 1..5 own warmups and an integer seed')
    if not math.isfinite(cv_ceiling) or not 0 < cv_ceiling <= 1 or not 0 < timeout <= 60 or not 10 <= max_seconds <= 7200:
        raise ValueError('invalid preregistered variance/time budget')
    if type(build_repetitions) is not int or not 3 <= build_repetitions <= 10 or type(first_launch_repetitions) is not int or not 5 <= first_launch_repetitions <= 30:
        raise ValueError('build repetitions must be 3..10 and first-launch repetitions 5..30')
    if type(minimum_region_ns) is not int or not 100_000 <= minimum_region_ns <= 50_000_000:
        raise ValueError('minimum batch-sizing region must be 0.1..50 ms')
    if cpu_affinity is not None and (type(cpu_affinity) is not int or cpu_affinity not in os.sched_getaffinity(0)):
        raise ValueError('cpu affinity must be an allowed logical CPU number')
    corpus = load_cpu_port_corpus(corpus_path)
    pins = load_cpu_port_pins(pins_path)
    tools = cpu_port_tools(khan)
    verification = verify_cpu_port_pins(pins, tools)
    registry_path = Path(__file__).with_name('benchmark_thresholds.json')
    registry = validate_threshold_registry(registry_path, design_root)
    if stage not in registry['metrics']['PERF-CPU']['stages']:
        raise ValueError('unknown stage')
    root = Path(__file__).parent
    schedule = statistical_schedule(corpus['case_ids'], repetitions, seed, series=CPU_PORT_SERIES)
    refusal_ids = [r['id'] for r in corpus['refusals']]
    unsupported_ids = [u['id'] for u in corpus['unsupported']]
    return {'schema_version': 1, 'kind': CPU_PORT_KIND, 'created_at_utc': datetime.now(timezone.utc).isoformat(),
            'protocol_status': 'proposed-local-experiment', 'qualification': False, 'publication_authorized': False,
            'extends': {'frozen_set': 'benchmarks/corpus.json (the two-case CPU set frozen by P002-T06)',
                        'original_case_ids': corpus['base_corpus']['case_ids'], 'original_corpus_sha256': corpus['base_corpus']['sha256'],
                        'rule': 'originals stay first and unchanged; supplemental ports are a separately versioned set; nothing is re-baselined'},
            'measurement_scope': 'whole CPU processes and real compiler invocations on one host; build, first-launch and steady-state phases are separate',
            'corpus': corpus, 'pins': {'path': str(pins_path), 'sha256': sha256_file(Path(pins_path)), 'payload': pins, 'verification': verification},
            'tools': tools, 'toolchain_flags': pins['flags'], 'evidence_class': 'E-exec',
            'environment': {'class': 'host-native', 'profile_id': 'cpu-port-extension-v1', 'platform': platform.platform(),
                            'machine': platform.machine(), 'cpu_count': os.cpu_count(), 'path': os.environ.get('PATH', '')},
            'harness': {'path': str(Path(__file__).resolve()), 'sha256': sha256_file(Path(__file__))},
            'process_runner': {'path': str(root / 'conformance.py'), 'sha256': sha256_file(root / 'conformance.py')},
            'threshold_registry': {'path': str(registry_path), 'sha256': sha256_file(registry_path), 'payload': registry},
            'threshold_id': 'PERF-CPU', 'stage': stage, 'repetitions': repetitions, 'warmups_per_arm_per_repetition': warmups,
            'seed': seed, 'cv_ceiling': cv_ceiling, 'timeout_seconds': timeout, 'max_collection_seconds': max_seconds,
            'build_repetitions': build_repetitions, 'first_launch_repetitions': first_launch_repetitions,
            'raw_byte_limit': 67_108_864, 'timer': _timer_profile(), 'minimum_timer_multiples': 100, 'maximum_batch_executions': 32,
            'minimum_region_ns': minimum_region_ns, 'cpu_affinity': cpu_affinity,
            'minimum_work_over_floor': CPU_PORT_MINIMUM_WORK_OVER_FLOOR,
            'calibration': CPU_PORT_CALIBRATION, 'bootstrap': CPU_PORT_BOOTSTRAP, 'controls': CPU_PORT_CONTROLS,
            'phases': {'cold-build': 'first build of each tool in a fresh work directory; the cold artifacts are the steady-state binaries',
                       'clean-rebuild': 'repeated from-scratch builds into new output paths; operating-system caches are not flushed',
                       'edit-rebuild': 'from-scratch build of the one-literal edited source; correctness is checked against the recomputed oracle',
                       'incremental': 'rustc -C incremental only (initial, no-change, edited); Khan and clang remain unsupported denominator entries',
                       'first-launch': 'first execution of a freshly copied binary at a new path; repeated over distinct copies, never merged with steady state',
                       'steady-state': 'paired balanced randomized whole-process samples after each arm has its own warmups, with 2x and 3% controls; the batch is sized so every non-floor pilot region reaches minimum_region_ns (at most 32 executions)'},
            'series': list(CPU_PORT_SERIES), 'schedule': schedule,
            'denominator': {'timed_case_ids': corpus['case_ids'], 'refusal_ids': refusal_ids, 'unsupported_ids': unsupported_ids,
                            'ports_total': len(corpus['case_ids']) + len(refusal_ids) + len(unsupported_ids),
                            'series': list(CPU_PORT_SERIES), 'required_pairs': len(schedule)},
            'baseline_coverage': {'clang': 'registered for every timed case',
                                  'rust': 'registered: an independent Rust port exists for every timed case; refusal ports record the C baseline as unavailable'},
            'limitations': ['No governor, frequency or cache control; the whole collection is pinned to one logical CPU only when cpu_affinity is registered; CV is a stability gate, never a distribution-equivalence test.',
                            'Build durations are descriptive medians over the registered repetitions: no bootstrap, threshold or speed-ratio claim is made about compile time.',
                            'The Khan CLI is the caller-selected build; a debug CLI times Khan builds slowly, and the produced executable links the same runtime either way.',
                            'khan build invokes rustc and clang from PATH internally; both are verified by digest before and after collection.',
                            'Fixed inputs are visible to optimizers; the f64 port assumes no fast-math and no fused multiply-add on the x86-64 baseline.',
                            'The Khan reference interpreter is admitted only for the two original cases; supplemental cases are refused by its step budget (R100) and recorded as such.',
                            'Controls use the clang baseline; the Rust baseline shares the same schedule, batch and correctness gates.',
                            'Check-elimination evidence is unavailable: the compiler has no range analysis, so retained runtime checks are recorded, not eliminated ones.',
                            'One host, one kernel, one compiler pin; no qualification, publication or superiority claim.']}


def validate_cpu_port_protocol(protocol):
    if (protocol.get('schema_version') != 1 or protocol.get('kind') != CPU_PORT_KIND or protocol.get('qualification') is not False
            or protocol.get('publication_authorized') is not False):
        raise ValueError('invalid CPU port preregistration schema/authority')
    corpus = protocol['corpus']
    if corpus != load_cpu_port_corpus(corpus['path']):
        raise ValueError('embedded CPU port corpus differs from the pinned corpus files')
    pins = protocol['pins']
    if load_cpu_port_pins(Path(pins['path'])) != pins['payload'] or sha256_file(Path(pins['path'])) != pins['sha256']:
        raise ValueError('toolchain pin file drift')
    if verify_cpu_port_pins(pins['payload'], protocol['tools']) != pins['verification'] or protocol['toolchain_flags'] != pins['payload']['flags']:
        raise ValueError('recorded tools do not satisfy the exact pins')
    expected = statistical_schedule(corpus['case_ids'], protocol['repetitions'], protocol['seed'], series=CPU_PORT_SERIES)
    schedule = protocol['schedule']
    if not isinstance(schedule, list) or schedule != expected:
        raise ValueError('frozen CPU port schedule changed')
    refusal_ids, unsupported_ids = [r['id'] for r in corpus['refusals']], [u['id'] for u in corpus['unsupported']]
    if protocol['denominator'] != {'timed_case_ids': corpus['case_ids'], 'refusal_ids': refusal_ids, 'unsupported_ids': unsupported_ids,
                                   'ports_total': len(corpus['case_ids']) + len(refusal_ids) + len(unsupported_ids),
                                   'series': list(CPU_PORT_SERIES), 'required_pairs': len(expected)} or protocol['series'] != list(CPU_PORT_SERIES):
        raise ValueError('frozen extended denominator changed')
    if protocol['extends']['original_case_ids'] != corpus['base_corpus']['case_ids'] or protocol['extends']['original_corpus_sha256'] != corpus['base_corpus']['sha256']:
        raise ValueError('the frozen original set identity changed')
    if (protocol['bootstrap'] != CPU_PORT_BOOTSTRAP or protocol['controls'] != CPU_PORT_CONTROLS or protocol['calibration'] != CPU_PORT_CALIBRATION
            or protocol['minimum_timer_multiples'] != 100 or protocol['maximum_batch_executions'] != 32
            or protocol['minimum_work_over_floor'] != CPU_PORT_MINIMUM_WORK_OVER_FLOOR or protocol['raw_byte_limit'] != 67_108_864
            or protocol['evidence_class'] != 'E-exec' or protocol['environment'].get('class') != 'host-native'):
        raise ValueError('fixed statistical/control/budget protocol changed')
    if (not 1 <= protocol['warmups_per_arm_per_repetition'] <= 5 or not 0 < protocol['cv_ceiling'] <= 1 or not 0 < protocol['timeout_seconds'] <= 60
            or not 10 <= protocol['max_collection_seconds'] <= 7200 or not 3 <= protocol['build_repetitions'] <= 10
            or not 5 <= protocol['first_launch_repetitions'] <= 30 or type(protocol['minimum_region_ns']) is not int
            or not 100_000 <= protocol['minimum_region_ns'] <= 50_000_000
            or protocol['cpu_affinity'] is not None and (type(protocol['cpu_affinity']) is not int or protocol['cpu_affinity'] < 0)):
        raise ValueError('preregistered resource/statistical bounds')
    if type(protocol['timer']['effective_resolution_ns']) is not int or protocol['timer']['effective_resolution_ns'] <= 0:
        raise ValueError('timer resolution required')
    registry = protocol['threshold_registry']
    if validate_threshold_registry(Path(registry['path'])) != registry['payload'] or sha256_file(Path(registry['path'])) != registry['sha256']:
        raise ValueError('threshold registry drift')
    threshold = registry['payload']['metrics'][protocol['threshold_id']]['stages'][protocol['stage']]
    if type(threshold) not in (int, float) or not math.isfinite(threshold) or threshold <= 0:
        raise ValueError('invalid registry threshold')
    return protocol


def _cpu_port_source_files(corpus):
    files = []
    for case in corpus['cases']:
        for field, item in case['inputs'].items():
            files.append((case['id'] + ':' + field, item))
    files.append(('floor', corpus['floor']['c_source']))
    for refusal in corpus['refusals']:
        for field, item in refusal['inputs'].items():
            files.append((refusal['id'] + ':' + field, item))
    for entry in corpus['unsupported']:
        files.append((entry['id'] + ':probe', entry['probe']['source']))
    return files


def check_cpu_port_inputs(protocol, *, include_khan=True):
    """Names of every registered file, tool or pin whose digest no longer matches the preregistration."""
    changed = []
    for name in ('harness', 'process_runner'):
        if sha256_file(Path(protocol[name]['path'])) != protocol[name]['sha256']:
            changed.append(name)
    corpus = protocol['corpus']
    if sha256_file(Path(corpus['path'])) != corpus['sha256'] or sha256_file(Path(corpus['base_corpus']['path'])) != corpus['base_corpus']['sha256']:
        changed.append('corpus')
    if sha256_file(Path(protocol['pins']['path'])) != protocol['pins']['sha256']:
        changed.append('pins')
    for name, item in _cpu_port_source_files(corpus):
        if sha256_file(Path(item['path'])) != item['sha256']:
            changed.append(name)
    for name, identity in protocol['tools'].items():
        if name in ('libc',) or (name == 'khan' and not include_khan):
            continue
        if sha256_file(Path(identity['resolved_path'])) != identity['sha256']:
            changed.append('tool:' + name)
        if 'compiler_component' in identity and sha256_file(Path(identity['compiler_component']['resolved_path'])) != identity['compiler_component']['sha256']:
            changed.append('tool:' + name + ':component')
        if 'configuration_file' in identity and sha256_file(Path(identity['configuration_file']['path'])) != identity['configuration_file']['sha256']:
            changed.append('tool:' + name + ':configuration')
    return changed


@contextlib.contextmanager
def _pinned_cpu(core):
    """Pin this process (and so every child it starts) to one logical CPU while collecting; restore the mask afterwards."""
    previous = os.sched_getaffinity(0)
    if core is not None:
        os.sched_setaffinity(0, {core})
    try:
        yield
    finally:
        os.sched_setaffinity(0, previous)


def run_cpu_ports(protocol_path, output, expected_protocol_sha256):
    """Collect build, first-launch, refusal, probe and steady-state records strictly as preregistered."""
    from conformance import run_process
    protocol_path, output = Path(protocol_path), Path(output)
    protocol_bytes = read_regular_bytes(protocol_path)
    protocol = json.loads(protocol_bytes)
    if not re.fullmatch('[0-9a-f]{64}', expected_protocol_sha256) or hashlib.sha256(protocol_bytes).hexdigest() != expected_protocol_sha256:
        raise ValueError('preregistered protocol digest mismatch')
    validate_cpu_port_protocol(protocol)
    changed = check_cpu_port_inputs(protocol)
    if changed:
        raise ValueError('preregistered input identity changed: ' + ', '.join(changed))
    raw_path = output.with_suffix(output.suffix + '.raw.jsonl')
    if output.exists() or raw_path.exists():
        raise FileExistsError('CPU port output/raw path already exists')
    deadline = time.monotonic() + protocol['max_collection_seconds']
    limit = protocol['timeout_seconds']
    minimum = protocol['minimum_timer_multiples'] * protocol['timer']['effective_resolution_ns']
    sizing = max(minimum, protocol['minimum_region_ns'])
    corpus = protocol['corpus']
    state = {'records': 0, 'exhausted': False}
    load_start = os.getloadavg()
    with _pinned_cpu(protocol['cpu_affinity']), tempfile.TemporaryDirectory(prefix='khan-cpu-ports-') as folder, raw_path.open('xb') as raw_file:
        work = Path(folder)

        def save(value):
            encoded = _json_bytes(value) + b'\n'
            reserve = (len(protocol['schedule']) + 2000) * 1024
            if value.get('kind') != 'identity-check' and raw_file.tell() + len(encoded) > protocol['raw_byte_limit'] - reserve:
                state['exhausted'] = True
                value = {key: value[key] for key in ('kind', 'case_id', 'id', 'role', 'tool', 'phase', 'repetition', 'schedule_index', 'series', 'order', 'batch')
                         if key in value}
                value.update(state='not-run', reason='raw capture budget exceeded; observations not admitted')
                encoded = _json_bytes(value) + b'\n'
            if raw_file.tell() + len(encoded) > protocol['raw_byte_limit']:
                raise ValueError('raw record byte budget exhausted')
            raw_file.write(encoded)
            raw_file.flush()
            state['records'] += 1

        def remaining():
            return deadline - time.monotonic()

        def region(command, expected, executions=1, delay_ns=0):
            if state['exhausted'] or remaining() <= 0:
                return None
            return observe_region(command, expected.encode(), timeout=min(limit, max(.001, remaining())), executions=executions, delay_ns=delay_ns)

        def failing(command):
            if state['exhausted'] or remaining() <= 0:
                return None
            return run_process(command, timeout=min(limit, max(.001, remaining())), output_limit=262_144)

        def save_observation(base, command, observation):
            if observation is None:
                save({**base, 'command': command, 'state': 'not-run', 'reason': 'collection wall/raw budget'})
            else:
                save({**base, 'command': command, 'observation': observation})
            return observation

        def accepted(observation):
            return observation is not None and observation.get('accepted') is True

        compiler = work / 'khan-compiler-snapshot'
        shutil.copy2(protocol['tools']['khan']['invoked_path'], compiler)
        if sha256_file(compiler) != protocol['tools']['khan']['sha256']:
            raise ValueError('compiler snapshot changed during copy')
        snapshot = {'sha256': sha256_file(compiler), 'origin': protocol['tools']['khan']['invoked_path'], 'measurement_path': str(compiler)}
        floor = cpu_port_floor_plan(protocol, work)
        floor_expected = corpus['floor']['expected_stdout']
        save_observation({'kind': 'preparation', 'case_id': '@floor', 'role': 'build'}, floor['build'], region(floor['build'], ''))
        floor_ok = accepted(save_observation({'kind': 'preparation', 'case_id': '@floor', 'role': 'output'}, [floor['binary']],
                                             region([floor['binary']], floor_expected) if Path(floor['binary']).is_file() else None))
        prepared = {}
        for case in corpus['cases']:
            plan = cpu_port_plan(protocol, case, work)
            case_dir = work / case['id']
            (case_dir / 'first').mkdir(parents=True)
            (case_dir / 'incr').mkdir()
            for path, text in plan['edit_files'].items():
                Path(path).write_bytes(text.encode('utf8'))
            expected, edit_expected = case['expected_stdout'], case['edit']['expected_stdout']
            save_observation({'kind': 'preparation', 'case_id': case['id'], 'role': 'check'}, plan['check'], region(plan['check'], case['expected_check_stdout']))
            if case['reference']['admitted']:
                save_observation({'kind': 'preparation', 'case_id': case['id'], 'role': 'reference'}, plan['reference'], region(plan['reference'], expected))
            else:
                save_observation({'kind': 'preparation', 'case_id': case['id'], 'role': 'reference-probe'}, plan['reference'], failing(plan['reference']))
            usable = {}
            for step in plan['builds']:
                base = {'kind': 'build-phase', 'case_id': case['id'], 'tool': step['tool'], 'phase': step['phase'], 'repetition': step['repetition']}
                if not step['supported']:
                    save({**base, 'state': 'unsupported', 'reason': step['reason']})
                    continue
                if step['phase'] in plan['incremental_texts'] and step['tool'] == 'rustc':
                    Path(step['source']).write_bytes(plan['incremental_texts'][step['phase']].encode('utf8'))
                observation = region(step['command'], step['build_stdout'])
                validation = artifact_sha = None
                if accepted(observation):
                    validation = region([step['artifact']], expected if step['validation'] == 'base' else edit_expected)
                    artifact_sha = sha256_file(Path(step['artifact']))
                save({**base, 'command': step['command'], 'artifact': step['artifact'], 'source': step['source'],
                      'source_sha256': sha256_file(Path(step['source'])), 'validation_kind': step['validation'],
                      'state': 'executed' if observation is not None else 'not-run', 'observation': observation,
                      'artifact_validation': validation, 'artifact_sha256': artifact_sha})
                if step['phase'] == 'cold':
                    usable[step['tool']] = accepted(observation) and accepted(validation)
            for entry in plan['first_launch']:
                base = {'kind': 'first-launch', 'case_id': case['id'], 'tool': entry['tool'], 'repetition': entry['repetition']}
                if not usable.get(entry['tool']):
                    save({**base, 'state': 'not-run', 'reason': 'cold build or its correctness check failed'})
                    continue
                shutil.copy2(entry['source'], entry['path'])
                save_observation({**base, 'path': entry['path'], 'source_sha256': sha256_file(Path(entry['source'])),
                                  'copy_sha256': sha256_file(Path(entry['path']))}, [entry['path']], region([entry['path']], expected))
            prepared[case['id']] = {'plan': plan, 'usable': usable}
        for refusal in corpus['refusals']:
            plan = cpu_port_refusal_plan(protocol, refusal, work)
            base = {'kind': 'refusal', 'id': refusal['id']}
            save_observation({**base, 'role': 'khan-build'}, plan['khan-build'], region(plan['khan-build'], f"built {plan['khan-native'][0]}\n"))
            save_observation({**base, 'role': 'khan-native'}, plan['khan-native'], failing(plan['khan-native']))
            save_observation({**base, 'role': 'khan-reference'}, plan['khan-reference'], failing(plan['khan-reference']))
            save_observation({**base, 'role': 'rust-build'}, plan['rust-build'], region(plan['rust-build'], ''))
            save_observation({**base, 'role': 'rust-run'}, plan['rust-run'], failing(plan['rust-run']))
        for entry in corpus['unsupported']:
            command = cpu_port_probe_command(protocol, entry, work)
            save_observation({'kind': 'probe', 'id': entry['id']}, command, failing(command))
        calibrated = {}
        for case in corpus['cases']:
            plan, usable = prepared[case['id']]['plan'], prepared[case['id']]['usable']
            commands = {tool: [plan['binaries'][tool]] for tool in CPU_PORT_TOOLS}
            commands['floor'] = [floor['binary']]
            wanted = {**{tool: case['expected_stdout'] for tool in CPU_PORT_TOOLS}, 'floor': floor_expected}
            ok = floor_ok and all(usable.get(tool) for tool in CPU_PORT_TOOLS)
            batch, final = 1, []
            while ok:
                attempt = []
                for _ in range(protocol['calibration']['pilots_per_batch']):
                    for role, command in commands.items():
                        measured = region(command, wanted[role], executions=batch)
                        save_observation({'kind': 'pilot', 'case_id': case['id'], 'batch': batch, 'role': role}, command, measured)
                        if not accepted(measured):
                            ok = False
                            break
                        attempt.append((role, measured))
                    if not ok:
                        break
                if not ok:
                    break
                final = attempt
                if all(measured['elapsed_ns'] >= (minimum if role == 'floor' else sizing) for role, measured in attempt):
                    break
                batch *= 2
                if batch > protocol['maximum_batch_executions']:
                    ok = False
            clang_pilots = [measured['elapsed_ns'] for role, measured in final if role == 'clang']
            calibrated[case['id']] = {'ok': ok, 'batch': batch, 'commands': commands, 'expected': case['expected_stdout'],
                                      'delay_ns': round(statistics.median(clang_pilots) * .03) if clang_pilots else 0}
        series_commands = CPU_PORT_SERIES_TOOLS
        for index, entry in enumerate(protocol['schedule']):
            case = calibrated[entry['case_id']]
            row = {'kind': 'paired-observation', 'schedule_index': index, **entry, 'batch': case['batch']}
            if state['exhausted'] or not case['ok'] or case['delay_ns'] > 100_000_000 or remaining() <= 0:
                save({**row, 'state': 'unsupported' if not case['ok'] else 'not-run',
                      'reason': 'preparation/calibration failed' if not case['ok'] else 'collection wall/delay budget'})
                continue
            arms = {}
            baseline_tool, candidate_tool = series_commands[entry['series']]
            for arm in entry['order']:
                candidate = arm == 'candidate'
                command = case['commands'][candidate_tool if candidate else baseline_tool]
                executions = case['batch'] * (2 if candidate and entry['series'] == 'double' else 1)
                delay = case['delay_ns'] if candidate and entry['series'] == 'sensitivity' else 0
                warmups = []
                for _ in range(protocol['warmups_per_arm_per_repetition']):
                    if remaining() <= 0:
                        break
                    warmups.append(region(command, case['expected'], executions=executions, delay_ns=delay))
                arms[arm] = {'command': command, 'warmups': warmups, 'measurement': region(command, case['expected'], executions=executions, delay_ns=delay)}
            save({**row, 'state': 'executed', 'arms': arms})
        changed = check_cpu_port_inputs(protocol, include_khan=False)
        if read_regular_bytes(protocol_path) != protocol_bytes:
            changed.append('preregistration')
        if state['exhausted']:
            changed.append('raw-output-budget')
        if sha256_file(compiler) != snapshot['sha256']:
            changed.append('compiler-snapshot')
        binaries = {case_id: {path: sha256_file(Path(path)) for path in item['plan']['binaries'].values() if Path(path).is_file()}
                    for case_id, item in prepared.items()}
        floor_identity = {floor['binary']: sha256_file(Path(floor['binary']))} if Path(floor['binary']).is_file() else {}
        for identities in (*binaries.values(), floor_identity):
            for path, digest in identities.items():
                if sha256_file(Path(path)) != digest:
                    changed.append(path)
        origin_changed = sha256_file(Path(protocol['tools']['khan']['resolved_path'])) != protocol['tools']['khan']['sha256']
        save({'kind': 'identity-check', 'changed': changed, 'compiler_snapshot': snapshot, 'affinity': sorted(os.sched_getaffinity(0)),
              'compiler_origin_changed_after_snapshot': origin_changed, 'binary_identities': binaries, 'floor_identity': floor_identity})
        os.fsync(raw_file.fileno())
        load_end = os.getloadavg()
    raw_bytes = read_regular_bytes(raw_path, protocol['raw_byte_limit'])
    raw = [json.loads(line) for line in raw_bytes.splitlines()]
    result = analyze_cpu_ports(protocol, raw)
    report = {'schema_version': 1, 'kind': CPU_PORT_REPORT_KIND, 'created_at_utc': datetime.now(timezone.utc).isoformat(),
              'protocol': {'path': str(protocol_path), 'sha256': hashlib.sha256(protocol_bytes).hexdigest()},
              'raw_samples': {'path': str(raw_path), 'sha256': hashlib.sha256(raw_bytes).hexdigest(), 'records': state['records'], 'size_bytes': len(raw_bytes)},
              'measurement_scope': protocol['measurement_scope'], 'identity_changes': changed, 'compiler_snapshot': snapshot,
              'host_load_average': {'start_1_5_15_minutes': list(load_start), 'end_1_5_15_minutes': list(load_end), 'logical_cpus': os.cpu_count(),
                                    'note': 'recorded, never used to filter samples; load from other processes inflates variance and fails the CV gate'},
              'compiler_origin_changed_after_snapshot': origin_changed, **result}
    with output.open('x') as stream:
        json.dump(report, stream, indent=2)
        stream.write('\n')
    return report


CPU_PORT_SERIES_TOOLS = {'native-vs-clang': ('clang', 'khan'), 'native-vs-rust': ('rustc', 'khan'), 'double': ('clang', 'clang'),
                         'sensitivity': ('clang', 'clang')}
CPU_PORT_CV_REASON = 'preregistered CV ceiling exceeded'
HEX64 = re.compile('[0-9a-f]{64}')


def _failure_region_valid(observation, *, stdout, returncode, stderr=None, stderr_contains=None, codes=None, command=None):
    """An expected refusal: the process must exit with exactly this status, output and diagnostic."""
    if not isinstance(observation, dict) or observation.get('termination') != 'exited' or observation.get('returncode') != returncode:
        return False
    if command is not None and observation.get('command') != command:
        return False
    if observation.get('stdout') != stdout or (stderr is not None and observation.get('stderr') != stderr):
        return False
    if stderr_contains is not None and stderr_contains not in observation.get('stderr', ''):
        return False
    return codes is None or observation.get('diagnostic_codes') == codes


def _stats(values):
    ordered = sorted(values)
    return {'count': len(values), 'raw_ns': list(values), 'median_ns': statistics.median(values), 'minimum_ns': ordered[0], 'maximum_ns': ordered[-1]}


def _build_row_problems(step, row, case):
    problems = []
    if not isinstance(row, dict):
        return ['missing build record']
    for key in ('tool', 'phase', 'repetition'):
        if row.get(key) != step[key]:
            problems.append('record identity ' + key)
    if not step['supported']:
        if row.get('state') != 'unsupported' or row.get('reason') != step['reason']:
            problems.append('unsupported marker missing or altered')
        return problems
    for key, field in (('command', 'command'), ('artifact', 'artifact'), ('source', 'source'), ('source_sha256', 'source_sha256'),
                       ('validation_kind', 'validation')):
        if row.get(key) != step[field]:
            problems.append('mismatched ' + key)
    if not _region_valid(row.get('observation'), step['build_stdout'], 0, step['command']):
        problems.append('build command failed or was not admitted')
    expected = case['expected_stdout'] if step['validation'] == 'base' else case['edit']['expected_stdout']
    if not _region_valid(row.get('artifact_validation'), expected, 0, [step['artifact']]):
        problems.append('built artifact failed its correctness check')
    if not isinstance(row.get('artifact_sha256'), str) or not HEX64.fullmatch(row['artifact_sha256']):
        problems.append('artifact digest missing')
    return problems


def _analyze_cpu_port_case(protocol, case, work, raw, identity, floor_plan, floor_ok, floor_expected):
    plan = cpu_port_plan(protocol, case, work)
    cid = case['id']
    failures = {}

    def fail(key, reason):
        failures.setdefault(key, []).append(reason)

    prepared = [row for row in raw if row.get('kind') == 'preparation' and row.get('case_id') == cid]
    roles = ['check', 'reference' if case['reference']['admitted'] else 'reference-probe']
    by_role = {row.get('role'): row for row in prepared}
    if len(prepared) != 2 or set(by_role) != set(roles):
        fail('preparation', 'complete preparation evidence required')
    else:
        if by_role['check'].get('command') != plan['check'] or not _region_valid(by_role['check'].get('observation'), case['expected_check_stdout'], 0, plan['check']):
            fail('preparation', 'khan check failed or its command changed')
        reference = by_role[roles[1]]
        if reference.get('command') != plan['reference']:
            fail('preparation', 'reference command changed')
        elif case['reference']['admitted']:
            if not _region_valid(reference.get('observation'), case['expected_stdout'], 0, plan['reference']):
                fail('preparation', 'reference execution failed the independent oracle')
        elif not _failure_region_valid(reference.get('observation'), stdout='', returncode=1, codes=case['reference']['diagnostic_codes'], command=plan['reference']):
            fail('preparation', 'reference step-budget refusal not observed')
    rows = [row for row in raw if row.get('kind') == 'build-phase' and row.get('case_id') == cid]
    builds, cold = {}, {}
    if len(rows) != len(plan['builds']):
        fail('build', 'complete build-phase evidence required')
        rows = []
    for step, row in zip(plan['builds'], rows):
        slot = builds.setdefault(step['tool'], {}).setdefault(step['phase'], {'values': [], 'problems': [], 'unsupported': None})
        problems = _build_row_problems(step, row, case)
        if not step['supported']:
            slot['unsupported'] = step['reason']
            if problems:
                slot['problems'].extend(problems)
                fail('build:' + step['tool'], step['phase'] + ': ' + '; '.join(problems))
            continue
        if problems:
            slot['problems'].extend(problems)
            fail('build:' + step['tool'], step['phase'] + ': ' + '; '.join(problems))
        else:
            slot['values'].append(row['observation']['elapsed_ns'])
            if step['phase'] == 'cold':
                cold[step['tool']] = row['artifact_sha256']
    summary = {}
    for tool, phases in builds.items():
        summary[tool] = {}
        for phase, slot in phases.items():
            if slot['unsupported'] and not slot['problems']:
                summary[tool][phase] = {'state': 'unsupported', 'reason': slot['unsupported']}
            elif slot['problems'] or not slot['values']:
                summary[tool][phase] = {'state': 'failed', 'reasons': list(dict.fromkeys(slot['problems'])) or ['no admitted build']}
            else:
                summary[tool][phase] = {'state': 'measured', **_stats(slot['values'])}
    recorded = identity['binary_identities'].get(cid, {})
    for tool in CPU_PORT_TOOLS:
        if tool in cold and recorded.get(plan['binaries'][tool]) != cold[tool]:
            fail('build:' + tool, 'built artifact identity missing or changed after the run')
            cold.pop(tool)
    launches = [row for row in raw if row.get('kind') == 'first-launch' and row.get('case_id') == cid]
    launch_values = {tool: [] for tool in CPU_PORT_TOOLS}
    launch_problems = {tool: [] for tool in CPU_PORT_TOOLS}
    if len(launches) != len(plan['first_launch']):
        fail('first-launch', 'complete first-launch evidence required')
        launches = []
    for entry, row in zip(plan['first_launch'], launches):
        tool = entry['tool']
        digest = cold.get(tool)
        if (row.get('tool'), row.get('repetition'), row.get('path'), row.get('command')) != (tool, entry['repetition'], entry['path'], [entry['path']]):
            launch_problems[tool].append('first-launch identity or command mismatch')
        elif digest is None or row.get('source_sha256') != digest or row.get('copy_sha256') != digest:
            launch_problems[tool].append('copied binary does not match the validated cold artifact')
        elif not _region_valid(row.get('observation'), case['expected_stdout'], 0, [entry['path']]):
            launch_problems[tool].append('first launch failed its correctness check')
        else:
            launch_values[tool].append(row['observation']['elapsed_ns'])
    first_launch = {}
    for tool in CPU_PORT_TOOLS:
        if launch_problems[tool] or len(launch_values[tool]) != protocol['first_launch_repetitions']:
            first_launch[tool] = {'state': 'failed', 'reasons': list(dict.fromkeys(launch_problems[tool])) or ['missing first-launch samples']}
            fail('first-launch:' + tool, '; '.join(first_launch[tool]['reasons']))
        else:
            first_launch[tool] = {'state': 'measured', **_stats(launch_values[tool])}
    gates = [key for key in failures if key in ('preparation', 'build') or key.startswith('build:') and any(r.startswith('cold') for r in failures[key])]
    delay_ns, floor_median, last_batch = 0, None, 0
    if not gates and not floor_ok:
        fail('floor', 'startup-floor program did not build or print its oracle')
    if not gates and floor_ok:
        pilots = [row for row in raw if row.get('kind') == 'pilot' and row.get('case_id') == cid]
        commands = {tool: [plan['binaries'][tool]] for tool in CPU_PORT_TOOLS}
        commands['floor'] = [floor_plan['binary']]
        wanted = {**{tool: case['expected_stdout'] for tool in CPU_PORT_TOOLS}, 'floor': floor_expected}
        per_attempt = len(CPU_PORT_CALIBRATION['commands']) * CPU_PORT_CALIBRATION['pilots_per_batch']
        role_order = list(CPU_PORT_CALIBRATION['commands']) * CPU_PORT_CALIBRATION['pilots_per_batch']
        minimum = protocol['minimum_timer_multiples'] * protocol['timer']['effective_resolution_ns']
        sizing = max(minimum, protocol['minimum_region_ns'])
        if not pilots or len(pilots) % per_attempt or any(type(row.get('batch')) is not int or row.get('role') not in commands for row in pilots):
            fail('calibration', 'incomplete calibration attempt')
        else:
            expected_batch = 1
            for offset in range(0, len(pilots), per_attempt):
                if expected_batch > protocol['maximum_batch_executions']:
                    fail('calibration', 'calibration batch budget exceeded')
                    break
                attempt = pilots[offset:offset + per_attempt]
                if [row['role'] for row in attempt] != role_order or any(
                        row.get('command') != commands[row['role']] or row['batch'] != expected_batch
                        or not _region_valid(row.get('observation'), wanted[row['role']], 0, row['command'])
                        or row['observation']['executions'] != expected_batch for row in attempt):
                    fail('calibration', 'earlier calibration correctness/command/batch failure')
                    break
                if offset + per_attempt < len(pilots) and all(row['observation']['elapsed_ns'] >= (minimum if row['role'] == 'floor' else sizing) for row in attempt):
                    fail('calibration', 'calibration retried after successful timer sizing')
                    break
                expected_batch *= 2
            last_batch = max(row['batch'] for row in pilots)
            final = [row for row in pilots if row['batch'] == last_batch]
            if (not 1 <= last_batch <= protocol['maximum_batch_executions'] or [row['role'] for row in final] != role_order
                    or not all(_region_valid(row['observation'], wanted[row['role']], minimum if row['role'] == 'floor' else sizing, row['command'])
                               and row['observation']['executions'] == last_batch for row in final)):
                fail('calibration', 'timer calibration failed or missing')
            else:
                delay_ns = round(statistics.median(row['observation']['elapsed_ns'] for row in final if row['role'] == 'clang') * .03)
                floor_median = statistics.median(row['observation']['elapsed_ns'] for row in final if row['role'] == 'floor')
    gate_failed = any(key in failures for key in ('preparation', 'build', 'floor', 'calibration')) or any(
        key in failures and any(r.startswith('cold') for r in failures[key]) for key in ('build:khan', 'build:clang', 'build:rustc'))
    return {'plan': plan, 'failures': failures, 'gate_failed': gate_failed, 'builds': summary, 'first_launch': first_launch,
            'delay_ns': delay_ns, 'floor_median_ns': floor_median, 'batch': last_batch, 'cold_artifact_sha256': cold}


def analyze_cpu_ports(protocol, raw):
    """Derive every verdict, phase summary and port-ledger entry from complete raw records."""
    validate_cpu_port_protocol(protocol)
    corpus, schedule = protocol['corpus'], protocol['schedule']
    samples = [row for row in raw if row.get('kind') == 'paired-observation']
    if len(samples) != len(schedule):
        raise ValueError('missing raw records: frozen denominator incomplete')
    for index, (expected, row) in enumerate(zip(schedule, samples)):
        if row.get('schedule_index') != index or any(row.get(key) != value for key, value in expected.items()):
            raise ValueError('raw schedule identity/order mismatch')
    identity_rows = [row for row in raw if row.get('kind') == 'identity-check']
    if len(identity_rows) != 1 or not isinstance(identity_rows[0].get('changed'), list):
        raise ValueError('one raw identity-check record required')
    identity = identity_rows[0]
    snapshot = identity['compiler_snapshot']
    measurement = Path(snapshot['measurement_path'])
    if snapshot['sha256'] != protocol['tools']['khan']['sha256'] or snapshot['origin'] != protocol['tools']['khan']['invoked_path']:
        raise ValueError('compiler snapshot identity mismatch')
    if not measurement.is_absolute() or measurement.name != 'khan-compiler-snapshot':
        raise ValueError('compiler snapshot path contract')
    work = measurement.parent
    if set(identity['binary_identities']) != set(corpus['case_ids']):
        raise ValueError('binary identity denominator mismatch')
    floor_plan = cpu_port_floor_plan(protocol, work)
    floor_expected = corpus['floor']['expected_stdout']
    floor_rows = [row for row in raw if row.get('kind') == 'preparation' and row.get('case_id') == '@floor']
    floor_by_role = {row.get('role'): row for row in floor_rows}
    floor_ok = (len(floor_rows) == 2 and set(floor_by_role) == {'build', 'output'}
                and floor_by_role['build'].get('command') == floor_plan['build'] and _region_valid(floor_by_role['build'].get('observation'), '', 0, floor_plan['build'])
                and floor_by_role['output'].get('command') == [floor_plan['binary']]
                and _region_valid(floor_by_role['output'].get('observation'), floor_expected, 0, [floor_plan['binary']])
                and identity['floor_identity'].get(floor_plan['binary']) is not None)
    analyzed = {case['id']: _analyze_cpu_port_case(protocol, case, work, raw, identity, floor_plan, floor_ok, floor_expected) for case in corpus['cases']}
    by_case = {case['id']: case for case in corpus['cases']}
    minimum = protocol['minimum_timer_multiples'] * protocol['timer']['effective_resolution_ns']
    groups, sequences = [], {}
    for case_id in corpus['case_ids']:
        info, case = analyzed[case_id], by_case[case_id]
        for series_id in CPU_PORT_SERIES:
            rows = [row for row in samples if row['case_id'] == case_id and row['series'] == series_id]
            baseline_tool, candidate_tool = CPU_PORT_SERIES_TOOLS[series_id]
            failure = ['case gate failed: ' + key for key in info['failures'] if key in ('preparation', 'build', 'floor', 'calibration')]
            failure += [key + ': ' + reason for key in info['failures'] if key.startswith('build:') for reason in info['failures'][key] if reason.startswith('cold')]
            values, delays = {'baseline': [], 'candidate': []}, []
            if not failure and any(row.get('batch') != info['batch'] for row in rows):
                failure.append('sample batch changed after calibration')
            for row in rows if not failure else []:
                if row.get('state') != 'executed':
                    failure.append(row.get('reason', 'not executed'))
                    continue
                for arm in ('baseline', 'candidate'):
                    observed = row['arms'][arm]
                    command = [info['plan']['binaries'][candidate_tool if arm == 'candidate' else baseline_tool]]
                    delay = info['delay_ns'] if arm == 'candidate' and series_id == 'sensitivity' else 0
                    if observed.get('command') != command:
                        failure.append('process command does not bind registered role')
                    warmups = observed.get('warmups', [])
                    if len(warmups) != protocol['warmups_per_arm_per_repetition'] or not all(_region_valid(w, case['expected_stdout'], 0, command, delay) for w in warmups):
                        failure.append('warmup correctness/coverage/command/control')
                    measured = observed.get('measurement')
                    if not _region_valid(measured, case['expected_stdout'], minimum, command, delay):
                        failure.append('correctness/timer-resolution/process/control failure')
                        continue
                    executions = row['batch'] * (2 if series_id == 'double' and arm == 'candidate' else 1)
                    if measured['executions'] != executions or any(w['executions'] != executions for w in warmups):
                        failure.append('execution count changed')
                    values[arm].append(measured['elapsed_ns'])
                    if series_id == 'sensitivity' and arm == 'candidate':
                        delays.append(measured['actual_delay_ns'])
            base = {'case_id': case_id, 'series': series_id, 'required_repetitions': protocol['repetitions'], 'observed_repetitions': len(rows),
                    'support_state': 'experimental'}
            if failure:
                state = 'unsupported' if not info['gate_failed'] and rows and all(row.get('state') == 'unsupported' for row in rows) else 'failed'
                groups.append({**base, 'state': state, 'reasons': list(dict.fromkeys(failure)), 'statistics_admitted': False})
                continue
            if series_id in ('double', 'sensitivity'):
                control = control_result(values['baseline'], values['candidate'], kind=series_id, seed=protocol['seed'], cv_ceiling=protocol['cv_ceiling'],
                                         actual_delays=delays if series_id == 'sensitivity' else None)
                groups.append({**base, **control, 'statistics_admitted': control['state'] == 'measured'})
                continue
            estimate = bootstrap_efficiency(values['baseline'], values['candidate'], seed=protocol['seed'])
            cvs = [coefficient_of_variation(values[arm]) for arm in ('baseline', 'candidate')]
            stable = max(cvs) <= protocol['cv_ceiling']
            low, high = estimate['interval95']
            comparison = 'win' if low > 1 else 'loss' if high < 1 else 'inconclusive'
            groups.append({**base, 'state': 'measured' if stable else 'failed', 'reason': None if stable else CPU_PORT_CV_REASON, 'cv': cvs,
                           'estimate': estimate, 'comparison': comparison if stable else 'not-admitted', 'statistics_admitted': stable})
            sequences[(case_id, series_id)] = values
    lookup = {(g['case_id'], g['series']): g for g in groups}
    threshold = protocol['threshold_registry']['payload']['metrics'][protocol['threshold_id']]['stages'][protocol['stage']]
    subsets = {'all-extended': corpus['case_ids'], 'frozen-original': corpus['base_corpus']['case_ids']}
    aggregates = []
    for series_id in CPU_PORT_SERIES[:2]:
        for subset, ids in subsets.items():
            rows = [lookup[(case, series_id)] for case in ids]
            double = [lookup[(case, 'double')] for case in ids]
            sensitivity = [lookup[(case, 'sensitivity')] for case in ids]
            result = {'series': series_id, 'subset': subset, 'threshold_id': protocol['threshold_id'], 'stage': protocol['stage'], 'case_ids': ids,
                      'qualification': False}
            if any(row['state'] != 'measured' for row in rows + double):
                result.update(verdict='failed', reason='comparable set incomplete/unstable or doubled-execution control failed')
            else:
                draws = []
                for index, case in enumerate(ids):
                    pair = sequences[(case, series_id)]
                    draws.append(_bootstrap_draws(pair['baseline'], pair['candidate'], protocol['seed'] + index + 1))
                geometric = [math.exp(statistics.mean(math.log(draw[i]) for draw in draws)) for i in range(10_000)]
                interval = _interval(geometric)
                result.update(geometric_efficiency=math.exp(statistics.mean(math.log(row['estimate']['efficiency']) for row in rows)),
                              interval95=interval, resamples=10_000)
                if any(row['state'] != 'measured' for row in sensitivity):
                    result.update(verdict='unmeasured', reason='3% positive sensitivity control not established')
                else:
                    result.update(verdict=threshold_verdict(interval, threshold), reason='derived from complete raw paired samples and both positive controls')
            aggregates.append(result)
    if identity['changed'] or (protocol['cpu_affinity'] is not None and identity.get('affinity') != [protocol['cpu_affinity']]):
        for aggregate in aggregates:
            aggregate.update(verdict='failed', reason='raw identity-check records input/tool drift or an unapplied CPU affinity')
    case_reports = []
    for case_id in corpus['case_ids']:
        info, case = analyzed[case_id], by_case[case_id]
        floor, clang_group = info['floor_median_ns'], lookup[(case_id, 'native-vs-clang')]
        ratio = None
        if floor and (case_id, 'native-vs-clang') in sequences:
            ratio = statistics.median(sequences[(case_id, 'native-vs-clang')]['baseline']) / floor
        case_reports.append({'id': case_id, 'origin': case['origin'], 'failures': info['failures'], 'builds': info['builds'], 'first_launch': info['first_launch'],
                             'cold_artifact_sha256': info['cold_artifact_sha256'], 'calibrated_batch': info['batch'], 'startup_floor_region_ns': floor,
                             'baseline_work_over_floor': ratio,
                             'meaningful_workload': None if ratio is None else ratio >= protocol['minimum_work_over_floor'],
                             'oracle_stdout': case['expected_stdout'], 'edit_oracle_stdout': case['edit']['expected_stdout'],
                             'comparison': {'native-vs-clang': clang_group.get('comparison'), 'native-vs-rust': lookup[(case_id, 'native-vs-rust')].get('comparison')}})
    ports = []
    for case_report in case_reports:
        case_groups = [g for g in groups if g['case_id'] == case_report['id']]
        correctness = bool(case_report['failures']) or any(g['state'] in ('failed', 'unsupported') and 'reasons' in g for g in case_groups)
        ports.append({'id': case_report['id'], 'kind': 'timed', 'state': 'failed' if correctness else 'passing',
                      'timing_unstable': any(g['state'] == 'failed' and g.get('reason') == CPU_PORT_CV_REASON for g in case_groups)})
    refusal_roles = ('khan-build', 'khan-native', 'khan-reference', 'rust-build', 'rust-run')
    refusals = []
    for refusal in corpus['refusals']:
        plan = cpu_port_refusal_plan(protocol, refusal, work)
        rows = {row.get('role'): row for row in raw if row.get('kind') == 'refusal' and row.get('id') == refusal['id']}
        count = sum(1 for row in raw if row.get('kind') == 'refusal' and row.get('id') == refusal['id'])
        ok = {}
        if count == len(refusal_roles) and set(rows) == set(refusal_roles) and all(rows[role].get('command') == plan[role] for role in refusal_roles):
            native = f"built {plan['khan-native'][0]}\n"
            ok['khan-build'] = _region_valid(rows['khan-build'].get('observation'), native, 0, plan['khan-build'])
            ok['khan-native'] = _failure_region_valid(rows['khan-native'].get('observation'), stdout=refusal['expected_stdout'], returncode=1,
                                                       stderr=refusal['khan_stderr'], codes=[refusal['diagnostic_code']], command=plan['khan-native'])
            ok['khan-reference'] = _failure_region_valid(rows['khan-reference'].get('observation'), stdout=refusal['expected_stdout'], returncode=1,
                                                          codes=[refusal['diagnostic_code']], command=plan['khan-reference'])
            ok['rust-build'] = _region_valid(rows['rust-build'].get('observation'), '', 0, plan['rust-build'])
            ok['rust-run'] = _failure_region_valid(rows['rust-run'].get('observation'), stdout=refusal['expected_stdout'], returncode=refusal['rust_returncode'],
                                                    stderr_contains=refusal['rust_stderr_contains'], command=plan['rust-run'])
        else:
            ok = {role: False for role in refusal_roles}
        khan_refused = ok['khan-build'] and ok['khan-native'] and ok['khan-reference']
        rust_refused = ok['rust-build'] and ok['rust-run']
        state = 'failed' if not (khan_refused and rust_refused) else 'baseline-unavailable'
        refusals.append({'id': refusal['id'], 'kind': 'refusal', 'state': state, 'khan_refused_with_expected_diagnostic': khan_refused,
                         'baselines': {'clang': refusal['c_baseline'], 'rust': 'refused with the expected panic' if rust_refused else 'failed'},
                         'checks': ok})
    probes = []
    for entry in corpus['unsupported']:
        rows = [row for row in raw if row.get('kind') == 'probe' and row.get('id') == entry['id']]
        command, probe, observation = cpu_port_probe_command(protocol, entry, work), entry['probe'], rows[0].get('observation') if len(rows) == 1 else None
        valid = len(rows) == 1 and rows[0].get('command') == command and isinstance(observation, dict) and observation.get('command') == command
        counts = None
        if valid and probe['kind'] == 'khan-check-diagnostic':
            valid = _failure_region_valid(observation, stdout='', returncode=probe['returncode'], codes=[probe['diagnostic_code']], command=command)
        elif valid:
            text = observation.get('stdout', '')
            counts = {name: len(re.findall(r'\bcall\b[^\n]*@' + re.escape(name) + r'\(', text)) for name in probe['call_sites']}
            valid = observation.get('termination') == 'exited' and observation.get('returncode') == 0 and counts == probe['call_sites']
        probes.append({'id': entry['id'], 'kind': 'unsupported', 'state': 'unsupported' if valid else 'failed', 'reason': entry['reason'],
                       'probe_confirmed': valid, 'observed_call_sites': counts})
    ledger = ports + refusals + probes
    totals = {state: sum(1 for item in ledger if item['state'] == state) for state in ('passing', 'failed', 'unsupported', 'baseline-unavailable')}
    denominator = {'cases': len(by_case), 'series_per_case': len(CPU_PORT_SERIES), 'required_pairs': len(schedule), 'recorded_pairs': len(samples),
                   'measured_groups': sum(g['state'] == 'measured' for g in groups), 'failed_groups': sum(g['state'] == 'failed' for g in groups),
                   'unmeasured_groups': sum(g['state'] == 'unmeasured' for g in groups),
                   'unsupported_groups': sum(g['state'] == 'unsupported' for g in groups), 'ports_total': len(ledger),
                   'ports_passing': totals['passing'], 'ports_failed': totals['failed'], 'ports_unsupported': totals['unsupported'],
                   'ports_baseline_unavailable': totals['baseline-unavailable'], 'port_pass_rate': totals['passing'] / len(ledger)}
    status = 'failed' if any(item['verdict'] == 'failed' for item in aggregates) else 'unmeasured' if any(item['verdict'] == 'unmeasured' for item in aggregates) else 'measured'
    return {'cases': case_reports, 'groups': groups, 'aggregates': aggregates, 'ports': ledger, 'denominator': denominator,
            'qualification': False, 'publication_authorized': False, 'status': status}


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--corpus', type=Path)
    parser.add_argument('--khan', help='already-built local Khan CLI; this harness does not build the compiler')
    parser.add_argument('--samples', type=int)
    parser.add_argument('--warmups', type=int)
    parser.add_argument('--timeout', type=float)
    parser.add_argument('--output', type=Path)
    mode=parser.add_mutually_exclusive_group()
    mode.add_argument('--register-protocol',type=Path,help='write a new schema 2 balanced statistical preregistration without collecting workload timings')
    mode.add_argument('--protocol',type=Path,help='collect according to an immutable schema 1 historical or schema 2 balanced preregistration')
    mode.add_argument('--validate-thresholds',action='store_true',help='validate the canonical threshold snapshot without measuring workloads')
    mode.add_argument('--register-cpu-ports',type=Path,help='write a new CPU competitor-port extension preregistration (extended denominator, exact pins, phases, schedule) without timing workloads')
    mode.add_argument('--cpu-ports-protocol',type=Path,help='collect build, first-launch, refusal and steady-state records according to an immutable CPU port preregistration')
    parser.add_argument('--design-root',type=Path,help='optional live design checkout to check threshold statement drift')
    parser.add_argument('--protocol-sha256',help='required previously recorded preregistration digest for collection')
    parser.add_argument('--seed',type=int)
    parser.add_argument('--cv-ceiling',type=float)
    parser.add_argument('--max-seconds',type=float)
    parser.add_argument('--stage',choices=('alpha','beta','1.0'))
    parser.add_argument('--cpu-port-corpus',type=Path,help='CPU port extension corpus for registration (default benchmarks/cpu-ports/corpus.json)')
    parser.add_argument('--build-repetitions',type=int,help='registered from-scratch and edit rebuilds per tool for CPU port registration (3..10, default 3)')
    parser.add_argument('--first-launch-repetitions',type=int,help='registered distinct first-launch copies per tool for CPU port registration (5..30, default 10)')
    parser.add_argument('--minimum-region-ns',type=int,help='registered batch-sizing region for CPU port registration (100000..50000000, default 4000000)')
    parser.add_argument('--cpu-affinity',type=int,help='registered logical CPU the whole CPU port collection is pinned to (default: not pinned)')
    options = parser.parse_args(argv)
    try:
        corpus_path=options.corpus or Path(__file__).resolve().parents[1]/'benchmarks/corpus.json'
        cpu_only=('build_repetitions','first_launch_repetitions','cpu_port_corpus','minimum_region_ns','cpu_affinity')
        cpu_mode=bool(options.register_cpu_ports or options.cpu_ports_protocol)
        if options.design_root is not None and not (options.register_protocol or options.protocol or options.validate_thresholds or cpu_mode):raise ValueError('--design-root requires a statistical protocol or threshold validation mode')
        if options.protocol_sha256 is not None and not (options.protocol or options.cpu_ports_protocol):raise ValueError('--protocol-sha256 requires --protocol or --cpu-ports-protocol')
        if not options.register_cpu_ports and any(getattr(options,key) is not None for key in cpu_only):raise ValueError('CPU port registration options require --register-cpu-ports')
        if options.register_cpu_ports:
            if not options.khan or options.output or options.corpus is not None:raise ValueError('CPU port registration requires --khan and no report --output or legacy --corpus')
            protocol=preregister_cpu_ports(options.khan,corpus_path=options.cpu_port_corpus or CPU_PORT_CORPUS,repetitions=options.samples if options.samples is not None else 30,warmups=options.warmups if options.warmups is not None else 1,timeout=options.timeout if options.timeout is not None else 20,seed=options.seed if options.seed is not None else 2906,cv_ceiling=options.cv_ceiling if options.cv_ceiling is not None else .2,max_seconds=options.max_seconds if options.max_seconds is not None else 3600,stage=options.stage or 'alpha',build_repetitions=options.build_repetitions if options.build_repetitions is not None else 3,first_launch_repetitions=options.first_launch_repetitions if options.first_launch_repetitions is not None else 10,design_root=options.design_root,minimum_region_ns=options.minimum_region_ns if options.minimum_region_ns is not None else CPU_PORT_DEFAULT_MINIMUM_REGION_NS,cpu_affinity=options.cpu_affinity)
            validate_cpu_port_protocol(protocol)
            with options.register_cpu_ports.open('x') as stream:json.dump(protocol,stream,indent=2);stream.write('\n')
            print(json.dumps({'protocol':str(options.register_cpu_ports),'sha256':sha256_file(options.register_cpu_ports),'status':'preregistered-proposed','ports_total':protocol['denominator']['ports_total'],'required_pairs':protocol['denominator']['required_pairs'],'qualification':False}))
            return 0
        if options.cpu_ports_protocol:
            if options.output is None or options.protocol_sha256 is None or options.khan is not None or options.corpus is not None or any(getattr(options,key) is not None for key in ('samples','warmups','timeout','seed','cv_ceiling','max_seconds','stage')):
                raise ValueError('collection requires --output; workload/tool/protocol overrides are forbidden')
            if options.design_root:validate_threshold_registry(Path(__file__).with_name('benchmark_thresholds.json'),options.design_root)
            report=run_cpu_ports(options.cpu_ports_protocol,options.output,options.protocol_sha256)
            print(json.dumps({'status':report['status'],'output':str(options.output),'denominator':report['denominator'],'aggregates':report['aggregates'],'qualification':False}))
            return 0 if report['status']=='measured' else 2 if report['status']=='unmeasured' else 1
        if options.validate_thresholds:
            registry=validate_threshold_registry(Path(__file__).with_name('benchmark_thresholds.json'),options.design_root)
            print(json.dumps({'registry':'valid','canonical_statement_sha256':registry['canonical_snapshot']['statement_sha256'],'qualification':False}));return 0
        if options.register_protocol:
            if not options.khan or options.output:raise ValueError('registration requires --khan and no report --output')
            protocol=preregister(corpus_path,options.khan,repetitions=options.samples if options.samples is not None else 30,warmups=options.warmups if options.warmups is not None else 1,timeout=options.timeout if options.timeout is not None else 5,seed=options.seed if options.seed is not None else 2906,cv_ceiling=options.cv_ceiling if options.cv_ceiling is not None else .2,max_seconds=options.max_seconds if options.max_seconds is not None else 120,stage=options.stage or 'alpha',design_root=options.design_root)
            validate_statistical_protocol(protocol)
            with options.register_protocol.open('x') as stream:json.dump(protocol,stream,indent=2);stream.write('\n')
            print(json.dumps({'protocol':str(options.register_protocol),'sha256':sha256_file(options.register_protocol),'status':'preregistered-proposed','qualification':False}))
            return 0
        if options.protocol:
            if options.output is None or options.protocol_sha256 is None or options.khan is not None or options.corpus is not None or any(getattr(options,key) is not None for key in ('samples','warmups','timeout','seed','cv_ceiling','max_seconds','stage')):
                raise ValueError('collection requires --output; workload/tool/protocol overrides are forbidden')
            if options.design_root:validate_threshold_registry(Path(__file__).with_name('benchmark_thresholds.json'),options.design_root)
            report=run_statistical(options.protocol,options.output,options.protocol_sha256)
            print(json.dumps({'status':report['status'],'output':str(options.output),'denominator':report['denominator'],'aggregates':report['aggregates'],'qualification':False}))
            return 0 if report['status']=='measured' else 2 if report['status']=='unmeasured' else 1
        if options.khan is None or options.output is None:raise ValueError('legacy baseline requires --khan and --output')
        if any(getattr(options,key) is not None for key in ('seed','cv_ceiling','max_seconds','stage')):raise ValueError('statistical options require protocol registration')
        report = run(corpus_path, options.khan, samples=options.samples if options.samples is not None else 3,
                     warmups=options.warmups if options.warmups is not None else 1, timeout=options.timeout if options.timeout is not None else 5)
        # Refuse overwrite; one run creates one immutable report.
        with options.output.open('x') as file:
            json.dump(report, file, indent=2)
            file.write('\n')
        print(json.dumps({'status': report['status'], 'output': str(options.output),
                          'denominator': report['denominator'], 'qualification': False}))
        return 0 if report['status'] == 'measured' else 1
    except (ValueError, OSError, RuntimeError, KeyError, TypeError, subprocess.TimeoutExpired) as error:
        print(f'benchmark failed: {error}', file=sys.stderr)
        return 1


if __name__ == '__main__':
    raise SystemExit(main())
