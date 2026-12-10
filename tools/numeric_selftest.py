#!/usr/bin/env python3
"""`numeric-selftest@v1`: pinned WGSL built-in accuracy corpus, correctly rounded oracle and divergence analysis.

generate   write the frozen corpus (inputs restricted to each operation's accuracy domain, expected values from
           the exact reference in numeric_reference.py, bounds quoted from the pinned WGSL specification revision)
verify     regenerate in memory and require byte equality with the committed corpus
analyze    turn a raw browser run (khan-numeric-selftest-raw) into per-operation error statistics, run-to-run and
           restart-to-restart stability, and the divergence list; the list is a pure function of the raw samples
"""
from __future__ import annotations
import argparse
import base64
import hashlib
import json
import struct
import sys
from fractions import Fraction
from pathlib import Path

import numeric_reference as ref
from benchmark import sha256_file

TOOLS = Path(__file__).resolve().parent
CORPUS_PATH = TOOLS.parent / 'conformance/numeric-selftest-v1.json'
KHAN_CORPUS_PATH = TOOLS.parent / 'conformance/numeric-selftest-khan-wgsl-v1.json'
CORPORA = {'wgsl-builtins': CORPUS_PATH, 'khan-wgsl': KHAN_CORPUS_PATH}
SAMPLES = {'f32': 384, 'f16': 256}
STABILITY = {'runs_per_session': 5, 'sessions': 3}
TWO = Fraction(2)
SPEC_PIN = 'wgsl_specification'


class SplitMix64:
    """Khan-owned PRNG: the value stream is part of the corpus contract (ADR-K017), never a library default."""
    def __init__(self, seed: int): self.state = seed & (2**64 - 1)
    def next(self) -> int:
        self.state = (self.state + 0x9E3779B97F4A7C15) & (2**64 - 1)
        z = self.state
        z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & (2**64 - 1)
        z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & (2**64 - 1)
        return z ^ (z >> 31)
    def uniform(self) -> Fraction: return Fraction(self.next() >> 11, 1 << 53)
    def below(self, n: int) -> int: return self.next() % n


def seed_for(name: str) -> int:
    return int.from_bytes(hashlib.sha256(f'khan-numeric-selftest-v1/{name}'.encode()).digest()[:8], 'little')


def value(fmt: str, bits: int) -> Fraction:
    exact = ref.bits_to_fraction(fmt, bits)
    assert isinstance(exact, Fraction)
    return exact


def rnd(fmt: str, exact: Fraction) -> int:
    return ref.round_fraction(fmt, exact)


MIN_NORMAL = {'f32': TWO ** -126, 'f16': TWO ** -14}
MAX_FINITE = {'f32': value('f32', 0x7f7fffff), 'f16': value('f16', 0x7bff)}
PI = Fraction(ref.pi())
SIGN = {'f32': 1 << 31, 'f16': 1 << 15}


def log_uniform_positive(fmt: str, rng: SplitMix64, low: Fraction, high: Fraction) -> int:
    """Random pattern with value in [low, high], uniform over representable binades then mantissas."""
    low_bits, high_bits = rnd(fmt, low), rnd(fmt, high)
    while True:
        bits = low_bits + rng.below(high_bits - low_bits + 1)
        if low <= value(fmt, bits) <= high: return bits


def pattern_in(fmt: str, rng: SplitMix64, low: Fraction, high: Fraction, *, signed: bool = False) -> int:
    bits = log_uniform_positive(fmt, rng, low, high)
    return bits | SIGN[fmt] if signed and rng.below(2) else bits


def real_uniform(fmt: str, rng: SplitMix64, low: Fraction, high: Fraction) -> int:
    while True:
        bits = rnd(fmt, low + (high - low) * rng.uniform())
        if low <= value(fmt, bits) <= high: return bits


def largest_at_most(fmt: str, limit: Fraction) -> int:
    bits = rnd(fmt, limit)
    return bits if value(fmt, bits) <= limit else bits - 1 if bits & ~SIGN[fmt] else bits + 1


def pinned(fmt: str, text: str) -> int:
    return ref.decimal_to_bits(fmt, text)


# ---- per-operation specification -------------------------------------------------------------

