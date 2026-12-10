#!/usr/bin/env python3
"""Adversarial family execution and admission (P013-T03, ADR-K029).

A family is a set of registered tests that exercise a shipped entry point (khan/web, khan/vm) with hostile input.
Every test must have at least one seeded canary: a registered byte-exact mutation of the production source that the
test must kill by a real assertion failure. `run_adversarial` executes the control tests and every canary and retains
the raw output; `admit_adversarial_runs` re-derives every count and verdict from that raw text and the current source
bytes. A zero, skipped, vacuous, failing, stale or canary-surviving required execution refuses admission. Nothing here
qualifies a criterion, a task or a profile; it is not an authentication of the runner or host."""
from __future__ import annotations
import json
import os
import platform
import re
import shutil
import sys
import tempfile
from pathlib import Path
from conformance import run_process
from evidence import (EvidenceError, ENVIRONMENTS, IDENTITY_FIELDS, MAX_BYTES, canonical, digest, discover_source_closure, lint_text, no_boolean_verified,
                      node_command, parse_node_execution, parse_rust_execution, read_bounded, read_json, require, source_path, validate_tool_version)

ADVERSARIAL_CONTRACT = 'evidence/web/registry/adversarial-contract-v1.json'
ADVERSARIAL_RUNS = 'evidence/web/registry/adversarial-runs-v1.json'
ACCOUNTING = ('discovered', 'executed', 'passed', 'failed', 'skipped', 'vacuous')
NODE_TREE = ('web', 'vm/web', 'vm/generated')
RUNNERS = {'node', 'cargo-vm'}
TEST_FIELDS = {'id', 'criterion_id', 'source', 'selector', 'entry_point', 'oracle_class', 'environment_class', 'evidence_class', 'test_target'}
CANARY_FIELDS = {'id', 'source', 'needle', 'replacement', 'test_id'}
REAL_ENVIRONMENTS = ('real-browser-hw', 'real-browser-sw')


def load_adversarial_contract(root):
    path = source_path(root, ADVERSARIAL_CONTRACT)
    contract = read_json(path)
    require(contract.get('schema_version') == 1 and contract.get('kind') == 'khan-adversarial-contract', 'adversarial contract schema')
    seen = set()
    for family in contract['families']:
        require(family['runner'] in RUNNERS and family['tests'] and family['canaries'], f'{family["id"]}: family needs a runner, tests and canaries')
        ids = [t['id'] for t in family['tests']]
        require(not seen & set(ids) and len(set(ids)) == len(ids), 'duplicate adversarial test id')
        seen.update(ids)
        for test in family['tests']:
            require(set(test) == TEST_FIELDS and test['environment_class'] in ENVIRONMENTS - set(REAL_ENVIRONMENTS), f'{test["id"]}: test fields/class')
            require((test['test_target'] is None) == (family['runner'] == 'node'), f'{test["id"]}: cargo tests name a test target, node tests do not')
        for canary in family['canaries']:
            require(set(canary) == CANARY_FIELDS and canary['needle'] and canary['needle'] != canary['replacement'] and canary['test_id'] in ids, f'{canary["id"]}: canary fields')
        require({c['test_id'] for c in family['canaries']} == set(ids), f'{family["id"]}: every test needs a canary that targets it')
    return contract, digest(read_bounded(path))


def registry_test_entries(contract):
    entries = []
    for family in contract['families']:
        for test in family['tests']:
            item = {key: test[key] for key in ('id', 'criterion_id', 'source', 'selector', 'entry_point', 'oracle_class', 'environment_class', 'evidence_class', 'test_target')}
            item['method_review'] = 'manual-partial-review'
            item['identity_sha256'] = digest(canonical({k: item[k] for k in IDENTITY_FIELDS}))
            entries.append(item)
    return entries


def mutate_source(raw, canary):
    require(raw.count(canary['needle'].encode()) == 1, f'{canary["id"]}: the registered mutation no longer matches exactly once; review it')
    return raw.replace(canary['needle'].encode(), canary['replacement'].encode(), 1)


def _strip_optional_source(text):
    """vm/Cargo.toml without the optional `khan` path dependency, so a copied tree builds without its parent package."""
    blocks = re.split(r'\n\n+', text.strip('\n'))
    kept = [b for b in blocks if not b.startswith(('[[bin]]', '[[example]]'))]
    lines = '\n\n'.join(kept).split('\n')
    return '\n'.join(line for line in lines if 'dep:khan' not in line and not line.startswith('khan =')) + '\n'


def _cargo_command(cargo, manifest, test, extra):
    return [cargo, 'test', '--offline', *(() if extra == 'copy' else ('--locked',)), '--manifest-path', str(manifest), '--test', test['test_target'], test['selector'], '--', '--exact']


