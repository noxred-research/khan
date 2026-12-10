#!/usr/bin/env python3
"""P012-T06 measured promotion harness: prepare, preregister, run and analyze.

Compares compiled Wasm, the CPU VM, compiled WGSL and the GPU VM (both dispatch forms) on the same
algorithms. The in-engine runner (khan/vm/web/promotion-runner.mjs) only emits raw rows; this tool owns
preregistration, the balanced randomized schedule, admission and statistics. It reuses benchmark.py's
schedule algorithm, paired bootstrap, variance gate and control rules so there is one protocol, not two.
Nothing here sets qualification or publication authorization.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import platform
import random
import shutil
import statistics
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import benchmark  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
KHAN = ROOT / 'khan'
CASES = KHAN / 'benchmarks/vm-promotion/cases'
WEB = KHAN / 'vm/web'
SCHEMA_VERSION = 1
SCHEDULE_ALGORITHM = benchmark.BALANCED_SCHEDULE_ALGORITHM
WORKLOADS = ('square-sum', 'gcd-sum', 'triangular-sum')
ARMS = ('compiled-wasm', 'cpu-vm', 'compiled-wgsl', 'gpu-vm-switch', 'gpu-vm-select')
CONTROL_WORKLOAD = 'gcd-sum'
WASM_EXPORT = 'khan_6d61696e'
ENVIRONMENTS = {
    'node': {'profile_id': 'node-24-host-native-v1', 'class': 'host-native', 'max_collection_seconds': 5400},
    'chrome': {'profile_id': 'chrome-headed-xvfb-webgpu-v1', 'class': 'browser-headed-xvfb', 'max_collection_seconds': 5400},
}
UNSUPPORTED_ATTEMPTS = (
    ('gcd-sum', 'gcd-sum-kernel-loop.kh'),
    ('gcd-sum', 'gcd-sum-kernel-remainder.kh'),
    ('triangular-sum', 'triangular-sum-kernel-loop.kh'),
)
LIMITATIONS = (
    'Wall-clock regions inside one engine process; no CPU affinity, governor, GPU clock or thermal control. CV is a stability gate, never a distribution test.',
    'Steady regions time the complete production-API invocation, including per-session admission for the CPU VM and per-invocation buffer allocation for both GPU modes; phase medians are descriptive, not a second verdict.',
    'The compiled-WGSL arm and the GPU-VM arms use separate GpuRuntime instances (the runtime admits one package family per device).',
    'Compiled Wasm is instantiated once and called; the CPU VM production API creates one Wasm instance per session, so its region includes module admission. Both scopes are stated, neither is a language-level speed claim.',
    'Problem sizes are small (n = 500..1000). Results say nothing about larger problems, other devices, other browsers or other drivers.',
    'The fixed workloads are not representative applications; a measured ratio is not a prediction for dynamic workloads.',
    'No outlier removal. A series whose variance ceiling or control gate fails is reported unmeasured, never as a win or a loss.',
)


# ---------------------------------------------------------------- generic helpers

def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_path(path: Path) -> str:
    return benchmark.sha256_file(path)


def canonical(value) -> bytes:
    return json.dumps(value, sort_keys=True, separators=(',', ':'), allow_nan=False).encode()


def run_checked(command, *, cwd=None, env=None, timeout=900) -> subprocess.CompletedProcess:
    return subprocess.run(command, cwd=cwd, env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=timeout, check=True)


def run_capture(command, *, timeout=60) -> dict:
    result = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, timeout=timeout, check=False)
    return {'command': [str(part) for part in command], 'returncode': result.returncode,
            'stdout': result.stdout.decode('utf8', 'replace'), 'stderr': result.stderr.decode('utf8', 'replace')}


def write_new(path: Path, data: bytes) -> None:
    with open(path, 'xb') as stream:
        stream.write(data)


def independent_oracle(workload: str, n: int) -> int:
    """Python-only expected values: no VM, Wasm backend or WGSL code is involved."""
    if workload == 'square-sum':
        return sum(i * i for i in range(1, n + 1))
    if workload == 'gcd-sum':
        return sum(math.gcd(i, 12345) for i in range(1, n + 1))
    if workload == 'triangular-sum':
        return sum(i * (i + 1) // 2 for i in range(1, n + 1))
    raise ValueError(f'unknown workload {workload}')


# ---------------------------------------------------------------- schedule and series

def balanced_schedule(cells, repetitions: int, seed: int) -> list[dict]:
    """benchmark.py's balanced-pair-shuffle-v2 over arbitrary (workload, series) cells."""
    if type(repetitions) is not int or not 30 <= repetitions <= 300 or type(seed) is not int or not cells:
        raise ValueError('30..300 repetitions, an integer seed and at least one cell are required')
    rng = random.Random(seed)
    schedule = []
    for workload, series_id in cells:
        directions = [0] * (repetitions // 2) + [1] * (repetitions // 2)
        if repetitions % 2:
            directions.append(rng.randrange(2))
        rng.shuffle(directions)
        for repetition, direction in enumerate(directions):
            schedule.append({'workload': workload, 'series': series_id, 'repetition': repetition,
                             'order': ['baseline', 'candidate'] if direction == 0 else ['candidate', 'baseline']})
    rng.shuffle(schedule)
    return schedule


def comparison_series() -> list[dict]:
    pairs = (('cpu-vm-vs-compiled-wasm', 'compiled-wasm', 'cpu-vm'),
             ('gpu-vm-switch-vs-compiled-wgsl', 'compiled-wgsl', 'gpu-vm-switch'),
             ('gpu-vm-select-vs-gpu-vm-switch', 'gpu-vm-switch', 'gpu-vm-select'),
             ('compiled-wgsl-vs-compiled-wasm', 'compiled-wasm', 'compiled-wgsl'),
             ('gpu-vm-switch-vs-compiled-wasm', 'compiled-wasm', 'gpu-vm-switch'),
             ('gpu-vm-switch-vs-cpu-vm', 'cpu-vm', 'gpu-vm-switch'))
    return [{'id': f'{name}@{workload}', 'kind': 'comparison', 'workload': workload,
             'baseline': {'arm': baseline, 'transform': 'single'}, 'candidate': {'arm': candidate, 'transform': 'single'}}
            for name, baseline, candidate in pairs for workload in WORKLOADS]


def control_series() -> list[dict]:
    base = {'arm': 'compiled-wasm', 'transform': 'single'}
    return [{'id': 'control-double', 'kind': 'double', 'workload': CONTROL_WORKLOAD, 'baseline': base,
             'candidate': {'arm': 'compiled-wasm', 'transform': 'double'}},
            {'id': 'control-sensitivity', 'kind': 'sensitivity', 'workload': CONTROL_WORKLOAD, 'baseline': base,
             'candidate': {'arm': 'compiled-wasm', 'transform': 'delay', 'delay_fraction': 0.03}}]


def startup_schedule(repetitions: int, seed: int) -> list[dict]:
    entries = [{'arm': arm, 'workload': workload, 'repetition': repetition}
               for arm in ARMS for workload in WORKLOADS for repetition in range(repetitions)]
    random.Random(seed).shuffle(entries)
    return entries


# ---------------------------------------------------------------- prepare

def tool_version(command) -> dict:
    result = run_capture(command)
    return {'command': result['command'], 'output': (result['stdout'] or result['stderr']).strip()[:2000], 'returncode': result['returncode']}


def host_facts() -> dict:
    cpu = next((line.split(':', 1)[1].strip() for line in Path('/proc/cpuinfo').read_text().splitlines() if line.startswith('model name')), 'unknown')
    gpu = run_capture(['nvidia-smi', '--query-gpu=name,driver_version,memory.used,memory.total,utilization.gpu,clocks.sm,temperature.gpu', '--format=csv'])
    return {'platform': platform.platform(), 'machine': platform.machine(), 'cpu_model': cpu, 'cpu_count': os.cpu_count(),
            'nvidia_smi': gpu['stdout'].strip() if gpu['returncode'] == 0 else f"unavailable: {gpu['stderr'].strip()[:200]}",
            'note': 'other processes may share the CPU and GPU; load is uncontrolled and recorded only as this snapshot'}


def prepare(args) -> int:
    artifacts = Path(args.artifacts).resolve()
    if artifacts.exists() and any(artifacts.iterdir()):
        raise SystemExit('artifact directory must be new or empty')
    artifacts.mkdir(parents=True, exist_ok=True)
    khan = Path(args.khan).resolve()
    env = dict(os.environ)
    commands = []

    def record(command, **kwargs):
        commands.append([str(part) for part in command])
        return run_checked(command, **kwargs)

    record(['cargo', 'run', '--locked', '--offline', '--manifest-path', str(KHAN / 'vm/Cargo.toml'), '--features', 'source',
            '--example', 'promotion_corpus', '--', str(artifacts)], env=env, timeout=1800)
    # CPU VM Wasm host: build_wasm.py's exact flags, with an explicit private target directory.
    wasm_target = Path(args.wasm_target_dir).resolve()
    record(['cargo', 'rustc', '--manifest-path', str(KHAN / 'vm/Cargo.toml'), '--locked', '--offline', '--release', '--lib',
            '--no-default-features', '--features', 'wasm-host', '--target', 'wasm32-unknown-unknown', '--target-dir', str(wasm_target),
            '--', '-C', 'panic=abort', '-C', 'link-arg=--max-memory=67108864', '-C', 'link-arg=--stack-first', '-C', 'link-arg=-zstack-size=1048576'],
           env=env, timeout=1800)
    host_module = (wasm_target / 'wasm32-unknown-unknown/release/khan_common_vm.wasm').read_bytes()
    (artifacts / 'common32-wasm-v1.wasm').write_bytes(host_module)
    (artifacts / 'common32-wasm-v1.json').write_text(json.dumps({'abi': 'common32-wasm-v1', 'artifact': 'common32-wasm-v1.wasm',
        'module_sha256': sha256_bytes(host_module), 'module_bytes': len(host_module)}, indent=2) + '\n')
    # Compiled Wasm: the same scalar sources the CPU VM images came from.
    modules = {}
    for workload in WORKLOADS:
        target = artifacts / f'compiled-{workload}.wasm'
        record([khan, 'build', CASES / f'{workload}-serial.kh', '--target', 'wasm32-web', '-o', target], env=env)
        modules[workload] = {'file': target.name, 'sha256': sha256_path(target), 'export': WASM_EXPORT,
                             'source': f'{workload}-serial.kh', 'source_sha256': sha256_path(CASES / f'{workload}-serial.kh'),
                             'package_manifest': json.loads((artifacts / f'compiled-{workload}.web.json').read_text())}
    (artifacts / 'compiled-wasm.json').write_text(json.dumps({'abi': 'scalar-wasm-0', 'modules': modules}, indent=2) + '\n')
    # Compiled WGSL: the kernel the GPU VM's kernel adapter also consumes, plus exact unsupported attempts.
    record([khan, 'build', CASES / 'square-sum-kernel.kh', '--target', 'webgpu-wgsl', '--workgroup-size', '64', '-o', artifacts / 'square-sum-kernel.wgsl'], env=env)
    receipt = json.loads((artifacts / 'square-sum-kernel.gpu.json').read_text())
    attempts = []
    for workload, name in UNSUPPORTED_ATTEMPTS:
        outcome = run_capture([khan, 'build', CASES / 'unsupported' / name, '--target', 'webgpu-wgsl', '-o', artifacts / f'{name}.wgsl'])
        if outcome['returncode'] == 0:
            raise SystemExit(f'{name} unexpectedly compiled; the unsupported record would be false')
        for key in ('stdout', 'stderr'):
            outcome[key] = outcome[key].replace(str(ROOT) + '/', '')
        outcome['command'] = [part.replace(str(ROOT) + '/', '') for part in outcome['command']]
        attempts.append({'workload': workload, 'source': name, 'source_sha256': sha256_path(CASES / 'unsupported' / name), **outcome})
    unsupported = {}
    for entry in attempts:
        unsupported.setdefault(entry['workload'], []).append(f"{entry['source']}: {entry['stderr'].strip().splitlines()[-1].split(': ', 1)[-1]}")
    (artifacts / 'compiled-wgsl.json').write_text(json.dumps({
        'abi': 'elementwise-wgsl-0', 'wgsl': 'square-sum-kernel.wgsl', 'reflection': 'square-sum-kernel.reflect.json',
        'wgsl_sha256': receipt['wgsl']['sha256'], 'reflection_sha256': receipt['reflection']['sha256'],
        'source_sha256': sha256_path(CASES / 'square-sum-kernel.kh'),
        'unsupported': {w: '; '.join(v) for w, v in unsupported.items()}, 'unsupported_attempts': attempts}, indent=2) + '\n')
    schema = json.loads((KHAN / 'vm/schema/instructions.json').read_text())
    ops = schema['instructions']
    (artifacts / 'opcode-support.json').write_text(json.dumps({
        'schema_sha256': sha256_path(KHAN / 'vm/schema/instructions.json'), 'opcodes': len(ops),
        'gpu_illegal': [o['name'] for o in ops if not o['gpu_legal']],
        'not_implemented': [o['name'] for o in ops if not o['implemented']],
        'forbidden_flow': [o['name'] for o in ops if o['flow'] == 'forbidden']}, indent=2) + '\n')
    git = {'head': run_capture(['git', '-C', ROOT, 'rev-parse', 'HEAD'])['stdout'].strip(),
           'status': run_capture(['git', '-C', ROOT, 'status', '--short', '--', 'khan'])['stdout'].splitlines()}
    (artifacts / 'build-identity.json').write_text(json.dumps({
        'commands': commands, 'khan_cli': {'path': str(khan), 'sha256': sha256_path(khan)}, 'git': git,
        'rustc': tool_version(['rustc', '--version', '--verbose']), 'cargo': tool_version(['cargo', '--version']),
        'python': sys.version, 'platform': platform.platform()}, indent=2) + '\n')
    print(json.dumps({'artifacts': str(artifacts), 'files': len(list(artifacts.iterdir()))}))
    return 0


# ---------------------------------------------------------------- preregistration

def artifact_digests(artifacts: Path) -> dict:
    return {path.name: sha256_path(path) for path in sorted(artifacts.iterdir()) if path.is_file()}


SERIES_SCOPES = ('all', 'controls')


def scoped_series(scope: str) -> list[dict]:
    """`all` is the promotion protocol; `controls` registers only the two timing-harness controls (calibration of the harness, no comparison)."""
    if scope not in SERIES_SCOPES:
        raise ValueError(f'unknown series scope {scope!r}')
    return control_series() if scope == 'controls' else comparison_series() + control_series()


def build_environment(name: str, repetitions: int, seed: int, parameters: dict, series: list[dict] | None = None) -> dict:
    series = comparison_series() + control_series() if series is None else series
    schedule = balanced_schedule([(s['workload'], s['id']) for s in series], repetitions, seed)
    return {**ENVIRONMENTS[name], 'schedule_seed': seed, 'series': series, 'schedule': schedule,
            'startup': {'repetitions': repetitions, 'seed': seed + 1, 'schedule': startup_schedule(repetitions, seed + 1)},
            **parameters, 'max_collection_seconds': ENVIRONMENTS[name]['max_collection_seconds']}


def register(args) -> int:
    artifacts = Path(args.artifacts).resolve()
    corpus = json.loads((artifacts / 'promotion-corpus.json').read_text())
    for workload in corpus['workloads']:
        if workload['expected'] != independent_oracle(workload['id'], workload['n']):
            raise SystemExit(f"independent Python oracle disagrees with corpus for {workload['id']}")
    parameters = {'warmups': 1, 'cv_ceiling': args.cv_ceiling, 'minimum_timer_multiples': 100, 'minimum_region_floor_ns': args.region_floor_ms * 1_000_000,
                  'pilots_per_batch': 3, 'maximum_batch': args.maximum_batch, 'region_timeout_seconds': 120, 'repetitions': args.repetitions}
    harness = {name: {'path': str(path.relative_to(ROOT)), 'sha256': sha256_path(path)} for name, path in {
        'python': Path(__file__).resolve(), 'benchmark_py': KHAN / 'tools/benchmark.py', 'runner': WEB / 'promotion-runner.mjs',
        'node_entry': WEB / 'promotion-node.mjs', 'chrome_driver': WEB / 'promotion-chrome.mjs', 'page': WEB / 'promotion-browser.html',
        'corpus_generator': KHAN / 'vm/examples/promotion_corpus.rs', 'loader': WEB / 'loader.mjs', 'gpu_host': WEB / 'gpu-host.mjs',
        'gpu_runtime': KHAN / 'web/runtime.mjs'}.items()}
    protocol = {
        'kind': 'khan-vm-promotion-preregistration', 'schema_version': SCHEMA_VERSION, 'schedule_algorithm': SCHEDULE_ALGORITHM,
        'created_at_utc': datetime.now(timezone.utc).isoformat(), 'protocol_status': 'proposed-local-experiment',
        'qualification': False, 'publication_authorized': False, 'task': 'P012-T06',
        'acceptance': ['K030-AC04', 'K029-AC02', 'K029-AC04'],
        'measurement_scope': 'steady and startup wall-clock regions of complete algorithm invocations through each production API, per environment profile',
        'corpus': {'sha256': sha256_path(artifacts / 'promotion-corpus.json'), 'workloads': corpus['workloads']},
        'artifacts': artifact_digests(artifacts), 'harness': harness,
        'host': host_facts(),
        'tools': {'node': tool_version([args.node, '--version']), 'chrome': tool_version([args.chrome, '--version']),
                  'python': sys.version.split()[0]},
        'bootstrap': {'resamples': 10_000, 'confidence': .95, 'method': 'benchmark.bootstrap_efficiency: paired percentile ratio of medians; no outlier removal'},
        'controls': {'double': 'compiled-wasm executed twice per production invocation; needs CI lower bound > 1 and observed median factor >= 1.5',
                     'sensitivity': 'measured busy-wait of 3% of the baseline pilot region; actual fraction must be 2.7%..3.3% and CI lower bound > 1',
                     'invalidates_environment': True},
        'thresholds': 'none registered for VM promotion: ratios and intervals are reported without a pass line; the go/defer decision cites them with their gates',
        'series_scope': args.series_scope,
        'environments': {name: build_environment(name, args.repetitions, args.seed + index, parameters, scoped_series(args.series_scope)) for index, name in enumerate(ENVIRONMENTS)},
        'denominator': {'series_per_environment': len(scoped_series(args.series_scope)), 'repetitions': args.repetitions,
                        'pair_blocks_per_environment': len(scoped_series(args.series_scope)) * args.repetitions,
                        'startup_samples_per_environment': len(ARMS) * len(WORKLOADS) * args.repetitions},
        'preregistration_notes': list(args.note),
        'limitations': list(LIMITATIONS),
    }
    data = json.dumps(protocol, indent=1, sort_keys=True).encode() + b'\n'
    write_new(Path(args.output), data)
    print(sha256_bytes(data))
    return 0


def load_protocol(path: Path, expected_sha256: str) -> dict:
    data = benchmark.read_regular_bytes(path, 64 * 1024 * 1024)
    if sha256_bytes(data) != expected_sha256:
        raise ValueError('protocol digest differs from the recorded preregistration')
    protocol = json.loads(data)
    validate_protocol(protocol)
    return protocol


def validate_protocol(protocol: dict) -> None:
    if protocol.get('kind') != 'khan-vm-promotion-preregistration' or protocol.get('schema_version') != SCHEMA_VERSION:
        raise ValueError('unknown protocol schema')
    if protocol.get('schedule_algorithm') != SCHEDULE_ALGORITHM or protocol.get('qualification') is not False or protocol.get('publication_authorized') is not False:
        raise ValueError('protocol identity or authorization fields changed')
    for name, environment in protocol['environments'].items():
        expected = balanced_schedule([(s['workload'], s['id']) for s in environment['series']], environment['repetitions'], environment['schedule_seed'])
        if expected != environment['schedule']:
            raise ValueError(f'{name}: schedule differs from its registered seed and algorithm')
        if environment['startup']['schedule'] != startup_schedule(environment['startup']['repetitions'], environment['startup']['seed']):
            raise ValueError(f'{name}: startup schedule changed')
        counts = {}
        for entry in environment['schedule']:
            counts.setdefault(entry['series'], {'baseline-first': 0, 'candidate-first': 0})
            counts[entry['series']]['baseline-first' if entry['order'][0] == 'baseline' else 'candidate-first'] += 1
        for series_id, count in counts.items():
            if abs(count['baseline-first'] - count['candidate-first']) > environment['repetitions'] % 2:
                raise ValueError(f'{name}/{series_id}: AB/BA counts are unbalanced')


# ---------------------------------------------------------------- run

SOURCE_REPINS = KHAN / 'benchmarks/vm-promotion/receipts-2026-11-14/source-repins.json'


def documented_repins(path: Path = SOURCE_REPINS) -> dict:
    """Layout-only source re-pins keyed by (path, preregistered digest); nothing else may differ from the preregistration."""
    if not path.is_file():
        return {}
    document = json.loads(path.read_text())
    if document.get('kind') != 'khan-vm-promotion-source-repins' or document.get('schema_version') != 1:
        raise ValueError('unknown source re-pin document')
    return {(item['path'], item['preregistered_sha256']): item['current_sha256'] for item in document['repins']}


def verify_inputs(protocol: dict, artifacts: Path, repins_path: Path = SOURCE_REPINS) -> None:
    if artifact_digests(artifacts) != protocol['artifacts']:
        raise ValueError('artifact directory differs from the preregistration')
    repins = documented_repins(repins_path)
    for name, entry in protocol['harness'].items():
        current = sha256_path(ROOT / entry['path'])
        if current != entry['sha256'] and repins.get((entry['path'], entry['sha256'])) != current:
            raise ValueError(f'harness file {name} changed after preregistration')


def run(args) -> int:
    protocol = load_protocol(Path(args.protocol), args.protocol_sha256)
    artifacts = Path(args.artifacts).resolve()
    verify_inputs(protocol, artifacts)
    out = Path(args.out_dir); out.mkdir(parents=True, exist_ok=True)
    node = args.node
    outcomes = {}
    if 'node' in args.environments:
        outcomes['node'] = run_capture([node, WEB / 'promotion-node.mjs', artifacts, args.protocol, out / 'raw-node.jsonl'], timeout=7200)
    if 'chrome' in args.environments:
        command = [node, WEB / 'promotion-chrome.mjs', artifacts, args.protocol, out / 'raw-chrome.jsonl', args.chrome]
        if not os.environ.get('DISPLAY'):
            command = ['xvfb-run', '-a', '--server-args=-screen 0 1280x1024x24', *command]
        outcomes['chrome'] = run_capture(command, timeout=10800)
    print(json.dumps({k: {'returncode': v['returncode'], 'stdout': v['stdout'][-400:], 'stderr': v['stderr'][-1200:]} for k, v in outcomes.items()}, indent=1))
    return 0 if all(v['returncode'] == 0 for v in outcomes.values()) else 1


# ---------------------------------------------------------------- analysis

def read_rows(path: Path) -> list[dict]:
    rows = []
    for expected, line in enumerate(benchmark.read_regular_bytes(path, benchmark_limit()).decode().splitlines()):
        row = json.loads(line)
        if row.get('sequence') != expected:
            raise ValueError(f'{path.name}: row sequence is not contiguous at {expected}')
        rows.append(row)
    return rows


def benchmark_limit() -> int:
    return 64 * 1024 * 1024


def per_invocation_ps(row: dict) -> int:
    return row['elapsed_ns'] * 1000 // row['batch']


def median_or_none(values):
    return statistics.median(values) if values else None


def distribution_ns(rows: list[dict]) -> dict:
    values = sorted(r['elapsed_ns'] / r['batch'] for r in rows)
    return {'min': values[0], 'median': statistics.median(values), 'p95_nearest_rank': values[math.ceil(.95 * len(values)) - 1], 'max': values[-1],
            'note': 'per-invocation nanoseconds over admitted regions; no outlier removal'}


def summarize_phases(rows: list[dict]) -> dict:
    keys = sorted({key for row in rows for key in row['phases']})
    return {key: median_or_none([row['phases'][key] / row['batch'] for row in rows if key in row['phases']]) for key in keys}


def summarize_work(rows: list[dict], n: int) -> dict:
    totals = {}
    for row in rows:
        for key, value in row['work'].items():
            totals[key] = totals.get(key, 0) + value
    requested = sum(row['batch'] * (2 if row['transform'] == 'double' else 1) * n for row in rows)
    return {'numerator_kind': 'algorithm elements completed (outer iterations or lanes) over admitted regions', 'requested_elements': requested,
            'completed_elements': totals.get('elements', 0), 'completed_equals_requested': totals.get('elements', 0) == requested,
            'vm_instructions_executed': totals.get('vm_instructions'), 'vm_padding_slots': totals.get('vm_padding'),
            'duration_unit': 'ns', 'timed_region': 'complete invocation(s) through the production API incl. admission/allocation/dispatch/readback/host reduction'}


def analyze_environment(name: str, protocol: dict, rows: list[dict]) -> dict:
    environment = protocol['environments'][name]
    workloads = {w['id']: w for w in protocol['corpus']['workloads']}
    probe = next((r for r in rows if r['kind'] == 'probe'), None)
    browser = next((r for r in rows if r['kind'] == 'browser'), None)
    bindings = {(r['arm'], r['workload']): r for r in rows if r['kind'] == 'binding'}
    pilots = {(r['arm'], r['workload']): r for r in rows if r['kind'] == 'pilot'}
    measurements = {}
    for row in rows:
        if row['kind'] == 'measurement':
            measurements[(row['series'], row['repetition'], row['role'])] = row
    budget_rows = [r for r in rows if r['kind'] == 'budget']
    results = {}
    for series in environment['series']:
        workload = series['workload']; n = workloads[workload]['n']
        result = {'id': series['id'], 'workload': workload, 'baseline': series['baseline'], 'candidate': series['candidate'], 'kind': series['kind']}
        reasons = []
        for role in ('baseline', 'candidate'):
            key = (series[role]['arm'], workload)
            binding = bindings.get(key)
            if binding is None or not binding['supported']:
                reasons.append({'role': role, 'arm': key[0], 'class': 'unsupported', 'reason': (binding or {}).get('reason', 'arm never bound')})
            elif pilots.get(key, {}).get('status') != 'calibrated':
                reasons.append({'role': role, 'arm': key[0], 'class': 'uncalibrated', 'reason': f"pilot status {pilots.get(key, {}).get('status')}"})
        if reasons:
            result.update({'state': 'unmeasured', 'support': reasons})
            results[series['id']] = result; continue
        repetitions = environment['repetitions']
        base, cand, failures, missing = [], [], [], []
        base_rows, cand_rows = [], []
        for repetition in range(repetitions):
            pair = [measurements.get((series['id'], repetition, role)) for role in ('baseline', 'candidate')]
            if any(r is None for r in pair):
                missing.append(repetition); continue
            bad = [r for r in pair if not r['ok']]
            if bad:
                failures.extend({'repetition': repetition, 'role': r['role'], 'failure': r['failure']} for r in bad); continue
            base.append(per_invocation_ps(pair[0])); cand.append(per_invocation_ps(pair[1])); base_rows.append(pair[0]); cand_rows.append(pair[1])
        result['batch'] = {'baseline': pilots[(series['baseline']['arm'], workload)]['batch'], 'candidate': pilots[(series['candidate']['arm'], workload)]['batch']}
        if failures:
            result.update({'state': 'failed', 'failures': failures, 'missing_repetitions': missing})
        elif missing or len(base) != repetitions:
            result.update({'state': 'unmeasured', 'missing_repetitions': missing, 'reason': 'incomplete denominator (collection budget or run interruption)'})
        else:
            try:
                seed = environment['schedule_seed'] + sum(map(ord, series['id']))
                ratio = benchmark.bootstrap_efficiency(base, cand, seed=seed)
                cvs = [benchmark.coefficient_of_variation(base), benchmark.coefficient_of_variation(cand)]
            except ValueError as error:
                result.update({'state': 'failed', 'reason': str(error)}); results[series['id']] = result; continue
            raw_digest = sha256_bytes(canonical([[r['series'], r['repetition'], r['role'], r['batch'], r['elapsed_ns']] for r in sorted(
                base_rows + cand_rows, key=lambda r: (r['repetition'], r['role']))]))
            result['raw_samples_sha256'] = raw_digest
            ratio['unit'] = 'ratio of median per-invocation durations (baseline/candidate); >1 means the candidate arm is faster'
            stable = max(cvs) <= environment['cv_ceiling']
            result.update({'state': 'measured' if stable else 'unmeasured', 'ratio': ratio, 'cv': cvs, 'cv_ceiling': environment['cv_ceiling'],
                           'reason': None if stable else 'variance ceiling exceeded; ratio retained for audit, not admitted',
                           'distribution_per_invocation_ns': {'baseline': distribution_ns(base_rows), 'candidate': distribution_ns(cand_rows)},
                           'median_per_invocation_ns': {'baseline': statistics.median(base) / 1000, 'candidate': statistics.median(cand) / 1000},
                           'phase_median_ns_per_invocation': {'baseline': summarize_phases(base_rows), 'candidate': summarize_phases(cand_rows)},
                           'completed_work': {'baseline': summarize_work(base_rows, n), 'candidate': summarize_work(cand_rows, n)}})
            if series['kind'] in ('double', 'sensitivity'):
                delays = [r['injected_delay_ns'] for r in cand_rows] if series['kind'] == 'sensitivity' else None
                if delays:
                    # control_result derives the delay fraction from per-region medians; use the region medians it expects.
                    base_region = [r['elapsed_ns'] for r in base_rows]; cand_region = [r['elapsed_ns'] for r in cand_rows]
                    control = benchmark.control_result(base_region, cand_region, kind='sensitivity', seed=seed, cv_ceiling=environment['cv_ceiling'], actual_delays=delays)
                else:
                    base_region = [r['elapsed_ns'] for r in base_rows]; cand_region = [r['elapsed_ns'] for r in cand_rows]
                    control = benchmark.control_result(base_region, cand_region, kind='double', seed=seed, cv_ceiling=environment['cv_ceiling'])
                control['scope'] = 'in-engine timing-harness control around the compiled-Wasm production call; no device or timing-independence claim'
                result['control'] = control
                result['state'] = control['state']
        results[series['id']] = result
    controls = [r for r in results.values() if r['kind'] in ('double', 'sensitivity')]
    controls_valid = len(controls) == 2 and all(c['state'] == 'measured' for c in controls)
    admitted = {}
    for series_id, result in results.items():
        if result['kind'] != 'comparison':
            continue
        raw_state = result['state']
        result['state_before_controls'] = raw_state
        if raw_state == 'measured' and not controls_valid:
            result['state'] = 'unmeasured'
            result['reason'] = 'environment timing controls did not both pass; ratio retained for audit, not admitted'
        admitted[series_id] = result['state']
    startup = analyze_startup(environment, rows)
    support = {f'{arm}|{workload}': {'supported': b['supported'], **({'reason': b['reason']} if not b['supported'] else {})} for (arm, workload), b in sorted(bindings.items())}
    return {'environment': name, 'profile_id': environment['profile_id'], 'probe': probe, 'browser': browser, 'controls_valid': controls_valid,
            'support_matrix': support, 'pilots': {f'{a}|{w}': {k: v for k, v in p.items() if k != 'attempts'} for (a, w), p in sorted(pilots.items())},
            'series': results, 'startup': startup, 'budget_exhausted': budget_rows, 'page_errors': [r for r in rows if r['kind'] == 'page-error'],
            'comparison_states': admitted}


def scorecard(environments: dict) -> list[dict]:
    """K029-AC04 shape: one measurement state per workload/run plus an independent support/maturity field."""
    rows = []
    for name, environment in environments.items():
        for series_id, series in environment['series'].items():
            if series['kind'] != 'comparison':
                continue
            rows.append({'environment': environment['profile_id'], 'workload': series['workload'], 'comparison': series_id.split('@')[0],
                         'state': series['state'], 'support_maturity': 'experimental', 'raw_samples_sha256': series.get('raw_samples_sha256')})
    return rows


def lint_scorecard(rows: list[dict]) -> None:
    for row in rows:
        if row['state'] not in ('measured', 'unmeasured', 'failed'):
            raise ValueError(f"unknown measurement state {row['state']!r}")
        if row['state'] == 'measured' and not row.get('raw_samples_sha256'):
            raise ValueError(f"measured row {row['environment']}/{row['comparison']}/{row['workload']} lacks a raw-sample digest")


def analyze_startup(environment: dict, rows: list[dict]) -> dict:
    groups = {}
    for row in (r for r in rows if r['kind'] == 'startup'):
        groups.setdefault(f"{row['arm']}|{row['workload']}", []).append(row)
    summary = {}
    for key, group in sorted(groups.items()):
        ok = [r for r in group if r.get('ok')]
        entry = {'samples_requested': environment['startup']['repetitions'], 'samples_ok': len(ok),
                 'failures': sorted({r['failure'] for r in group if not r.get('ok')})}
        if len(ok) == environment['startup']['repetitions']:
            for field in ('bind_ns', 'first_invoke_ns', 'total_ns'):
                values = sorted(r[field] for r in ok)
                entry[field] = {'median': statistics.median(values), 'p95_nearest_rank': values[math.ceil(.95 * len(values)) - 1], 'min': values[0], 'max': values[-1]}
            entry['state'] = 'measured'
            entry['scope'] = 'engine construction + pipeline/instance creation + first invocation inside an already running page/process; not a cold page load'
        else:
            entry['state'] = 'unmeasured' if all(f.startswith('unsupported') or 'unsupported' in f for f in entry['failures']) and entry['failures'] else 'failed'
        summary[key] = entry
    return summary


def analyze(args) -> int:
    protocol = load_protocol(Path(args.protocol), args.protocol_sha256)
    report = {'kind': 'khan-vm-promotion-report', 'schema_version': SCHEMA_VERSION, 'task': 'P012-T06', 'protocol_sha256': args.protocol_sha256,
              'qualification': False, 'publication_authorized': False, 'environments': {}, 'raw': {}}
    for spec in args.raw:
        name, path = spec.split('=', 1)
        rows = read_rows(Path(path))
        report['raw'][name] = {'file': Path(path).name, 'sha256': sha256_path(Path(path)), 'rows': len(rows)}
        report['environments'][name] = analyze_environment(name, protocol, rows)
    report['scorecard'] = scorecard(report['environments'])
    lint_scorecard(report['scorecard'])
    data = json.dumps(report, indent=1, sort_keys=True).encode() + b'\n'
    write_new(Path(args.output), data)
    summary = {name: {sid: r['state'] for sid, r in env['series'].items()} for name, env in report['environments'].items()}
    print(json.dumps(summary, indent=1))
    return 0


# ---------------------------------------------------------------- cli

def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='command', required=True)
    p = sub.add_parser('prepare'); p.add_argument('--artifacts', required=True); p.add_argument('--khan', required=True); p.add_argument('--wasm-target-dir', required=True)
    p = sub.add_parser('register'); p.add_argument('--artifacts', required=True); p.add_argument('--output', required=True)
    p.add_argument('--seed', type=int, required=True); p.add_argument('--repetitions', type=int, default=30); p.add_argument('--cv-ceiling', type=float, default=.2)
    p.add_argument('--region-floor-ms', type=int, default=100); p.add_argument('--series-scope', choices=SERIES_SCOPES, default='all'); p.add_argument('--maximum-batch', type=int, default=1 << 20); p.add_argument('--note', action='append', default=[]); p.add_argument('--node', required=True); p.add_argument('--chrome', required=True)
    p = sub.add_parser('run'); p.add_argument('--protocol', required=True); p.add_argument('--protocol-sha256', required=True); p.add_argument('--artifacts', required=True)
    p.add_argument('--out-dir', required=True); p.add_argument('--node', required=True); p.add_argument('--chrome', required=True)
    p.add_argument('--environments', nargs='+', default=['node', 'chrome'], choices=['node', 'chrome'])
    p = sub.add_parser('analyze'); p.add_argument('--protocol', required=True); p.add_argument('--protocol-sha256', required=True)
    p.add_argument('--raw', nargs='+', required=True, metavar='ENV=FILE'); p.add_argument('--output', required=True)
    args = parser.parse_args(argv)
    return {'prepare': prepare, 'register': register, 'run': run, 'analyze': analyze}[args.command](args)


if __name__ == '__main__':
    raise SystemExit(main())
