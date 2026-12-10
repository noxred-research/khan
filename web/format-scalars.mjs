/** Fixed-decimal shortest-roundtrip text for the local scalar print contract. */
function special(value) {
  if (typeof value !== 'number') throw new TypeError('float formatter requires number');
  if (Number.isNaN(value)) return 'NaN';
  if (value === Infinity) return 'inf';
  if (value === -Infinity) return '-inf';
  if (Object.is(value, -0)) return '-0';
  if (value === 0) return '0';
}

function fixed(candidate) {
  const negative = candidate.startsWith('-');
  const [coefficient, exponent = '0'] = (negative ? candidate.slice(1) : candidate).split('e');
  const point = coefficient.indexOf('.');
  const integerLength = point < 0 ? coefficient.length : point;
  const digits = coefficient.replace('.', '');
  const position = integerLength + Number(exponent);
  let text;
  if (position <= 0) text = `0.${'0'.repeat(-position)}${digits}`;
  else if (position >= digits.length) text = digits + '0'.repeat(position - digits.length);
  else text = `${digits.slice(0, position)}.${digits.slice(position)}`;
  if (text.includes('.')) text = text.replace(/0+$/, '').replace(/\.$/, '');
  return (negative ? '-' : '') + text;
}

const floatBits = new DataView(new ArrayBuffer(8));
function rustF64Candidate(value) {
  const candidate = String(value);
  // ECMAScript chooses an even decimal on exact shortest-candidate ties.
  // The local Rust Display oracle chooses the greater magnitude instead.
  // Compare the exact binary rational with the decimal midpoint; do not infer
  // equality from another rounded Number operation.
  const [coefficient, exponent = '0'] = candidate.split('e');
  const fraction = coefficient.indexOf('.');
  const digits = BigInt(coefficient.replace('.', ''));
  const decimalExponent = Number(exponent) - (fraction < 0 ? 0 : coefficient.length - fraction - 1);
  const decimalDenominator = decimalExponent < 0 ? 10n ** BigInt(-decimalExponent) : 1n;
  const step = decimalExponent > 0 ? 10n ** BigInt(decimalExponent) : 1n;
  const decimalNumerator = digits * step;
  floatBits.setFloat64(0, value, true);
  const bits = floatBits.getBigUint64(0, true);
  const biasedExponent = Number((bits >> 52n) & 0x7ffn);
  const significand = (bits & ((1n << 52n) - 1n)) | (biasedExponent ? 1n << 52n : 0n);
  const binaryExponent = biasedExponent ? biasedExponent - 1023 - 52 : -1074;
  const binaryNumerator = binaryExponent > 0 ? significand << BigInt(binaryExponent) : significand;
  const binaryDenominator = binaryExponent < 0 ? 1n << BigInt(-binaryExponent) : 1n;
  if (2n * binaryNumerator * decimalDenominator === (2n * decimalNumerator + step) * binaryDenominator) {
    const upper = `${digits + 1n}e${decimalExponent}`;
    if (Object.is(Number(upper), value)) return upper;
  }
  return candidate;
}

export function formatF32(input) {
  if (typeof input !== 'number') throw new TypeError('float formatter requires number');
  const value = Math.fround(input); const text = special(value);
  if (text !== undefined) return text;
  for (let precision = 1; precision <= 9; precision++) {
    const candidate = value.toPrecision(precision);
    if (Object.is(Math.fround(Number(candidate)), value)) return fixed(candidate);
  }
  throw new Error('f32 shortest-roundtrip formatting failed');
}

export function formatF64(value) {
  const text = special(value);
  if (text !== undefined) return text;
  return (value < 0 ? '-' : '') + fixed(rustF64Candidate(Math.abs(value)));
}
