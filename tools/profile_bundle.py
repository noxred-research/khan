#!/usr/bin/env python3
"""Per-environment-profile evidence bundles (P008-T02): assemble, bind to one clean-checkout binary, validate.

A bundle never qualifies anything. It lists, for one named environment profile, the rows of the four P008-T02 dimensions
(ABI, runtime, safety, performance), each row pointing at existing receipts *by SHA-256* with the exact artifact and tool
identities those receipts recorded, and states for every row whether that identity is the bundle's own clean-checkout
binary (`bundle-binary`), a source-tree build of the same commit (`clean-checkout-source`), an artifact the bundle binary
reproduces byte for byte (`reproduced-artifact`), or some other build (`other-artifact`, labelled, never hidden).
Profiles this host cannot run (ARM, AMD, Safari, mobile, Windows, macOS) are explicit `unsupported` rows with a reason.

Subcommands
  collect-cargo   parse a `cargo test` log of the clean checkout into a per-target receipt
  collect-cubins  rebuild every GPU receipt's CUDA images with the bundle binary and compare digests
  build           assemble every profile of the spec into bundles
  validate        refuse incomplete, stale, vacuous, mislabelled or qualifying bundles
"""
from __future__ import annotations
import argparse
import glob
import gzip
import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPEC_PATH = ROOT / 'evidence/profiles/profile-spec-v1.json'
DIMENSIONS = ('abi', 'runtime', 'safety', 'performance')
OBSERVED = ('observed-passed', 'observed-failures', 'observed-recorded')
ROW_STATUSES = (*OBSERVED, 'unmeasured', 'unsupported')
BINDINGS = ('bundle-binary', 'clean-checkout-source', 'reproduced-artifact', 'other-artifact', 'not-applicable')
SUPPORT_STATES = ('unsupported', 'experimental')  # `qualified` is a reviewed ledger state; no tool here may emit it
HARDWARE_CLASSES = ('hardware', 'real-browser-hw')
SOFTWARE_NAMES = re.compile(r'swiftshader|llvmpipe|lavapipe|softpipe|software', re.I)


class BundleError(ValueError):
    pass


def require(condition, message):
    if not condition:
        raise BundleError(message)


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with open(path, 'rb') as stream:
        for block in iter(lambda: stream.read(1 << 20), b''):
            digest.update(block)
    return digest.hexdigest()


def rel(path: Path) -> str:
    return path.resolve().relative_to(ROOT).as_posix()


def load(path: Path):
    data = path.read_bytes()
    return json.loads(gzip.decompress(data) if path.suffix == '.gz' else data)


def source(path: Path | str) -> dict:
    """A consumed receipt: repository-relative path plus the digest of its exact bytes."""
    full = ROOT / path if not isinstance(path, Path) else path
    require(full.is_file(), f'receipt is missing: {path}')
    return {'path': rel(full), 'sha256': sha256_file(full)}


def counts(executed=0, passed=0, failed=0, skipped=0, **extra) -> dict:
    return {'executed': executed, 'passed': passed, 'failed': failed, 'skipped': skipped, **extra}


def row(row_id, dimension, title, status, *, counts=None, reason=None, sources=(), identity=None, binding='other-artifact',
        binding_note=None, environment_class=None, scope=None) -> dict:
    return {'id': row_id, 'dimension': dimension, 'title': title, 'status': status, 'counts': counts, 'reason': reason,
            'sources': list(sources), 'identity': identity or {}, 'binding': binding, 'binding_note': binding_note,
            'environment_class': environment_class, 'scope': scope}


def verdict_status(c: dict) -> str:
    if c['executed'] == 0:
        return 'unmeasured'
    return 'observed-failures' if c['failed'] else 'observed-passed'


# ---------------------------------------------------------------- collectors

TARGET = re.compile(r'^\s+Running (?:unittests )?(?P<what>\S+) \((?P<exe>[^)]+)\)$')
RESULT = re.compile(r'^test result: (?P<verdict>ok|FAILED)\. (?P<passed>\d+) passed; (?P<failed>\d+) failed; (?P<ignored>\d+) ignored; (?P<measured>\d+) measured; (?P<filtered>\d+) filtered out')


def parse_cargo_log(text: str, target_dir: Path | None) -> list[dict]:
    """One entry per test binary; a binary without a result line is recorded as `no-result`, never counted as passing."""
    entries, current = [], None
    for line in text.splitlines():
        match = TARGET.match(line)
        if match:
            exe = Path(match['exe'])
            if target_dir is not None and not exe.is_absolute():
                exe = target_dir.parent / exe
            current = {'target': Path(match['what']).stem, 'executable': str(exe), 'result': 'no-result', 'passed': 0, 'failed': 0, 'ignored': 0}
            entries.append(current)
            continue
        result = RESULT.match(line)
        if result and current is not None:
            current.update(result='ok' if result['verdict'] == 'ok' else 'failed', passed=int(result['passed']), failed=int(result['failed']), ignored=int(result['ignored']))
    for entry in entries:
        exe = Path(entry['executable'])
        entry['executable_sha256'] = sha256_file(exe) if exe.is_file() else None
    return entries


def collect_cargo(log: Path, target_dir: Path, out: Path, commit: str, tool_versions: dict) -> dict:
    text = log.read_text()
    entries = parse_cargo_log(text, target_dir)
    require(entries, 'no test binaries found in the cargo log')
    receipt = {'schema_version': 1, 'kind': 'khan-clean-checkout-cargo-test-receipt', 'source_commit': commit, 'command': 'cargo test --locked --offline --target-dir <private> --test ... -- --test-threads=4',
               'log_sha256': sha256_bytes(text.encode()), 'tools': tool_versions, 'targets': entries}
    with out.open('x') as handle:
        json.dump(receipt, handle, indent=1)
        handle.write('\n')
    log_out = out.with_suffix('.log.gz')
    with log_out.open('xb') as raw, gzip.GzipFile(filename='', mode='wb', fileobj=raw, mtime=0) as handle:
        handle.write(text.encode())
    return receipt


def kernel_sources() -> dict[str, Path]:
    return {sha256_file(path): path for path in sorted(ROOT.glob('**/*.kh')) if 'target' not in path.parts and 'node_modules' not in path.parts}


def emit_again(command: list[str], first_output: Path, work: Path) -> str | None:
    """Rebuild one image under a different working directory, time zone, locale and temporary directory; its digest, or None when the second build fails."""
    other = work / 'again'
    (other / 'tmp').mkdir(parents=True, exist_ok=True)
    second = other / first_output.name
    env = dict(os.environ, TZ='Asia/Tokyo', LANG='en_US.UTF-8', LC_ALL='en_US.UTF-8', TMPDIR=str(other / 'tmp'))
    redirected = [str(second) if part == str(first_output) else part for part in command]
    done = subprocess.run(redirected, capture_output=True, text=True, cwd=other, env=env)
    return sha256_file(second) if done.returncode == 0 else None


