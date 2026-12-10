#!/usr/bin/env python3
"""Private cross-target scorecard builder and validator (P008-T05, K016-AC04 input).

`benchmarks/scorecard/scorecard-v1.json` is derived from the retained benchmark
reports under `benchmarks/**` and the known-limitation sources under `evidence/**`
and `benchmarks/scorecard/semantics-audit-extract-v1.json`, the sealed extract of the
semantics-audit register kept in khan-internal. Nothing is measured here and nothing is rewritten:
each row copies the state, verdict and numbers of one report entry, cites that entry
by JSON pointer, and binds it to raw evidence.

`check` fails when

* a pinned report, raw file or limitation source differs from its recorded SHA-256;
* a row's state, verdict or numbers differ from the report entry it cites, or the
  committed rows differ from a fresh derivation (a dropped failed, unmeasured or
  unsupported row is drift);
* a `measured` row lacks raw evidence, or its raw digest does not resolve. For the
  web and VM suites the digest is recomputed from the retained JSONL measurement
  rows exactly as the harness computed it; for CPU ports the paired-observation
  records of the group are counted in the raw file; for scalar-process reports the
  warm samples are compared with their observations;
* a faster/slower/win verdict sits on a row that was not admitted as measured;
* narrative text matches a universal-superiority pattern;
* the known-limitations section omits an open divergence of the semantics audit
  or a profile-bundle row whose status is unsupported, unmeasured or
  observed-failures;
* the data violates `schema-v1.json`.

The register itself is not part of this repository. `--register PATH` (or the
`KHAN_SEMANTICS_AUDIT` environment variable, or `.planning/implementation/` beside the
checkout in an assembled workspace) names it: with `--write` the extract is rebuilt from
it, and in a check it must reproduce the committed extract exactly. Without a register
the extract is verified for its own seal and consistency only and the run says so.

Usage (from the repository root):
  python3 tools/scorecard.py --write --register <khan-internal>/.planning/implementation/semantics-audit.json
  python3 tools/scorecard.py --write    # derive and write the data and Markdown view from the committed extract
  python3 tools/scorecard.py            # check
Standard library only.
"""
import argparse
import hashlib
import json
import os
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from feasibility_dossier import MISSING, pointer  # noqa: E402

KHAN = Path(__file__).resolve().parents[1]
REPO = KHAN.parent
DATA = 'benchmarks/scorecard/scorecard-v1.json'
SCHEMA = 'benchmarks/scorecard/schema-v1.json'
VIEW = 'benchmarks/scorecard/README.md'
SCHEMA_ID = 'khan-cross-target-scorecard-v1'
BEGIN, END = '<!-- scorecard:begin -->', '<!-- scorecard:end -->'
REGISTER = '.planning/implementation/semantics-audit.json'  # produced by the P008-T01 audit; lives in noxred-research/khan-internal, not in this repository
EXTRACT = 'benchmarks/scorecard/semantics-audit-extract-v1.json'
REGISTER_ENV = 'KHAN_SEMANTICS_AUDIT'
BUNDLES = 'evidence/profiles/bundles-v1'
CPU = 'benchmarks/cpu-ports/receipts-2026-11-14'
STATES = ('measured', 'failed', 'unmeasured', 'unsupported', 'baseline-unavailable', 'passing')
ADMITTED_VERDICTS = ('candidate_faster', 'candidate_slower', 'win', 'loss')
HEX = re.compile(r'^[0-9a-f]{64}$')
NARRATIVE_KEYS = {'summary', 'statement', 'note', 'notes', 'reason', 'title', 'description', 'scope', 'limitation', 'text', 'claim'}
# Universal-superiority and qualification wording is rejected anywhere a person or a
# generator wrote prose. Row verdicts are enumerated values, not prose.
CLAIM_PATTERNS = [
    r'\bfast(?:er|est)\s+(?:than\s+)?(?:all|every|any|everything|everywhere)\b',
    r'\bfastest\b', r'\bslowest\b',
    r'\b(?:outperform|outperforms|outperformed|beat|beats|beaten)\s+(?:all|every|any)\b',
    r'\bbest[- ]in[- ]class\b', r'\bstate[- ]of[- ]the[- ]art\b', r'\bunmatched\b', r'\bunrivall?ed\b',
    r'\buniversal(?:ly)?\b(?!\s+(?:superiority|claim)s?\s+(?:is|are)\s+(?:made|permitted))',
    r'\balways\s+(?:faster|better|wins?)\b', r'\bsupe?rior(?:ity)?\b(?!\s+claim)',
    r'\bwins?\s+(?:everywhere|across|on all)\b', r'\bproduction[- ]ready\b', r'\bwins? on every\b',
    r'(?<!not )(?<!not-)\bqualified\b', r'\bsupported on (?:all|every)\b',
]
CLAIM_RE = [re.compile(p, re.I) for p in CLAIM_PATTERNS]


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def sha256_file(path):
    return sha256_bytes(Path(path).read_bytes())


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':'), allow_nan=False).encode()


