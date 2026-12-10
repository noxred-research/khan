#!/usr/bin/env python3
"""Pinned WebAssembly spec-testsuite numeric adapter for the shipped Khan toolchain.

The adapter reads a pinned subset of `WebAssembly/testsuite` `.wast` files (single-operation numeric modules),
rewrites each `assert_return`/`assert_trap` over an operation that Khan *defines* into a Khan program, and executes
that program through the shipped CLI in the reference runner, the LLVM native route and the production Wasm host
(Node, plus any browser receipts supplied).  It is a differential adapter, not a Wasm engine test: Khan's scalar
words are stricter than Wasm in places (shift counts, narrowing casts, remainder overflow), so a disagreement is a
*published divergence*, never a hidden failure and never a pass.

Scope is stated in every report.  Cases whose operation has no Khan word, whose input pattern Khan cannot express
(NaN payloads), or whose assertion kind tests a Wasm validator are counted separately and never as passing.
"""
from __future__ import annotations
import argparse
from collections import Counter
from fractions import Fraction
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile
from datetime import datetime, timezone

import conformance
import numeric_reference as ref
from benchmark import sha256_file

TOOLS = Path(__file__).resolve().parent
PINS_PATH = TOOLS.parent / 'conformance/cts-pins-v1.json'
DEFAULT_FILES = ('i32', 'i64', 'f32', 'f64', 'f32_cmp', 'f64_cmp', 'f32_bitwise', 'f64_bitwise', 'conversions')
CHUNK = 120
ENVIRONMENTS = ('reference', 'native', 'wasm')
PASSING = ('passed', 'trap_match')
FORMAT_OF = {'f32': 'f32', 'f64': 'f64'}
BITS_OF = {'i32': 32, 'i64': 64, 'f32': 32, 'f64': 64}

# Wasm operation -> Khan postfix words applied to the pushed operands (first operand pushed first).
INTEGER = {'add': '+', 'sub': '-', 'mul': '*', 'div_s': '/', 'rem_s': '%', 'and': '&', 'or': '|', 'xor': '^',
           'shl': '<<', 'shr_s': '>>', 'eq': '==', 'ne': '!=', 'lt_s': '<', 'le_s': '<=', 'gt_s': '>', 'ge_s': '>='}
FLOAT = {'add': '+', 'sub': '-', 'mul': '*', 'div': '/', 'eq': '==', 'ne': '!=', 'lt': '<', 'le': '<=', 'gt': '>', 'ge': '>=', 'neg': 'neg'}
COMPARISONS = {'==', '!=', '<', '<=', '>', '>='}
CONVERSIONS = {
    'i64.extend_i32_s': 'i64.cast', 'i32.wrap_i64': 'i32.cast',
    'i32.trunc_f32_s': 'i32.cast', 'i32.trunc_f64_s': 'i32.cast', 'i64.trunc_f32_s': 'i64.cast', 'i64.trunc_f64_s': 'i64.cast',
    'f32.convert_i32_s': 'f32.cast', 'f32.convert_i64_s': 'f32.cast', 'f64.convert_i32_s': 'f64.cast', 'f64.convert_i64_s': 'f64.cast',
    'f32.demote_f64': 'f32.cast', 'f64.promote_f32': 'f64.cast',
}


def suites_root(pins: dict) -> Path:
    return Path(os.environ.get(pins['root_env'], pins['default_root']))


def write_json(path: Path, value) -> None:
    """New-only; a .gz path is written with a zero mtime so identical content has identical bytes."""
    text = json.dumps(value, indent=1, ensure_ascii=False) + '\n'
    if path.suffix == '.gz':
        import gzip
        with path.open('xb') as raw, gzip.GzipFile(filename='', mode='wb', fileobj=raw, mtime=0) as handle:
            handle.write(text.encode())
    else:
        with path.open('x') as handle: handle.write(text)


def read_json(path: Path):
    if path.suffix == '.gz':
        import gzip
        return json.loads(gzip.decompress(path.read_bytes()))
    return json.loads(path.read_text())


def load_pins() -> dict:
    return json.loads(PINS_PATH.read_text())