def collect_cubins(khan: Path, work: Path, out: Path, commit: str) -> dict:
    """Rebuild every CUDA image a GPU receipt lists, with the bundle binary, and compare digests with the receipt."""
    sources = kernel_sources()
    results = []
    for receipt_path in sorted(glob.glob(str(ROOT / 'evidence/gpu-*/rtx5080-*-receipt-*.json'))):
        receipt = json.loads(Path(receipt_path).read_text())
        expected, wanted = set(), []  # wanted: (source sha, workgroup size or None)
        if isinstance(receipt.get('cubinSha256'), list):
            expected |= set(receipt['cubinSha256'])
            wanted += [(sha, None) for sha in (receipt.get('sources') or {}).values()]
        for kernel in receipt.get('kernels', []) if isinstance(receipt.get('kernels'), list) else []:
            if 'cubinSha256' in kernel:
                expected.add(kernel['cubinSha256']); wanted.append((kernel['sourceSha256'], kernel.get('workgroupSize')))
        if not expected:
            continue
        reproduced, unbuilt, failures, built, nondeterministic = {}, [], [], 0, []
        for sha, workgroup in dict.fromkeys(wanted):
            path = sources.get(sha)
            if path is None:
                unbuilt.append({'source_sha256': sha, 'reason': 'no committed .kh file has this digest'}); continue
            for option in ([workgroup] if workgroup else [None, 1, 64, 256]):
                target = work / f'{path.stem}-{option}.cubin'
                command = [str(khan), 'build', str(path), '--target', 'nvptx64', '--gpu-arch', 'sm_120', '--emit', 'cubin', *(['--workgroup-size', str(option)] if option else []), '-o', str(target)]
                done = subprocess.run(command, capture_output=True, text=True)
                if done.returncode == 0:
                    built += 1
                    digest = sha256_file(target)
                    # Determinism: the same image emitted again from another directory, time zone, locale and temporary directory must be byte-identical.
                    second = emit_again(command, target, work)
                    if second != digest:
                        nondeterministic.append({'source': rel(path), 'workgroup_size': option, 'first_sha256': digest, 'second_sha256': second})
                    if digest in expected:
                        reproduced[digest] = {'source': rel(path), 'source_sha256': sha, 'workgroup_size': option}
                else:
                    failures.append({'source': rel(path), 'workgroup_size': option, 'stderr_tail': done.stderr.strip()[-300:]})
        results.append({'receipt': source(Path(receipt_path)), 'expected_cubins': sorted(expected), 'reproduced': reproduced,
                        'not_reproduced': sorted(expected - set(reproduced)), 'images_built': built, 'nondeterministic_images': nondeterministic, 'unbuilt_sources': unbuilt, 'build_failures': failures[:12]})
    receipt = {'schema_version': 1, 'kind': 'khan-gpu-image-reproduction', 'source_commit': commit, 'khan_binary_sha256': sha256_file(khan),
               'command': 'khan build <kernel.kh> --target nvptx64 --gpu-arch sm_120 --emit cubin [--workgroup-size N] -o <out>',
               'note': 'A reproduced digest shows the bundle binary emits the exact image the hardware receipt ran; it is not a new hardware run.', 'receipts': results}
    with out.open('x') as handle:
        json.dump(receipt, handle, indent=1)
        handle.write('\n')
    return receipt


def collect_build(first: Path, second: Path, out: Path) -> dict:
    """Bundle-binary identity from two clean `git archive` builds made under different paths, locale, time zone, uid and parallelism."""
    a, b = json.loads(first.read_text()), json.loads(second.read_text())
    require(a['commit'] == b['commit'], 'the two builds are of different commits')
    identical = {name: a['outputs'][name]['sha256'] == b['outputs'][name]['sha256'] for name in a['outputs']}
    differing = {k: [a['environment'].get(k), b['environment'].get(k)] for k in ('TZ', 'LANG', 'USER', 'CARGO_BUILD_JOBS') if a['environment'].get(k) != b['environment'].get(k)}
    tools = {name: subprocess.run([name, '--version'], capture_output=True, text=True).stdout.strip() for name in ('rustc', 'cargo')}
    receipt = {'schema_version': 1, 'kind': 'khan-clean-checkout-binary', 'commit': a['commit'], 'source_date_epoch': a['source_date_epoch'],
               'source': 'git archive <commit>, locked crates vendored offline, cargo build --release --locked --offline --bin khan --bin khan-macro-worker',
               'khan_sha256': a['outputs']['khan']['sha256'], 'khan_bytes': a['outputs']['khan']['bytes'], 'khan_macro_worker_sha256': a['outputs']['khan-macro-worker']['sha256'],
               'khan_path': a['outputs']['khan']['path'], 'tools': tools,
               'reproduction': {'second_build_path_length_differs': len(a['base']) != len(b['base']), 'second_build_differs_in': differing, 'second_build_in_user_namespace_as_uid': b['uid_in_build'],
                                'identical_bytes': identical, 'second_build_khan_sha256': b['outputs']['khan']['sha256']}}
    require(all(identical.values()), f'the two clean builds differ: {identical}')
    with out.open('x') as handle:
        json.dump(receipt, handle, indent=1)
        handle.write('\n')
    return receipt


def collect_host(out: Path) -> dict:
    """Observed host facts that decide which profiles can run here; every entry keeps its command and raw output."""
    commands = {'machine': ['uname', '-m'], 'kernel': ['uname', '-sr'], 'display_adapters': ['sh', '-c', "lspci -nn 2>/dev/null | grep -Ei 'vga|3d|display' || true"],
                'kfd_device': ['sh', '-c', 'ls -l /dev/kfd 2>&1 || true'], 'nvidia': ['sh', '-c', 'nvidia-smi -L 2>&1 || true'],
                'llvm_targets': ['sh', '-c', 'llc --version 2>&1 | sed -n "/Registered Targets/,\\$p" | tr -s " " | tr "\\n" ";" || true'],
                'os_release': ['sh', '-c', "grep -E '^(PRETTY_NAME|VERSION_ID)=' /etc/os-release"]}
    observed = {}
    for name, command in commands.items():
        done = subprocess.run(command, capture_output=True, text=True)
        observed[name] = {'command': ' '.join(command), 'exit': done.returncode, 'output': done.stdout.strip()[:1500]}
    receipt = {'schema_version': 1, 'kind': 'khan-host-capability-observations', 'observed': observed,
               'conclusions': {'aarch64_native_execution': 'absent' if observed['machine']['output'] != 'aarch64' else 'present',
                               'amd_gpu_device': 'absent' if 'AMD' not in observed['display_adapters']['output'] and 'No such file' in observed['kfd_device']['output'] else 'present',
                               'windows_macos_safari_ios_android_execution': 'absent: this host runs Linux only and no remote device was used'}}
    with out.open('x') as handle:
        json.dump(receipt, handle, indent=1)
        handle.write('\n')
    return receipt


# ---------------------------------------------------------------- row builders

class Context:
    def __init__(self, spec: dict, fresh: Path, bundle_binary: dict):
        self.spec, self.fresh, self.binary = spec, fresh, bundle_binary
        self.matrix = load(ROOT / 'evidence/web/registry/matrix-v1.json')
        self.cache: dict = {}

    def json(self, path: Path):
        if path not in self.cache:
            self.cache[path] = load(path)
        return self.cache[path]

    def gpu_device(self) -> tuple[str, dict]:
        """The NVIDIA device name the host observed, with the receipt that observed it."""
        path = self.fresh / 'host-capabilities.json'
        observed = self.json(path)['observed']['nvidia']['output']
        match = re.match(r'GPU 0: (NVIDIA [^(]+?) \(UUID', observed)
        require(match is not None, f'host-capabilities.json does not name an NVIDIA device: {observed!r}')
        return match[1], source(path)

    def bound(self, khan_sha256) -> tuple[str, str | None]:
        if khan_sha256 == self.binary['khan_sha256']:
            return 'bundle-binary', None
        return 'other-artifact', f'recorded compiler/CLI digest {str(khan_sha256)[:16]}… differs from the bundle binary {self.binary["khan_sha256"][:16]}…; not re-run on the bundle binary'


