#!/usr/bin/env python3
"""Browser evidence matrix: import, account for and invalidate current browser receipts.

The checked-in receipts under evidence/web/<family>/ are runner-authored
observations. This module consumes them without rewriting: it re-derives every
receipt's accounting from itemized rows, pins exact artifact and browser identities,
separates software from hardware adapter classes and writes one versioned matrix
under evidence/web/registry/. Nothing here qualifies a profile, a criterion or a
task, and it is not an authentication of the runner or host.
"""
from __future__ import annotations
import copy
import json
from pathlib import Path
import random
import re
from evidence import EvidenceError, ENVIRONMENTS, IDENTITY_FIELDS, canonical, discover_source_closure, digest, no_boolean_verified, read_bounded, read_json, require, source_path

BROWSER_CONTRACT = 'evidence/web/registry/contract-v1.json'
BROWSER_MATRIX = 'evidence/web/registry/matrix-v1.json'
BROWSER_SEED = 29
ACCOUNTING = ('discovered', 'executed', 'passed', 'failed', 'skipped', 'vacuous')
SOFTWARE_ADAPTERS = {'swiftshader', 'llvmpipe', 'lavapipe', 'softpipe', 'warp'}
UNMEASURED_STATUSES = {'unmeasured', 'adapter-unavailable'}
ADMITTED = 'admitted-local-observation'
STANDARD_OUTCOMES = {'passed': ('passed',), 'failed': ('failed',), 'skipped': ('skipped',)}
POLICY_OUTCOMES = {'passed': ('pass',), 'failed': ('observed-divergence',), 'skipped': ('no-report',)}
BUDGET_OUTCOMES = {'passed': ('within-budget',), 'failed': ('over-budget',), 'skipped': ('unmeasured',)}
BROWSER_PASS_NAMES = ('plain', 'isolated')


def _present(value):
    return value is not None and value != '' and value != [] and value != {}


def _dig(value, path):
    for part in path.split('.'):
        require(isinstance(value, dict) and part in value, f'missing field: {path}')
        value = value[part]
    return value


def _identity(value):
    return value if isinstance(value, str) else digest(canonical(value))


def _outcome(value, vocabulary):
    for outcome, names in vocabulary.items():
        if value in names:
            return outcome
    raise EvidenceError(f'unknown row status: {value!r}')


def _declared(label, declared, derived):
    require(isinstance(declared, dict), f'{label}: declared counts missing')
    for name, value in derived.items():
        require(type(declared.get(name)) is int and declared[name] == value, f'{label}: declared {name} disagrees with itemized rows')


def _pass_status(label, section, failed):
    expected = 'observed-with-failures' if failed else 'observed-all-passed'
    require(section.get('status') == expected, f'{label}: pass status disagrees with itemized rows')
    if 'failures' in section:
        require(isinstance(section['failures'], list) and len(section['failures']) == failed, f'{label}: failure list disagrees with itemized rows')


def _tally(rows):
    counts = {'passed': 0, 'failed': 0, 'skipped': 0}
    for _, outcome, _, _ in rows:
        counts[outcome] += 1
    return counts


def _isolation(label, name, section):
    require(section.get('cross_origin_isolated') is (name == 'isolated'), f'{label}: cross-origin isolation state disagrees with pass name')


def _rows_cpu(receipt, context):
    rows = []
    require(set(receipt['passes']) == set(BROWSER_PASS_NAMES), 'cpu receipt passes')
    for name in BROWSER_PASS_NAMES:
        section = receipt['passes'][name]
        _isolation(name, name, section)
        mine = []
        for case in section['cases']:
            require(case['direct'] != 'passed' or case['mismatches'] == [], f'{name}/{case["id"]}: passed case records mismatches')
            for side in ('direct', 'worker'):
                mine.append((f'{name}/lexical/{case["id"]}/{side}', _outcome(case[side], STANDARD_OUTCOMES), 'lexical-case', case))
        for mutant in section['mutants']:
            outcome = _outcome(mutant['status'], STANDARD_OUTCOMES)
            require(outcome != 'passed' or (mutant['loader'] == 'refused' and mutant['engine_validates_mutant'] is True), f'{name}/{mutant["id"]}: mutant passed without a loader refusal of an engine-valid mutant')
            mine.append((f'{name}/mutant/{mutant["id"]}', outcome, 'mutant', mutant))
        for feature, selection in section['selection'].items():
            admission = selection['engine_admission'].get('mvp')
            mine.append((f'{name}/selection/{feature}/real', 'passed' if selection['real_selection'] == selection['selected_by_probes'] else 'failed', 'selection', selection))
            mine.append((f'{name}/selection/{feature}/forced-scalar', 'passed' if selection['forced_scalar'] == 'mvp' and admission == {'validates': True, 'instantiates': True} else 'failed', 'selection', selection))
        tally = _tally(mine)
        cases = section['cases']
        _declared(name, section['counts'], {'passed': tally['passed'], 'failed': tally['failed'], 'cells': len(mine), 'lexical_cases': len(cases), 'worker_cells': len(cases),
                                            'lexical_direct_passed': sum(c['direct'] == 'passed' for c in cases), 'lexical_worker_passed': sum(c['worker'] == 'passed' for c in cases)})
        _pass_status(name, section, tally['failed'])
        rows += mine
    return rows


