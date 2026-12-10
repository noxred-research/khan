#!/usr/bin/env python3
"""Check the scoped owner/loan calculus and reject its real guard-removal mutant.

Trusted local proof inputs only. This is not a sandbox for arbitrary Lean code.
"""
from pathlib import Path
import argparse
import hashlib
import json
import os
import re
import subprocess
import sys

CORE = Path(__file__).resolve().parents[1]
THEOREMS = {
    'empty_invariant', 'clear_owner_preserves', 'insert_owner_preserves',
    'insert_loan_preserves', 'clear_loan_preserves', 'preservation',
    'empty_finite', 'set_owner_finite', 'set_loan_finite', 'finite_preservation',
    'reach_trans', 'reachable_invariant', 'reachable_finite',
    'clear_loan_reachable', 'loans_cleanup', 'owners_cleanup',
    'cleanup_reaches_empty', 'cleanup_progress', 'reachable_cleanup',
    'unique_live_owners', 'live_owner_for_every_loan', 'exclusive_shared_separation',
}
WITNESSES = {'before_invariant', 'mutant_admits_conflict', 'after_not_invariant'}
TYPED_THEOREMS = {
    'empty_invariant', 'clear_owner_preserves', 'insert_owner_preserves', 'insert_plain_loan_preserves',
    'clear_plain_loan_preserves', 'insert_view_preserves', 'end_view_preserves', 'move_view_preserves',
    'preservation', 'empty_finite', 'set_owner_finite', 'set_view_finite', 'set_loan_finite',
    'finite_preservation', 'reach_trans', 'reachable_invariant', 'reachable_finite', 'end_view_reachable',
    'views_cleanup', 'plain_loans_cleanup', 'owners_cleanup', 'cleanup_reaches_empty', 'cleanup_progress',
    'reachable_cleanup', 'unique_live_owners', 'live_owner_for_every_loan', 'exclusive_shared_separation',
    'view_loan_agreement', 'one_occupant_per_place',
}
CONTROL_THEOREMS = {
    'toBase_loans_equal', 'join_invariant', 'join_shape', 'join_loans', 'join_plan_applies', 'join_finite',
    'join_refl', 'backedge_covers', 'covers_backedge', 'loop_header_fixed', 'loop_invariant_iterated',
    'loop_exit_cleanup',
}
# Extension modules: each is checked after OwnerLoans, imports only checked modules, and has real mutants.
# A mutant is (module, namespace, witness lemmas, final theorem). The final theorem must be the single
# kernel error, an unsolved `False` goal on its own header line.
EXTENSIONS = (
    {'name': 'typed', 'module': 'OwnerLoansTyped', 'namespace': 'OwnerLoans.Typed', 'theorems': TYPED_THEOREMS,
     'mutants': (
         ('OwnerLoansTokenMutant', 'OwnerLoans.Typed.TokenMutant',
          {'before_invariant', 'mutant_admits_token_drop', 'after_not_invariant'},
          'mutant_preserves_dropped_loaned_token'),
         ('OwnerLoansViewMutant', 'OwnerLoans.Typed.ViewMutant',
          {'before_invariant', 'mutant_admits_conflicting_view', 'after_not_invariant'},
          'mutant_preserves_conflicting_view'))},
    {'name': 'control', 'module': 'OwnerLoansControl', 'namespace': 'OwnerLoans.Control', 'theorems': CONTROL_THEOREMS,
     'mutants': (
         ('OwnerLoansJoinMutant', 'OwnerLoans.Control.JoinMutant',
          {'a_invariant', 'b_invariant', 'mutant_admits_join', 'merged_not_invariant'},
          'mutant_join_preserves_invariant'),
         ('OwnerLoansLoopMutant', 'OwnerLoans.Control.LoopMutant',
          {'header_invariant', 'replaced_invariant', 'mutant_accepts_replacement', 'replacement_differs_everywhere'},
          'mutant_backedge_covers'))},
)
PROOF_FILES = ('proofs/toolchain.json', 'proofs/OwnerLoans.lean', 'proofs/OwnerLoansConflictMutant.lean') + tuple(
    f'proofs/{name}.lean' for extension in EXTENSIONS
    for name in (extension['module'], *(mutant[0] for mutant in extension['mutants'])))
HEX = re.compile(r'[0-9a-f]{64}\Z')


def digest(path):
    with Path(path).open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def bounded(path, maximum):
    if not Path(path).is_file() or Path(path).stat().st_size > maximum:
        raise ValueError(f'nonregular or oversized input: {path}')
    return Path(path).read_bytes()