def verify_pinned_files(pins: dict, section: str, names: list[str]) -> dict[str, str]:
    """Refuse any file whose bytes differ from the pinned digest; returns name -> digest actually read."""
    entry = pins[section]
    base = suites_root(pins) / entry['directory']
    verified = {}
    for name in names:
        expected = entry['files'].get(name)
        if expected is None:
            raise ValueError(f'{name} is not part of the pinned {section} subset')
        path = base / name
        if not path.is_file() or sha256_file(path) != expected:
            raise ValueError(f'{section}/{name} does not match its pinned SHA-256')
        verified[name] = expected
    return verified


# ---------------------------------------------------------------- .wast reading

def tokenize(text: str):
    """Yield (token, line); tokens are '(' ')' atoms and quoted strings (kept with quotes)."""
    i, line, n = 0, 1, len(text)
    while i < n:
        c = text[i]
        if c == '\n':
            line += 1; i += 1
        elif c in ' \t\r':
            i += 1
        elif c == ';' and text.startswith(';;', i):
            while i < n and text[i] != '\n': i += 1
        elif c == '(' and text.startswith('(;', i):
            depth = 1; i += 2
            while i < n and depth:
                if text.startswith('(;', i): depth += 1; i += 2
                elif text.startswith(';)', i): depth -= 1; i += 2
                else:
                    if text[i] == '\n': line += 1
                    i += 1
        elif c in '()':
            yield c, line; i += 1
        elif c == '"':
            j = i + 1
            while text[j] != '"':
                j += 2 if text[j] == '\\' else 1
            yield text[i:j + 1], line; i = j + 1
        else:
            j = i
            while j < n and text[j] not in ' \t\r\n()"' and not text.startswith(';;', j): j += 1
            yield text[i:j], line; i = j


def read_forms(text: str) -> list[tuple[int, list]]:
    """Top-level forms as (line, nested list); atoms are strings."""
    forms, stack = [], []
    for token, line in tokenize(text):
        if token == '(':
            stack.append((line, []))
        elif token == ')':
            done = stack.pop()
            if stack: stack[-1][1].append(done[1])
            else: forms.append(done)
        elif stack:
            stack[-1][1].append(token)
        else:
            raise ValueError(f'line {line}: stray atom {token!r}')
    if stack:
        raise ValueError('unbalanced .wast')
    return forms


# ---------------------------------------------------------------- spec values

def parse_int(text: str, width: int) -> int:
    value = int(text.replace('_', ''), 0)
    return (value + (1 << (width - 1))) % (1 << width) - (1 << (width - 1))


def parse_hex_float(text: str) -> Fraction:
    match = re.fullmatch(r'([+-]?)0x([0-9a-f_]*)(?:\.([0-9a-f_]*))?(?:p([+-]?[0-9]+))?', text.lower())
    if not match: raise ValueError(f'unsupported hex float {text}')
    sign, whole, fraction, exponent = match.groups()
    digits = (whole + (fraction or '')).replace('_', '')
    value = Fraction(int(digits or '0', 16), 16 ** len((fraction or '').replace('_', '')))
    value *= Fraction(2) ** int(exponent or 0)
    return -value if sign == '-' else value


def parse_float(text: str, fmt: str) -> dict:
    """-> {'bits': int} | {'nan': 'canonical'|'arithmetic'|payload-int, 'negative': bool}."""
    exponent_bits, mantissa_bits = ref.FORMATS[fmt]
    lowered = text.lower().replace('_', '')
    negative = lowered.startswith('-')
    body = lowered.lstrip('+-')
    if body.startswith('nan'):
        rest = body[3:]
        if rest == '': return {'nan': 'quiet', 'negative': negative, 'payload': 1 << (mantissa_bits - 1)}
        if rest in (':canonical', ':arithmetic'): return {'nan': rest[1:], 'negative': negative}
        return {'nan': 'payload', 'negative': negative, 'payload': int(rest[1:], 16)}
    if body == 'inf':
        return {'bits': ref.decimal_to_bits(fmt, '-inf' if negative else 'inf')}
    value = parse_hex_float(lowered) if '0x' in body else Fraction(__import__('decimal').Decimal(lowered))
    return {'bits': ref.round_fraction(fmt, value, negative_zero=negative)}


