# Web package policy fixtures (K028-AC04, P011-T04)

Evidence for the K028-AC04 clauses on MIME, CSP, Worker loading, isolation requirements, approved authority grants and the
no-compiler/VM-payload rule, measured in real local browsers against a real web-dist. All measurements are loopback HTTP on one
Linux host. Nothing here is qualified or publishable: every receipt records `qualification: "not-qualified"` and
`publication_authorized: false`.

## What is exercised

| Piece | File |
| --- | --- |
| Pure policy linter, policy hash, package-policy checker, expectation matcher | `khan/web/web-policy.mjs` |
| 52 policy fixtures (40 from K028-AC04 + 12 variants, see [web-policy-variants.md](web-policy-variants.md)) + SHA-256 list | `khan/web/qualification/policies/<id>.policy.json`, `policies.sha256` |
| Loopback server + per-engine runner | `khan/web/qualification/run-policy.mjs` |
| In-browser page (document realm, Worker realm, embedding parent/child) | `khan/web/qualification/policy-page.mjs` |
| Unit tests and receipt validation | `khan/web/test/web-policy.test.mjs` |
| Receipts | `khan/evidence/web/policy/<engine>.json`, `index.json` |

### Linter (`lintCspForWasmRealm(csp, {role})`)

`role` is `compute-document`, `compute-worker` or `landing`. Violations (fail the lint):

- `CSP_MISSING`, `CSP_SCRIPT_SRC_MISSING` (neither `script-src` nor `default-src` in any enforced policy).
- Compute realms: `CSP_SCRIPT_SRC_NO_SELF`, `CSP_WASM_UNSAFE_EVAL_MISSING`; every role: `CSP_UNSAFE_EVAL` (in `default-src`, `script-src`, `script-src-elem`, `worker-src`, `child-src`).
- Landing: `CSP_LANDING_WASM_UNSAFE_EVAL` (the realm loads no Wasm).
- Documents (`compute-document`, `landing`): `CSP_WORKER_SRC_MISSING` / `CSP_WORKER_SRC_OPEN` and `CSP_FRAME_ANCESTORS_MISSING` / `CSP_FRAME_ANCESTORS_OPEN`. These must be set explicitly (a fallback does not count) and not be `*` or a bare scheme such as `https:`/`blob:`.

Recommendations (reported separately, never fail): `CSP_OBJECT_SRC_NOT_NONE`, `CSP_BASE_URI_MISSING`, `CSP_SCRIPT_SRC_OPEN`, `CSP_DUPLICATE_DIRECTIVE`.
Fallbacks follow CSP3: `script-src` falls back to `default-src`; a first duplicate directive wins; several enforced policies (several headers or comma-joined) intersect, so every one must satisfy the realm. Only `Content-Security-Policy` is judged; `-Report-Only` is not enforced.

### Package policy (`checkPackagePolicy(manifest, {grantedPolicy, actualFiles})`)

`PKG_MEDIA_TYPE` (wasm `application/wasm`; loader/module/worker `text/javascript`; data/reflection `application/json`), `PKG_EXTENSION_ROLE`, `PKG_ROLE_UNKNOWN`,
`PKG_AUTHORITY_UNAPPROVED` / `PKG_IMPORT_UNAPPROVED` / `PKG_FETCH_ORIGIN_UNAPPROVED` (against an explicit approved list), `PKG_FILE_TOO_LARGE` (more than 25 MiB = 26 214 400 bytes; exactly 25 MiB passes),
`PKG_PAYLOAD_EXCLUDED` (a path word naming a compiler, LLVM/MLIR, clang, QuickJS/VM, interpreter, JIT), `PKG_UNLISTED_FILE`, `PKG_MISSING_FILE`, `PKG_UNLISTED_REFERENCE`, `PKG_MALFORMED`.
The unit tests run it on every real dist in `$KHAN_QUAL_DISTS` (default `/tmp/webqual/qd`; `a`, `b`, `c`, `spin`: all pass with `approved_authorities: ['output.print']`) and on mutants of dist `a`. An absent dists directory fails the test; it never skips.

### Fixtures and the policy hash

Each `<id>.policy.json` holds `{id, role, scenario, description, serving, headers:{document, worker, assets, other_origin_assets?}, lint, expect, notes?}`, written in canonical key order with one-space indent.
`policies.sha256` lists the SHA-256 of every file. `policyHash(policy)` is the SHA-256 of the canonical JSON of `{scenario, serving, headers}`: exactly what the server serves. Expectations, notes and descriptions are not served and do not change it.
`isolation-none` is by design the same served set as `csp-strict-compute-document` (same hash `1c64ff8b2939…`); it is the explicit no-COOP/COEP row of the isolation matrix.
`expect` values: an exact string, `prefix*`, `!negated`, or a list of alternatives. The expectations are the ADR/spec-derived ones for a conforming engine; there are no per-engine expectations. Engine differences are recorded as `observed-divergence`, never absorbed.