def esc(part):
    return str(part).replace('~', '~0').replace('/', '~1')


def load(root, rel):
    return json.loads((Path(root) / rel).read_text())


def jsonl(root, rel):
    return [json.loads(line) for line in (Path(root) / rel).read_text().splitlines() if line.strip()]


# ---------------------------------------------------------------- derivation

REPORTS = [
    ('cpu-ports-attempt-1', 'cpu-ports', f'{CPU}/report.json', f'{CPU}/report.json.raw.jsonl'),
    ('cpu-ports-attempt-2', 'cpu-ports', f'{CPU}/attempt-2-batched/report.json', f'{CPU}/attempt-2-batched/report.json.raw.jsonl'),
    ('web-bench', 'web', 'benchmarks/web/receipts-2026-11-14/report.json', None),
    ('vm-promotion', 'vm-promotion', 'benchmarks/vm-promotion/receipts-2026-11-14/report.json', None),
    ('scalar-process-2026-10-10', 'scalar-process', 'benchmarks/local-baseline-2026-10-10.json', None),
    ('scalar-process-kir-2026-10-10', 'scalar-process', 'benchmarks/local-baseline-kir-2026-10-10.json', None),
    ('scalar-process-resource-extensions-2026-10-10', 'scalar-process', 'benchmarks/local-baseline-resource-extensions-2026-10-10.json', None),
]
SUITE_TITLES = {
    'cpu-ports': 'CPU ports: Khan native against Clang C and Rust, two preregistered attempts',
    'web': 'Browser/Node WebAssembly and WebGPU benchmarks',
    'vm-promotion': 'VM promotion: CPU/GPU VM against compiled Wasm/WGSL',
    'scalar-process': 'Scalar whole-process baselines (CLI, native build, C baseline)',
}


def row(rid, suite, report, kind, subject, state, verdict, admitted, reason, result, ptr, raw):
    return {'id': rid, 'suite': suite, 'report': report, 'kind': kind, 'subject': subject, 'state': state, 'verdict': verdict,
            'admitted': admitted, 'reason': reason, 'result': result, 'report_pointer': ptr, 'raw': raw}


def cpu_rows(rid, path, raw_path, report, root):
    raw = jsonl(root, raw_path)
    paired = {}
    for record in raw:
        if record['kind'] == 'paired-observation':
            paired[(record['case_id'], record['series'])] = paired.get((record['case_id'], record['series']), 0) + 1
    rows = []
    for i, g in enumerate(report['groups']):
        estimate = g.get('estimate') or g.get('slowdown')
        result = {'efficiency': estimate['efficiency'], 'interval95': estimate['interval95'], 'cv': g['cv']} if estimate else None
        key = (g['case_id'], g['series'])
        rows.append(row(f'{rid}/{g["case_id"]}/{g["series"]}', 'cpu-ports', rid, 'group',
                        {'case': g['case_id'], 'series': g['series'], 'support_state': g['support_state']},
                        g['state'], g.get('comparison'), bool(g['statistics_admitted']), g.get('reason'), result, f'/groups/{i}',
                        {'type': 'paired-observations', 'file': raw_path, 'file_sha256': sha256_file(Path(root) / raw_path), 'case_id': key[0],
                         'series': key[1], 'records': paired.get(key, 0)}))
    for i, a in enumerate(report['aggregates']):
        rows.append(row(f'{rid}/aggregate/{a["series"]}/{a["subset"]}', 'cpu-ports', rid, 'aggregate', {'series': a['series'], 'subset': a['subset'], 'threshold': a['threshold_id']},
                        a['verdict'], None, False, a.get('reason'), None, f'/aggregates/{i}', None))
    for i, p in enumerate(report['ports']):
        if p['state'] == 'passing':
            continue
        reason = p.get('reason') or '; '.join(f'{k}: {v["reason"]}' for k, v in (p.get('baselines') or {}).items() if isinstance(v, dict) and v.get('reason'))
        rows.append(row(f'{rid}/port/{p["id"]}', 'cpu-ports', rid, 'port', {'port': p['id'], 'port_kind': p['kind']}, p['state'], None, False, reason or None, None, f'/ports/{i}', None))
    return rows