def nan_bits(fmt: str, negative: bool, payload: int) -> int:
    exponent_bits, mantissa_bits = ref.FORMATS[fmt]
    return (int(negative) << (exponent_bits + mantissa_bits)) | (((1 << exponent_bits) - 1) << mantissa_bits) | payload


# ---------------------------------------------------------------- case extraction

def export_table(module: list) -> dict[str, dict]:
    table = {}
    for item in module[1:]:
        if not isinstance(item, list) or not item or item[0] != 'func': continue
        export = next((p[1].strip('"') for p in item if isinstance(p, list) and p and p[0] == 'export'), None)
        if export is None: continue
        params = [(p[1], p[2]) for p in item if isinstance(p, list) and p and p[0] == 'param']
        results = [p[1] for p in item if isinstance(p, list) and p and p[0] == 'result']
        bodies = [p for p in item if isinstance(p, list) and p and p[0] not in ('export', 'param', 'result')]
        entry = {'params': [t for _, t in params], 'result': results[0] if results else None, 'op': None}
        if len(bodies) == 1 and isinstance(bodies[0][0], str):
            body = bodies[0]
            operands = [x for x in body[1:]]
            if all(isinstance(x, list) and x[0] == 'local.get' for x in operands) and [x[1] for x in operands] == [n for n, _ in params]:
                entry['op'] = body[0]
        table[export] = entry
    return table


def khan_plan(op: str | None) -> dict | None:
    """The Khan word sequence for a Wasm op, or None when Khan defines no corresponding word."""
    if op is None: return None
    if op in CONVERSIONS: return {'words': [CONVERSIONS[op]], 'bool': False}
    kind, _, name = op.partition('.')
    if kind in ('i32', 'i64'):
        if name == 'eqz': return {'prefix_zero': kind, 'words': ['=='], 'bool': True}
        word = INTEGER.get(name)
    elif kind in ('f32', 'f64'):
        word = FLOAT.get(name)
    else:
        word = None
    return None if word is None else {'words': [word], 'bool': word in COMPARISONS}


def literal(kind: str, value) -> str | None:
    """Khan expression pushing the spec value; None when Khan cannot express that exact pattern."""
    if kind in ('i32', 'i64'):
        return f'{value}{kind}'
    fmt = kind
    if 'nan' in value:
        # Khan can only compute a NaN; the quiet/canonical pattern is requested, not guaranteed to match bit for bit.
        return f'0.0{kind} 0.0{kind} /' if value['nan'] in ('quiet', 'canonical') else None
    bits = value['bits']
    exponent_bits, mantissa_bits = ref.FORMATS[fmt]
    if ref.is_infinite(fmt, bits):
        return f"{'-' if bits >> (exponent_bits + mantissa_bits) else ''}1.0{kind} 0.0{kind} /"
    if bits & ((1 << (exponent_bits + mantissa_bits)) - 1) == 0:
        return f'0.0{kind} neg' if bits >> (exponent_bits + mantissa_bits) else f'0.0{kind}'
    return f'{ref.shortest_decimal(fmt, bits)}{kind}'


def extract(root: Path, pins: dict, names: list[str]) -> tuple[list[dict], dict]:
    verify_pinned_files(pins, 'wasm_spec_testsuite', [f'{n}.wast' for n in names])
    cases, skipped = [], Counter()
    for name in names:
        found, not_run = parse_cases(name, (root / f'{name}.wast').read_text(encoding='utf8'))
        cases += found; skipped.update(not_run)
    return cases, dict(sorted(skipped.items()))


def parse_cases(name: str, text: str) -> tuple[list[dict], Counter]:
    cases, skipped = [], Counter()
    exports: dict[str, dict] = {}
    for line, form in read_forms(text):
        head = form[0] if form else None
        if head == 'module':
            exports = export_table(form)
        elif head in ('assert_return', 'assert_trap') and isinstance(form[1], list) and form[1][0] == 'invoke':
            cases.append(build_case(name, line, form, exports))
        else:
            skipped[f'{name}:{head}'] += 1
    return cases, skipped


