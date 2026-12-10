import {createHash} from 'node:crypto';
import {existsSync, readFileSync} from 'node:fs';
import {join} from 'node:path';

/**
 * The bundler toolchain is a pinned third-party install outside the repository. `checkToolchain` compares what is
 * installed (each package's package.json, the npm tarballs kept next to it, the lockfile) with qualification/bundler-pins.json
 * and returns every disagreement; the runner refuses to build or run when the list is not empty.
 */
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const readJson = path => JSON.parse(readFileSync(path, 'utf8'));

export function checkToolchain(pins, {root = pins.install_root, nodeVersion = process.version} = {}) {
  const problems = [];
  if (pins.kind !== 'khan-web-bundler-pins') problems.push(`pin file kind is ${pins.kind}`);
  if (nodeVersion !== pins.node) problems.push(`node is ${nodeVersion}, the pins list ${pins.node}`);
  if (!existsSync(root)) return [...problems, `install root ${root} does not exist`];
  const lockPath = join(root, 'package-lock.json');
  const lock = existsSync(lockPath) ? readFileSync(lockPath) : undefined;
  if (!lock) problems.push('package-lock.json is missing');
  else if (sha256(lock) !== pins.package_lock_sha256) problems.push(`package-lock.json sha256 ${sha256(lock)} differs from the pinned ${pins.package_lock_sha256}`);
  const packages = lock ? JSON.parse(lock).packages ?? {} : {};
  const installed = {};
  for (const [name, pin] of Object.entries(pins.tools)) {
    const manifestPath = join(root, 'node_modules', name, 'package.json');
    const version = existsSync(manifestPath) ? readJson(manifestPath).version : undefined;
    installed[name] = version;
    if (version !== pin.version) problems.push(`${name} installed version ${version} differs from the pinned ${pin.version}`);
    const entry = packages[`node_modules/${name}`];
    if (!entry || entry.version !== pin.version || entry.integrity !== pin.integrity) problems.push(`${name} lock entry (${entry?.version}, ${entry?.integrity}) differs from the pinned integrity`);
    const tarball = join(root, 'tarballs', pin.tarball);
    if (!existsSync(tarball)) problems.push(`${name} tarball ${pin.tarball} is missing`);
    else if (sha256(readFileSync(tarball)) !== pin.tarball_sha256) problems.push(`${name} tarball ${pin.tarball} sha256 differs from the pinned ${pin.tarball_sha256}`);
    if (pin.bundler_core) {
      const core = join(root, 'node_modules', pin.bundler_core.package, 'package.json');
      const coreVersion = existsSync(core) ? readJson(core).version : undefined;
      if (coreVersion !== pin.bundler_core.version) problems.push(`${pin.bundler_core.package} installed version ${coreVersion} differs from the pinned ${pin.bundler_core.version}`);
      const coreLock = packages[`node_modules/${pin.bundler_core.package}`];
      if (coreLock?.integrity !== pin.bundler_core.integrity) problems.push(`${pin.bundler_core.package} lock integrity differs from the pinned value`);
    }
  }
  return {problems, installed};
}

export function requireToolchain(pins, options) {
  const result = checkToolchain(pins, options);
  const problems = Array.isArray(result) ? result : result.problems;
  if (problems.length) throw new Error(`bundler toolchain does not match qualification/bundler-pins.json:\n- ${problems.join('\n- ')}`);
  return result.installed;
}