### Variants (52: the 40 below + 12 nonce / Report-Only / report endpoint / Trusted Types variants in [web-policy-variants.md](web-policy-variants.md))

- **CSP for the Wasm realm (11):** strict document + Worker-response CSP; no `wasm-unsafe-eval` (both realms); `'unsafe-eval'` next to `wasm-unsafe-eval`; `'unsafe-eval'` only (engine control for the linter); landing-like document with a compiling Worker response; the inverse (document compiles, Worker response lacks it); `worker-src 'none'`; `worker-src` absent with `script-src 'self'` and with `child-src 'none'`; Report-Only without `wasm-unsafe-eval`; two enforced CSP headers (intersection).
- **Landing (2):** no Wasm (`script-src 'self'`); wrongly granting `wasm-unsafe-eval` (linter rejects, engine allows).
- **MIME (8):** `.wasm` as `application/octet-stream`, `text/plain`, missing, `application/wasm; charset=binary`; loader, sibling modules, Worker script and `khan.web.json` as `text/plain`.
- **frame-ancestors (6):** `'none'`, `'self'`, absent × a same-origin and a second-loopback-origin parent; blocked/loaded decided by a postMessage handshake with a 4 s timeout.
- **Isolation (7):** none; COOP only; COEP `require-corp` only; COOP+COEP `require-corp`; COOP+COEP `credentialless`; plus `Permissions-Policy: cross-origin-isolated=()`; isolated document whose Worker script response lacks COEP.
- **Second origin (6):** dist served from a second loopback origin with CORS; without CORS; with a strict document CSP; and, under COOP+COEP `require-corp`, CORS but no CORP, neither, CORP `cross-origin` but no CORS.

Per variant the page loads the dist's `loader.<sha12>.mjs` found through `khan.web.json`, runs `add(40, 2)` through `loadWebPackage` in the document realm and through `runInWorker` (or the dist's own scheduler with explicit bytes when the document cannot compile), and also calls `WebAssembly.compile`, `WebAssembly.compileStreaming` and `new Function` as controls. It reports per realm the Wasm compile result (`ok` or `refused:<error name or loader code>`), `crossOriginIsolated`, `SharedArrayBuffer` availability, the selected feature set, the Worker construction outcome, and every `securitypolicyviolation` event (`effectiveDirective`, blocked URI class, disposition). The page may be sequenced only within one browser launch per engine (the POST /report reply names the next fresh document).

The server records the response head Node actually serialised for every request. The receipt per variant has `headers_served` (per response class: count, statuses, content types, header set, `equals_policy`) and `served_headers_match_policy`; the page additionally re-reads the document, loader, wasm and Worker headers it can see (same-origin only) as `page_observed_headers`. A variant is `pass` only if the served headers equal the fixture's and every expectation matches.

## Rerun

```sh
export PATH=/home/me/.nvm/versions/node/v24.18.0/bin:$PATH
# dists: node khan/web/qualification/build-dists.mjs --khan /tmp/khan-tgt-WebQual/debug/khan --out /tmp/webqual/qd   (only if missing)
node khan/web/qualification/run-policy.mjs --dists /tmp/webqual/qd --out khan/evidence/web/policy
# one engine / some variants:
node khan/web/qualification/run-policy.mjs --dists /tmp/webqual/qd --out /tmp/p --only system-chrome --variants csp-strict-compute-document,landing-no-wasm
cd khan/web && node --test --test-isolation=none test/web-policy.test.mjs
```

The runner needs a browser per engine in `engines()` and `xvfb-run` for WebKitGTK. If a policy file is edited, regenerate `policies.sha256` (the runner refuses files that do not match it or that are not canonical) and rerun.

## Results (dist `a`, build_id `4caa9242…`, manifest sha256 `559bf797…`, compiler sha256 `3681fb5e…`; all 52 fixtures)