def cargo_rows(ctx: Context, dimension: str, row_id: str, title: str, targets: list[str]) -> dict:
    path = ctx.fresh / 'cargo-tests.json'
    receipt = ctx.json(path)
    chosen = [entry for entry in receipt['targets'] if entry['target'] in targets]
    require({entry['target'] for entry in chosen} == set(targets), f'{row_id}: cargo receipt lacks targets {sorted(set(targets) - {e["target"] for e in chosen})}')
    c = counts(executed=sum(e['passed'] + e['failed'] for e in chosen), passed=sum(e['passed'] for e in chosen), failed=sum(e['failed'] for e in chosen),
               skipped=sum(e['ignored'] for e in chosen), targets=len(chosen))
    if any(e['result'] == 'no-result' for e in chosen):
        c['failed'] += 1
    return row(row_id, dimension, title, verdict_status(c), counts=c, sources=[source(path), source(ctx.fresh / 'cargo-tests.log.gz')],
               identity={'tool': {'source_commit': receipt['source_commit'], **receipt['tools']}, 'artifact': {e['target']: e['executable_sha256'] for e in chosen}},
               binding='clean-checkout-source', binding_note='test executables built by `cargo test` (debug profile) from the same `git archive` commit; the release binary is not the code under these tests',
               environment_class='host-native', scope='Rust integration targets: ' + ', '.join(targets))


def conformance_row(ctx: Context, row_id: str, title: str, report_name: str, environments: tuple[str, ...]) -> dict:
    path = ctx.fresh / report_name
    report = ctx.json(path)
    cells = [r for r in report['results'] if r['environment'] in environments]
    by = {}
    for r in cells:
        by[r['status']] = by.get(r['status'], 0) + 1
    passed, failed = by.get('passed', 0), sum(v for k, v in by.items() if k in ('failed', 'invalid_identity', 'unavailable'))
    skipped = by.get('pending_support', 0) + by.get('not_applicable', 0)
    c = counts(executed=passed + failed, passed=passed, failed=failed, skipped=skipped, pending=by.get('pending_support', 0), not_applicable=by.get('not_applicable', 0))
    binding, note = ctx.bound(report['tools']['khan']['sha256'])
    require(report['identity_changes'] == [], f'{row_id}: conformance report has identity changes {report["identity_changes"]}')
    return row(row_id, 'runtime', title, verdict_status(c), counts=c, sources=[source(path)],
               identity={'artifact': {'corpus_sha256': report['corpus']['corpus_sha256'], 'khan_sha256': report['tools']['khan']['sha256']},
                         'tool': {'harness_sha256': report['harness_sha256'], 'clang': report['tools']['clang'].get('sha256'), 'rustc': report['tools']['rustc'].get('sha256'),
                                  'node': report['tools']['node'].get('sha256'), 'wasm_host_sources': report.get('wasm_host_sources')}},
               binding=binding, binding_note=note, environment_class='host-native',
               scope=f'production CLI cells in environments {", ".join(environments)}; pending cells are not passes')


def wasm_native_row(ctx: Context) -> dict:
    path = ROOT / 'evidence/web/numeric-conformance/wasm-spec-bundle/wasm-spec-numeric-observations.json.gz'
    report = ctx.json(path)
    per = report['denominator']['per_environment_status_counts']
    merged = {}
    for environment in ('reference', 'native'):
        for k, v in per[environment].items():
            merged[k] = merged.get(k, 0) + v
    passed = merged.get('passed', 0) + merged.get('trap_match', 0)
    c = counts(executed=sum(merged.values()), passed=passed, failed=0, skipped=0, diverged=sum(v for k, v in merged.items() if k.startswith('diverged')), class_only=merged.get('nan_class_only', 0))
    binding, note = ctx.bound(report['tools']['khan']['sha256'])
    require(report['status'] == 'observed', f'wasm-spec report status {report["status"]}')
    return row('runtime.wasm-spec-numeric-differential', 'runtime', 'Wasm spec-testsuite numeric differential (reference and LLVM-native routes)', 'observed-recorded', counts=c, sources=[source(path)],
               identity={'artifact': {'khan_sha256': report['tools']['khan']['sha256'], 'pinned_testsuite_commit': report['pins']['wasm_spec_testsuite']['commit']}, 'tool': {'harness_sha256': report['harness_sha256']}},
               binding=binding, binding_note=note, environment_class='host-native',
               scope='single-operation numeric exports only; `diverged` rows are documented places where Khan traps and Wasm defines a value; NaN-result rows are class-only and never pass')


def cubin_row(ctx: Context, row_id: str, title: str, receipt_kinds: tuple[str, ...], cli_gap: Path | None = None) -> dict:
    """`cli_gap`: a receipt that names, with a reason, the receipt images no CLI source can express; those are skipped, never passed or hidden."""
    path = ctx.fresh / 'cubin-reproduction.json'
    data = ctx.json(path)
    device, device_source = ctx.gpu_device()
    expected = reproduced = built = 0
    not_reproduced: set[str] = set()
    reproduced_digests: set[str] = set()
    nondeterministic = []
    srcs, failures = [source(path), device_source], []
    for entry in data['receipts']:
        if any(kind in entry['receipt']['path'] for kind in receipt_kinds):
            expected += len(entry['expected_cubins']); reproduced += len(entry['reproduced']); built += entry['images_built']; srcs.append(entry['receipt'])
            not_reproduced |= set(entry['not_reproduced']); reproduced_digests |= set(entry['reproduced'])
            nondeterministic += entry['nondeterministic_images']
            failures += [f['stderr_tail'].replace(str(ROOT) + '/', '') for f in entry['build_failures']]
    require(expected > 0, f'{row_id}: no receipt with CUDA images matches {receipt_kinds}')
    identity = {'artifact': {'khan_binary_sha256': data['khan_binary_sha256']}, 'device': f'{device}, sm_120'}
    if built == 0:
        return row(row_id, 'abi', title, 'unmeasured', reason=f'the bundle binary could not emit any image through the CLI for the {expected} receipt images ({failures[0] if failures else "no build output"}); the receipt run built them through the library API',
                   sources=srcs, identity=identity, binding='not-applicable', environment_class='hardware')
    explained: dict[str, str] = {}
    if cli_gap is not None:
        gap = ctx.json(cli_gap)
        srcs.append(source(cli_gap))
        require(set(gap['matchedByCli']) == reproduced_digests, f'{row_id}: {cli_gap.name} and the image reproduction disagree on which images the CLI reproduces')
        explained = {u['sha256']: u['reason'] for u in gap['unmatched'] if u['sha256'] in not_reproduced}
        require(set(explained) | reproduced_digests == set(gap['expectedCubinSha256']), f'{row_id}: {cli_gap.name} does not account for every receipt image')
    c = counts(executed=expected - len(explained), passed=reproduced, failed=expected - len(explained) - reproduced, skipped=len(explained), emitted_twice_identical=built - len(nondeterministic), nondeterministic=len(nondeterministic))
    status = 'observed-failures' if nondeterministic else verdict_status(c)
    notes = []
    if c['failed']:
        notes.append(f'{c["failed"]} of {c["executed"]} receipt images were not reproduced byte for byte by the bundle binary ({built} images were emitted by it; their digests differ from the receipt images)')
    if nondeterministic:
        notes.append(f'{len(nondeterministic)} of {built} images differed between two emissions of the same source (first: {nondeterministic[0]["source"]})')
    scope = f'the bundle binary re-emits the exact CUDA images the {device} receipts executed, and every emitted image is re-emitted from another directory, time zone, locale and temporary directory and must match; the hardware run itself is the receipt'
    if explained:
        scope += f'; {len(explained)} receipt images are skipped because no CLI source expresses them: ' + '; '.join(sorted(set(explained.values())))
    return row(row_id, 'abi', title, status, counts=c, sources=srcs, identity=identity, binding='reproduced-artifact' if not notes else 'other-artifact', binding_note='; '.join(notes) or None,
               environment_class='hardware', scope=scope)


