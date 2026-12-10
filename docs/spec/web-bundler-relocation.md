# Web-dist bundler relocation fixtures (K028-AC01, bundler clause)

K028-AC01 requires that each bundler flow (Vite, webpack or esbuild) has a fixture that loads the Wasm from a relocated
output directory, and that an unlisted file, or a file whose hash differs from the manifest, fails validation. This
document records the fixture, how to rerun it, what 3 bundlers x 6 launchable engine builds observed, and what stays
unmeasured. Every receipt says `qualification: not-qualified` and `publication_authorized: false`.

## What is exercised

One real web-dist (`khan build --target wasm32-web --wasm-feature-sets` of `programs/add-a.kh`, 27 files + `khan.web.json`)
and one fixture app (`qualification/bundlers/fixtures/app.mjs`, plain ES module, no framework) built with:

| Bundler | Pinned version | Build |
|---|---|---|
| esbuild | 0.28.2 | `--bundle --format=esm --target=es2022 --minify --entry-names=assets/[name]-[hash]` (no other option) |
| webpack | 5.112.2 (webpack-cli 7.3.1) | `mode: production`, `output.filename: assets/app.[contenthash:12].js`, ES-module output, no plugins; `externals` for `node:worker_threads` and `module.parser.javascript.url: false`, `importMeta: false` (see findings) |
| Vite | 8.3.8 (rolldown 1.2.19) | `vite build`, `base: './'`, relocated dist carried by `publicDir` |

Third-party tools live outside the repository (`install_root` in `qualification/bundler-pins.json`; no repo dependency
change). The pin file records versions, source (`https://registry.npmjs.org/`), npm tarball sha256, lock integrity and the
`package-lock.json` sha256; the runner (`toolchain.mjs`) refuses to build when any installed `package.json` version,
tarball sha256, lock entry or the lockfile digest differs.

Layout per bundler output directory (`<out>/`):

- `assets/<hashed bundle>.js` and `index.html`: the bundle.
- `static/moved/v9/`: the web-dist, relocated. It is a different directory from the bundle and from the dist's original
  location. The harness step `relocateDist` (a recursive copy, identical for the three bundlers; Vite reaches the output
  through `publicDir`) is not under test; the build records `relocated_dist.identical_to_original` and re-verifies every
  asset in the output with `verifyWebAssets` plus a directory listing.
- The app is told the dist only through an absolute `base` URL query parameter. Nothing in the app resolves a dist asset
  through `import.meta.url`, apart from the canary below.

Two variants run against the same relocated dist:

- `bundled`: a generated `loader-entry.mjs` re-exports `loadWebPackage` from the dist's hashed `js/loader.<sha12>.mjs`
  (and `verifyWebAssets`/`validateWebManifest` from the hashed `js/web-manifest.<sha12>.mjs`) so the loader and its module
  graph are bundled into the app.
- `external`: the app reads `khan.web.json`, then dynamically `import()`s the loader by the URL the manifest lists
  (`/* @vite-ignore */ /* webpackIgnore: true */`), so the bundler leaves it alone.

Scenarios per bundler (14 per variant, plus 2 bundle-level, 30 total), all in a real browser page served from loopback:

| Scenario | Assertion |
|---|---|
| `load-from-relocated-base` | loader requests == `[khan.web.json, <selected module>]`; `add(40n,2n)` is `42`; build_id equals the dist's; bundle and dist are in separate directories |
| `forced-scalar-fetches-only-the-baseline` | requests == `[khan.web.json, <mvp module>]`, selection `mvp`, sum 42 |
| `worker-run-from-relocated-dir` | `runInWorker({name:'main', platform:'browser'})` outputs `42\n` through the manifest-resolved worker URL in the relocated directory |
| `every-listed-asset-is-served-and-verifies` | `verifyWebAssets` over every listed asset with a `listFiles` listing endpoint that lists the served directory |
| `tampered-module-refused` | flipped last Wasm byte: loader `V004` |
| `manifest-hash-mismatch-refused` | last hex digit of each Wasm digest changed in `files[]` and the ABI record: loader `V004` (bytes differ from the listed hash), `verifyWebAssets` `V010` (build_id no longer matches the listing) |
| `tampered-listed-file-fails-verification` | flipped byte in the Worker file: `verifyWebAssets` `V004` |
| `extra-unlisted-file-refused` | listing contains `js/injected-unlisted.mjs`: `V001`; the server also confirms the file was never requested |
| `deleted-listed-file-refused` | Worker file absent from listing and 404: `V002` |
| `deleted-selected-module-load-fails` | selected Wasm 404: loader `V011` |
| `incompatible-loader-abi-refused` | `abi_versions: ['scalar-wasm-99']`: `M015` |
| `debug-profile-refused-in-release-loader` | `profile: 'debug'`: `M012` |
| `base-url-without-trailing-slash-refused` | `V009` |
| `wrong-mime-on-wasm-refused` | `application/octet-stream` for `.wasm`: `V013` |
| `bundle/canary-import-meta-url-adjacency-fails-after-relocation` | `new URL('khan.web.json', import.meta.url)` from the bundle must 404 (the loopback server logs the 404) |
| `bundle/canary-control-adjacent-layout-resolves` | the same code anchored inside the relocated dist must return the manifest, proving the canary can pass and fail |

Mutations are applied by the loopback server on the fly to the relocated dist (`/m/<mutation>/b/<bundler>/...`); no
copied or committed file is edited. The scenario passes only when the page's assertion AND the server-side request log
agree (`server-mutations.mjs`, `scenario-catalog.mjs#checkObservation`): for instance a refused module must have been
requested before being refused, the extra file must never be requested, a bundled variant must never import the loader
from the relocated directory, and the Worker file must be requested exactly once.

Each engine runs two passes: `plain`, and `isolated` (COOP `same-origin` + COEP `require-corp`). Non-loopback traffic
fails closed at a dead proxy (`launchEngine`). Each bundler runs in its own iframe document.

## Rerun

```
export PATH=/home/me/.nvm/versions/node/v24.18.0/bin:$HOME/.cargo/bin:/usr/local/bin:/usr/bin:/bin
node khan/web/qualification/build-dists.mjs --khan <khan binary> --out /tmp/webqual/qd      # only if the dists are missing
cd khan/web && node qualification/bundlers/run-bundlers.mjs --dists /tmp/webqual/qd --out ../evidence/web/bundlers [--only <profile-id>] [--dist a]
cd khan/web && node --test --test-isolation=none test/bundlers.test.mjs                       # no browser
cd khan/web && KHAN_WEB_DISTS=/tmp/webqual/qd node --test --test-isolation=none test/bundlers.test.mjs   # adds the Node-side replay (builds all three bundlers)
```

The default test validates the pin file against the installed toolchain (skipped only when the install root is absent),
the pure scenario/mutation logic with mutants beside controls, and the retained receipts. Browser launches belong to the
runner.

## Result summary (`khan/evidence/web/bundlers/`)

Compiler sha256 `cdbc67f12f89b69914b8a1a1838c7d1223c7cf1f62f1ff5e6ce3265629834472`; dist `a` manifest sha256
`7655cd1b568a6a66211a23fcba67defbd5836c042791e031da9c436b53eaf9e3`, build_id `9df2dceced66...`; lockfile sha256
`ed4713419aa11c01ff06ef91af66eeac9acab0eeeaa8a51a64fec3d00f0aae33`. Cells = 3 bundlers x 30 scenarios = 90 per pass.