def op_specs() -> list[dict]:
    specs = []
    for fmt in ('f32', 'f16'):
        sin_abs = {'f32': ('2^-11', TWO ** -11), 'f16': ('2^-7', TWO ** -7)}[fmt]
        log_abs = {'f32': ('2^-21', TWO ** -21), 'f16': ('2^-7', TWO ** -7)}[fmt]
        atan_ulp = {'f32': 4096, 'f16': 5}[fmt]
        exp_base = {'f32': 3, 'f16': 1}[fmt]
        x_floor = MIN_NORMAL[fmt]
        specs += [
            {'id': f'sin.{fmt}', 'op': 'sin', 'format': fmt, 'arity': 1,
             'domain': f'x in [-pi, pi] (real pi), finite {fmt}', 'bound': {'kind': 'absolute', 'text': f'absolute error at most {sin_abs[0]}', 'value': sin_abs[0]}},
            {'id': f'cos.{fmt}', 'op': 'cos', 'format': fmt, 'arity': 1,
             'domain': f'x in [-pi, pi] (real pi), finite {fmt}', 'bound': {'kind': 'absolute', 'text': f'absolute error at most {sin_abs[0]}', 'value': sin_abs[0]}},
            {'id': f'exp.{fmt}', 'op': 'exp', 'format': fmt, 'arity': 1,
             'domain': 'x in [-87, 88]' if fmt == 'f32' else 'x in [-9, 11]',
             'domain_note': 'the pinned specification states no input range for exp; inputs are limited to those whose exact result is a finite normal number, where ULP is defined without flush-to-zero or overflow rules',
             'bound': {'kind': 'ulp_affine', 'text': f'{exp_base} + 2 * |x| ULP', 'base': exp_base, 'slope': 2}},
            {'id': f'log.{fmt}', 'op': 'log', 'format': fmt, 'arity': 1,
             'domain': f'x positive normal {fmt}', 'bound': {'kind': 'absolute_in_interval_else_ulp', 'text': f'absolute error at most {log_abs[0]} on [0.5, 2.0], otherwise 3 ULP', 'value': log_abs[0], 'ulp': 3}},
            {'id': f'inverseSqrt.{fmt}', 'op': 'inverseSqrt', 'format': fmt, 'arity': 1,
             'domain': f'x positive normal {fmt}', 'bound': {'kind': 'ulp', 'text': '2 ULP', 'ulp': 2}},
            {'id': f'sqrt.{fmt}', 'op': 'sqrt', 'format': fmt, 'arity': 1,
             'domain': f'x positive normal {fmt}', 'bound': {'kind': 'inherited_sqrt', 'text': 'inherited from 1.0 / inverseSqrt(x): inverseSqrt within 2 ULP, then division within 2.5 ULP', 'inverse_sqrt_ulp': 2, 'division_ulp_x2': 5}},
            {'id': f'fma.{fmt}', 'op': 'fma', 'format': fmt, 'arity': 3,
             'domain': f'x, y, z normal {fmt} with normal finite x*y and an exactly zero or normal finite result', 'bound': {'kind': 'inherited_fma', 'text': 'inherited from x * y + z: any value between the fused and the separately rounded evaluation'}},
            {'id': f'atan2.{fmt}', 'op': 'atan2', 'format': fmt, 'arity': 2,
             'domain': ('|x| in [2^-126, 2^126], y finite normal, additionally 2^-100 <= |y/x| <= 2^100 so the result is normal' if fmt == 'f32'
                        else '|x| in [2^-14, 2^14], y finite normal, additionally 2^-10 <= |y/x| <= 2^10 so the result is normal'),
             'bound': {'kind': 'ulp', 'text': f'{atan_ulp} ULP', 'ulp': atan_ulp}},
        ]
    return specs


KHAN_KERNELS = {
    'add': 'kernel k_add(in a Buffer<f32>, in b Buffer<f32>, inout out Buffer<f32>) {\n    out gpu.index\n    a gpu.index gpu.load\n    b gpu.index gpu.load\n    +\n    gpu.store\n}\n',
    'sub': 'kernel k_sub(in a Buffer<f32>, in b Buffer<f32>, inout out Buffer<f32>) {\n    out gpu.index\n    a gpu.index gpu.load\n    b gpu.index gpu.load\n    -\n    gpu.store\n}\n',
    'mul': 'kernel k_mul(in a Buffer<f32>, in b Buffer<f32>, inout out Buffer<f32>) {\n    out gpu.index\n    a gpu.index gpu.load\n    b gpu.index gpu.load\n    *\n    gpu.store\n}\n',
    'muladd': 'kernel k_muladd(in a Buffer<f32>, in b Buffer<f32>, in c Buffer<f32>, inout out Buffer<f32>) {\n    out gpu.index\n    a gpu.index gpu.load\n    b gpu.index gpu.load\n    *\n    c gpu.index gpu.load\n    +\n    gpu.store\n}\n',
}


def khan_op_specs() -> list[dict]:
    """Operations the shipped Khan WGSL path can emit today (f32 add, sub, mul and the unfused-source multiply-add).
    Division, negation, sqrt, fma and every transcendental are rejected by the kernel profile (E0503) and are recorded as absent."""
    correct = {'kind': 'correctly_rounded', 'text': 'correctly rounded (WGSL concrete-expression table: x + y, x - y, x * y)'}
    return [
        {'id': 'khan.add.f32', 'op': 'add', 'format': 'f32', 'arity': 2, 'source': 'khan-emitted', 'khan_kernel': KHAN_KERNELS['add'],
         'domain': 'x, y normal f32 (or zero); exact x + y zero or a finite normal f32', 'bound': correct},
        {'id': 'khan.sub.f32', 'op': 'sub', 'format': 'f32', 'arity': 2, 'source': 'khan-emitted', 'khan_kernel': KHAN_KERNELS['sub'],
         'domain': 'x, y normal f32 (or zero); exact x - y zero or a finite normal f32', 'bound': correct},
        {'id': 'khan.mul.f32', 'op': 'mul', 'format': 'f32', 'arity': 2, 'source': 'khan-emitted', 'khan_kernel': KHAN_KERNELS['mul'],
         'domain': 'x, y normal f32 (or zero); exact x * y zero or a finite normal f32', 'bound': correct},
        {'id': 'khan.muladd.f32', 'op': 'muladd', 'format': 'f32', 'arity': 3, 'source': 'khan-emitted', 'khan_kernel': KHAN_KERNELS['muladd'],
         'domain': 'x, y, z normal f32 with normal finite x*y and an exactly zero or normal finite result',
         'bound': {'kind': 'inherited_fma', 'text': 'x * y + z may be fused or not: any value between the fused and the separately rounded evaluation'}},
    ]


