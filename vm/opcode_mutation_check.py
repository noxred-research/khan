#!/usr/bin/env python3
"""Mutation check for the P012-T01 opcode-table tests, run on a private copy of the crate.

Each mutation changes one behaviour of the shipped CPU VM (or of its generated dispatch) in a copy under a scratch directory
and requires `tests/opcode_table.rs` to fail there. The shared working tree is never modified. A mutation that survives, or a
pattern that no longer matches the source, makes this script exit non-zero and is recorded in the receipt.

Usage: opcode_mutation_check.py [--out receipt.json] [--target-dir DIR] [--only NAME[,NAME]]
"""
import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

VM = Path(__file__).resolve().parent
KHAN = VM.parent

MUTATIONS = [
    ('sub_is_add', 'src/runtime.rs', '"sub" => Some(a.wrapping_sub(b))', '"sub" => Some(a.wrapping_add(b))'),
    ('lt_signed_as_unsigned', 'src/runtime.rs', '(a as i32) < (b as i32)', 'a < b'),
    ('div_overflow_unchecked', 'src/runtime.rs', 'ty == ValueType::I32 && a == 0x80000000 && b == u32::MAX', 'false'),
    ('shift_limit_off_by_one', 'src/runtime.rs', 'if b >= 32 {\n                            self.fault(FAULT_SHIFT)', 'if b > 32 {\n                            self.fault(FAULT_SHIFT)'),
    ('const_always_sets_flag', 'src/runtime.rs', '"constant" => self.put(w.x, self.program.constants()[w.y as usize].bits, zero)', '"constant" => self.put(w.x, self.program.constants()[w.y as usize].bits, true)'),
    ('partition_bound_loosened', 'src/runtime.rs', 'if self.lane < r.partitions && offset < r.stride', 'if self.lane < r.partitions && offset <= r.stride'),
    ('push_double_depth', 'src/runtime.rs', 'self.state.sp += 1;', 'self.state.sp += 2;'),
    ('atomic_add_overwrites', 'src/runtime.rs', '*value = value.wrapping_add(self.state.regs[w.x as usize]);', '*value = self.state.regs[w.x as usize];'),
    ('generated_dispatch_add_is_sub', 'generated/cpu.rs', '9=>ctx.execute_operation("add"', '9=>ctx.execute_operation("sub"'),
    ('rotl_is_rotr', 'src/runtime.rs', '"rotl" => Some(a.rotate_left(b))', '"rotl" => Some(a.rotate_right(b))'),
    ('branch_false_inverted', 'src/runtime.rs', 'if self.state.regs[w.x as usize] == 0 {\n                    self.state.pc = w.y;', 'if self.state.regs[w.x as usize] != 0 {\n                    self.state.pc = w.y;'),
    ('trap_reports_wrong_fault', 'src/runtime.rs', '"trap" => self.fault(FAULT_EXPLICIT_TRAP)', '"trap" => self.fault(FAULT_ILLEGAL_STATE)'),
    ('verifier_spec_flag_flipped', 'generated/verifier.rs', '9=>Some(InstructionSpec{name:"ADD_U32",operation:"add",value_type:ValueType::U32,operands:[OperandKind::Write,OperandKind::Read,OperandKind::Read],types:[ValueType::U32,ValueType::U32,ValueType::U32],pops:0,pushes:0,writes:true,set_zero:true', '9=>Some(InstructionSpec{name:"ADD_U32",operation:"add",value_type:ValueType::U32,operands:[OperandKind::Write,OperandKind::Read,OperandKind::Read],types:[ValueType::U32,ValueType::U32,ValueType::U32],pops:0,pushes:0,writes:true,set_zero:false'),
]


def scratch_copy(root: Path) -> Path:
    work = root / 'khan'
    work.mkdir(parents=True)
    for entry in KHAN.iterdir():
        if entry.name not in ('vm', 'target'):
            (work / entry.name).symlink_to(entry)
    shutil.copytree(VM, work / 'vm', ignore=shutil.ignore_patterns('target', '__pycache__'))
    return work / 'vm'


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--out', type=Path)
    parser.add_argument('--target-dir', help='default: a fresh private directory. Never the shared build directory: Cargo keys workspace-member artifacts by the path relative to the package root, so a mutated copy would share (and leave behind) fingerprints with the real tree')
    parser.add_argument('--only')
    args = parser.parse_args()
    only = set(args.only.split(',')) if args.only else None
    results = []
    with tempfile.TemporaryDirectory(prefix='khan-vm-mutation-') as scratch:
        target_dir = args.target_dir or str(Path(scratch) / 'cargo-target')
        env = {**os.environ, 'CARGO_TARGET_DIR': target_dir, 'CARGO_INCREMENTAL': '0'}
        copy = scratch_copy(Path(scratch) / 'tree')
        # A mutation can only be blamed for a failure if the unmutated copy passes first.
        base = subprocess.run(['cargo', 'test', '--offline', '--no-default-features', '--test', 'opcode_table'], cwd=copy, env=env, capture_output=True, text=True)
        baseline_ok = base.returncode == 0 and 'test result: ok' in base.stdout
        results.append({'name': '(unmutated copy)', 'outcome': 'passed' if baseline_ok else 'FAILED', 'expected': 'passed'})
        for name, relative, old, new in MUTATIONS:
            if only and name not in only:
                continue
            target = copy / relative
            original = (VM / relative).read_text()
            if old not in original:
                results.append({'name': name, 'file': relative, 'outcome': 'pattern-missing', 'expected': 'killed'})
                continue
            target.write_text(original.replace(old, new, 1))
            try:
                run = subprocess.run(['cargo', 'test', '--offline', '--no-default-features', '--test', 'opcode_table'], cwd=copy, env=env, capture_output=True, text=True)
            finally:
                target.write_text(original)
            text = run.stdout + run.stderr
            if 'error[E' in text or 'could not compile' in text:
                outcome = 'compile-error'
            elif run.returncode == 0 and 'test result: ok' in run.stdout:
                outcome = 'SURVIVED'
            else:
                outcome = 'killed'
            failed = sorted({line.split()[1] for line in run.stdout.splitlines() if line.startswith('test ') and line.endswith('FAILED')})
            results.append({'name': name, 'file': relative, 'replaced': old[:120], 'with': new[:120], 'outcome': outcome, 'expected': 'killed', 'failing_tests': failed})
            print(name, outcome, failed, flush=True)
    receipt = {
        'schema_version': 1, 'kind': 'khan-vm-opcode-table-mutation-receipt',
        'scope': 'single behavioural/declaration mutations applied to a private copy of khan/vm; tests/opcode_table.rs must fail on each and pass on the unmutated copy',
        'test_file_sha256': hashlib.sha256((VM / 'tests/opcode_table.rs').read_bytes()).hexdigest(),
        'results': results,
        'all_expected': all(r['outcome'] == r['expected'] for r in results),
    }
    if args.out:
        args.out.write_text(json.dumps(receipt, indent=1) + '\n')
    print(json.dumps({'all_expected': receipt['all_expected'], 'killed': sum(r['outcome'] == 'killed' for r in results), 'total_mutations': len(results) - 1}))
    return 0 if receipt['all_expected'] else 1


if __name__ == '__main__':
    sys.exit(main())
