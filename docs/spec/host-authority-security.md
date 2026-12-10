---
normative: true
language_profile: legacy
date: 2026-11-14
---

# Host-authority security: trusted wrappers, host interference and plugin isolation (P009-T05, K021-AC03/AC04)

This document states what the `khan-web-host-v1` host-authority world and the separate component adapter route
([host authorities](host-authorities.md)) do and do not defend against. It is local and experimental. Nothing here is
a security qualification; every browser measurement is a loopback-HTTP observation on one Linux host
(`khan/evidence/web/host-world/`, `qualification: "not-qualified"`).

## What is trusted

An import allowlist constrains a Khan instance through its link set. It does not constrain the realm that creates the
instance. The following code is the **trusted wrapper**; a defect or a hostile replacement in any of it voids every
guarantee below:

| Trusted piece | Role |
| --- | --- |
| `host-authorities.mjs` | validates the manifest and the module's real imports, builds the import object from granted authorities only, drives `khan_step` |
| `host-bridge.mjs` (`createBridge`, `createPluginChannel`, `runInHostWorker`) | the only path by which an untrusted realm's effects reach the main realm: declared DOM slots as `textContent`, bounded console |
| `host-worker.mjs` | fixed Worker entry; forwards effects as messages and holds adapter data only if the main realm granted it |
| `component-adapter.mjs` and the pinned jco glue | refuse components outside a pinned world; pass only the declared imports; compile the verified core bytes |
| the host page and its hooks (`console`, `dom`, `fetch`, `now`, `random`) | run with the page's full ambient authority; a hook that does more than its name is a host defect |
| the deployed headers (`host-authority-world.policy.json`) | the browser, not Khan code, enforces origin, CORS, CSP, Permissions-Policy, sandbox and `frame-ancestors` |

The browser's own GPU/CORS/CSP validation is trusted as the final authority; no import is allowed to bypass it.

## Host interference

The host is not an adversary model here, and the instance cannot defend against it. A host can read and write the
instance's memory, replace or wrap any import, stall `khan_step`, terminate the Worker, feed adapter or timer data of its
choosing, or call exports with hostile arguments. The wrappers bound what the host *hands* the instance (three coarse
adapter fields, a timer coarsened to at least 100 ms, per-instance storage, an exact-origin fetch allowlist); they do not
make a malicious host harmless. A browser extension, a compromised page script or a service worker that controls the
page is host interference. So is a same-origin script that patches `WebAssembly`, `fetch`, `Worker`,
`postMessage`, the loaded module objects or the `import()` of the glue before the wrapper runs.

## Same-origin script limits

A same-origin, equally privileged script is not isolated from the host by naming or by `Object.freeze`. The policy does
not claim to isolate it, and the control frame measures this: a same-origin, unsandboxed document reaches
`parent.document`, writes into it, reads `localStorage` and `document.cookie`, and fetches a same-origin secret with the
page's cookie. `script-src 'self'` limits where scripts load from; it does not stop a script that is already loaded from
that origin. An untrusted plugin therefore runs

1. as a separate Khan **instance** with the restricted import set (the module cannot name an ambient API), and
2. when it is JavaScript, in a **realm the browser isolates**: a frame whose document is served with CSP
   `sandbox allow-scripts` (opaque origin, no `allow-same-origin`, no popups, forms or top navigation), `connect-src
   'none'`, `form-action 'none'` and `frame-ancestors 'self'`, talking to the host only through `postMessage`.
   The host accepts those messages only when `event.source === frame.contentWindow` (an opaque origin cannot be
   checked through `event.origin`) and re-validates each against the manifest (`createPluginChannel`).

A dedicated Worker is not such a realm: it keeps the ambient network, storage and IndexedDB authority of its origin. Its
only limits are the response CSP served with **its own script** (`connect-src 'self'`, no eval) and the approved import
set inside it. A Worker takes its CSP from the response of its script, not from the document that created it, so hostile
page code can start a Worker from any same-origin script URL: every same-origin script response (Worker entry points and
static assets alike) therefore carries the same CSP, and the variant `mutant-assets-without-csp` shows the bypass when it
does not. A Worker may start further same-origin Workers; each carries the same CSP, so nothing is gained. Placing a
module in a Worker restricts nothing by itself.

Running untrusted JavaScript or compiler plugins in the host origin, hosting a plugin on a separate origin (the stronger
recommended deployment), and sandboxed macro support remain separate threat-model decisions (ADR-K017) that this
experiment does not settle.

## Deployment policy file (K021-AC03)

`khan/web/host-authority-world.policy.json` (`khan-host-authority-policy`, canonical one-space JSON) holds seven header
sets: `document`, `plugin`, `worker`, `assets`, `data`, `granted_origin`, `nocors_origin`. Three placeholders
(`{{origin.main}}`, `{{origin.cors}}`, `{{origin.nocors}}`) are replaced by the serving origins; the file with its
placeholders is what ships, and its SHA-256 identifies it. It states:

- **CSP** (document): `default-src 'none'`; `script-src 'self' 'wasm-unsafe-eval'` (no `unsafe-eval`, no inline);
  `worker-src 'self'`; `connect-src 'self'` plus exactly the two granted fetch origins; `frame-src 'self'`;
  `object-src 'none'`; `base-uri 'none'`; `form-action 'none'`; `frame-ancestors 'none'`.
- **CSP** (plugin frame): `sandbox allow-scripts` first, then `connect-src 'none'`, `worker-src 'none'`,
  `form-action 'none'`, `frame-ancestors 'self'`.