KHAN_ABSENT = {
    'div': 'the kernel profile rejects `/` (E0503); WGSL x / y is 2.5 ULP in the pinned table', 'neg': 'rejects `neg` (E0503)',
    'sqrt': 'no kernel word exists', 'fma': 'no kernel word exists; muladd is the nearest emitted form',
    'sin/cos/exp/log/inverseSqrt/atan2': 'no kernel word exists (examples/gpu-ports/unsupported/softmax.kh records exp as unsupported)',
}


def exact_value(spec: dict, inputs: list[Fraction]) -> Fraction:
    op = spec['op']
    if op == 'add': return inputs[0] + inputs[1]
    if op == 'sub': return inputs[0] - inputs[1]
    if op == 'mul': return inputs[0] * inputs[1]
    if op == 'muladd': return inputs[0] * inputs[1] + inputs[2]
    if op == 'sin': return ref.sin_exact(inputs[0])
    if op == 'cos': return ref.cos_exact(inputs[0])
    if op == 'exp': return ref.exp_exact(inputs[0])
    if op == 'log': return ref.log_exact(inputs[0])
    if op == 'inverseSqrt': return ref.inverse_sqrt_exact(inputs[0])
    if op == 'sqrt': return ref.sqrt_exact(inputs[0])
    if op == 'fma': return inputs[0] * inputs[1] + inputs[2]
    if op == 'atan2': return ref.atan2_exact(inputs[0], inputs[1])
    raise ValueError(op)


def in_domain(spec: dict, bits: list[int]) -> bool:
    fmt, op = spec['format'], spec['op']
    xs = [ref.bits_to_fraction(fmt, b) for b in bits]
    if any(not isinstance(x, Fraction) for x in xs): return False
    normal = lambda x: x == 0 or abs(x) >= MIN_NORMAL[fmt]
    if not all(normal(x) for x in xs): return False
    x = xs[0]
    if op in ('sin', 'cos'): return abs(x) <= PI
    if op == 'exp':
        low, high = (-87, 88) if fmt == 'f32' else (-9, 11)
        return low <= x <= high
    if op in ('log', 'inverseSqrt', 'sqrt'): return x >= MIN_NORMAL[fmt]
    if op in ('add', 'sub', 'mul'):
        result = {'add': xs[0] + xs[1], 'sub': xs[0] - xs[1], 'mul': xs[0] * xs[1]}[op]
        return result == 0 or MIN_NORMAL[fmt] <= abs(result) <= MAX_FINITE[fmt]
    if op in ('fma', 'muladd'):
        product = xs[0] * xs[1]
        result = product + xs[2]
        return abs(product) >= MIN_NORMAL[fmt] and abs(product) <= MAX_FINITE[fmt] and (result == 0 or MIN_NORMAL[fmt] <= abs(result) <= MAX_FINITE[fmt])
    if op == 'atan2':
        y, xv = xs
        low, high = (TWO ** -126, TWO ** 126) if fmt == 'f32' else (TWO ** -14, TWO ** 14)
        ratio_low, ratio_high = (TWO ** -100, TWO ** 100) if fmt == 'f32' else (TWO ** -10, TWO ** 10)
        return low <= abs(xv) <= high and y != 0 and abs(y) >= MIN_NORMAL[fmt] and ratio_low <= abs(y / xv) <= ratio_high
    return False