def raw_series_digest(raw_rows, sid):
    measured = {(r['repetition'], r['role']): r for r in raw_rows if r['kind'] == 'measurement' and r['series'] == sid}
    ordered = [measured[k] for k in sorted(measured)]
    return sha256_bytes(canonical([[r['series'], r['repetition'], r['role'], r['batch'], r['elapsed_ns']] for r in ordered])), len(ordered)


def harness_rows(rid, suite, path, report, root):
    base = str(Path(path).parent)
    rows = []
    for ename, env in report['environments'].items():
        raw_path = f'{base}/raw-{ename}.jsonl'
        raw_rows = jsonl(root, raw_path)
        raw_sha = sha256_file(Path(root) / raw_path)
        for sid, s in env['series'].items():
            raw = None
            if s.get('raw_samples_sha256'):
                raw = {'type': 'series-digest', 'file': raw_path, 'file_sha256': raw_sha, 'series': sid, 'sha256': s['raw_samples_sha256']}
            result = None
            if 'ratio' in s:
                result = {'efficiency': s['ratio']['efficiency'], 'interval95': s['ratio']['interval95'], 'cv': s['cv']}
            subject = {'environment': env['profile_id'], 'series': sid, 'workload': s['workload'], 'domain': s.get('domain'),
                       'null_claims_permitted': env.get('null_claims_permitted'), 'state_before_controls': s.get('state_before_controls')}
            reason = s.get('reason') or ('; '.join(f'{x["arm"]}: {x["class"]}: {x["reason"]}' for x in s.get('support', [])) or None)
            kind = 'comparison' if s['kind'] == 'comparison' else 'control'
            rows.append(row(f'{rid}/{ename}/{sid}', suite, rid, kind, subject, s['state'], s.get('verdict'), s['state'] == 'measured', reason, result,
                            f'/environments/{esc(ename)}/series/{esc(sid)}', raw))
        for arm_workload, b in env['support_matrix'].items():
            if b['supported']:
                continue
            rows.append(row(f'{rid}/{ename}/support/{arm_workload}', suite, rid, 'support', {'environment': env['profile_id'], 'arm_workload': arm_workload},
                            'unsupported', None, False, b['reason'], None, f'/environments/{esc(ename)}/support_matrix/{esc(arm_workload)}', None))
    return rows


def scalar_rows(rid, path, report, root):
    rows = []
    for i, r in enumerate(report['results']):
        warm = r.get('warm_process') or {}
        result = {'cold_process_ns': r.get('cold_process_ns'), 'warm_median_ns': warm.get('median_ns'), 'warm_p95_ns': warm.get('p95_ns'), 'warm_count': warm.get('count')} if warm else None
        raw = {'type': 'embedded-observations', 'file': path, 'file_sha256': sha256_file(Path(root) / path), 'pointer': f'/results/{i}/observations',
               'warm_raw_ns': warm.get('raw_ns', [])}
        rows.append(row(f'{rid}/{r["case_id"]}/{r["stage"]}', 'scalar-process', rid, 'stage', {'case': r['case_id'], 'stage': r['stage']},
                        r['status'], None, r['status'] == 'measured' and not r.get('excluded_from_statistics'), None, result, f'/results/{i}', raw))
    return rows


def derive_rows(root):
    rows, reports = [], []
    for rid, suite, path, raw_path in REPORTS:
        report = load(root, path)
        entry = {'id': rid, 'suite': suite, 'path': path, 'sha256': sha256_file(Path(root) / path), 'kind': report.get('kind'),
                 'qualification': report.get('qualification'), 'publication_authorized': report.get('publication_authorized')}
        if raw_path:
            entry['raw_file'] = {'path': raw_path, 'sha256': sha256_file(Path(root) / raw_path)}
        reports.append(entry)
        if suite == 'cpu-ports':
            rows += cpu_rows(rid, path, raw_path, report, root)
        elif suite == 'scalar-process':
            rows += scalar_rows(rid, path, report, root)
        else:
            rows += harness_rows(rid, suite, path, report, root)
            entry['raw_files'] = [{'path': f'{Path(path).parent}/raw-{e}.jsonl', 'sha256': sha256_file(Path(root) / Path(path).parent / f'raw-{e}.jsonl')} for e in report['environments']]
    return reports, rows


