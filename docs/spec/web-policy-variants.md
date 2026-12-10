# Web policy variants and served-policy identity (P011-T04)

Extends [web-policy-fixtures.md](web-policy-fixtures.md): the nonce, Report-Only (with a real report endpoint) and Trusted Types
CSP variants, a linter that knows them, `weakensRequired`, and a doctor result bound to the policy headers the browser actually
received. All measurements are loopback HTTP on one Linux host; every receipt keeps `qualification: "not-qualified"` and
`publication_authorized: false`. Deployed (production/CDN/HTTPS) verification is separate and listed as unmeasured below.

## Linter additions (`khan/web/web-policy.mjs`)

`lintCspForWasmRealm(csp, {role, requireTrustedTypes})`. Every earlier code and behaviour is unchanged. New:

| Code | Kind | Rule |
| --- | --- | --- |
| `CSP_STRICT_DYNAMIC_NO_NONCE_OR_HASH` | violation | `'strict-dynamic'` without a nonce or hash source in the same source list admits nothing |
| `CSP_NONCE_WEAK` | violation | a nonce below 128 bits: fewer than 22 base64 characters before padding, or not base64 (`{{nonce}}` stands for a runner-generated 16-byte value) |
| `CSP_TRUSTED_TYPES_WILDCARD` | violation | `trusted-types *` when Trusted Types is required (by `requireTrustedTypes`, i.e. a fixture's `lint.<set>.require_trusted_types`, or by `require-trusted-types-for 'script'` in the same policy) |
| `CSP_TRUSTED_TYPES_REQUIRE_MISSING` | violation | `requireTrustedTypes` is set but no enforced policy has `require-trusted-types-for 'script'` |
| `CSP_UNSAFE_INLINE_WITH_NONCE` | recommendation | `'unsafe-inline'` beside a nonce or hash source |
| `CSP_TRUSTED_TYPES_ALLOW_DUPLICATES` | recommendation | `'allow-duplicates'` in `trusted-types` |
| `CSP_TRUSTED_TYPES_NO_EFFECT` | recommendation | `trusted-types` without `require-trusted-types-for 'script'` in the same policy |

A compute realm now satisfies script admission with `'self'`, or with `'strict-dynamic'` plus a nonce/hash source (`'self'` is ignored
under strict-dynamic, so it is not required there). A nonce alone, with neither `'self'` nor `'strict-dynamic'`, still raises
`CSP_SCRIPT_SRC_NO_SELF`. Only `content-security-policy` is enforced; `content-security-policy-report-only` is never read as enforced:
a Report-Only-only policy is `CSP_MISSING` and a Report-Only header cannot supply `'wasm-unsafe-eval'` (unit tests).

### `weakensRequired(requiredHeaders, observedHeaders)`

Both arguments are header sets by name (`{document, worker, assets, ...}`). For every set whose required headers enforce a CSP, each
enforced required policy must be met by some enforced observed policy. Findings carry `{set, code, directive, token, loosens}`:
`CSP_WEAKENS_CSP_MISSING` (no enforced CSP in the variant), `CSP_WEAKENS_DIRECTIVE_DROPPED` (directive and its CSP3 fallbacks absent),
`CSP_WEAKENS_TOKEN_ADDED` (a source the required policy does not grant, `loosens: true`), `CSP_WEAKENS_TOKEN_DROPPED` (a required
source such as `'wasm-unsafe-eval'` is missing; tighter but it breaks what the required policy grants, `loosens: false`). Nonce, hash,
`'strict-dynamic'`, `'report-sample'` and `'none'` never count as added; `'self'` replaced by strict-dynamic + nonce/hash is not a drop.
`weakensCodes(result)` lists the codes. Each variant fixture names its `required` policy and declares `expect_weakens`; the unit tests
and the runner both recompute it.

## Placeholders and hashes

Header values may carry `{{nonce}}` and `{{report_uri}}`. `policyHash` is over the template. The runner fills a fresh `newNonce()` (16 random
bytes, base64) per document response, stamps it on the page's `<script nonce>`, and fills `{{report_uri}}` with `<origin>/v/<id>/csp-report`.
`templateBack` turns nonce sources and the endpoint in an observed header back into the placeholders; `servedHashOverSets` hashes the
served-set shape over the observed sets after `compareHeaders` normalisation, so equal template and observation hash equal.

## Fixtures (12 new; 52 in all; `policies.sha256` regenerated, the 40 earlier files' bytes unchanged)

| Fixture | Serves | Expectation |
| --- | --- | --- |
| `csp-nonce-strict-dynamic` | document `script-src 'nonce-{{nonce}}' 'strict-dynamic' 'wasm-unsafe-eval'` | loader import, Wasm, Worker work; an un-nonced script element created by the page is admitted; script nonce equals the response's header nonce; two document responses carry distinct nonces |
| `csp-nonce-without-strict-dynamic` | same without `'strict-dynamic'`, no `'self'` | page script and its imported loader module work (module imports inherit the nonce, HTML Standard "descendant script fetch options"); an un-nonced created script element is refused (`script-src-elem` violation). The linter rejects it (`CSP_SCRIPT_SRC_NO_SELF`). *The task brief expected the loader import to be refused; the HTML spec and all six engines say it is admitted, so the expectation was wrong and now matches the spec* |
| `csp-report-only-worker-src-none` | enforced strict + Report-Only `worker-src 'none'` | Worker works; page event has disposition `report` |
| `csp-report-only-worker-src-none-report-uri` | same + `report-uri {{report_uri}}` in the Report-Only policy | additionally the endpoint received `report` dispositions in the report-uri format |
| `csp-report-only-grants-wasm-enforced-lacks` | enforced without `'wasm-unsafe-eval'`, Report-Only granting it | Wasm refused in both realms (Report-Only never grants) |
| `csp-report-only-only-no-enforced` | strict policy only as Report-Only | nothing enforced (eval allowed), linter `CSP_MISSING` |
| `csp-enforced-report-uri` | enforced + `report-uri {{report_uri}}` | endpoint received an `enforce` report (legacy format) |
| `csp-enforced-report-to` | enforced + `report-to csp-endpoint` + `Reporting-Endpoints: csp-endpoint="{{report_uri}}"` | endpoint received an `enforce` report in `application/reports+json` |
| `tt-required-no-policy` | `require-trusted-types-for 'script'`, no `trusted-types`, no policy given to the scheduler | plain `new Worker(url)` refused; `loader.runInWorker` fails |
| `tt-policy-khan-worker` | `trusted-types khan-worker`; the page creates that policy and passes it as `scriptUrlPolicy` | Worker runs; plain URL still refused |
| `tt-policy-name-forbidden` | `trusted-types other` | `createPolicy('khan-worker')` throws (`trusted-types` violation); Worker refused |
| `tt-wildcard-policy-names` | `trusted-types *` | policy created, Worker runs; the linter rejects `CSP_TRUSTED_TYPES_WILDCARD` |

Page additions (`policy-page.mjs`, existing fixtures unchanged): `client.trusted_types.policy` fixtures measure `typeof trustedTypes`
(`tt.supported`), policy creation (`tt.policy_created`), a plain-URL Worker (`tt.plain_worker`) and sink/policy violations;
`client.injected_script` creates an un-nonced module script (`doc.injected_script`). The runner adds server-side keys: `nonce.*`,
`report.delivered/format/dispositions`. Engines without Trusted Types are not forced to match: `tt.supported` is recorded and a mismatch
is an `observed-divergence`. All six launchable engines reported `tt.supported: true`, so the no-Trusted-Types path was not exercised.

## Receipt binding

Every receipt row has `served_policy`: `policy_hash` (fixture hash over the template), `observed_hash` (hash over the header sets
the engine actually received, nonce and endpoint templated back), `declared_hash_of_observed_sets`, `equal`, `observed_sets`,
`unobserved_sets` (declared sets no response served, e.g. a Worker script whose construction was refused before any fetch). The row is
`observed-divergence` when the binding is not equal, whatever the expectations say. Variant rows also carry `weakens` (declared and served,
against the named required policy), `nonce` (response counts, distinct count, entropy, script/header nonce match) and `reports`
(requests/entries/formats/dispositions at the endpoint). The runner keeps the last engine alive up to `--report-grace-ms` (default 90 s) when a report
endpoint has not been hit yet; the grace used is in `browser.report_grace`.

## Observed results (this host, receipts `khan/evidence/web/policy/`)

Existing 40 fixtures: per-engine statuses identical to the previously committed receipts (Chrome, Edge, Chrome for Testing 40/40;
Firefox 160 and 159 39/40; Epiphany 33/40). New variants: 12 × 6 launchable engines = 72 rows, 65 pass, 7 `observed-divergence`;
Playwright WebKit 2370 stays `unmeasured` (exit 127, missing libicu 74 and libjpeg 8). Totals per engine over all 52: Chrome 51, Edge 51,
Chrome for Testing 51, Firefox 160 51, Firefox 159 51, Epiphany 41 passes.

Divergences, retained:

- **`csp-enforced-report-to` in Chrome 157, Edge 157, Chrome for Testing 158:** no report reached the loopback HTTP endpoint within 90 s (the enforced violation occurred; the `report-uri` variant is delivered). In an ad hoc one-off (not a retained receipt) Chrome 157 delivered the same report to an HTTPS `Reporting-Endpoints` endpoint (self-signed, `--ignore-certificate-errors`) within 1 s, so the loopback-HTTP endpoint is the likely cause [INFERENCE]; HTTPS collector delivery stays unmeasured in the receipts. Firefox 160/159 and Epiphany delivered report-to.
- **Epiphany 50.6, `csp-enforced-report-uri` and `csp-report-only-worker-src-none-report-uri`:** delivered, but the legacy report body has no `disposition` field (observed `absent`, expected `enforce`/`report`).
- **Epiphany, `csp-enforced-report-to`:** two requests delivered with `Content-Type: application/csp-report` (not `application/reports+json`) whose body is neither a Reporting API JSON array nor legacy `{"csp-report": ...}` JSON (recorded as format `unparsed`, so `report.format` observed `unparsed`, expected `reporting-api`; body not retained).
- **Epiphany, `csp-report-only-grants-wasm-enforced-lacks`:** `violation.refused_has_event` observed `false`: the Wasm refusal fires no `securitypolicyviolation` (same divergence as the existing `csp-document-lacks-wasm-unsafe-eval` row).

Not divergences: every engine refuses a plain `new Worker(url)` under `require-trusted-types-for 'script'`, accepts the `khan-worker`
`createScriptURL` policy passed as `scriptUrlPolicy`, throws on a forbidden policy name, honours a Report-Only policy without enforcing it,
and admits the module import graph of a nonced script without `'strict-dynamic'` while refusing an un-nonced created script.

## Doctor (`khan/web/doctor.mjs`, Chromium only)

`--policy-file <fixture.policy.json>` adds `servedPolicy` and sets `policyIdentity`:

- `servedPolicy`: `policyId`, `policyFileSha256`, `declaredPolicyHash`, `observedHash`, `declaredHashOfObservedSets`, `equal`, `observedSets`, `unobservedSets`, `outOfScopeSets`, per-set response counts, `differences` (`{set, header, declared, observed}`), `nonce` (`responsesWithNonce`, `minimumChars`, `atLeast128Bits`; no nonce value is kept) and `documentCsp` (`enforced`, `reportOnly` observed).
- The observed sets are the headers from CDP `Network.responseReceived` for the document, the Worker script and the Wasm asset (`other_origin_assets` is out of scope and listed). A nonce and `{{report_uri}}` (loopback endpoint) match their placeholders; a placeholder stands for one value per header.
- `policyIdentity.status`: `passed` (`WD_POLICY_IDENTITY_MATCH`) only when every in-scope declared set was observed and equals the declared one; `blocked` (`WD_POLICY_IDENTITY_DIFFERS`, `WD_POLICY_NONCE_WEAK`) otherwise, and the CLI exits 2; `unmeasured` (`WD_POLICY_IDENTITY_UNOBSERVED`) when a declared set was never served (for example the Worker script of a refused Worker). Without `--policy-file` it stays `unmeasured` (`WD_POLICY_IDENTITY_UNMEASURED`). An unreadable or non-JSON file is `WD_POLICY_FILE` (exit 1).
- Probes: `trustedTypes` is always `{supported, required}`. When the received enforced CSP requires Trusted Types the probe also tries a plain-URL Worker and, if `trusted-types` allows a name, a page-created policy: `checks.trustedTypes` is `WD_TT_POLICY_WORKER_EXECUTED`, `WD_TT_NO_POLICY_PATH` (blocked), `WD_TT_NOT_ENFORCED` (missing) or `WD_TT_UNSUPPORTED` (unmeasured); the Worker check reports `WD_WORKER_TRUSTED_TYPES` when the sink refused it. Report-Only violations stay `disposition: report` and never block.
- Fixture modes `nonce-strict-dynamic`, `trusted-types-required`, `trusted-types-policy`, `report-only-endpoint` (the last serves a real `/csp-report` endpoint; the fixture counts deliveries). `declaredPolicy()` returns the fixture's declared header sets.
- The helpers in `doctor.mjs` duplicate `web-policy.mjs` because the Rust launcher embeds only `doctor.mjs` and `doctor-browser.mjs`; `doctor-test/served-policy.test.mjs` pins them to `web-policy.mjs` over every committed fixture.

Other engines stay `unmeasured` for the doctor (it is a Chromium CDP tool).

## Unmeasured, still listed in `index.json`

`production-cdn-and-cloudflare-headers`, `safari-macos`, `safari-ios-and-other-ios-browsers`, `chrome-android`, `windows-hosts`,
`macos-hosts-chrome-firefox-edge`, `older-and-beta-channels`, `https-secure-context-origins`, `service-worker-controlled-pages`,
`differing-wasm-dist-features`, `third-party-embedding-adversary`, `playwright-webkit-2370` (cannot launch), and, replacing the earlier coarse gates:
`reporting-endpoints-https-and-production-collector` (HTTPS/cross-origin/production collector; report-to under Report-Only, COEP or a service worker),
`trusted-types-default-policy-and-other-sinks` (only the Worker constructor URL sink was measured; no default policy, `eval`/`innerHTML`/script-text
sinks, `trusted-types-eval`, Worker-realm Trusted Types or third-party Trusted Types library), `csp-hash-source-and-unsafe-hashes-variants`
(hash sources are linted, not served; no `unsafe-hashes` variant). The removed gates `csp-reporting-endpoints`, `trusted-types` and
`csp-nonce-hash-unsafe-hashes-variants` are measured only to the extent above.

## Rerun

```sh
node khan/web/qualification/build-dists.mjs --khan <khan binary copy> --out /tmp/dists
node khan/web/qualification/run-policy.mjs --dists /tmp/dists --out khan/evidence/web/policy   # all 52 variants, every engine
node khan/web/qualification/run-policy.mjs --dists /tmp/dists --out /tmp/out --only system-chrome --variants csp-nonce-strict-dynamic,tt-policy-khan-worker
node --test --test-isolation=none khan/web/test/web-policy.test.mjs
KHAN_DOCTOR_BROWSER=/usr/bin/google-chrome node --test --test-isolation=none khan/web/doctor-test/served-policy.test.mjs khan/web/doctor-test/policy.test.mjs khan/web/test/doctor.test.mjs
```
