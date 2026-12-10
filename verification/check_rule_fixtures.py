#!/usr/bin/env python3
"""Rule-to-fixture correspondence gate and soundness-dossier register checker.

Inputs are the repository-local `rule-fixture-index.json` and `dossier.json` next to this file.
The gate is tested (not proved) evidence that:

* every rule of docs/spec/ownership-model.md and every operation and diagnostic row of
  docs/spec/ownership-core.md appears in the index, and an unindexed row fails;
* every covered rule names real compiler fixtures (an executable `#[test]` whose body contains the
  declared markers) and the stage correspondence (specification row, finite model, independent
  replica, production verifier symbol, Lean constructor) that exists in the checked-in sources;
* proof identities (Lean sources, pinned toolchain, finite-model source) equal the index pins, and
  any supplied gate receipt was produced from those exact inputs;
* dossier claims carry exactly one of `tested`, `argued` or `proved`, findings cite real source text
  and real regression fixtures, unresolved findings are release blockers, and the independent
  reviewer signature is never fabricated.

It never signs, qualifies or authorizes publication. Independent review stays external.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
CORE = HERE.parent
sys.path.insert(0, str(CORE / 'tools'))
import check_ownership_proof  # noqa: E402  (theorem inventory shared with the proof gate)
import ownership_model  # noqa: E402  (rule inventory shared with the independent replica)

MAX_BYTES = 4 * 1024 * 1024
CLAIM_CLASSES = ('tested', 'argued', 'proved')
FINDING_STATES = ('open', 'mitigated', 'closed')
LEAN_OPTIONAL = {'J02'}
FAMILIES = ('model-rule', 'cleanup', 'operation', 'diagnostic')
HEX = re.compile(r'[0-9a-f]{64}\Z')
# Records that live in the other Khan repositories (noxred-research/khan-internal design records, planning register and
# infrastructure tests; khan-web-client site). They resolve under the workspace root, which is the parent of this checkout
# (or KHAN_WORKSPACE_ROOT; see khan-internal/scripts/assemble_workspace.py). When such a record is not present it cannot be
# checked here: it is listed in the report's `external_unverified` instead of failing the gate.
EXTERNAL_PREFIXES = ('docs/Khan_Plans_and_ADRs/', '.planning/', 'infrastructure/', 'website/', 'repo-roots/')
EXTERNAL_UNVERIFIED = set()


def workspace_root(core=None):
    return Path(os.environ.get('KHAN_WORKSPACE_ROOT') or (core or CORE).parent)


def external_unavailable(core, path):
    """True (and recorded) when `path` names a record owned by another Khan repository that this workspace lacks."""
    if path.startswith(EXTERNAL_PREFIXES) and not (workspace_root(core) / path).exists():
        EXTERNAL_UNVERIFIED.add(path)
        return True
    return False


class GateError(ValueError):
    pass


class Problems:
    def __init__(self):
        self.items = []

    def add(self, message):
        self.items.append(message)

    def raise_if_any(self):
        if self.items:
            raise GateError('; '.join(self.items))


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def read_text(path):
    path = Path(path)
    if not path.is_file() or path.stat().st_size > MAX_BYTES:
        raise GateError(f'missing, nonregular or oversized input: {path}')
    return path.read_text(encoding='utf8')


def read_json(path):
    value = json.loads(read_text(path))
    if not isinstance(value, dict):
        raise GateError(f'{path}: top-level value is not an object')
    return value


def reject_verified_booleans(value, where='$'):
    """Author-supplied `verified` booleans are never accepted as evidence."""
    if isinstance(value, dict):
        for key, item in value.items():
            if key in ('verified', 'is_verified', 'passed') and isinstance(item, bool):
                raise GateError(f'{where}.{key}: boolean verification claims are not evidence')
            reject_verified_booleans(item, f'{where}.{key}')
    elif isinstance(value, list):
        for position, item in enumerate(value):
            reject_verified_booleans(item, f'{where}[{position}]')


# ---------------------------------------------------------------------------------------------
# Rust source scanning: a tokenizer-level brace matcher so strings, chars and comments cannot
# unbalance a function body, and so markers inside comments never count.

def strip_and_match(text, start):
    """Return (body_without_comments, end) for the brace block opening at text[start] == '{'."""
    depth = 0
    out = []
    i = start
    length = len(text)
    while i < length:
        c = text[i]
        if text.startswith('//', i):
            end = text.find('\n', i)
            i = length if end < 0 else end
            continue
        if text.startswith('/*', i):
            nesting = 1
            i += 2
            while i < length and nesting:
                if text.startswith('/*', i):
                    nesting += 1
                    i += 2
                elif text.startswith('*/', i):
                    nesting -= 1
                    i += 2
                else:
                    i += 1
            continue
        raw = re.match(r'b?r(#*)"', text[i:i + 12])
        if raw:
            closing = '"' + raw[1]
            end = text.find(closing, i + raw.end())
            end = length if end < 0 else end + len(closing)
            out.append(text[i:end])
            i = end
            continue
        if c == '"':
            j = i + 1
            while j < length and text[j] != '"':
                j += 2 if text[j] == '\\' else 1
            out.append(text[i:j + 1])
            i = j + 1
            continue
        if c == "'":
            literal = re.match(r"'(?:\\.[^']*|[^\\'])'", text[i:i + 12])
            if literal:
                out.append(literal[0])
                i += literal.end()
                continue
        if c == '{':
            depth += 1
        elif c == '}':
            depth -= 1
            if depth == 0:
                out.append(c)
                return ''.join(out), i + 1
        out.append(c)
        i += 1
    raise GateError('unbalanced braces while extracting a Rust function body')


FUNCTION = re.compile(r'((?:[ \t]*#\[[^\n]*\]\s*)+)(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+(\w+)\s*[<(]')


def rust_tests(text):
    """Map test-function name -> comment-stripped body for every executable `#[test]` function."""
    tests = {}
    for match in FUNCTION.finditer(text):
        attributes = match[1]
        if not re.search(r'#\[test\]', attributes) or re.search(r'#\[(?:ignore|cfg\(test\)|cfg\(any\(\))', attributes):
            continue
        brace = text.find('{', match.end())
        if brace < 0:
            continue
        body, _ = strip_and_match(text, brace)
        tests[match[2]] = body
    return tests


def rust_enum_variants(text, name):
    match = re.search(r'\benum\s+' + re.escape(name) + r'\s*\{', text)
    if not match:
        raise GateError(f'enum {name} not found')
    body, _ = strip_and_match(text, match.end() - 1)
    variants = set()
    depth = 0
    for line in body.splitlines()[1:]:
        if depth == 0:
            found = re.match(r'\s{4}([A-Z]\w*)', line)
            if found and not line.lstrip().startswith(('#', '//')):
                variants.add(found[1])
        depth += line.count('{') + line.count('(') - line.count('}') - line.count(')')
    return variants


# ---------------------------------------------------------------------------------------------
# Specification row inventories

def table_rows(text, heading):
    """First-cell labels of the markdown table under `## heading` (exact heading text)."""
    match = re.search(r'^## ' + re.escape(heading) + r'\s*$', text, re.M)
    if not match:
        raise GateError(f'specification heading not found: {heading}')
    rest = text[match.end():]
    following = re.search(r'^## ', rest, re.M)
    section = rest[:following.start()] if following else rest
    rows = []
    for line in section.splitlines():
        cells = [cell.strip() for cell in line.strip().strip('|').split('|')] if line.startswith('|') else None
        if not cells or set(cells[0]) <= set('-: ') or cells[0] in ('Operation', 'Code', 'Rule'):
            continue
        rows.append(cells[0])
    return rows


def spec_inventories(core):
    specs = {}
    model_text = read_text(core / 'docs/spec/ownership-model.md')
    rows = re.findall(r'^\| ([MTVJL]\d\d) ([^|]+?) \|', model_text, re.M)
    specs['model'] = {identifier: label for identifier, label in rows}
    specs['cleanup'] = re.findall(r'^\| (Terminal cleanup) \|', model_text, re.M)
    core_text = read_text(core / 'docs/spec/ownership-core.md')
    specs['operations'] = table_rows(core_text, 'Operations')
    codes = []
    for label in table_rows(core_text, 'Diagnostics and verification budgets'):
        codes.extend(part.strip() for part in label.split('/') if part.strip())
    specs['diagnostics'] = codes
    return specs


# ---------------------------------------------------------------------------------------------
# Index validation

def step_constructors(text, where):
    block = text.split('inductive Step : State → State → Prop where\n', 1)
    if len(block) != 2:
        raise GateError(f'Lean Step relation not found in {where}')
    constructors = []
    for line in block[1].splitlines():
        if not line.startswith('  '):
            break
        if line.startswith('  | '):
            constructors.append(line[4:].split(' ')[0])
    return constructors


def lean_inventory(core):
    """Step constructors, theorem names and definitions of the three checked Lean modules."""
    base = read_text(core / 'proofs/OwnerLoans.lean')
    typed = read_text(core / 'proofs/OwnerLoansTyped.lean')
    control = read_text(core / 'proofs/OwnerLoansControl.lean')
    theorems = lambda text: set(re.findall(r'^theorem (\w+)', text, re.M))
    return {
        'OwnerLoans': {'constructors': step_constructors(base, 'OwnerLoans'), 'theorems': theorems(base)},
        'OwnerLoans.Typed': {'constructors': step_constructors(typed, 'OwnerLoansTyped'), 'theorems': theorems(typed)},
        'OwnerLoans.Control': {'constructors': [], 'theorems': theorems(control),
                               'definitions': set(re.findall(r'^(?:def|structure|inductive) (\w+)', control, re.M))},
    }


def report_exclusions(core):
    text = read_text(core / 'examples/ownership_model.rs')
    match = re.search(r'const EXCLUDED:\s*\[&str;\s*\d+\]\s*=\s*\[([^\]]*)\]', text)
    if not match:
        raise GateError('finite model source does not declare its exclusions')
    return set(re.findall(r'"([^"]+)"', match[1]))


def check_fixture(fixture, rule_id, cache, problems, core):
    where = f'{rule_id} fixture {fixture.get("file")}::{fixture.get("test")}'
    if set(fixture) - {'file', 'test', 'markers', 'role'}:
        problems.add(f'{where}: unknown fields')
    path = fixture.get('file', '')
    if not isinstance(path, str) or not path.startswith('tests/') or not path.endswith('.rs') or '..' in path:
        problems.add(f'{where}: fixtures must be compiler integration tests under tests/')
        return
    if path not in cache:
        try:
            cache[path] = rust_tests(read_text(core / path))
        except (GateError, OSError) as error:
            cache[path] = error
    tests = cache[path]
    if isinstance(tests, Exception):
        problems.add(f'{where}: {tests}')
        return
    body = tests.get(fixture.get('test'))
    if body is None:
        problems.add(f'{where}: no executable #[test] function with that name')
        return
    markers = fixture.get('markers')
    if not isinstance(markers, list) or not markers or not all(isinstance(m, str) and m for m in markers):
        problems.add(f'{where}: a fixture needs at least one marker proving it exercises the rule')
        return
    for marker in markers:
        if marker not in body:
            problems.add(f'{where}: marker {marker!r} is not in the test body')
    if fixture.get('role') not in ('positive', 'negative', 'both'):
        problems.add(f'{where}: role must be positive, negative or both')


def check_stage(rule, stages, core, texts, problems, exclusion_scopes):
    where = rule['id']
    family = rule['family']
    needs = {'model-rule': ('model', 'replica', 'production', 'lean'),
             'cleanup': ('model', 'replica', 'production', 'lean'), 'operation': ('production',),
             'diagnostic': ('production',)}[family]
    if where in LEAN_OPTIONAL:
        # No Lean statement exists for this rule; it must say so through the proof-scope exclusion.
        needs = tuple(stage for stage in needs if stage != 'lean')
        if not any(exclusion_scopes.get(ref) == 'proof' for ref in rule.get('exclusions', [])):
            problems.add(f'{where}: a rule without a Lean statement must cite a proof-scope exclusion')
    for stage in needs:
        if stage not in stages:
            if family == 'operation' and stage == 'model':
                continue
            problems.add(f'{where}: missing stage correspondence {stage}')
    if set(stages) - {'model', 'replica', 'production', 'lean'}:
        problems.add(f'{where}: unknown stage names')
    model = stages.get('model')
    if model is not None and model.get('marker') not in texts['model']:
        problems.add(f'{where}: model marker {model.get("marker")!r} not in examples/ownership_model.rs')
    replica = stages.get('replica')
    if replica is not None:
        if 'rule' in replica and replica['rule'] != where:
            problems.add(f'{where}: replica rule must be the rule itself')
        if 'rule' in replica and where not in ownership_model.ALL_RULES:
            problems.add(f'{where}: not a rule of the independent replica')
        if 'function' in replica and f'def {replica["function"]}(' not in texts['replica']:
            problems.add(f'{where}: replica function {replica["function"]!r} not in tools/ownership_model.py')
        if not ({'rule', 'function'} & set(replica)):
            problems.add(f'{where}: replica stage names neither rule nor function')
    production = stages.get('production')
    if production is not None:
        if 'variant' in production:
            enumeration = production.get('enum')
            variants = texts['variants'].get(enumeration)
            if variants is None or production['variant'] not in variants:
                problems.add(f'{where}: production variant {enumeration}::{production["variant"]} not in src/ownership.rs')
        elif 'marker' in production:
            if production['marker'] not in texts['production']:
                problems.add(f'{where}: production marker {production["marker"]!r} not in src/ownership.rs')
        else:
            problems.add(f'{where}: production stage names no variant or marker')
    lean = stages.get('lean')
    if lean is not None:
        fields = (('constructors', 'OwnerLoans', 'constructors'), ('theorems', 'OwnerLoans', 'theorems'),
                  ('typed_constructors', 'OwnerLoans.Typed', 'constructors'),
                  ('typed_theorems', 'OwnerLoans.Typed', 'theorems'),
                  ('control_definitions', 'OwnerLoans.Control', 'definitions'),
                  ('control_theorems', 'OwnerLoans.Control', 'theorems'))
        if set(lean) - {field for field, _, _ in fields} or not any(lean.get(field) for field, _, _ in fields):
            problems.add(f'{where}: lean stage names no constructor, definition or theorem, or unknown fields')
        for field, namespace, kind in fields:
            for name in lean.get(field, []):
                if name not in texts['lean'][namespace][kind]:
                    problems.add(f'{where}: Lean {field} entry {name!r} not in {namespace}')


def check_index(index, core=CORE):
    """Validate the index against the checked-in sources; raise GateError listing every defect."""
    problems = Problems()
    reject_verified_booleans(index)
    for field, expected in (('schema_version', 1), ('kind', 'khan-rule-fixture-index'), ('claim_class', 'tested'),
                            ('qualification', 'not-qualified'), ('publication_authorized', False)):
        if index.get(field) != expected:
            problems.add(f'index {field} must be {expected!r}')
    # Proof identity: any drift of the proof or finite-model inputs makes the index stale.
    pins = index.get('proof_identity', {})
    expected_paths = set(check_ownership_proof.PROOF_FILES) | {'examples/ownership_model.rs'}
    if set(pins) != expected_paths:
        problems.add(f'proof_identity must pin exactly {sorted(expected_paths)}')
    for relative, pinned in pins.items():
        if not isinstance(pinned, str) or not HEX.fullmatch(pinned):
            problems.add(f'proof_identity {relative}: invalid digest')
        elif not (core / relative).is_file() or sha256(core / relative) != pinned:
            problems.add(f'stale proof identity: {relative} differs from the index pin')
    try:
        specs = spec_inventories(core)
        lean = lean_inventory(core)
        production_text = read_text(core / 'src/ownership.rs')
        texts = {'model': read_text(core / 'examples/ownership_model.rs'),
                 'replica': read_text(core / 'tools/ownership_model.py'),
                 'production': production_text, 'lean': lean,
                 'variants': {name: rust_enum_variants(production_text, name) for name in ('Op', 'Terminator')}}
        declared_exclusions = report_exclusions(core)
    except (GateError, OSError) as error:
        problems.add(str(error))
        problems.raise_if_any()
    if specs['model'] != ownership_model.ALL_RULES:
        problems.add('specification rule table differs from the independent replica rule inventory')
    trusted = {entry.get('id'): entry for entry in index.get('trusted_components', [])}
    exclusions = {entry.get('id'): entry for entry in index.get('exclusions', [])}
    if len(trusted) != len(index.get('trusted_components', [])) or len(exclusions) != len(index.get('exclusions', [])):
        problems.add('duplicate trusted component or exclusion identifiers')
    for entry in trusted.values():
        if not all(isinstance(entry.get(key), str) and entry[key] for key in ('name', 'assumption')):
            problems.add(f'trusted component {entry.get("id")}: name and assumption are required')
    for entry in exclusions.values():
        if not all(isinstance(entry.get(key), str) and entry[key] for key in ('construct', 'reason', 'owner_task')):
            problems.add(f'exclusion {entry.get("id")}: construct, reason and owner_task are required')
    labels = {entry.get('model_report_label') for entry in exclusions.values() if entry.get('model_report_label')}
    if labels != declared_exclusions:
        problems.add(f'exclusion labels {sorted(labels)} differ from the finite model report {sorted(declared_exclusions)}')
    rules = index.get('rules', [])
    seen_ids = set()
    spec_keys = {'model-rule': set(specs['model']), 'cleanup': set(specs['cleanup']),
                 'operation': set(specs['operations']), 'diagnostic': set(specs['diagnostics'])}
    covered_keys = {family: set() for family in FAMILIES}
    used_trusted, used_exclusions, fixture_cache = set(), set(), {}
    fixture_count = 0
    by_id = {rule.get('id'): rule for rule in rules}
    for rule in rules:
        identifier = rule.get('id')
        family = rule.get('family')
        if identifier in seen_ids or not isinstance(identifier, str):
            problems.add(f'duplicate or invalid rule id {identifier!r}')
            continue
        seen_ids.add(identifier)
        if family not in FAMILIES:
            problems.add(f'{identifier}: unknown family {family!r}')
            continue
        key = rule.get('spec_key')
        if key not in spec_keys[family]:
            problems.add(f'{identifier}: spec_key {key!r} is not a row of the {family} specification table')
        elif key in covered_keys[family]:
            problems.add(f'{identifier}: spec row {key!r} is indexed twice')
        else:
            covered_keys[family].add(key)
        status = rule.get('status')
        for text_field in ('title',):
            if not isinstance(rule.get(text_field), str) or not rule[text_field]:
                problems.add(f'{identifier}: {text_field} required')
        for ref_field, registry, used in (('trusted', trusted, used_trusted), ('exclusions', exclusions, used_exclusions)):
            refs = rule.get(ref_field)
            if not isinstance(refs, list) or not refs:
                problems.add(f'{identifier}: {ref_field} must be a non-empty list')
                continue
            for ref in refs:
                if ref not in registry:
                    problems.add(f'{identifier}: unknown {ref_field} reference {ref!r}')
                used.add(ref)
        if status == 'excluded':
            if not rule.get('reason') or not rule.get('owner_task'):
                problems.add(f'{identifier}: an excluded rule needs reason and owner_task')
            if rule.get('fixtures'):
                problems.add(f'{identifier}: an excluded rule must not claim fixtures')
            continue
        if status != 'covered':
            problems.add(f'{identifier}: status must be covered or excluded')
            continue
        if not isinstance(rule.get('covered_constructs'), list) or not rule['covered_constructs']:
            problems.add(f'{identifier}: covered rule must name covered constructs')
        fixtures = rule.get('fixtures')
        if not isinstance(fixtures, list) or not fixtures:
            problems.add(f'{identifier}: covered rule has no compiler fixture')
            fixtures = []
        for fixture in fixtures:
            fixture_count += 1
            check_fixture(fixture, identifier, fixture_cache, problems, core)
        stages = rule.get('stages', {})
        if not isinstance(stages, dict):
            problems.add(f'{identifier}: stages must be an object')
            stages = {}
        check_stage(rule, stages, core, texts, problems, {key: entry.get('scope') for key, entry in exclusions.items()})
        links = rule.get('model_rules', [])
        if family == 'operation':
            if links:
                for link in links:
                    if link not in specs['model']:
                        problems.add(f'{identifier}: model_rules references unknown rule {link!r}')
            elif not any(exclusions.get(ref, {}).get('scope') == 'model' for ref in rule.get('exclusions', [])):
                problems.add(f'{identifier}: operation outside the finite model must cite a model-scope exclusion')
    for family, keys in spec_keys.items():
        for missing in sorted(keys - covered_keys[family]):
            problems.add(f'specification {family} row {missing!r} has no index entry')
    for unused in sorted(set(trusted) - used_trusted):
        problems.add(f'trusted component {unused} is never referenced')
    for unused in sorted(set(exclusions) - used_exclusions):
        problems.add(f'exclusion {unused} is never referenced')
    # Theorem inventory: exactly the proof gate's required set; each theorem names rules or invariants.
    theorem_entries = index.get('theorems', [])
    expected_sets = {'OwnerLoans': check_ownership_proof.THEOREMS,
                     'OwnerLoans.Typed': check_ownership_proof.TYPED_THEOREMS,
                     'OwnerLoans.Control': check_ownership_proof.CONTROL_THEOREMS}
    names = []
    for namespace, expected in expected_sets.items():
        listed = [entry.get('name') for entry in theorem_entries if entry.get('namespace', 'OwnerLoans') == namespace]
        names += [f'{namespace}.{name}' for name in listed]
        if len(listed) != len(set(listed)) or set(listed) != expected:
            problems.add(f'theorem inventory for {namespace} must equal the proof gate set exactly')
    for entry in theorem_entries:
        namespace = entry.get('namespace', 'OwnerLoans')
        if namespace not in lean or entry.get('name') not in lean[namespace]['theorems']:
            problems.add(f'theorem {entry.get("name")} is not declared in {namespace}')
        if entry.get('role') not in ('support', 'headline', 'invariant', 'cleanup'):
            problems.add(f'theorem {entry.get("name")}: invalid role')
        for ref in entry.get('rules', []):
            if ref not in by_id:
                problems.add(f'theorem {entry.get("name")} references unknown rule {ref!r}')
    for namespace, field in (('OwnerLoans', 'constructors'), ('OwnerLoans.Typed', 'typed_constructors')):
        indexed = {c for rule in rules for c in rule.get('stages', {}).get('lean', {}).get(field, [])}
        if set(lean[namespace]['constructors']) != indexed:
            problems.add(f'Lean {namespace} Step constructors and indexed rule constructors differ')
    problems.raise_if_any()
    return {'rules': len(rules), 'by_family': {family: sum(1 for r in rules if r['family'] == family) for family in FAMILIES},
            'fixture_references': fixture_count,
            'distinct_fixtures': sorted({f'{f["file"]}::{f["test"]}' for r in rules for f in r.get('fixtures', [])}),
            'excluded_rules': [r['id'] for r in rules if r['status'] == 'excluded'],
            'trusted_components': sorted(trusted), 'exclusions': sorted(exclusions),
            'theorems': sorted(names), 'proof_identity': pins}


# ---------------------------------------------------------------------------------------------
# Receipts: dated observations bound to the index pins

def check_proof_receipt(receipt, index):
    reject_verified_booleans(receipt)
    problems = Problems()
    if receipt.get('kind') != 'khan-scoped-owner-loans-proof' or receipt.get('claim_class') != 'proved':
        problems.add('proof receipt is not a proved owner-loans receipt')
    if receipt.get('qualification') != 'not-qualified' or receipt.get('publication_authorized') is not False:
        problems.add('proof receipt must remain not-qualified and unpublished')
    pins = index['proof_identity']
    inputs = receipt.get('inputs', {})
    for relative in check_ownership_proof.PROOF_FILES:
        if inputs.get(relative) != pins[relative]:
            problems.add(f'stale proof identity: receipt input {relative} differs from the index pin')
    if set(receipt.get('positive', {}).get('theorems', {})) != check_ownership_proof.THEOREMS:
        problems.add('proof receipt does not report every required theorem')
    if receipt.get('mutant', {}).get('exit_code') != 1 or set(receipt.get('mutant', {}).get('witnesses', {})) != check_ownership_proof.WITNESSES:
        problems.add('proof receipt lacks the killed conflicting-loan mutant')
    extensions = {entry.get('name'): entry for entry in receipt.get('extensions', [])}
    for extension in check_ownership_proof.EXTENSIONS:
        entry = extensions.get(extension['name'])
        if entry is None or set(entry.get('theorems', {})) != extension['theorems']:
            problems.add(f'proof receipt does not report every {extension["name"]} theorem')
            continue
        killed = {mutant.get('file'): mutant for mutant in entry.get('mutants', [])}
        for module, _, witnesses, _ in extension['mutants']:
            mutant = killed.get(f'proofs/{module}.lean')
            if mutant is None or mutant.get('exit_code') != 1 or set(mutant.get('witnesses', {})) != witnesses:
                problems.add(f'proof receipt lacks the killed {module} mutant')
    if receipt.get('checker', {}).get('independent_signature_verified') is not False:
        problems.add('proof receipt must record that no independent signature was verified')
    problems.raise_if_any()
    return {'theorems': len(receipt['positive']['theorems']) + sum(len(e['theorems']) for e in receipt['extensions']),
            'mutants': 1 + sum(len(e['mutants']) for e in receipt['extensions']),
            'checker': receipt['checker']['version']}


def check_model_receipt(receipt, index, core=CORE):
    reject_verified_booleans(receipt)
    problems = Problems()
    if receipt.get('kind') != 'khan-finite-ownership-model-gate' or receipt.get('claim_class') != 'tested':
        problems.add('model receipt is not a tested finite-model gate receipt')
    if receipt.get('qualification') != 'not-qualified' or receipt.get('publication_authorized') is not False:
        problems.add('model receipt must remain not-qualified and unpublished')
    pinned = index['proof_identity']['examples/ownership_model.rs']
    if receipt.get('inputs', {}).get('model_sha256') != pinned:
        problems.add('stale proof identity: model receipt was produced from a different finite-model source')
    if receipt.get('model', {}).get('compiled_source_sha256', {}).get('model') != pinned:
        problems.add('stale proof identity: compiled model embeds a different finite-model source')
    independent = receipt.get('independent_model')
    rules = {}
    if not isinstance(independent, dict) or set(independent.get('rules', {})) != set(ownership_model.RULES):
        problems.add('model receipt lacks per-rule independent evidence for every rule')
    else:
        rules.update(independent['rules'])
        typed = independent.get('typed', {})
        rules.update({rule: counts for rule, counts in typed.get('rules', {}).items() if rule in ownership_model.TYPED_RULES})
        rules.update(independent.get('control_rules', {}))
        if set(rules) != set(ownership_model.ALL_RULES):
            problems.add('model receipt lacks typed or control-flow rule evidence')
        for rule, counts in rules.items():
            if not counts.get('accepted') or not counts.get('rejected'):
                problems.add(f'rule {rule} has a vacuous accepted/rejected denominator')
        model = receipt['model']
        for field in ('states', 'accepted_transitions', 'rejected_transitions'):
            if independent.get(field) != model.get(field):
                problems.add(f'independent model and compiled model disagree on {field}')
            if typed.get(field if field == 'states' else field) != model.get('typed_model', {}).get(field):
                problems.add(f'independent typed model and compiled typed model disagree on {field}')
        for field, value in independent.get('control_flow', {}).items():
            if model.get('control_flow', {}).get(field) != value:
                problems.add(f'independent control-flow model and compiled model disagree on {field}')
        if len(receipt.get('canaries', [])) != len(ownership_model.CANARIES) or not all(
                entry.get('killed') is True and entry.get('exit_code') == 1 for entry in receipt['canaries']):
            problems.add('model receipt does not show every new-construct canary killed')
    problems.raise_if_any()
    current_verifier = sha256(core / 'src/ownership.rs')
    return {'states': receipt['model']['states'], 'typed_states': receipt['model']['typed_model']['states'],
            'rules_with_evidence': sorted(rules),
            'verifier_sha256_at_observation': receipt['inputs']['verifier_sha256'],
            'verifier_unchanged_since_observation': receipt['inputs']['verifier_sha256'] == current_verifier}


# ---------------------------------------------------------------------------------------------
# Dossier

def quote_present(core, path, quote):
    if external_unavailable(core, path):
        return True
    target = (workspace_root(core) / path)
    try:
        text = read_text(target)
    except GateError:
        return False
    return re.sub(r'\s+', ' ', quote) in re.sub(r'\s+', ' ', text)


def check_regression(item, indexed_fixtures, core, problems, where):
    """A regression link is an indexed compiler fixture or a named executable Python test."""
    if 'python_test' in item:
        path = item.get('file', '')
        if not path.endswith('.py') or '..' in path or not path.startswith(('verification/', 'tools/')):
            problems.add(f'{where}: Python regression tests live under verification/ or tools/')
            return
        try:
            text = read_text(core / path)
        except GateError as error:
            problems.add(f'{where}: {error}')
            return
        if not re.search(r'^\s+def ' + re.escape(item['python_test']) + r'\(self\)', text, re.M):
            problems.add(f'{where}: Python test {item["python_test"]} not found in {path}')
    elif (item.get('file'), item.get('test')) not in indexed_fixtures:
        problems.add(f'{where}: regression fixture is not in the rule-fixture index')


def check_dossier(dossier, index, core=CORE, release=False):
    """Validate claim classes, the regression-linked finding register and the review record."""
    reject_verified_booleans(dossier)
    problems = Problems()
    for field, expected in (('schema_version', 1), ('kind', 'khan-soundness-dossier'), ('qualification', 'not-qualified'),
                            ('publication_authorized', False)):
        if dossier.get(field) != expected:
            problems.add(f'dossier {field} must be {expected!r}')
    rule_ids = {rule['id'] for rule in index['rules']}
    indexed_fixtures = {(f['file'], f['test']) for rule in index['rules'] for f in rule.get('fixtures', [])}
    fixture_cache = {}
    claim_ids = set()
    class_counts = dict.fromkeys(CLAIM_CLASSES, 0)
    for claim in dossier.get('claims', []):
        identifier = claim.get('id')
        if identifier in claim_ids:
            problems.add(f'duplicate claim id {identifier}')
        claim_ids.add(identifier)
        klass = claim.get('claim_class')
        if klass not in CLAIM_CLASSES:
            problems.add(f'{identifier}: claim_class must be exactly one of {CLAIM_CLASSES}')
            continue
        class_counts[klass] += 1
        statement = claim.get('statement', '')
        if not statement or not claim.get('scope') or not claim.get('exclusions'):
            problems.add(f'{identifier}: statement, scope and exclusions are required')
        if klass != 'proved' and re.search(r'\b(theorem|proof|proved|proven)\b', statement, re.I):
            problems.add(f'{identifier}: "theorem"/"proof" wording is reserved for proved claims')
        for ref in claim.get('rules', []):
            if ref not in rule_ids:
                problems.add(f'{identifier}: unknown rule reference {ref}')
        assumptions = claim.get('assumptions')
        if not isinstance(assumptions, list) or not assumptions:
            problems.add(f'{identifier}: assumptions must be listed')
        evidence = claim.get('evidence', [])
        if not evidence:
            problems.add(f'{identifier}: no evidence')
        kinds = set()
        for item in evidence:
            kind = item.get('kind')
            kinds.add(kind)
            if kind == 'fixture':
                key = (item.get('file'), item.get('test'))
                if key not in indexed_fixtures:
                    problems.add(f'{identifier}: evidence fixture {key} is not in the rule-fixture index')
            elif kind == 'gate':
                if not (core / item.get('path', '/missing')).is_file():
                    problems.add(f'{identifier}: gate {item.get("path")} does not exist')
                if not item.get('command'):
                    problems.add(f'{identifier}: gate evidence records its command')
            elif kind == 'proof':
                theorems = item.get('theorems', [])
                if not theorems or not set(theorems) <= (check_ownership_proof.THEOREMS | check_ownership_proof.TYPED_THEOREMS | check_ownership_proof.CONTROL_THEOREMS):
                    problems.add(f'{identifier}: proof evidence names theorems outside the pinned checker inventory')
                if item.get('checker_pin') != 'proofs/toolchain.json' or not (core / 'proofs/toolchain.json').is_file():
                    problems.add(f'{identifier}: proof evidence must cite the pinned checker')
            elif kind == 'review':
                kinds.add('review')
            else:
                problems.add(f'{identifier}: unknown evidence kind {kind!r}')
        if klass == 'tested' and not kinds & {'fixture', 'gate'}:
            problems.add(f'{identifier}: a tested claim needs an executed fixture or gate')
        if klass == 'proved' and 'proof' not in kinds:
            problems.add(f'{identifier}: a proved claim needs machine-checked proof evidence')
        if klass == 'argued':
            if kinds - {'review'} and not kinds <= {'review', 'fixture', 'gate'}:
                problems.add(f'{identifier}: invalid argued evidence')
            if claim.get('closes_acceptance'):
                problems.add(f'{identifier}: an argued claim never closes an acceptance criterion')
        elif claim.get('closes_acceptance') not in (None, False):
            problems.add(f'{identifier}: no claim in this dossier closes an acceptance criterion by itself')
    registry = {}
    for finding in dossier.get('findings', []):
        identifier = finding.get('id')
        if identifier in registry:
            problems.add(f'duplicate finding id {identifier}')
        registry[identifier] = finding
        if finding.get('claim_class') not in CLAIM_CLASSES:
            problems.add(f'{identifier}: claim_class must be exactly one of {CLAIM_CLASSES}')
        state = finding.get('status')
        if state not in FINDING_STATES:
            problems.add(f'{identifier}: status must be one of {FINDING_STATES}')
        if finding.get('severity') not in ('release-blocking', 'major', 'minor'):
            problems.add(f'{identifier}: invalid severity')
        sources = finding.get('sources', [])
        if not sources:
            problems.add(f'{identifier}: a finding must cite source text')
        for source in sources:
            if not quote_present(core, source.get('path', ''), source.get('quote', '\0')):
                problems.add(f'{identifier}: quoted source text not found in {source.get("path")}')
        regression = finding.get('regression')
        if regression is not None:
            check_regression(regression, indexed_fixtures, core, problems, identifier)
        if state in ('mitigated', 'closed') and regression is None:
            problems.add(f'{identifier}: a {state} finding needs a regression fixture')
        if state == 'closed' and not finding.get('resolution'):
            problems.add(f'{identifier}: a closed finding records its resolution')
        if finding.get('release_blocker') is not (state != 'closed'):
            problems.add(f'{identifier}: release_blocker must be true exactly while the finding is not closed')
    for threat in dossier.get('threats', []):
        identifier = threat.get('id')
        if threat.get('claim_class') not in CLAIM_CLASSES:
            problems.add(f'{identifier}: threat claim_class must be exactly one of {CLAIM_CLASSES}')
        if not threat.get('threat') or not threat.get('mitigation'):
            problems.add(f'{identifier}: threat and mitigation are required')
        for item in threat.get('evidence', []):
            if 'doctest_marker' in item:
                try:
                    present = item['doctest_marker'] in read_text(core / item.get('file', 'missing'))
                except GateError:
                    present = False
                if not present:
                    problems.add(f'{identifier}: doctest marker not found in {item.get("file")}')
            elif 'python_test' in item:
                check_regression(item, indexed_fixtures, core, problems, identifier)
            else:
                check_fixture({**item, 'role': item.get('role', 'negative')}, identifier, fixture_cache, problems, core)
        for ref in threat.get('findings', []):
            if ref not in registry:
                problems.add(f'{identifier}: unknown finding {ref}')
    review = dossier.get('review', {})
    authors = review.get('authors')
    if not isinstance(authors, list) or not authors:
        problems.add('review record must list the dossier authors')
    status = review.get('status')
    if status not in ('unsigned', 'signed'):
        problems.add('review status must be unsigned or signed')
    if status == 'unsigned' and (review.get('reviewer') or review.get('signature')):
        problems.add('an unsigned review must not name a reviewer or carry a signature')
    if status == 'signed':
        signature = review.get('signature') or {}
        if not review.get('reviewer') or review.get('reviewer') in (authors or []):
            problems.add('the signing reviewer must be named and independent of the authors')
        if signature.get('dossier_sha256') != dossier_digest(dossier):
            problems.add('signature does not cover the current dossier contents')
        if not HEX.fullmatch(str(signature.get('artifact_sha256', ''))):
            problems.add('signature artifact digest is required')
    problems.raise_if_any()
    blockers = sorted(identifier for identifier, finding in registry.items() if finding['release_blocker'])
    release_failures = []
    if blockers:
        release_failures.append(f'unresolved findings are release blockers: {blockers}')
    if status != 'signed':
        release_failures.append('independent reviewer signature is absent')
    if release and release_failures:
        raise GateError('release gate not satisfied: ' + '; '.join(release_failures))
    return {'claims': class_counts, 'findings': {state: sum(1 for f in registry.values() if f['status'] == state)
                                                for state in FINDING_STATES},
            'release_blockers': blockers, 'review_status': status,
            'release_ready': not release_failures,
            'independent_signature_authenticated': False}


def dossier_digest(dossier):
    """Digest of the dossier without its signature block, so a signature covers every claim, threat and finding."""
    stripped = json.loads(json.dumps(dossier))
    review = stripped.get('review', {})
    stripped['review'] = {key: review.get(key) for key in ('authors', 'required')}
    return hashlib.sha256(json.dumps(stripped, sort_keys=True, separators=(',', ':')).encode()).hexdigest()


# ---------------------------------------------------------------------------------------------
# Executing the fixtures

def run_fixtures(index, core=CORE):
    """Run every distinct indexed fixture with `cargo test --exact`; a vacuous or failing run fails."""
    targets = {}
    for rule in index['rules']:
        for fixture in rule.get('fixtures', []):
            targets.setdefault(Path(fixture['file']).stem, set()).add(fixture['test'])
    results = {}
    for target, names in sorted(targets.items()):
        command = ['cargo', 'test', '--locked', '--offline', '--test', target, '--', '--exact', *sorted(names)]
        done = subprocess.run(command, cwd=core, capture_output=True, text=True, timeout=3600)
        summary = re.findall(r'test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored', done.stdout)
        passed = sum(int(item[1]) for item in summary)
        failed = sum(int(item[2]) for item in summary)
        ignored = sum(int(item[3]) for item in summary)
        results[target] = {'requested': len(names), 'passed': passed, 'failed': failed, 'ignored': ignored,
                           'exit_code': done.returncode, 'command': command}
        if done.returncode or failed or ignored or passed != len(names):
            sys.stderr.write(done.stdout[-4000:] + done.stderr[-4000:])
            raise GateError(f'fixture execution failed for test target {target}: {results[target]}')
    return results


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--index', type=Path, default=HERE / 'rule-fixture-index.json')
    parser.add_argument('--dossier', type=Path, default=HERE / 'dossier.json')
    parser.add_argument('--proof-receipt', type=Path, help='receipt.json from tools/check_ownership_proof.py')
    parser.add_argument('--model-receipt', type=Path, help='JSON from tools/ownership_model.py --binary')
    parser.add_argument('--run', action='store_true', help='execute every indexed fixture with cargo test --exact')
    parser.add_argument('--release', action='store_true', help='fail while findings are unresolved or the review is unsigned')
    args = parser.parse_args(argv)
    try:
        index = read_json(args.index)
        report = {'schema_version': 1, 'kind': 'khan-rule-fixture-gate', 'claim_class': 'tested',
                  'qualification': 'not-qualified', 'publication_authorized': False}
        report['index'] = check_index(index)
        report['dossier'] = check_dossier(read_json(args.dossier), index, release=args.release)
        if args.proof_receipt:
            report['proof_receipt'] = check_proof_receipt(read_json(args.proof_receipt), index)
        if args.model_receipt:
            report['model_receipt'] = check_model_receipt(read_json(args.model_receipt), index)
        if args.run:
            report['fixture_execution'] = run_fixtures(index)
        report['external_unverified'] = sorted(EXTERNAL_UNVERIFIED)
        print(json.dumps(report, indent=2))
    except (GateError, OSError, ValueError, KeyError, TypeError, subprocess.TimeoutExpired) as error:
        print(f'rule-to-fixture gate failed: {error}', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
