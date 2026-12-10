#!/usr/bin/env python3
"""Exact IEEE binary16/32/64 rounding and a correctly rounded elementary-function reference.

Everything here is stdlib-only exact arithmetic (Fraction/Decimal at 80 digits).  It is the
independent oracle for the numeric self-test and the Wasm spec adapter; it never calls the
platform libm or the system under test.
"""
from __future__ import annotations
from decimal import Decimal, localcontext
from fractions import Fraction

FORMATS = {'f16': (5, 10), 'f32': (8, 23), 'f64': (11, 52)}
PRECISION = 80


def _params(fmt: str) -> tuple[int, int, int, int]:
    exponent_bits, mantissa_bits = FORMATS[fmt]
    bias = (1 << (exponent_bits - 1)) - 1
    return exponent_bits, mantissa_bits, bias, 1 - bias


def bits_to_fraction(fmt: str, bits: int) -> Fraction | float:
    """Exact value of a finite pattern as Fraction; +-inf/NaN as float('inf'/'-inf'/'nan')."""
    exponent_bits, mantissa_bits, bias, minimum = _params(fmt)
    sign = -1 if bits >> (exponent_bits + mantissa_bits) else 1
    exponent = (bits >> mantissa_bits) & ((1 << exponent_bits) - 1)
    mantissa = bits & ((1 << mantissa_bits) - 1)
    if exponent == (1 << exponent_bits) - 1:
        return float('nan') if mantissa else sign * float('inf')
    if exponent == 0:
        return sign * Fraction(mantissa, 1 << mantissa_bits) * Fraction(2) ** minimum
    return sign * (1 + Fraction(mantissa, 1 << mantissa_bits)) * Fraction(2) ** (exponent - bias)


def is_nan(fmt: str, bits: int) -> bool:
    exponent_bits, mantissa_bits, _, _ = _params(fmt)
    return (bits >> mantissa_bits) & ((1 << exponent_bits) - 1) == (1 << exponent_bits) - 1 and bits & ((1 << mantissa_bits) - 1) != 0


def is_infinite(fmt: str, bits: int) -> bool:
    exponent_bits, mantissa_bits, _, _ = _params(fmt)
    return (bits >> mantissa_bits) & ((1 << exponent_bits) - 1) == (1 << exponent_bits) - 1 and bits & ((1 << mantissa_bits) - 1) == 0


def round_fraction(fmt: str, value: Fraction, *, negative_zero: bool = False) -> int:
    """Round-to-nearest-even of an exact rational to the bit pattern of `fmt` (overflow -> infinity)."""
    exponent_bits, mantissa_bits, bias, minimum = _params(fmt)
    sign_bit = 1 << (exponent_bits + mantissa_bits)
    if value == 0:
        return sign_bit if negative_zero else 0
    sign = sign_bit if value < 0 else 0
    magnitude = abs(Fraction(value))
    exponent = magnitude.numerator.bit_length() - magnitude.denominator.bit_length()
    if Fraction(2) ** exponent > magnitude:
        exponent -= 1
    exponent = max(exponent, minimum)
    scaled = magnitude / Fraction(2) ** (exponent - mantissa_bits)
    quotient, remainder = divmod(scaled.numerator, scaled.denominator)
    twice = 2 * remainder
    if twice > scaled.denominator or (twice == scaled.denominator and quotient & 1):
        quotient += 1
    if quotient == 1 << (mantissa_bits + 1):
        quotient >>= 1
        exponent += 1
    if exponent > bias:
        return sign | (((1 << exponent_bits) - 1) << mantissa_bits)
    if quotient < 1 << mantissa_bits:
        return sign | quotient
    return sign | ((exponent + bias) << mantissa_bits) | (quotient - (1 << mantissa_bits))


def decimal_to_bits(fmt: str, text: str) -> int:
    """Correctly rounded decimal text (including inf/-inf/NaN/-0) to a pattern; NaN is the canonical quiet NaN."""
    exponent_bits, mantissa_bits, _, _ = _params(fmt)
    lowered = text.strip().lower()
    sign_bit = 1 << (exponent_bits + mantissa_bits)
    if lowered in ('inf', '+inf', 'infinity'):
        return ((1 << exponent_bits) - 1) << mantissa_bits
    if lowered in ('-inf', '-infinity'):
        return sign_bit | (((1 << exponent_bits) - 1) << mantissa_bits)
    if lowered in ('nan', '+nan', '-nan'):
        return (((1 << exponent_bits) - 1) << mantissa_bits) | (1 << (mantissa_bits - 1))
    value = Fraction(Decimal(lowered))
    return round_fraction(fmt, value, negative_zero=lowered.startswith('-'))


