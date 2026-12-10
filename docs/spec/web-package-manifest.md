---
normative: true
language_profile: legacy
date: 2026-11-14
---

# Web package manifest (`khan.web.json`)

PLAN-P011-T01 and PLAN-P014-T04 share one schema: the web package manifest of a web-dist directory (ADR-K028).
The structural schema is `khan/schemas/v1/khan-web-manifest.schema.json`, beside its producer. Digests, cross-field
rules, module-content checks and asset resolution are implemented by `khan/web/web-manifest.mjs`. The producer is
`khan build --target wasm32-web --wasm-feature-sets -o <directory>` (`khan/src/web_dist.rs`); host-world fixtures use
`khan/web/web-manifest-builder.mjs`. This is the initial schema: no predecessor exists, so there are no migration
fixtures and no transition window. It is local and experimental and qualifies no environment.

## One format

`khan.web.json` (kind `khan-web-manifest`, schema 1) replaces the earlier feature-set manifest
(`khan-wasm-feature-sets`, `<name>.features.json`) and the host-authority manifest (`khan-host-authority-manifest`).
The compiler no longer writes either. Their content is now the `features`, `fallbacks` and `authorities` sections.
Each module's ABI record (the schema 1 `khan-web-package` object that the existing `instantiatePackage` validators
check) is embedded once as `package.modules[].abi`; it is the module's ABI record, not a second manifest. A
standalone `<name>.web.json` is still written for the single-artifact builds (`khan build ... -o x.wasm`, package
builds, schema 2..7 profiles) that do not yet produce a web-dist; they are not distribution manifests.

## Layout

```
khan.web.json
wasm/<name>.<set>.<sha256-12>.wasm
js/loader.<sha256-12>.mjs            the only entry; one per dist
js/<module>.<sha256-12>.mjs          loader dependencies; js/<data>.<sha256-12>.json for JSON modules
workers/<name>.<sha256-12>.mjs
wgsl/<name>.<sha256-12>.wgsl         shader source (producer: PLAN-P010; validated here)
reflection/<name>.<sha256-12>.json   shader reflection (producer: PLAN-P010; validated here)
types/<name>.d.ts                    declarations; listed, not hashed (no producer yet)
```

Every runtime asset's name embeds the first 12 hex digits of its SHA-256 (`M006` if they differ); only the manifest is
un-hashed and it does not list itself. The producer rewrites each emitted module's relative imports to the hashed
names of its dependencies, in dependency order, so a module's hash covers everything it imports.

## Sections

| Section | Content |
| --- | --- |
| `schema_version`, `kind`, `experimental`, `profile` | `1`, `khan-web-manifest`, `true`, `release` or `debug`. A loader asked for `release` refuses `debug` (`M012`); the two profiles never share a dist. |
| `build` | `build_id` (SHA-256 of the sorted `path NUL sha256 LF` lines of `files`; `V010` if it differs), `compiler {name, version, target}`, `toolchain.clang` (recorded, outside `build_id`). |
| `files[]` | `path`, `sha256`, `size`, `media_type`, `role` (`wasm`, `loader`, `module`, `data`, `worker`, `wgsl`, `reflection`, `types`). Each role fixes the directory, the name pattern and the media type. `loader`/`worker` files carry `abi_versions`; `wgsl`/`reflection` files carry their shader `entry`. |
| `package` | `name`, `world` (`khan-env-abi-v1` or `khan-web-host-v1`), `abi_version`, `abi_schema_version`, `entry_points[]` (the ABI function table), `modules[]` (`feature_set`, `file`, embedded `abi` or `null`), `loader`, `workers[]`. |
| `features` | `baseline: mvp` and `entries[]` with the fixed `requires` and the inspected `observed_features` of each module. |
| `fallbacks` | `preference`, `terminal: mvp`, `entries[]` (each pair marked `identical-results` with reason `F-REQUIRES-MISSING`) and `implementations[]` (GPU entry to Wasm entry, equivalence-marked). |
| `scheduler` | `modes` (`main-realm` = single thread, `dedicated-worker` = message passing, `shared-memory-workers`), `default` (`dedicated-worker` for Khan-produced dists), `fallbacks[]` (`{from, to, reasons, equivalent_for}`; see [web-scheduler-tasks.md](web-scheduler-tasks.md)), `isolation` (COOP/COEP, required when a `threads` module exists or `shared-memory-workers` is declared), `shared_memory_scheduler` (true exactly when `shared-memory-workers` is declared). `M019` refuses an invalid declaration. |
| `authorities` | `target`, `granted[]`, `approved_imports[]`, and the host configuration sections (`fetch`, `dom`, `storage`, `clock`, `random`). Adapter kind, coarse adapter information and compute are three separate names (`webgpu.adapter-kind`, `webgpu.coarse-adapter-info`, `webgpu.compute`); a `cpu-only` target holds none. |
| `resources` | `memory.profiles[]` (the memory ceiling per environment profile) with `default_profile`, `resource_ceilings`, `host_limits`. |
| `custom_sections` | `allowlist` (a subset of `khan.abi`, `name`, `target_features`; debug, source-map and other sections can never be listed, `M021`). |
| `gpu` | `null`, or `shaders[]`: `entry`, `wgsl` and `reflection` file paths, `workgroup_size`, `bindings`, `fallback_entry`. A manifest with shaders is target `webgpu`. |

`authorities.granted` in the env-ABI world is checked against the module's real imports (`V012`): `khan_print_*` needs
`output.print`, any other `env` import needs `resource.host-buffers`, `khan_fail` and the threads shared-memory import
need nothing, and grants must equal needs. Memory profiles must equal each module's declared maximum (`V008`); no
module may be exported with a debug, source-map or unlisted custom section.

## Validation and loading

`validateWebManifest` refuses unknown fields at every level (`M002`), missing fields (`M001`) and every cross-field
violation named above; its error codes are `M001`-`M023` (structure and rules) and `F001`/`F003`/`F004` (feature
sets). `verifyWebAssets(manifest, readBytes, {listFiles})` additionally checks `build_id`, every asset's size
(`V003`) and digest (`V004`), unlisted (`V001`) and missing (`V002`) files, each Wasm module's byte-level feature
inspection, custom-section allowlist (`V007`), memory ceiling (`V008`) and import-derived authorities (`V012`).

The loader (`js/loader.<sha256-12>.mjs`, source `khan/web/web-loader.mjs`) is `loadWebPackage({baseUrl, fetch, output,
host})`. It fetches `khan.web.json` and each asset through the manifest and an explicit `baseUrl` (`resolveAsset`
refuses a base without a trailing slash, an absolute path or another origin, `V009`), verifies size and digest before
use, fetches only the selected module, and resolves the Worker file through the manifest (`workerUrl`,
`runInWorker`). It never uses `import.meta.url` adjacency for assets. The browser cannot hash-check an ES module before
running it, so the integrity of the loader's own module graph rests on the content-hashed names and the listing, not on
a pre-execution check.

## Producer limits

The producer emits the env-ABI world for the scalar and resource schema 1 profiles, one module per CPU feature set.
It does not yet emit host-world packages, `gpu` sections, `types/*.d.ts`, a bundler-specific layout (the unbundled ES
module layout is the only one; no Vite, webpack or esbuild flow is fixtured), or a debug profile. The manifest schema
and validator accept the host world, `gpu` sections and `types` files; their producers belong to PLAN-P010 and later
work. Releases that use a different runtime asset set must change the embedded table in `web_dist.rs`.