class ExtractError(ValueError):
    pass


def extract_register(register):
    """The part of the semantics-audit register the scorecard states: counts, open divergences and head test failures."""
    audit = json.loads(Path(register).read_text())
    if audit.get('kind') != 'khan-semantics-audit':
        raise ExtractError(f'{register} is not a khan-semantics-audit register')
    refreshed = audit.get('refresh_pass', {}).get('divergent_results', {})
    divergent = [{'id': r['id'], 'rule': r['rule'], 'refresh_note': refreshed.get(r['id']), 'repro_command': (r.get('repro') or {}).get('command')}
                 for r in audit['rules'] if r['status'] == 'divergent']
    return {'kind': 'khan-semantics-audit-extract', 'schema_version': 1, 'task': audit['task'],
            'source': {'repository': 'noxred-research/khan-internal', 'path': REGISTER, 'sha256': sha256_file(register), 'audited_commit': audit['source_commit']},
            'total_rules': audit['total_rules'], 'counts': audit['counts'], 'open_divergences': divergent,
            'head_test_failures': {k: v for k, v in audit['head_test_failures'].items() if k not in ('note', 'refresh')},
            'summary': f'{len(divergent)} rules are divergent, {audit["counts"]["implemented_untested"]} are implemented but untested and {audit["counts"]["proposal_only"]} are proposal-only at the audited commit.'}


def seal(extract):
    body = {k: v for k, v in extract.items() if k != 'extract_sha256'}
    return {**body, 'extract_sha256': sha256_bytes(canonical(body))}


def extract_problems(extract):
    """Self-consistency of a committed extract: its seal, its counts against its total and its divergences against its counts."""
    problems = []
    if extract.get('kind') != 'khan-semantics-audit-extract' or extract.get('schema_version') != 1:
        return ['is not a khan-semantics-audit-extract v1']
    if seal(extract)['extract_sha256'] != extract.get('extract_sha256'):
        problems.append('seal does not match its content (edited without regeneration)')
    if sum(extract['counts'].values()) != extract['total_rules']:
        problems.append('counts do not sum to total_rules')
    if len(extract['open_divergences']) != extract['counts'].get('divergent'):
        problems.append('open divergences do not match counts.divergent')
    if len({d['id'] for d in extract['open_divergences']}) != len(extract['open_divergences']):
        problems.append('duplicate divergence ids')
    return problems


def register_path(root):
    given = os.environ.get(REGISTER_ENV)
    return Path(given) if given else Path(root).parent / REGISTER


def load_extract(root):
    path = Path(root) / EXTRACT
    if not path.is_file():
        raise ExtractError(f'{EXTRACT} is missing; regenerate it with tools/scorecard.py --write --register <semantics-audit.json from khan-internal>')
    extract = json.loads(path.read_text())
    problems = extract_problems(extract)
    if problems:
        raise ExtractError(f'{EXTRACT} {"; ".join(problems)}')
    return extract


def limitations(root):
    result = {'semantics_audit': None, 'profile_bundles': [], 'benchmark': []}
    extract = load_extract(root)
    result['semantics_audit'] = {
        'path': EXTRACT, 'sha256': sha256_file(Path(root) / EXTRACT), 'register': extract['source'], 'audited_commit': extract['source']['audited_commit'], 'total_rules': extract['total_rules'],
        'counts': extract['counts'], 'open_divergences': extract['open_divergences'], 'head_test_failures': extract['head_test_failures'], 'summary': extract['summary']}
    for path in sorted((Path(root) / BUNDLES).glob('*.json')):
        if path.name == 'index.json':
            continue
        bundle = json.loads(path.read_text())
        gaps = [{'id': r['id'], 'status': r['status'], 'reason': r.get('reason'), 'pointer': f'/rows/{i}'} for i, r in enumerate(bundle['rows'])
                if r['status'] in ('unsupported', 'unmeasured', 'observed-failures')]
        if gaps:
            result['profile_bundles'].append({'profile': bundle['profile']['id'], 'support_state': bundle['profile']['support_state'], 'path': f'{BUNDLES}/{path.name}',
                                              'sha256': sha256_bytes(path.read_bytes()), 'rows': gaps})
    return result