| Engine | Version | Status | Pass | Divergence | No report |
| --- | --- | --- | --- | --- | --- |
| `system-chrome` | Google Chrome 157.0.8103.78 | observed-with-divergences | 51 | 1 | 0 |
| `system-edge` | Microsoft Edge 157.0.4341.46 | observed-with-divergences | 51 | 1 | 0 |
| `playwright-chromium-1254` | Chrome for Testing 158.0.8127.18 | observed-with-divergences | 51 | 1 | 0 |
| `system-firefox` | Firefox 160.0 | observed-with-divergences | 51 | 1 | 0 |
| `playwright-firefox-1572` | Firefox 159.0 | observed-with-divergences | 51 | 1 | 0 |
| `system-epiphany` | GNOME Web 50.6 (WebKitGTK, xvfb) | observed-with-divergences | 41 | 11 | 0 |
| `playwright-webkit-2370` | MiniBrowser | **unmeasured** | - | - | - |

Of the 40 original fixtures the per-engine statuses are unchanged (Chromium 40/40, Gecko 39/40, Epiphany 33/40); the one new divergence in Chromium is `csp-enforced-report-to` and Epiphany's four new ones are listed in [web-policy-variants.md](web-policy-variants.md). Every receipt row now also carries `served_policy` (hash binding over the observed header sets) and a row whose binding is not equal is an `observed-divergence`.

`playwright-webkit-2370` is `unmeasured`: `browser exited: {"exit":127,"signal":null}; missing shared libraries: libicudata.so.74, libicui18n.so.74, libicuuc.so.74, libjpeg.so.8`. No pass is counted for it.
Zero browser relaunches were needed in any engine. The receipts count loopback requests answered 404 (`not_found_loopback_requests`: 2 in Chromium and Gecko, 10 in Epiphany); the paths are not recorded, and they are not counted in any header comparison. The per-variant table below covers the 40 original fixtures; the 12 variants are tabulated in web-policy-variants.md.

Per-variant results (family: pass in all engines of the family, or the diverging engine). Full per-engine observed values are in the receipts.

| Variant | Policy hash (12) | Expect | Chromium (3) | Gecko (2) | WebKit (1) |
| --- | --- | --- | --- | --- | --- |
| `csp-strict-compute-document` | `1c64ff8b2939` | mixed | pass | pass | pass |
| `csp-document-lacks-wasm-unsafe-eval` | `c91b16029c55` | mixed | pass | pass | DIV |
| `csp-unsafe-eval-with-wasm-unsafe-eval` | `d2bd741f2155` | allow | pass | pass | pass |
| `csp-unsafe-eval-only` | `7cd8d859acf9` | allow | pass | pass | pass |
| `csp-landing-document-worker-compiles` | `21889addc2fd` | mixed | pass | pass | pass |
| `csp-document-compiles-worker-lacks` | `280f6c3ea91e` | mixed | pass | pass | pass |
| `csp-worker-src-none` | `d7791ba9e28d` | mixed | pass | pass | pass |
| `csp-worker-src-missing-script-src-self` | `308103988e90` | allow | pass | pass | pass |
| `csp-worker-src-missing-child-src-none` | `df7532b236dc` | mixed | pass | pass | pass |
| `csp-report-only-lacks-wasm` | `64297fd9a925` | allow | pass | pass | DIV |
| `csp-two-enforced-headers-intersection` | `484f712418d2` | mixed | pass | pass | pass |
| `landing-no-wasm` | `9ba4822a3ff6` | mixed | pass | pass | pass |
| `landing-with-wasm-unsafe-eval` | `cf25f434cfab` | mixed | pass | pass | pass |
| `mime-wasm-octet-stream` | `e428978b6bb4` | mixed | pass | pass | pass |
| `mime-wasm-text-plain` | `668dfd2e9358` | mixed | pass | pass | pass |
| `mime-wasm-missing` | `fbd69af7d1bb` | mixed | pass | pass | pass |
| `mime-wasm-parameters` | `aad809a8d1e5` | allow | pass | pass | pass |
| `mime-loader-text-plain` | `5589fef95806` | mixed | pass | pass | pass |
| `mime-module-text-plain` | `2978f6759a04` | mixed | pass | pass | pass |
| `mime-worker-text-plain` | `e3b7d8ab59ff` | mixed | pass | pass | pass |
| `mime-manifest-text-plain` | `f6b9dda6ddde` | mixed | pass | pass | pass |
| `embed-frame-ancestors-none-same-origin-parent` | `b65b1fe92dc4` | refuse | pass | pass | pass |
| `embed-frame-ancestors-none-other-origin-parent` | `b107096ca14e` | refuse | pass | pass | pass |
| `embed-frame-ancestors-self-same-origin-parent` | `38e68335b50d` | allow | pass | pass | pass |
| `embed-frame-ancestors-self-other-origin-parent` | `f146974bfded` | refuse | pass | pass | pass |
| `embed-frame-ancestors-missing-same-origin-parent` | `84524b1390cb` | allow | pass | pass | pass |
| `embed-frame-ancestors-missing-other-origin-parent` | `ecd5b75dd76c` | allow | pass | pass | pass |
| `isolation-none` | `1c64ff8b2939` | allow | pass | pass | pass |
| `isolation-coop-same-origin-only` | `16329efb4ce6` | allow | pass | pass | pass |
| `isolation-coep-require-corp-only` | `579d9040d7a0` | allow | pass | pass | DIV |
| `isolation-coop-coep-require-corp` | `5facb52c362b` | allow | pass | pass | DIV |
| `isolation-coop-coep-credentialless` | `15b9f907071c` | allow | pass | pass | DIV |
| `isolation-permissions-policy-cross-origin-isolated-none` | `098a1c3f4345` | allow | pass | DIV (both) | DIV |
| `isolated-worker-response-lacks-coep` | `e45c7eb9440d` | mixed | pass | pass | pass |
| `xo-cors-ok` | `79a96f7f4ce2` | mixed | pass | pass | pass |
| `xo-no-cors` | `3c1fbd6cae3b` | mixed | pass | pass | pass |
| `xo-csp-script-src-self-only` | `930a6e5c18f5` | mixed | pass | pass | pass |
| `xo-coep-cors-no-corp` | `0b3e8baca666` | mixed | pass | pass | DIV |
| `xo-coep-no-cors-no-corp` | `644b057d0720` | mixed | pass | pass | pass |
| `xo-coep-corp-cross-origin-no-cors` | `48909e758419` | mixed | pass | pass | pass |

