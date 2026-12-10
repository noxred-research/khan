#!/usr/bin/env python3
"""P013-T04 fair CPU and GPU web benchmarks: prepare, preregister, run and analyze.

CPU: Khan compiled Wasm versus Rust/Wasm (wrapping and overflow-checked), Emscripten C and AssemblyScript on the
same three algorithms, all instantiated through the plain WebAssembly API in Node and headed Chrome.
GPU: Khan-compiled WGSL versus hand-written WGSL through one identical raw WebGPU harness, plus the production
GpuRuntime, on the same adapter in headed Chrome.

The in-engine runner (khan/benchmarks/web/runner.mjs) only emits raw rows. This tool owns preregistration, the
balanced randomized schedule (vm_promotion.balanced_schedule == benchmark.py's balanced-pair-shuffle-v2), admission
and statistics (benchmark.py's paired bootstrap, variance gate and controls). Nothing here sets qualification or
publication authorization.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import platform
import shutil
import statistics
import struct
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import benchmark  # noqa: E402
import vm_promotion as vp  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
KHAN = ROOT / 'khan'
BENCH = KHAN / 'benchmarks/web'
CASES = BENCH / 'cases'
SCHEMA_VERSION = 1
SCHEDULE_ALGORITHM = vp.SCHEDULE_ALGORITHM

CPU_WORKLOADS = {'square-sum': 1000, 'gcd-sum': 1000, 'collatz-sum': 1000}
CPU_ARMS = ('khan', 'khan-wasm-opt', 'rust-wrapping', 'rust-checked', 'c-emscripten', 'assemblyscript')
CPU_RIVALS = tuple(arm for arm in CPU_ARMS if arm != 'khan')
GPU_KERNELS = {
    'vector-add-f32': {'element_type': 'f32', 'data_buffers': ['a', 'b', 'c'], 'output_index': 2, 'scalar': None, 'khan_source': 'vector-add-f32.kh', 'hand_source': 'vector-add-f32.wgsl'},
    'vector-add-u32': {'element_type': 'u32', 'data_buffers': ['a', 'b', 'c'], 'output_index': 2, 'scalar': None, 'khan_source': 'vector-add-u32.kh', 'hand_source': 'vector-add-u32.wgsl'},
    'saxpy-relu-f32': {'element_type': 'f32', 'data_buffers': ['x', 'y'], 'output_index': 1, 'scalar': 3.0, 'khan_source': 'saxpy-relu-f32.kh', 'hand_source': 'saxpy-relu-f32.wgsl'},
}
GPU_SIZES = (65536, 4194240)   # 4,194,240 = 65,535 workgroups of 64: the device dispatch ceiling and Khan's target ceiling
GPU_ARMS = ('hand-raw', 'khan-raw', 'khan-runtime')
CONTROL_CPU_WORKLOAD = 'gcd-sum'
CONTROL_GPU_WORKLOAD = 'vector-add-f32@65536'
EMSDK_ROOT = Path(os.environ.get('KHAN_TOOLCHAINS_DIR', '/opt/khan-toolchains')) / 'web-bench'
EMSDK_TAG, EMSDK_COMMIT = '7.0.4', '99d0465494c73df3359db63d2205aefadf8eccfd'
EMSDK_URL = f'https://github.com/emscripten-core/emsdk/archive/refs/tags/{EMSDK_TAG}.tar.gz'
AS_VERSION = '0.28.21'
ENVIRONMENTS = {
    'node': {'profile_id': 'node-26-host-native-cpu-v1', 'class': 'host-native', 'max_collection_seconds': 5400},
    'chrome': {'profile_id': 'chrome-headed-xvfb-webgpu-cpu-gpu-v1', 'class': 'browser-headed-xvfb', 'max_collection_seconds': 7200},
}
LIMITATIONS = (
    'Wall-clock regions inside one engine process on a shared, loaded host; no CPU affinity, governor or GPU-clock control. CV is a stability gate, never a distribution test.',
    'CPU workloads are three scalar i32 algorithms at n = 1000; no buffer-backed CPU workload is measured, so CPU copy cost is none by construction (scalar arguments and results) and larger-memory behaviour is not covered.',
    'All CPU modules run in V8 (Node and Chrome); no other engine. Compilers differ in feature choices, runtimes and optimization pipelines; ratios compare toolchain outputs, not languages.',
    'The CPU loops may be transformed by optimizers; a preregistered n/2-versus-n scaling probe records whether each arm\'s time scales with the requested work. It is informational, not a gate.',
    'GPU: one adapter, one driver, one browser build, sizes 65,536 and 4,194,240, elementwise kernels only. The raw arms share one WebGPU device; the production GpuRuntime owns another device on the same adapter.',
    'GPU phase timings are host wall-clock around awaited queue completion; device-side kernel time (timestamp queries) is not used, so dispatch includes submit and completion latency.',
    'No browser process-memory instrumentation is available: GPU requested allocation bytes, Wasm linear-memory bytes and JS heap bytes are separate domains and none substitutes for another. Process and GPU-driver memory are unmeasured.',
    'Controls: the 2x control gates comparisons of its domain; the 3% sensitivity control is recorded and permits "no measurable difference" statements only when it passes (K029-AC08). Neither is a threshold on performance.',
)


# ---------------------------------------------------------------- oracles (independent of every measured arm)
def cpu_oracle(workload: str, n: int) -> int:
    if workload == 'square-sum':
        return sum(i * i for i in range(1, n + 1))
    if workload == 'gcd-sum':
        return sum(math.gcd(i, 12345) for i in range(1, n + 1))
    if workload == 'collatz-sum':
        total = 0
        for start in range(1, n + 1):
            v = start
            while v != 1:
                v = v // 2 if v % 2 == 0 else 3 * v + 1
                total += 1
        return total
    raise ValueError(workload)


def f32_bits(values) -> list[int]:
    packed = struct.pack(f'<{len(values)}f', *values)
    return list(struct.unpack(f'<{len(values)}I', packed))


def gpu_output_words(kernel: str, n: int) -> list[int]:
    """Mirrors runner.mjs makeInputs; expected output bit patterns computed with Python integers."""
    if kernel == 'vector-add-f32':
        return f32_bits([float((i % 1021) + ((i * 7) % 509)) for i in range(n)])
    if kernel == 'vector-add-u32':
        return [((i * 2654435761) % 2 ** 32 + (4294967295 - i)) % 2 ** 32 for i in range(n)]
    if kernel == 'saxpy-relu-f32':
        return f32_bits([float(max(3 * (i % 1021) + ((i % 613) - 300), 0)) for i in range(n)])
    raise ValueError(kernel)


def checksum_words(words: list[int]) -> str:
    s = w = 0
    for i, bits in enumerate(words):
        s = (s + bits) & 0xffffffff
        w = (w + bits * (i + 1)) & 0xffffffff
    return f'{s}:{w}'


def workload_ids() -> list[str]:
    return list(CPU_WORKLOADS) + [f'{k}@{n}' for k in GPU_KERNELS for n in GPU_SIZES]


def build_oracle() -> dict:
    workloads = {}
    for workload, n in CPU_WORKLOADS.items():
        half = n // 2
        expected, expected_half = cpu_oracle(workload, n), cpu_oracle(workload, half)
        if max(expected, expected_half) >= 2 ** 31:
            raise ValueError(f'{workload} does not fit i32')
        workloads[workload] = {'kind': 'cpu', 'n': n, 'n_half': half, 'expected': expected, 'expected_half': expected_half}
    for kernel in GPU_KERNELS:
        for n in GPU_SIZES:
            workloads[f'{kernel}@{n}'] = {'kind': 'gpu', 'kernel': kernel, 'n': n, 'expected': checksum_words(gpu_output_words(kernel, n))}
    return {'kind': 'khan-web-bench-oracle', 'schema_version': SCHEMA_VERSION, 'workloads': workloads,
            'method': 'Python integers/struct; CPU results are exact i32 values, GPU results are (sum, index-weighted sum) of output bit patterns mod 2^32'}


# ---------------------------------------------------------------- wasm inspection
def leb(data: bytes, pos: int) -> tuple[int, int]:
    result = shift = 0
    while True:
        byte = data[pos]; pos += 1
        result |= (byte & 0x7f) << shift
        if not byte & 0x80:
            return result, pos
        shift += 7


def wasm_sections(data: bytes) -> dict:
    if data[:4] != b'\0asm':
        raise ValueError('not a wasm module')
    pos, custom, ids = 8, {}, []
    while pos < len(data):
        sid = data[pos]; size, body = leb(data, pos + 1)
        ids.append(sid)
        if sid == 0:
            length, name_at = leb(data, body)
            custom[data[name_at:name_at + length].decode()] = data[name_at + length:body + size]
        pos = body + size
    features = None
    blob = custom.get('target_features')
    if blob:
        count, pos = leb(blob, 0); features = []
        for _ in range(count):
            prefix = chr(blob[pos]); length, pos = leb(blob, pos + 1)
            features.append(prefix + blob[pos:pos + length].decode()); pos += length
    return {'section_ids': sorted(set(ids)), 'custom_sections': sorted(custom), 'target_features': features}


# ---------------------------------------------------------------- prepare
def emsdk_env() -> dict:
    env = dict(os.environ)
    bash = f'source {EMSDK_ROOT}/emsdk/emsdk_env.sh >/dev/null 2>&1; env -0'
    out = subprocess.run(['bash', '-c', bash], capture_output=True, check=True).stdout
    env.update(dict(item.split('=', 1) for item in out.decode().split('\0') if '=' in item))
    return env


def prepare(args) -> int:
    artifacts = Path(args.artifacts).resolve()
    if artifacts.exists() and any(artifacts.iterdir()):
        raise SystemExit('artifact directory must be new or empty')
    artifacts.mkdir(parents=True, exist_ok=True)
    khan = Path(args.khan).resolve()
    env, commands = emsdk_env(), []

    def run(command, **kwargs):
        commands.append([str(part) for part in command])
        return vp.run_checked(command, env=kwargs.pop('env', None), **kwargs)

    modules = {}

    def record(arm: str, workload: str, file: Path, export: str, build: dict) -> None:
        data = file.read_bytes()
        module = wasm_sections(data)
        listing = vp.run_capture(['node', '-e', "const m=new WebAssembly.Module(require('fs').readFileSync(process.argv[1]));console.log(JSON.stringify({i:WebAssembly.Module.imports(m),e:WebAssembly.Module.exports(m).map(x=>x.name+':'+x.kind)}))", str(file)])
        info = json.loads(listing['stdout'])
        modules[f'{arm}|{workload}'] = {'file': file.name, 'sha256': vp.sha256_bytes(data), 'bytes': len(data), 'export': export,
                                        'imports': [f"{i['module']}.{i['name']}:{i['kind']}" for i in info['i']], 'exports': info['e'], **module, 'build': build}

    for workload in CPU_WORKLOADS:
        ext_source = {'rust': f'cpu/rust/{workload}.rs', 'c': f'cpu/c/{workload}.c', 'as': f'cpu/as/{workload}.ts', 'khan': f'cpu/khan/{workload}.kh'}
        sources = {k: {'path': v, 'sha256': vp.sha256_path(CASES / v)} for k, v in ext_source.items()}
        # Khan
        out = artifacts / f'cpu-khan-{workload}.wasm'
        run([khan, 'build', CASES / ext_source['khan'], '--target', 'wasm32-web', '-o', out])
        record('khan', workload, out, 'khan_6d61696e', {'command': 'khan build --target wasm32-web', 'source': sources['khan'], 'post': 'none'})
        opt = artifacts / f'cpu-khan-wasm-opt-{workload}.wasm'
        run(['wasm-opt', '-O3', out, '-o', opt])
        record('khan-wasm-opt', workload, opt, 'khan_6d61696e', {'command': 'khan build --target wasm32-web; wasm-opt -O3', 'source': sources['khan'], 'post': 'wasm-opt -O3 (default feature set)'})
        # Rust
        for arm, checks in (('rust-wrapping', 'off'), ('rust-checked', 'on')):
            out = artifacts / f'cpu-{arm}-{workload}.wasm'
            flags = ['--edition', '2024', '--target', 'wasm32-unknown-unknown', '--crate-type', 'cdylib', '-C', 'opt-level=3', '-C', 'panic=abort',
                     '-C', f'overflow-checks={checks}', '-C', 'strip=symbols', '-C', 'codegen-units=1']
            run(['rustc', *flags, CASES / ext_source['rust'], '-o', out])
            record(arm, workload, out, 'run', {'command': 'rustc ' + ' '.join(flags), 'source': sources['rust']})
        # Emscripten C
        out = artifacts / f'cpu-c-emscripten-{workload}.wasm'
        flags = ['-O3', '-sSTANDALONE_WASM=1', '--no-entry', '-sEXPORTED_FUNCTIONS=_run']
        run(['emcc', *flags, CASES / ext_source['c'], '-o', out], env=env)
        record('c-emscripten', workload, out, 'run', {'command': 'emcc ' + ' '.join(flags), 'source': sources['c']})
        # AssemblyScript
        out = artifacts / f'cpu-assemblyscript-{workload}.wasm'
        flags = ['-O3', '--runtime', 'stub', '--noAssert']
        run([args.node, str(EMSDK_ROOT / 'as/node_modules/.bin/asc'), CASES / ext_source['as'], '--outFile', out, *flags])
        record('assemblyscript', workload, out, 'run', {'command': f'asc {" ".join(flags)}', 'source': sources['as']})
    (artifacts / 'cpu-manifest.json').write_text(json.dumps({'kind': 'khan-web-bench-cpu-manifest', 'schema_version': SCHEMA_VERSION, 'modules': modules}, indent=1, sort_keys=True) + '\n')

    kernels = {}
    for kernel, spec in GPU_KERNELS.items():
        base = artifacts / f'gpu-khan-{kernel}.wgsl'
        run([khan, 'build', CASES / 'gpu/khan' / spec['khan_source'], '--target', 'webgpu-wgsl', '--workgroup-size', '64', '-o', base])
        receipt = json.loads((artifacts / f'gpu-khan-{kernel}.gpu.json').read_text())
        reflection = json.loads((artifacts / f'gpu-khan-{kernel}.reflect.json').read_text())
        hand = artifacts / f'gpu-hand-{kernel}.wgsl'
        shutil.copyfile(CASES / 'gpu/hand' / spec['hand_source'], hand)
        kernels[kernel] = {
            'khan': {'wgsl': base.name, 'reflection': f'gpu-khan-{kernel}.reflect.json', 'wgsl_sha256': receipt['wgsl']['sha256'], 'reflection_sha256': receipt['reflection']['sha256'],
                     'source_sha256': vp.sha256_path(CASES / 'gpu/khan' / spec['khan_source']), 'entry_point': reflection['entryPoint'], 'workgroup_size': reflection['workgroupSize'],
                     'numeric_contract': reflection.get('numericContract'), 'required_limits': reflection['requiredLimits'], 'required_features': reflection['requiredFeatures']},
            'hand': {'wgsl': hand.name, 'wgsl_sha256': vp.sha256_path(hand), 'source_sha256': vp.sha256_path(CASES / 'gpu/hand' / spec['hand_source']), 'entry_point': 'main', 'workgroup_size': [64, 1, 1]},
            'layout': {'data_buffers': spec['data_buffers'], 'output_index': spec['output_index'], 'element_type': spec['element_type']},
            'scalar': spec['scalar']}
    workloads = {f'{k}@{n}': {'kernel': k, 'n': n} for k in GPU_KERNELS for n in GPU_SIZES}
    (artifacts / 'gpu-manifest.json').write_text(json.dumps({'kind': 'khan-web-bench-gpu-manifest', 'schema_version': SCHEMA_VERSION, 'kernels': kernels, 'workloads': workloads,
                                                             'dispatch': 'ceil(n / 64) workgroups in X for every arm'}, indent=1, sort_keys=True) + '\n')
    (artifacts / 'oracle.json').write_text(json.dumps(build_oracle(), indent=1, sort_keys=True) + '\n')

    emcc_version = subprocess.run(['bash', '-c', f'source {EMSDK_ROOT}/emsdk/emsdk_env.sh >/dev/null 2>&1; emcc --version | head -1'], capture_output=True, text=True).stdout.strip()
    pins = {
        'kind': 'khan-web-bench-toolchain-pins', 'schema_version': SCHEMA_VERSION,
        'note': 'Toolchains are installed outside the repository (no global install, no repository dependency change). This file pins what was used.',
        'emscripten': {'emsdk_tag': EMSDK_TAG, 'emsdk_commit': EMSDK_COMMIT, 'source_url': EMSDK_URL, 'source_sha256': args.emsdk_tarball_sha256,
                       'install_root': str(EMSDK_ROOT / 'emsdk'), 'emcc_version': emcc_version,
                       'component_url': 'https://storage.googleapis.com/webassembly/emscripten-releases-builds/linux/f04ea239d533260dd1db760dd2d668d5f9a88d6b/wasm-binaries.tar.xz',
                       'component_note': 'emsdk verifies no hash for this archive; the installed clang and wasm-opt binaries are hashed below',
                       'installed_binaries': {name: vp.sha256_path((EMSDK_ROOT / 'emsdk/upstream/bin' / name).resolve()) for name in ('clang', 'wasm-opt', 'wasm-ld')}},
        'assemblyscript': {'version': AS_VERSION, 'source_url': f'https://registry.npmjs.org/assemblyscript/-/assemblyscript-{AS_VERSION}.tgz',
                           'tarball_sha256': args.as_tarball_sha256, 'registry_integrity': args.as_integrity, 'install_root': str(EMSDK_ROOT / 'as'),
                           'installed_asc_version': subprocess.run([args.node, str(EMSDK_ROOT / 'as/node_modules/.bin/asc'), '--version'], capture_output=True, text=True).stdout.strip()},
        'rust': {'rustc': vp.tool_version(['rustc', '--version', '--verbose']), 'target': 'wasm32-unknown-unknown',
                 'default_target_features': sorted(line.split('"')[1] for line in vp.run_capture(['rustc', '--target', 'wasm32-unknown-unknown', '--print', 'cfg'])['stdout'].splitlines() if line.startswith('target_feature='))},
        'feature_choices': {
            'rust': 'default wasm32-unknown-unknown target features (listed above), -C opt-level=3 -C panic=abort -C codegen-units=1 -C strip=symbols; overflow-checks off (rust-wrapping) or on (rust-checked)',
            'emscripten': 'emcc -O3 with STANDALONE_WASM, --no-entry, no -m feature flags (target-cpu generic; default feature set of Emscripten 7.0.4 and its binaryen post-pass)',
            'assemblyscript': 'asc -O3 --runtime stub --noAssert; no --enable/--disable (defaults at 0.28.21: mutable-globals, sign-extension, nontrapping-f2i, bulk-memory enabled, per asc --help)',
            'khan': 'khan build --target wasm32-web, scalar-wasm-0 ABI, feature_set recorded per module in its .web.json (mvp); the khan-wasm-opt arm adds wasm-opt -O3 with default features'},
        'wasm_opt': {'path': shutil.which('wasm-opt'), 'sha256': vp.sha256_path(Path(shutil.which('wasm-opt')).resolve()), 'version': vp.tool_version(['wasm-opt', '--version'])},
        'khan_cli': {'path': str(khan), 'sha256': vp.sha256_path(khan), 'note': 'debug build of the compiler used only to emit Wasm and WGSL; its speed is not measured'},
        'node': vp.tool_version([args.node, '--version']),
    }
    BENCH.joinpath('toolchains.json').write_text(json.dumps(pins, indent=1, sort_keys=True) + '\n')
    (artifacts / 'build-identity.json').write_text(json.dumps({
        'commands': commands, 'toolchains_sha256': vp.sha256_path(BENCH / 'toolchains.json'),
        'git': {'head': vp.run_capture(['git', '-C', ROOT, 'rev-parse', 'HEAD'])['stdout'].strip(),
                'status_khan': vp.run_capture(['git', '-C', ROOT, 'status', '--short', '--', 'khan'])['stdout'].splitlines()},
        'platform': platform.platform()}, indent=1) + '\n')
    print(json.dumps({'artifacts': str(artifacts), 'files': len(list(artifacts.iterdir())), 'modules': len(modules)}))
    return 0


# ---------------------------------------------------------------- series, schedule, preregistration
def cpu_series() -> list[dict]:
    out = []
    for rival in CPU_RIVALS:
        for workload in CPU_WORKLOADS:
            out.append({'id': f'khan-vs-{rival}@{workload}', 'kind': 'comparison', 'domain': 'cpu', 'workload': workload,
                        'baseline': {'arm': rival, 'transform': 'single'}, 'candidate': {'arm': 'khan', 'transform': 'single'}, 'requires': ['control-double-cpu']})
    return out


def gpu_series() -> list[dict]:
    out = []
    for kernel in GPU_KERNELS:
        for n in GPU_SIZES:
            workload = f'{kernel}@{n}'
            out.append({'id': f'khan-raw-vs-hand-raw@{workload}', 'kind': 'comparison', 'domain': 'gpu', 'workload': workload,
                        'baseline': {'arm': 'hand-raw', 'transform': 'single'}, 'candidate': {'arm': 'khan-raw', 'transform': 'single'}, 'requires': ['control-double-gpu']})
            out.append({'id': f'khan-runtime-vs-khan-raw@{workload}', 'kind': 'comparison', 'domain': 'gpu', 'workload': workload,
                        'baseline': {'arm': 'khan-raw', 'transform': 'single'}, 'candidate': {'arm': 'khan-runtime', 'transform': 'single'}, 'requires': ['control-double-gpu']})
    return out


def control_series(gpu: bool) -> list[dict]:
    base = {'arm': 'khan', 'transform': 'single'}
    out = [{'id': 'control-double-cpu', 'kind': 'double', 'domain': 'cpu', 'workload': CONTROL_CPU_WORKLOAD, 'baseline': base, 'candidate': {'arm': 'khan', 'transform': 'double'}},
           {'id': 'control-sensitivity-cpu', 'kind': 'sensitivity', 'domain': 'cpu', 'workload': CONTROL_CPU_WORKLOAD, 'baseline': base,
            'candidate': {'arm': 'khan', 'transform': 'delay', 'delay_fraction': 0.03}}]
    if gpu:
        gbase = {'arm': 'hand-raw', 'transform': 'single'}
        out += [{'id': 'control-double-gpu', 'kind': 'double', 'domain': 'gpu', 'workload': CONTROL_GPU_WORKLOAD, 'baseline': gbase, 'candidate': {'arm': 'hand-raw', 'transform': 'double'}},
                {'id': 'control-sensitivity-gpu', 'kind': 'sensitivity', 'domain': 'gpu', 'workload': CONTROL_GPU_WORKLOAD, 'baseline': gbase,
                 'candidate': {'arm': 'hand-raw', 'transform': 'delay', 'delay_fraction': 0.03}}]
    return out


def startup_schedule(name: str, cpu_reps: int, gpu_reps: int, seed: int) -> list[dict]:
    import random
    entries = [{'arm': arm, 'workload': w, 'repetition': r} for arm in CPU_ARMS for w in CPU_WORKLOADS for r in range(cpu_reps)]
    if name == 'chrome':
        entries += [{'arm': arm, 'workload': f'{k}@{n}', 'repetition': r} for arm in GPU_ARMS for k in GPU_KERNELS for n in GPU_SIZES for r in range(gpu_reps)]
    random.Random(seed).shuffle(entries)
    return entries


def scale_probes() -> list[dict]:
    return [{'arm': arm, 'workload': w} for arm in CPU_ARMS for w in CPU_WORKLOADS]


def build_environment(name: str, repetitions: int, seed: int, parameters: dict) -> dict:
    series = cpu_series() + (gpu_series() if name == 'chrome' else []) + control_series(name == 'chrome')
    schedule = vp.balanced_schedule([(s['workload'], s['id']) for s in series], repetitions, seed)
    startup = startup_schedule(name, parameters['startup_cpu_repetitions'], parameters['startup_gpu_repetitions'], seed + 1)
    return {**ENVIRONMENTS[name], 'schedule_seed': seed, 'series': series, 'schedule': schedule,
            'startup': {'cpu_repetitions': parameters['startup_cpu_repetitions'], 'gpu_repetitions': parameters['startup_gpu_repetitions'], 'seed': seed + 1, 'schedule': startup},
            'scale_probes': scale_probes(), 'scale_repetitions': parameters['scale_repetitions'], **parameters, 'repetitions': repetitions,
            'max_collection_seconds': ENVIRONMENTS[name]['max_collection_seconds']}


def harness_files() -> dict:
    files = {'web_bench_py': Path(__file__).resolve(), 'vm_promotion_py': KHAN / 'tools/vm_promotion.py', 'benchmark_py': KHAN / 'tools/benchmark.py',
             'runner': BENCH / 'runner.mjs', 'node_entry': BENCH / 'node.mjs', 'chrome_driver': BENCH / 'chrome.mjs', 'page': BENCH / 'page.html',
             'timer_and_webgpu_probes': KHAN / 'vm/web/promotion-runner.mjs', 'gpu_runtime': KHAN / 'web/runtime.mjs', 'kernel_package': KHAN / 'web/kernel-package.mjs'}
    return {name: {'path': str(path.relative_to(ROOT)), 'sha256': vp.sha256_path(path)} for name, path in files.items()}


def register(args) -> int:
    artifacts = Path(args.artifacts).resolve()
    oracle = json.loads((artifacts / 'oracle.json').read_text())
    if oracle != build_oracle():
        raise SystemExit('artifact oracle differs from a fresh independent computation')
    parameters = {'warmups': 1, 'cv_ceiling': args.cv_ceiling, 'minimum_timer_multiples': 100, 'minimum_region_floor_ns': args.region_floor_ms * 1_000_000,
                  'pilots_per_batch': 3, 'maximum_batch': args.maximum_batch, 'region_timeout_seconds': 120,
                  'startup_cpu_repetitions': args.startup_cpu_repetitions, 'startup_gpu_repetitions': args.startup_gpu_repetitions, 'scale_repetitions': args.scale_repetitions}
    envs = {name: build_environment(name, args.repetitions, args.seed + index, parameters) for index, name in enumerate(ENVIRONMENTS)}
    protocol = {
        'kind': 'khan-web-bench-preregistration', 'schema_version': SCHEMA_VERSION, 'schedule_algorithm': SCHEDULE_ALGORITHM,
        'created_at_utc': datetime.now(timezone.utc).isoformat(), 'protocol_status': 'proposed-local-experiment', 'qualification': False, 'publication_authorized': False,
        'task': 'P013-T04', 'acceptance': ['K029-AC02', 'K029-AC08', 'K030-AC04', 'K016-AC04'],
        'measurement_scope': 'complete algorithm invocations through each toolchain\'s production-equivalent API inside one engine process, per environment profile; cold/startup samples separately',
        'oracle_sha256': vp.sha256_path(artifacts / 'oracle.json'), 'artifacts': vp.artifact_digests(artifacts), 'toolchains_sha256': vp.sha256_path(BENCH / 'toolchains.json'),
        'harness': harness_files(), 'host': vp.host_facts(),
        'tools': {'node': vp.tool_version([args.node, '--version']), 'chrome': vp.tool_version([args.chrome, '--version']), 'python': sys.version.split()[0]},
        'bootstrap': {'resamples': 10_000, 'confidence': .95, 'method': 'benchmark.bootstrap_efficiency: paired percentile ratio of medians; no outlier removal'},
        'admission_rule': {
            'complete_denominator': 'every registered repetition of both arms present, correct (oracle-equal) and calibrated',
            'variance_gate': 'coefficient of variation of each arm <= cv_ceiling',
            'gating_controls': 'comparisons require the 2x control of their domain (cpu or gpu) to be measured: lower interval bound > 1 and observed factor >= 1.5, stable',
            'sensitivity_control': '3% busy-wait effect; actual fraction 2.7%..3.3%, interval lower bound > 1. Recorded per environment; it gates only "no measurable difference" statements (K029-AC08), not ratios',
            'verdict': 'candidate_faster if interval lower > 1; candidate_slower if interval upper < 1; otherwise unresolved. No performance threshold is registered.'},
        'scale_probe_rule': 'per CPU arm/workload, 30 alternating regions at n/2 and n; scales if median(n)/median(n/2) >= 1.6 else loop elimination or constant work is suspected. Informational.',
        'numeric_contracts': {
            'cpu': 'i32 results; all intermediates fit i32 so no arm overflows. Khan traps on overflow/zero-divide (checked), rust-checked traps on overflow, rust-wrapping/C/AssemblyScript wrap or are unchecked; none triggers.',
            'gpu_f32': 'finite small-integer-valued f32 inputs and results (exact in f32 whether or not the implementation contracts a*x+y); bit patterns compared via checksum',
            'gpu_u32': 'modulo-2^32 wrapping addition on every arm'},
        'feature_choices': {
            'cpu_wasm': 'per-module imports, exports, target_features sections and compiler flags are recorded in cpu-manifest.json; Emscripten uses STANDALONE_WASM (no JS glue), AssemblyScript uses the stub runtime with --noAssert; default optimization -O3/opt-level=3 everywhere; Khan output is also reported after wasm-opt -O3 as a separate arm',
            'gpu': 'workgroup size 64, one-dimensional dispatch, auto bind-group layout; Khan WGSL carries a length uniform, a bounds fault word and padded-tail guard, hand WGSL uses arrayLength only; the production runtime adds typed allocation, finite-float domain grant and fault-word readback'},
        'environments': envs,
        'denominator': {name: {'series': len(env['series']), 'repetitions': args.repetitions, 'pair_blocks': len(env['series']) * args.repetitions, 'startup_samples': len(env['startup']['schedule'])} for name, env in envs.items()},
        'preregistration_notes': list(args.note), 'limitations': list(LIMITATIONS),
    }
    data = json.dumps(protocol, indent=1, sort_keys=True).encode() + b'\n'
    vp.write_new(Path(args.output), data)
    print(vp.sha256_bytes(data))
    return 0


def load_protocol(path: Path, expected_sha256: str) -> dict:
    data = benchmark.read_regular_bytes(path, 64 * 1024 * 1024)
    if vp.sha256_bytes(data) != expected_sha256:
        raise ValueError('protocol digest differs from the recorded preregistration')
    protocol = json.loads(data)
    validate_protocol(protocol)
    return protocol


def validate_protocol(protocol: dict) -> None:
    if protocol.get('kind') != 'khan-web-bench-preregistration' or protocol.get('schema_version') != SCHEMA_VERSION:
        raise ValueError('unknown protocol schema')
    if protocol.get('schedule_algorithm') != SCHEDULE_ALGORITHM or protocol.get('qualification') is not False or protocol.get('publication_authorized') is not False:
        raise ValueError('protocol identity or authorization fields changed')
    for name, env in protocol['environments'].items():
        expected = vp.balanced_schedule([(s['workload'], s['id']) for s in env['series']], env['repetitions'], env['schedule_seed'])
        if expected != env['schedule']:
            raise ValueError(f'{name}: schedule differs from its registered seed and algorithm')
        if env['startup']['schedule'] != startup_schedule(name, env['startup']['cpu_repetitions'], env['startup']['gpu_repetitions'], env['startup']['seed']):
            raise ValueError(f'{name}: startup schedule changed')
        counts = {}
        for entry in env['schedule']:
            counts.setdefault(entry['series'], [0, 0])[0 if entry['order'][0] == 'baseline' else 1] += 1
        for series_id, (ab, ba) in counts.items():
            if abs(ab - ba) > env['repetitions'] % 2:
                raise ValueError(f'{name}/{series_id}: AB/BA counts are unbalanced')
        known = {s['id'] for s in env['series']}
        for s in env['series']:
            for need in s.get('requires', []):
                if need not in known:
                    raise ValueError(f'{name}/{s["id"]} requires missing control {need}')


# ---------------------------------------------------------------- run
def verify_inputs(protocol: dict, artifacts: Path) -> None:
    if vp.artifact_digests(artifacts) != protocol['artifacts']:
        raise ValueError('artifact directory differs from the preregistration')
    if vp.sha256_path(BENCH / 'toolchains.json') != protocol['toolchains_sha256']:
        raise ValueError('toolchain pin file changed after preregistration')
    for name, entry in protocol['harness'].items():
        if vp.sha256_path(ROOT / entry['path']) != entry['sha256']:
            raise ValueError(f'harness file {name} changed after preregistration')


def run(args) -> int:
    protocol = load_protocol(Path(args.protocol), args.protocol_sha256)
    artifacts = Path(args.artifacts).resolve()
    verify_inputs(protocol, artifacts)
    out = Path(args.out_dir); out.mkdir(parents=True, exist_ok=True)
    outcomes = {}
    if 'node' in args.environments:
        outcomes['node'] = vp.run_capture([args.node, BENCH / 'node.mjs', artifacts, args.protocol, out / 'raw-node.jsonl'], timeout=10800)
    if 'chrome' in args.environments:
        command = [args.node, BENCH / 'chrome.mjs', artifacts, args.protocol, out / 'raw-chrome.jsonl', args.chrome]
        if not os.environ.get('DISPLAY'):
            command = ['xvfb-run', '-a', '--server-args=-screen 0 1280x1024x24', *command]
        outcomes['chrome'] = vp.run_capture(command, timeout=14400)
    print(json.dumps({k: {'returncode': v['returncode'], 'stdout': v['stdout'][-400:], 'stderr': v['stderr'][-1200:]} for k, v in outcomes.items()}, indent=1))
    return 0 if all(v['returncode'] == 0 for v in outcomes.values()) else 1


# ---------------------------------------------------------------- analysis
def per_invocation_ps(row: dict) -> int:
    return row['elapsed_ns'] * 1000 // row['batch']


def requested_elements(row: dict, n: int) -> int:
    return row['batch'] * (2 if row['transform'] == 'double' else 1) * n


def summarize_work(rows: list[dict], n: int) -> dict:
    totals = {}
    for row in rows:
        for key, value in row['work'].items():
            totals[key] = totals.get(key, 0) + value
    completed = totals.get('elements', totals.get('outer_iterations', 0))
    numerator = 'elements' if 'elements' in totals else 'outer_iterations'
    result = {'numerator_kind': 'algorithm outer-loop iterations' if numerator == 'outer_iterations' else 'array elements processed', 'requested': sum(requested_elements(r, n) for r in rows),
              'completed': completed, 'completed_equals_requested': completed == sum(requested_elements(r, n) for r in rows),
              'duration_unit': 'ns', 'timed_region': 'complete invocation(s) incl. every phase listed in phase_median_ns_per_invocation; verification excluded'}
    for key in ('bytes_uploaded', 'bytes_read_back'):
        if key in totals:
            result[key] = totals[key]
    return result


def phases(rows: list[dict]) -> dict:
    keys = sorted({k for r in rows for k in r['phases']})
    return {k: statistics.median(r['phases'][k] / r['batch'] for r in rows if k in r['phases']) for k in keys}


def distribution(rows: list[dict]) -> dict:
    values = sorted(r['elapsed_ns'] / r['batch'] for r in rows)
    return {'min': values[0], 'median': statistics.median(values), 'p95_nearest_rank': values[math.ceil(.95 * len(values)) - 1], 'max': values[-1],
            'note': 'per-invocation ns over admitted regions; nearest-rank percentile; no outlier removal'}


def analyze_series(env: dict, series: dict, bindings: dict, pilots: dict, measurements: dict, workloads: dict) -> dict:
    workload = series['workload']; n = workloads[workload]['n']
    result = {'id': series['id'], 'workload': workload, 'domain': series['domain'], 'kind': series['kind'], 'baseline': series['baseline'], 'candidate': series['candidate']}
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
        return result
    base, cand, base_rows, cand_rows, failures, missing = [], [], [], [], [], []
    for rep in range(env['repetitions']):
        pair = [measurements.get((series['id'], rep, role)) for role in ('baseline', 'candidate')]
        if any(r is None for r in pair):
            missing.append(rep); continue
        bad = [r for r in pair if not r['ok']]
        if bad:
            failures.extend({'repetition': rep, 'role': r['role'], 'failure': r['failure']} for r in bad); continue
        base.append(per_invocation_ps(pair[0])); cand.append(per_invocation_ps(pair[1])); base_rows.append(pair[0]); cand_rows.append(pair[1])
    result['batch'] = {r: pilots[(series[r]['arm'], workload)]['batch'] for r in ('baseline', 'candidate')}
    if failures:
        result.update({'state': 'failed', 'failures': failures, 'missing_repetitions': missing}); return result
    if missing or len(base) != env['repetitions']:
        result.update({'state': 'unmeasured', 'missing_repetitions': missing, 'reason': 'incomplete denominator (collection budget or interruption)'}); return result
    seed = env['schedule_seed'] + sum(map(ord, series['id']))
    try:
        ratio = benchmark.bootstrap_efficiency(base, cand, seed=seed)
        cvs = [benchmark.coefficient_of_variation(base), benchmark.coefficient_of_variation(cand)]
    except ValueError as error:
        result.update({'state': 'failed', 'reason': f'statistics rejected the samples: {error}'}); return result
    ratio['unit'] = 'ratio of median per-invocation durations (baseline/candidate); >1 means the candidate arm is faster'
    stable = max(cvs) <= env['cv_ceiling']
    ordered = sorted(base_rows + cand_rows, key=lambda r: (r['repetition'], r['role']))
    result.update({
        'state': 'measured' if stable else 'unmeasured', 'ratio': ratio, 'cv': cvs, 'cv_ceiling': env['cv_ceiling'],
        'reason': None if stable else 'variance ceiling exceeded; ratio retained for audit, not admitted',
        'raw_samples_sha256': vp.sha256_bytes(vp.canonical([[r['series'], r['repetition'], r['role'], r['batch'], r['elapsed_ns']] for r in ordered])),
        'distribution_per_invocation_ns': {'baseline': distribution(base_rows), 'candidate': distribution(cand_rows)},
        'phase_median_ns_per_invocation': {'baseline': phases(base_rows), 'candidate': phases(cand_rows)},
        'completed_work': {'baseline': summarize_work(base_rows, n), 'candidate': summarize_work(cand_rows, n)}})
    if series['kind'] in ('double', 'sensitivity'):
        base_region = [r['elapsed_ns'] for r in base_rows]; cand_region = [r['elapsed_ns'] for r in cand_rows]
        if series['kind'] == 'sensitivity':
            control = benchmark.control_result(base_region, cand_region, kind='sensitivity', seed=seed, cv_ceiling=env['cv_ceiling'], actual_delays=[r['injected_delay_ns'] for r in cand_rows])
        else:
            control = benchmark.control_result(base_region, cand_region, kind='double', seed=seed, cv_ceiling=env['cv_ceiling'])
        control['scope'] = 'in-engine timing-harness control; no device or timing-independence claim'
        result['control'] = control
        result['state'] = control['state']
    return result


def verdict(series: dict) -> str | None:
    if series.get('state') != 'measured':
        return None
    low, high = series['ratio']['interval95']
    return 'candidate_faster' if low > 1 else 'candidate_slower' if high < 1 else 'unresolved'


def analyze_startup(env: dict, rows: list[dict]) -> dict:
    groups = {}
    for row in (r for r in rows if r['kind'] == 'startup'):
        groups.setdefault(f"{row['arm']}|{row['workload']}", []).append(row)
    summary = {}
    for key, group in sorted(groups.items()):
        ok = [r for r in group if r.get('ok')]
        workload = key.split('|')[1]
        requested = env['startup']['cpu_repetitions'] if workload in CPU_WORKLOADS else env['startup']['gpu_repetitions']
        entry = {'samples_requested': requested, 'samples_ok': len(ok), 'failures': sorted({r['failure'] for r in group if not r.get('ok')})}
        if len(ok) == requested:
            fields = sorted({k for r in ok for k in r if k.endswith('_ns')})
            for field in fields:
                values = sorted(r[field] for r in ok if field in r)
                if len(values) == requested:
                    entry[field] = {'median': statistics.median(values), 'p95_nearest_rank': values[math.ceil(.95 * len(values)) - 1], 'min': values[0], 'max': values[-1]}
            entry['first_sample_total_ns'] = next(r['total_ns'] for r in sorted(ok, key=lambda r: r['sequence']))
            entry['module_bytes'] = ok[0].get('module_bytes')
            entry['state'] = 'measured'
            entry['scope'] = 'engine-internal cold construction (fresh module/device/pipeline) inside an already running process; not a cold page load; engine-level compile caches may be warm after the first sample (first_sample_total_ns retained)'
        else:
            entry['state'] = 'unmeasured' if entry['failures'] and all('unsupported' in f for f in entry['failures']) else 'failed'
        summary[key] = entry
    return summary


def analyze_scale(rows: list[dict]) -> dict:
    groups = {}
    for row in (r for r in rows if r['kind'] == 'scale'):
        groups.setdefault(f"{row['arm']}|{row['workload']}", []).append(row)
    out = {}
    for key, group in sorted(groups.items()):
        ok = [r for r in group if r.get('ok')]
        if len(ok) != len(group) or not ok:
            out[key] = {'state': 'unmeasured', 'reason': sorted({r.get('failure', 'incomplete') for r in group if not r.get('ok')})}
            continue
        half = [r['elapsed_ns'] / r['batch'] for r in ok if r['variant'] == 'half']; full = [r['elapsed_ns'] / r['batch'] for r in ok if r['variant'] == 'full']
        factor = statistics.median(full) / statistics.median(half)
        out[key] = {'state': 'measured', 'median_half_ns': statistics.median(half), 'median_full_ns': statistics.median(full), 'factor': factor,
                    'label': 'scales' if factor >= 1.6 else 'does-not-scale-loop-elimination-or-constant-work-suspected', 'regions_each': len(half)}
    return out


def memory_summary(rows: list[dict]) -> dict:
    binds = [r for r in rows if r['kind'] == 'memory' and r.get('phase') == 'bind']
    after = next((r for r in rows if r['kind'] == 'memory' and r.get('phase') == 'after-schedule'), None)
    heaps = [r['js_after'] for r in binds if r['js_after'].get('available')] + ([after['js']] if after and after['js'].get('available') else [])
    values = [h['heap_used_bytes'] for h in heaps]
    return {'wasm_linear_memory': {f"{r['arm']}|{r['workload']}": {'bytes_at_bind': r['wasm_linear_memory_bytes'], 'module_bytes': r['module_bytes'],
                                                                      'bytes_after_schedule': (after or {}).get('wasm_linear_memory_bytes_by_binding', {}).get(f"{r['arm']}|{r['workload']}")}
                                   for r in binds if r['wasm_linear_memory_bytes'] is not None},
            'gpu_requested_allocation_bytes': {f"{r['arm']}|{r['workload']}": r['gpu_requested_allocation_bytes'] for r in binds if r['gpu_requested_allocation_bytes'] is not None},
            'js_heap': {'available': bool(values), 'domain': heaps[0]['domain'] if heaps else None, 'method': heaps[0]['method'] if heaps else None,
                        'baseline_first_bytes': values[0] if values else None, 'final_bytes': values[-1] if values else None, 'peak_observed_bytes': max(values) if values else None,
                        'samples': len(values), 'meaning': 'heap used at bind points and after the schedule; coarse, not a peak tracker'} if values else {'available': False, 'reason': 'no JS heap instrumentation row'},
            'process_and_gpu_driver_memory': 'unmeasured: no instrumentation exists in these engines; Wasm linear memory, JS heap and requested GPU bytes do not substitute for it'}


def analyze_environment(name: str, protocol: dict, rows: list[dict]) -> dict:
    env = protocol['environments'][name]
    workloads = protocol['oracle_workloads']
    probe = next((r for r in rows if r['kind'] == 'probe'), None)
    browser = next((r for r in rows if r['kind'] == 'browser'), None)
    bindings = {(r['arm'], r['workload']): r for r in rows if r['kind'] == 'binding'}
    pilots = {(r['arm'], r['workload']): r for r in rows if r['kind'] == 'pilot'}
    measurements = {(r['series'], r['repetition'], r['role']): r for r in rows if r['kind'] == 'measurement'}
    results = {s['id']: analyze_series(env, s, bindings, pilots, measurements, workloads) for s in env['series']}
    controls = {sid: r for sid, r in results.items() if r['kind'] in ('double', 'sensitivity')}
    for series_id, result in results.items():
        if result['kind'] != 'comparison':
            continue
        result['state_before_controls'] = result['state']
        needs = next(s for s in env['series'] if s['id'] == series_id).get('requires', [])
        if result['state'] == 'measured' and any(controls[c]['state'] != 'measured' for c in needs):
            result['state'] = 'unmeasured'
            result['reason'] = f"required control(s) not measured: {[c for c in needs if controls[c]['state'] != 'measured']}; ratio retained for audit, not admitted"
        result['verdict'] = verdict(result)
    sens = {sid: r['state'] for sid, r in controls.items() if r['kind'] == 'sensitivity'}
    return {'environment': name, 'profile_id': env['profile_id'], 'probe': probe, 'browser': browser,
            'controls': {sid: r['state'] for sid, r in controls.items()}, 'null_claims_permitted': bool(sens) and all(v == 'measured' for v in sens.values()),
            'support_matrix': {f'{a}|{w}': {'supported': b['supported'], **({'reason': b['reason']} if not b['supported'] else {}), **({'timings': b.get('timings')} if b['supported'] else {})} for (a, w), b in sorted(bindings.items())},
            'pilots': {f'{a}|{w}': {k: v for k, v in p.items() if k != 'attempts'} for (a, w), p in sorted(pilots.items())},
            'series': results, 'startup': analyze_startup(env, rows), 'scale_probes': analyze_scale(rows), 'memory': memory_summary(rows),
            'budget_exhausted': [r for r in rows if r['kind'] == 'budget'], 'page_errors': [r for r in rows if r['kind'] == 'page-error']}


def scorecard(environments: dict) -> list[dict]:
    rows = []
    for env in environments.values():
        for series_id, series in env['series'].items():
            if series['kind'] == 'comparison':
                rows.append({'environment': env['profile_id'], 'workload': series['workload'], 'comparison': series_id.split('@')[0], 'state': series['state'],
                             'verdict': series.get('verdict'), 'support_maturity': 'experimental', 'raw_samples_sha256': series.get('raw_samples_sha256')})
    return rows


def read_rows(path: Path) -> list[dict]:
    rows = []
    for expected, line in enumerate(benchmark.read_regular_bytes(path, 256 * 1024 * 1024).decode().splitlines()):
        row = json.loads(line)
        if row.get('sequence') != expected:
            raise ValueError(f'{path.name}: row sequence is not contiguous at {expected}')
        rows.append(row)
    return rows


def analyze(args) -> int:
    protocol = load_protocol(Path(args.protocol), args.protocol_sha256)
    artifacts = Path(args.artifacts).resolve()
    verify_inputs(protocol, artifacts)
    protocol['oracle_workloads'] = json.loads((artifacts / 'oracle.json').read_text())['workloads']
    cpu_manifest = json.loads((artifacts / 'cpu-manifest.json').read_text())
    gpu_manifest = json.loads((artifacts / 'gpu-manifest.json').read_text())
    report = {'kind': 'khan-web-bench-report', 'schema_version': SCHEMA_VERSION, 'task': 'P013-T04', 'protocol_sha256': args.protocol_sha256, 'qualification': False,
              'publication_authorized': False, 'environments': {}, 'raw': {}, 'cpu_modules': cpu_manifest['modules'], 'gpu_kernels': gpu_manifest['kernels']}
    for spec in args.raw:
        name, path = spec.split('=', 1)
        rows = read_rows(Path(path))
        report['raw'][name] = {'file': Path(path).name, 'sha256': vp.sha256_path(Path(path)), 'rows': len(rows)}
        report['environments'][name] = analyze_environment(name, protocol, rows)
    report['scorecard'] = scorecard(report['environments'])
    vp.lint_scorecard(report['scorecard'])
    data = json.dumps(report, indent=1, sort_keys=True).encode() + b'\n'
    vp.write_new(Path(args.output), data)
    print(json.dumps({name: {sid: r['state'] for sid, r in env['series'].items()} for name, env in report['environments'].items()}, indent=1))
    return 0


# ---------------------------------------------------------------- cli
def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='command', required=True)
    p = sub.add_parser('prepare'); p.add_argument('--artifacts', required=True); p.add_argument('--khan', required=True); p.add_argument('--node', required=True)
    p.add_argument('--emsdk-tarball-sha256', required=True); p.add_argument('--as-tarball-sha256', required=True); p.add_argument('--as-integrity', required=True)
    p = sub.add_parser('register'); p.add_argument('--artifacts', required=True); p.add_argument('--output', required=True); p.add_argument('--seed', type=int, required=True)
    p.add_argument('--repetitions', type=int, default=60); p.add_argument('--cv-ceiling', type=float, default=.75); p.add_argument('--region-floor-ms', type=int, default=100)
    p.add_argument('--maximum-batch', type=int, default=1 << 23); p.add_argument('--startup-cpu-repetitions', type=int, default=60); p.add_argument('--startup-gpu-repetitions', type=int, default=30)
    p.add_argument('--scale-repetitions', type=int, default=30); p.add_argument('--note', action='append', default=[]); p.add_argument('--node', required=True); p.add_argument('--chrome', required=True)
    p = sub.add_parser('run'); p.add_argument('--protocol', required=True); p.add_argument('--protocol-sha256', required=True); p.add_argument('--artifacts', required=True)
    p.add_argument('--out-dir', required=True); p.add_argument('--node', required=True); p.add_argument('--chrome', required=True)
    p.add_argument('--environments', nargs='+', default=['node', 'chrome'], choices=['node', 'chrome'])
    p = sub.add_parser('analyze'); p.add_argument('--protocol', required=True); p.add_argument('--protocol-sha256', required=True); p.add_argument('--artifacts', required=True)
    p.add_argument('--raw', nargs='+', required=True, metavar='ENV=FILE'); p.add_argument('--output', required=True)
    args = parser.parse_args(argv)
    return {'prepare': prepare, 'register': register, 'run': run, 'analyze': analyze}[args.command](args)


if __name__ == '__main__':
    raise SystemExit(main())