def counts(rows):
    out = {}
    for r in rows:
        bucket = out.setdefault(r['suite'], {})
        key = r['state'] + (f'/{r["verdict"]}' if r['verdict'] else '')
        bucket[key] = bucket.get(key, 0) + 1
    return {s: dict(sorted(b.items())) for s, b in sorted(out.items())}


def benchmark_limitations(root, rows):
    notes = []
    for rid in ('cpu-ports-attempt-1', 'cpu-ports-attempt-2'):
        path = next(p for r, s, p, _ in REPORTS if r == rid)
        report = load(root, path)
        load_avg = report['host_load_average']
        notes.append({'report': rid, 'text': f'Host load average at start was {load_avg["start_1_5_15_minutes"]} on {load_avg["logical_cpus"]} logical CPUs; the report status is {report["status"]}, '
                                             f'{report["denominator"]["measured_groups"]} of {report["denominator"]["measured_groups"] + report["denominator"]["failed_groups"] + report["denominator"]["unmeasured_groups"]} groups are measured and '
                                             f'{report["denominator"]["ports_passing"]} of {report["denominator"]["ports_total"]} ports pass.'})
    vm = [r for r in rows if r['suite'] == 'vm-promotion' and r['kind'] == 'comparison']
    notes.append({'report': 'vm-promotion', 'text': f'{sum(r["state"] == "unmeasured" for r in vm)} of {len(vm)} VM promotion comparisons are unmeasured; no promotion claim is made.'})
    web = [r for r in rows if r['suite'] == 'web' and r['kind'] == 'comparison']
    notes.append({'report': 'web-bench', 'text': f'{sum(r["verdict"] == "unresolved" for r in web)} of {len(web)} web comparisons are unresolved, {sum(r["verdict"] == "candidate_slower" for r in web)} show the Khan arm slower and {sum(r["verdict"] == "candidate_faster" for r in web)} faster, all on one host and unqualified.'})
    notes.append({'report': 'k016-ac04', 'text': 'K016-AC04 (cold compile, tuning cost, warm execution and end-to-end cost with equal budgets per baseline) is not satisfied: this scorecard has no tuning-cost series and no equal-budget GPU baselines.'})
    return notes


def derive(root=KHAN):
    reports, rows = derive_rows(root)
    suites = []
    for suite, title in SUITE_TITLES.items():
        subset = [r for r in rows if r['suite'] == suite]
        suites.append({'id': suite, 'title': title, 'reports': [r['id'] for r in reports if r['suite'] == suite], 'row_count': len(subset)})
    known = limitations(root)
    known['benchmark'] = benchmark_limitations(root, rows)
    return {
        'schema': SCHEMA_ID, 'task': 'P008-T05', 'date': '2026-11-14', 'qualification': 'not-qualified', 'publication_authorized': False, 'universal_claims': 'none',
        'summary': 'Private factual scorecard assembled from retained local benchmark reports on one host. Failed, unmeasured and unsupported entries are kept beside measured ones. No row supports a general performance claim.',
        'reports': reports, 'suites': suites, 'counts': counts(rows), 'rows': rows, 'known_limitations': known}


# ---------------------------------------------------------------- validation

def schema_errors(value, schema, where='$'):
    errors = []
    kinds = {'object': dict, 'array': list, 'string': str, 'boolean': bool, 'integer': int, 'number': (int, float), 'null': type(None)}
    expected = schema.get('type')
    if expected:
        allowed = expected if isinstance(expected, list) else [expected]
        if not any(isinstance(value, kinds[t]) and not (t in ('integer', 'number') and isinstance(value, bool)) for t in allowed):
            return [f'{where}: expected {expected}, found {type(value).__name__}']
    if 'enum' in schema and value not in schema['enum']:
        errors.append(f'{where}: {value!r} not in {schema["enum"]}')
    if 'const' in schema and value != schema['const']:
        errors.append(f'{where}: must equal {schema["const"]!r}')
    if isinstance(value, dict):
        for key in schema.get('required', []):
            if key not in value:
                errors.append(f'{where}: missing {key}')
        for key, sub in schema.get('properties', {}).items():
            if key in value:
                errors.extend(schema_errors(value[key], sub, f'{where}.{key}'))
        if schema.get('additionalProperties') is False:
            for key in value:
                if key not in schema.get('properties', {}):
                    errors.append(f'{where}: unexpected {key}')
    if isinstance(value, list) and 'items' in schema:
        for i, item in enumerate(value):
            errors.extend(schema_errors(item, schema['items'], f'{where}[{i}]'))
    if isinstance(value, str) and 'pattern' in schema and not re.search(schema['pattern'], value):
        errors.append(f'{where}: {value!r} does not match {schema["pattern"]}')
    return errors