def sample_inputs(spec: dict) -> list[list[int]]:
    fmt, op, arity = spec['format'], spec['op'], spec['arity']
    count = SAMPLES[fmt]
    rng = SplitMix64(seed_for(spec['id']))
    P = lambda text: pinned(fmt, text)
    neg = lambda bits: bits | SIGN[fmt]
    rows: list[list[int]] = []
    seen: set = set()

    def fixed(*row: int) -> None:
        if not in_domain(spec, list(row)) or len(row) != arity:
            raise ValueError(f"{spec['id']}: boundary input outside the accuracy domain: {row}")
        if row not in seen: seen.add(row); rows.append(list(row))

    def draw(make) -> None:
        while len(rows) < count:
            row = tuple(make(len(rows)))
            if in_domain(spec, list(row)) and row not in seen: seen.add(row); rows.append(list(row))

    floor, ceiling = MIN_NORMAL[fmt], MAX_FINITE[fmt]
    if op in ('sin', 'cos'):
        top = largest_at_most(fmt, PI)
        for text in ('1.0', '0.5', '2.0', '3.0', '0.1'): fixed(P(text)); fixed(neg(P(text)))
        fixed(P('0.0'))
        for bits in (top, largest_at_most(fmt, PI / 2), largest_at_most(fmt, PI / 2) + 1, largest_at_most(fmt, PI / 4), rnd(fmt, floor)): fixed(bits); fixed(neg(bits))
        draw(lambda i: (real_uniform(fmt, rng, -PI, PI),) if i % 2 else (pattern_in(fmt, rng, floor, PI, signed=True),))
    elif op == 'exp':
        low, high = (-87, 88) if fmt == 'f32' else (-9, 11)
        for text in ('0.0', '1.0', '-1.0', '0.5', '-0.5', str(low), str(high), '0.0001', '-0.0001'): fixed(P(text))
        fixed(rnd(fmt, floor)); fixed(neg(rnd(fmt, floor)))
        draw(lambda i: (real_uniform(fmt, rng, Fraction(low), Fraction(high)),) if i % 3 else (pattern_in(fmt, rng, floor, Fraction(high if fmt == 'f32' else 8), signed=True),))
    elif op in ('log', 'inverseSqrt', 'sqrt'):
        for text in ('1.0', '2.0', '4.0', '0.25', '0.5', '3.0', '10.0'): fixed(P(text))
        for bits in (rnd(fmt, floor), rnd(fmt, ceiling), P('1.0') + 1, P('1.0') - 1, P('2.0') + 1, P('0.5') - 1, P('0.5') + 1): fixed(bits)
        draw(lambda i: (pattern_in(fmt, rng, floor, ceiling),) if i % 3 == 0 else (real_uniform(fmt, rng, Fraction(1, 2), Fraction(2)),) if i % 3 == 1 else (pattern_in(fmt, rng, Fraction(1, 16), Fraction(16)),))
    elif op in ('add', 'sub'):
        sign = 1 if op == 'add' else -1
        for xs_, ys_ in (('1.0', '1.0'), ('1.0', '0.5'), ('0.1', '0.2'), ('3.0', '-3.0'), ('1.0', '-1.0')): fixed(P(xs_), P(ys_))
        def make(i: int):
            x = pattern_in(fmt, rng, Fraction(1, 2 ** 60), Fraction(2 ** 60), signed=True)
            if i % 4 == 0:  # near-exact cancellation
                y = x ^ SIGN[fmt] if sign == 1 else x
                y += rng.below(5) - 2
                return (x, y)
            if i % 4 == 1:  # operands of very different magnitude (sticky-bit rounding)
                return (x, pattern_in(fmt, rng, Fraction(1, 2 ** 100), Fraction(1, 2 ** 20), signed=True))
            return (x, pattern_in(fmt, rng, Fraction(1, 2 ** 60), Fraction(2 ** 60), signed=True))
        draw(make)
    elif op == 'mul':
        for xs_, ys_ in (('1.0', '1.0'), ('3.0', '0.5'), ('0.1', '0.1'), ('1.5', '1.5'), ('-2.0', '3.0')): fixed(P(xs_), P(ys_))
        fixed(rnd(fmt, TWO ** -63), rnd(fmt, TWO ** -63))
        draw(lambda i: (pattern_in(fmt, rng, Fraction(1, 2 ** 60), Fraction(2 ** 60), signed=True), pattern_in(fmt, rng, Fraction(1, 2 ** 60), Fraction(2 ** 60), signed=True)))
    elif op in ('fma', 'muladd'):
        limit = 40 if fmt == 'f32' else 4
        low, high = TWO ** -limit, TWO ** limit
        fixed(P('1.0'), P('1.0'), P('1.0')); fixed(P('2.0'), P('3.0'), P('-6.0')); fixed(P('1.5'), P('1.5'), P('-2.25'))
        fixed(P('3.0'), P('0.1'), P('-0.3')); fixed(P('1.0') + 1, P('1.0') + 1, P('-1.0'))
        def make(i: int):
            row = [pattern_in(fmt, rng, low, high, signed=True) for _ in range(3)]
            if i % 4 == 0:  # near-exact cancellation: z = -rn(x*y) moved by up to one pattern step
                product = rnd(fmt, value(fmt, row[0]) * value(fmt, row[1]))
                row[2] = neg(product & ~SIGN[fmt]) if not product & SIGN[fmt] else product & ~SIGN[fmt]
                row[2] += rng.below(3) - 1
            return row
        draw(make)
    elif op == 'atan2':
        for ys, xs in (('1.0', '1.0'), ('1.0', '-1.0'), ('-1.0', '1.0'), ('-1.0', '-1.0'), ('1.0', '2.0'), ('2.0', '1.0'), ('0.5', '-3.0'), ('-7.0', '0.25')): fixed(P(ys), P(xs))
        limit = 126 if fmt == 'f32' else 14
        def make(i: int):
            if i % 2: return (pattern_in(fmt, rng, Fraction(1, 64), Fraction(64), signed=True), pattern_in(fmt, rng, Fraction(1, 64), Fraction(64), signed=True))
            return (pattern_in(fmt, rng, floor, ceiling, signed=True), pattern_in(fmt, rng, TWO ** -limit, TWO ** limit, signed=True))
        draw(make)
    return rows


