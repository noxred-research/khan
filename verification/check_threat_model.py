#!/usr/bin/env python3
"""Project-wide threat/soundness dossier gate (P008-T03).

Extends the conventions of `dossier.json` / `check_rule_fixtures.py` (claim classes, source-quoted
findings, regression links, release blockers, an unsigned reviewer slot covered by a content digest)
from the ownership verifier to the six areas of the vulnerability scope in LICENSING_AND_GOVERNANCE:
compiler inputs, macros, packages, browser compilation, infrastructure and unsafe operations, plus
the inherited ownership dossier. `threat-model.json` is the record; this script is the gate.

It fails when

* an area of the scope has no claim or no threat, or a claim, threat or finding names an unknown area;
* a claim lacks exactly one of `tested`, `argued`, `proved`, its statement, scope, assumptions or
  exclusions; a `tested` claim has no resolving executable evidence; an `argued` claim has no resolving
  quoted source text or uses theorem/proof wording; a `proved` claim names theorems outside the pinned
  proof checker inventory or absent from the cited Lean sources;
* evidence does not resolve: a Rust test must be an executable `#[test]` fn that is not `#[ignore]`,
  a Python test a `def test_*`, a Node test a `test('<exact name>'` literal, a gate an existing
  script, a doc quote a substring of the cited file;
* a finding does not quote real source text, a mitigated or closed finding has no resolving regression
  test, a closed finding has no resolution, or `release_blocker` is not true exactly while the finding
  is not closed (an open finding without a regression stays an open release blocker);
* a threat names an unknown claim or finding, or an inherited finding differs from the inherited
  dossier it cites by digest;
* the review slot is anything but unsigned without reviewer and signature, or a signature does not
  cover the current content digest or comes from an author;
* an author-supplied `verified` boolean appears anywhere.

It never signs, qualifies or authorizes publication; independent review stays external (B-REVIEW).

  python3 verification/check_threat_model.py             # check
  python3 verification/check_threat_model.py --write     # regenerate docs/spec/threat-model.md block, then check
  python3 verification/check_threat_model.py --release   # also fail while blockers or signature are open
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
KHAN = HERE.parent
REPO = Path(os.environ.get('KHAN_WORKSPACE_ROOT') or KHAN.parent)
sys.path.insert(0, str(KHAN / 'tools'))
sys.path.insert(0, str(HERE))
import check_ownership_proof  # noqa: E402
import check_rule_fixtures as crf  # noqa: E402
import evidence  # noqa: E402

RECORD = 'khan/verification/threat-model.json'
DOC = 'khan/docs/spec/threat-model.md'
BEGIN, END = '<!-- threat-model:begin -->', '<!-- threat-model:end -->'
CLASSES = crf.CLAIM_CLASSES
STATES = crf.FINDING_STATES
AREAS = ('compiler-inputs', 'macros', 'packages', 'browser-compilation', 'infrastructure', 'unsafe-operations')
TEST_KINDS = ('rust-test', 'python-test', 'node-test', 'gate')
HEX = crf.HEX
PROOF_THEOREMS = check_ownership_proof.THEOREMS | check_ownership_proof.TYPED_THEOREMS | check_ownership_proof.CONTROL_THEOREMS


def regression_list(finding):
    """A finding links one regression test or a list of them; none leaves it an open blocker."""
    regression = finding.get('regression')
    if regression is None:
        return []
    return regression if isinstance(regression, list) else [regression]


def normalise(text):
    return re.sub(r'\s+', ' ', text)


class Gate:
    def __init__(self, record, repo=REPO, doc_text=None):
        self.record, self.repo, self.doc_text = record, Path(repo), doc_text
        self.errors = []
        self.cache = {}

    def err(self, where, text):
        self.errors.append(f'{where}: {text}')

    def read(self, rel):
        if rel not in self.cache:
            path = self.repo / rel
            try:
                if '..' in Path(rel).parts or not path.is_file() or path.stat().st_size > crf.MAX_BYTES:
                    raise OSError(rel)
                self.cache[rel] = path.read_text(encoding='utf8')
            except (OSError, UnicodeDecodeError):
                self.cache[rel] = None
        return self.cache[rel]

    def external_unavailable(self, rel):
        """Records owned by another Khan repository (see check_rule_fixtures.EXTERNAL_PREFIXES) are unverifiable when absent."""
        if rel.startswith(crf.EXTERNAL_PREFIXES) and not (self.repo / rel).exists():
            crf.EXTERNAL_UNVERIFIED.add(rel)
            return True
        return False

    def quote(self, where, rel, quote):
        if self.external_unavailable(rel):
            return True
        text = self.read(rel)
        if text is None:
            return self.err(where, f'{rel} does not exist')
        if not quote or normalise(quote) not in normalise(text):
            return self.err(where, f'quoted text not found in {rel}: {quote[:70]!r}')
        return True

    def test_evidence(self, where, item):
        """True when the item resolves to an executable test or gate."""
        kind, rel = item.get('kind'), item.get('file') or item.get('path')
        if kind not in TEST_KINDS:
            self.err(where, f'{kind!r} is not executable test evidence')
            return False
        if self.external_unavailable(rel or ''):
            return True
        text = self.read(rel or '')
        if text is None:
            self.err(where, f'{rel} does not exist')
            return False
        name = item.get('test')
        if kind == 'gate':
            if not item.get('command'):
                self.err(where, 'gate evidence records its command')
                return False
            return True
        if not name:
            self.err(where, f'{kind} evidence names its test')
            return False
        if kind == 'rust-test':
            match = re.search(r'((?:^[ \t]*#\[[^\n]*\][ \t]*\n)+)[ \t]*(?:pub\s+)?(?:async\s+)?fn\s+' + re.escape(name) + r'\s*\(', text, re.M)
            if not match or '#[test]' not in match.group(1):
                self.err(where, f'{rel} has no #[test] fn {name}')
                return False
            if '#[ignore' in match.group(1):
                self.err(where, f'{name} is #[ignore]d and cannot be evidence')
                return False
        elif kind == 'python-test':
            if not re.search(r'^\s*(?:async\s+)?def ' + re.escape(name) + r'\(', text, re.M) or not name.startswith('test'):
                self.err(where, f'{rel} has no test function {name}')
                return False
        else:
            if not re.search(r'\b(?:test|it)\(\s*([\'"`])' + re.escape(name) + r'\1', text):
                self.err(where, f'{rel} has no test named {name!r}')
                return False
        return True

    def claim(self, c, ids, areas):
        cid = c.get('id', '<no id>')
        if cid in ids:
            self.err(cid, 'duplicate claim id')
        ids.add(cid)
        klass = c.get('claim_class')
        if klass not in CLASSES:
            return self.err(cid, f'claim_class must be exactly one of {CLASSES}')
        if c.get('area') not in areas:
            self.err(cid, f'unknown area {c.get("area")!r}')
        for key in ('statement', 'scope'):
            if not c.get(key):
                self.err(cid, f'{key} is required')
        for key in ('assumptions', 'exclusions'):
            if not isinstance(c.get(key), list) or not c[key]:
                self.err(cid, f'{key} must be listed')
        if klass != 'proved' and re.search(r'\b(theorem|proof|proved|proven)\b', c.get('statement', ''), re.I):
            self.err(cid, '"theorem"/"proof" wording is reserved for proved claims')
        if c.get('closes_acceptance') not in (None, False):
            self.err(cid, 'no claim in this dossier closes an acceptance criterion by itself')
        evidence_items = c.get('evidence') or []
        if not evidence_items:
            return self.err(cid, 'no evidence')
        tests = docs = proofs = 0
        for index, item in enumerate(evidence_items):
            where = f'{cid} evidence[{index}]'
            kind = item.get('kind')
            if kind == 'doc':
                docs += bool(self.quote(where, item.get('path', ''), item.get('quote', '')))
            elif kind == 'proof':
                proofs += self.proof(where, item)
            else:
                tests += self.test_evidence(where, item)
        if klass == 'tested' and not tests:
            self.err(cid, 'a tested claim needs at least one resolving executable test or gate')
        if klass == 'argued':
            if not docs:
                self.err(cid, 'an argued claim needs resolving quoted source text')
            if proofs:
                self.err(cid, 'an argued claim cannot cite proof evidence')
        if klass == 'proved' and not proofs:
            self.err(cid, 'a proved claim needs machine-checked proof evidence')
        if klass != 'proved' and proofs:
            self.err(cid, 'only a proved claim may cite proof evidence')
        return None

    def proof(self, where, item):
        theorems = item.get('theorems') or []
        if not theorems or not set(theorems) <= PROOF_THEOREMS:
            self.err(where, 'proof evidence names theorems outside the pinned checker inventory')
            return False
        if item.get('checker_pin') != 'khan/proofs/toolchain.json' or self.read('khan/proofs/toolchain.json') is None:
            self.err(where, 'proof evidence must cite the pinned checker')
            return False
        sources = item.get('sources') or []
        text = ''.join(self.read(s) or '' for s in sources)
        if not sources or not text:
            self.err(where, 'proof evidence must cite existing Lean sources')
            return False
        for theorem in theorems:
            if not re.search(r'\btheorem\s+' + re.escape(theorem) + r'\b', text):
                self.err(where, f'theorem {theorem} is not stated in the cited Lean sources')
                return False
        return True

    def finding(self, f, registry):
        fid = f.get('id', '<no id>')
        if fid in registry:
            self.err(fid, 'duplicate finding id')
        registry[fid] = f
        if f.get('claim_class') not in CLASSES:
            self.err(fid, f'claim_class must be exactly one of {CLASSES}')
        if f.get('status') not in STATES:
            self.err(fid, f'status must be one of {STATES}')
        if f.get('severity') not in ('release-blocking', 'major', 'minor'):
            self.err(fid, 'invalid severity')
        if not f.get('title') or not f.get('impact'):
            self.err(fid, 'title and impact are required')
        if not f.get('sources'):
            self.err(fid, 'a finding must quote source text')
        for source in f.get('sources', []):
            self.quote(fid, source.get('path', ''), source.get('quote', ''))
        regressions = regression_list(f)
        resolved = bool(regressions)
        for index, regression in enumerate(regressions):
            resolved = self.test_evidence(f'{fid} regression[{index}]', regression) and resolved
        if f.get('status') in ('mitigated', 'closed') and not resolved:
            self.err(fid, f'a {f.get("status")} finding needs a resolving regression test')
        if f.get('status') == 'closed' and not f.get('resolution'):
            self.err(fid, 'a closed finding records its resolution')
        if f.get('release_blocker') is not (f.get('status') != 'closed'):
            self.err(fid, 'release_blocker must be true exactly while the finding is not closed')

    def inherited(self, entry, registry):
        rel = entry.get('dossier', '')
        text = self.read(rel)
        if text is None:
            return self.err('inherited', f'{rel} does not exist')
        if hashlib.sha256((self.repo / rel).read_bytes()).hexdigest() != entry.get('sha256'):
            self.err('inherited', f'{rel} differs from the pinned digest {entry.get("sha256")}')
        source = json.loads(text)
        theirs = {f['id']: f for f in source.get('findings', [])}
        listed = {x.get('id'): x for x in entry.get('findings', [])}
        for missing in sorted(set(theirs) - set(listed)):
            self.err('inherited', f'omits {rel} finding {missing}')
        for fid, item in listed.items():
            their = theirs.get(fid)
            if their is None:
                self.err('inherited', f'{fid} is not a finding of {rel}')
                continue
            if item.get('status') != their['status'] or item.get('release_blocker') is not their['release_blocker'] or item.get('claim_class') != their['claim_class']:
                self.err('inherited', f'{fid} differs from {rel} (status, class or blocker)')
            registry[fid] = {'status': their['status'], 'release_blocker': their['release_blocker'], 'inherited': True}
        try:
            evidence.no_boolean_verified(source)
        except evidence.EvidenceError as error:
            self.err('inherited', str(error))

    def review(self, record):
        review = record.get('review') or {}
        authors = review.get('authors')
        if not isinstance(authors, list) or not authors:
            self.err('review', 'authors must be listed')
        status = review.get('status')
        if status not in ('unsigned', 'signed'):
            self.err('review', 'status must be unsigned or signed')
        if status == 'unsigned' and (review.get('reviewer') or review.get('signature')):
            self.err('review', 'an unsigned review must not name a reviewer or carry a signature')
        if status == 'signed':
            signature = review.get('signature') or {}
            if not review.get('reviewer') or review.get('reviewer') in (authors or []):
                self.err('review', 'the signing reviewer must be named and independent of the authors')
            if signature.get('dossier_sha256') != crf.dossier_digest(record):
                self.err('review', 'signature does not cover the current dossier contents')
            if not HEX.fullmatch(str(signature.get('artifact_sha256', ''))):
                self.err('review', 'signature artifact digest is required')
        return status

    def run(self):
        record = self.record
        try:
            crf.reject_verified_booleans(record)
            evidence.no_boolean_verified(record)
        except (crf.GateError, evidence.EvidenceError) as error:
            self.err('record', str(error))
        for field, expected in (('schema_version', 1), ('kind', 'khan-threat-model-dossier'), ('qualification', 'not-qualified'), ('publication_authorized', False)):
            if record.get(field) != expected:
                self.err('record', f'{field} must be {expected!r}')
        scope = record.get('vulnerability_scope_source') or {}
        self.quote('scope source', scope.get('path', ''), scope.get('quote', ''))
        areas = {a.get('id'): a for a in record.get('areas') or []}
        for need in AREAS:
            if need not in areas:
                self.err('areas', f'missing required area {need}')
        for aid, area in areas.items():
            for key in ('assets', 'trust_boundaries', 'attacker_capabilities', 'out_of_scope'):
                if not area.get(key):
                    self.err(f'area {aid}', f'{key} must be listed')
        claim_ids = set()
        for c in record.get('claims') or []:
            self.claim(c, claim_ids, areas)
        registry = {}
        for f in record.get('findings') or []:
            self.finding(f, registry)
            if f.get('area') not in areas:
                self.err(f.get('id', '?'), f'unknown area {f.get("area")!r}')
        for entry in record.get('inherited') or []:
            self.inherited(entry, registry)
        threats = record.get('threats') or []
        for t in threats:
            tid = t.get('id', '<no id>')
            if t.get('area') not in areas:
                self.err(tid, f'unknown area {t.get("area")!r}')
            if not t.get('threat') or not t.get('mitigation'):
                self.err(tid, 'threat and mitigation are required')
            if not t.get('claims'):
                self.err(tid, 'a threat must cite at least one claim')
            for ref in t.get('claims', []):
                if ref not in claim_ids:
                    self.err(tid, f'unknown claim {ref}')
            for ref in t.get('findings', []):
                if ref not in registry:
                    self.err(tid, f'unknown finding {ref}')
        for aid in areas:
            if not any(c.get('area') == aid for c in record.get('claims') or []):
                self.err(f'area {aid}', 'has no claim')
            if not any(t.get('area') == aid for t in threats):
                self.err(f'area {aid}', 'has no threat')
        cited = {ref for t in threats for ref in t.get('claims', [])}
        for cid in sorted(claim_ids - cited):
            self.err(cid, 'is not cited by any threat')
        self.review(record)
        self.check_doc()
        return self.errors

    def check_doc(self):
        if self.doc_text is None:
            return self.err(DOC, 'document is missing')
        if BEGIN not in self.doc_text or END not in self.doc_text:
            return self.err(DOC, f'lacks the {BEGIN} generated block')
        block = self.doc_text.split(BEGIN, 1)[1].split(END, 1)[0].strip('\n')
        if block != render(self.record).strip('\n'):
            self.err(DOC, 'generated block is stale; run verification/check_threat_model.py --write')
        return None


def summary(record):
    registry = {f['id']: f for f in record.get('findings', [])}
    for entry in record.get('inherited', []):
        for item in entry.get('findings', []):
            registry[item['id']] = item
    blockers = sorted(i for i, f in registry.items() if f.get('release_blocker'))
    classes = {k: sum(1 for c in record['claims'] if c['claim_class'] == k) for k in CLASSES}
    return {'claims': classes, 'findings': {s: sum(1 for f in registry.values() if f['status'] == s) for s in STATES}, 'release_blockers': blockers,
            'review_status': record['review']['status'], 'release_ready': not blockers and record['review']['status'] == 'signed',
            'independent_signature_authenticated': False}


def render(record):
    lines = ['| Area | Claims (tested / argued / proved) | Threats | Findings (open / mitigated / closed) |', '|---|---|---:|---|']
    for area in record['areas']:
        cl = [c for c in record['claims'] if c['area'] == area['id']]
        counts = [sum(1 for c in cl if c['claim_class'] == k) for k in CLASSES]
        fs = [f for f in record['findings'] if f['area'] == area['id']]
        fc = [sum(1 for f in fs if f['status'] == s) for s in ('open', 'mitigated', 'closed')]
        lines.append(f'| {area["title"]} (`{area["id"]}`) | {len(cl)} ({counts[0]} / {counts[1]} / {counts[2]}) | {sum(1 for t in record["threats"] if t["area"] == area["id"])} | '
                     f'{" / ".join(map(str, fc))}' + (' (' + ', '.join(f['id'] for f in fs) + ')' if fs else '') + ' |')
    s = summary(record)
    lines += ['', f'Release blockers: {", ".join(s["release_blockers"]) or "none"}. Review status: `{s["review_status"]}`; signature authenticated: no.', '',
              '| Finding | Area | Class | Status | Regression | Title |', '|---|---|---|---|---|---|']
    for f in record['findings']:
        regs = regression_list(f)
        lines.append(f'| `{f["id"]}` | `{f["area"]}` | {f["claim_class"]} | {f["status"]}{" (blocker)" if f["release_blocker"] else ""} | '
                     + (', '.join(f'`{r.get("test")}`' for r in regs) if regs else 'none: open release blocker') + f' | {f["title"].replace("|", "/")} |')
    inherited = [i for e in record.get('inherited', []) for i in e['findings']]
    if inherited:
        lines += ['', 'Inherited from the ownership dossier: ' + ', '.join(f'`{i["id"]}` ({i["status"]})' for i in inherited) + '.']
    return '\n'.join(lines) + '\n'


def distinct_tests(record):
    """Every distinct executable test cited by a claim or a regression link."""
    found = {}
    items = [e for c in record.get('claims', []) for e in c.get('evidence', [])]
    items += [r for f in record.get('findings', []) for r in regression_list(f)]
    for item in items:
        if item.get('kind') in ('rust-test', 'python-test', 'node-test'):
            found[(item['kind'], item['file'], item['test'])] = item
    return sorted(found)


def run_tests(record, repo=REPO):
    """Execute every distinct cited test; a failed, missing or filtered-out test fails the run."""
    import subprocess
    failures = []
    rust, python, node = {}, {}, []
    for kind, rel, name in distinct_tests(record):
        if kind == 'rust-test':
            parts = Path(rel).parts
            crate_dir = '/'.join(parts[:2]) if parts[1] == 'browser-compiler' else 'khan'
            stem = Path(rel).stem
            rust.setdefault((crate_dir, stem), []).append(name)
        elif kind == 'python-test':
            text = (repo / rel).read_text()
            position = text.index(f'def {name}(')
            owner = re.findall(r'^class (\w+)', text[:position], re.M)
            python.setdefault(rel, []).append(Path(rel).stem + (f'.{owner[-1]}' if owner else '') + f'.{name}')
        else:
            node.append((rel, name))
    for (crate_dir, stem), names in sorted(rust.items()):
        manifest = repo / crate_dir / 'Cargo.toml'
        cmd = ['cargo', 'test', '--offline', '--locked', '--manifest-path', str(manifest), '--test', stem, '--', '--exact', *names]
        out = subprocess.run(cmd, capture_output=True, text=True, cwd=repo)
        passed = re.search(r'test result: ok\. (\d+) passed; 0 failed; 0 ignored', out.stdout)
        if out.returncode or not passed or int(passed.group(1)) != len(names):
            failures.append(f'{stem}: expected {len(names)} passed, got {passed.group(1) if passed else "failure"}\n{out.stdout[-400:]}{out.stderr[-400:]}')
    for rel, names in sorted(python.items()):
        out = subprocess.run([sys.executable, '-m', 'unittest', *names], capture_output=True, text=True, cwd=(repo / rel).parent)
        ran = re.search(r'Ran (\d+) tests?', out.stderr)
        if out.returncode or not ran or int(ran.group(1)) != len(names):
            failures.append(f'python {rel}: expected {len(names)} tests\n{out.stderr[-600:]}')
    for rel, name in node:
        out = subprocess.run(['node', '--test', '--test-isolation=none', f'--test-name-pattern=^{re.escape(name)}$', rel], capture_output=True, text=True, cwd=repo)
        passed = re.search(r'^(?:ℹ|#) pass (\d+)', out.stdout, re.M)
        if out.returncode or not passed or int(passed.group(1)) < 1:
            failures.append(f'node {rel}: {name!r}\n{out.stdout[-400:]}')
    return failures, {'rust': sum(map(len, rust.values())), 'python': sum(map(len, python.values())), 'node': len(node)}


def write_doc():
    record = json.loads((REPO / RECORD).read_text())
    path = REPO / DOC
    text = path.read_text()
    head, rest = text.split(BEGIN, 1)
    path.write_text(f'{head}{BEGIN}\n{render(record)}{END}{rest.split(END, 1)[1]}')


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--write', action='store_true')
    ap.add_argument('--run', action='store_true', help='also execute every distinct cited test (cargo, unittest, node)')
    ap.add_argument('--release', action='store_true', help='fail while findings are open or the review is unsigned')
    args = ap.parse_args(argv)
    if args.write:
        write_doc()
    record = json.loads((REPO / RECORD).read_text())
    doc = (REPO / DOC).read_text() if (REPO / DOC).is_file() else None
    errors = Gate(record, REPO, doc).run()
    for line in errors:
        print('ERROR', line)
    s = summary(record) if not errors else {}
    print(f'{len(errors)} errors; ' + json.dumps(s))
    if crf.EXTERNAL_UNVERIFIED:
        print('external records not present in this workspace, not verified: ' + ', '.join(sorted(crf.EXTERNAL_UNVERIFIED)))
    if errors:
        return 1
    if args.run:
        failures, counts = run_tests(record)
        for line in failures:
            print('FAIL', line)
        print(f'executed {counts}; {len(failures)} failures')
        if failures:
            return 1
    if args.release and not s['release_ready']:
        print(f'release gate not satisfied: blockers {s["release_blockers"]}; review {s["review_status"]}')
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