"mixed" means the expectation contains both allowed and refused outcomes (for instance the document compiles but the Worker is blocked).

## Findings

Divergences (kept verbatim in the receipts; each is an engine behaviour that differs from the fixture's expectation, not a harness retry):

- **Firefox 160.0 and 159.0, `isolation-permissions-policy-cross-origin-isolated-none`:** with COOP `same-origin`, COEP `require-corp` and `Permissions-Policy: cross-origin-isolated=()`, Firefox observed `isolation.cross_origin_isolated: "true"`, `isolation.shared_array_buffer: "true"`, `isolation.feature_set: "threads"` (expected `false`/`false`/`simd128` or `mvp`). Chromium honours the permission policy. Gecko does not, so a deployment cannot use that header to keep Firefox out of the `threads` set.
- **WebKitGTK (Epiphany 50.6):**
  - `csp-document-lacks-wasm-unsafe-eval`: Wasm compile is refused with `CompileError` in the document and in the Worker (`Refused to create a WebAssembly object because 'unsafe-eval' or 'wasm-unsafe-eval' is not an allowed source of script …`), but **no `securitypolicyviolation` event with `disposition: enforce` is dispatched for it** (`violation.refused_has_event` was `"false"`; Chromium and Gecko emit `blockedURI: wasm-eval`). The refusal is observable only as the exception.
  - `csp-report-only-lacks-wasm`: no `disposition: report` event for the Report-Only Wasm refusal (`violation.report_only_event` was `"false"`; the Chromium and Gecko engines emit one).
  - `isolation-coop-coep-require-corp`: `crossOriginIsolated` is `true` but `SharedArrayBuffer` is not available (`isolation.shared_array_buffer: "false"`), so the loader selects `simd128`, not `threads` (expected `threads`); a Worker whose script response carries COEP `require-corp` fails to start (`worker.load: refused:error-event`, runInWorker `W002`).
  - `isolation-coep-require-corp-only`: Worker with a COEP `require-corp` script response is refused (`W002`) although the document is not isolated (Chromium and Gecko run it).
  - `isolation-coop-coep-credentialless`: `crossOriginIsolated` `false`, no `SharedArrayBuffer`, feature set `simd128` (this build did not isolate under COEP `credentialless`; the receipt records the observation, not the cause).
  - `isolation-permissions-policy-cross-origin-isolated-none`: `crossOriginIsolated` is `true` (permission policy not honoured), and the COEP Worker is refused as above.
  - `xo-coep-cors-no-corp`: `isolation.feature_set` is `simd128`, expected `threads` (no `SharedArrayBuffer` in this WebKitGTK build).
- On every engine the `application/wasm; charset=binary` response (`mime-wasm-parameters`) is accepted by the loader (it compares the media-type essence) and by the Worker, while `WebAssembly.compileStreaming` refuses it with `TypeError` (Chromium: `Failed to execute 'compile' on 'WebAssembly'…`; Firefox: `WebAssembly: Response has unsupported MIME type 'application/wasm; charset=binary' expected 'application/wasm'`). A deployment must serve exactly `application/wasm`; the loader's byte path is not the compatibility ceiling.

Confirmed behaviours (all engines unless noted):

- A document and a Worker compile Wasm exactly when their own effective CSP lets them: `csp-landing-document-worker-compiles` (document `CompileError`, Worker returned `42`) and `csp-document-compiles-worker-lacks` (document `42`, Worker `CompileError`) both held in every engine. Landing without `wasm-unsafe-eval` refuses `WebAssembly.compile` with `CompileError` and `new Function` with `EvalError`.
- **The linter, not the engine, is the guard for `'unsafe-eval'`:** every measured engine compiled Wasm and allowed `new Function` under `'unsafe-eval'`, with and without `wasm-unsafe-eval`. The linter rejects both (`CSP_UNSAFE_EVAL`, and `CSP_WASM_UNSAFE_EVAL_MISSING` for the second). Likewise `landing-with-wasm-unsafe-eval` compiles in every engine and is rejected by the linter.
- Wasm refusal names: Chromium and Firefox `CompileError` (Chromium: `WebAssembly.compile(): Compiling or instantiating WebAssembly module violates the following Content Security policy directive because 'unsafe-eval' is not an allowed source of script …`; Firefox: `call to WebAssembly.compile() blocked by CSP`), WebKit `CompileError` (`Refused to create a WebAssembly object because …`).
- `.wasm` as `application/octet-stream`, `text/plain` or without Content-Type: the loader refuses with `V013`; `WebAssembly.compileStreaming` refuses with `TypeError`; the document-realm raw byte compile still works (`doc.raw_compile: ok`), which is why the loader checks the header itself. A `text/plain` loader, sibling module or Worker script is refused by `import()` / Worker construction (`TypeError` / error event); a `text/plain` `khan.web.json` is refused with `V013`.
- `worker-src 'none'` (and `worker-src` absent with `child-src 'none'`) blocks Worker creation; the document-realm call still returns `42`. `worker-src` absent with `script-src 'self'` falls back and the Worker runs. Chromium and Gecko emit a `worker-src` violation event; the linter still reports `CSP_WORKER_SRC_MISSING` for the absent case.
- `frame-ancestors`: `'none'` and the second-origin-parent `'self'` are blocked, same-origin-parent `'self'` and the absent directive load, on every engine (the Chromium/Gecko load event fires even when the document is blocked, so the postMessage handshake, not `load`, decides).
- COOP+COEP `require-corp`, and `credentialless` on Chromium and Gecko, give `crossOriginIsolated: true`, `SharedArrayBuffer` and the `threads` feature set; COOP alone and COEP alone do not. A Worker whose script response lacks COEP in an isolated document is refused (`isolated-worker-response-lacks-coep`).
- Second origin: with CORS the loader loads in the document realm; without CORS the manifest fetch and the module import fail with `TypeError`; a Worker from the cross-origin base is refused (`SecurityError` in Chromium, error event in Gecko/WebKit). Under COEP `require-corp` CORS-mode loads succeed without CORP but a no-cors load is refused, and CORP `cross-origin` lets a no-cors load pass while the CORS-mode loader still fails.
- Two enforced `Content-Security-Policy` headers intersect: the one lacking `wasm-unsafe-eval` wins in every engine.

## Unmeasured (kept as `unmeasured_gates` in `index.json`)

- `playwright-webkit-2370`: installed but not runnable (missing `libicu*.so.74`, `libjpeg.so.8`).
- `production-cdn-and-cloudflare-headers`: only a loopback Node server with fixture headers; no Cloudflare Pages/Workers header rules, edge cache or HTTPS origin.
- Safari/macOS, Safari and every browser on iOS, Chrome on Android and other mobile browsers, Windows hosts, macOS Chrome/Firefox/Edge; older/beta channels.
- `csp-reporting-endpoints`: no `report-uri`, `report-to` or `Reporting-Endpoints`; violations observed only through the in-page `securitypolicyviolation` event.
- `trusted-types`, `csp-nonce-hash-unsafe-hashes-variants`.
- `third-party-embedding-adversary`: frame-ancestors saw only a same-origin and a second loopback-origin parent; no real third-party embedder, sandboxed iframe or plugin test (K021-AC04).
- `https-secure-context-origins`, `service-worker-controlled-pages`, `differing-wasm-dist-features` (only the scalar `add` dist; the `threads` module was selected but not run under load).

The package-policy checks (MIME per role, approved authorities, 25 MiB ceiling, compiler/VM payload exclusion, unlisted files) are covered by the unit test against the real dists; they are not a browser measurement and do not establish that any production dist directory excludes unused payload, only that the qualification dists do.
