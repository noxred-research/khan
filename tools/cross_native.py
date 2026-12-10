#!/usr/bin/env python3
"""P002-T02/T03 cross-compiled native differential run under an emulator (not hardware).

Builds every required `native` cell of the production conformance corpus twice with the real source
CLI, once for the host (x86-64 Linux, glibc) and once with `--target aarch64-unknown-linux-musl`,
runs the host executable natively and the AArch64 executable under an explicitly named user-mode
emulator, and requires both to match the corpus golden output and each other. The emulator is
invoked by path (never through binfmt), its digest and version are recorded, and every report says
the execution was emulated: `native execution on an AArch64 Linux CPU` (gap-map B-ARM) stays open.
Nothing here qualifies a profile or authorizes publication.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import platform
import shutil
import sys
import tempfile
from collections import Counter
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import conformance  # noqa: E402

TARGET = 'aarch64-unknown-linux-musl'
EMULATOR = 'qemu-aarch64-static'
DECLARED_TARGETS = ('aarch64-unknown-linux-musl',)
MISSING = {
    'aarch64-unknown-linux-gnu': 'rust-std for the triple is installed, but no AArch64 glibc sysroot (crt1.o, libc.so, loader) or cross linker exists on this host (the Flatpak runtime ships an empty aarch64 library directory); a glibc AArch64 build and its run are unmeasured',
    'riscv64gc-unknown-linux-gnu / -musl': 'the active Rust toolchain ships no riscv64 standard library, so the Khan runtime archive cannot be built; qemu-riscv64 is registered but there is nothing to run. No RISC-V target is declared by the plans.',
    'aarch64 physical CPU': 'no AArch64 hardware is available (gap-map B-ARM); emulation is not native execution',
}


def sha256_file(path: Path) -> str:
    return conformance.sha256_file(path)


def tool_identity(command: str) -> dict:
    return conformance.identity(command)


def _build(khan: str, source: Path, output: Path, target: bool, profile_options, timeout, limit) -> dict:
    command = [khan, 'build', str(source), '--experimental-llvm', *profile_options, *(['--target', TARGET] if target else []), '-o', str(output)]
    return conformance.run_process(command, timeout=timeout, output_limit=limit)


def run_cell(case: dict, cell: dict, khan: str, emulator: str, work: Path, timeout: float, limit: int) -> dict:
    base = {'case_id': case['id'], 'category': case['category'], 'source_sha256': case['source_sha256'], 'expected': cell['expected']}
    source = work / f"{case['id']}.kh"
    profile = ['--language-profile', case['language_profile']] if 'language_profile' in case else []
    if profile:
        return {**base, 'status': 'excluded_profile', 'counts_as_pass': False,
                'reason': f"language profile {case['language_profile']} is outside the cross target's scalar/resource scope (B011 refusal verified separately)"}
    host_exe, cross_exe = work / f"{case['id']}.host", work / f"{case['id']}.aarch64"
    observations = []
    host_build = _build(khan, source, host_exe, False, profile, timeout, limit)
    cross_build = _build(khan, source, cross_exe, True, profile, timeout, limit)
    observations += [{'stage': 'build-host', **host_build}, {'stage': 'build-aarch64', **cross_build}]
    expected_build = {'exit': 'zero', 'stdout': f'built {{}}\n', 'diagnostic_codes': []}
    for stage, built, path in (('host', host_build, host_exe), ('aarch64', cross_build, cross_exe)):
        check = conformance.compare(built, {**expected_build, 'stdout': f'built {path}\n'})
        if check['status'] != 'passed':
            return {**base, 'status': 'failed', 'counts_as_pass': False, 'reason': f'{stage} build failed', 'mismatches': check['mismatches'], 'observations': observations}
    target_record = Path(str(cross_exe) + '.target.json')
    record = json.loads(target_record.read_text())
    host_run = conformance.run_process([str(host_exe)], timeout=timeout, output_limit=limit)
    cross_run = conformance.run_process([emulator, str(cross_exe)], timeout=timeout, output_limit=limit)
    observations += [{'stage': 'run-host', **host_run}, {'stage': 'run-aarch64-emulated', **cross_run}]
    host_check = conformance.compare(host_run, cell['expected'])
    cross_check = conformance.compare(cross_run, cell['expected'])
    mismatches = [f'host: {m}' for m in host_check['mismatches']] + [f'aarch64: {m}' for m in cross_check['mismatches']]
    if (host_run['stdout'], host_run['returncode'], host_run['diagnostic_codes']) != (cross_run['stdout'], cross_run['returncode'], cross_run['diagnostic_codes']):
        mismatches.append('host and emulated AArch64 observations differ')
    return {**base, 'status': 'failed' if mismatches else 'passed', 'counts_as_pass': not mismatches, 'mismatches': mismatches,
            'executed_on': {'host': 'x86-64 native', 'aarch64': 'emulated (qemu user mode), not hardware'},
            'artifacts': {'host_sha256': sha256_file(host_exe), 'aarch64_sha256': sha256_file(cross_exe),
                          'aarch64_target_record_sha256': sha256_file(target_record),
                          'aarch64_llvm_sha256': record['artifacts']['llvmSha256']},
            'observations': observations}


def run(corpus_path: Path, khan: str, *, timeout=20.0, output_limit=1_048_576) -> dict:
    corpus = conformance.load_corpus(corpus_path)
    tools = {name: tool_identity(command) for name, command in [('khan', khan), ('clang', 'clang'), ('rustc', 'rustc'), ('ld.lld', 'ld.lld'), ('emulator', EMULATOR)]}
    missing = [name for name, tool in tools.items() if not tool['available']]
    if missing:
        raise ValueError('missing tools: ' + ', '.join(missing))
    report = {'schema_version': 1, 'kind': 'khan-cross-native-differential', 'task': 'P002-T02', 'target': TARGET,
              'created_at_utc': datetime.now(timezone.utc).isoformat(),
              'label': 'EMULATED, NOT HARDWARE-QUALIFIED: AArch64 code ran under qemu user mode on an x86-64 host; B-ARM (native AArch64 execution) stays open',
              'qualification': False, 'publication_authorized': False,
              'environment': {'platform': platform.platform(), 'machine': platform.machine(), 'python': platform.python_version()},
              'tools': tools, 'harness_sha256': sha256_file(Path(__file__)), 'corpus': {'path': str(corpus_path), 'sha256': corpus['corpus_sha256']},
              'declared_targets': list(DECLARED_TARGETS), 'unmeasured_targets': MISSING, 'results': []}
    emulator = tools['emulator']['invoked_path']
    with tempfile.TemporaryDirectory(prefix='khan-cross-') as folder:
        work = Path(folder)
        for case in corpus['cases']:
            (work / f"{case['id']}.kh").write_text(case['source'])
        for case in corpus['cases']:
            cell = case['environments']['native']
            if cell['support'] == 'not_applicable':
                report['results'].append({'case_id': case['id'], 'category': case['category'], 'status': 'not_applicable', 'counts_as_pass': False, 'reason': cell['reason']})
            elif cell['support'] == 'pending':
                report['results'].append({'case_id': case['id'], 'category': case['category'], 'status': 'pending_support', 'counts_as_pass': False, 'reason': cell['reason']})
            else:
                report['results'].append(run_cell(case, cell, khan, emulator, work, timeout, output_limit))
    changed = [name for name, tool in tools.items() if sha256_file(Path(tool['resolved_path'])) != tool['sha256']]
    counts = Counter(result['status'] for result in report['results'])
    report['identity_changes'] = changed
    report['denominator'] = {'frozen_cases': len(corpus['cases']), 'status_counts': dict(counts)}
    required_failures = [r['case_id'] for r in report['results'] if r['status'] == 'failed']
    report['required_failures'] = required_failures
    report['status'] = 'invalid_identity' if changed else 'failed' if required_failures else 'observed'
    report['limitations'] = [
        'Emulation (qemu user mode) is not native AArch64 execution: it shares the host kernel, does not exercise AArch64 memory-ordering hardware, caches, FP corner behavior beyond what QEMU models, or a real kernel ABI. It is differential evidence only.',
        'Only the musl static target is built; the glibc AArch64 target needs a sysroot this host lacks.',
        'Scalar/resource --experimental-llvm programs only; language profiles, C ABI, views, shared ownership and CPU feature levels are refused for this target.',
        'Pending and not-applicable corpus cells are carried as such; a pass applies to the exact source only.',
        'The AArch64 baseline is the generic LLVM AArch64 default; no feature level was named or dispatched, so multiversion dispatch (ADR-K012) is unmeasured here.',
    ]
    return report


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--corpus', type=Path, default=Path(__file__).resolve().parents[1] / 'conformance/fixtures.json')
    parser.add_argument('--khan', required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--timeout', type=float, default=20.0)
    args = parser.parse_args(argv)
    try:
        report = run(args.corpus, args.khan, timeout=args.timeout)
        with args.output.open('x') as file:
            json.dump(report, file, indent=2, ensure_ascii=False)
            file.write('\n')
        print(json.dumps({'status': report['status'], 'denominator': report['denominator'], 'required_failures': report['required_failures']}))
        return 1 if report['required_failures'] or report['identity_changes'] else 0
    except (ValueError, OSError, KeyError) as error:
        print(f'cross-native refused: {error}', file=sys.stderr)
        return 1


if __name__ == '__main__':
    raise SystemExit(main())
