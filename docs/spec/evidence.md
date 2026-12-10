# Local evidence integrity, version 1

This experimental implementation contributes software gates to K029-AC05,
K029-AC06, K029-AC07 and P013. An admitted run is a **local evidence contribution**.
It never qualifies an acceptance criterion, task, browser, hardware profile or
release. Publication remains disabled.

## Registry and repository boundary

`evidence/registry.json` is a partial curated method registry. It preserves all
144 acceptance criterion IDs and the canonical count of 96 plan tasks. Each
registered `KSEC-<family>-nnn` or `KPERF-nnn` has one primary criterion, a source
selector, production entry point, oracle class, environment class and evidence
class. Reverse links are checked. Unmapped criteria remain `unimplemented`;
registered methods imply only `partial` coverage, never execution or acceptance.

The registry pins `evidence/criteria-v1.json` by SHA-256. That versioned contract
contains the canonical criterion definitions and individual definition digests.
All compiler source paths are relative to this repository. Standalone validation
needs no design checkout. With a checkout of the private design repository, `--design-root` also
checks the snapshot against the live canonical ADRs. Contract changes require a
reviewed new projection and digest; validation never rewrites the snapshot.
The registry also freezes the collector's complete source inventory, including
Rust sources, tests, embedded Khan examples, registered method sources and the
Python tools. Missing or newly added paths require review of that inventory.

Reviewed pin refresh (criterion snapshot digest and source inventory) is
reproducible with `tools/refresh_evidence_pins.py`. It never marks anything
verified or qualified. After an ADR criterion revision, refresh the named
criterion from the live ADRs; after any source-closure change, rerun without
`--criterion`, then validate:

```sh
python3 tools/refresh_evidence_pins.py --design-root <design-checkout>/docs/Khan_Plans_and_ADRs --criterion K032-AC07
python3 tools/refresh_evidence_pins.py
python3 tools/evidence.py --design-root <design-checkout>/docs/Khan_Plans_and_ADRs validate-registry
```

Test identity is the digest of its fixed metadata. `validate-registry --previous`
compares against an explicitly supplied previous registry: an existing ID cannot
be reused, removed IDs require tombstones, and tombstones cannot disappear.
Checking one registry cannot establish its historical immutability; retaining
and supplying the prior trusted version is required.

Current mappings include compiler diagnostics and ownership rejection, the
production Wasm loader's malformed-artifact rejection test, this admission
checker, fake-adapter lifetime tests, a CPU kernel oracle and the host process
benchmark. `compiler-frontdoor` preserves its two exact Rust integration tests
calling production `khan::compile`. `wasm-loader-rejection` adds executable
collection of the existing, unchanged `KSEC-wasm-001` method: an actual compiler
resource package cannot be relabeled to expose an owner handle. The nine existing
test identities remain unchanged. Neither suite silently executes other mapped
methods or qualifies their criteria.

## Run and admission contracts

`tools/evidence.py` uses the existing bounded POSIX process runner. Every process
has a 60-second timeout and a combined 4 MiB output limit; exhaustion rejects
evidence. JSON documents and individual retained blobs are bounded to 4 MiB.
Duplicate JSON keys, excessive nesting, unsafe blob paths, symlinked blobs,
incorrect digests and sizes, malformed structures and nested boolean `verified`
fields are rejected. Inputs are opened nonblocking with no-follow semantics and
must be regular files; FIFOs and devices cannot turn a byte cap into an indefinite
read. Admission reads records; it never executes record-supplied
commands.

A version-1 `khan-evidence-run` has a pinned registry, exact suite membership,
source inputs, environment and tool identities, per-test raw discovery/execution
output, exact commands, counts, canaries, and an empty `claims` array. Raw bytes
are retained under `sha256/<digest>`. Large executable identities are streamed
SHA-256/size manifests rather than copies of executables. Source, Rust tool
versions and executable identities are checked again after execution; drift
rejects the run. Selected test binary digests are also retained and rechecked.
Admission requires the exact inventory and ordered Cargo arguments, including
the pinned executable, selected test target, absolute manifest and discovery or
execution role. The source root and working directory are explicit; each
normal manifest belongs to that source root, and the canary names its distinct
temporary copy. This initial runner refuses Rust compiler/wrapper/flag overrides
and Cargo configuration or unreviewed Rust toolchain files in its effective
lookup locations. Exactly the core root `rust-toolchain.toml` is allowed under an
independently pinned digest/version contract with the reviewed minimal TOML
shape. Parent or alternate toolchain files, symlinks, wrong bytes/versions and
compiler/wrapper/flag overrides still fail. The source inventory includes this
contract and every compiled example input. Observed Cargo and Rust executables
must match the approved version; restrictions and identities are checked before
and after collection.