def generate(kind: str = 'wgsl-builtins') -> dict:
    pins = json.loads((TOOLS.parent / 'conformance/cts-pins-v1.json').read_text())
    operations = []
    for spec in (op_specs() if kind == 'wgsl-builtins' else khan_op_specs()):
        rows = sample_inputs(spec)
        fmt = spec['format']
        expected = [rnd(fmt, exact_value(spec, [value(fmt, b) for b in row])) for row in rows]
        operations.append({**spec, 'input_bits': [[f'{b:0{4 if fmt == "f16" else 8}x}' for b in row] for row in rows],
                           'expected_bits': [f'{b:0{4 if fmt == "f16" else 8}x}' for b in expected]})
    khan = kind == 'khan-wgsl'
    return {
        'schema_version': 1, 'kind': 'khan-numeric-selftest-corpus', 'id': 'numeric-selftest-khan-wgsl@v1' if khan else 'numeric-selftest@v1',
        'purpose': ('Khan-emitted WGSL arithmetic (kernels built by the shipped CLI at collection time) against the same pinned accuracy table; K029-AC08, P013-T02' if khan
                    else 'WGSL built-in accuracy self-test for environment profiles (ADR-K029 numeric self-test); K029-AC08, P013-T02'),
        **({'khan_wgsl': {'build': 'khan build <kernel>.kh --target webgpu-wgsl -o <out>.wgsl on the digest-recorded CLI; the emitted WGSL and its reflection are hashed in every raw file',
                          'dispatch': 'binding order from the emitted WGSL: input buffers, output buffer, uniform params (length at offset 0), fault word initialised to 0xffffffff and required unchanged',
                          'absent_operations': KHAN_ABSENT}} if khan else {}),
        'specification': {'pin': SPEC_PIN, 'repository': pins[SPEC_PIN]['repository'], 'commit': pins[SPEC_PIN]['commit'],
                          'file_sha256': pins[SPEC_PIN]['files']['wgsl/index.bs'], 'section': pins[SPEC_PIN]['accuracy_section']},
        'oracle': {'kind': 'exact rational arithmetic, round-to-nearest-even', 'implementation': 'khan/tools/numeric_reference.py',
                   'implementation_sha256': sha256_file(TOOLS / 'numeric_reference.py'), 'precision_decimal_digits': ref.PRECISION},
        'prng': {'algorithm': 'splitmix64', 'seed': 'first 8 bytes little-endian of sha256("khan-numeric-selftest-v1/<operation id>")'},
        'stability': STABILITY, 'samples_per_operation': SAMPLES,
        'encoding': 'f32 inputs/results are 8 hex digits of the binary32 pattern; f16 inputs are 4 hex digits (device input word = the f16 pattern), f16 expected_bits are 4 hex digits; f16 device results are widened exactly to binary32',
        'f16_requires_feature': 'shader-f16',
        'operations': operations,
    }


def canonical(corpus: dict) -> str:
    return json.dumps(corpus, indent=1, sort_keys=False) + '\n'


# ---- analysis ----------------------------------------------------------------------------------

def decode_samples(encoded: str, count: int) -> list[int]:
    raw = base64.b64decode(encoded)
    if len(raw) != 4 * count: raise ValueError('raw sample length mismatch')
    return list(struct.unpack(f'<{count}I', raw))


def ulp_bound(spec: dict, x: Fraction) -> Fraction:
    bound = spec['bound']
    if bound['kind'] == 'ulp_affine': return bound['base'] + bound['slope'] * abs(x)
    return Fraction(bound['ulp'])


def judge_sample(spec: dict, inputs: list[Fraction], observed_bits: int, cache: dict) -> dict:
    """-> {'exact_match','abs_error','ulp_error','within'} for one device result (bits already in the op's format)."""
    fmt = spec['format']
    key = (spec['id'], tuple(inputs))
    if key not in cache:
        exact = exact_value(spec, inputs)
        cache[key] = (exact, rnd(fmt, exact))
    exact, correct = cache[key]
    observed = ref.bits_to_fraction(fmt, observed_bits)
    if not isinstance(observed, Fraction):
        return {'exact_match': False, 'abs_error': None, 'ulp_error': None, 'within': False, 'note': 'non-finite result inside the accuracy domain'}
    error = abs(observed - exact)
    ulp = ref.ulp(fmt, exact)
    kind = spec['bound']['kind']
    if kind == 'correctly_rounded':
        within = observed_bits == correct
    elif kind in ('absolute',):
        within = error <= Fraction(2) ** int(spec['bound']['value'].split('^')[1])
    elif kind == 'absolute_in_interval_else_ulp':
        if Fraction(1, 2) <= inputs[0] <= 2:
            within = error <= Fraction(2) ** int(spec['bound']['value'].split('^')[1])
        else:
            within = error <= spec['bound']['ulp'] * ulp
    elif kind in ('ulp', 'ulp_affine'):
        within = error <= ulp_bound(spec, inputs[0]) * ulp
    elif kind == 'inherited_sqrt':
        inverse = ref.inverse_sqrt_exact(inputs[0])
        spread = Fraction(spec['bound']['inverse_sqrt_ulp']) * ref.ulp(fmt, inverse)
        candidates = []
        for y in (inverse - spread, inverse + spread):
            quotient = 1 / y
            candidates += [quotient - Fraction(spec['bound']['division_ulp_x2'], 2) * ref.ulp(fmt, quotient),
                           quotient + Fraction(spec['bound']['division_ulp_x2'], 2) * ref.ulp(fmt, quotient)]
        within = min(candidates) <= observed <= max(candidates)
    elif kind == 'inherited_fma':
        product, unfused = value(fmt, rnd(fmt, inputs[0] * inputs[1])), None
        unfused = value(fmt, rnd(fmt, product + inputs[2]))
        fused = value(fmt, correct)
        within = min(unfused, fused) <= observed <= max(unfused, fused)
    else:
        raise ValueError(kind)
    return {'exact_match': observed_bits == correct, 'abs_error': error, 'ulp_error': error / ulp if ulp else None, 'within': within}


