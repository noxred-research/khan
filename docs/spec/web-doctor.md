# Local browser deployment diagnostics

`khan web doctor` executes real document and module-Worker WebAssembly probes in an installed Chromium browser. It reports the browser's actual `crossOriginIsolated` value, effective response headers, runtime CSP violations, CORS results, and optional embedded-frame results. Header presence alone never establishes isolation.

This is a local diagnostic tool, not browser/profile qualification or approval to change a deployment policy. It requires Node 24+ and an explicitly selected absolute Chromium executable. It installs nothing. Missing executables fail; they do not produce a passing or skipped browser result.

## Safety boundary

Use only explicitly approved, trusted **synthetic loopback fixtures**. Every target must use credential-free HTTP on literal `127.0.0.1` or `[::1]`. `--allow-loopback` is mandatory. Hostnames, HTTPS, non-loopback addresses, credentials, and fragments are rejected. Worker and Wasm probes must share the target document origin; `--cors-url` must use a different loopback origin.

The launcher creates a unique temporary user-data directory and an incognito session. It never attaches to an installed signed-in browser profile or an existing DevTools session. It does not register a service worker, invoke the Cache API, read application storage, collect GPU/adapter fingerprints, or change a server policy. Probe fetches omit credentials, disable HTTP caching, reject redirects, and have a three-second deadline. Documents and out-of-process frames use CDP Fetch interception. Dedicated Worker targets expose Network observation, not the Fetch interception domain; an owned, ephemeral HTTP proxy rejects every non-exempt request and CONNECT/upgrade tunnel across realms. Explicit proxy bypass rules remove Chromium's implicit loopback exemptions, then permit only literal `127.0.0.1` and `[::1]`. No assumed closed port is used as a security boundary. This is not a sandbox for hostile websites: trusted fixture scripts can still contact approved local services, and browser processes retain their normal local OS authority.

Do not point this tool at private-review/Access-protected applications or confidential compiler/source assets. No offline cache or service-worker registration is authorized by this diagnostic. A local port does not by itself establish that an application is synthetic or safe.

## CLI

```text
khan web doctor --allow-loopback \
  --url http://127.0.0.1:8123/ \
  --browser /usr/bin/google-chrome \
  [--wasm-url http://127.0.0.1:8123/doctor-probe.wasm] \
  [--worker-url http://127.0.0.1:8123/doctor-worker.mjs] \
  [--cors-url http://127.0.0.1:SECOND_PORT/] \
  [--embed-url http://127.0.0.1:8123/embed] \
  [--policy-file khan/web/qualification/policies/<id>.policy.json] \
  [--no-sandbox]
```

The default probe URLs resolve `doctor-probe.wasm` and `doctor-worker.mjs` relative to `--url`. The Wasm module must export `answer()` returning `42`. The module Worker implements the protocol in `khan/web/doctor-worker.mjs`: receive `{nonce: 'khan-doctor-v1', wasmUrl}`, instantiate the same Wasm using streaming compilation, and reply `{nonce, answer: 42}`. Both realms execute actual Wasm; no byte-buffer fallback hides incorrect MIME or a compilation denial.

`--embed-url` identifies an existing embedding fixture containing an iframe whose URL exactly matches `--url`. The tool never injects an iframe, changes its sandbox/permissions, rewrites a CSP, or adds COOP/COEP headers. It probes the frame's actual main-world execution context, including out-of-process frames when exposed through DevTools. Supply a second loopback origin with `--cors-url` to measure a credential-free cross-origin fetch. An omitted CORS or embedding target stays unmeasured.

`--no-sandbox` is an explicit opt-in for a separately controlled environment that cannot start Chromium's OS sandbox. It is never added automatically. It weakens browser process isolation; do not use it with untrusted content. All runs are reported `experimental`, never `qualified`, and list the exact executable arguments the launcher supplied, including this flag when present. No web-security/isolation override is accepted.

The JSON `browser` object records `Browser.getVersion` build, revision, protocol version, and JavaScript engine version. The flags come from the launcher, not user-supplied assertions about isolation or an installed profile. The report's temporary profile path identifies that run; the directory is removed during cleanup.

## Result semantics

- `passed`: the named check succeeded. This does not qualify a browser profile or runtime scheduler.
- `measured`: the document/frame probe ran and contains individual check outcomes.
- `blocked`: a requested operation failed or policy denied it. Read its reason code and observed policy evidence.
- `missing`: a prerequisite/header or requested matching frame was absent. Non-isolated operation can remain usable through declared message-passing fallbacks.
- `unmeasured`: the tool did not obtain the measurement. It is not an implied success or absence of a restriction.