def shortest_decimal(fmt: str, bits: int) -> str:
    """Fixed-notation shortest decimal that rounds back to `bits` (finite only)."""
    exact = bits_to_fraction(fmt, bits)
    if isinstance(exact, float):
        raise ValueError('shortest_decimal requires a finite pattern')
    negative = bits >> (sum(FORMATS[fmt])) == 1
    if exact == 0:
        return '-0.0' if negative else '0.0'
    with localcontext() as context:
        context.prec = PRECISION
        exact_decimal = Decimal(exact.numerator) / Decimal(exact.denominator)
        for digits in range(1, 40):
            candidate = Decimal(f'{exact_decimal:.{digits - 1}e}')
            if round_fraction(fmt, Fraction(candidate)) == bits:
                rendered = format(candidate, 'f')
                return rendered if '.' in rendered else rendered + '.0'
    raise ValueError('no round-trip decimal')


def ulp(fmt: str, value: Fraction) -> Fraction:
    """WGSL ULP(x): the minimum spacing of two distinct finite patterns a <= x <= b (largest finite binade above range)."""
    exponent_bits, mantissa_bits, bias, minimum = _params(fmt)
    magnitude = abs(Fraction(value))
    largest = bits_to_fraction(fmt, (((1 << exponent_bits) - 2) << mantissa_bits) | ((1 << mantissa_bits) - 1))
    if magnitude >= largest:
        return Fraction(2) ** (bias - mantissa_bits)
    if magnitude == 0:
        return Fraction(2) ** (minimum - mantissa_bits)
    exponent = max(magnitude.numerator.bit_length() - magnitude.denominator.bit_length(), minimum - 1)
    while Fraction(2) ** exponent > magnitude:
        exponent -= 1
    while Fraction(2) ** (exponent + 1) <= magnitude:
        exponent += 1
    exponent = max(exponent, minimum)
    spacing = Fraction(2) ** (exponent - mantissa_bits)
    if magnitude == Fraction(2) ** exponent and exponent > minimum:
        return spacing / 2
    return spacing


# ---- correctly rounded elementary functions on exact rational inputs (Decimal, 80 digits) ----

def _dec(value: Fraction) -> Decimal:
    return Decimal(value.numerator) / Decimal(value.denominator)


def _frac(value: Decimal) -> Fraction:
    return Fraction(value)


def pi() -> Decimal:
    """Machin: pi = 16 atan(1/5) - 4 atan(1/239), evaluated at 100 digits."""
    with localcontext() as context:
        context.prec = PRECISION + 20
        def arctan_inverse(n: int) -> Decimal:
            x = Decimal(1) / n
            total, term, k = x, x, 1
            square = x * x
            while abs(term) > Decimal(10) ** -(PRECISION + 18):
                term *= -square
                k += 2
                total += term / k
            return total
        return 16 * arctan_inverse(5) - 4 * arctan_inverse(239)


def _taylor(x: Decimal, cosine: bool) -> Decimal:
    term = Decimal(1) if cosine else x
    total = term
    n = 0 if cosine else 1
    square = x * x
    while abs(term) > Decimal(10) ** -(PRECISION + 8):
        term *= -square / ((n + 1) * (n + 2))
        n += 2
        total += term
    return total


def sin_exact(x: Fraction) -> Fraction:
    with localcontext() as context:
        context.prec = PRECISION + 10
        return _frac(_taylor(_dec(x), False))


def cos_exact(x: Fraction) -> Fraction:
    with localcontext() as context:
        context.prec = PRECISION + 10
        return _frac(_taylor(_dec(x), True))


def exp_exact(x: Fraction) -> Fraction:
    with localcontext() as context:
        context.prec = PRECISION
        return _frac(_dec(x).exp())


def log_exact(x: Fraction) -> Fraction:
    with localcontext() as context:
        context.prec = PRECISION
        return _frac(_dec(x).ln())


def sqrt_exact(x: Fraction) -> Fraction:
    with localcontext() as context:
        context.prec = PRECISION
        return _frac(_dec(x).sqrt())


def inverse_sqrt_exact(x: Fraction) -> Fraction:
    with localcontext() as context:
        context.prec = PRECISION
        return _frac(Decimal(1) / _dec(x).sqrt())


def _atan_unit(t: Decimal) -> Decimal:
    """atan for |t| <= 1 via halving (atan t = 2 atan(t / (1 + sqrt(1+t^2)))) then Taylor."""
    halvings = 0
    while abs(t) > Decimal('0.01'):
        t = t / (1 + (1 + t * t).sqrt())
        halvings += 1
    total, term, k = t, t, 1
    square = t * t
    while abs(term) > Decimal(10) ** -(PRECISION + 8):
        term *= -square
        k += 2
        total += term / k
    return total * (2 ** halvings)


def atan2_exact(y: Fraction, x: Fraction) -> Fraction:
    with localcontext() as context:
        context.prec = PRECISION + 10
        half_pi = pi() / 2
        if x == 0:
            if y == 0:
                return Fraction(0)
            return _frac(half_pi if y > 0 else -half_pi)
        ratio = _dec(abs(y)) / _dec(abs(x))
        angle = _atan_unit(ratio) if ratio <= 1 else half_pi - _atan_unit(1 / ratio)
        if x < 0:
            angle = pi() - angle
        return _frac(-angle if y < 0 else angle)