def _rows_scenarios(receipt, context):
    rows = []
    require(set(receipt['passes']) == set(BROWSER_PASS_NAMES), 'scenario receipt passes')
    for name in BROWSER_PASS_NAMES:
        section = receipt['passes'][name]
        _isolation(name, name, section)
        mine = [(f'{name}/{s["id"]}', _outcome(s['status'], STANDARD_OUTCOMES), 'scenario', s) for s in section['scenarios']]
        tally = _tally(mine)
        _declared(name, section['counts'], {'passed': tally['passed'], 'failed': tally['failed'], 'cells': len(mine)})
        _pass_status(name, section, tally['failed'])
        rows += mine
    return rows


def _rows_bundlers(receipt, context):
    rows = []
    require(set(receipt['passes']) == set(BROWSER_PASS_NAMES), 'bundler receipt passes')
    for name in BROWSER_PASS_NAMES:
        section = receipt['passes'][name]
        _isolation(name, name, section)
        total = {'passed': 0, 'failed': 0, 'cells': 0}
        for bundler, result in section['bundlers'].items():
            mine = [(f'{name}/{bundler}/{s["id"]}', _outcome(s['status'], STANDARD_OUTCOMES), 'scenario', s) for s in result['scenarios']]
            tally = _tally(mine)
            _declared(f'{name}/{bundler}', result['counts'], {'passed': tally['passed'], 'failed': tally['failed'], 'cells': len(mine)})
            _pass_status(f'{name}/{bundler}', result, tally['failed'])
            total = {'passed': total['passed'] + tally['passed'], 'failed': total['failed'] + tally['failed'], 'cells': total['cells'] + len(mine)}
            rows += mine
        _declared(name, section['counts'], total)
        _pass_status(name, section, total['failed'])
    return rows


def _rows_offline(receipt, context):
    require(len(receipt['passes']) == 1, 'offline receipt needs exactly one pass')
    (label, section), = receipt['passes'].items()
    require(section.get('cross_origin_isolated') is False, 'offline pass must be the non-isolated document')
    mine = []
    checks = {'checks': 0, 'checks_passed': 0, 'checks_failed': 0}
    for scenario in section['scenarios']:
        outcome = _outcome(scenario['status'], STANDARD_OUTCOMES)
        flags = [check['ok'] for check in scenario.get('checks', [])]
        require(all(type(flag) is bool for flag in flags), f'{scenario["id"]}: check verdicts must be booleans')
        require(outcome != 'passed' or all(flags), f'{scenario["id"]}: passed scenario contains a failed check')
        checks['checks'] += len(flags); checks['checks_passed'] += sum(flags); checks['checks_failed'] += len(flags) - sum(flags)
        mine.append((f'run/{scenario["id"]}', outcome, 'scenario', scenario))
    tally = _tally(mine)
    _declared(label, section['counts'], {'passed': tally['passed'], 'failed': tally['failed'], 'cells': len(mine), **checks})
    _pass_status(label, section, tally['failed'])
    return mine


def _rows_policy(receipt, context):
    policies = {item['id']: item for item in context['index']['policies']}
    rows = []
    for variant in receipt['variants']:
        outcome = _outcome(variant['status'], POLICY_OUTCOMES)
        listed = policies.get(variant['id'])
        require(listed is not None and listed['file_sha256'] == variant['policy_file_sha256'] and listed['policy_hash'] == variant['policy_hash'], f'{variant["id"]}: policy identity differs from the index')
        shipped = Path(context['root']) / 'web/qualification/policies' / variant['policy_file']
        require(digest(read_bounded(shipped)) == variant['policy_file_sha256'], f'{variant["id"]}: policy bytes differ from the shipped policy file')
        require(outcome != 'passed' or (variant['divergences'] == [] and variant['served_headers_match_policy'] is True and variant['page_observed_headers_match_policy'] is True), f'{variant["id"]}: passed variant records a divergence')
        rows.append((variant['id'], outcome, 'variant', variant))
    tally = _tally(rows)
    _declared('policy', receipt['counts'], {'pass': tally['passed'], 'observed-divergence': tally['failed'], 'no-report': tally['skipped'], 'variants': len(rows)})
    expected = 'partially-measured' if tally['skipped'] else 'observed-with-divergences' if tally['failed'] else 'observed-all-passed'
    require(tally['skipped'] < len(rows) and receipt['status'] == expected, 'policy status disagrees with itemized variants')
    return rows