def _capture(command):
    result = run_process(command, timeout=60, output_limit=MAX_BYTES)
    return {'command': command, 'stdout': result['stdout'], 'stderr': result['stderr'], 'exit_code': result['returncode'], 'termination': result['termination']}


def _tools(runner):
    names = ['node'] if runner == 'node' else ['cargo', 'rustc']
    found = {}
    for name in names:
        path = shutil.which(name)
        require(path is not None, f'{name} unavailable')
        version = _capture([path, '--version'])
        require(version['exit_code'] == 0 and version['termination'] == 'exited', f'{name} --version failed')
        validate_tool_version(name, version['stdout'].encode())
        found[name] = {'path': str(Path(path).absolute()), 'version': version['stdout'].strip()}
    return found


def _pins(root, contract):
    paths = {ADVERSARIAL_CONTRACT: None}
    for family in contract['families']:
        paths.update({t['source']: None for t in family['tests']})
        paths.update({c['source']: None for c in family['canaries']})
        paths.update({p: None for p in family.get('pins', [])})
    return {path: digest(read_bounded(source_path(root, path))) for path in sorted(paths) if path != ADVERSARIAL_CONTRACT}


def _copied_tree(root, family, temp):
    if family['runner'] == 'node':
        for folder in NODE_TREE:
            shutil.copytree(Path(root) / folder, temp / folder, ignore=shutil.ignore_patterns('node_modules', '__pycache__', 'target'))
        return temp
    vm = temp / 'vm'
    vm.mkdir()
    for folder in ('src', 'tests', 'generated'):
        # src/main.rs is the `source`-feature binary: auto-discovery would build it without the optional parent package.
        shutil.copytree(Path(root) / 'vm' / folder, vm / folder, ignore=shutil.ignore_patterns('main.rs') if folder == 'src' else None)
    shutil.copyfile(Path(root) / 'vm/Cargo.lock', vm / 'Cargo.lock')
    (vm / 'Cargo.toml').write_text(_strip_optional_source((Path(root) / 'vm/Cargo.toml').read_text()))
    return temp


def run_adversarial(root, destination):
    """Execute every control test and canary; retain raw output. A failing control or surviving canary is retained, not hidden."""
    root = Path(root).resolve()
    contract, contract_sha = load_adversarial_contract(root)
    record = {'schema_version': 1, 'kind': 'khan-adversarial-runs', 'contract': {'path': ADVERSARIAL_CONTRACT, 'sha256': contract_sha},
              'environment': {'os': platform.platform(), 'arch': platform.machine(), 'source_root': str(root), 'tools': {}}, 'inputs': _pins(root, contract),
              'families': [], 'publication_authorized': False}
    for family in contract['families']:
        tools = _tools(family['runner'])
        record['environment']['tools'].update(tools)
        entry = {'id': family['id'], 'runner': family['runner'], 'tests': [], 'canaries': []}
        for test in family['tests']:
            if family['runner'] == 'node':
                run = _capture(node_command(tools['node']['path'], test, root))
                entry['tests'].append({'id': test['id'], 'execution': run})
            else:
                command = _cargo_command(tools['cargo']['path'], root / 'vm/Cargo.toml', test, 'real')
                listing = _capture(command + ['--list'])
                entry['tests'].append({'id': test['id'], 'discovery': listing, 'execution': _capture(command + ['--nocapture'])})
        for canary in family['canaries']:
            test = next(t for t in family['tests'] if t['id'] == canary['test_id'])
            original = read_bounded(source_path(root, canary['source']))
            mutant = mutate_source(original, canary)
            with tempfile.TemporaryDirectory(prefix='khan-adversarial-') as name:
                copied = _copied_tree(root, family, Path(name))
                (copied / canary['source']).write_bytes(mutant)
                if family['runner'] == 'node':
                    command = node_command(tools['node']['path'], test, copied)
                else:
                    command = _cargo_command(tools['cargo']['path'], copied / 'vm/Cargo.toml', test, 'copy') + ['--nocapture']
                run = _capture(command)
                run['source_root'] = str(copied)
            entry['canaries'].append({'id': canary['id'], 'test_id': test['id'], 'original_sha256': digest(original), 'mutant_sha256': digest(mutant), 'execution': run})
        record['families'].append(entry)
    Path(destination).write_text(json.dumps(record, indent=2, sort_keys=True) + '\n')
    return record


