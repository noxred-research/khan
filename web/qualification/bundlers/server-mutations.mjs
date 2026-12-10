import {EXTRA_FILE} from './scenario-catalog.mjs';

/**
 * On-the-fly views of the relocated dist. `relative` is the path inside the dist (`khan.web.json` etc.), `bytes` the
 * unmodified file, `manifest` the parsed manifest. Nothing on disk changes.
 */
const flip = bytes => { const copy = Buffer.from(bytes); copy[copy.length - 1] ^= 1; return copy; };
const roleOf = (manifest, path) => manifest.files.find(entry => entry.path === path)?.role;

/**
 * `manifest-hash` changes only the LAST hex digit of the listed digest of each Wasm file, consistently in `files[]` and in
 * each module's embedded ABI record. The file name embeds the first twelve digits (a mismatch there is already refused at
 * manifest validation, M006) and the ABI record must agree with the listing (M017), so this is the smallest edit that
 * reaches the digest comparison itself.
 */
/** Returns {status, body, type?} for one file in the mutated view; `type` overrides the Content-Type. */
export function mutateFile(mutation, relative, bytes, manifest) {
  if (relative === EXTRA_FILE) return mutation === 'extra-file' ? {status: 200, body: Buffer.from('export const injected = true;\n'), type: 'text/javascript'} : {status: 404};
  if (bytes === undefined) return {status: 404};
  const role = roleOf(manifest, relative);
  switch (mutation) {
    case 'tampered-wasm': return role === 'wasm' ? {status: 200, body: flip(bytes)} : {status: 200, body: bytes};
    case 'tampered-js': return role === 'worker' ? {status: 200, body: flip(bytes)} : {status: 200, body: bytes};
    case 'missing-file': return role === 'worker' ? {status: 404} : {status: 200, body: bytes};
    case 'missing-wasm': return role === 'wasm' ? {status: 404} : {status: 200, body: bytes};
    case 'mime': return role === 'wasm' ? {status: 200, body: bytes, type: 'application/octet-stream'} : {status: 200, body: bytes};
    case 'manifest-hash': {
      if (relative !== 'khan.web.json') return {status: 200, body: bytes};
      const altered = digest => `${digest.slice(0, -1)}${digest.at(-1) === '0' ? '1' : '0'}`;
      const files = manifest.files.map(entry => (entry.role === 'wasm' ? {...entry, sha256: altered(entry.sha256)} : entry));
      const modules = manifest.package.modules.map(module => ({...module, abi: {...module.abi, module: {...module.abi.module, sha256: altered(module.abi.module.sha256)}}}));
      return {status: 200, body: Buffer.from(JSON.stringify({...manifest, files, package: {...manifest.package, modules}}))};
    }
    case 'abi':
      if (relative !== 'khan.web.json') return {status: 200, body: bytes};
      return {status: 200, body: Buffer.from(JSON.stringify({...manifest, files: manifest.files.map(entry => (entry.role === 'loader' ? {...entry, abi_versions: ['scalar-wasm-99']} : entry))}))};
    case 'debug':
      if (relative !== 'khan.web.json') return {status: 200, body: bytes};
      return {status: 200, body: Buffer.from(JSON.stringify({...manifest, profile: 'debug'}))};
    default: return {status: 200, body: bytes};
  }
}

/** The directory listing the served view exposes: the on-disk files, minus deletions, plus virtual extras. */
export function mutatedListing(mutation, onDisk, manifest) {
  let files = [...onDisk];
  if (mutation === 'missing-file') files = files.filter(path => roleOf(manifest, path) !== 'worker');
  if (mutation === 'missing-wasm') files = files.filter(path => roleOf(manifest, path) !== 'wasm');
  if (mutation === 'extra-file') files.push(EXTRA_FILE);
  return files.sort();
}