def reconstruct_runs(raw: dict, corpus: dict) -> list[list[dict[str, list[int]]]]:
    """sessions -> runs -> {op id: results}; later runs are stored as sparse differences from the session's first run."""
    sessions = []
    for session in raw['sessions']:
        runs, first = [], None
        for run in session['runs']:
            if first is None:
                full = {op_id: decode_samples(text, len(next(o for o in corpus['operations'] if o['id'] == op_id)['expected_bits'])) for op_id, text in run['results'].items()}
                first = full
                runs.append(full)
            else:
                rebuilt = {op_id: list(values) for op_id, values in first.items()}
                for op_id, changes in run.get('differences', {}).items():
                    for index, bits in changes.items(): rebuilt[op_id][int(index)] = bits
                digest = hashlib.sha256(b''.join(struct.pack(f'<{len(v)}I', *v) for _, v in sorted(rebuilt.items()))).hexdigest()
                if digest != run['sha256']: raise ValueError('raw run digest mismatch')
                runs.append(rebuilt)
        sessions.append(runs)
    return sessions


def widen(spec: dict, device_bits: int) -> int | None:
    """Device word -> pattern in the op's own format; f16 results arrive widened to binary32 and must be exactly an f16 value."""
    if spec['format'] == 'f32': return device_bits
    exact = ref.bits_to_fraction('f32', device_bits)
    if not isinstance(exact, Fraction): return None
    narrowed = ref.round_fraction('f16', exact, negative_zero=bool(device_bits >> 31))
    return narrowed if ref.bits_to_fraction('f16', narrowed) == exact else None


def analyze(raw: dict, corpus: dict) -> dict:
    if raw.get('corpus_sha256') != hashlib.sha256(canonical(corpus).encode()).hexdigest():
        raise ValueError('raw samples do not belong to this corpus')
    sessions = reconstruct_runs(raw, corpus)
    cache: dict = {}
    operations, divergence = [], []
    for spec in corpus['operations']:
        fmt = spec['format']
        rows = [[value(fmt, int(b, 16)) for b in row] for row in spec['input_bits']]
        expected = [int(b, 16) for b in spec['expected_bits']]
        if spec['id'] in raw.get('skipped_operations', {}):
            operations.append({'id': spec['id'], 'status': 'unmeasured', 'reason': raw['skipped_operations'][spec['id']]}); continue
        first = sessions[0][0][spec['id']]
        judged, differing, violations, widened_bad = [], 0, [], 0
        for index, (inputs, device) in enumerate(zip(rows, first)):
            observed = widen(spec, device)
            if observed is None:
                widened_bad += 1
                violations.append({'index': index, 'note': 'result is not an exact f16 value'}); continue
            verdict = judge_sample(spec, inputs, observed, cache)
            judged.append((index, verdict))
            if observed != expected[index]: differing += 1
            if not verdict['within']:
                violations.append({'index': index, 'input_bits': spec['input_bits'][index], 'observed_bits': f'{observed:0{4 if fmt == "f16" else 8}x}', 'expected_bits': spec['expected_bits'][index],
                                   'abs_error': None if verdict.get('abs_error') is None else float(verdict['abs_error']), 'ulp_error': None if verdict.get('ulp_error') is None else float(verdict['ulp_error'])})
        finite = [v for _, v in judged if v.get('abs_error') is not None]
        max_abs = max((v['abs_error'] for v in finite), default=Fraction(0))
        max_ulp = max((v['ulp_error'] for v in finite if v['ulp_error'] is not None), default=Fraction(0))
        runs = [run[spec['id']] for session in sessions for run in session]
        run_unstable = sum(1 for run in sessions[0][1:] if run[spec['id']] != first)
        restart_unstable = sum(1 for session in sessions[1:] if session[0][spec['id']] != first)
        worst = max(finite, key=lambda v: v['ulp_error'] or 0, default=None)
        row = {'id': spec['id'], 'format': fmt, 'samples': len(rows), 'exact_matches': sum(1 for _, v in judged if v['exact_match']),
               'differing_from_correctly_rounded': differing, 'violations': len(violations),
               'max_abs_error': float(max_abs), 'max_ulp_error': float(max_ulp), 'bound': spec['bound']['text'],
               'status': 'spec-violation' if violations else 'within-spec',
               'stability': {'runs_total': len(runs), 'runs_differing_from_first_within_session': run_unstable, 'sessions_differing_from_first': restart_unstable,
                             'stable': run_unstable == 0 and restart_unstable == 0 and all(r == first for r in runs)}}
        operations.append(row)
        if differing or violations:
            divergence.append({'test_id': f"numeric-selftest@v1/{spec['id']}", **{k: row[k] for k in ('id', 'format', 'differing_from_correctly_rounded', 'violations', 'max_abs_error', 'max_ulp_error', 'bound', 'status')},
                               'samples': len(rows), 'first_violations': violations[:5]})
    return {'operations': operations, 'divergence_list': divergence,
            'blocks_qualification': any(o.get('status') == 'spec-violation' for o in operations)}