def _rows_budgets(receipt, context):
    rows = []
    sections = [(name, receipt['passes'][name]) for name in BROWSER_PASS_NAMES] + [('hidden_tab', receipt['hidden_tab']), ('offline', receipt['offline'])]
    require(set(receipt['passes']) == set(BROWSER_PASS_NAMES), 'budget receipt passes')
    for name, section in sections:
        for row in section['rows']:
            rows.append((f'{name}/{row["id"]}', _outcome(row['verdict'], BUDGET_OUTCOMES), 'budget', row))
    entry = context['entry']
    tally = {'within-budget': 0, 'over-budget': 0, 'unmeasured': 0}
    for _, outcome, _, row in rows:
        tally[row['verdict']] += 1
    require(entry.get('verdicts') == tally, 'index budget verdicts disagree with itemized rows')
    require(all(row['threshold'] is not None for _, _, _, row in rows), 'budget rows must carry their declared threshold')
    return rows


def _rows_webgpu(receipt, context):
    rows = []
    for row in receipt['rows']:
        bare = any(row['id'].endswith(suffix) for suffix in context['spec']['bare_row_suffixes'])
        rows.append((f'{row["family"]}/{row["id"]}', _outcome(row['status'], STANDARD_OUTCOMES), 'bare' if bare else row['family'], row))
    by_family = {}
    for _, outcome, _, row in rows:
        by_family.setdefault(row['family'], {'passed': 0, 'failed': 0})
        if outcome in ('passed', 'failed'):
            by_family[row['family']][outcome] += 1
    require(receipt['counts'] == by_family, 'declared per-family counts disagree with itemized rows')
    failed = sum(item['failed'] for item in by_family.values())
    require(isinstance(receipt['failures'], list) and len(receipt['failures']) == failed, 'failure list disagrees with itemized rows')
    require(receipt['status'] == ('observed-with-failures' if failed else 'observed-all-passed'), 'receipt status disagrees with itemized rows')
    for refusal in receipt['typed_refusals']:
        _outcome(refusal['status'], STANDARD_OUTCOMES)
    return rows


ROW_EXTRACTORS = {'cpu': _rows_cpu, 'scenarios': _rows_scenarios, 'bundlers': _rows_bundlers, 'offline': _rows_offline, 'policy': _rows_policy, 'budgets': _rows_budgets, 'webgpu': _rows_webgpu}


def _observed(spec, cls, row):
    alternatives = spec['observation'][cls]
    return any(all(_present(row.get(key)) for key in keys) for keys in alternatives)


def _adapter_class(receipt):
    adapter = receipt['adapter']
    kind = receipt['adapter_kind']
    if kind == 'unavailable':
        require(adapter.get('available') is False and _present(adapter.get('reason')), 'unavailable adapter must carry an observed reason')
        return None
    require(adapter.get('available') is True, 'adapter availability disagrees with its kind')
    software = adapter.get('isFallbackAdapter') is True or str(adapter.get('architecture', '')).lower() in SOFTWARE_ADAPTERS
    if kind == 'sw-adapter':
        require(software, 'software-adapter label requires a fallback or software architecture')
        return 'real-browser-sw'
    require(kind == 'hardware-or-driver-reported', 'unknown adapter kind')
    require(not software, 'hardware label contradicts a fallback or software adapter')
    require(_present(adapter.get('vendor')) and _present(adapter.get('architecture')), 'hardware class requires reported vendor and architecture')
    return 'real-browser-hw'


def _flags(receipt):
    if isinstance(receipt.get('flags'), list):
        return {'run': list(receipt['flags'])}
    found = {}
    for name, section in (receipt.get('passes') or {}).items():
        if isinstance(section, dict) and isinstance(section.get('flags'), list):
            found[name] = list(section['flags'])
    if isinstance(receipt.get('browser'), dict) and isinstance(receipt['browser'].get('flags'), list):
        found['run'] = list(receipt['browser']['flags'])
    return found


def _normalized_flag(flag):
    flag = re.sub(r'(--user-data-dir=).*', r'\1<profile>', flag)
    flag = re.sub(r'(--proxy-server=http://127\.0\.0\.1:)\d+', r'\1PORT', flag)
    return '<tmp>' if flag.startswith('/tmp/') else flag


def import_browser_receipt(spec, receipt, entry, index, root, *, sidecar=None):
    """Admit one parsed receipt against its frozen family contract; malformed structure is a rejection, not a crash."""
    try:
        return _import_browser_receipt(spec, receipt, entry, index, root, sidecar=sidecar)
    except EvidenceError:
        raise
    except (KeyError, TypeError, AttributeError, IndexError, StopIteration, ValueError) as error:
        raise EvidenceError(f'malformed browser receipt: {error!r}') from error