def _size(value) -> int:
    return len(value) if isinstance(value, list) else int(value)


def gpu_cells(data: dict, mode: str) -> int:
    """Itemised cells of one hardware receipt: `runtime` cells exclude the fault-protocol cells, `fault` counts only those."""
    kind = data['kind']
    if mode == 'fault':
        return sum(_size(data[key]) for key in ('faultCells', 'transposeFaultCells') if key in data)
    if kind in ('khan-gpu-atomic-add-hardware-receipt', 'khan-gpu-histogram-hardware-receipt'): return _size(data['collisionCells'])
    if kind == 'khan-gpu-tensor-hardware-receipt': return _size(data['reduceScanCells']) + _size(data['transposeShapes'])
    if kind == 'khan-gpu-tile-matmul-hardware-receipt': return _size(data['shapeCells'])
    if kind in ('khan-gpu-port-hardware-receipt', 'khan-gpu-structured-hardware-receipt'): return int(data['cellsPassed'])
    if kind == 'khan-gpu-sched-exact-hardware-receipt': return int(data['shapeCells'])
    if kind in ('khan-gpu-sched-exact-space-sweep', 'khan-gpu-mma-tolerance-hardware-receipt', 'khan-gpu-softmax-hardware-receipt'): return int(data['cells'])
    return 0


def gpu_receipt_row(ctx: Context, row_id: str, dimension: str, title: str, files: list[str], mode: str = 'runtime') -> dict:
    total = 0
    srcs, devices = [], set()
    for name in files:
        path = ROOT / 'evidence' / name
        data = ctx.json(path)
        total += gpu_cells(data, mode)
        srcs.append(source(path))
        devices.add(json.dumps(data.get('device'), sort_keys=True))
    c = counts(executed=total, passed=total, failed=0)
    host_device, host_source = ctx.gpu_device()
    srcs.append(host_source)
    return row(row_id, dimension, title, 'observed-recorded', counts=c, sources=srcs,
               identity={'device': sorted(devices), 'host_observed_device': host_device, 'artifact': 'CUDA image digests are listed in each receipt and re-derived in the abi.* image-reproduction rows', 'tool': 'ptxas 12.9.86 pinned by the compiler; driver and device inside each receipt'},
               binding='other-artifact', binding_note='written by an asserting `cargo test` on the RTX 5080 (the receipt exists only when every cell matched its independent oracle); the test build is not the bundle binary',
               environment_class='hardware', scope='cell counts are the receipt\'s own itemised cells; pass is the writer test\'s assertion, not a field in the receipt')


def sanitizer_rows(ctx: Context) -> dict:
    path = ROOT / 'evidence/gpu-ports/sanitizer-summary-2026-12-10.json'
    data = ctx.json(path)
    srcs = [source(path)]
    runs = data['finalRuns']
    passed = sum(1 for r in runs if r['exit'] == 0 and re.search(r'(?:0 errors|0 hazards)', r['summary']))
    extra = []
    for pattern in ('gpu-softmax/softmax-*-2026-12-10.log', 'gpu-async/async-jobs-*-2026-12-10.log'):
        for log in sorted(glob.glob(str(ROOT / 'evidence' / pattern))):
            text = Path(log).read_text(errors='replace')
            summary = re.findall(r'(?:ERROR SUMMARY: (\d+) errors?|RACECHECK SUMMARY: (\d+) hazards?)', text)
            srcs.append(source(Path(log)))
            extra.append(bool(summary) and all(int(a or b) == 0 for a, b in summary))
    structured_path = ROOT / 'evidence/gpu-structured/sanitizer-summary-2026-12-10.json'
    structured = ctx.json(structured_path)
    srcs.append(source(structured_path))
    for tool in structured['tools'].values():
        log = structured_path.parent / tool['log']
        srcs.append(source(log))
        require(sha256_file(log) == tool['sha256'], f'{tool["log"]} differs from the digest its sanitizer summary records')
        extra.append(bool(tool['summary']) and all(int(n) == 0 for line in tool['summary'] for n in re.findall(r'(\d+) (?:errors?|hazards?|bytes leaked)', line)) and tool['testResult'].startswith('ok.'))
    c = counts(executed=len(runs) + len(extra), passed=passed + sum(extra), failed=len(runs) - passed + extra.count(False))
    return row('safety.compute-sanitizer', 'safety', 'NVIDIA Compute Sanitizer memcheck/racecheck/synccheck/initcheck over the port, softmax, async-job and structured-kernel targets', verdict_status(c), counts=c, sources=srcs,
               identity={'tool': data['tool'], 'device': data['device']}, binding='other-artifact', binding_note='sanitised the cargo test binary of the receipt run, not the bundle binary',
               environment_class='hardware', scope='each counted run is one tool over one target; retained failed/non-final runs stay in the sanitizer summary and are not counted')


def web_family_row(ctx: Context, engine: str, family: str, row_id: str, dimension: str, title: str, fallback_reason: str) -> dict:
    profile = next(p for p in ctx.matrix['profiles'] if p['id'] == engine)
    fam = profile['families'].get(family)
    path = ROOT / 'evidence/web' / family / f'{engine}.json'
    srcs = [source(ROOT / 'evidence/web/registry/matrix-v1.json')]
    if path.is_file():
        srcs.append(source(path))
    if fam is None or fam['state'] == 'unsupported' or fam['counts']['executed'] == 0:
        reason = fallback_reason
        if path.is_file():
            receipt = ctx.json(path)
            reason = str(receipt.get('reason') or receipt.get('status_reason') or fallback_reason)
        return row(row_id, dimension, title, 'unsupported' if fam and fam['state'] == 'unsupported' else 'unmeasured', reason=reason, sources=srcs,
                   identity={'engine': profile['engine'].get('version_output')}, binding='not-applicable', environment_class=None)
    cnt = fam['counts']
    c = counts(executed=cnt['executed'], passed=cnt['passed'], failed=cnt['failed'], skipped=cnt['skipped'], vacuous=cnt['vacuous'], discovered=cnt['discovered'])
    compilers = sorted({r['artifacts'].get('compiler_sha256') for f in ctx.matrix['families'] if f['id'] == family for r in f['receipts'] if r.get('engine', {}).get('source') == profile['engine']['source'] and r['artifacts'].get('compiler_sha256')})
    return row(row_id, dimension, title, 'observed-failures' if fam['state'] == 'observed-failures' or c['failed'] else 'observed-passed' if c['executed'] == c['passed'] else 'observed-recorded',
               counts=c, sources=srcs, identity={'engine': profile['engine'].get('version_output'), 'host': profile['host'], 'artifact': {'compiler_sha256': compilers}},
               binding='other-artifact', binding_note=f'collected with browser-matrix compiler build(s) {", ".join(x[:12] + "…" for x in compilers) or "not recorded"}, not the bundle binary; browser suites were not re-run',
               environment_class=fam['environment_class'], scope=f'{family} family, matrix state {fam["state"]}')