def narrative_strings(value, key=None):
    if isinstance(value, dict):
        for k, v in value.items():
            yield from narrative_strings(v, k)
    elif isinstance(value, list):
        for v in value:
            yield from narrative_strings(v, key)
    elif isinstance(value, str) and key in NARRATIVE_KEYS:
        yield value


def claim_errors(data):
    errors = []
    for text in narrative_strings(data):
        for pattern in CLAIM_RE:
            match = pattern.search(text)
            if match:
                errors.append(f'narrative makes a disallowed claim ({match.group(0)!r}): {text[:100]!r}')
    return errors


class Check:
    def __init__(self, data, root=KHAN):
        self.data, self.root, self.errors, self.notes = data, Path(root), [], []

    def err(self, where, text):
        self.errors.append(f'{where}: {text}')

    def digest(self, where, rel, expected, base=None):
        path = (base or self.root) / rel
        if not path.is_file():
            return self.err(where, f'{rel} does not exist')
        if not HEX.match(expected or ''):
            return self.err(where, 'sha256 is not a 64-digit lowercase hex digest')
        if sha256_file(path) != expected:
            return self.err(where, f'{rel} digest differs from the pinned {expected}')
        return True

    def report_doc(self, rid):
        entry = next((r for r in self.data['reports'] if r['id'] == rid), None)
        if entry is None:
            return None
        path = self.root / entry['path']
        return json.loads(path.read_text()) if path.is_file() else None

    def check_reports(self):
        for entry in self.data['reports']:
            self.digest(f'report {entry["id"]}', entry['path'], entry['sha256'])
            if entry.get('publication_authorized') is True or entry.get('qualification') not in (False, 'not-qualified', None):
                self.err(f'report {entry["id"]}', 'cites a report that claims qualification or publication')
            for raw in ([entry['raw_file']] if entry.get('raw_file') else []) + entry.get('raw_files', []):
                self.digest(f'report {entry["id"]} raw', raw['path'], raw['sha256'])

    def check_row(self, r, raw_cache):
        where = f'row {r["id"]}'
        doc = self.report_doc(r['report'])
        if doc is None:
            return self.err(where, f'unknown or unreadable report {r["report"]}')
        entry = pointer(doc, r['report_pointer'])
        if entry is MISSING:
            return self.err(where, f'{r["report_pointer"]} does not exist in {r["report"]}')
        cited_state = entry.get('state', entry.get('status')) if isinstance(entry, dict) else None
        if r['kind'] == 'support':
            cited_state = 'unsupported' if entry.get('supported') is False else None
        if r['kind'] == 'aggregate':
            cited_state = entry.get('verdict')
        if cited_state != r['state']:
            self.err(where, f'state {r["state"]!r} differs from the cited report entry {cited_state!r}')
        if r['state'] not in STATES:
            self.err(where, f'state {r["state"]!r} is not one of {STATES}')
        if r['verdict'] in ADMITTED_VERDICTS and not (r['state'] == 'measured' and r['admitted']):
            self.err(where, f'verdict {r["verdict"]!r} on a row that was not admitted as measured')
        if r['verdict'] is not None and isinstance(entry, dict):
            cited = entry.get('verdict', entry.get('comparison'))
            if cited != r['verdict']:
                self.err(where, f'verdict {r["verdict"]!r} differs from the cited report entry {cited!r}')
        if r['result'] is not None and isinstance(entry, dict):
            estimate = entry.get('ratio') or entry.get('estimate') or entry.get('slowdown')
            if estimate and (r['result'].get('efficiency') != estimate['efficiency'] or r['result'].get('interval95') != estimate['interval95']):
                self.err(where, 'numbers differ from the cited report entry')
        if r['state'] == 'measured' and r['raw'] is None:
            self.err(where, 'is measured but cites no raw receipt digest')
        if r['raw'] is not None:
            self.check_raw(where, r, entry, raw_cache)

    def check_raw(self, where, r, entry, raw_cache):
        raw = r['raw']
        if not self.digest(f'{where} raw', raw['file'], raw['file_sha256']):
            return
        if raw['type'] == 'series-digest':
            if raw['file'] not in raw_cache:
                raw_cache[raw['file']] = jsonl(self.root, raw['file'])
            got, n = raw_series_digest(raw_cache[raw['file']], raw['series'])
            if n == 0 or got != raw['sha256']:
                self.err(where, f'series digest {raw["sha256"]} does not resolve against {raw["file"]} (recomputed {got} from {n} measurement rows)')
            if isinstance(entry, dict) and entry.get('raw_samples_sha256') != raw['sha256']:
                self.err(where, 'raw digest differs from the digest recorded in the cited report entry')
        elif raw['type'] == 'paired-observations':
            if raw['file'] not in raw_cache:
                raw_cache[raw['file']] = jsonl(self.root, raw['file'])
            n = sum(1 for x in raw_cache[raw['file']] if x['kind'] == 'paired-observation' and x['case_id'] == raw['case_id'] and x['series'] == raw['series'])
            if n != raw['records'] or n != entry.get('observed_repetitions') or n == 0:
                self.err(where, f'{raw["file"]} holds {n} paired observations, row records {raw["records"]}, report observed {entry.get("observed_repetitions")}')
        elif raw['type'] == 'embedded-observations':
            observations = pointer(json.loads((self.root / raw['file']).read_text()), raw['pointer'])
            warm = [o['elapsed_ns'] for o in observations if o.get('phase') == 'warm_process'] if observations is not MISSING else None
            if warm != raw['warm_raw_ns'] or not warm:
                self.err(where, 'embedded warm samples differ from the observations of the cited report')
        else:
            self.err(where, f'unknown raw evidence type {raw["type"]!r}')

    def check_limitations(self):
        known = self.data['known_limitations']
        audit = known.get('semantics_audit')
        try:
            extract = load_extract(self.root)
        except (ExtractError, OSError, KeyError, json.JSONDecodeError) as error:
            return self.err('known_limitations', f'semantics-audit extract unusable: {error}')
        if audit is None:
            return self.err('known_limitations', 'omits the semantics-audit divergences')
        self.digest('known_limitations semantics_audit', EXTRACT, audit['sha256'])
        open_ids = {x['id'] for x in extract['open_divergences']}
        listed = {x['id'] for x in audit['open_divergences']}
        for missing in sorted(open_ids - listed):
            self.err('known_limitations', f'omits open divergence {missing}')
        for extra in sorted(listed - open_ids):
            self.err('known_limitations', f'lists {extra}, which the audit does not mark divergent')
        if audit['counts'] != extract['counts']:
            self.err('known_limitations', 'audit counts differ from the audit')
        register = register_path(self.root)
        if os.environ.get(REGISTER_ENV) and not register.is_file():
            self.err('known_limitations', f'{REGISTER_ENV} names {register}, which does not exist')
        elif register.is_file():
            try:
                fresh = seal(extract_register(register))
            except (ExtractError, OSError, KeyError, json.JSONDecodeError) as error:
                self.err('known_limitations', f'register {register} unusable: {error}')
            else:
                if fresh != extract:
                    self.err('known_limitations', f'{EXTRACT} differs from the register {register}; regenerate with --write --register')
        else:
            self.notes.append(f'semantics-audit register not available ({register}); the committed extract was verified for its seal and consistency only')
        expected = {}
        for path in sorted((self.root / BUNDLES).glob('*.json')):
            if path.name == 'index.json':
                continue
            bundle = json.loads(path.read_text())
            for i, x in enumerate(bundle['rows']):
                if x['status'] in ('unsupported', 'unmeasured', 'observed-failures'):
                    expected[(bundle['profile']['id'], x['id'])] = x['status']
        listed = {}
        for p in known['profile_bundles']:
            self.digest(f'known_limitations {p["profile"]}', p['path'], p['sha256'])
            for x in p['rows']:
                listed[(p['profile'], x['id'])] = x['status']
        for key in sorted(set(expected) - set(listed)):
            self.err('known_limitations', f'omits profile-bundle row {key[0]}:{key[1]} ({expected[key]})')
        for key in sorted(set(listed) - set(expected)):
            self.err('known_limitations', f'lists {key[0]}:{key[1]}, which no bundle marks unsupported, unmeasured or failed')
        for key in set(listed) & set(expected):
            if listed[key] != expected[key]:
                self.err('known_limitations', f'{key[0]}:{key[1]} status {listed[key]} differs from the bundle {expected[key]}')

    def run(self):
        data = self.data
        schema = json.loads((self.root / SCHEMA).read_text())
        self.errors += schema_errors(data, schema)
        if self.errors:
            return self.errors
        self.check_reports()
        raw_cache = {}
        ids = [r['id'] for r in data['rows']]
        if len(ids) != len(set(ids)):
            self.err('rows', 'duplicate row ids')
        for r in data['rows']:
            self.check_row(r, raw_cache)
        self.check_limitations()
        self.errors += claim_errors(data)
        fresh = derive(self.root)
        if fresh['rows'] != data['rows']:
            missing = sorted({r['id'] for r in fresh['rows']} - set(ids))
            extra = sorted(set(ids) - {r['id'] for r in fresh['rows']})
            self.err('rows', f'differ from a fresh derivation from the reports (missing {missing[:5]}, extra {extra[:5]}, changed otherwise)')
        if fresh != data:
            self.err('scorecard', 'differs from a fresh derivation; run tools/scorecard.py --write')
        return self.errors