The Node suite requires Node 24 or newer. Its fixed commands use the TAP reporter,
single test concurrency, an escaped and anchored nonempty name pattern, and an
absolute registered test module. Node does not provide a nonexecuting `--list`
adapter here: the existing record field `discovery` retains an **executing
selection probe**, identified by the pinned suite's `discovery_role`. A second
independent process executes that exact named test again. Both processes must
report one passing named test and internally consistent TAP summaries. Raw first
and second results are retained separately. Admission's six contribution counts
use only the second execution; `selection_probe_counts` reports the redundant
first execution separately.

Before either process runs, collection pins the complete source inventory,
including the registered test's embedded fixture source, production generator
sources and imported loader modules. It also pins the actual Node, Khan compiler,
Clang and Clang-selected Wasm linker executable identities and version outputs.
Each Node tool identity retains both its canonical executable `path` and its
absolute `invocation_path`; commands and version probes preserve the latter.
This matters for multi-call tools: invoking the canonical `lld` file is not
equivalent to invoking its `wasm-ld` alias. Both invocation and resolved binary
identity are rechecked.
The compiler must be the source root's `target/debug/khan`, not a caller-selected
replacement. The collector rechecks source bytes, binaries, versions and tool
resolution after execution. Node module/preload options, loader search paths and
compiler override variables are rejected. Commands supplied in records are only
compared against this fixed contract; admission never executes them.

The unchanged rejection test creates and deletes its compiled Wasm fixture.
Generated module bytes therefore are not retained by this adapter. The bound
embedded source, generator, loader modules and observed tool identities support
only this bounded execution witness, not a hermetic build or transitive dependency
proof. A bounded Clang `-###` dry-run uses the production fixture's Wasm target
and legacy link options to identify its effective `wasm-ld` command before and
after execution. Each probe resolves the returned path afresh, including symlinks
and relative PATH lookup. Missing, ambiguous or alternate linker commands reject.
Clang default configurations may affect that observed command; this adapter does
not assert that every configuration or dynamically loaded compiler component was
independently measured.

The six counts are `discovered`, `executed`, `passed`, `failed`, `skipped` and
`vacuous`. Admission derives them from the fixed member list and Rust or Node
framework output, not a supplied success flag. Rust must discover one named test;
Node's selection probe must execute one named test. Final execution must run that
same test. A bare `PASS`, wrong name, empty selection, duplicate result, inconsistent
framework counts or skipped selected test is insufficient. For admitted records:

- `discovered = executed + skipped`;
- `executed = passed + failed + vacuous`;
- `executed > 0`, and required skipped, failed and vacuous counts are zero.

Any missing, failed, skipped, vacuous, timed-out or undiscovered required test
rejects admission with `profile_state: unsupported`. Raw failure observations
are retained by the collector rather than dropped or rebaselined. The Rust
adapter cannot automatically detect every vacuous assertion: `manual-partial-review`
is explicit, and no claim of comprehensive nonvacuity is made. `lint_text` catches
only several obvious literal tautologies; its negative result is not proof that
a method has an independent oracle or reaches production code.

Environment classes are exactly `fake-adapter`, `sw-adapter`, `native-wgpu`,
`real-browser-hw`, `real-browser-sw`, and `host-native`. Evidence classes are
`E-exec`, `E-model`, `E-static` and `E-asserted`. Current runners accept only
their registered `host-native` / `E-exec` suites. Node execution does not imply a
browser or physical adapter. The fake-adapter and CPU GPU oracle
methods remain `E-model` in the registry; neither establishes execution on a
physical GPU. Relabelling a host run as browser hardware, or asking it to satisfy
`--required-environment real-browser-hw`, fails.

Successful admission returns `accepted-local-evidence`, `criterion_state:
not-qualified`, and `profile_state: experimental`. A requested criterion must
actually link a test executed by the selected suite; even then it remains
not-qualified. `registry_unmapped_criteria` lists criteria without a registered
method; `run_uncovered_criteria` also includes mapped criteria with no passing
execution in this run. `contributing_criteria` contains only criteria linked to
actually passed result IDs and never means those criteria are complete.
The Python-only `require_canaries=False` mode validates control
records for mutation testing and returns `validated-control-record`; the CLI has
no option to bypass production canaries or input pins.