def _import_browser_receipt(spec, receipt, entry, index, root, *, sidecar=None):
    no_boolean_verified(receipt)
    require(isinstance(receipt, dict) and receipt.get('schema_version') == 1 and receipt.get('kind') == spec['receipt_kind'], 'receipt schema/kind')
    require(receipt['profile_id'] == entry['profile_id'], 'receipt profile differs from its index entry')
    require(receipt.get('qualification') == 'not-qualified' and receipt.get('publication_authorized') is False, 'receipt must remain not-qualified and unpublished')
    require(receipt['status'] == entry['status'], 'receipt status differs from its index entry')
    engine, host = receipt['engine'], receipt['host']
    require(all(isinstance(engine.get(k), str) and engine[k] for k in ('family', 'source', 'executable')) and all(isinstance(host.get(k), str) and host[k] for k in ('os', 'kernel', 'arch', 'display')), 'engine and host identity required')
    shown = engine.get('version_output') or engine['source']
    require(entry['engine'] == shown, 'index engine label differs from the receipt engine identity')
    status = receipt['status']
    record = {'profile_id': entry['profile_id'], 'status': status, 'measured_at_utc': receipt['measured_at_utc'],
              'engine': {k: engine.get(k) for k in ('family', 'source', 'executable', 'version_output')}, 'host': {k: host[k] for k in ('os', 'kernel', 'arch', 'display')},
              'flags': _flags(receipt), 'artifacts': {}, 'adapter': None}
    for name, paths in spec['artifacts'].items():
        if 'receipt' in paths and status not in UNMEASURED_STATUSES:
            value = _identity(_dig(receipt, paths['receipt']))
            record['artifacts'][name] = value
            if 'index' in paths:
                require(_identity(_dig(index, paths['index'])) == value, f'artifact {name} differs between receipt and index')
            if 'file' in paths:
                require(value == digest(read_bounded(source_path(root, paths['file']))), f'artifact {name} differs from the current {paths["file"]} bytes')
    if status in UNMEASURED_STATUSES:
        reason = receipt.get('reason') or (receipt.get('adapter') or {}).get('reason') or next((s.get('reason') for s in (receipt.get('passes') or {}).values() if isinstance(s, dict) and s.get('reason')), None)
        require(_present(reason) and not receipt.get('counts') and not receipt.get('rows'), 'unmeasured receipt needs an observed reason and no results')
        if spec['environment_class'] == 'adapter-derived' and status == 'adapter-unavailable':
            _adapter_class(receipt)
            require(receipt['typed_refusals'] and all(_outcome(r['status'], STANDARD_OUTCOMES) == 'passed' for r in receipt['typed_refusals']), 'an unavailable adapter must record only passing typed refusals')
            record['adapter'] = {'kind': 'unavailable', 'reason': receipt['adapter']['reason'], 'typed_refusals_passed': len(receipt['typed_refusals'])}
        record.update(state='unsupported', environment_class=None, counts=dict.fromkeys(ACCOUNTING, 0), rows_sha256=None, failed_rows=[], skipped_rows=[], vacuous_rows=[], reason=reason)
        return record
    rows = ROW_EXTRACTORS[spec['extractor']](receipt, {'spec': spec, 'index': index, 'entry': entry, 'root': root})
    keys = [row[0] for row in rows]
    require(len(set(keys)) == len(keys), 'duplicate itemized row')
    require(sorted(keys) == sorted(spec['required_rows']), 'itemized rows differ from the frozen denominator')
    final = []
    for key, outcome, cls, row in rows:
        final.append((key, 'vacuous' if outcome == 'passed' and not _observed(spec, cls, row) else outcome))
    counts = dict.fromkeys(ACCOUNTING, 0)
    counts['discovered'] = len(final)
    for _, outcome in final:
        counts['skipped' if outcome == 'skipped' else 'executed'] += 1
        if outcome != 'skipped':
            counts[outcome] += 1
    require(counts['discovered'] == counts['executed'] + counts['skipped'] and counts['executed'] == counts['passed'] + counts['failed'] + counts['vacuous'], 'accounting identities violated')
    require(counts['vacuous'] == 0, f'vacuous required execution (a passing row records no observation): {sorted(k for k, o in final if o == "vacuous")[:3]}')
    if spec['environment_class'] == 'adapter-derived':
        environment_class = _adapter_class(receipt)
        adapter = receipt['adapter']
        record['adapter'] = {'kind': receipt['adapter_kind'], 'vendor': adapter.get('vendor'), 'architecture': adapter.get('architecture'), 'isFallbackAdapter': adapter.get('isFallbackAdapter'), 'limits': adapter.get('limits')}
        require(receipt['experimental'] is True or not any(f.startswith('--enable-unsafe-webgpu') for f in receipt['flags']), 'a run needing a WebGPU flag must be experimental')
        record['experimental'] = receipt['experimental']
    else:
        environment_class = spec['environment_class']
    if counts['executed'] == 0:
        state = 'unsupported'
    elif counts['failed']:
        state = 'observed-failures'
    elif counts['skipped'] or counts['vacuous']:
        state = 'partial-observation'
    else:
        state = ADMITTED
    if sidecar is not None:
        require(sidecar.get('kind') == spec['sidecar']['kind'] and sidecar.get('profile_id') == entry['profile_id'], 'sidecar identity')
    record.update(state=state, environment_class=environment_class, counts=counts, rows_sha256=digest(canonical(sorted(final))),
                  failed_rows=sorted(k for k, o in final if o == 'failed'), skipped_rows=sorted(k for k, o in final if o == 'skipped'), vacuous_rows=sorted(k for k, o in final if o == 'vacuous'))
    return record


