// Seeded, deterministic, time-bounded fuzzing of the shipped web manifest/package validators.
// Every target is a production entry point; nothing here re-implements a validator. A refusal is any thrown `Error`
// whose class is not a built-in programming-fault class; a `TypeError`/`RangeError`/... (or a non-Error throw) is a defect.
//   node web/test/fuzz-validators.mjs --write-corpus   regenerate the retained corpus (reviewed; never run by tests)
import {createHash} from 'node:crypto';
import {readFileSync, writeFileSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import {validateWebManifest} from '../web-manifest.mjs';
import {buildHostWebManifest} from '../web-manifest-builder.mjs';
import {inspectModule} from '../wasm-features.mjs';
import {readModuleImports, validateAuthorityManifest, validateHostPackage} from '../host-authorities.mjs';

export const FUZZ_SEED = 0x4b48414e;
export const FUZZ_ITERATIONS = 1500;
export const FUZZ_WALL_MS = 60000;
export const SLOW_CALL_MS = 500;
export const CORPUS_URL = new URL('./fixtures/fuzz/corpus-v1.json', import.meta.url);
const SEED_WASM = new URL('../bindings/fixtures/scalar.wasm', import.meta.url);
const DEFECTS = [TypeError, RangeError, ReferenceError, EvalError, URIError, SyntaxError];

export const sha256 = value => createHash('sha256').update(typeof value === 'string' ? Buffer.from(value) : value).digest('hex');

/** mulberry32: the whole generator state is one 32-bit integer, so a (seed, iteration) pair reproduces any input. */
export function rng(seed) {
  let state = seed >>> 0;
  const next = () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  return {next, int: n => Math.floor(next() * n), pick: list => list[Math.floor(next() * list.length)]};
}

const INTERESTING_BYTES = [0x00, 0x01, 0x7f, 0x80, 0xff, 0x0d, 0x61, 0x73, 0x6d];
export function mutateBytes(random, input) {
  let bytes = Uint8Array.from(input);
  const operations = 1 + random.int(3);
  for (let i = 0; i < operations && bytes.length; i++) {
    const at = random.int(bytes.length);
    switch (random.int(7)) {
      case 0: bytes[at] ^= 1 << random.int(8); break;
      case 1: bytes[at] = random.pick(INTERESTING_BYTES); break;
      case 2: bytes = Uint8Array.from([...bytes.subarray(0, at), ...bytes.subarray(at + 1 + random.int(16))]); break;
      case 3: bytes = bytes.subarray(0, at); break;
      case 4: bytes = Uint8Array.from([...bytes.subarray(0, at), ...bytes.subarray(at, at + 1 + random.int(32)), ...bytes.subarray(at)]); break;
      case 5: bytes = Uint8Array.from([...bytes.subarray(0, at), ...Array.from({length: 1 + random.int(8)}, () => random.int(256)), ...bytes.subarray(at)]); break;
      default: for (let j = at; j < Math.min(bytes.length, at + 5); j++) bytes[j] = 0x80 | (bytes[j] & 0x7f); // overlong LEB128
    }
  }
  return bytes;
}

const HOSTILE = [null, true, false, 0, -1, 1.5, 2 ** 53, -(2 ** 53), 1e308, '', 'x'.repeat(300), '__proto__', 'constructor', [], {}, [[]], {a: {b: {c: {}}}}, {__proto__: null}, '../../etc/passwd', '\u0000', '\ud800'];
function paths(value, prefix = []) {
  const found = [prefix];
  if (value && typeof value === 'object') for (const key of Object.keys(value)) found.push(...paths(value[key], [...prefix, key]));
  return found;
}
export function mutateJson(random, input) {
  const root = JSON.parse(JSON.stringify(input));
  const operations = 1 + random.int(3);
  for (let i = 0; i < operations; i++) {
    const all = paths(root).filter(path => path.length);
    if (!all.length) break;
    const path = random.pick(all);
    const parent = path.slice(0, -1).reduce((node, key) => node[key], root);
    const key = path.at(-1);
    switch (random.int(6)) {
      case 0: if (Array.isArray(parent)) parent.splice(Number(key), 1); else delete parent[key]; break;
      case 1: parent[key] = structuredClone(random.pick(HOSTILE)); break;
      case 2: { const others = Object.keys(parent); const other = random.pick(others); [parent[key], parent[other]] = [parent[other], parent[key]]; break; }
      case 3: if (Array.isArray(parent[key])) parent[key] = parent[key].slice(0, random.int(parent[key].length + 1)); else parent[key] = [parent[key]]; break;
      case 4: if (parent[key] && typeof parent[key] === 'object' && !Array.isArray(parent[key])) parent[key][random.pick(['__proto__', 'extra', 'constructor'])] = structuredClone(random.pick(HOSTILE)); else parent[key] = {value: parent[key]}; break;
      default: if (typeof parent[key] === 'string') parent[key] = parent[key].slice(0, random.int(parent[key].length + 1)) + random.pick(['', '/', '..', '\u0000', 'é']); else parent[key] = String(parent[key]);
    }
  }
  let text = JSON.stringify(root);
  if (random.int(8) === 0 && text.length > 2) { const at = random.int(text.length); text = text.slice(0, at) + text.slice(at + 1 + random.int(3)); }
  if (random.int(30) === 0) text = text.replace('"schema_version"', '"__proto__":{"polluted":true},"schema_version"');
  return text;
}

export async function loadSeeds() {
  const wasm = new Uint8Array(readFileSync(SEED_WASM));
  const {manifest} = await buildHostWebManifest({name: 'fuzzseed', bytes: wasm});
  return {wasm, manifest};
}

const normalize = message => String(message).replace(/0x[0-9a-fA-F]+/g, '0x#').replace(/\d+/g, '#').slice(0, 60);

/** Outcome signature: an accepted input, a deliberate refusal (by stable code or normalized message) or a defect. */
export function classify(run) {
  const started = performance.now();
  let outcome;
  try {
    run();
    outcome = {kind: 'accepted', signature: 'accepted'};
  } catch (error) {
    if (!(error instanceof Error) || DEFECTS.some(type => error instanceof type)) {
      outcome = {kind: 'defect', signature: `defect:${error?.constructor?.name ?? typeof error}:${normalize(error?.message ?? error)}`};
    } else {
      const code = typeof error.code === 'string' ? error.code : normalize(error.message);
      outcome = {kind: 'refused', signature: `${error.name}:${code}`};
    }
  }
  const elapsed = performance.now() - started;
  return elapsed > SLOW_CALL_MS ? {kind: 'defect', signature: `defect:slow:${Math.floor(elapsed / SLOW_CALL_MS)}`} : outcome;
}

const parseJson = text => { try { return {value: JSON.parse(text)}; } catch { return null; } };

/** The shipped entry points, each paired with the seed document it mutates. */
export function targets({wasm, manifest}) {
  return {
    'web-manifest': {kind: 'json', seed: manifest, run: input => validateWebManifest(input)},
    'authority-manifest': {kind: 'json', seed: manifest, run: input => validateAuthorityManifest(input)},
    'host-package-imports': {kind: 'bytes', seed: wasm, run: bytes => validateHostPackage(manifest, bytes)},
    'wasm-import-reader': {kind: 'bytes', seed: wasm, run: bytes => readModuleImports(bytes)},
    'wasm-feature-inspector': {kind: 'bytes', seed: wasm, run: bytes => inspectModule(bytes)},
  };
}

const encode = (kind, input) => (kind === 'json' ? input : Buffer.from(input).toString('base64'));
const decode = (kind, stored) => (kind === 'json' ? JSON.parse(stored) : new Uint8Array(Buffer.from(stored, 'base64')));

/** One deterministic campaign: the digest binds every (target, input digest, outcome) in order. */
export function campaign({seed = FUZZ_SEED, iterations = FUZZ_ITERATIONS, wallMs = FUZZ_WALL_MS, seeds}) {
  const all = targets(seeds);
  const names = Object.keys(all);
  const digest = createHash('sha256');
  const signatures = new Map();
  const defects = [];
  const started = performance.now();
  let executed = 0;
  let unparseable = 0;
  for (const name of names) {
    const target = all[name];
    const random = rng((seed ^ Number.parseInt(sha256(name).slice(0, 8), 16)) >>> 0);
    for (let i = 0; i < iterations; i++) {
      if (performance.now() - started > wallMs) return {executed, unparseable, digest: null, timedOut: true, signatures, defects};
      let stored, input;
      if (target.kind === 'json') {
        stored = mutateJson(random, target.seed);
        const parsed = parseJson(stored);
        if (parsed === null) { unparseable++; digest.update(`${name}|${sha256(stored)}|unparseable\n`); continue; }
        input = parsed.value;
      } else {
        input = mutateBytes(random, target.seed);
        stored = input;
      }
      const outcome = classify(() => target.run(input));
      executed++;
      digest.update(`${name}|${sha256(stored)}|${outcome.signature}\n`);
      const key = `${name}|${outcome.signature}`;
      const smaller = !signatures.has(key) || stored.length < signatures.get(key).stored.length;
      if (smaller) signatures.set(key, {target: name, signature: outcome.signature, kind: outcome.kind, stored, iteration: i});
      if (outcome.kind === 'defect') defects.push({target: name, signature: outcome.signature, iteration: i, sha256: sha256(stored)});
    }
  }
  return {executed, unparseable, digest: digest.digest('hex'), timedOut: false, signatures, defects};
}

/** Greedy chunk removal that keeps the same outcome signature; bounded, so minimisation never hangs. */
export function minimize(target, signature, stored) {
  if (target.kind === 'json') return stored;
  let current = decode('bytes', Buffer.from(stored).toString('base64'));
  let budget = 400;
  for (let chunk = Math.max(1, current.length >> 1); chunk >= 1 && budget > 0; chunk >>= 1) {
    for (let at = 0; at + chunk <= current.length && budget > 0; ) {
      const candidate = Uint8Array.from([...current.subarray(0, at), ...current.subarray(at + chunk)]);
      budget--;
      if (candidate.length && classify(() => target.run(candidate)).signature === signature) current = candidate; else at += chunk;
    }
  }
  return current;
}

export function retainedCorpus(result, seeds) {
  const all = targets(seeds);
  const entries = [...result.signatures.values()].sort((a, b) => (a.target + a.signature).localeCompare(b.target + b.signature)).map(entry => {
    const reduced = minimize(all[entry.target], entry.signature, entry.stored);
    return {target: entry.target, signature: entry.signature, kind: entry.kind, input_kind: all[entry.target].kind, input: encode(all[entry.target].kind, reduced), input_sha256: sha256(reduced)};
  });
  return {schema_version: 1, kind: 'khan-web-validator-fuzz-corpus', seed: FUZZ_SEED, iterations_per_target: FUZZ_ITERATIONS, campaign_sha256: result.digest, executed: result.executed, unparseable: result.unparseable, entries};
}

/** Replays one retained entry against the current entry point; returns the observed signature. */
export function replay(entry, seeds) {
  const target = targets(seeds)[entry.target];
  return classify(() => target.run(decode(entry.input_kind, entry.input))).signature;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1] && process.argv.includes('--write-corpus')) {
  const seeds = await loadSeeds();
  const result = campaign({seeds});
  if (result.timedOut) {
    console.error('fuzz campaign exceeded its wall-clock bound');
    process.exit(1);
  }
  const corpus = retainedCorpus(result, seeds);
  writeFileSync(fileURLToPath(CORPUS_URL), `${JSON.stringify(corpus, null, 2)}\n`);
  console.log(JSON.stringify({executed: corpus.executed, entries: corpus.entries.length, campaign_sha256: corpus.campaign_sha256}));
}