| Engine | Plain | Isolated | Feature set selected (plain / isolated) |
|---|---|---|---|
| system-chrome (Google Chrome 157.0.8103.78) | 90/90 | 90/90 | simd128 / threads |
| system-edge (Microsoft Edge 157.0.4341.46) | 90/90 | 90/90 | simd128 / threads |
| system-firefox (Mozilla Firefox 160.0) | 90/90 | 90/90 | simd128 / threads |
| system-epiphany (Web 50.6, WebKitGTK, xvfb) | 90/90 | 90/90 | simd128 / simd128 |
| playwright-chromium-1254 (Chrome for Testing 158.0.8127.18) | 90/90 | 90/90 | simd128 / threads |
| playwright-firefox-1572 (Firefox 159.0) | 90/90 | 90/90 | simd128 / threads |
| playwright-webkit-2370 | unmeasured | unmeasured | `launch failure: {"exit":127,"signal":null}`; missing `libicudata.so.74`, `libicui18n.so.74`, `libicuuc.so.74`, `libjpeg.so.8` |

Bundle files (sizes from the retained receipts; names and digests are in each receipt under `bundlers.<name>.build`):
esbuild `assets/app-<hash>.js` 162337 bytes; webpack `assets/app.<contenthash12>.js` 162996 bytes; Vite
`assets/index-<hash>.js` 161970 bytes plus `rolldown-runtime` (726) and `__vite-browser-external` (103). Each output
holds the relocated dist (28 files, identical to the original, 3 Wasm modules re-verified).

## Findings

- No engine divergence and no failing scenario was observed; no failing evidence exists to retain. All 6 launchable
  engines pass 90/90 in both passes (1080 scenario cells).
- Epiphany/WebKitGTK reports `crossOriginIsolated: true` in the isolated pass but `SharedArrayBuffer` is unavailable, so
  the loader rejects `threads` (`missing: ['shared-memory']`) and selects `simd128` there; every other engine selects
  `threads` when isolated.
- webpack 5.112.2 with only an entry and an output directory FAILS on the dist's module graph:
  `Module not found: Error: Can't resolve './scalar-worker.mjs'` (from `new URL('./scalar-worker.mjs', import.meta.url)` in
  `worker-runtime`, a fallback the loader never uses because it passes an explicit worker URL) and `UnhandledSchemeError:
  Reading from "node:worker_threads" is not handled by plugins` (the Node-only branch). The qualification build therefore
  sets `externals` for `node:worker_threads` and `module.parser.javascript.url: false`; the same default-config probe for
  esbuild exits 0 with no diagnostics, and Vite exits 0 with two warnings (`new URL('./scalar-worker.mjs', import.meta.url)
  doesn't exist at build time ...` and `Module "node:worker_threads" has been externalized for browser compatibility`).
  The probes are recorded verbatim in each receipt under `bundlers.<name>.default_config_probe`.
- A manifest digest that differs from the file name is already refused at manifest validation (`M006`), and an ABI
  record that disagrees with the listing by `M017`, before any digest comparison; `manifest-hash` therefore edits the last
  hex digit in both places so that the comparison itself (`V004`/`V010`) is what refuses.
- The dist's own Worker file is not bundled: its modules are fetched from the relocated directory (the worker scenario requests 21 distinct dist files in the
  bundled variant, of which the Worker file and its module graph are not in the bundle).

## Unmeasured (kept as `unmeasured_gates` in `index.json`)

Safari/macOS; iOS and every iOS browser; Android Chrome; mobile Firefox and other mobile browsers; Windows hosts; macOS
Chrome/Firefox/Edge; older and beta channels (one build of each installed engine only); `playwright-webkit-2370`
(installed but not launchable); production CDN, real origins and deployment pipeline; bundler ecosystem breadth (Rollup,
Parcel, Next.js, Turbopack, webpack 4, other plugins/configurations; one version each of esbuild, webpack and Vite);
bundler dev-server and HMR modes (production builds only); content-hash/SRI of the ES module graph by the browser (the
loader hashes Wasm and data assets only; the module graph rests on hashed names plus the manifest listing); integrity of
the bundled copy of the loader (a bundler rewrites it, so the manifest digest of `js/loader.<sha12>.mjs` does not cover
the bundled copy); GPU/WebGPU; performance, bundle-size budgets and memory.