def bindings_row(ctx: Context, engine: str) -> dict:
    path = ROOT / 'evidence/web/bindings' / f'{engine}.json'
    title = 'Generated scalar JS binding and release-artifact scan'
    if not path.is_file():
        return row('abi.js-binding-scalar', 'abi', title, 'unmeasured', reason=f'no scalar-binding receipt exists for engine build {engine}; receipts of an earlier build of this engine are not carried over',
                   sources=[source(ROOT / 'evidence/web/registry/matrix-v1.json')], binding='not-applicable')
    data = ctx.json(path)
    srcs = [source(path)]
    if data['status'] == 'unmeasured' or 'counts' not in data:
        return row('abi.js-binding-scalar', 'abi', title, 'unmeasured', reason=str(data.get('reason') or data['status']), sources=srcs,
                   identity={'engine': data['engine'].get('version_output')}, binding='not-applicable')
    cnt = data['counts']
    c = counts(executed=cnt['passed'] + cnt['failed'], passed=cnt['passed'], failed=cnt['failed'])
    binding, note = ctx.bound(data['inputs'].get('compiler_sha256'))
    return row('abi.js-binding-scalar', 'abi', title, verdict_status(c), counts=c, sources=srcs,
               identity={'engine': data['engine'].get('version_output'), 'artifact': {'compiler_sha256': data['inputs'].get('compiler_sha256'), 'generated_binding': data['inputs'].get('generated_binding')}},
               binding=binding, binding_note=note, environment_class='real-browser-sw',
               scope='scalar ABI only; strings, handles, resources, memory-growth views and async lifetimes are not covered')


def numeric_browser_rows(ctx: Context, engine: str, mode_suffix: str = 'hardware') -> list[dict]:
    root = ROOT / 'evidence/web/numeric-conformance'
    rows = []
    stem = f'{engine}.numeric-{mode_suffix}.raw.json'
    cts = root / 'webgpu-cts' / f'{engine}.cts-{mode_suffix}.json'
    for row_id, title, raw_path, kind in (('runtime.numeric-selftest-wgsl-builtins', 'numeric-selftest@v1: WGSL built-in accuracy', root / 'numeric-selftest' / stem, 'wgsl'),
                                          ('runtime.numeric-selftest-khan-wgsl', 'numeric-selftest-khan-wgsl@v1: Khan-emitted WGSL arithmetic', root / 'numeric-selftest-khan' / stem, 'khan')):
        if not raw_path.is_file():
            rows.append(row(row_id, 'runtime', title, 'unmeasured', reason='no raw numeric-selftest file for this profile', binding='not-applicable')); continue
        raw = ctx.json(raw_path)
        srcs = [source(raw_path)]
        if raw['status'] != 'collected':
            rows.append(row(row_id, 'runtime', title, 'unmeasured', reason=str(raw.get('reason')), sources=srcs, identity={'engine': raw['engine'].get('version_output')}, binding='not-applicable')); continue
        corpus_path = ROOT / 'conformance' / ('numeric-selftest-v1.json' if kind == 'wgsl' else 'numeric-selftest-khan-wgsl-v1.json')
        import numeric_selftest
        analysis = numeric_selftest.analyze(raw, json.loads(corpus_path.read_text()))
        ops = analysis['operations']
        measured = [o for o in ops if o['status'] != 'unmeasured']
        c = counts(executed=len(measured), passed=sum(1 for o in measured if o['status'] == 'within-spec'), failed=sum(1 for o in measured if o['status'] == 'spec-violation'),
                   skipped=len(ops) - len(measured), operations_differing_from_correctly_rounded=len(analysis['divergence_list']),
                   unstable=sum(1 for o in measured if not o['stability']['stable']))
        adapter_class = raw['adapter_class']
        identity = {'engine': raw['engine'].get('version_output'), 'adapter': {k: raw['adapter'].get(k) for k in ('vendor', 'architecture', 'device', 'description', 'isFallbackAdapter')},
                    'artifact': {'corpus_sha256': raw['corpus_sha256'], **({'khan_wgsl': raw['khan_wgsl']} if raw.get('khan_wgsl') else {})}}
        binding, note = ('bundle-binary', None) if kind == 'khan' and raw['khan_wgsl']['khan_binary_sha256'] == ctx.binary['khan_sha256'] else (('other-artifact', 'Khan binary differs from the bundle binary') if kind == 'khan' else ('not-applicable', 'no Khan artifact: the corpus WGSL is written by the harness'))
        rows.append(row(row_id, 'runtime', title, verdict_status(c), counts=c, sources=srcs, identity=identity, binding=binding, binding_note=note,
                        environment_class='real-browser-hw' if adapter_class == 'hardware' else 'real-browser-sw',
                        scope='3 fresh launches x 5 passes; `spec-violation` rows block qualification; an operation without its feature is skipped/unmeasured'))
    if cts.is_file():
        data = ctx.json(cts)
        label = data.get('adapter_label')
        if data['status'] == 'unmeasured':
            rows.append(row('runtime.webgpu-cts-subset', 'runtime', 'WebGPU CTS subset (16 builtin queries)', 'unmeasured', reason=str(data.get('reason')), sources=[source(cts)], binding='not-applicable'))
        else:
            cc = data['counts']
            c = counts(executed=cc['executed'], passed=cc['pass'], failed=cc['fail'] + cc['other'], skipped=cc['skip'] + cc['warn'], discovered=cc['discovered'])
            rows.append(row('runtime.webgpu-cts-subset', 'runtime', 'WebGPU CTS subset (16 builtin queries)', verdict_status(c) if not c['skipped'] else 'observed-recorded', counts=c, sources=[source(cts)],
                            identity={'engine': data['engine'].get('version_output'), 'adapter': data['adapter'], 'artifact': {'cts_commit': data['pinned_cts']['commit'], 'queries_sha256': data['query_list_sha256']}},
                            binding='not-applicable', binding_note='upstream suite; no Khan artifact', environment_class='real-browser-hw' if label == 'hardware' else 'real-browser-sw',
                            scope='CTS success is not Khan language soundness proof'))
    else:
        rows.append(row('runtime.webgpu-cts-subset', 'runtime', 'WebGPU CTS subset (16 builtin queries)', 'unmeasured', reason='no CTS receipt for this profile', binding='not-applicable'))
    return rows


def wasm_browser_row(ctx: Context, engine: str) -> dict:
    merge_path = ROOT / 'evidence/web/numeric-conformance/wasm-spec-bundle/browser-merge.json'
    report_path = ROOT / 'evidence/web/numeric-conformance/wasm-spec-bundle/wasm-spec-numeric-observations.json.gz'
    merged = ctx.json(merge_path)
    report = ctx.json(report_path)
    profile = next((p for p in merged['profiles'] if p['profile_id'] == engine), None)
    srcs = [source(merge_path), source(report_path)]
    title = 'Wasm spec-testsuite numeric differential replayed in the browser'
    if profile is None or profile['status'] != 'collected':
        return row('runtime.wasm-spec-numeric-differential', 'runtime', title, 'unmeasured', reason=str((profile or {}).get('reason') or 'engine not in the replay'), sources=srcs, binding='not-applicable')
    counts_in = profile['status_counts']
    require(not profile['artifact_digest_mismatches'], f'{engine}: browser replay observed substituted artifacts')
    c = counts(executed=sum(counts_in.values()), passed=counts_in.get('passed', 0) + counts_in.get('trap_match', 0), failed=0, skipped=0,
               diverged=sum(v for k, v in counts_in.items() if k.startswith('diverged')), class_only=counts_in.get('nan_class_only', 0))
    binding, note = ctx.bound(report['tools']['khan']['sha256'])
    return row('runtime.wasm-spec-numeric-differential', 'runtime', title, 'observed-recorded', counts=c, sources=srcs,
               identity={'engine': (profile.get('engine') or {}).get('version_output'), 'user_agent': profile.get('user_agent'), 'artifact': {'khan_sha256': report['tools']['khan']['sha256']}},
               binding=binding, binding_note=note, environment_class='real-browser-sw', scope='the identical Wasm artifacts the Node host ran; diverged = Khan traps where Wasm defines a value')


