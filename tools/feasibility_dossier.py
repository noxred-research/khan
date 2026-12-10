#!/usr/bin/env python3
"""Feasibility dossier gate (P001-T05).

`evidence/feasibility/dossier-v1.json` assembles, per vendor/target, the artifact
digests, loader outcome, specialization assumptions and either an execution
receipt or an explicit device-absence statement. This script fails when

* a required row is missing (NVIDIA, AMD, WebGPU/WGSL, CPU native);
* a pinned receipt is missing, changed, unparsable or marks itself qualified or
  publication-authorized;
* an artifact digest does not resolve: a `file` digest must equal the SHA-256 of
  the checked-in file, a `recorded` digest must equal the string found at a JSON
  pointer inside a pinned receipt;
* a row claims `executed` without an execution entry, or an entry's assertions
  against its receipt do not hold;
* a `device-absent` row cites execution, or lacks an absence statement whose
  assertions hold in the environment receipt;
* a loader outcome, specialization assumption or named reproduction test is
  missing or contradicted by the receipts or sources.

Assertions are `{receipt, pointer, op, value}` with RFC 6901 pointers and the
operators eq, ge, gt, contains, len_ge. Nothing here qualifies a target: the
gate checks that the dossier says only what its receipts say.

Usage (from khan/):
  python3 tools/feasibility_dossier.py            # check dossier and document
  python3 tools/feasibility_dossier.py --write    # regenerate the document table
  python3 tools/feasibility_dossier.py --run      # also run named reproduction tests
Standard library only.
"""
import argparse
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

KHAN = Path(__file__).resolve().parents[1]
DOSSIER = 'evidence/feasibility/dossier-v1.json'
DOC = 'docs/spec/feasibility-dossier.md'
SCHEMA = 'feasibility-dossier-v1'
REQUIRED_ROWS = ('nvidia', 'amd', 'webgpu-wgsl', 'cpu-native')
CLAIMS = ('executed', 'device-absent')
OPS = ('eq', 'ge', 'gt', 'contains', 'len_ge')
BEGIN = '<!-- feasibility-table:begin -->'
END = '<!-- feasibility-table:end -->'
HEX = re.compile(r'^[0-9a-f]{64}$')
MISSING = object()