def build_case(file: str, line: int, form: list, exports: dict) -> dict:
    invoke = form[1]
    export = invoke[1].strip('"')
    entry = exports.get(export)
    case = {'id': f'{file}.wast:{line}', 'file': f'{file}.wast', 'line': line, 'export': export,
            'kind': 'trap' if form[0] == 'assert_trap' else 'return', 'op': entry['op'] if entry else None}
    case['spec_args'] = [f'{a[0]} {a[1]}' for a in invoke[2:]]
    if entry is None:
        return {**case, 'status': 'unmapped_export', 'reason': 'export is not a single-operation function'}
    if entry['op'] is None:
        return {**case, 'status': 'unmapped_export', 'reason': 'export is not a single-operation function'}
    plan = khan_plan(entry['op'])
    if plan is None:
        return {**case, 'status': 'no_khan_operation', 'reason': f"Khan defines no word for {entry['op']}"}
    expressions = []
    for (kind_const, text), kind in zip((a[0:2] for a in invoke[2:]), entry['params']):
        kind_name = kind_const.split('.')[0]
        if kind_name != kind: return {**case, 'status': 'unmapped_export', 'reason': 'argument type mismatch'}
        value = parse_int(text, BITS_OF[kind]) if kind in ('i32', 'i64') else parse_float(text, kind)
        expression = literal(kind, value)
        if expression is None:
            return {**case, 'status': 'inexpressible_input', 'reason': f'Khan cannot construct {kind} {text}'}
        expressions.append(expression)
    result = entry['result']
    case.update(params=entry['params'], result=result, plan=plan, khan_word=plan['words'][0])
    if plan.get('prefix_zero'): expressions.append(f"0{plan['prefix_zero']}")
    case['snippet'] = ' '.join([*expressions, *plan['words'], 'println'])
    if case['kind'] == 'trap':
        message = form[2].strip('"')
        case['expected'] = {'trap': message, 'khan_code': khan_trap_code(entry['op'], message)}
    else:
        want = form[2:] if len(form) > 2 else []
        if len(want) != 1: return {**case, 'status': 'unmapped_export', 'reason': 'unexpected result arity'}
        kind_const, text = want[0][0], want[0][1]
        if result in ('i32', 'i64'):
            case['expected'] = {'int': parse_int(text, BITS_OF[result])}
        else:
            parsed = parse_float(text, result)
            case['expected'] = ({'nan': parsed['nan']} if 'nan' in parsed else {'bits': parsed['bits']})
    case['status'] = 'pending'
    return case


def khan_trap_code(op: str, message: str) -> str:
    if message.startswith('integer divide by zero'): return 'R001'
    if message.startswith('integer overflow'): return 'R002' if op.endswith('div_s') else 'R004'
    if message.startswith('invalid conversion to integer'): return 'R004'
    return 'unknown'


# ---------------------------------------------------------------- execution

def program(cases: list[dict]) -> str:
    return 'fn main() {\n' + '\n'.join(f" {case['snippet']}" for case in cases) + '\n}\n'


def parse_lines(stdout: str) -> list[str]:
    return stdout.split('\n')[:-1] if stdout.endswith('\n') else stdout.split('\n') if stdout else []


def observe(result: dict, expected_lines: int) -> dict:
    """Per-program observation: printed lines and the terminating trap, if any."""
    lines = parse_lines(result['stdout'])
    trap = None
    if result['termination'] != 'exited' or result['returncode'] != 0:
        codes = [c for c in result['diagnostic_codes'] if re.fullmatch(r'R\d{3}', c)]
        trap = codes[0] if codes else result['termination'] if result['termination'] != 'exited' else 'ERROR'
        if len(lines) >= expected_lines: lines = lines[:expected_lines]
    elif len(lines) != expected_lines:
        trap = 'SHORT_OUTPUT'
    return {'lines': lines, 'trap': trap, 'stderr_sha256': result.get('stderr_sha256')}


def run_reference(khan: str, work: Path, name: str, cases: list[dict]) -> dict:
    source = work / f'{name}.kh'
    source.write_text(program(cases))
    result = conformance.run_process([khan, 'run', str(source), '--steps', '1000000'], timeout=60, output_limit=4_194_304)
    return observe(result, len(cases))