def _node_failure(text, selector):
    """The named Node test failed by a real assertion, not by a setup, import or syntax error."""
    require(text.startswith('TAP version 13\n'), 'Node TAP header required')
    outcomes = re.findall(r'^(ok|not ok) (\d+) - (.+)$', text, re.M)
    require(len(outcomes) == 1 and outcomes[0][0] == 'not ok' and outcomes[0][2].split(' # SKIP', 1)[0] == selector, 'canary run did not fail the named test')
    require(re.search(r"^\s+code: ['\"]?ERR_ASSERTION['\"]?\s*$", text, re.M) and re.search(r"^\s+failureType: ['\"]?testCodeFailure['\"]?\s*$", text, re.M), 'canary failure is not an assertion failure')


def _cargo_failure(text, stderr, selector, test):
    """The named test panicked inside the registered test file on an expectation, not on a compile error or a setup unwrap."""
    require(parse_rust_execution(text, selector) == 'failed', 'canary run did not fail the named test')
    panics = re.findall(r'panicked at ' + re.escape(test['source'].removeprefix('vm/')) + r':\d+:\d+:\n([^\n]*)', stderr)
    require(len(panics) == 1 and not panics[0].startswith(('called `Result::unwrap()`', 'called `Option::unwrap()`')), 'canary failure is not an expectation failure in the registered test file')


def admit_adversarial_runs(record, contract, contract_sha, root):
    no_boolean_verified(record)
    require(isinstance(record, dict) and set(record) == {'schema_version', 'kind', 'contract', 'environment', 'inputs', 'families', 'publication_authorized'}, 'adversarial run fields')
    require(record['schema_version'] == 1 and record['kind'] == 'khan-adversarial-runs' and record['publication_authorized'] is False, 'adversarial run schema')
    require(record['contract'] == {'path': ADVERSARIAL_CONTRACT, 'sha256': contract_sha}, 'adversarial run was recorded against a different contract')
    current = _pins(root, contract)
    changed = sorted(path for path in set(current) | set(record['inputs']) if current.get(path) != record['inputs'].get(path))
    require(not changed, f'adversarial evidence is stale: pinned inputs changed {changed[:4]}')
    require([f['id'] for f in record['families']] == [f['id'] for f in contract['families']], 'adversarial run families differ from the contract')
    tools = record['environment']['tools']
    counts = dict.fromkeys(ACCOUNTING, 0)
    families = {}
    for family, run in zip(contract['families'], record['families']):
        require(run['runner'] == family['runner'] and [t['id'] for t in run['tests']] == [t['id'] for t in family['tests']], f'{family["id"]}: missing or reordered test execution')
        mine = dict.fromkeys(ACCOUNTING, 0)
        for test, result in zip(family['tests'], run['tests']):
            execution = result['execution']
            require(execution['termination'] == 'exited' and type(execution['exit_code']) is int, f'{test["id"]}: process did not exit normally')
            if family['runner'] == 'node':
                require(execution['command'] == node_command(tools['node']['path'], test, record['environment']['source_root']), f'{test["id"]}: command does not bind the registered selector')
                outcome = parse_node_execution(execution['stdout'], test['selector'])
            else:
                expected = _cargo_command(tools['cargo']['path'], Path(record['environment']['source_root']) / 'vm/Cargo.toml', test, 'real')
                require(execution['command'] == expected + ['--nocapture'] and result['discovery']['command'] == expected + ['--list'], f'{test["id"]}: command does not bind the registered selector')
                require(result['discovery']['exit_code'] == 0 and re.findall(r'^(.+): test$', result['discovery']['stdout'], re.M) == [test['selector']], f'{test["id"]}: exact test discovery required')
                outcome = parse_rust_execution(execution['stdout'], test['selector'])
            require(execution['exit_code'] == (0 if outcome != 'failed' else (1 if family['runner'] == 'node' else 101)), f'{test["id"]}: exit status disagrees with the framework outcome')
            mine['discovered'] += 1
            mine['skipped' if outcome == 'skipped' else 'executed'] += 1
            if outcome != 'skipped':
                mine[outcome] += 1
            source = read_bounded(source_path(root, test['source'])).decode()
            if lint_text(source):
                mine['vacuous'] += 1
        killed = {}
        for canary in family['canaries']:
            results = [c for c in run['canaries'] if c['id'] == canary['id']]
            require(len(results) == 1 and results[0]['test_id'] == canary['test_id'], f'{canary["id"]}: canary execution missing')
            result = results[0]
            original = read_bounded(source_path(root, canary['source']))
            require(result['original_sha256'] == digest(original) and result['mutant_sha256'] == digest(mutate_source(original, canary)), f'{canary["id"]}: canary bytes differ from the registered mutation')
            execution = result['execution']
            require(execution['termination'] == 'exited' and type(execution['exit_code']) is int and execution['exit_code'] != 0, f'{canary["id"]}: canary did not run to a failing exit')
            require(Path(execution['source_root']).is_absolute() and execution['source_root'] != record['environment']['source_root'], f'{canary["id"]}: canary needs a distinct copied source root')
            test = next(t for t in family['tests'] if t['id'] == canary['test_id'])
            if family['runner'] == 'node':
                require(execution['command'] == node_command(tools['node']['path'], test, execution['source_root']), f'{canary["id"]}: canary command mismatch')
                _node_failure(execution['stdout'], test['selector'])
            else:
                expected = _cargo_command(tools['cargo']['path'], Path(execution['source_root']) / 'vm/Cargo.toml', test, 'copy') + ['--nocapture']
                require(execution['command'] == expected, f'{canary["id"]}: canary command mismatch')
                _cargo_failure(execution['stdout'], execution['stderr'], test['selector'], test)
            killed[canary['test_id']] = killed.get(canary['test_id'], 0) + 1
        mine['vacuous'] += sum(1 for t in family['tests'] if t['id'] not in killed)
        require(mine['executed'] > 0 and not (mine['skipped'] or mine['vacuous'] or mine['failed']) and mine['passed'] == mine['executed'] == mine['discovered'],
                f'{family["id"]}: required execution unsupported (zero, skipped, vacuous, failed or canary-less): {mine}')
        families[family['id']] = mine
        for name in ACCOUNTING:
            counts[name] += mine[name]
    return {'admission': 'accepted-local-evidence', 'criterion_state': 'not-qualified', 'profile_state': 'experimental', 'counts': counts, 'families': families,
            'canaries': {'seed': 'registered-byte-exact', 'killed': sum(len(f['canaries']) for f in record['families']), 'survived': 0},
            'limitations': ['Structural and digest validation is not authentication of the runner or host.',
                            'GPU families run on the instrumented fake adapter (E-model); they say nothing about a physical device.',
                            'A killed canary shows the test detects that mutation, not that every defect of the property is covered.',
                            'No criterion, task, profile or release is marked verified.']}


