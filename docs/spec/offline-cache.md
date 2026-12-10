# Optional coherent offline releases

`khan/web/offline-cache.mjs`, `offline-client.mjs` and
`offline-service-worker.mjs` implement an optional public-distribution cache.
Ordinary Wasm/GPU/Worker runtime modules do not import them. Importing the cache
or client module neither downloads assets nor registers a service worker.
This implementation does not approve publication, enable remote deployment,
qualify P011-T05/K028 in full, or make confidential bytes revocable after download.

## Deployment authority and trust boundary

Offline distribution requires a separately reviewed, explicit deployment decision
for the **exact release manifest bytes**. The caller supplies its reviewed approval
record; it is not fetched or inferred from the current private website. The record
must contain exactly:

```json
{
  "schema_version": 1,
  "audience": "public",
  "offline_distribution": true,
  "access_protected": false,
  "confidential": false,
  "release_id": "release-id",
  "manifest_sha256": "64 lowercase hexadecimal characters"
}
```

The manifest digest pins every asset digest, byte size, path and media type.
Private-review, confidential, Access-protected and non-approved records fail
before registration or asset requests. There is no default approval record.
Every document/worker/module registration preflight and every cached asset response
must also assert these server deployment-policy headers:

```http
X-Khan-Distribution: public
X-Khan-Offline: approved
```

Those headers must be emitted **only by the independently reviewed public,
non-Access deployment**. Do not copy them onto the private website, an Access
origin, private-review assets, confidential build outputs or arbitrary responses.
The registration helper checks the current document, exact configured worker URL
and worker cache-module response before calling `navigator.serviceWorker.register`.
It sends no credentials,
does not follow redirects, and rejects missing public approval headers,
authentication status, opaque/redirected responses, visible authentication headers,
`cf-access-*` headers and `x-khan-access-protected` headers. Asset downloads apply
the same gate. Caller-supplied `access_protected: false` alone is insufficient.

This is deployment-policy enforcement, **not a signature system**. Hashes detect
corruption and release drift; they do not establish authenticity. The trusted
channel must deliver the reviewed approval and bootstrap code. A malicious
same-origin script or server can fabricate policy headers and approval records.
An invisible Access gateway cannot be proved absent from JavaScript; forbidden
response headers such as `Set-Cookie` are not always exposed by browsers. The
owner must ensure that the origin really is public and never Access-protected.
Credentials are omitted on preflights/downloads, so browser cookie handling is
not an authorization substitute. Service-worker script/module fetches are browser
managed; only register on the reviewed public deployment. Do not manually register
the worker on the current private project origin.

No telemetry, fingerprint collection, secret storage, hidden retries or compile
service exist in this feature. Logout/unregister cannot recall downloaded bytes.
The optional `unregister()` helper stops registration; it does not pretend to
provide secure erasure. A browser can independently evict offline content.

## Release envelope

The bounded cache envelope is separate from existing `khan.web.json` ABI manifests.
It is not a second ABI checker: package loaders must still validate their normal
compiler/ABI/feature/reflection contracts before execution. List every required
HTML/JS/Wasm/WGSL/reflection/Worker/declaration asset in the approved envelope.
Use content-hashed copies for runtime manifests when those must be fetched by the
application; the offline envelope itself lives in the complete staging marker.

The envelope has exactly `schema_version: 1`, `kind: "khan-offline-release"`,
`release_id`, `base_path`, `entrypoint` and `assets`. The deployment scope is an
explicit `basePath`, such as `/demo/`. Every release uses its own disjoint path
`/demo/releases/<release_id>/`. Release IDs and namespace names contain 1–64 ASCII
letters, digits, underscores or hyphens. `entrypoint` is an exact listed HTML path.
Every asset has exactly `path`, `sha256`, `size` and `media_type`. Paths are relative,
same-origin, at most 256 characters, and contain no empty/dot/traversal segments,
URL escapes, query, fragment, backslash or absolute URL. Filenames contain
`.<sha256-first-12>.`, matching the established web-dist content-hash convention.
Duplicate paths fail. Release IDs cannot be reused for changed manifest bytes.

Limits: 256 KiB UTF-8 envelope, 4 KiB approval, 128 assets, 32 MiB per asset,
64 MiB per release, two retained releases by default and at most four when
explicitly configured. Allowed media types are HTML, CSS, JavaScript,
`application/wasm`, JSON, octet-stream and plain text. Response MIME must match;
response bytes must have the exact declared size and full SHA-256 digest.
Stream reading rejects oversized bodies rather than unbounded `arrayBuffer()`.

## Staging, coherent fetches and rollback

Cache names include schema, origin, scope, namespace and full manifest digest.
An update downloads each asset once, verifies every byte, and writes only verified
responses. It then writes a complete marker containing the exact manifest and
approval texts. It reopens and verifies every staged asset before atomically
replacing the single active-state entry. A failed download, digest/MIME/size check,
quota denial or missing complete marker cannot publish a new active pointer.
The previous active release remains retained. The next staging operation removes
unreferenced/incomplete namespaced caches; it never clears unrelated browser caches.
One extra bounded staging release can exist during an update.

The pointer is for explicit selection, not a mutable URL alias. Applications
navigate to the returned **content-hashed release entrypoint URL**. Existing tabs
stay pinned by their release-specific document/Worker URL. A subresource request
cannot cross into another release, an unlisted file or an undeclared outside
origin/dependency. Missing or corrupted retained content fails explicitly with
HTTP 503; it never silently switches versions or falls back to network. Cached
response bytes are rehashed before each hit is returned. Requests outside the
release area remain ordinary browsing when their client is not a release client.
Navigation away from a release is ordinary browsing.