## Canary controls

Seed 29 fixes the ordering of seven record mutations: count inflation, a boolean
`verified` literal, environment substitution, missing execution, an empty frozen
denominator, model substitution and a theorem without a checker. The unchanged
control record must validate before mutations run. The production admission
function must reject every mutation; admission recomputes the results.

The compiler canary copies source into a temporary directory and changes the
public `compile` entry point to compile an empty program regardless of its input.
It then runs the unchanged registered frontend rejection test. A real Rust
assertion failure kills this mutant. A compilation failure, missing test,
timeout or successful mutated test does not count as a killed canary. Original
and mutated source bytes, command and raw result are retained. The source
workspace is not edited. This is one bounded fault-injection test, not a claim
that every possible compiler defect has been covered.

The Node canary copies pinned web source bytes into a private temporary tree and
copies the same measured compiler executable into its expected relative path.
It bypasses the production loader's `validateDeclarations` call and runs the
unchanged registered rejection test against that actual mutated loader. Admission
requires the named Node test to fail with `ERR_ASSERTION`, `testCodeFailure`, and
`Missing expected rejection.` A build/setup error, missing compiler, malformed
module, timeout, skipped test or generic failure cannot kill this mutant.
Original and mutated loader bytes, exact command, copied source root and raw
runtime assertion result are retained. The original workspace remains unchanged.
This is one concrete loader-bypass canary, not exhaustive loader security coverage.

## Claims and trust limits

Run statements use claim class `tested` and security statement class
`executed-negative-test`. No argument-review or external theorem-checker adapter
is implemented. Therefore **all submitted argument, proof and security claims
are rejected**, including plausibly worded claims with attached digests. A
future proof adapter must pin the external checker executable/version, exact
inputs, assumptions, premise evidence digests, raw result and successful exit;
otherwise the artifact is an unendorsed argument and cannot close a criterion.
A text regex is not used to certify confidentiality, constant-time execution,
zeroization or hardware identity.

SHA-256 bindings detect changed bytes relative to supplied trusted roots. They
are not signatures, runner authentication, a hermetic build proof, or proof that
an operator did not fabricate a log. The operator, host, compiler toolchain and
registry remain trusted. Release signing and owner approvals belong to the
separate infrastructure contracts. No admission result edits a task ledger or
sets a boolean verification flag.

## Browser evidence matrix

The receipts under `evidence/web/<family>/` are runner-authored observations of the safe CPU corpus, host authorities, web-dist
loading, bundler relocation, offline update, package policy, declared budgets and WGSL targets. `tools/browser_matrix.py`
imports them without rewriting any receipt. The frozen, reviewed `evidence/web/registry/contract-v1.json` names, per family, the
receipt kind, the exact row denominator, the observation each passing row must record, the artifact digests that receipt and
index must agree on (and, where a file ships, the current bytes of the corpus, budget file and policy files), the immutable
test IDs mapped to `Kxxx-ACxx`, and the requalification triggers with a role-level owner. The generated, deterministic
`evidence/web/registry/matrix-v1.json` records for each receipt its file SHA-256, exact engine build, per-pass launch flags,
host, artifacts, adapter identity and discovered/executed/passed/failed/skipped/vacuous counts **re-derived from itemized
rows**, not copied from a supplied count.

Receipt states are `admitted-local-observation`, `partial-observation` (rows unmeasured on that engine),
`observed-failures` (retained, never rebaselined) and `unsupported` (an engine that did not launch, or exposes no
`navigator.gpu`). Only WebGPU receipts receive a hardware or software class, derived from the reported adapter; every
CPU/Wasm/package family is `real-browser-sw` (no hardware GPU claim) and can never satisfy a criterion naming
`real-browser-hw`. No profile is `qualified`. Safari, iOS, Android, Windows, macOS and older or beta channels are explicit
unmeasured gates, and the compiler builds that produced the families are listed; none resolves to a retained binary.

`registry.json` pins the contract and matrix (`browser_matrix`). `validate-registry` refuses a stale matrix (naming the
requalification triggers `compiler`, `abi-package`, `corpus-or-policy`, `toolchain-pins`, `browser-build`, `browser-major`,
`device-profile`, `launch-flags` or `profile-set`), a changed contract or matrix, a missing or unindexed receipt, a budget or
policy file changed after its results, a hardware/software relabel, vacuous, skipped or empty rows, forged counts and any
surviving canary. A seeded kill matrix feeds each family's mutants through `import_browser_receipt`. The historical
`environments-v1.json` keeps its Chrome 155 observations and points at the matrix.