def schedule(khan: str, work: Path, cases: list[dict], chunk: int = CHUNK) -> list[dict]:
    """Split into programs that each end at the first reference trap, so every later case still executes."""
    programs, index = [], 0
    while index < len(cases):
        part = cases[index:index + chunk]
        observation = run_reference(khan, work, f'schedule-{index}', part)
        if observation['trap'] == 'ERROR' or observation['trap'] is None or observation['trap'] == 'SHORT_OUTPUT':
            if observation['trap'] in ('ERROR', 'SHORT_OUTPUT'):
                raise ValueError(f"reference could not run chunk at case {part[0]['id']}: {observation['trap']}")
            programs.append(part); index += len(part)
        else:
            used = len(observation['lines']) + 1
            programs.append(part[:used]); index += used
    return programs


def build_and_run(khan: str, tools: dict, work: Path, index: int, cases: list[dict], environment: str, keep: Path | None, host: Path) -> dict:
    source = work / f'p{index:04d}.kh'
    source.write_text(program(cases))
    if environment == 'reference':
        return observe(conformance.run_process([khan, 'run', str(source), '--steps', '1000000'], timeout=60, output_limit=4_194_304), len(cases))
    suffix = 'wasm' if environment == 'wasm' else 'bin'
    output = work / f'p{index:04d}.{suffix}'
    command = [khan, 'build', str(source), *(['--target', 'wasm32-web'] if environment == 'wasm' else ['--experimental-llvm']), '-o', str(output)]
    build = _bounded(command)
    if build['returncode'] != 0:
        return {'lines': [], 'trap': 'BUILD_ERROR', 'build_stderr': build['stderr'][:500]}
    digest = sha256_file(output)
    if environment == 'native':
        run = _bounded([str(output)])
        return {**observe(run, len(cases)), 'artifact_sha256': digest}
    manifest = output.with_suffix('.web.json')
    if keep is not None:
        shutil.copy(output, keep / output.name); shutil.copy(manifest, keep / manifest.name); shutil.copy(source, keep / source.name)
    run = _bounded([tools['node']['invoked_path'], str(work / 'wasm-host.mjs'), str(host), str(manifest), str(output)])
    return {**observe(run, len(cases)), 'artifact_sha256': digest, 'manifest_sha256': sha256_file(manifest)}


def _bounded(command: list[str]) -> dict:
    # run_process caps one invocation at 60 s; native builds of the largest chunk stay well below it.
    return conformance.run_process(command, timeout=60, output_limit=4_194_304)


# ---------------------------------------------------------------- judgement

def judge(case: dict, trap: str | None, line: str | None) -> dict:
    if trap == 'unobserved' or (trap is None and line is None):
        return {'status': 'unobserved', 'counts_as_pass': False}
    if case['kind'] == 'trap':
        if trap is not None:
            ok = trap == case['expected']['khan_code']
            return {'status': 'trap_match' if ok else 'diverged_trap_kind', 'counts_as_pass': ok, 'observed_trap': trap}
        return {'status': 'diverged_returned_value', 'counts_as_pass': False, 'observed': line}
    if trap is not None:
        return {'status': 'diverged_trapped', 'counts_as_pass': False, 'observed_trap': trap}
    expected, result = case['expected'], case['result']
    if result in ('i32', 'i64'):
        text = {'true': '1', 'false': '0'}.get(line, line)
        try: observed = int(text)
        except ValueError: return {'status': 'diverged_value', 'counts_as_pass': False, 'observed': line}
        ok = observed == expected['int']
        return {'status': 'passed' if ok else 'diverged_value', 'counts_as_pass': ok, 'observed': line}
    bits = ref.decimal_to_bits(result, line)
    if 'nan' in expected:
        if ref.is_nan(result, bits):
            return {'status': 'nan_class_only', 'counts_as_pass': False, 'observed': line,
                    'reason': 'Khan prints NaN without payload; the Wasm nan:canonical/arithmetic payload is unobservable'}
        return {'status': 'diverged_value', 'counts_as_pass': False, 'observed': line}
    ok = bits == expected['bits'] and not ref.is_nan(result, bits)
    return {'status': 'passed' if ok else 'diverged_value', 'counts_as_pass': ok, 'observed': line}