# ---- published divergence list ---------------------------------------------------------------

def _digest(path: Path) -> str:
    return sha256_file(path)


def _load(path: Path):
    if path.suffix == '.gz':
        import gzip
        return json.loads(gzip.decompress(path.read_bytes()))
    return json.loads(path.read_text())


def analysis_for(raw_path: Path, corpus: dict) -> dict:
    raw = _load(raw_path)
    if raw.get('status') != 'collected':
        return {'profile_id': raw['profile_id'], 'status': raw.get('status'), 'reason': raw.get('reason'), 'requested_adapter_mode': raw.get('requested_adapter_mode')}
    return {'profile_id': raw['profile_id'], 'status': 'analyzed', 'requested_adapter_mode': raw['requested_adapter_mode'], **raw_summary(raw),
            'user_agent': raw['engine'].get('user_agent'), 'hardware_claim_eligible': raw['hardware_claim_eligible'], **analyze(raw, corpus)}


def publish(evidence: Path) -> dict:
    """The versioned divergence list: a pure function of the raw files under `evidence` (and the pinned corpus)."""
    corpus_text = CORPUS_PATH.read_text()
    corpus = json.loads(corpus_text)
    profiles = []
    for raw_path in sorted((evidence / 'numeric-selftest').glob('*.raw.json')):
        analysis = analysis_for(raw_path, corpus)
        profiles.append({'raw_file': f'numeric-selftest/{raw_path.name}', 'raw_sha256': _digest(raw_path), **analysis})
    cts = []
    for receipt_path in sorted((evidence / 'webgpu-cts').glob('*.json')):
        receipt = json.loads(receipt_path.read_text())
        cts.append({'file': f'webgpu-cts/{receipt_path.name}', 'sha256': _digest(receipt_path), 'profile_id': receipt['profile_id'], 'requested_adapter_mode': receipt['requested_adapter_mode'],
                    'status': receipt['status'], 'adapter_label': receipt.get('adapter_label'), 'counts': receipt.get('counts'), 'reason': receipt.get('reason'),
                    'pinned_cts_commit': receipt['pinned_cts']['commit'], 'queries_sha256': receipt['query_list_sha256']})
    language = None
    wasm_path = evidence / 'wasm-spec/wasm-spec-numeric-observations.json.gz'
    if wasm_path.is_file():
        report = _load(wasm_path)
        language = {'file': 'wasm-spec/wasm-spec-numeric-observations.json.gz', 'sha256': _digest(wasm_path), 'status': report['status'], 'pins': report['pins'],
                    'khan_cli_sha256': report['tools']['khan']['sha256'], 'harness_sha256': report['harness_sha256'], 'denominator': report['denominator'],
                    'environment_agreement': {k: v for k, v in report['environment_agreement'].items()}, 'divergence_list': report['divergence_list']}
        merge_path = evidence / 'wasm-spec/browser-merge.json'
        if merge_path.is_file():
            merged = _load(merge_path)
            language['browser_merge'] = {'file': 'wasm-spec/browser-merge.json', 'sha256': _digest(merge_path), 'profiles': [
                {k: p.get(k) for k in ('profile_id', 'status', 'reason', 'user_agent', 'status_counts', 'artifact_digest_mismatches', 'programs_with_trap_differing_from_node_wasm')} for p in merged['profiles']]}
    return {
        'schema_version': 1, 'kind': 'khan-numeric-divergence-list', 'version': 'v1', 'qualification': False, 'publication_authorized': False,
        'corpus': {'id': corpus['id'], 'sha256': hashlib.sha256(corpus_text.encode()).hexdigest(), 'specification': corpus['specification']},
        'scope': ('WGSL built-in accuracy (sin, cos, exp, log, inverseSqrt, sqrt, fma, atan2; f32 and, where shader-f16 is granted, f16) on the listed environment profiles, '
                  'sampled at the corpus inputs only, plus differential Wasm-spec numeric agreement of the shipped scalar words. Not Khan-emitted WGSL, not a '
                  'qualification of any profile, not language soundness. Software-adapter rows are fallback-software and never a hardware claim.'),
        'profiles': profiles, 'webgpu_cts': cts, 'language_numeric_divergences': language,
        'unmeasured': ['Safari and mobile profiles (no WebGPU in the local WebKit/Gecko builds)', 'non-NVIDIA hardware adapters', 'Khan-emitted WGSL numeric kernels (no transcendental words exist in the scalar profile)',
                       'timing-independence claims (K029-AC08 measured-claim clause is not exercised here)'],
    }