def load_browser_contract(root):
    path = source_path(root, BROWSER_CONTRACT)
    contract = read_json(path)
    require(contract.get('schema_version') == 1 and contract.get('kind') == 'khan-browser-evidence-contract', 'browser contract schema')
    require(len({f['id'] for f in contract['families']}) == len(contract['families']), 'duplicate browser family')
    for spec in contract['families']:
        require(spec['extractor'] in ROW_EXTRACTORS and len(set(spec['required_rows'])) == len(spec['required_rows']), 'browser family contract')
        require(spec['environment_class'] in ENVIRONMENTS | {'adapter-derived'}, 'browser family environment class')
    ids = [t['id'] for t in contract['tests']]
    fields = {'id', 'family', 'environment_class', 'criterion_id', 'source', 'selector', 'entry_point', 'oracle_class'}
    require(len(set(ids)) == len(ids) and all(set(t) == fields and t['environment_class'] in ENVIRONMENTS for t in contract['tests']), 'browser contract tests')
    require(all(t['family'] is None or t['family'] in {f['id'] for f in contract['families']} for t in contract['tests']), 'browser contract test family')
    return contract, digest(read_bounded(path))


def _family_receipts(root, spec):
    directory = Path(root) / spec['directory']
    index_path = source_path(root, f'{spec["directory"]}/index.json')
    index = read_json(index_path)
    require(index.get('kind') == spec['index_kind'] and index.get('qualification') == 'not-qualified' and index.get('publication_authorized') is False, f'{spec["id"]}: index schema/qualification')
    listed = [entry['file'] for entry in index['receipts']]
    require(len(set(listed)) == len(listed), f'{spec["id"]}: duplicate receipt entry')
    present = sorted(p.name for p in directory.glob('*.json') if p.name != 'index.json' and not p.name.endswith('.samples.json'))
    require(sorted(listed) == present, f'{spec["id"]}: receipt files differ from the index (missing or unindexed receipt)')
    return index, digest(read_bounded(index_path))


def build_browser_matrix(root, contract=None, contract_sha=None):
    """Import every current receipt. Deterministic: same bytes produce the same matrix."""
    root = Path(root)
    if contract is None:
        contract, contract_sha = load_browser_contract(root)
    families, gates, identities = [], {}, {}
    for spec in contract['families']:
        index, index_sha = _family_receipts(root, spec)
        records = []
        for entry in index['receipts']:
            path = source_path(root, f'{spec["directory"]}/{entry["file"]}')
            raw = read_bounded(path)
            sidecar = None
            side = None
            if 'sidecar' in spec:
                side_path = path.with_name(path.name[:-len('.json')] + spec['sidecar']['suffix'])
                side_raw = read_bounded(side_path)
                sidecar = read_json(side_path)
                side = {'path': f'{spec["directory"]}/{side_path.name}', 'sha256': digest(side_raw), 'size_bytes': len(side_raw)}
            record = import_browser_receipt(spec, read_json(path), entry, index, root, sidecar=sidecar)
            record.update(file=f'{spec["directory"]}/{entry["file"]}', sha256=digest(raw), size_bytes=len(raw))
            if side:
                record['sidecar'] = side
            records.append(record)
            identity = (record['engine']['family'], record['engine']['source'], record['engine']['executable'], record['engine']['version_output'], record['host']['os'], record['host']['arch'])
            require(identities.setdefault(record['profile_id'], identity) == identity, f'{record["profile_id"]}: browser/host identity differs between families')
        for gate in index.get('unmeasured_gates', []):
            item = gates.setdefault(gate['id'], {'id': gate['id'], 'reasons': [], 'families': []})
            if gate['reason'] not in item['reasons']:
                item['reasons'].append(gate['reason'])
            item['families'].append(spec['id'])
        families.append({'id': spec['id'], 'directory': spec['directory'], 'index': {'path': f'{spec["directory"]}/index.json', 'sha256': index_sha}, 'denominator_sha256': digest(canonical(sorted(spec['required_rows']))),
                         'tests': [t['id'] for t in contract['tests'] if t['family'] == spec['id']], 'receipts': records})
    missing = [gate for gate in contract['required_unmeasured'] if gate not in gates]
    require(not missing, f'required unmeasured environments are not explicit: {missing}')
    profiles = _profiles(contract, families)
    builds = {}
    for family in families:
        for record in family['receipts']:
            if 'compiler_sha256' in record['artifacts']:
                builds.setdefault(record['artifacts']['compiler_sha256'], set()).add(family['id'])
    matrix = {'schema_version': 1, 'kind': 'khan-browser-evidence-matrix', 'qualification': 'not-qualified', 'publication_authorized': False,
              'contract': {'path': BROWSER_CONTRACT, 'sha256': contract_sha}, 'families': families, 'profiles': profiles,
              'unmeasured_gates': [dict(item, families=sorted(set(item['families']))) for _, item in sorted(gates.items())],
              'contributions': _contributions(contract, families), 'canaries': browser_canaries(root, contract, contract_sha),
              'compiler_builds': [{'sha256': sha, 'families': sorted(ids)} for sha, ids in sorted(builds.items())],
              'limitations': contract['limitations']}
    matrix['historical_views'] = [{'path': item['path'], 'sha256': digest(read_bounded(source_path(root, item['path']))), 'role': item['role']} for item in contract['historical_views']]
    return matrix


