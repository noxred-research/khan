import {inspectModule} from './wasm-features.mjs';
import {CUSTOM_SECTION_ALLOWLIST, ENVIRONMENT_PROFILE_DEFAULT, WORLD_HOST, computeBuildId, sha256Hex} from './web-manifest.mjs';

/**
 * Browser-safe helpers that assemble `khan.web.json` objects for host-world packages and tests. The Wasm producer
 * for the env-ABI world is the Rust compiler (`khan build --wasm-feature-sets`, khan/src/web_dist.rs); this builder
 * serves fixtures, mutation tests and the host-authority browser scenarios, and uses the same naming rules.
 */
const textBytes = text => new TextEncoder().encode(text);

export async function hashedFile(directory, stem, extension, role, bytes, extra = {}) {
  const sha256 = await sha256Hex(bytes);
  const media = {wasm: 'application/wasm', loader: 'text/javascript', module: 'text/javascript', worker: 'text/javascript', data: 'application/json', reflection: 'application/json', wgsl: 'text/wgsl'}[role];
  return {path: `${directory}/${stem}.${sha256.slice(0, 12)}.${extension}`, sha256, size: bytes.length, media_type: media, role, ...extra};
}

/** Recompute build_id after any edit to the file list. */
export async function refreshBuildId(manifest) {
  manifest.build.build_id = await computeBuildId(manifest.files);
  return manifest;
}

/** A host-world manifest and its assets: `{manifest, files: Map<path, Uint8Array>}`. */
export async function buildHostWebManifest({name, bytes, authorities = {}, hostLimits = {}, loaderSource = 'export {};\n'}) {
  const loaderBytes = textBytes(loaderSource);
  const moduleFile = await hashedFile('wasm', name, 'wasm', 'wasm', bytes);
  const loaderFile = await hashedFile('js', 'loader', 'mjs', 'loader', loaderBytes, {abi_versions: [WORLD_HOST]});
  const inspection = inspectModule(bytes);
  const memory = inspection.memories[0] ?? {minimum: 1, maximum: 1};
  const target = authorities.target ?? 'cpu-only';
  const manifest = {
    schema_version: 1, kind: 'khan-web-manifest', experimental: true, profile: 'release',
    build: {build_id: '0'.repeat(64), compiler: {name: 'khan', version: '0.0.0-fixture', target: 'wasm32-web'}, toolchain: {clang: 'fixture'}},
    files: [moduleFile, loaderFile],
    package: {name, world: WORLD_HOST, abi_version: WORLD_HOST, abi_schema_version: 1, entry_points: [], modules: [{feature_set: 'mvp', file: moduleFile.path, abi: null}], loader: loaderFile.path, workers: []},
    features: {baseline: 'mvp', entries: [{feature_set: 'mvp', requires: [], observed_features: inspection.features, module: moduleFile.path}]},
    fallbacks: {terminal: 'mvp', preference: ['mvp'], entries: [], implementations: []},
    scheduler: {modes: [{name: 'main-realm', requires: []}], default: 'main-realm', fallbacks: [], isolation: null, shared_memory_scheduler: false},
    authorities: {target, granted: [], approved_imports: [], ...authorities},
    resources: {memory: {profiles: [{id: ENVIRONMENT_PROFILE_DEFAULT, max_memory_bytes: (memory.maximum ?? memory.minimum) * 65536}], default_profile: ENVIRONMENT_PROFILE_DEFAULT},
      resource_ceilings: {max_resource_bytes: null, max_resource_handles: null, max_output_bytes: null}, host_limits: {max_steps: 100000, timeout_ms: 10000, max_pending: 4, ...hostLimits}},
    custom_sections: {allowlist: [...CUSTOM_SECTION_ALLOWLIST]},
    gpu: null,
  };
  await refreshBuildId(manifest);
  return {manifest, files: new Map([[moduleFile.path, bytes], [loaderFile.path, loaderBytes]])};
}