The standalone JavaScript launcher exits `0` when the selected probes complete without blocked operations, `2` for a measured diagnostic failure, and `1` for argument/launcher failures. The Rust CLI preserves a nonzero result for any failed child, using its normal CLI error boundary. Missing COOP/COEP and an observed `crossOriginIsolated: false` do not alone fail a message-passing-capable deployment. Omitted optional measurements do not fail the command.

Reports include `accounting`: `executed` counts passed, blocked, missing and measured observations; `skipped` counts `unmeasured`; `vacuous` is true if no direct context executed; `skippedChecks` lists each skipped check. Unknown statuses fail with `WD_ACCOUNTING`. The standalone launcher exits `2` when vacuous. `WD_POLICY_IDENTITY_UNMEASURED` is always counted as skipped.

Stable reason codes include:

| Code | Meaning and next action |
|---|---|
| `WD_TARGET_DENIED`, `WD_ARGUMENT` | Fix opt-in, URL scope, executable path or option syntax. |
| `WD_NODE_MISSING`, `WD_NODE_VERSION`, `WD_BROWSER_MISSING`, `WD_BROWSER_START`, `WD_BROWSER_CONNECT` | Select installed tools and inspect browser/sandbox prerequisites. Nothing is installed automatically. |
| `WD_ISOLATED`, `WD_NOT_ISOLATED` | Actual browser isolation value. Inspect COOP/COEP, frame policy, and declared scheduler fallback; never infer isolation from flags. |
| `WD_COOP_HEADER`, `WD_COEP_HEADER` | Observed document headers, independently of actual browser isolation. |
| `WD_WASM_MIME` | Serve the probe as `application/wasm`; no MIME fallback is attempted. |
| `WD_WASM_MIME_PARAMETERS` | Wasm `Content-Type` carries parameters. Chrome rejects it at streaming compile. Serve exactly `application/wasm`. |
| `WD_WASM_FETCH`, `WD_WASM_FAILED`, `WD_WASM_CSP_OR_COMPILE`, `WD_WASM_CSP` | Inspect network, response bytes, effective compute-realm CSP and `'wasm-unsafe-eval'`. Do not add `'unsafe-eval'`. |
| `WD_WORKER_EXECUTED`, `WD_WASM_EXECUTED` | Real Worker/document Wasm returned `42`. |
| `WD_WORKER_DENIED`, `WD_WORKER_LOAD`, `WD_WORKER_CSP`, `WD_WORKER_TIMEOUT` | Inspect Worker MIME, `worker-src`, network and frame sandbox. Only use a scheduler fallback declared equivalent for the task API. |
| `WD_WORKER_WASM` | Worker ran, but its own Wasm fetch/compilation/execution failed. Inspect its response CSP separately from the document's. |
| `WD_WORKER_FRAME_SANDBOX`, `WD_WORKER_UNMEASURED` | An observed embedding element denies a same-origin Worker prerequisite, or Worker execution could not be measured. Static sandbox evidence is reported separately from actual Worker execution. |
| `WD_CSP_BLOCKED`, `WD_CSP_NO_VIOLATION` | Enforced document violation observed, or no violation observed. No violation is not proof of a restrictive policy. |
| `WD_CORS_ALLOWED`, `WD_CORS_BLOCKED`, `WD_CORS_UNMEASURED` | Cross-origin fetch outcome, or omitted target. Inspect `connect-src`, ACAO, COEP/CORP and HTTP status. No remote policy is rewritten. |
| `WD_EMBED_BLOCKED`, `WD_EMBED_MISSING`, `WD_EMBED_CONTEXT_UNMEASURED`, `WD_EMBED_UNMEASURED`, `WD_EMBED_ISOLATION_UNMEASURED` | Frame denied, absent, not inspectable, not requested, or isolation not measured. Inspect browser policy issues and actual iframe sandbox tokens as well as headers. |
| `WD_WORKER_POLICY`, `WD_WORKER_POLICY_UNMEASURED` | Actual Worker response headers were observed, or were unavailable. Execution success does not invent header evidence. |
| `WD_POLICY_IDENTITY_UNMEASURED` | No `--policy-file` was supplied: this run observes headers but does not attest equality to a shipped policy file. Release qualification must separately record that file's SHA-256 and equality. |
| `WD_POLICY_IDENTITY_MATCH`, `WD_POLICY_IDENTITY_DIFFERS`, `WD_POLICY_NONCE_WEAK`, `WD_POLICY_IDENTITY_UNOBSERVED` | With `--policy-file`: `passed` when every in-scope declared header set (document, Worker script, Wasm asset) was received and equals the declared one; `blocked` (exit 2) when any header differs (listed in `servedPolicy.differences`) or a served nonce is under 128 bits; `unmeasured` when a declared set was never served (for example the Worker script of a refused Worker). |
| `WD_POLICY_FILE` | `--policy-file` could not be read or is not a policy fixture JSON (exit 1, before any browser starts). |
| `WD_WORKER_TRUSTED_TYPES`, `WD_TT_POLICY_WORKER_EXECUTED`, `WD_TT_NO_POLICY_PATH`, `WD_TT_NOT_ENFORCED`, `WD_TT_UNSUPPORTED` | Trusted Types probe, run only when the received enforced CSP has `require-trusted-types-for 'script'`: plain-URL Worker refused by the sink, a page-created policy allowed by `trusted-types` ran the Worker, no creatable policy name, the sink was not enforced, or the engine has no Trusted Types. `trustedTypes: {supported, required}` is always reported. |
| `WD_TIMEOUT`, `WD_CDP_TIMEOUT`, `WD_OUTPUT_LIMIT`, `WD_PROCESS`, `WD_PROCESS_START`, `WD_BROWSER_CLOSED` | A process/protocol/resource boundary stopped the measurement. Investigate rather than treating it as feature absence. |