def publish_khan(evidence: Path) -> dict:
    """Khan-emitted WGSL arithmetic and the Wasm-spec differential, both collected with the clean-checkout CLI named in each raw file."""
    corpus_text = KHAN_CORPUS_PATH.read_text()
    corpus = json.loads(corpus_text)
    profiles = []
    for raw_path in sorted((evidence / 'numeric-selftest-khan').glob('*.raw.json')):
        analysis = analysis_for(raw_path, corpus)
        profiles.append({'raw_file': f'numeric-selftest-khan/{raw_path.name}', 'raw_sha256': _digest(raw_path), **analysis})
    language = None
    wasm_path = evidence / 'wasm-spec-bundle/wasm-spec-numeric-observations.json.gz'
    if wasm_path.is_file():
        report = _load(wasm_path)
        language = {'file': 'wasm-spec-bundle/wasm-spec-numeric-observations.json.gz', 'sha256': _digest(wasm_path), 'status': report['status'], 'pins': report['pins'],
                    'khan_cli_sha256': report['tools']['khan']['sha256'], 'harness_sha256': report['harness_sha256'], 'denominator': report['denominator'],
                    'environment_agreement': report['environment_agreement'], 'divergence_list': report['divergence_list']}
        merge_path = evidence / 'wasm-spec-bundle/browser-merge.json'
        if merge_path.is_file():
            merged = _load(merge_path)
            language['browser_merge'] = {'file': 'wasm-spec-bundle/browser-merge.json', 'sha256': _digest(merge_path), 'profiles': [
                {k: p.get(k) for k in ('profile_id', 'status', 'reason', 'user_agent', 'status_counts', 'artifact_digest_mismatches', 'programs_with_trap_differing_from_node_wasm')} for p in merged['profiles']]}
    return {
        'schema_version': 1, 'kind': 'khan-numeric-divergence-list', 'version': 'khan-v1', 'qualification': False, 'publication_authorized': False,
        'corpus': {'id': corpus['id'], 'sha256': hashlib.sha256(corpus_text.encode()).hexdigest(), 'specification': corpus['specification'], 'absent_operations': KHAN_ABSENT},
        'scope': ('Arithmetic words the shipped Khan WGSL path can emit today (f32 add, sub, mul and multiply-add) measured against the pinned WGSL accuracy table, plus the '
                  'Wasm-spec differential of the shipped scalar words, both with the clean-checkout CLI recorded in each raw file. Not a qualification of any profile.'),
        'profiles': profiles, 'language_numeric_divergences': language,
    }


def verify_published(evidence: Path, published: dict) -> list[str]:
    """Recompute everything from the raw files; any difference from the recorded list is returned."""
    build = publish_khan if published.get('version') == 'khan-v1' else publish
    return [] if build(evidence) == published else ['published divergence list differs from a recomputation over the raw files']


# ---- CLI ---------------------------------------------------------------------------------------

def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='command', required=True)
    g = sub.add_parser('generate'); g.add_argument('--corpus', choices=sorted(CORPORA), default='wgsl-builtins'); g.add_argument('--out', type=Path)
    vf = sub.add_parser('verify'); vf.add_argument('--corpus', choices=sorted(CORPORA), default='wgsl-builtins')
    a = sub.add_parser('analyze'); a.add_argument('--raw', type=Path, required=True); a.add_argument('--out', type=Path, required=True)
    a.add_argument('--corpus', choices=sorted(CORPORA), default='wgsl-builtins')
    pub = sub.add_parser('publish'); pub.add_argument('--evidence', type=Path, required=True); pub.add_argument('--out', type=Path, required=True)
    pub.add_argument('--khan', action='store_true', help='publish the Khan-emitted WGSL and clean-binary Wasm-spec list instead of the WGSL built-in list')
    vp = sub.add_parser('verify-published'); vp.add_argument('--evidence', type=Path, required=True); vp.add_argument('--published', type=Path, required=True)
    args = parser.parse_args(argv)
    if args.command == 'generate':
        document = generate(args.corpus)
        text = canonical(document)
        with (args.out or CORPORA[args.corpus]).open('x') as handle: handle.write(text)
        print(json.dumps({'sha256': hashlib.sha256(text.encode()).hexdigest(), 'operations': len(document['operations'])}))
        return 0
    if args.command == 'verify':
        committed = CORPORA[args.corpus].read_text()
        if canonical(generate(args.corpus)) != committed:
            print('numeric-selftest corpus is not reproducible from the generator', file=sys.stderr); return 1
        print('reproducible', hashlib.sha256(committed.encode()).hexdigest()); return 0
    if args.command == 'publish':
        document = (publish_khan if args.khan else publish)(args.evidence)
        with args.out.open('x') as handle: json.dump(document, handle, indent=1); handle.write('\n')
        print(json.dumps({'profiles': [(p['profile_id'], p['status']) for p in document['profiles']]})); return 0
    if args.command == 'verify-published':
        problems = verify_published(args.evidence, json.loads(args.published.read_text()))
        for problem in problems: print(problem, file=sys.stderr)
        return 1 if problems else 0
    corpus = json.loads(CORPORA[args.corpus].read_text())
    raw = json.loads(args.raw.read_text())
    result = analyze(raw, corpus)
    with args.out.open('x') as handle:
        json.dump({**raw_summary(raw), **result}, handle, indent=1); handle.write('\n')
    print(json.dumps({'divergences': len(result['divergence_list']), 'blocks_qualification': result['blocks_qualification']}))
    return 0


def raw_summary(raw: dict) -> dict:
    return {k: raw[k] for k in ('kind', 'engine', 'adapter', 'adapter_class', 'corpus_sha256', 'flags', 'features', 'khan_wgsl') if k in raw}


if __name__ == '__main__':
    raise SystemExit(main())