## Adversarial families

`tools/adversarial.py` runs registered hostile-input families against shipped entry points in `web/` and `vm/`: shader
exfiltration and handle/role checks, a `createBuffer` hook that widens usage to `COPY_SRC`, consumed or expired adapters,
forged-environment downgrade (GPU device grants and Wasm feature selection), continuation-frame replay, lane ownership
(data-chosen writer offsets, partition collision, under- and mis-shaped dispatch), a known-answer harness for any future
cryptographic kernel, and seeded fuzzing of the web manifest, authority manifest, host package, import reader and feature
inspector. GPU families execute the production `GpuRuntime` against the instrumented fake adapter, so they are `fake-adapter`
/ `E-model` and say nothing about a physical device; the shader-exfiltration test documents the non-claim that a kernel
granted a buffer can copy it out.

Every registered test must be killed by at least one registered byte-exact mutation of production source (the canary). The
runner copies the tree to a temporary directory, applies the mutation, runs the same exact test and requires an assertion
failure (`ERR_ASSERTION`/`testCodeFailure`, or a panic on an expectation inside the registered test file); a setup, import
or compile failure does not kill a canary. `evidence/web/registry/adversarial-runs-v1.json` retains the raw output.
Admission re-derives every count and verdict from that raw text and the current source bytes and refuses a zero, skipped,
vacuous, failing, stale, miscounted or canary-less required execution, or a surviving canary. The unit tests also weaken
the harness to show a canary can survive.

The fuzzing harness (`web/test/fuzz-validators.mjs`) is seeded (mulberry32), deterministic, wall-clock bounded and
retains a minimized corpus (`web/test/fixtures/fuzz/corpus-v1.json`). A defect is a thrown `TypeError`/`RangeError`/
non-`Error`, or a call slower than 500 ms. Open defects are registered in the corpus with their reproducers; any
unregistered defect fails the suite, and `KHAN_FUZZ_STRICT=1` fails while any registered defect remains.

Neither section qualifies a criterion, task or profile.

## Commands

From the repository root, build the current production compiler first.
The Node admission tests require that real executable and Clang's Wasm linker;
missing prerequisites fail instead of silently skipping the method.

```sh
cargo build --offline --locked --manifest-path Cargo.toml
python3 -m unittest discover -s tools -p test_evidence.py
python3 tools/evidence.py validate-registry
python3 tools/evidence.py --design-root <design-checkout>/docs/Khan_Plans_and_ADRs validate-registry
python3 tools/evidence.py run-suite compiler-frontdoor --out target/evidence-local-run
python3 tools/evidence.py admit target/evidence-local-run/run.json --raw-root target/evidence-local-run --criterion K002-AC01
python3 tools/evidence.py run-suite wasm-loader-rejection --out target/evidence-node-local-run
python3 tools/evidence.py admit target/evidence-node-local-run/run.json --raw-root target/evidence-node-local-run --criterion K020-AC02
python3 tools/evidence.py refresh-browser
python3 tools/evidence.py admit-browser --required-environment real-browser-hw
python3 tools/evidence.py run-adversarial
python3 tools/evidence.py admit-adversarial
python3 -m unittest discover -s tools -p 'test_browser_matrix.py'
python3 -m unittest discover -s tools -p 'test_adversarial.py'
```

Browser receipts keep their history. On 2026-12-10 all eight matrix families (cpu-handoff, host-authority, web-dist, bundlers,
offline-update, policy, budgets, webgpu-wgsl) were re-run on the upgraded toolchain and the engines installed then (Chrome
158.0.8127.107, Playwright Chromium 1255, Firefox 1572, WebKit 2388, an RTX 5080 adapter). The live directories
`evidence/web/<family>/` hold that set; the 2026-11-14 set is kept unchanged under `evidence/web/history/<family>-2026-11-14/`
(with its bundler pins in `evidence/web/bundler-pins-2026-11-14.json`) and is no longer read by the matrix. Result tables in the
web specifications that quote engine versions describe the 2026-11-14 set unless they say otherwise.

The run directory must not already exist. Use a new directory for each run;
retaining failed and historical runs is intentional. Without a checkout of the
private design repository, omit the optional `--design-root`; choose a
private output directory. Hardware qualification, full registry coverage,
external checker integration and comprehensive method audits remain open.
