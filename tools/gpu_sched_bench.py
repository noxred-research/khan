#!/usr/bin/env python3
"""P006-T02/T03/T04/T05 preregistered balanced-pair benchmark of the scheduled tiled matmul.

Compares, on the local NVIDIA GPU with native AOT cubins only,
  * the Khan 8x8 baseline schedule against the deterministic heuristic's exact-f32 schedule
    (internal pair; no registered threshold exists, so only the observed ratio is reported), and
  * cuBLAS default-math sgemm against the same heuristic schedule (external library-dispatch pair,
    judged against the proposed PERF-GPU-SPEC alpha threshold; different timing scope, never pooled).
It reuses benchmark.py's paired percentile bootstrap, variance gate and control rules and
vm_promotion.py's balanced AB/BA pair-shuffle schedule, so there is one protocol, not two.

Phases (each writes new files only; nothing is overwritten):
  prepare   build the arm runner and the cuBLAS arm, write operand files, compute independent oracles
  register  validate every arm against its oracle, calibrate region sizes, freeze protocol.json + sha256
  run       execute the frozen schedule, appending one raw row per timed process
  analyze   derive every verdict from the raw rows; a non-quiet host never yields a verdict

Quiet-host rule (frozen in the protocol): a pair is quiet only if the 1-minute load average is at
most the registered ceiling and the GPU is idle (utilization at most the registered ceiling) before
and after both processes. Any non-quiet pair makes the environment `non-quiet`; every comparison is
then `unmeasured` (ratios stay in the report as observations with no claim). Nothing here sets
qualification, and a ratio is never a superiority claim (P006-G03, P006-G04).
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import platform
import statistics
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import benchmark  # noqa: E402
from vm_promotion import balanced_schedule  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
KHAN = ROOT / 'khan'
SCHEMA_VERSION = 1
SCHEDULE_ALGORITHM = benchmark.BALANCED_SCHEDULE_ALGORITHM
BASELINE_SCHEDULE = 'baseline-8x8x8-w64'
# Frozen before the first timing: the shapes of the exploratory sweep, which is not a benchmark.
CASES = {
    'sq1024': (1, 1024, 1024, 1024),
    'ragged1000': (1, 1000, 1000, 1000),
    'batched16x256': (16, 256, 256, 256),
}
CONTROL_CASE = 'sq1024'
REGION_TARGET_NS = 100_000_000
WARMUP = 10
MIN_ITERATIONS, MAX_ITERATIONS = 20, 4000
QUIET = {'load1_max': 6.0, 'gpu_util_max_percent': 5}
CV_CEILING = 0.2
# Proposed PERF-GPU-SPEC alpha ratio (KHAN_PLANS_V2 section 4, proposed not approved); see
# benchmark_thresholds.json canonical_snapshot. Internal pairs have no registered threshold.
EXTERNAL_THRESHOLD = {'id': 'PERF-GPU-SPEC', 'stage': 'alpha', 'ratio': 0.80, 'status': 'proposed-not-approved'}
ARMS = {
    'khan-baseline-8x8': {'kind': 'khan', 'schedule': BASELINE_SCHEDULE,
                          'scope': 'production launch path: every pass launched, completion awaited, private fault word read back'},
    'khan-heuristic-exact': {'kind': 'khan', 'schedule': 'heuristic',
                             'scope': 'production launch path: every pass launched, completion awaited, private fault word read back'},
    'cublas-sgemm': {'kind': 'cublas',
                     'scope': 'library call plus stream synchronize; no fault word, no Khan runtime admission'},
}
LIMITATIONS = (
    'Wall-clock regions inside one process per repetition on a shared host and a shared GPU; no clock locking, power or thermal control is available to this user. A quiet verdict needs the registered load and idle-GPU conditions at every pair.',
    'Khan and cuBLAS timed regions have different scopes (Khan includes the private fault-word readback and runtime admission); the external pair is a library-dispatch comparison and its ratio is not a kernel-only ratio.',
    'Exact f32 means separately rounded multiply then add in ascending K order; cuBLAS uses its own accumulation order, so its results are validated by tolerance against an f64 reference, never by bit equality.',
    'Three shapes only (one square, one ragged, one batched); nothing is said about other shapes, dtypes, tensor-core modes, devices or drivers.',
    'No outlier removal. A series whose variance ceiling, controls or quiet condition fails is reported unmeasured, never as a win or a loss.',
    'The RTX 5090 is shared with a desktop session and other users; the recorded GPU utilization and compute-process list are snapshots, not isolation.',
)


# ---------------------------------------------------------------- helpers

def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_path(path: Path) -> str:
    return benchmark.sha256_file(path)


def canonical(value) -> bytes:
    return json.dumps(value, sort_keys=True, separators=(',', ':'), allow_nan=False).encode()


def run_capture(command, *, timeout=120, env=None) -> dict:
    result = subprocess.run([str(c) for c in command], stdin=subprocess.DEVNULL, capture_output=True, timeout=timeout, env=env, check=False)
    return {'command': [str(c) for c in command], 'returncode': result.returncode,
            'stdout': result.stdout.decode('utf8', 'replace'), 'stderr': result.stderr.decode('utf8', 'replace')}


def tool_version(command) -> dict:
    result = run_capture(command)
    return {'command': result['command'], 'output': (result['stdout'] or result['stderr']).strip()[:1500], 'returncode': result['returncode']}


def host_snapshot() -> dict:
    """One quiet-condition sample: load average, GPU utilization and the foreign compute processes."""
    load1 = float(Path('/proc/loadavg').read_text().split()[0])
    gpu = run_capture(['nvidia-smi', '--query-gpu=utilization.gpu,clocks.sm,clocks.max.sm,power.draw,temperature.gpu', '--format=csv,noheader,nounits'], timeout=20)
    apps = run_capture(['nvidia-smi', '--query-compute-apps=pid,process_name,used_memory', '--format=csv,noheader,nounits'], timeout=20)
    fields = [x.strip() for x in gpu['stdout'].strip().split(',')] if gpu['returncode'] == 0 and gpu['stdout'].strip() else []
    if len(fields) != 5:
        return {'ok': False, 'load1': load1, 'reason': f"nvidia-smi unavailable: {gpu['stderr'].strip()[:200]}"}
    return {'ok': True, 'load1': load1, 'gpu_util_percent': int(float(fields[0])), 'sm_clock_mhz': int(float(fields[1])),
            'sm_clock_max_mhz': int(float(fields[2])), 'power_w': float(fields[3]), 'temperature_c': int(float(fields[4])),
            'compute_processes': [line.strip() for line in apps['stdout'].splitlines() if line.strip()]}


def snapshot_quiet(snapshot: dict, quiet: dict) -> bool:
    return bool(snapshot.get('ok')) and snapshot['load1'] <= quiet['load1_max'] and snapshot['gpu_util_percent'] <= quiet['gpu_util_max_percent']


def host_facts() -> dict:
    cpu = next((line.split(':', 1)[1].strip() for line in Path('/proc/cpuinfo').read_text().splitlines() if line.startswith('model name')), 'unknown')
    return {'platform': platform.platform(), 'cpu_model': cpu, 'cpu_count': os.cpu_count(), 'snapshot': host_snapshot(),
            'nvidia_smi': run_capture(['nvidia-smi', '--query-gpu=name,driver_version,compute_cap,persistence_mode', '--format=csv'])['stdout'].strip()}


def write_new(path: Path, data: bytes) -> None:
    with open(path, 'xb') as stream:
        stream.write(data)


# ---------------------------------------------------------------- operands and independent oracles

def operands(case: str, seed: int):
    import numpy as np
    batch, m, k, n = CASES[case]
    rng = np.random.default_rng([seed, sum(map(ord, case))])
    a = rng.uniform(-1.0, 1.0, (batch, m, k)).astype(np.float32)
    b = rng.uniform(-1.0, 1.0, (batch, k, n)).astype(np.float32)
    return a, b


def sequential_f32_oracle(a, b):
    """The exact-mode contract with no Khan code: C = sum over ascending k of a*b, each product and
    each sum rounded to f32 separately (numpy elementwise f32 operations are never fused)."""
    import numpy as np
    batch, m, k = a.shape
    n = b.shape[2]
    c = np.zeros((batch, m, n), dtype=np.float32)
    for index in range(k):
        c = c + a[:, :, index:index + 1] * b[:, index:index + 1, :]
    return c


def f64_reference(a, b):
    import numpy as np
    return a.astype(np.float64) @ b.astype(np.float64)


def within_tolerance(got, reference, k: int) -> tuple[bool, float]:
    """cuBLAS accumulates in its own order: allow a standard forward-error bound k*u*sum|a||b|."""
    import numpy as np
    u = 2.0 ** -24
    scale = np.maximum(np.abs(reference), 1.0)
    error = float(np.max(np.abs(got.astype(np.float64) - reference) / scale))
    return error <= 4.0 * k * u * 16, error


# ---------------------------------------------------------------- commands

def case_args(case: str):
    return [str(x) for x in CASES[case]]


def arm_command(paths: dict, arm: str, case: str, *, warmup: int, iterations: int, extras=(), out=None) -> list[str]:
    spec = ARMS[arm]
    inputs = [str(paths['inputs'] / f'{case}-a.bin'), str(paths['inputs'] / f'{case}-b.bin')]
    if spec['kind'] == 'khan':
        return [str(paths['khan_bench']), spec['schedule'], *case_args(case), *inputs, str(warmup), str(iterations), *extras]
    return [str(paths['cublas_bench']), *case_args(case), *inputs, str(warmup), str(iterations), f'out={out}']


def arm_env(paths: dict) -> dict:
    env = dict(os.environ)
    env['CUDA_DISABLE_PTX_JIT'] = '1'
    env.pop('CUDA_FORCE_PTX_JIT', None)
    env['LD_LIBRARY_PATH'] = '/usr/local/cuda/lib64:' + env.get('LD_LIBRARY_PATH', '')
    return env


def run_process(command, env, *, timeout=300) -> dict:
    started = time.perf_counter_ns()
    result = run_capture(command, timeout=timeout, env=env)
    wall = time.perf_counter_ns() - started
    row = {'returncode': result['returncode'], 'process_wall_ns': wall, 'stderr': result['stderr'].strip()[:400]}
    if result['returncode'] == 0:
        try:
            row['report'] = json.loads(result['stdout'].strip().splitlines()[-1])
        except (ValueError, IndexError):
            row['returncode'] = -1
            row['stderr'] = 'unparsable arm output: ' + result['stdout'][:200]
    return row


def paths_of(directory: Path) -> dict:
    return {'dir': directory, 'inputs': directory / 'inputs', 'work': directory / 'work', 'khan_bench': directory / 'gpu_sched_bench',
            'cublas_bench': directory / 'gpu_sched_cublas', 'oracles': directory / 'oracles.json'}


# ---------------------------------------------------------------- prepare

def prepare(args) -> int:
    directory = Path(args.dir)
    directory.mkdir(parents=True)
    paths = paths_of(directory)
    paths['inputs'].mkdir()
    paths['work'].mkdir()
    target = Path(args.khan_binary)
    write_new(paths['khan_bench'], target.read_bytes())
    os.chmod(paths['khan_bench'], 0o755)
    source = KHAN / 'tools/gpu_sched_cublas.cpp'
    build = run_capture(['g++', '-O2', '-std=c++17', '-I/usr/local/cuda/include', source, '-L/usr/local/cuda/lib64', '-lcublas', '-lcudart', '-o', paths['cublas_bench']], timeout=300)
    if build['returncode'] != 0:
        raise SystemExit('cuBLAS arm build failed: ' + build['stderr'][:500])
    import numpy as np
    oracles = {'seed': args.data_seed, 'cases': {}}
    for case in CASES:
        a, b = operands(case, args.data_seed)
        a.tofile(paths['inputs'] / f'{case}-a.bin')
        b.tofile(paths['inputs'] / f'{case}-b.bin')
        exact = sequential_f32_oracle(a, b)
        oracles['cases'][case] = {'shape': list(CASES[case]), 'a_sha256': sha256_path(paths['inputs'] / f'{case}-a.bin'),
                                  'b_sha256': sha256_path(paths['inputs'] / f'{case}-b.bin'),
                                  'exact_f32_output_sha256': sha256_bytes(exact.tobytes()),
                                  'f64_reference_checksum': float(np.sum(f64_reference(a, b)))}
        print(case, 'oracle', oracles['cases'][case]['exact_f32_output_sha256'][:16])
    write_new(paths['oracles'], json.dumps(oracles, indent=2, sort_keys=True).encode() + b'\n')
    return 0


# ---------------------------------------------------------------- register

def series_definitions() -> list[dict]:
    series = []
    for case in CASES:
        series.append({'id': f'khan-heuristic-vs-khan-baseline@{case}', 'kind': 'comparison', 'case': case, 'scope': 'internal',
                       'baseline': {'arm': 'khan-baseline-8x8', 'transform': 'single'}, 'candidate': {'arm': 'khan-heuristic-exact', 'transform': 'single'},
                       'threshold': None})
        series.append({'id': f'khan-heuristic-vs-cublas-sgemm@{case}', 'kind': 'comparison', 'case': case, 'scope': 'external-library-dispatch',
                       'baseline': {'arm': 'cublas-sgemm', 'transform': 'single'}, 'candidate': {'arm': 'khan-heuristic-exact', 'transform': 'single'},
                       'threshold': EXTERNAL_THRESHOLD})
    base = {'arm': 'khan-heuristic-exact', 'transform': 'single'}
    series.append({'id': 'control-double', 'kind': 'double', 'case': CONTROL_CASE, 'scope': 'control', 'baseline': base,
                   'candidate': {'arm': 'khan-heuristic-exact', 'transform': 'double'}, 'threshold': None})
    series.append({'id': 'control-sensitivity', 'kind': 'sensitivity', 'case': CONTROL_CASE, 'scope': 'control', 'baseline': base,
                   'candidate': {'arm': 'khan-heuristic-exact', 'transform': 'delay', 'delay_fraction': 0.03}, 'threshold': None})
    return series


def validate_output(arm: str, case: str, row: dict, paths: dict, oracles: dict, out=None) -> dict:
    """Independent correctness of one process: exact arms bit-equal to the sequential f32 oracle,
    the library arm within the forward-error bound of the f64 reference."""
    expected = oracles['cases'][case]
    if ARMS[arm]['kind'] == 'khan':
        got = row['report']['outputSha256']
        return {'ok': got == expected['exact_f32_output_sha256'], 'check': 'bit-identical to the independent sequential-f32 oracle', 'output_sha256': got}
    import numpy as np
    a, b = operands(case, oracles['seed'])
    got = np.fromfile(out, dtype=np.float32).reshape(a.shape[0], a.shape[1], b.shape[2])
    ok, error = within_tolerance(got, f64_reference(a, b), a.shape[2])
    return {'ok': ok, 'check': 'within 64*k*2^-24 relative-to-max(|ref|,1) of the f64 reference', 'max_error': error, 'output_sha256': sha256_path(Path(out))}


def register(args) -> int:
    directory = Path(args.dir)
    paths = paths_of(directory)
    oracles = json.loads(paths['oracles'].read_text())
    env = arm_env(paths)
    arms_used = ('khan-baseline-8x8', 'khan-heuristic-exact', 'cublas-sgemm')
    correctness, pilots, decisions = {}, {}, {}
    for case in CASES:
        decide = run_process([str(paths['khan_bench']), 'decide', *case_args(case)], env)
        decisions[case] = decide.get('report')
        for arm in arms_used:
            out = paths['work'] / f'register-{arm}-{case}.out'
            command = arm_command(paths, arm, case, warmup=5, iterations=30, out=out)
            row = run_process(command, env)
            if row['returncode'] != 0:
                correctness[f'{arm}|{case}'] = {'ok': False, 'reason': row['stderr']}
                pilots[f'{arm}|{case}'] = {'status': 'failed'}
                continue
            check = validate_output(arm, case, row, paths, oracles, out)
            correctness[f'{arm}|{case}'] = check
            per_ns = row['report']['elapsedNs'] / row['report']['iterations']
            iterations = max(MIN_ITERATIONS, min(MAX_ITERATIONS, math.ceil(REGION_TARGET_NS / per_ns)))
            pilots[f'{arm}|{case}'] = {'status': 'calibrated' if check['ok'] else 'incorrect', 'pilot_ns_per_invocation': per_ns,
                                      'iterations': iterations, 'warmup': WARMUP,
                                      'schedule': row['report']['schedule'], 'cubin_sha256': row['report'].get('cubinSha256')}
            print(f'{arm:24s} {case:14s} ok={check["ok"]} pilot={per_ns/1000:.1f}us N={iterations}')
    heuristic_ns = pilots[f'khan-heuristic-exact|{CONTROL_CASE}'].get('pilot_ns_per_invocation')
    series = series_definitions()
    for entry in series:
        if entry['kind'] == 'sensitivity':
            entry['candidate']['delay_ns'] = int(heuristic_ns * entry['candidate']['delay_fraction'])
    cells = [(entry['case'], entry['id']) for entry in series]
    schedule = balanced_schedule(cells, args.repetitions, args.seed)
    binaries = {'gpu_sched_bench': sha256_path(paths['khan_bench']), 'gpu_sched_cublas': sha256_path(paths['cublas_bench'])}
    protocol = {
        'schema_version': SCHEMA_VERSION, 'kind': 'khan-gpu-sched-benchmark-protocol', 'tasks': ['P006-T02', 'P006-T03', 'P006-T04', 'P006-T05'],
        'registered_utc': datetime.now(timezone.utc).isoformat(timespec='seconds'),
        'statement': 'Registered before any timed repetition. Frozen: cases, arms, pairs, repetitions, schedule, region sizes, controls, quiet rule, variance ceiling and thresholds. No result changes them.',
        'repetitions': args.repetitions, 'schedule_seed': args.seed, 'schedule_algorithm': SCHEDULE_ALGORITHM,
        'cases': {case: {'shape_batch_m_k_n': list(shape)} for case, shape in CASES.items()},
        'arms': ARMS, 'series': series, 'schedule': schedule, 'pilots': pilots, 'correctness': correctness, 'heuristic_decisions': decisions,
        'quiet_rule': QUIET, 'cv_ceiling': CV_CEILING, 'threshold_registry_snapshot': {'file': 'khan/tools/benchmark_thresholds.json', 'sha256': sha256_path(KHAN / 'tools/benchmark_thresholds.json')},
        'bootstrap': {'resamples': 10_000, 'confidence': .95, 'method': 'benchmark.bootstrap_efficiency: paired percentile ratio of medians; no outlier removal'},
        'ratio_definition': 'baseline median per-invocation duration divided by candidate median; greater than 1 means the candidate arm is faster',
        'region': {'target_ns': REGION_TARGET_NS, 'min_iterations': MIN_ITERATIONS, 'max_iterations': MAX_ITERATIONS, 'warmup_invocations': WARMUP,
                   'timed': 'iterations back-to-back launches per process; compile, upload, load and output readback excluded'},
        'operand_data': {'seed': oracles['seed'], 'cases': oracles['cases'], 'generator': 'numpy default_rng uniform(-1, 1) as float32'},
        'binaries': binaries, 'host': host_facts(),
        'tools': {'llc': tool_version(['llc', '--version']), 'ptxas': tool_version(['ptxas', '--version']), 'g++': tool_version(['g++', '--version']),
                  'python': sys.version, 'numpy': tool_version([sys.executable, '-c', 'import numpy; print(numpy.__version__)'])},
        'limitations': list(LIMITATIONS),
    }
    data = canonical(protocol)
    write_new(directory / 'protocol.json', json.dumps(protocol, indent=2, sort_keys=True).encode() + b'\n')
    write_new(directory / 'protocol.sha256', sha256_bytes(data).encode() + b'\n')
    print('protocol sha256', sha256_bytes(data))
    return 0


def load_protocol(directory: Path, expected: str) -> dict:
    protocol = json.loads((directory / 'protocol.json').read_text())
    digest = sha256_bytes(canonical(protocol))
    if digest != expected or (directory / 'protocol.sha256').read_text().strip() != expected:
        raise SystemExit(f'protocol digest {digest} differs from the expected {expected}')
    return protocol


# ---------------------------------------------------------------- run

def extras_for(transform: dict) -> list[str]:
    if transform['transform'] == 'double':
        return ['double']
    if transform['transform'] == 'delay':
        return [f"delay-ns={transform['delay_ns']}"]
    return []


def run(args) -> int:
    directory = Path(args.dir)
    paths = paths_of(directory)
    protocol = load_protocol(directory, args.protocol_sha256)
    for name, digest in protocol['binaries'].items():
        if sha256_path(directory / name) != digest:
            raise SystemExit(f'{name} changed after registration')
    oracles = {'seed': protocol['operand_data']['seed'], 'cases': protocol['operand_data']['cases']}
    series = {entry['id']: entry for entry in protocol['series']}
    env = arm_env(paths)
    raw = directory / 'raw.jsonl'
    stream = open(raw, 'xb')
    deadline = time.monotonic() + args.max_seconds

    def emit(row):
        stream.write(canonical(row) + b'\n')
        stream.flush()

    emit({'kind': 'host', 'snapshot': host_snapshot(), 'protocol_sha256': args.protocol_sha256})
    for position, entry in enumerate(protocol['schedule']):
        if time.monotonic() > deadline:
            emit({'kind': 'budget', 'stopped_at_schedule_index': position, 'reason': 'collection budget exhausted'})
            break
        spec = series[entry['series']]
        case = spec['case']
        before = host_snapshot()
        processes = {}
        for role in entry['order']:
            side = spec[role]
            pilot = protocol['pilots'][f"{side['arm']}|{case}"]
            out = paths['work'] / f'{position}-{role}.out'
            command = arm_command(paths, side['arm'], case, warmup=pilot['warmup'], iterations=pilot['iterations'], extras=extras_for(side), out=out)
            row = run_process(command, env)
            record = {'kind': 'measurement', 'index': position, 'series': entry['series'], 'repetition': entry['repetition'], 'role': role,
                      'arm': side['arm'], 'transform': side['transform'], 'case': case, 'order': entry['order'], 'returncode': row['returncode']}
            if row['returncode'] != 0:
                record.update({'ok': False, 'failure': row['stderr']})
            else:
                report = row['report']
                check = validate_output(side['arm'], case, row, paths, oracles, out)
                work = report['iterations'] * (2 if report.get('double') else 1)
                record.update({'ok': check['ok'], 'check': check, 'elapsed_ns': report['elapsedNs'], 'iterations': report['iterations'],
                               'work_invocations': work, 'per_invocation_ps': report['elapsedNs'] * 1000 // work,
                               'delay_spent_ns': report.get('delaySpentNs', 0), 'schedule': report['schedule'], 'cubin_sha256': report.get('cubinSha256')})
            if out.exists():
                out.unlink()
            processes[role] = record
        after = host_snapshot()
        quiet = snapshot_quiet(before, protocol['quiet_rule']) and snapshot_quiet(after, protocol['quiet_rule'])
        for record in processes.values():
            record['quiet'] = quiet
            record['host_before'] = before
            record['host_after'] = after
            emit(record)
        if position % 20 == 0:
            print(f'{position + 1}/{len(protocol["schedule"])} quiet={quiet} load1={before["load1"]}', flush=True)
    stream.close()
    return 0


# ---------------------------------------------------------------- analyze

def read_rows(path: Path) -> list[dict]:
    return [json.loads(line) for line in path.read_text().splitlines() if line.strip()]


def analyze_series(spec: dict, protocol: dict, rows: dict) -> dict:
    reps = protocol['repetitions']
    result = {'id': spec['id'], 'kind': spec['kind'], 'case': spec['case'], 'scope': spec['scope'], 'baseline': spec['baseline'], 'candidate': spec['candidate']}
    reasons = []
    for role in ('baseline', 'candidate'):
        key = f"{spec[role]['arm']}|{spec['case']}"
        pilot = protocol['pilots'][key]
        if pilot['status'] != 'calibrated':
            reasons.append({'role': role, 'arm': spec[role]['arm'], 'class': pilot['status'], 'reason': protocol['correctness'].get(key, {})})
    if reasons:
        result.update({'state': 'unmeasured', 'support': reasons})
        return result
    base, cand, base_rows, cand_rows, failures, missing, quiet_flags = [], [], [], [], [], [], []
    for repetition in range(reps):
        pair = [rows.get((spec['id'], repetition, role)) for role in ('baseline', 'candidate')]
        if any(r is None for r in pair):
            missing.append(repetition)
            continue
        bad = [r for r in pair if not r['ok']]
        quiet_flags.append(all(r['quiet'] for r in pair))
        if bad:
            failures.extend({'repetition': repetition, 'role': r['role'], 'failure': r.get('failure') or r.get('check')} for r in bad)
            continue
        base.append(pair[0]['per_invocation_ps'])
        cand.append(pair[1]['per_invocation_ps'])
        base_rows.append(pair[0])
        cand_rows.append(pair[1])
    result['quiet_pairs'] = {'quiet': sum(quiet_flags), 'observed': len(quiet_flags), 'required_all': True}
    if failures:
        result.update({'state': 'failed', 'failures': failures, 'missing_repetitions': missing})
        return result
    if missing or len(base) != reps:
        result.update({'state': 'unmeasured', 'missing_repetitions': missing, 'reason': 'incomplete denominator (collection budget or interruption)'})
        return result
    seed = protocol['schedule_seed'] + sum(map(ord, spec['id']))
    ratio = benchmark.bootstrap_efficiency(base, cand, seed=seed)
    cvs = [benchmark.coefficient_of_variation(base), benchmark.coefficient_of_variation(cand)]
    ratio['unit'] = protocol['ratio_definition']
    result.update({'ratio': ratio, 'cv': cvs, 'cv_ceiling': protocol['cv_ceiling'],
                   'median_per_invocation_ns': {'baseline': statistics.median(base) / 1000, 'candidate': statistics.median(cand) / 1000},
                   'iterations': {'baseline': base_rows[0]['iterations'], 'candidate': cand_rows[0]['iterations']},
                   'raw_samples_sha256': sha256_bytes(canonical([[r['series'], r['repetition'], r['role'], r['iterations'], r['elapsed_ns']] for r in sorted(
                       base_rows + cand_rows, key=lambda r: (r['repetition'], r['role']))]))})
    if spec['kind'] in ('double', 'sensitivity'):
        regions = ([r['elapsed_ns'] for r in base_rows], [r['elapsed_ns'] for r in cand_rows])
        delays = [r['delay_spent_ns'] for r in cand_rows] if spec['kind'] == 'sensitivity' else None
        control = benchmark.control_result(regions[0], regions[1], kind=spec['kind'], seed=seed, cv_ceiling=protocol['cv_ceiling'], actual_delays=delays)
        control['scope'] = 'real whole-process control around the heuristic arm on the device; no timing-independence claim'
        result['control'] = control
    stable = max(cvs) <= protocol['cv_ceiling']
    all_quiet = all(quiet_flags)
    result['state_inputs'] = {'stable': stable, 'all_pairs_quiet': all_quiet}
    return result


def analyze(args) -> int:
    directory = Path(args.dir)
    protocol = load_protocol(directory, args.protocol_sha256)
    all_rows = read_rows(directory / 'raw.jsonl')
    rows = {(r['series'], r['repetition'], r['role']): r for r in all_rows if r['kind'] == 'measurement'}
    budget = [r for r in all_rows if r['kind'] == 'budget']
    results = {spec['id']: analyze_series(spec, protocol, rows) for spec in protocol['series']}
    controls = [r for r in results.values() if r['kind'] in ('double', 'sensitivity')]
    controls_valid = len(controls) == 2 and all(c.get('control', {}).get('state') == 'measured' for c in controls)
    pairs = [q for r in results.values() for q in [r.get('quiet_pairs')] if q]
    quiet_environment = bool(pairs) and all(q['quiet'] == q['observed'] for q in pairs)
    for result in results.values():
        if result['kind'] != 'comparison':
            result['state'] = result.get('control', {}).get('state', result.get('state', 'unmeasured'))
            continue
        if 'ratio' not in result:
            continue
        inputs = result['state_inputs']
        reasons = []
        if not quiet_environment or not inputs['all_pairs_quiet']:
            reasons.append('host or GPU not quiet during collection (registered load and idle-GPU rule)')
        if not inputs['stable']:
            reasons.append('variance ceiling exceeded')
        if not controls_valid:
            reasons.append('timing controls did not both pass')
        result['state'] = 'measured' if not reasons else 'unmeasured'
        result['reason'] = None if not reasons else '; '.join(reasons) + '; ratio retained as an observation, not admitted, no performance claim'
    for spec in protocol['series']:
        result = results[spec['id']]
        threshold = spec.get('threshold')
        if threshold and result.get('state') == 'measured':
            result['threshold'] = {**threshold, 'verdict': benchmark.threshold_verdict(result['ratio']['interval95'], threshold['ratio'])}
        elif threshold:
            result['threshold'] = {**threshold, 'verdict': 'unmeasured'}
    environment = {'quiet': quiet_environment, 'rule': protocol['quiet_rule'], 'controls_valid': controls_valid,
                   'host_snapshots': [r['snapshot'] for r in all_rows if r['kind'] == 'host']}
    report = {'schema_version': SCHEMA_VERSION, 'kind': 'khan-gpu-sched-benchmark-report', 'protocol_sha256': args.protocol_sha256,
              'raw_sha256': sha256_path(directory / 'raw.jsonl'), 'analyzed_utc': datetime.now(timezone.utc).isoformat(timespec='seconds'),
              'claim': 'none unless a series state is measured; a non-quiet environment never yields a performance claim',
              'environment': environment, 'series': results, 'budget_exhausted': budget, 'limitations': protocol['limitations']}
    write_new(directory / 'report.json', json.dumps(report, indent=2, sort_keys=True).encode() + b'\n')
    for result in results.values():
        ratio = result.get('ratio', {}).get('efficiency')
        print(f"{result['id']:48s} state={result['state']:11s}" + (f" observed ratio={ratio:.3f}" if ratio else '') +
              (f" threshold={result['threshold']['verdict']}" if result.get('threshold') else ''))
    print('environment quiet:', quiet_environment, 'controls valid:', controls_valid)
    return 0


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest='command', required=True)
    p = sub.add_parser('prepare')
    p.add_argument('--dir', required=True)
    p.add_argument('--khan-binary', required=True, help='release build of examples/gpu_sched_bench')
    p.add_argument('--data-seed', type=int, default=20261115)
    p.set_defaults(func=prepare)
    p = sub.add_parser('register')
    p.add_argument('--dir', required=True)
    p.add_argument('--repetitions', type=int, default=30)
    p.add_argument('--seed', type=int, default=2906)
    p.set_defaults(func=register)
    for name, func in (('run', run), ('analyze', analyze)):
        p = sub.add_parser(name)
        p.add_argument('--dir', required=True)
        p.add_argument('--protocol-sha256', required=True)
        if name == 'run':
            p.add_argument('--max-seconds', type=int, default=3300)
        p.set_defaults(func=func)
    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == '__main__':
    sys.exit(main())