def classify(cases: list[dict], programs: list[list[dict]], observed: dict[str, list[dict]]) -> None:
    """Attach per-environment judgements to each executable case (in schedule order)."""
    for environment, observations in observed.items():
        for cases_in_program, observation in zip(programs, observations):
            lines = observation['lines']
            for position, case in enumerate(cases_in_program):
                if observation['trap'] == 'BUILD_ERROR':
                    verdict = {'status': 'build_error', 'counts_as_pass': False}
                elif position < len(lines):
                    verdict = judge(case, None, lines[position])
                elif position == len(lines) and observation['trap'] not in (None,):
                    verdict = judge(case, observation['trap'], None)
                else:
                    verdict = judge(case, 'unobserved', None)
                case.setdefault('environments', {})[environment] = verdict


def divergence_list(cases: list[dict], environments: list[str]) -> list[dict]:
    """Group diverged cases by (operation, status) with the exact case ids that observe them."""
    groups: dict[tuple, dict] = {}
    for case in cases:
        if 'environments' not in case: continue
        for environment in environments:
            verdict = case['environments'].get(environment)
            if verdict and verdict['status'].startswith('diverged'):
                key = (case['op'], verdict['status'], environment)
                group = groups.setdefault(key, {'operation': case['op'], 'status': verdict['status'], 'environment': environment,
                                                'khan_word': case['khan_word'], 'case_count': 0, 'case_ids': [], 'examples': []})
                group['case_count'] += 1
                group['case_ids'].append(case['id'])
                if len(group['examples']) < 3:
                    group['examples'].append({'id': case['id'], 'spec': case['spec_args'], 'expected': case['expected'],
                                              'observed': verdict.get('observed', verdict.get('observed_trap'))})
    return sorted(groups.values(), key=lambda g: (g['operation'], g['environment'], g['status']))


def run(khan: str, names: list[str], environments: list[str], *, keep: Path | None = None, wasm_host: Path | None = None) -> dict:
    pins = load_pins()
    root = suites_root(pins) / pins['wasm_spec_testsuite']['directory']
    cases, skipped = extract(root, pins, names)
    report = execute(khan, cases, skipped, environments, keep=keep, wasm_host=wasm_host)
    report['pins'] = {'wasm_spec_testsuite': {k: pins['wasm_spec_testsuite'][k] for k in ('repository', 'commit', 'archive_sha256')},
                      'verified_file_sha256': {f'{n}.wast': pins['wasm_spec_testsuite']['files'][f'{n}.wast'] for n in names}}
    return report


