import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {existsSync, mkdtempSync, readFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

/**
 * Prerequisites of the Node suite, produced on demand instead of read from whatever an earlier cargo run left behind.
 * `compilerPath()` is the production CLI (`KHAN_WASM_TEST_CLI` overrides; otherwise `cargo build --bin khan`).
 * `ensureRustFixtures()` runs the Rust test target that writes an artifact directory when that directory is absent or
 * its locator no longer matches the compiler and source on disk (a stale pin is regenerated, never trusted).
 * `qualificationDists()` builds the real web-dists the qualification suites consume with the CLI.
 * Nothing here weakens an assertion: a prerequisite that cannot be produced fails the test with the producing command's output.
 */
const khanRoot = fileURLToPath(new URL('../../', import.meta.url));
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');

function cargo(args, label) {
  const [subcommand, ...rest] = args;
  const result = spawnSync('cargo', [subcommand, '--manifest-path', join(khanRoot, 'Cargo.toml'), ...rest], {cwd: khanRoot, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, timeout: 1_800_000});
  if (result.status !== 0) throw new Error(`${label} failed (cargo ${args.join(' ')}):\n${(result.stdout + result.stderr).slice(-4000)}`);
  return result;
}

/**
 * The LLVM tools the compiler drives (`clang`, `wasm-ld`) must be the versions `ci/policy.json` pins: the Wasm the production compiler emits, and so
 * the pinned export lists and fixtures the suites compare it with, depend on them (LLD 22 omits `__rodata_start`, `__rodata_end` and `__tls_base`).
 * A mismatch is a prerequisite error naming the tool and the fix, not a failed comparison of the output.
 */
export function pinnedToolErrors(policy, tools, run) {
  const errors = [];
  for (const tool of tools) {
    const pinned = policy.tools?.[tool];
    if (typeof pinned !== 'string') { errors.push(`ci/policy.json pins no version for ${tool}`); continue; }
    const found = run(tool);
    if (found === undefined) errors.push(`${tool} ${pinned} is required but \`${tool} --version\` could not be run`);
    else if (!new RegExp(`(?<![\\d.])${pinned.replaceAll('.', '\\.')}(?![\\d.])`).test(found)) errors.push(`${tool} ${pinned} is required but \`${tool} --version\` reports: ${found.split('\n')[0]}`);
  }
  return errors;
}
let toolsChecked = false;
function requirePinnedTools() {
  if (toolsChecked) return;
  const policy = JSON.parse(readFileSync(join(khanRoot, 'ci/policy.json'), 'utf8'));
  const errors = pinnedToolErrors(policy, ['clang', 'wasm-ld'], tool => { const result = spawnSync(tool, ['--version'], {encoding: 'utf8'}); return result.status === 0 ? result.stdout : undefined; });
  if (errors.length) throw new Error(`the pinned LLVM toolchain is not first on PATH:\n${errors.join('\n')}\nsource the pinned SDK environment (PATH and KHAN_MLIR_PREFIX select the LLVM ${policy.tools['wasm-ld']} SDK) and rerun`);
  toolsChecked = true;
}

let compiler;
export function compilerPath() {
  if (compiler) return compiler;
  requirePinnedTools();
  if (process.env.KHAN_WASM_TEST_CLI) {
    if (!existsSync(process.env.KHAN_WASM_TEST_CLI)) throw new Error(`KHAN_WASM_TEST_CLI does not exist: ${process.env.KHAN_WASM_TEST_CLI}`);
    return compiler = process.env.KHAN_WASM_TEST_CLI;
  }
  cargo(['build', '--bin', 'khan'], 'building the khan CLI');
  const metadata = spawnSync('cargo', ['metadata', '--manifest-path', join(khanRoot, 'Cargo.toml'), '--format-version', '1', '--no-deps'], {encoding: 'utf8', maxBuffer: 64 * 1024 * 1024});
  if (metadata.status !== 0) throw new Error(`cargo metadata failed: ${metadata.stderr}`);
  compiler = join(JSON.parse(metadata.stdout).target_directory, 'debug/khan');
  if (!existsSync(compiler)) throw new Error(`khan CLI not found after build: ${compiler}`);
  return compiler;
}

function locatorValid(path) {
  try {
    const locator = JSON.parse(readFileSync(path, 'utf8'));
    return locator.schema_version === 1
      && sha256(readFileSync(locator.source)) === locator.source_sha256
      && sha256(readFileSync(locator.compiler)) === locator.compiler_sha256
      && existsSync(locator.manifest) && existsSync(locator.module);
  } catch { return false; }
}

const produced = new Set();
/** `test` is the cargo test target that writes `files` (paths relative to khan/); `locator` is an optional inputs.json to revalidate. */
export function ensureRustFixtures({test, files, locator}) {
  const present = () => files.every(file => existsSync(join(khanRoot, file))) && (!locator || locatorValid(join(khanRoot, locator)));
  if (produced.has(test) && present()) return;
  if (!present()) {
    cargo(['test', '--test', test], `producing fixtures with cargo test --test ${test}`);
    if (!present()) throw new Error(`cargo test --test ${test} did not produce ${files.join(', ')}${locator ? ` with a valid ${locator}` : ''}`);
  }
  produced.add(test);
}

/** The scalar/resource Wasm artifacts of `tests/wasm.rs`. */
export const wasmFixtures = () => ensureRustFixtures({test: 'wasm', files: ['target/wasm-tests/scalar.wasm', 'target/wasm-tests/scalar.web.json', 'target/wasm-tests/resource.wasm', 'target/wasm-tests/resource.web.json']});
/** The record artifacts of `tests/record_wasm.rs`. */
export const recordFixtures = () => ensureRustFixtures({test: 'record_wasm', files: ['target/wasm-record-tests/plain.wasm', 'target/wasm-record-tests/plain.web.json', 'target/wasm-record-tests/resource.web.json']});
export const owningFixtures = () => ensureRustFixtures({test: 'owning_wasm', files: ['target/owning-wasm-tests/inputs.json'], locator: 'target/owning-wasm-tests/inputs.json'});
export const constructorFixtures = () => ensureRustFixtures({test: 'constructor_backends', files: ['target/wasm-constructor-tests/inputs.json'], locator: 'target/wasm-constructor-tests/inputs.json'});
export const featureFixtures = () => ensureRustFixtures({test: 'wasm_features', files: ['target/wasm-tests/features/add-dist/khan.web.json', 'target/wasm-tests/features/buffers-dist/khan.web.json', 'target/wasm-tests/features/mutants/expected.json']});

let dists;
/** Real web-dists (`add` variants a/b/c and `spin`) built by the production CLI into a temporary directory. KHAN_QUAL_DISTS/KHAN_WEB_DISTS may name an existing build-dists output. */
export function qualificationDists() {
  const given = process.env.KHAN_QUAL_DISTS ?? process.env.KHAN_WEB_DISTS ?? process.env.KHAN_WEBQUAL_DISTS;
  if (given) return given;
  if (dists) return dists;
  const out = join(mkdtempSync(join(tmpdir(), 'khan-qual-dists-')), 'dists');
  const built = spawnSync(process.execPath, [fileURLToPath(new URL('../qualification/build-dists.mjs', import.meta.url)), '--khan', compilerPath(), '--out', out], {encoding: 'utf8', timeout: 600_000});
  if (built.status !== 0) throw new Error(`build-dists.mjs failed:\n${built.stdout}${built.stderr}`);
  return dists = out;
}