# ---------------------------------------------------------------- view

def view(data):
    lines = ['| Suite | Rows | State / verdict counts |', '|---|---:|---|']
    for s in data['suites']:
        lines.append(f'| {s["title"]} | {s["row_count"]} | {", ".join(f"{k}: {v}" for k, v in data["counts"][s["id"]].items())} |')
    lines += ['', '| Report | SHA-256 | Raw receipts |', '|---|---|---|']
    for r in data['reports']:
        raws = ([r['raw_file']] if r.get('raw_file') else []) + r.get('raw_files', [])
        lines.append(f'| `{r["path"]}` | `{r["sha256"][:16]}…` | ' + (', '.join(f'`{x["path"].split("/")[-1]}` `{x["sha256"][:12]}…`' for x in raws) or 'samples embedded in the report') + ' |')
    known = data['known_limitations']
    lines += ['', '**Known limitations**', '']
    for n in known['benchmark']:
        lines.append(f'- {n["text"]}')
    audit = known.get('semantics_audit')
    if audit:
        lines.append(f'- Semantics audit at `{audit["audited_commit"][:10]}`: {audit["summary"]}')
        for d in audit['open_divergences']:
            lines.append(f'  - `{d["id"]}` divergent: {d["refresh_note"] or d["rule"][:140]}')
    for p in known['profile_bundles']:
        lines.append(f'- Profile `{p["profile"]}` ({p["support_state"]}): ' + ', '.join(f'`{x["id"]}` {x["status"]}' for x in p['rows']))
    return '\n'.join(lines) + '\n'


