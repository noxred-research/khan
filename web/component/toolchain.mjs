import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {existsSync, readFileSync} from 'node:fs';
import {dirname, join} from 'node:path';
import {fileURLToPath} from 'node:url';

/**
 * Pinned toolchain of the separate WASI/component adapter experiment (component/pins.json). The tools live outside
 * the repository; `verifyToolchain` refuses to hand out a tool unless the installed digests and the versions the tools
 * print equal the pins, so a different wasmtime, wasm-tools or jco can never produce evidence silently.
 */
export const COMPONENT_DIR = fileURLToPath(new URL('.', import.meta.url));
export const loadPins = () => JSON.parse(readFileSync(join(COMPONENT_DIR, 'pins.json'), 'utf8'));
const sha256File = path => createHash('sha256').update(readFileSync(path)).digest('hex');

export const NODE_BIN = process.env.KHAN_NODE_BIN ?? dirname(process.execPath);

export function verifyToolchain(pins = loadPins()) {
  const root = process.env.KHAN_COMPONENT_TOOLCHAIN ?? pins.install_root;
  const path = relative => join(root, relative);
  const problems = [];
  const check = (condition, message) => { if (!condition) problems.push(message); };
  const found = {install_root: root};
  for (const name of ['wasmtime', 'wasm-tools']) {
    const tool = pins.tools[name];
    const binary = path(tool.binary);
    if (!existsSync(binary)) { problems.push(`${name} is not installed at ${binary}`); continue; }
    const digest = sha256File(binary);
    check(digest === tool.binary_sha256, `${name} binary sha256 ${digest} differs from the pin ${tool.binary_sha256}`);
    const out = spawnSync(binary, ['--version'], {encoding: 'utf8'}).stdout.trim();
    check(out === tool.output, `${name} --version printed ${JSON.stringify(out)}, pin ${JSON.stringify(tool.output)}`);
    found[name] = {path: binary, version: tool.version, binary_sha256: digest, output: out};
  }
  const jco = pins.tools.jco;
  const jcoBinary = path(jco.binary);
  if (!existsSync(jcoBinary)) problems.push(`jco is not installed at ${jcoBinary}`);
  else {
    const lock = sha256File(path('jco/package-lock.json'));
    check(lock === jco.package_lock_sha256, `jco package-lock.json sha256 ${lock} differs from the pin`);
    check(sha256File(path('jco/package.json')) === jco.package_json_sha256, 'jco package.json differs from the pin');
    const installed = name => JSON.parse(readFileSync(path(`jco/node_modules/${name}/package.json`), 'utf8')).version;
    check(installed('@bytecodealliance/jco') === jco.version, `installed jco ${installed('@bytecodealliance/jco')} differs from ${jco.version}`);
    check(installed('@bytecodealliance/jco-transpile') === jco.transpile_engine.version, 'installed jco-transpile differs from the pin');
    check(installed('@bytecodealliance/preview2-shim') === jco.preview2_shim.version, 'installed preview2-shim differs from the pin');
    for (const tarball of [jco.tarball, jco.preview2_shim.tarball]) {
      const file = path(tarball);
      check(existsSync(file) && sha256File(file) === (tarball === jco.tarball ? jco.tarball_sha256 : jco.preview2_shim.tarball_sha256), `${tarball} sha256 differs from the pin`);
    }
    const out = spawnSync(`${NODE_BIN}/node`, [jcoBinary, '--version'], {encoding: 'utf8'}).stdout.trim();
    check(out === jco.version, `jco --version printed ${JSON.stringify(out)}, pin ${jco.version}`);
    found.jco = {path: jcoBinary, version: out, tarball_sha256: jco.tarball_sha256, package_lock_sha256: lock};
  }
  const wit = sha256File(join(COMPONENT_DIR, pins.wit.path));
  check(wit === pins.wit.sha256, `WIT file sha256 ${wit} differs from the pin`);
  if (problems.length) throw new Error(`component toolchain does not match component/pins.json:\n- ${problems.join('\n- ')}`);
  return found;
}

export function runTool(found, name, args, options = {}) {
  const [command, argv] = name === 'jco' ? [`${NODE_BIN}/node`, [found.jco.path, ...args]] : [found[name].path, args];
  const result = spawnSync(command, argv, {encoding: options.binary ? 'buffer' : 'utf8', maxBuffer: 64 * 1024 * 1024, cwd: options.cwd, timeout: options.timeout ?? 120000});
  return {status: result.status, stdout: result.stdout, stderr: result.stderr};
}

export function mustRun(found, name, args, options) {
  const result = runTool(found, name, args, options);
  if (result.status !== 0) throw new Error(`${name} ${args.join(' ')} failed (${result.status}): ${String(result.stderr).slice(-2000)}`);
  return result;
}