def _major(version):
    found = re.search(r'(\d+)(?:\.[\d.]+)?\s*$', version or '')
    return int(found.group(1)) if found else None


def _profiles(contract, families):
    by_profile = {}
    for family in families:
        spec = next(s for s in contract['families'] if s['id'] == family['id'])
        for record in family['receipts']:
            by_profile.setdefault(record['profile_id'], []).append((spec, record))
    profiles = []
    for profile_id, items in sorted(by_profile.items()):
        first = items[0][1]
        triggers = {'browser-build': first['engine']['version_output'], 'browser-major': _major(first['engine']['version_output']),
                    'device-profile': {'os': first['host']['os'], 'arch': first['host']['arch'], 'adapters': {}}, 'launch-flags': {}}
        for trigger in contract['triggers']:
            if trigger['id'] != 'profile-set':
                triggers.setdefault(trigger['id'], {})
        states = {}
        for spec, record in items:
            states[spec['id']] = {'state': record['state'], 'environment_class': record['environment_class'], 'counts': record['counts']}
            if record['adapter']:
                triggers['device-profile']['adapters'][spec['id']] = {k: record['adapter'].get(k) for k in ('kind', 'vendor', 'architecture', 'isFallbackAdapter')}
            triggers['launch-flags'][spec['id']] = {name: [_normalized_flag(f) for f in flags] for name, flags in record['flags'].items()}
            for name, value in record['artifacts'].items():
                trigger = spec['artifacts'][name]['trigger']
                triggers[trigger][f'{spec["id"]}.{name}'] = value
        admitted = [fid for fid, item in states.items() if item['state'] == ADMITTED]
        profiles.append({'id': profile_id, 'engine': dict(first['engine'], major=_major(first['engine']['version_output'])), 'host': first['host'],
                         'support_state': 'experimental-unqualified' if admitted else 'unsupported', 'admitted_families': admitted, 'families': states,
                         'requalification': {'inputs': triggers, 'sha256': digest(canonical(triggers))}})
    return profiles


def _contributions(contract, families):
    result = []
    for test in (t for t in contract['tests'] if t['family'] is not None):
        family = next(f for f in families if f['id'] == test['family'])
        admitted = [r for r in family['receipts'] if r['state'] == ADMITTED and r['environment_class'] == test['environment_class']]
        result.append({'test_id': test['id'], 'criterion_id': test['criterion_id'], 'environment_class': test['environment_class'], 'family': test['family'],
                       'profiles': sorted(r['profile_id'] for r in admitted), 'executed': sum(r['counts']['executed'] for r in admitted), 'passed': sum(r['counts']['passed'] for r in admitted),
                       'criterion_state': 'not-qualified'})
    return result


def _walk_counts(node):
    if isinstance(node, dict):
        for key, value in node.items():
            if key == 'counts' and isinstance(value, dict):
                found = _first_count(value)
                if found:
                    return found
            found = _walk_counts(value)
            if found:
                return found
    elif isinstance(node, list):
        for value in node:
            found = _walk_counts(value)
            if found:
                return found
    return None


def _first_count(node):
    for key in ('passed', 'pass'):
        if type(node.get(key)) is int:
            return node, key
    for value in node.values():
        if isinstance(value, dict):
            found = _first_count(value)
            if found:
                return found
    return None


def _target_rows(receipt, spec):
    canary = spec['canary']
    rows = _dig(receipt, canary['rows'])
    position = next(i for i, row in enumerate(rows) if row.get(canary['status_key']) == canary['pass'] and any(_present(row.get(k)) for k in canary['erase']))
    return rows, position