def check_sdk(lean, manifest, pin):
    raw = bounded(manifest, 8 * 1024 * 1024)
    if hashlib.sha256(raw).hexdigest() != pin['sdk_manifest_sha256']:
        raise ValueError('checker SDK manifest differs from recorded publisher extraction')
    identity = json.loads(raw)
    if identity['kind'] != 'khan-private-lean-sdk-identity' or not 0 < len(identity['files']) <= 20000:
        raise ValueError('invalid checker declaration inventory')
    prefix = lean.parent.parent
    if prefix.resolve() != Path(identity['prefix']).resolve() or digest(lean) != pin['executable_sha256']:
        raise ValueError('checker path or executable identity differs')
    for name, expected in identity['files'].items():
        relative = Path(name)
        if relative.is_absolute() or any(part in ('.', '..') for part in relative.parts):
            raise ValueError('unsafe checker inventory path')
        path = prefix / relative
        if path.stat().st_size != expected['size'] or digest(path) != expected['sha256']:
            raise ValueError(f'checker input identity drift: {name}')
    return identity


def invoke(lean, args, output, environment):
    command = [str(lean), '--trust=0', '--json', '--memory=1024', '-DwarningAsError=true', *args]
    result = subprocess.run(command, cwd=CORE.parent, env=environment, capture_output=True, timeout=120)
    if len(result.stdout) + len(result.stderr) > 2 * 1024 * 1024:
        raise ValueError('checker diagnostic budget exceeded')
    output.with_suffix('.stdout').write_bytes(result.stdout)
    output.with_suffix('.stderr').write_bytes(result.stderr)
    messages = [json.loads(line) for line in result.stdout.decode('utf8', 'strict').splitlines() if line.strip()]
    return result, command, messages


def axioms(messages, namespace, required, allowed):
    inventory = {}
    pattern = re.compile(r"'" + re.escape(namespace) + r"\.([^']+)' (?:depends on axioms: \[([^\]]*)\]|does not depend on any axioms)\Z")
    for message in messages:
        match = pattern.fullmatch(message.get('data', ''))
        if match:
            name = match[1]
            if name in inventory:
                raise ValueError(f'duplicate theorem assumption report: {name}')
            dependencies = set(part.strip() for part in (match[2] or '').split(',') if part.strip())
            if not dependencies <= allowed:
                raise ValueError(f'unapproved theorem assumption: {name}: {sorted(dependencies)}')
            inventory[name] = sorted(dependencies)
    if set(inventory) != required:
        raise ValueError('checker did not report every required theorem or witness')
    return inventory


def check_mutant(lean, module, namespace, witnesses, final_theorem, output, environment, allowed):
    path = CORE / f'proofs/{module}.lean'
    source = bounded(path, 1024 * 1024).decode('utf8', 'strict')
    header = re.search(r'^theorem ' + re.escape(final_theorem) + r'\b', source, re.M)
    if not header:
        raise ValueError(f'{module} has no named final preservation attempt')
    final_line = source[:header.start()].count('\n') + 1
    rejected, command, messages = invoke(lean, [str(path)], output / module, environment)
    errors = [message for message in messages if message.get('severity') == 'error']
    warnings = [message for message in messages if message.get('severity') == 'warning']
    if (rejected.returncode != 1 or warnings or len(errors) != 1
            or errors[0].get('pos', {}).get('line') != final_line
            or 'unsolved goals' not in errors[0].get('data', '')
            or '⊢ False' not in errors[0].get('data', '')):
        raise ValueError(f'{module} did not fail specifically at its contradictory final theorem')
    return {'file': f'proofs/{module}.lean', 'exit_code': 1, 'command': command,
            'witnesses': axioms(messages, namespace, witnesses, allowed), 'diagnostic': errors[0]}