def validate_adversarial_evidence(root, registry):
    pins = registry.get('adversarial')
    require(isinstance(pins, dict) and set(pins) == {'contract', 'runs'}, 'registry must pin the adversarial contract and runs')
    contract, contract_sha = load_adversarial_contract(root)
    require(pins['contract'] == {'path': ADVERSARIAL_CONTRACT, 'sha256': contract_sha}, 'adversarial contract digest differs from the registry pin')
    raw = read_bounded(source_path(root, ADVERSARIAL_RUNS))
    require(pins['runs'] == {'path': ADVERSARIAL_RUNS, 'sha256': digest(raw)}, 'adversarial run digest differs from the registry pin')
    verdict = admit_adversarial_runs(read_json(source_path(root, ADVERSARIAL_RUNS)), contract, contract_sha, root)
    expected = {t['id']: t for t in registry_test_entries(contract)}
    require({t['id']: t for t in registry['tests'] if t['id'] in expected} == expected, 'registry adversarial tests differ from the contract')
    return verdict


def refresh_adversarial_registry(root):
    """Pin the contract and retained runs and derive registry rows; never marks anything verified."""
    root = Path(root)
    contract, contract_sha = load_adversarial_contract(root)
    runs = read_bounded(source_path(root, ADVERSARIAL_RUNS))
    registry_path = root / 'evidence/registry.json'
    before = registry_path.read_bytes()
    registry = json.loads(before)
    registered = {t['id']: t for t in registry['tests']}
    for entry in registry_test_entries(contract):
        require(registered.setdefault(entry['id'], entry) == entry, f'{entry["id"]}: a registered test identity cannot change')
        if entry not in registry['tests']:
            registry['tests'].append(entry)
    for criterion in registry['criteria']:
        criterion['test_ids'] = [t['id'] for t in registry['tests'] if t['criterion_id'] == criterion['id']]
        criterion['coverage'] = 'partial' if criterion['test_ids'] else 'unimplemented'
    registry['adversarial'] = {'contract': {'path': ADVERSARIAL_CONTRACT, 'sha256': contract_sha}, 'runs': {'path': ADVERSARIAL_RUNS, 'sha256': digest(runs)}}
    registry['source_closure'] = discover_source_closure(root, registry['tests'])
    after = (json.dumps(registry, indent=2, ensure_ascii=True) + '\n').encode()
    if after != before:
        registry['revision'] += 1
        registry_path.write_bytes((json.dumps(registry, indent=2, ensure_ascii=True) + '\n').encode())
    return {'runs_sha256': digest(runs), 'registry_revision': registry['revision'], 'tests': len(registry['tests'])}


if __name__ == '__main__':
    sys.exit('use `evidence.py run-adversarial` or `evidence.py admit-adversarial`')