- **CSP** (Worker script responses and static assets): `default-src 'none'`, `script-src 'self' 'wasm-unsafe-eval'`,
  `connect-src 'self'`, `object-src 'none'`, `base-uri 'none'`; no eval. There is deliberately no `worker-src 'none'`
  here: Firefox, GNOME Web (WebKitGTK) and the Playwright Firefox apply a Worker response's `worker-src`/`child-src` to the
  loading of that Worker's own module graph and fail to start it (measured with a minimal page), while Chromium and Edge do
  not.
- **CORS**: the granted origin answers with `Access-Control-Allow-Origin: <host origin>` (never `*` or `null`) and
  `Vary: Origin`; the second granted origin sends none, so CSP allows it and CORS refuses the read; documents send no
  CORS header.
- **Permissions-Policy** (document and plugin): twenty features denied with an empty allowlist
  (`camera`, `microphone`, `geolocation`, `payment`, `usb`, `serial`, `hid`, `bluetooth`, `display-capture`,
  `clipboard-read`, `clipboard-write`, `midi`, `accelerometer`, `gyroscope`, `magnetometer`, `screen-wake-lock`,
  `idle-detection`, `publickey-credentials-get`, `sync-xhr`, `xr-spatial-tracking`).
- `data` (JSON responses: manifests, descriptors, the opcode table): `Access-Control-Allow-Origin: *` only. It has neither CSP
  (a JSON response cannot be a script entry point) nor `nosniff`, because a Worker whose JSON module import is served with
  `X-Content-Type-Options: nosniff` stalls in Firefox 159/160 and fails to load in GNOME Web 50.6 (measured with a minimal
  page; Chromium and Edge are unaffected). Every other set carries `nosniff`.
- `frame-ancestors`, `COOP: same-origin`, `CORP`, `Referrer-Policy: no-referrer`.

`host-policy.mjs` lints the file (`lintHostPolicy`) and defines nine weakened variants. `qualification/run-host-policy.mjs`
builds a release package per run (component samples, host fixtures, a byte copy of the policy file under
`policy/` with a `SHA256SUMS` entry), renders **every response header from the packaged copy**, and refuses to run
unless the packaged bytes equal the shipped file. The receipt records the shipped hash, the packaged hash and the
`SHA256SUMS` line; `test/host-policy.test.mjs` fails when any recorded hash differs from the file in the repository.
A result that came from a different policy is a failure by construction: the weakened variants are served on purpose and
each must be *detected*, i.e. the probe that the shipped policy blocks must flip to a breach. A variant whose probe does
not flip is reported `mutant-undetected`; an engine that cannot show the difference (no Permissions-Policy API) is
reported `mutant-unobservable`, never `detected`.

## Adversarial plugin and embedding tests (K021-AC04)

Per policy variant the host document runs, in the real browser, and records every outcome:

- **Hostile page code** in the host realm: `new Function` (refused), direct `fetch` of the never-granted origin (refused
  by `connect-src`, with a `securitypolicyviolation` event), `WebAssembly.compile` (allowed under `'wasm-unsafe-eval'`).
- **Hostile Khan modules** (`ambient`, `forbidden-device`, WASI, an ungranted fetch import) refused before any Worker or
  instance exists: `H001`, `H001`, `C002`, `H002`.
- **A hostile Worker** (`host-policy-worker.mjs`): same-origin `fetch` with credentials reaches the server (the documented
  ambient authority); the never-granted origin, the granted origins and `eval` are refused by its response CSP; a nested
  Worker starts (same CSP). The same script served as a static asset (`pkg/asset-worker.mjs`) must be refused the same way.
- **A sandboxed plugin frame** attempting: `parent.document`, `top.location`, writing into the parent, `localStorage`,
  `document.cookie`, IndexedDB, a credentialed fetch of the host's secret, fetches of the never-granted and granted
  origins, `window.open`, top navigation, a form post, a Worker, `eval`, a service-worker registration, and hostile bridge
  messages: an undeclared DOM slot, an oversized write, an unknown command (`grant`) and a forged `result`.
- **A same-origin control frame** with the same attacks, which documents the limit above.
- **Embedding by an other-origin parent**: the host document and the plugin document each framed by a page on the
  never-granted origin; `frame-ancestors` must block both.
- The never-granted origin counts every request it receives; the host server counts credentialed requests to the secret
  endpoint by origin of the attack. Both counters are part of the expectation.

Findings that shaped the design, recorded because they are not obvious:

- A DOM `Worker` constructor can return without throwing while the browser refuses the script later, so the probes wait for
  the Worker `error` event instead of treating a successful constructor as success.
- The Khan loader module graph cannot load inside the sandboxed plugin: its JSON module import is governed by
  `connect-src`, which the plugin policy sets to `'none'`. Hostile modules are therefore validated by the trusted host realm
  (`runInHostWorker` refuses before creating a Worker), not by the plugin itself.
- `Permissions-Policy` is observable only through the document policy API in engines that expose it; headless engines never
  prompt, so a denied `getCurrentPosition` is recorded as detail and is not a discriminator.

## Component adapter route limits

The component route (`component-adapter.mjs`) checks names, digests and the pinned adapter route, then lets the pinned jco
glue and the engine type-check the interface; there is no pure-JavaScript component type validator. The glue JavaScript is
imported by URL after its bytes were verified, so the digest of the release package, the CSP `script-src 'self'` and the
`nosniff` header are what bind that import to the verified file. The glue contains a dormant `fetch` helper
that `instantiate()` never reaches (jco 1.43.0 no longer emits the `node:fs/promises` loader of earlier versions); the adapter passes `getCoreModule` from the verified bytes
and no import object other than the declared interfaces.