Document CSP is exercised by actual Wasm and Worker operations. DevTools expression evaluation itself is not a test of script-tag admission; its unsafe-eval bypass is explicitly disabled. Worker CSP is independently exercised by compiling Wasm inside the module Worker. Reports preserve selected document/Worker response headers and bounded network failures, rather than assuming both realms receive the same policy.

`--policy-file <fixture.policy.json>` takes a qualification policy fixture (`khan/web/qualification/policies/`). The report then carries `servedPolicy`: `policyId`, `policyFileSha256`, `declaredPolicyHash` (the fixture's hash over its template), `observedHash` and `declaredHashOfObservedSets` (SHA-256 of the canonical JSON of the header sets the browser actually received over CDP, nonce and `{{report_uri}}` matched to their placeholders), `equal`, `observedSets`, `unobservedSets`, `outOfScopeSets`, `differences`, `nonce` (counts and minimum length only; no nonce value is kept) and `documentCsp` (`enforced` / `reportOnly` as received). `policyIdentity` is derived from it. Without the flag nothing changes. See [web-policy-variants.md](web-policy-variants.md).

Frame classification uses the browser's structured CSP/blocked-response audit issues, document response frame IDs, all attached document frame trees, and the embedding document's actual matching iframe elements. A sandboxed or rejected frame can produce an HTTP 200 response without a `Network.loadingFailed` event; that response is not proof that an executable target frame exists. An observed sandbox lacking `allow-scripts` or `allow-same-origin` denies the corresponding Worker prerequisite. If the target context cannot be probed, `crossOriginIsolated` remains `null` with an explicit unmeasured check, never an asserted `false`. `WD_EMBED_MISSING` requires observed absence of a matching iframe; an observed target response without an inspectable context remains unmeasured unless actual policy/sandbox evidence establishes a block. The browser suite separately tests an empty embedding page so a missing iframe cannot become a policy denial.

The Worker-egress fixture installs its protocol handler synchronously before performing any asynchronous network probe. Its 750 ms negative-fetch deadline leaves room inside the existing three-second Worker deadline for the real two-second-bounded Wasm fetch. No top-level `await` delays handler registration or drops an early host message, and no browser/security deadline is expanded to conceal a failure.

The Node launcher bounds the browser run to 30 seconds, protocol requests to 10 seconds, individual fetch/Worker operations to 3 seconds, browser output to 1 MiB, and each protocol message/report to 1 MiB. The Linux Rust command reuses the shared owned `ToolChild` supervisor with one 45-second deadline covering both nonblocking program-input delivery and execution. It observes exit with `waitid(WNOWAIT)`, terminates the process group while its leader PID is still reserved, then reaps the leader. It never signals an already-reaped numeric PID. The inherited per-file filesystem quota is lowered to at most 64 MiB, never raised. Other hosts fail closed. These limits are not browser memory quotas or hard real-time scheduling guarantees. Forced supervisor termination can prevent normal temporary-profile cleanup.

## Synthetic fixtures and smoke commands

Start a fixture from the repository root:

```sh
node khan/web/doctor-fixture.mjs --mode isolated --port 8123
```

The fixture prints its actual document, CORS, embedding and sandbox URLs. Its second origin uses an OS-selected port. Copy that exact `corsUrl` into `--cors-url` when testing CORS. In another terminal, run:

```sh
khan/target/debug/khan web doctor --allow-loopback \
  --url http://127.0.0.1:8123/ \
  --browser /usr/bin/google-chrome \
  --embed-url http://127.0.0.1:8123/embed
```

Stop the fixture before changing its mode. Repeat with `--mode plain` to observe non-isolated direct/embedded contexts without changing any production policy. Negative modes are `worker-denied`, `wasm-denied`, `worker-wasm-denied`, `bad-mime`, `embed-denied`, `cors-denied`, `worker-network-denied`, `coep-credentialless`, `coep-unsafe-none`, `coop-popups`, `report-only-csp`, `worker-bad-mime`, `wasm-missing`, and `wasm-mime-params`. The `worker-network-denied` mode grants its synthetic Worker CSP permission for a `127.0.0.2` trap destination; the launcher must still prevent any request reaching that trap. The browser regression calibrates the live trap with a Node request before checking that Worker execution adds zero requests. No external origin is contacted. The `/sandbox` embedding page omits `allow-same-origin`, preserving its restriction rather than granting extra authority. These modes affect only the standalone synthetic fixture server.

Parent/integration verification commands (not an assertion that they have been run):

```sh
cargo build --manifest-path khan/Cargo.toml --bin khan
cargo test --manifest-path khan/Cargo.toml --lib tool_process::tests::bounded_stdin_expires_when_real_child_never_reads
node --test khan/web/test/doctor.test.mjs
KHAN_DOCTOR_BROWSER=/usr/bin/google-chrome \
  KHAN_DOCTOR_EVIDENCE=khan/evidence/web/doctor-policy-run.json \
  node --test khan/web/doctor-test/policy.test.mjs
KHAN_DOCTOR_BROWSER=/usr/bin/google-chrome \
  node --test khan/web/doctor-test/browser.test.mjs
```

`doctor.test.mjs` contains 11 tests. `doctor-test/policy.test.mjs` requires `KHAN_DOCTOR_BROWSER`; `KHAN_DOCTOR_EVIDENCE` is optional and names the evidence JSON to write. `doctor-test/browser.test.mjs` also requires `KHAN_DOCTOR_BROWSER`.

The explicit browser suite fails if the browser environment is absent; it never silently skips a requested browser run. It covers the real Rust CLI, isolated/non-isolated direct and embedded operation, CORS, wrong MIME, denied document/Worker Wasm CSP, denied Worker creation, `frame-ancestors`, sandbox restrictions, observed browser build/flags, nonzero CLI failure, and real Worker network-denial against a calibrated synthetic loopback trap. The separate unit suite tests rejection boundaries and actual Wasm fixture execution. The Rust supervisor regression fills a real non-reading child's stdin pipe and requires a deadline failure rather than an unbounded write. Integration orchestration must print collected/run counts per target and fail on zero; the tool does not infer that collection occurred.

## Reuse and remaining qualification boundaries

`khan/web/doctor-browser.mjs` exports the dependency-free browser `probeBrowser({wasmUrl, workerUrl, corsUrl?})` path. It can be imported by a synthetic browser harness under that harness's existing policy. It validates loopback scope and returns the same runtime checks used by the CLI. `khan/web/doctor.mjs` exports `runDoctor(config)` for Node integration harnesses and supplies launcher-only browser identity. A plain page cannot know the launch flags/build; only the launcher report supplies them. The real public Rust API is `khan::web_doctor::command`, implemented in `khan/src/web_doctor.rs`; its operator-grant documentation describes process, filesystem and loopback authority. The binary calls that library implementation directly, and both JavaScript modules are embedded, so it does not rely on their runtime filesystem location. The supervisor implementation is compiled once in the library, not copied into the binary.

This work does not qualify scheduler equivalence, authority grants, untrusted same-origin JavaScript isolation, private/public deployment, shipped-policy digest equality, or an offline release. Those remain separate acceptance evidence. Same-origin scripts and host interference can affect diagnostic observations; naming a Worker does not isolate equally privileged JavaScript. No server header or third-party integration is relaxed to turn a diagnostic green.