def write(root=KHAN, register=None):
    if register is not None:
        (Path(root) / EXTRACT).write_text(json.dumps(seal(extract_register(register)), indent=1) + '\n')
    data = derive(root)
    (Path(root) / DATA).write_text(json.dumps(data, indent=1) + '\n')
    path = Path(root) / VIEW
    text = path.read_text()
    head, rest = text.split(BEGIN, 1)
    path.write_text(f'{head}{BEGIN}\n{view(data)}{END}{rest.split(END, 1)[1]}')
    return data


def check_view(data, root=KHAN):
    text = (Path(root) / VIEW).read_text()
    if BEGIN not in text or END not in text:
        return [f'{VIEW}: lacks the generated block']
    block = text.split(BEGIN, 1)[1].split(END, 1)[0].strip('\n')
    return [] if block == view(data).strip('\n') else [f'{VIEW}: generated block is stale; run tools/scorecard.py --write']


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--write', action='store_true', help='derive the data and Markdown view from the reports, then check')
    ap.add_argument('--register', type=Path, help='semantics-audit register from khan-internal; with --write the extract is rebuilt from it')
    args = ap.parse_args(argv)
    if args.register is not None:
        if not args.register.is_file():
            print(f'ERROR register {args.register} does not exist')
            return 1
        os.environ[REGISTER_ENV] = str(args.register)
    try:
        if args.write:
            write(register=args.register)
        data = json.loads((KHAN / DATA).read_text())
        checker = Check(data)
        errors = checker.run() + check_view(data)
    except ExtractError as error:
        print(f'ERROR scorecard: {error}')
        return 1
    for note in checker.notes:
        print('NOTE', note)
    for line in errors:
        print('ERROR', line)
    print(f'{len(errors)} errors; {len(data["rows"])} rows, {len(data["reports"])} reports, counts {json.dumps(data["counts"])}')
    return 1 if errors else 0


if __name__ == '__main__':
    sys.exit(main())