def sha256_file(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def pointer(document, ptr):
    """RFC 6901 lookup; MISSING when absent."""
    if ptr == '':
        return document
    if not ptr.startswith('/'):
        return MISSING
    node = document
    for raw in ptr[1:].split('/'):
        part = raw.replace('~1', '/').replace('~0', '~')
        if isinstance(node, dict) and part in node:
            node = node[part]
        elif isinstance(node, list) and part.isdigit() and int(part) < len(node):
            node = node[int(part)]
        else:
            return MISSING
    return node


def holds(actual, op, expected):
    if op == 'eq':
        # bool is an int in Python: 1 must not satisfy true.
        return actual == expected and type(actual) is type(expected)
    if op in ('ge', 'gt'):
        numeric = isinstance(actual, (int, float)) and not isinstance(actual, bool)
        return numeric and (actual >= expected if op == 'ge' else actual > expected)
    if op == 'contains':
        if isinstance(actual, str):
            return isinstance(expected, str) and expected in actual
        return isinstance(actual, list) and expected in actual
    if op == 'len_ge':
        return isinstance(actual, (list, str, dict)) and len(actual) >= expected
    return False


class Gate:
    def __init__(self, dossier, root, doc_text=None):
        self.dossier = dossier
        self.root = Path(root)
        self.doc_text = doc_text
        self.errors = []
        self.docs = {}

    def err(self, where, text):
        self.errors.append(f'{where}: {text}')

    def receipt(self, rid, where):
        entry = self.dossier.get('receipts', {}).get(rid)
        if entry is None:
            self.err(where, f'unknown receipt {rid!r}')
            return None
        return self.docs.get(rid)

    def load_receipts(self):
        for rid, entry in sorted(self.dossier.get('receipts', {}).items()):
            where = f'receipt {rid}'
            path = self.root / entry.get('path', '')
            if not entry.get('path') or not path.is_file():
                self.err(where, f'file {entry.get("path")!r} does not exist')
                continue
            if not HEX.match(entry.get('sha256', '')):
                self.err(where, 'sha256 is not a 64-digit lowercase hex digest')
                continue
            if sha256_file(path) != entry['sha256']:
                self.err(where, f'{entry["path"]} digest differs from the pinned {entry["sha256"]}')
                continue
            try:
                doc = json.loads(path.read_text())
            except ValueError as exc:
                self.err(where, f'not JSON: {exc}')
                continue
            if isinstance(doc, dict):
                if doc.get('qualification', 'not-qualified') != 'not-qualified':
                    self.err(where, f'receipt marks itself {doc["qualification"]!r}; the dossier cites only unqualified observations')
                if doc.get('publication_authorized') is True:
                    self.err(where, 'receipt authorizes publication')
            self.docs[rid] = doc

    def assertion(self, where, a):
        for key in ('receipt', 'pointer', 'op'):
            if key not in a:
                return self.err(where, f'assertion lacks {key}')
        if 'value' not in a or a['op'] not in OPS:
            return self.err(where, f'assertion needs a value and op in {OPS}')
        if a['receipt'] not in self.dossier.get('receipts', {}):
            return self.err(where, f'unknown receipt {a["receipt"]!r}')
        doc = self.docs.get(a['receipt'])
        if doc is None:
            return None  # the receipt failure is already reported
        actual = pointer(doc, a['pointer'])
        if actual is MISSING:
            return self.err(where, f'{a["receipt"]}{a["pointer"]} does not exist')
        if not holds(actual, a['op'], a['value']):
            shown = json.dumps(actual)
            shown = shown if len(shown) < 120 else shown[:117] + '...'
            return self.err(where, f'{a["receipt"]}{a["pointer"]} is {shown}, expected {a["op"]} {json.dumps(a["value"])}')
        return None

    def assertions(self, where, entry, minimum=1):
        items = entry.get('assertions') or []
        if len(items) < minimum:
            self.err(where, f'needs at least {minimum} assertion(s) against its receipt')
        for item in items:
            self.assertion(where, item)

    def artifact(self, where, art):
        role = art.get('role')
        digest = art.get('sha256', '')
        if not role:
            self.err(where, 'artifact lacks a role')
        if not HEX.match(digest):
            return self.err(where, 'artifact sha256 is not a 64-digit lowercase hex digest')
        if art.get('kind') == 'file':
            path = self.root / art.get('path', '')
            if not art.get('path') or not path.is_file():
                return self.err(where, f'file {art.get("path")!r} does not exist')
            if sha256_file(path) != digest:
                return self.err(where, f'{art["path"]} hashes to {sha256_file(path)}, not {digest}')
        elif art.get('kind') == 'recorded':
            rid = art.get('receipt')
            if rid not in self.dossier.get('receipts', {}):
                return self.err(where, f'unknown receipt {rid!r}')
            doc = self.docs.get(rid)
            if doc is None:
                return None
            actual = pointer(doc, art.get('pointer', ''))
            if actual is MISSING:
                return self.err(where, f'{rid}{art.get("pointer")} does not exist')
            if actual != digest:
                return self.err(where, f'{rid}{art["pointer"]} records {actual}, not {digest}')
        else:
            return self.err(where, 'artifact kind must be file or recorded')
        return None

    def reproduction(self, where, row):
        repro = row.get('reproduction')
        if repro is None:
            if not row.get('reproduction_absent'):
                self.err(where, 'needs a reproduction test or a stated reproduction_absent reason')
            return
        path = self.root / repro.get('test_file', '')
        if not path.is_file():
            return self.err(where, f'reproduction file {repro.get("test_file")!r} does not exist')
        text = path.read_text()
        name = repro.get('test')
        if name:
            match = re.search(r'((?:\s*#\[[^\n]*\]\n)+)\s*(?:pub\s+)?fn\s+' + re.escape(name) + r'\s*\(', '\n' + text)
            if not match or '#[test]' not in match.group(1):
                return self.err(where, f'{repro["test_file"]} has no #[test] fn {name}')
            if ('#[ignore' in match.group(1)) != bool(repro.get('ignored')):
                return self.err(where, f'ignored flag of {name} disagrees with its attributes')
        elif repro.get('ignored') and '#[ignore' not in text:
            return self.err(where, f'{repro["test_file"]} has no #[ignore] hardware test')
        if not repro.get('requires'):
            self.err(where, 'reproduction must state what it requires')
        return None

    def row(self, row):
        rid = row.get('id', '<no id>')
        where = f'row {rid}'
        if row.get('claim') not in CLAIMS:
            return self.err(where, f'claim must be one of {CLAIMS}')
        claim = row['claim']
        execution = row.get('execution') or []
        absences = row.get('absences') or []
        if claim == 'executed':
            if not execution:
                self.err(where, 'claims execution without an execution receipt')
            if absences and not all(a.get('statement') for a in absences):
                self.err(where, 'every absence needs a statement')
        else:
            if execution:
                self.err(where, 'is device-absent but cites execution receipts')
            if not absences:
                self.err(where, 'claims device absence without an absence statement')
        for index, entry in enumerate(execution):
            ew = f'{where} execution[{index}]'
            if not entry.get('device'):
                self.err(ew, 'must name the recorded device')
            if entry.get('receipt') not in self.dossier.get('receipts', {}):
                self.err(ew, f'unknown receipt {entry.get("receipt")!r}')
            self.assertions(ew, entry, minimum=2)
        for index, entry in enumerate(absences):
            aw = f'{where} absence[{index}]'
            if not entry.get('statement'):
                self.err(aw, 'needs a statement')
            if entry.get('receipt') not in self.dossier.get('receipts', {}):
                self.err(aw, f'unknown receipt {entry.get("receipt")!r}')
            self.assertions(aw, entry, minimum=1)
        loader = row.get('loader') or {}
        if not (loader.get('api') and loader.get('outcome')):
            self.err(where, 'needs a loader api and outcome')
        if loader.get('receipt') not in self.dossier.get('receipts', {}):
            self.err(where, f'loader cites unknown receipt {loader.get("receipt")!r}')
        self.assertions(f'{where} loader', loader, minimum=1)
        artifacts = row.get('artifacts') or []
        if not artifacts:
            self.err(where, 'has no artifacts')
        seen = set()
        for index, art in enumerate(artifacts):
            self.artifact(f'{where} artifact[{index}]', art)
            key = (art.get('receipt'), art.get('pointer')) if art.get('kind') == 'recorded' else (art.get('path'),)
            if key in seen:
                self.err(f'{where} artifact[{index}]', 'duplicates another artifact citation')
            seen.add(key)
        roles = {a.get('role') for a in artifacts}
        for role in row.get('required_roles') or []:
            if role not in roles:
                self.err(where, f'has no artifact with required role {role!r}')
        if not row.get('required_roles'):
            self.err(where, 'must declare required_roles')
        specs = row.get('specialization') or []
        if not specs:
            self.err(where, 'states no specialization assumptions')
        ids = set()
        for spec in specs:
            sw = f'{where} specialization {spec.get("id")}'
            if not spec.get('id') or spec['id'] in ids:
                self.err(sw, 'needs a unique id')
            ids.add(spec.get('id'))
            if not spec.get('assumption'):
                self.err(sw, 'needs an assumption statement')
            self.assertions(sw, spec, minimum=1)
        if not row.get('not_claimed'):
            self.err(where, 'must list what is not claimed')
        self.reproduction(where, row)
        return None

    def render(self):
        return render_table(self.dossier)

    def check_doc(self):
        text = self.doc_text
        if text is None:
            return self.err(DOC, 'document is missing')
        if BEGIN not in text or END not in text:
            return self.err(DOC, f'lacks the {BEGIN} ... {END} generated block')
        block = text.split(BEGIN, 1)[1].split(END, 1)[0].strip('\n')
        if block != self.render().strip('\n'):
            self.err(DOC, 'generated table is stale; run tools/feasibility_dossier.py --write')
        return None

    def run(self):
        d = self.dossier
        if d.get('schema') != SCHEMA:
            self.err('dossier', f'schema must be {SCHEMA}')
        if d.get('task') != 'P001-T05':
            self.err('dossier', 'task must be P001-T05')
        if d.get('qualification') != 'not-qualified':
            self.err('dossier', 'qualification must be not-qualified')
        self.load_receipts()
        rows = d.get('rows') or []
        ids = [r.get('id') for r in rows]
        for need in REQUIRED_ROWS:
            if need not in ids:
                self.err('dossier', f'missing required row {need}')
        if len(ids) != len(set(ids)):
            self.err('dossier', 'duplicate row ids')
        for row in rows:
            self.row(row)
        self.check_doc()
        return self.errors


def cell(text):
    return str(text).replace('|', '\\|').replace('\n', ' ')


def render_table(dossier):
    lines = ['| Row | Claim | Devices / absences | Artifact digests | Specialization assumptions |', '|---|---|---|---|---|']
    for row in dossier['rows']:
        roles = {}
        for art in row['artifacts']:
            roles.setdefault(art['role'], [0, 0])[0 if art['kind'] == 'file' else 1] += 1
        digests = '; '.join(f'{n} {role} ({f} file, {r} recorded)' for role, (f, r) in sorted(roles.items()) for n in [f + r])
        evidence = [e['device'] for e in row.get('execution') or []]
        evidence += ['ABSENT: ' + a['statement'] for a in row.get('absences') or []]
        specs = '; '.join(s['assumption'] for s in row['specialization'])
        lines.append(f'| `{row["id"]}` {cell(row["label"])} | `{row["claim"]}` | {cell("; ".join(evidence))} | {cell(digests)} | {cell(specs)} |')
    return '\n'.join(lines) + '\n'


def run_reproductions(dossier):
    status = 0
    for row in dossier['rows']:
        repro = row.get('reproduction')
        if not repro or repro.get('ignored') or not repro.get('test'):
            continue
        name = Path(repro['test_file']).stem
        cmd = ['cargo', 'test', '--offline', '--locked', '--test', name, repro['test'], '--', '--exact']
        print('RUN', ' '.join(cmd), flush=True)
        if subprocess.run(cmd, cwd=KHAN).returncode:
            print(f'FAIL reproduction of row {row["id"]}')
            status = 1
    return status


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--write', action='store_true', help='regenerate the document table, then check')
    ap.add_argument('--run', action='store_true', help='also execute the non-ignored reproduction tests')
    args = ap.parse_args(argv)
    dossier = json.loads((KHAN / DOSSIER).read_text())
    doc_path = KHAN / DOC
    if args.write:
        text = doc_path.read_text()
        head, rest = text.split(BEGIN, 1)
        tail = rest.split(END, 1)[1]
        doc_path.write_text(f'{head}{BEGIN}\n{render_table(dossier)}{END}{tail}')
    gate = Gate(dossier, KHAN, doc_path.read_text() if doc_path.is_file() else None)
    errors = gate.run()
    for line in errors:
        print('ERROR', line)
    rows = dossier.get('rows', [])
    print(f'{len(errors)} errors; {len(rows)} rows, {sum(len(r.get("artifacts", [])) for r in rows)} artifact digests, '
          f'{sum(len(r.get("execution") or []) for r in rows)} execution receipts, {sum(len(r.get("absences") or []) for r in rows)} absence statements')
    status = 1 if errors else 0
    if args.run and not errors:
        status |= run_reproductions(dossier)
    return status


if __name__ == '__main__':
    sys.exit(main())