`rollback(releaseId)` requires a retained complete release, rehashes its entire
asset set, then changes the active pointer. It does not mutate existing tabs.
Eviction removes the oldest retained release after successful publication; live
window URLs pin their release. If an update would evict a live old tab, staging
fails with `OFFLINE_BUSY` and keeps the last good pointer. Close that tab before
retrying **explicitly**. The worker neither calls `skipWaiting()` nor overwrites
stale control. Worker activation/command waits have explicit 60-second deadlines;
timeout does not trigger retry. An already-running operation might finish after
its caller times out, so inspect `status()` before making another decision.

CacheStorage has no atomic compare-and-set. `stage()` therefore re-reads the
retained state immediately before the pointer save. If another instance published
or reclaimed releases while this update staged, staging fails with
`OFFLINE_CONFLICT`; nothing is published and no retry follows. Failure cleanup
keeps a staged cache whose digest is now retained by another publisher, so it
never deletes bytes an active release depends on.

Each staging fetch and body read has a 15-second abort deadline. Downloads and
complete-marker revalidation share a 45-second cumulative **prepublication
admission budget**, measured with monotonic `performance.now()` and checked
immediately before pointer publication. The core API permits explicitly shorter
`requestTimeoutMs` and `stageTimeoutMs` values, never larger limits. Fetch/body
deadline denial prevents those bytes from reaching pointer publication. Network
deadlines use `AbortController`; ignored abort signals cannot cause late verified
bytes to be published. No retry follows. Cached metadata and response bodies also
have bounded byte reads and deadlines.

These limits are not a hard 45-second whole-operation completion guarantee.
Timer delivery depends on browser event-loop scheduling. CacheStorage
`open`/`match`/`put`/`delete` operations, hashing and live-client enumeration are not
cancellable; browser storage or scheduling stalls can delay cleanup and retain
the exclusive queue. Fetch/body denial preserves the last-good pointer, then
attempts staged-cache deletion; queue release follows completed cleanup, not an
assumed browser storage deadline. Tests cover fetch/body abort with responsive
storage, not stalled CacheStorage or event-loop execution.

The single pointer `put` is deliberately not raced against a timeout: an
uncancellable late commit could otherwise publish after a reported failure.
The budget admits that commit before dispatch but cannot cancel it afterward.
Completion, post-commit eviction and status may therefore occur after the budget
or caller command deadline. A caller timeout is not proof that publication did not
occur; inspect durable `status()` once browser storage is responsive.

Stream cancellation is initiated without awaiting its completion: a cloned
response's tee branch can otherwise wait forever for an unread sibling. Cancellation
rejections are observed and retained in the original error's `cleanupErrors` array,
including later failures for direct core callers. Cache-deletion failures likewise
attach to the original diagnostic rather than masking a quota/digest/deadline error.
Worker replies include cleanup failures available when the reply is sent.

## Explicit API

```js
import {registerOfflineRelease} from './offline-client.mjs';
const offline = await registerOfflineRelease({
  manifestText, approvalText, // Exact reviewed JSON bytes, not implicit site metadata.
  basePath: '/demo/', namespace: 'application',
  workerUrl: '/demo/offline-service-worker.mjs', maxReleases: 2,
});
const selected = await offline.stage();
location.assign(selected.entrypoint);
// From a same-origin scoped control page:
await offline.stageRelease(nextManifestText, nextApprovalText);
await offline.rollback('previous-release-id');
const status = await offline.status();
```

Serve the worker and its module dependencies from the explicit deployment scope,
with public policy headers and an appropriate module MIME/CSP. Runtime dependency
URLs resolve from the manifest/release base path, not bundler adjacency. Lack of
service-worker support is `OFFLINE_UNAVAILABLE`; it does not alter ordinary runtime
initialization. This feature does not automatically wire into existing demos.

## Parent verification commands

Node tests exercise
production admission/storage/fetch code with real `Response` streams, an explicit
CacheStorage model, and real loopback HTTP; model cases are not browser evidence.
Run:

```sh
node --test khan/web/test/offline-cache.test.mjs
node khan/web/test/offline-fixture-server.mjs 8766
```

`offline-cache.test.mjs` contains 22 tests.

The fixture binds only `127.0.0.1`. It synthesizes public HTML, JS and a tiny Wasm
module returning 42. It never reads compiler/source outputs. It serves only the
three production offline infrastructure modules plus explicit synthetic fixture
routes; those infrastructure modules are not placed in the offline asset cache.
All responses use `Cache-Control: no-store`. No current project release assets,
remote deployment, global settings or publication are involved.

### Actual Chrome browser test

```sh
KHAN_OFFLINE_BROWSER=/usr/bin/google-chrome xvfb-run -a node --test --test-isolation=none khan/web/test/offline-browser.test.mjs
```

A missing browser or display is a failure, never a skipped pass. Recorded
evidence lives in `khan/evidence/web/offline-browser/offline-browser-evidence.json`;
the related web-doctor policy run is `khan/evidence/web/doctor-policy-run.json`.
Actual worker update/stale-control and broader cross-browser/quota behavior remain
separate qualification evidence. Real quota denial, concurrent real tabs, eviction and
corruption were driven in [web-lifecycle-qualification.md](web-lifecycle-qualification.md).

Writers (`stage` and `rollback`) hold an exclusive Web Lock named by the deployment prefix
when `navigator.locks` exists, so the worker and every in-page instance of one origin are
serialized; without it only the pre-write state re-read protects against a concurrent
publisher. Staging a retained release whose cached bytes were evicted or damaged repairs it
by fetching and verifying every asset again.

Do not run this fixture on an Access-protected or confidential application origin.
Never claim network-disabled browser success until actually observed.