def execute(khan: str, cases: list[dict], skipped: dict, environments: list[str], *, keep: Path | None = None, wasm_host: Path | None = None) -> dict:
    host = (wasm_host or TOOLS.parent / 'web/wasm-runtime.mjs').resolve()
    tools = {name: conformance.identity(command) for name, command in [('khan', khan), ('clang', 'clang'), ('node', 'node')]}
    missing = [n for n in ('khan', 'node') + (('clang',) if 'native' in environments else ()) if not tools[n]['available']]
    if missing:
        raise ValueError('missing tools: ' + ', '.join(missing))
    executable = [case for case in cases if case['status'] == 'pending']
    with tempfile.TemporaryDirectory(prefix='khan-cts-wasm-') as folder:
        work = Path(folder)
        (work / 'wasm-host.mjs').write_text(conformance.BRIDGE)
        programs = schedule(khan, work, executable)
        observed = {}
        for environment in environments:
            observed[environment] = [build_and_run(khan, tools, work, index, part, environment, keep if environment == 'wasm' else None, host)
                                     for index, part in enumerate(programs)]
        program_rows = [{'index': i, 'cases': len(part), 'first_case': part[0]['id'], 'source_sha256': hashlib.sha256(program(part).encode()).hexdigest(),
                         **{f'{environment}_{key}': observed[environment][i][key] for environment in environments
                            for key in ('artifact_sha256', 'trap') if key in observed[environment][i]}} for i, part in enumerate(programs)]
    if keep is not None and 'wasm' in environments:
        (keep / 'index.json').write_text(json.dumps({'schema_version': 1, 'kind': 'khan-cts-wasm-artifact-index', 'programs': [
            {'index': i, 'module': f'p{i:04d}.wasm', 'manifest': f'p{i:04d}.web.json', 'cases': len(part), 'first_case': part[0]['id']}
            for i, part in enumerate(programs)]}, indent=1) + '\n')
    classify(executable, programs, observed)
    divergences = divergence_list(executable, list(environments))
    for case in cases:
        if case['status'] == 'pending': case['status'] = 'executed'
        for key in ('plan', 'snippet', 'params'): case.pop(key, None)
        if 'environments' in case:
            verdicts = case.pop('environments')
            case['verdicts'] = {name: verdict['status'] for name, verdict in verdicts.items()}
            extras = {name: verdict.get('observed', verdict.get('observed_trap')) for name, verdict in verdicts.items() if not verdict['counts_as_pass']}
            if extras: case['observed'] = extras
    changed = [name for name, tool in tools.items() if tool.get('available') and sha256_file(Path(tool['resolved_path'])) != tool['sha256']]
    if changed:
        for case in executable:
            case['verdicts'] = {name: 'invalid_identity' for name in case['verdicts']}
    environment_agreement = agreement(observed, programs, environments)
    counts = {environment: dict(Counter(case['verdicts'][environment] for case in executable)) for environment in environments}
    return {
        'schema_version': 1, 'kind': 'khan-wasm-spec-numeric-observations',
        'created_at_utc': datetime.now(timezone.utc).isoformat(),
        'scope': ('Differential execution of the pinned Wasm spec-testsuite numeric subset (single-operation i32/i64/f32/f64 modules) through '
                  "Khan's shipped scalar words. assert_invalid/assert_malformed and every operation Khan has no word for are not executed. "
                  'Passing a case shows agreement on that one input/operation only; it is not Wasm engine conformance, language soundness, '
                  'GPU or browser qualification.'),
        'qualification': False, 'status': 'invalid_identity' if changed else 'observed', 'identity_changes': changed,
        'tools': tools, 'wasm_host': str(host), 'wasm_host_sources': conformance.host_identities(host), 'harness_sha256': sha256_file(Path(__file__)), 'reference_sha256': sha256_file(TOOLS / 'numeric_reference.py'),
        'environments': list(environments), 'chunk_size': CHUNK,
        'denominator': {'assertion_cases': len(cases), 'executable_cases': len(executable),
                        'status_counts': dict(Counter(case['status'] for case in cases)), 'per_environment_status_counts': counts,
                        'not_executed_form_counts': skipped},
        'environment_agreement': environment_agreement,
        'programs': program_rows,
        'divergence_list': divergences,
        'cases': cases,
        'limitations': [
            'NaN-result cases are reported nan_class_only (never passing): Khan prints NaN without payload bits.',
            'NaN inputs are produced as 0.0/0.0; their sign/payload is not verified, so only payload-insensitive outcomes are judged.',
            'Operations without a Khan word (unsigned, rotate, clz/ctz/popcnt, abs/copysign/sqrt/min/max/rounding, reinterpret) are no_khan_operation.',
            'Wasm shifts mask the count, Khan traps R003; narrowing/wrapping casts trap in Khan; INT_MIN rem -1 traps in Khan: these are divergences.',
        ],
    }


def agreement(observed: dict, programs: list, environments: list[str]) -> dict:
    """K019-AC04 style comparison: per executed program, whether every pair of environments printed identical lines and trap."""
    names = list(environments)
    result = {'compared_environments': names, 'programs': len(programs), 'identical_programs': 0, 'differing_programs': []}
    for index in range(len(programs)):
        signatures = {(tuple(observed[e][index]['lines']), observed[e][index]['trap']) for e in names}
        if len(signatures) == 1: result['identical_programs'] += 1
        else: result['differing_programs'].append(index)
    return result