def web_bench_row(ctx: Context) -> dict:
    path = ROOT / 'benchmarks/web/receipts-2026-12-10/report.json'
    data = ctx.json(path)
    rows = [r for r in data['scorecard'] if 'chrome' in str(r.get('environment', '')).lower()]
    by = {}
    for r in rows:
        by[r['state']] = by.get(r['state'], 0) + 1
    c = counts(executed=by.get('measured', 0), passed=0, failed=0, skipped=sum(v for k, v in by.items() if k != 'measured'), measured=by.get('measured', 0), states=by)
    return row('performance.web-benchmark', 'performance', 'Frozen web benchmark scorecard (Chrome rows)', 'observed-recorded' if c['executed'] else 'unmeasured',
               counts=c, reason=None if c['executed'] else 'no measured Chrome scorecard row', sources=[source(path)],
               identity={'engine': data['environments']['chrome']['browser']['product'] + ' (receipt environments)', 'artifact': {'protocol_sha256': data['protocol_sha256']}, 'tool': 'benchmark protocol in the receipt directory'},
               binding='other-artifact', binding_note='measured with the compiler build recorded in the receipt protocol, not re-run on the bundle binary; verdicts are recorded, no superiority claim', environment_class='real-browser-hw',
               scope='state/verdict per workload; pass/fail is not defined for a scorecard row')


def cpu_perf_rows(ctx: Context) -> list[dict]:
    rows = []
    for name, rel_path in (('attempt-1', 'benchmarks/cpu-ports/receipts-2026-11-14/report.json'), ('attempt-2', 'benchmarks/cpu-ports/receipts-2026-11-14/attempt-2-batched/report.json')):
        path = ROOT / rel_path
        data = ctx.json(path)
        d = data['denominator']
        c = counts(executed=d['recorded_pairs'], passed=d['measured_groups'], failed=d['failed_groups'], skipped=d['unmeasured_groups'], ports_passing=d['ports_passing'], ports_total=d['ports_total'])
        binding, note = ctx.bound(data['compiler_snapshot']['sha256'])
        rows.append(row(f'performance.cpu-ports-{name}', 'performance', f'CPU competitor-port extension, {name} (variance gate failed on a loaded host)', 'observed-failures' if data['status'] == 'failed' else 'observed-recorded',
                        counts=c, sources=[source(path)], identity={'artifact': {'compiler_snapshot_sha256': data['compiler_snapshot']['sha256']}, 'tool': {'protocol': data['protocol']}, 'environment': data['host_load_average']},
                        binding=binding, binding_note=note, environment_class='host-native',
                        scope='whole-process measurements; no group passed the preregistered variance gate on this host; no performance claim is admitted'))
    return rows


def unsupported_rows(profile: dict) -> list[dict]:
    rows = []
    for dimension in DIMENSIONS:
        spec = profile['unavailable']
        rows.append(row(f'{dimension}.unavailable', dimension, f'{dimension} evidence for {profile["id"]}', 'unsupported', reason=spec['reason'],
                        sources=[source(p) for p in spec['sources']], binding='not-applicable'))
    return rows


# ---------------------------------------------------------------- profile assembly