def run(lean, sdk_manifest, output):
    pin_path = CORE / 'proofs/toolchain.json'
    pin = json.loads(bounded(pin_path, 16384))
    if pin.get('kind') != 'khan-owner-loans-proof-toolchain' or pin.get('macro_trust_level') != 0:
        raise ValueError('invalid proof checker pin or macro trust policy')
    for field in ('sdk_manifest_sha256', 'executable_sha256', 'archive_sha256'):
        if not HEX.fullmatch(pin[field]):
            raise ValueError('invalid proof identity digest')
    identity = check_sdk(lean, sdk_manifest, pin)
    positive = CORE / 'proofs/OwnerLoans.lean'
    mutant = CORE / 'proofs/OwnerLoansConflictMutant.lean'
    inputs = {name: digest(CORE / name) for name in PROOF_FILES}
    mutant_source = bounded(mutant, 1024 * 1024).decode('utf8', 'strict')
    final_header = re.search(r'^theorem mutant_preserves_conflicting_state\b', mutant_source, re.M)
    if not final_header:
        raise ValueError('mutant has no named preservation attempt')
    final_line = mutant_source[:final_header.start()].count('\n') + 1
    bounded(positive, 1024 * 1024)
    output.mkdir(mode=0o700)
    environment = {key: value for key, value in os.environ.items() if not key.startswith(('LEAN_', 'LD_'))}
    environment['LEAN_PATH'] = ''
    version = subprocess.run([str(lean), '--version'], env=environment, capture_output=True, timeout=10)
    if version.returncode or f'version {pin["version"]},'.encode() not in version.stdout or pin['commit'].encode() not in version.stdout:
        raise ValueError('checker version/commit report mismatch')
    checked, command, messages = invoke(lean, ['-o', str(output / 'OwnerLoans.olean'), str(positive)], output / 'positive', environment)
    if checked.returncode or any(message.get('severity') in ('error', 'warning') for message in messages):
        raise ValueError(f'positive proof failed; inspect {output / "positive.stdout"}')
    allowed = set(pin['allowed_standard_axioms'])
    assumptions = axioms(messages, 'OwnerLoans', THEOREMS, allowed)
    environment['LEAN_PATH'] = str(output)
    rejected, mutant_command, mutant_messages = invoke(lean, [str(mutant)], output / 'mutant', environment)
    errors = [message for message in mutant_messages if message.get('severity') == 'error']
    warnings = [message for message in mutant_messages if message.get('severity') == 'warning']
    if (rejected.returncode != 1 or warnings or len(errors) != 1
            or errors[0].get('pos', {}).get('line') != final_line
            or 'unsolved goals' not in errors[0].get('data', '')
            or '⊢ False' not in errors[0].get('data', '')):
        raise ValueError('mutant did not fail specifically at the contradictory preservation theorem')
    witnesses = axioms(mutant_messages, 'OwnerLoans.ConflictMutant', WITNESSES, allowed)
    extensions = []
    for extension in EXTENSIONS:
        module_path = CORE / f'proofs/{extension["module"]}.lean'
        bounded(module_path, 1024 * 1024)
        environment['LEAN_PATH'] = str(output)
        compiled, module_command, module_messages = invoke(
            lean, ['-o', str(output / f'{extension["module"]}.olean'), str(module_path)],
            output / extension['module'], environment)
        if compiled.returncode or any(message.get('severity') in ('error', 'warning') for message in module_messages):
            raise ValueError(f'{extension["module"]} failed; inspect {output / (extension["module"] + ".stdout")}')
        extensions.append({
            'name': extension['name'], 'file': f'proofs/{extension["module"]}.lean', 'command': module_command,
            'theorems': axioms(module_messages, extension['namespace'], extension['theorems'], allowed),
            'olean_sha256': digest(output / f'{extension["module"]}.olean'),
            'mutants': [check_mutant(lean, module, namespace, names, final, output, environment, allowed)
                        for module, namespace, names, final in extension['mutants']]})
    if any(digest(CORE / name) != value for name, value in inputs.items()):
        raise ValueError('proof input changed during checking')
    check_sdk(lean, sdk_manifest, pin)
    receipt = {
        'schema_version': 1, 'kind': 'khan-scoped-owner-loans-proof',
        'claim_class': 'proved', 'qualification': 'not-qualified',
        'publication_authorized': False, 'macro_trust_level': 0,
        'scope': pin['claim_scope'], 'inputs': inputs,
        'checker': {'path': str(lean), 'version': version.stdout.decode().strip(),
                    'executable_sha256': pin['executable_sha256'],
                    'sdk_manifest_sha256': pin['sdk_manifest_sha256'],
                    'verified_sdk_files': len(identity['files']),
                    'publisher_archive_sha256': pin['archive_sha256'],
                    'independent_signature_verified': False},
        'positive': {'exit_code': 0, 'command': command, 'theorems': assumptions,
                     'olean_sha256': digest(output / 'OwnerLoans.olean')},
        'mutant': {'exit_code': 1, 'command': mutant_command,
                   'witnesses': witnesses, 'diagnostic': errors[0]},
        'extensions': extensions,
        'limitations': ['Compiler/source/runtime refinement is not proved.',
                       'Host dynamic libraries and kernel implementation remain trusted components.',
                       'Not a sandbox for arbitrary Lean code; no global toolchain changes.'],
    }
    (output / 'receipt.json').write_text(json.dumps(receipt, indent=2) + '\n')
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--lean', type=Path, required=True)
    parser.add_argument('--sdk-manifest', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True, help='new private evidence directory')
    args = parser.parse_args()
    try:
        receipt = run(args.lean.resolve(strict=True), args.sdk_manifest, args.output.absolute())
        print(json.dumps({'receipt': str(args.output.absolute() / 'receipt.json'),
                          'proved_theorems': len(receipt['positive']['theorems'])
                          + sum(len(extension['theorems']) for extension in receipt['extensions']),
                          'mutants_killed': 1 + sum(len(extension['mutants']) for extension in receipt['extensions']),
                          'qualification': 'not-qualified'}))
    except (OSError, ValueError, KeyError, TypeError, subprocess.TimeoutExpired) as error:
        print(f'ownership proof gate failed: {error}', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