def browser_merge(report: dict, receipts: list[dict]) -> dict:
    """Judge raw browser observations of the same artifacts against the pinned spec expectations."""
    import copy
    executable = [case for case in report['cases'] if case['status'] == 'executed']
    sizes = [row['cases'] for row in report['programs']]
    if sum(sizes) != len(executable):
        raise ValueError('report program sizes do not cover the executable cases')
    programs, cursor = [], 0
    for size in sizes:
        programs.append(executable[cursor:cursor + size]); cursor += size
    profiles = []
    for receipt in receipts:
        profile = {'profile_id': receipt['profile_id'], 'engine': receipt.get('engine'), 'status': receipt['status']}
        if receipt['status'] != 'collected':
            profiles.append({**profile, 'reason': receipt.get('reason')}); continue
        by_index = {row['index']: row for row in receipt['programs']}
        observations, mismatched = [], []
        for index, row in enumerate(report['programs']):
            seen = by_index.get(index)
            if seen is None or seen['module_sha256'] != row.get('wasm_artifact_sha256'):
                mismatched.append(index); observations.append({'lines': [], 'trap': 'BUILD_ERROR'}); continue
            lines = parse_lines(seen['stdout'])
            trap = None
            if seen['error'] is not None:
                trap = seen['error']['code'] if re.fullmatch(r'R\d{3}', seen['error']['code'] or '') else 'HOST_ERROR'
            elif len(lines) != len(programs[index]):
                trap = 'SHORT_OUTPUT'
            observations.append({'lines': lines[:len(programs[index])], 'trap': trap})
        judged = copy.deepcopy(executable)
        regrouped, cursor = [], 0
        for size in sizes:
            regrouped.append(judged[cursor:cursor + size]); cursor += size
        classify(judged, regrouped, {'browser': observations})
        counts = Counter(case['environments']['browser']['status'] for case in judged)
        differing = [i for i, (observed, row) in enumerate(zip(observations, report['programs']))
                     if i not in mismatched and observed['trap'] != row.get('wasm_trap')]
        profiles.append({**profile, 'user_agent': receipt['engine'].get('user_agent'), 'artifact_digest_mismatches': mismatched,
                         'status_counts': dict(counts), 'programs_with_trap_differing_from_node_wasm': differing,
                         'divergence_list': divergence_list(judged, ['browser']),
                         'case_statuses': {case['id']: case['environments']['browser']['status'] for case in judged}})
    return {'schema_version': 1, 'kind': 'khan-wasm-spec-numeric-browser-merge', 'created_at_utc': datetime.now(timezone.utc).isoformat(),
            'source_report_sha256': hashlib.sha256(json.dumps(report, sort_keys=True).encode()).hexdigest(), 'qualification': False,
            'scope': report['scope'], 'profiles': profiles}


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(prog='conformance.py cts-wasm', description=__doc__)
    sub = parser.add_subparsers(dest='command', required=True)
    runner = sub.add_parser('run')
    runner.add_argument('--khan', required=True)
    runner.add_argument('--out', type=Path, required=True)
    runner.add_argument('--files', default=','.join(DEFAULT_FILES))
    runner.add_argument('--environments', default=','.join(ENVIRONMENTS))
    runner.add_argument('--keep-artifacts', type=Path)
    runner.add_argument('--wasm-host', type=Path)
    merger = sub.add_parser('browser-merge')
    merger.add_argument('--report', type=Path, required=True)
    merger.add_argument('--receipts', type=Path, required=True)
    merger.add_argument('--out', type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        if args.command == 'browser-merge':
            report = read_json(args.report)
            receipts = [json.loads(path.read_text()) for path in sorted(args.receipts.glob('*.wasm-browser.raw.json'))]
            if not receipts: raise ValueError('no browser receipts found')
            merged = browser_merge(report, receipts)
            with args.out.open('x') as handle:
                json.dump(merged, handle, indent=1, ensure_ascii=False); handle.write('\n')
            print(json.dumps({'profiles': [{'profile_id': p['profile_id'], 'status': p['status'], 'status_counts': p.get('status_counts')} for p in merged['profiles']]}))
            return 0
        names = args.files.split(',')
        environments = args.environments.split(',')
        if not set(environments) <= set(ENVIRONMENTS) or not set(names) <= set(DEFAULT_FILES):
            print('cts-wasm refused: unknown file or environment', file=sys.stderr); return 1
        if args.keep_artifacts: args.keep_artifacts.mkdir(parents=True, exist_ok=False)
        report = run(args.khan, names, environments, keep=args.keep_artifacts, wasm_host=args.wasm_host)
        write_json(args.out, report)
    except (ValueError, OSError, KeyError) as error:
        print(f'cts-wasm refused: {error}', file=sys.stderr); return 1
    print(json.dumps({'denominator': report['denominator'], 'agreement': {k: v for k, v in report['environment_agreement'].items() if k != 'differing_programs'},
                      'divergence_groups': len(report['divergence_list']), 'qualification': False}))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