def _mutations(spec):
    canary = spec['canary']

    def count_lie(receipt, entry):
        found = _walk_counts(receipt)
        if found:
            node, key = found
            node[key] += 1
        else:
            entry['verdicts']['within-budget'] += 1

    def drop_row(receipt, entry):
        rows, _ = _target_rows(receipt, spec); rows.pop()

    def flip_row(receipt, entry):
        rows, at = _target_rows(receipt, spec); rows[at][canary['status_key']] = canary['fail']

    def skip_row(receipt, entry):
        rows, at = _target_rows(receipt, spec); rows[at][canary['status_key']] = canary['skip']

    def erase_observation(receipt, entry):
        rows, at = _target_rows(receipt, spec)
        for key in canary['erase']:
            rows[at].pop(key, None)

    def duplicate_row(receipt, entry):
        rows, at = _target_rows(receipt, spec); rows.append(copy.deepcopy(rows[at]))

    def empty_rows(receipt, entry):
        rows, _ = _target_rows(receipt, spec); rows.clear()

    def swap_artifact(receipt, entry):
        name, paths = next((n, p) for n, p in spec['artifacts'].items() if 'index' in p and 'receipt' in p)
        node = receipt
        parts = paths['receipt'].split('.')
        for part in parts[:-1]:
            node = node[part]
        node[parts[-1]] = '0' * 64

    def swap_engine(receipt, entry):
        receipt['engine']['version_output'] = (receipt['engine'].get('version_output') or '') + ' tampered'

    def relabel_profile(receipt, entry):
        receipt['profile_id'] = 'tampered-profile'

    def qualified(receipt, entry):
        receipt['qualification'] = 'qualified'

    def verified(receipt, entry):
        receipt['verified'] = True

    def unlisted_status(receipt, entry):
        receipt['status'] = 'observed-all-passed' if receipt['status'] != 'observed-all-passed' else 'measured'

    result = {'count-lie': count_lie, 'dropped-denominator-row': drop_row, 'failed-row-with-passing-counts': flip_row, 'skipped-required-row': skip_row,
              'vacuous-observation': erase_observation, 'duplicate-row': duplicate_row, 'empty-denominator': empty_rows, 'artifact-swap': swap_artifact,
              'engine-swap': swap_engine, 'profile-relabel': relabel_profile, 'qualified-literal': qualified, 'boolean-verified': verified, 'status-relabel': unlisted_status}
    return result


def browser_canaries(root, contract, contract_sha):
    """Seeded kill matrix: each mutant is fed through import_browser_receipt and must be rejected."""
    key = (str(Path(root).resolve()), contract_sha, tuple(sorted(_receipt_digests(root, contract))))
    if key not in _CANARY_CACHE:
        _CANARY_CACHE[key] = _run_browser_canaries(root, contract)
    return copy.deepcopy(_CANARY_CACHE[key])


_CANARY_CACHE = {}


def _receipt_digests(root, contract):
    digests = []
    for spec in contract['families']:
        directory = Path(root) / spec['directory']
        for path in sorted(directory.glob('*.json')):
            if not path.name.endswith('.samples.json'):
                digests.append((str(path.relative_to(root)), digest(read_bounded(path))))
    return digests


def _run_browser_canaries(root, contract):
    result = {}
    for spec in contract['families']:
        index, _ = _family_receipts(root, spec)
        profile = spec['canary']['profile']
        entry = next(e for e in index['receipts'] if e['profile_id'] == profile)
        control = read_json(source_path(root, f'{spec["directory"]}/{entry["file"]}'))
        control_record = import_browser_receipt(spec, copy.deepcopy(control), copy.deepcopy(entry), index, root)
        require(control_record['state'] in (ADMITTED, 'partial-observation', 'observed-failures'), f'{spec["id"]}: canary control receipt must be measured')
        mutations = list(_mutations(spec).items())
        if spec['environment_class'] == 'adapter-derived':
            def hardware_substitution(receipt, entry_):
                receipt['adapter_kind'] = 'hardware-or-driver-reported'
            mutations.append(('hardware-substitution', hardware_substitution))
        random.Random(BROWSER_SEED).shuffle(mutations)
        kills = []
        for name, mutate in mutations:
            source = control
            source_entry = entry
            if name == 'hardware-substitution':
                software = next(e for e in index['receipts'] if e['profile_id'] == spec['canary']['software_profile'])
                source = read_json(source_path(root, f'{spec["directory"]}/{software["file"]}'))
                source_entry = software
            altered, altered_entry = copy.deepcopy(source), copy.deepcopy(source_entry)
            mutate(altered, altered_entry)
            try:
                import_browser_receipt(spec, altered, altered_entry, index, root)
                outcome = 'survived'
            except EvidenceError:
                outcome = 'killed'
            kills.append({'id': name, 'outcome': outcome})
        result[spec['id']] = sorted(kills, key=lambda item: item['id'])
    return {'seed': BROWSER_SEED, 'families': result}


def browser_matrix_bytes(matrix):
    return (json.dumps(matrix, indent=2, sort_keys=True, ensure_ascii=True) + '\n').encode()


def requalification_triggers(old, new, contract):
    """Differences that invalidate qualification of a profile; a missing or new profile is itself a trigger."""
    owners = {t['id']: t for t in contract['triggers']}
    before = {p['id']: p['requalification']['inputs'] for p in old['profiles']}
    after = {p['id']: p['requalification']['inputs'] for p in new['profiles']}
    found = []
    for profile in sorted(set(before) | set(after)):
        if profile not in before or profile not in after:
            found.append({'profile': profile, 'trigger': 'profile-set', 'change': 'added' if profile in after else 'removed', 'owner_role': owners['profile-set']['owner_role']})
            continue
        for trigger in sorted(set(before[profile]) | set(after[profile])):
            if before[profile].get(trigger) != after[profile].get(trigger):
                found.append({'profile': profile, 'trigger': trigger, 'owner_role': owners[trigger]['owner_role']})
    return found