def build_profile(ctx: Context, profile: dict) -> dict:
    kind = profile['class']
    rows: list[dict] = []
    if kind == 'native-cpu':
        rows += [cargo_rows(ctx, 'abi', 'abi.c-abi-and-imports', 'C ABI exports, aggregates and imports (clang-compiled C fixtures)', ['c_abi', 'c_abi_aggregates', 'c_imports']),
                 conformance_row(ctx, 'runtime.conformance-production-fixtures', 'Production CLI conformance corpus (fixtures.json)', 'conformance-fixtures.json.gz', ('check', 'reference', 'native')),
                 conformance_row(ctx, 'runtime.conformance-native-views', 'Native lexical-view conformance corpus', 'conformance-native-views-v1.json.gz', ('check', 'reference', 'native')),
                 conformance_row(ctx, 'runtime.conformance-lexical-wasm-native-cells', 'Lexical-octets corpus (check, reference, native cells)', 'conformance-lexical-wasm-v1.json.gz', ('check', 'reference', 'native')),
                 wasm_native_row(ctx),
                 cargo_rows(ctx, 'safety', 'safety.traps-ownership-atomics', 'Trap, ownership, dead-resource, atomic and task-runtime suites', ['trap_runtime', 'trap_backend', 'trap_effects', 'ownership', 'owning_ownership', 'partial_ownership', 'dead_resources', 'cpu_atomic', 'task_runtime']),
                 *cpu_perf_rows(ctx)]
    elif kind == 'cuda-gpu':
        rows += [cubin_row(ctx, 'abi.native-image-reproduction', 'CUDA image reproduction by the bundle binary (sm_120): atomic, elementwise-port and structured-kernel images', ('atomic-receipt', 'native-aot-receipt', 'structured-receipt')),
                 cubin_row(ctx, 'abi.tile-matmul-image-reproduction', 'CUDA image reproduction by the bundle binary (sm_120): tile matmul', ('tile-matmul-receipt',), ROOT / 'evidence/gpu-ports/tile-matmul-cli-reproduction-2026-12-10.json'),
                 gpu_receipt_row(ctx, 'runtime.gpu-ports-hardware', 'runtime', 'Native AOT elementwise ports, atomics, histogram, tensors, tile matmul and structured kernels on the RTX 5080',
                                 ['gpu-ports/rtx5080-native-aot-receipt-2026-12-10.json', 'gpu-ports/rtx5080-atomic-receipt-2026-12-10.json', 'gpu-ports/rtx5080-histogram-receipt-2026-12-10.json',
                                  'gpu-ports/rtx5080-tensors-receipt-2026-12-10.json', 'gpu-ports/rtx5080-tile-matmul-receipt-2026-12-10.json', 'gpu-structured/rtx5080-structured-receipt-2026-12-10.json']),
                 gpu_receipt_row(ctx, 'runtime.gpu-schedules-softmax-hardware', 'runtime', 'Exact tile schedules, exact-space sweep, MMA tolerance/fault and softmax on the RTX 5080',
                                 ['gpu-sched/rtx5080-exact-schedules-receipt-2026-12-10.json', 'gpu-sched/rtx5080-exact-space-sweep-receipt-2026-12-10.json', 'gpu-sched/rtx5080-mma-tolerance-receipt-2026-12-10.json',
                                  'gpu-sched/rtx5080-mma-fault-receipt-2026-12-10.json', 'gpu-softmax/rtx5080-softmax-receipt-2026-12-10.json']),
                 sanitizer_rows(ctx),
                 gpu_receipt_row(ctx, 'safety.fault-cells-hardware', 'safety', 'Deterministic fault-protocol cells executed on hardware (atomic, histogram, transpose, tile-matmul, schedule, softmax, MMA and structured-kernel faults)',
                                 ['gpu-ports/rtx5080-atomic-receipt-2026-12-10.json', 'gpu-ports/rtx5080-histogram-receipt-2026-12-10.json', 'gpu-ports/rtx5080-tensors-receipt-2026-12-10.json',
                                  'gpu-ports/rtx5080-tile-matmul-receipt-2026-12-10.json', 'gpu-sched/rtx5080-exact-schedules-receipt-2026-12-10.json', 'gpu-sched/rtx5080-mma-fault-receipt-2026-12-10.json',
                                  'gpu-softmax/rtx5080-softmax-receipt-2026-12-10.json', 'gpu-structured/rtx5080-structured-receipt-2026-12-10.json'], mode='fault'),
                 row('performance.gpu-schedule-timing', 'performance', 'Tile-schedule tuner timing (wall time per production invocation)', 'observed-recorded',
                     counts=counts(executed=sum(len(r) for r in [ctx.json(ROOT / 'evidence/gpu-sched/rtx5080-tuner-receipt-2026-12-10.json')['runs']]), passed=0, failed=0, skipped=0),
                     sources=[source(ROOT / 'evidence/gpu-sched/rtx5080-tuner-receipt-2026-12-10.json'), source(ROOT / 'evidence/gpu-sched/rtx5080-exploratory-schedule-timing-2026-12-10.json')],
                     identity={'device': ctx.gpu_device()[0]}, binding='other-artifact', binding_note='wall-time heuristic validation; the exploratory sweep is labelled EXPLORATORY in its own receipt',
                     environment_class='hardware', scope='no benchmark claim: single-device wall time, no competitor, no variance gate')]
    elif kind == 'browser':
        engine = profile['engine']
        rows += [bindings_row(ctx, engine),
                 web_family_row(ctx, engine, 'web-dist', 'abi.web-dist-manifest', 'abi', 'Web-dist manifest, ABI version and artifact admission', 'family not exercised for this engine'),
                 web_family_row(ctx, engine, 'cpu-handoff', 'runtime.cpu-handoff', 'runtime', 'Safe CPU handoff corpus (direct and Worker)', 'family not exercised for this engine'),
                 web_family_row(ctx, engine, 'offline-update', 'runtime.offline-update', 'runtime', 'Offline cache and update protocol', 'family not exercised for this engine'),
                 web_family_row(ctx, engine, 'bundlers', 'runtime.bundlers', 'runtime', 'Bundler relocation corpus', 'family not exercised for this engine'),
                 web_family_row(ctx, engine, 'webgpu-wgsl', 'runtime.webgpu-wgsl', 'runtime', 'WebGPU WGSL targets', 'engine exposes no WebGPU adapter or did not launch'),
                 wasm_browser_row(ctx, engine), *numeric_browser_rows(ctx, engine),
                 web_family_row(ctx, engine, 'host-authority', 'safety.host-authority', 'safety', 'Host-authority and capability fixtures', 'family not exercised for this engine'),
                 web_family_row(ctx, engine, 'policy', 'safety.policy', 'safety', 'Browser policy fixtures (CSP, isolation, headers)', 'family not exercised for this engine'),
                 web_family_row(ctx, engine, 'budgets', 'performance.budgets', 'performance', 'Declared startup/memory/response budgets', 'family not exercised for this engine')]
        if engine == 'system-chrome':
            rows.append(web_bench_row(ctx))
    elif kind == 'browser-software-adapter':
        engine = profile['engine']
        rows += [web_family_row(ctx, f'{engine}-sw-adapter', 'webgpu-wgsl', 'runtime.webgpu-wgsl', 'runtime', 'WebGPU WGSL targets on the SwiftShader adapter', 'software adapter did not run'),
                 *numeric_browser_rows(ctx, engine, 'fallback-software')]
        for dimension in ('abi', 'safety', 'performance'):
            rows.append(row(f'{dimension}.not-run', dimension, f'{dimension} evidence on the software adapter', 'unmeasured', reason='the software-adapter profile was exercised for WebGPU rows only; software results are never hardware or performance claims',
                            sources=[source(ROOT / 'evidence/web/registry/matrix-v1.json')], binding='not-applicable'))
    elif kind == 'unavailable':
        rows += unsupported_rows(profile)
    else:
        raise BundleError(f'unknown profile class {kind}')
    return {'schema_version': 1, 'kind': 'khan-environment-profile-bundle', 'profile': {k: profile[k] for k in ('id', 'class', 'support_state', 'description')},
            'bundle_binary': ctx.binary, 'qualification': 'not-qualified', 'publication_authorized': False, 'rows': rows}


def summarize(bundle: dict) -> dict:
    out = {}
    for dimension in DIMENSIONS:
        subset = [r for r in bundle['rows'] if r['dimension'] == dimension]
        out[dimension] = {'rows': len(subset), 'statuses': {s: sum(1 for r in subset if r['status'] == s) for s in ROW_STATUSES if any(r['status'] == s for r in subset)},
                          'bound_to_bundle_binary': sum(1 for r in subset if r['binding'] in ('bundle-binary', 'reproduced-artifact', 'clean-checkout-source'))}
    return out


def build_all(spec_path: Path, fresh: Path, out: Path) -> dict:
    spec = load(spec_path)
    binary = load(fresh / 'build.json')
    ctx = Context(spec, fresh, binary)
    out.mkdir(parents=True, exist_ok=False)
    index = {'schema_version': 1, 'kind': 'khan-environment-profile-bundle-index', 'qualification': 'not-qualified', 'publication_authorized': False,
             'spec': source(spec_path), 'bundle_binary': binary, 'profiles': []}
    for profile in spec['profiles']:
        bundle = build_profile(ctx, profile)
        bundle['summary'] = summarize(bundle)
        text = json.dumps(bundle, indent=1) + '\n'
        path = out / f'{profile["id"]}.json'
        with path.open('x') as handle:
            handle.write(text)
        index['profiles'].append({'id': profile['id'], 'file': path.name, 'sha256': sha256_bytes(text.encode()), 'support_state': profile['support_state'], 'summary': bundle['summary']})
    with (out / 'index.json').open('x') as handle:
        json.dump(index, handle, indent=1)
        handle.write('\n')
    return index


# ---------------------------------------------------------------- validation

def validate_row(profile_id: str, r: dict, binary: dict, problems: list[str], read) -> None:
    where = f'{profile_id}/{r.get("id")}'
    if r.get('dimension') not in DIMENSIONS: problems.append(f'{where}: unknown dimension'); return
    if r.get('status') not in ROW_STATUSES: problems.append(f'{where}: unknown status {r.get("status")!r}'); return
    if r.get('binding') not in BINDINGS: problems.append(f'{where}: unknown binding {r.get("binding")!r}')
    if r['status'] in ('unmeasured', 'unsupported'):
        if not str(r.get('reason') or '').strip(): problems.append(f'{where}: {r["status"]} row without a reason')
        if r.get('counts') and r['counts'].get('passed'): problems.append(f'{where}: {r["status"]} row carries passing counts')
    else:
        c = r.get('counts')
        if not isinstance(c, dict) or any(type(c.get(k)) is not int for k in ('executed', 'passed', 'failed', 'skipped')): problems.append(f'{where}: observed row without integer counts')
        else:
            if c['executed'] <= 0: problems.append(f'{where}: observed row with zero executed (vacuous)')
            if c['passed'] > c['executed']: problems.append(f'{where}: passed exceeds executed')
            if r['status'] == 'observed-passed' and (c['failed'] or c['passed'] != c['executed']): problems.append(f'{where}: observed-passed contradicts its counts')
            if r['status'] == 'observed-failures' and not c['failed']: problems.append(f'{where}: observed-failures without failures')
            if r['status'] != 'observed-failures' and c['failed']: problems.append(f'{where}: failures present but status is {r["status"]}')
        if not r.get('identity'): problems.append(f'{where}: observed row without artifact/tool identity')
        if r.get('binding') in ('bundle-binary', 'reproduced-artifact'):
            blob = json.dumps(r.get('identity'))
            if binary['khan_sha256'] not in blob: problems.append(f'{where}: labelled {r["binding"]} but the bundle binary digest is not in its identity')
        if r.get('binding') == 'other-artifact' and not r.get('binding_note'): problems.append(f'{where}: other-artifact row without a binding note')
        if r.get('environment_class') in HARDWARE_CLASSES:
            adapter = json.dumps(r.get('identity', {}).get('adapter', ''))
            if SOFTWARE_NAMES.search(adapter): problems.append(f'{where}: hardware-class row names a software adapter')
        if not r.get('sources'): problems.append(f'{where}: observed row consumes no receipt')
    for s in r.get('sources', []):
        data = read(s['path'])
        if data is None: problems.append(f'{where}: receipt {s["path"]} is missing')
        elif sha256_bytes(data) != s['sha256']: problems.append(f'{where}: receipt {s["path"]} changed since the bundle was built (stale digest)')


def validate(spec_path: Path, bundle_dir: Path, rev: str | None = None) -> list[str]:
    spec = load(spec_path)
    problems: list[str] = []

    def read(path: str):
        if rev is None:
            full = ROOT / path
            return full.read_bytes() if full.is_file() else None
        done = subprocess.run(['git', '-C', str(ROOT), 'show', f'{rev}:{path}'], capture_output=True)
        return done.stdout if done.returncode == 0 else None

    index_path = bundle_dir / 'index.json'
    if not index_path.is_file(): return ['bundle index is missing']
    index = json.loads(index_path.read_text())
    if index.get('qualification') != 'not-qualified' or index.get('publication_authorized') is not False: problems.append('index claims qualification or publication')
    indexed = {p['id']: p for p in index['profiles']}
    binary = index['bundle_binary']
    for needed in ('commit', 'khan_sha256'):
        if needed not in binary: problems.append(f'bundle binary identity lacks {needed}')
    for profile in spec['profiles']:
        if profile['support_state'] not in SUPPORT_STATES: problems.append(f'{profile["id"]}: spec support state {profile["support_state"]!r} is not issued by this tool')
        entry = indexed.get(profile['id'])
        if entry is None: problems.append(f'{profile["id"]}: profile has no bundle'); continue
        path = bundle_dir / entry['file']
        if not path.is_file(): problems.append(f'{profile["id"]}: bundle file missing'); continue
        if sha256_bytes(path.read_bytes()) != entry['sha256']: problems.append(f'{profile["id"]}: bundle bytes differ from the index digest')
        bundle = json.loads(path.read_text())
        if bundle['profile']['support_state'] not in SUPPORT_STATES or bundle.get('qualification') != 'not-qualified' or bundle.get('publication_authorized') is not False:
            problems.append(f'{profile["id"]}: bundle claims a state this tool cannot issue')
        if bundle['bundle_binary'] != binary: problems.append(f'{profile["id"]}: bundle binary identity differs from the index')
        ids = {r['id'] for r in bundle['rows']}
        if len(ids) != len(bundle['rows']): problems.append(f'{profile["id"]}: duplicate row ids')
        for dimension in DIMENSIONS:
            if not any(r['dimension'] == dimension for r in bundle['rows']): problems.append(f'{profile["id"]}: no {dimension} row')
        for needed in profile.get('required_rows', []):
            if needed not in ids: problems.append(f'{profile["id"]}: required row {needed} is missing')
        for r in bundle['rows']:
            validate_row(profile['id'], r, binary, problems, read)
        if bundle.get('summary') != summarize(bundle): problems.append(f'{profile["id"]}: summary does not match its rows')
        if profile['class'] == 'unavailable' and any(r['status'] not in ('unsupported', 'unmeasured') for r in bundle['rows']): problems.append(f'{profile["id"]}: unavailable profile carries observed rows')
    for unknown in set(indexed) - {p['id'] for p in spec['profiles']}: problems.append(f'{unknown}: bundle for a profile absent from the spec')
    if read(rel(spec_path)) is None or sha256_bytes(read(rel(spec_path))) != index['spec']['sha256']: problems.append('profile spec changed since the bundles were built')
    return problems


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest='command', required=True)
    c = sub.add_parser('collect-cargo'); c.add_argument('--log', type=Path, required=True); c.add_argument('--target-dir', type=Path, required=True); c.add_argument('--out', type=Path, required=True)
    c.add_argument('--commit', required=True); c.add_argument('--tool', action='append', default=[], help='name=version')
    g = sub.add_parser('collect-cubins'); g.add_argument('--khan', type=Path, required=True); g.add_argument('--work', type=Path, required=True); g.add_argument('--out', type=Path, required=True); g.add_argument('--commit', required=True)
    cb = sub.add_parser('collect-build'); cb.add_argument('--first', type=Path, required=True); cb.add_argument('--second', type=Path, required=True); cb.add_argument('--out', type=Path, required=True)
    h = sub.add_parser('collect-host'); h.add_argument('--out', type=Path, required=True)
    b = sub.add_parser('build'); b.add_argument('--spec', type=Path, default=SPEC_PATH); b.add_argument('--fresh', type=Path, required=True); b.add_argument('--out', type=Path, required=True)
    v = sub.add_parser('validate'); v.add_argument('--spec', type=Path, default=SPEC_PATH); v.add_argument('--bundles', type=Path, required=True); v.add_argument('--rev')
    args = parser.parse_args(argv)
    try:
        if args.command == 'collect-cargo':
            collect_cargo(args.log, args.target_dir, args.out, args.commit, dict(item.split('=', 1) for item in args.tool))
        elif args.command == 'collect-cubins':
            args.work.mkdir(parents=True, exist_ok=True)
            data = collect_cubins(args.khan, args.work, args.out, args.commit)
            print(json.dumps([{'receipt': r['receipt']['path'], 'expected': len(r['expected_cubins']), 'reproduced': len(r['reproduced'])} for r in data['receipts']]))
        elif args.command == 'collect-build':
            print(json.dumps(collect_build(args.first, args.second, args.out)['reproduction']))
        elif args.command == 'collect-host':
            print(json.dumps(collect_host(args.out)['conclusions']))
        elif args.command == 'build':
            index = build_all(args.spec, args.fresh, args.out)
            print(json.dumps([{'id': p['id'], 'summary': {d: s['statuses'] for d, s in p['summary'].items()}} for p in index['profiles']]))
        else:
            problems = validate(args.spec, args.bundles, args.rev)
            for problem in problems: print(problem, file=sys.stderr)
            print(json.dumps({'problems': len(problems)}))
            return 1 if problems else 0
    except (BundleError, OSError, KeyError, json.JSONDecodeError) as error:
        print(f'profile_bundle refused: {error}', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    raise SystemExit(main())