def validate_browser_evidence(root, registry):
    """Registry-pinned contract and matrix; stale, tampered, missing or canary-surviving evidence refuses."""
    pins = registry.get('browser_matrix')
    require(isinstance(pins, dict) and set(pins) == {'contract', 'matrix'}, 'registry must pin the browser contract and matrix')
    contract, contract_sha = load_browser_contract(root)
    require(pins['contract'] == {'path': BROWSER_CONTRACT, 'sha256': contract_sha}, 'browser contract digest differs from the registry pin')
    stored_raw = read_bounded(source_path(root, BROWSER_MATRIX))
    require(pins['matrix'] == {'path': BROWSER_MATRIX, 'sha256': digest(stored_raw)}, 'browser matrix digest differs from the registry pin')
    matrix = build_browser_matrix(root, contract, contract_sha)
    if browser_matrix_bytes(matrix) != stored_raw:
        stored = json.loads(stored_raw)
        changed = requalification_triggers(stored, matrix, contract)
        names = sorted({f'{c["profile"]}:{c["trigger"]}' for c in changed})[:6]
        raise EvidenceError(f'browser matrix is stale against current receipts (requalification triggers: {names or "receipt bytes only"})')
    survivors = [f'{fid}:{c["id"]}' for fid, kills in matrix['canaries']['families'].items() for c in kills if c['outcome'] != 'killed']
    require(not survivors, f'browser canary survived: {survivors}')
    expected = {t['id']: t for t in registry_test_entries(contract)}
    registered = {t['id']: t for t in registry['tests'] if t['id'] in expected}
    require(registered == expected, 'registry browser tests differ from the contract (id, criterion, class, source, selector or oracle)')
    require(all(p['support_state'] != 'qualified' for p in matrix['profiles']) and matrix['qualification'] == 'not-qualified', 'browser matrix cannot qualify a profile')
    return matrix


def admit_browser_matrix(root, registry, *, required_environment=None, criterion=None):
    """Local admission verdict over the checked-in matrix; never qualifies anything."""
    matrix = validate_browser_evidence(root, registry)
    selected = [c for c in matrix['contributions'] if c['profiles'] and (criterion is None or c['criterion_id'] == criterion)]
    if required_environment is not None:
        selected = [c for c in selected if c['environment_class'] == required_environment]
        require(selected, f'required environment unavailable: no admitted {required_environment} observation')
    require(criterion is None or selected, 'no admitted browser observation for the requested criterion')
    return {'admission': 'accepted-local-evidence', 'criterion_state': 'not-qualified', 'profile_state': 'experimental',
            'contributions': selected,
            'profiles': {p['id']: p['support_state'] for p in matrix['profiles']},
            'unmeasured_gates': [g['id'] for g in matrix['unmeasured_gates']],
            'limitations': matrix['limitations']}


def registry_test_entries(contract):
    """Registry test rows derived from the contract; identity digests are computed, never typed."""
    entries = []
    for test in contract['tests']:
        item = {'id': test['id'], 'criterion_id': test['criterion_id'], 'source': test['source'], 'selector': test['selector'], 'entry_point': test['entry_point'],
                'oracle_class': test['oracle_class'], 'environment_class': test['environment_class'], 'evidence_class': 'E-exec', 'test_target': None, 'method_review': 'manual-partial-review'}
        item['identity_sha256'] = digest(canonical({k: item[k] for k in IDENTITY_FIELDS}))
        entries.append(item)
    return entries


def refresh_browser_evidence(root):
    """Reviewed regeneration: matrix bytes, registry test rows, reverse links, pins and source inventory. Never marks anything verified."""
    root = Path(root)
    contract, contract_sha = load_browser_contract(root)
    matrix_bytes = browser_matrix_bytes(build_browser_matrix(root, contract, contract_sha))
    (root / BROWSER_MATRIX).write_bytes(matrix_bytes)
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
    registry['browser_matrix'] = {'contract': {'path': BROWSER_CONTRACT, 'sha256': contract_sha}, 'matrix': {'path': BROWSER_MATRIX, 'sha256': digest(matrix_bytes)}}
    registry['source_closure'] = discover_source_closure(root, registry['tests'])
    after = (json.dumps(registry, indent=2, ensure_ascii=True) + '\n').encode()
    if after != before:
        registry['revision'] += 1
        after = (json.dumps(registry, indent=2, ensure_ascii=True) + '\n').encode()
        registry_path.write_bytes(after)
    return {'matrix_sha256': digest(matrix_bytes), 'registry_revision': registry['revision'], 'tests': len(registry['tests'])}
