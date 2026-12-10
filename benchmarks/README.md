# Scalar process benchmark protocol

This suite measures the actual local Khan CLI, its reference interpreter, the explicitly selected LLVM native experiment, and independently written Clang C programs. It contains no GPU simulation, competitor-performance claim or release qualification.

The frozen corpus has two cases: sum of squares over 1..30000 and Euclidean GCD sums over 1..1000 with modulus 12345. Expected output is checked independently using a closed-form sum and Python's `math.gcd`. The C and Khan fixtures use the same inputs, algorithms and output. Every chosen integer intermediate fits signed 64-bit arithmetic; the C baseline therefore does not invoke signed-overflow UB. This is not a comparison of complete language safety guarantees.

From the workspace root, after building the real CLI:

```sh
python3 -m unittest discover -s khan/tools -p test_benchmark.py
python3 khan/tools/benchmark.py --khan khan/target/debug/khan --samples 3 --warmups 1 --output /tmp/khan-benchmark.json
```

The harness does not rebuild the compiler or change toolchains. Select a release CLI explicitly for a release-build comparison, and preserve its exact hash. Output reports use exclusive creation and never overwrite an earlier run.

Six stages run in fixed order for each case:

1. CLI static checking.
2. CLI reference execution, including source loading, lexing and checking.
3. Experimental native build, including Rust runtime compilation and Clang linking.
4. Clang C build with `-O2 -std=c11`.
5. Execution of the compiled Khan native program.
6. Execution of the C baseline.

Each stage records one initial process invocation, one warmup by default, and three subsequent process invocations. “Cold” means first process invocation; operating-system caches are not flushed. “Warm” still starts a new process. Timings include process creation and output capture, and do not isolate device, kernel or arithmetic execution time. Every built binary is correctness-checked before the corresponding build timing is admitted; validation time is excluded from build duration.

If any trial fails its exit-code, stderr or exact-output checks, the entire series loses its timing samples and remains an explicit failure/exclusion in the fixed denominator. Median and nearest-rank p95 summarize all admitted warm samples. At three samples p95 is the maximum, not a reliable tail estimate. Warmup and initial raw durations remain in the report. No cross-stage speedup ratio is produced.

The JSON report embeds the corpus and source texts, source hashes, harness hash, executable/tool version outputs and hashes, the actual Rust compiler behind the rustup launcher, exact commands and reproducible command templates. It checks source/tool identities again afterward and invalidates measurements if they changed. Temporary executable locations are replaced by `${WORK_DIR}` in templates; binaries are not checked into the repository.

Fixed inputs are visible to optimizers. The sum-of-squares loop can be simplified or removed by the native compiler, so these measurements must not be presented as arithmetic throughput. CPU frequency, affinity, governor, cache state and other users are uncontrolled. Dynamic libraries and all transitive toolchain inputs are not fully pinned. This protocol is a small local baseline, not a hermetic reproducibility or superiority claim.

`local-baseline-2026-10-10.json` is an actual execution report for this private workspace. Compare future runs only after matching corpus, executable build mode, tools, platform and measurement protocol; report failures instead of dropping cases.


`local-baseline-kir-2026-10-10.json` records a second actual run after integrating typed KIR/native lowering. All twelve case/stage combinations passed correctness gates and retained samples; source/tool identity checks detected no changes. The older report remains intact. The second run uses the local debug CLI and uncontrolled process measurements. Neither report establishes an algorithm speedup or controlled before/after comparison; compare their exact identities before interpreting timing differences.

`local-baseline-resource-extensions-2026-10-10.json` records the current scalar/resource compiler with constant evaluation, C wrappers and elementwise WGSL emission integrated. Its twelve case/stage combinations pass the same correctness gates, with no identity drift. The corpus still measures scalar CPU processes; it does not measure C ABI calls, GPU shaders, browser execution or the new constant-evaluation command. Historical raw reports remain unchanged.

## Supplemental preregistered statistical protocol

The statistical mode extends measurement of the same frozen two-case corpus; it
neither rewrites the corpus nor replaces the three historical reports. It is a
local implementation of part of P006-T05/K029's proposed measurement method,
not the full CPU/GPU competitor port list or release qualification.

Register the protocol **before** collection. Registration writes a new exclusive
file and prints its SHA-256. New preregistrations use schema 2 and record the fixed
`schedule_algorithm` identity `balanced-pair-shuffle-v2`. Registration records
the corpus/source/tool/harness identities, exact balanced randomized schedule,
observed timer step, timeout and collection budgets, CV ceiling, control policy,
proposed stage and threshold registry snapshot.
Registration probes tool versions and the timer; it does not time workloads.

```sh
python3 khan/tools/benchmark.py --validate-thresholds --design-root docs/Khan_Plans_and_ADRs
python3 khan/tools/benchmark.py --register-protocol .planning/implementation/scalar-balanced-v2-protocol.json --khan khan/target/debug/khan --samples 30 --warmups 1 --cv-ceiling 0.2 --max-seconds 120 --seed 29 --stage alpha --design-root docs/Khan_Plans_and_ADRs
```

Copy the printed digest into the required `--protocol-sha256` argument; do not
recompute a different preregistration silently after seeing results:

```sh
python3 khan/tools/benchmark.py --protocol .planning/implementation/scalar-balanced-v2-protocol.json --protocol-sha256 PREVIOUSLY_RECORDED_SHA256 --output .planning/implementation/scalar-balanced-v2-report.json
```

Inspect the resulting real-process report without rerunning collection or
changing its verdict:

```sh
python3 -c 'import json,sys; r=json.load(open(sys.argv[1])); print(json.dumps({k:r[k] for k in ("status","denominator","aggregates","qualification","publication_authorized")},indent=2))' .planning/implementation/scalar-balanced-v2-report.json
```

Standalone compiler snapshots use `tools/benchmark.py`, omit `--design-root`, and
choose private output paths. The compiler is already built; the runner never
builds Khan itself. It copies the selected CLI before workload preparation and
checks its exact digest. A later change to the original executable is explicitly
recorded as `compiler_origin_changed_after_snapshot`; timings still refer only
to the frozen snapshot. A change to that snapshot, corpus, harness or another
pinned tool invalidates the run.

`tools/benchmark_thresholds.json` contains a versioned projection of the design
threshold registry, its exact canonical statement, statement digest and source
file digest. Validation derives CPU stage thresholds from that statement and
rejects a mismatching projection. Optional live-design comparison detects a
changed canonical statement. The original source-file digest identifies the
capture, while unrelated later design edits need not change the statement.
Thresholds remain proposed; copying a value does not establish owner approval.
The registry's CPU threshold applies to the geometric aggregate, not a new
per-case minimum.

Each case has four preregistered series: native Khan versus Clang C, reference
Khan versus Clang C, a doubled-execution control, and a 3% sensitivity control.
The default fixed denominator is 240 pairs: two cases × four series × thirty
repetitions. The Rust baseline is explicitly unavailable because this original
corpus has no Rust fixture; it is not silently counted as a passing competitor.
CLI checking, reference output, native/C builds and both compiled outputs must
pass their independent correctness checks before a case enters sampling.

The schema 2 schedule has equal AB and BA counts for each case/series when the
repetition count is even; odd counts differ by exactly one. A is the baseline,
and B is the candidate. The fixed algorithm initializes `random.Random(seed)`,
visits corpus cases in their registered order and series in `STAT_SERIES` order,
and creates `repetitions // 2` AB directions and the same number of BA directions.
For an odd count it appends a direction selected by `rng.randrange(2)`. It then
shuffles those directions, assigns repetition indices in order, and finally
shuffles all paired blocks with that same generator. It is not fixed ABAB order.
The Python tool identity, seed, algorithm and complete schedule are recorded.
Validation rejects unknown schemas/algorithms and any changed pair count,
repetition, arm order or block order.

Historical schema 1 protocols retain the implicit `independent-pair-shuffle-v1`
algorithm: independently shuffle the two arms for each case/series/repetition,
then shuffle all blocks with the same seeded generator. Schema 1 has no
`schedule_algorithm` field; adding one is rejected rather than overriding its
historical meaning. Existing schema 1 schedules need not be balanced. Collection
and raw analysis dispatch by schema, never reinterpret those schedules as schema 2,
and preserve the historical scoring rules and verdicts. Archive filename suffixes
are not schema versions: `benchmark-statistical-protocol-v2.json` is schema 1.
Do not edit archived protocols, raw observations or reports to migrate them.
New registration offers no legacy-algorithm override.

Each arm gets its own warmup process region immediately before its measured
region; every invocation starts a fresh process. These are independent process
launches, not a claim that OS latency samples are perfectly IID. Startup, capture
and result checking are included. Reference timings also include source loading
and frontend work, so they are not native arithmetic throughput. The existing
fixed inputs still permit constant folding.

Pilot observations are retained separately. A predetermined doubling rule sizes
both candidates and the baseline to the same process batch, until every pilot
region is at least 100 times the effective timer resolution, or the bounded
batch limit fails. Every earlier pilot must pass correctness and command checks;
a later successful batch cannot erase a failed attempt, and calibration cannot
continue after its timer requirement is met. Resolution is the maximum of the clock's nominal resolution
and its minimum observed positive step, conservatively including clock-call
cost. Each complete timed region has a wall timeout; the entire collection has
a preregistered budget. JSON inputs must be bounded regular files, not symlinks,
FIFOs or devices; raw capture is capped at 64 MiB. Budgets never authorize
omitting a case or repetition from the denominator.

All raw preparation, pilot, warmup, measurement and identity observations are
written to an exclusive JSONL file. Each process output is consumed and checked
against the independent corpus oracle. The report is computed from the raw file
and records its SHA-256. Wrong output, missing repetitions, failed preparation,
undersized timer regions or skipped work cannot become admitted samples. No
outliers are removed. The preregistered coefficient-of-variation ceiling is a
stability gate; exceeding it fails that series. CV is never used to assert
normality, distribution equivalence or timing independence.

Per-case estimates use median baseline latency divided by median Khan latency.
The percentile bootstrap resamples paired repetitions 10,000 times, retaining
baseline/candidate pairing, and reports a 95% interval. Aggregate resampling is
independent across cases and takes the geometric mean of the per-case ratios.
A complete, stable aggregate is `met` only when its interval's lower bound meets
the registry threshold, `failed` when its upper bound is below it, and otherwise
`unmeasured`. These intervals depend on the stated resampling assumptions; they
are not guarantees about future machines or workloads.

Controls execute real production commands and consume their outputs. The 2×
control executes the same baseline twice inside its timed region. It must detect
a slowdown with a lower interval bound above one and an observed median factor
of at least 1.5; failure invalidates the run. The sensitivity control physically
busy-waits after the production command for 3% of the preregistered-rule pilot
latency. Its actual delay is measured, never added arithmetically to a timestamp.
Admission requires the observed injected delay fraction to remain within ±10%
of that intended effect, stable samples, and a slowdown interval excluding one.
An oversized or undetected effect does not demonstrate 3% sensitivity and leaves
otherwise valid threshold conclusions `unmeasured`. These are timing-harness
controls, not GPU execution or constant-time tests.

Both controls and every comparable case must support an aggregate; failures and
unsupported cases remain visible. A `failed` statistical report is a valid
record of an unsuccessful experiment. Exit status is 0 for measured aggregates,
2 for unresolved measurement, and 1 for failure. No report sets qualification
or publication authorization. Hardware/browser measurements, controlled-machine
runs, the complete port list, the Rust baseline and clean-checkout qualification
remain open. Do not rerun until a favorable result and discard earlier reports.

## VM promotion protocol (P012-T06)

`khan/tools/vm_promotion.py` extends this statistical protocol to in-engine measurements of compiled Wasm, the CPU VM,
compiled WGSL and the GPU VM on three frozen algorithms (`vm-promotion/cases/`). It reuses the
`balanced-pair-shuffle-v2` schedule, paired bootstrap, variance gate and the doubling/3% controls above, with in-process
timed regions around complete production-API invocations instead of whole processes. Registration, raw rows,
analysis, the unsupported-operation record and the go/defer decision are described in
[`docs/spec/vm-promotion.md`](../docs/spec/vm-promotion.md); retained receipts are in
`vm-promotion/receipts-2026-11-14/`. Its variance ceiling (0.5) and 100 ms region floor are registered parameters that
differ from the process protocol's defaults, with the reason recorded in the protocol file.

## Web benchmark protocol (P013-T04)

`khan/tools/web_bench.py` applies the same balanced-pair statistical protocol to Khan compiled Wasm versus Rust/Wasm,
Emscripten C and AssemblyScript (Node and headed Chrome), and to Khan WGSL versus hand-written WGSL through one raw
WebGPU harness plus the production `GpuRuntime` (headed Chrome). Toolchain pins are in `web/toolchains.json`; cases in
`web/cases/`; method, numeric contracts and the recorded results are in
[`docs/spec/web-benchmarks.md`](../docs/spec/web-benchmarks.md); receipts are in `web/receipts-2026-11-14/`.

## CPU competitor-port extension (P002-T06, P006-T05)

`khan/tools/benchmark.py --register-cpu-ports` / `--cpu-ports-protocol` extend the frozen two-case CPU set with
independently written Rust baselines, seven supplemental ports at meaningful sizes, refusal ports, recorded
unsupported ports and separated build / incremental / first-launch / steady-state phases. It **extends and never
re-baselines**: `corpus.json`, its `cases/`, the three `local-baseline-*.json` reports and every schema 1/2 protocol keep
their identity (the digests are pinned by `test_historical_corpus_reports_and_fixtures_keep_their_identity`). The
supplemental set is separately versioned in `cpu-ports/corpus.json` (`cpu-ports-v1-extended-1`) and lists the two
originals first, by path and SHA-256.

Files: `cpu-ports/corpus.json` (frozen denominator, oracles, edits, refusals, unsupported entries), `cpu-ports/toolchains.json`
(exact pins), `cpu-ports/{khan,c,rust}/` (three independently written ports per case), `cpu-ports/unsupported/`,
`cpu-ports/receipts-2026-11-14/` (preregistration, raw samples, report).

### Denominator (14 ports)

| Port | Kind | Workload | Independent oracle |
|---|---|---|---|
| `sum-squares-30000`, `gcd-sum-1000` | frozen original | unchanged historical cases (+ new Rust ports) | closed form / `math.gcd` |
| `collatz-sum-600000` | timed | about 76 million data-dependent iterations | memoized stopping times |
| `sieve-count-2000000` | timed, checked indexing | 16 MiB `Buffer<i64>` (the 2^21-element allocation budget caps the size) | bytearray sieve |
| `lcg-histogram-8000000` | timed, checked indexing | 8 million scattered read-modify-writes | seeded stream, list counts |
| `insertion-sort-9000` | timed, checked indexing | about 20 million checked inner iterations | library `sorted` |
| `matmul-256` | timed, checked indexing | 16.7 million multiply-accumulates | row/column `sum(map(mul))` |
| `mandelbrot-320` | timed, `f64` | 320 x 320 exactly representable grid, cap 150 | IEEE doubles in Python |
| `modpow-sum-1000000` | timed | one million modular exponentiations | builtin `pow` |
| `refuse-oob-index`, `refuse-overflow-stride`, `refuse-min-divide` | refusal | Khan must exit 1 with `R005`/`R005`/`R002` after its marker output; Rust must panic (101); the C baseline is recorded as unavailable (undefined behaviour) | exact stdout, stderr and status |
| `check-elimination-evidence` | unsupported | the compiler has no range analysis; the probe counts the retained `khan_buffer_get`/`khan_buffer_set` call sites in `khan inspect --llvm` | — |
| `buffer-f64-kernels` | unsupported | `Buffer<T>` is `i64` only; `khan check` rejects the element store (`E0205`) | — |

Nine timed ports × four series (`native-vs-clang`, `native-vs-rust`, `double`, `sensitivity`) × 30 repetitions =
1080 balanced pairs, scheduled by `balanced-pair-shuffle-v2` with a registered seed. The `double` (2x) and `sensitivity`
(3% busy-wait) controls use the clang baseline. A threshold verdict (`PERF-CPU`, proposed alpha 0.80) needs every
comparable group measured **and** the 2x and 3% controls established; otherwise it is `failed` or `unmeasured`.
Aggregates are computed for the whole extended set and, for continuity, for the frozen-original subset. Each case also
records its own win / loss / inconclusive label from its 95% interval, so losses are never averaged away.

### Correctness before timing, and workload size

Every port is checked against its independent Python oracle before it can enter a timing series: `khan check`, the
Khan reference interpreter where admitted (the two originals) or its recorded step-budget refusal `R100` (supplemental
cases exceed the 2,000,000-step budget), and every built binary (cold, clean rebuild, edit rebuild, incremental) is
executed and compared with the oracle (the edited workload has its own recomputed oracle) before its build duration is
admitted. A failed build/validation removes all timings of that tool-phase and fails the port; it never disappears from
the denominator. A one-line startup-floor C program is measured in the same pilots; `baseline_work_over_floor` below the
registered 5 marks a case `meaningful_workload: false` (startup dominated) without removing it.

### Phases (never merged)

- **Cold build**: first build of each tool in a fresh directory; these artifacts are the steady-state binaries.
- **Clean rebuild** and **edit rebuild**: three from-scratch builds each (the edit is one literal changed in all three sources). Medians are descriptive; no compile-time ratio, bootstrap or threshold is claimed.
- **Incremental**: only `rustc -C incremental` (initial, no-change, edited). `khan build` always compiles the whole program (the checked-JIT cache is a REPL/library path) and clang has no incremental mode for one translation unit, so those six phases per case are `unsupported` denominator entries and are never relabelled full rebuilds.
- **First launch**: ten distinct copies per binary at new paths, each executed once; reported separately from steady state.
- **Steady state**: the paired whole-process samples above (each arm has its own warmup; every invocation is a fresh process).

### Exact pins

`cpu-ports/toolchains.json` pins clang 22.1.8 (`/usr/bin/clang-22`, sha256 and its configuration file), rustc 1.97.1 (the
rustup sysroot compiler binary invoked directly, commit `8bab26f4f68e…`, LLVM 22.1.6), the `cc` and `ld` linkers, glibc and the
flags (`clang -O2 -std=c11`, `rustc --edition 2021 -C opt-level=2 -C codegen-units=1 -C debuginfo=0`, `khan build
--experimental-llvm`). Registration refuses any digest or version difference; the same inputs are re-hashed after
collection. The Khan CLI is pinned per protocol by SHA-256 (a snapshot copy is measured). Rust overflow checks stay at the
release default because every port keeps its intermediates in range and the Khan numeric contract wraps; the Rust panic
strategy is the default unwind so refusals exit 101.

### Running it

```sh
python3 -m unittest discover -s khan/tools -p test_benchmark.py
python3 khan/tools/benchmark.py --register-cpu-ports khan/benchmarks/cpu-ports/receipts-2026-11-14/protocol.json --khan /private/copy/of/khan-cli
# record the printed digest in protocol.sha256, commit the protocol, then collect:
python3 khan/tools/benchmark.py --cpu-ports-protocol khan/benchmarks/cpu-ports/receipts-2026-11-14/protocol.json --protocol-sha256 DIGEST --output khan/benchmarks/cpu-ports/receipts-2026-11-14/report.json
```

Collection writes an exclusive raw JSONL next to the report; the report is recomputed from those records and embeds their
SHA-256. Exit status is 0 for measured aggregates, 2 for unresolved measurement and 1 for failure. Host load averages are
recorded in the report and never used to filter samples. Registration also takes `--minimum-region-ns` (batch sizing: the paired
batch doubles, at most 32 executions, until every non-floor pilot region reaches it; default 4 ms) and an optional
`--cpu-affinity N` that pins the whole collection to one logical CPU and is verified from the raw identity record.

### Recorded results (2026-11-14) — no threshold verdict

Two complete collections exist; both are retained and neither is a performance claim. Host: shared 32-thread machine
whose allowed CPUs were 88–99% busy with other work (load average 23 in attempt 1, 40–50 in attempt 2). Khan CLI:
debug build, sha256 `412d8c5ea4df…`, copied before use.

| | Harness | Registered | Report |
|---|---|---|---|
| Attempt 1 | `c609f86` (batch 1, no sizing region) | `receipts-2026-11-14/protocol.json` (`8c61fd8d…`, commit `0383840`) | `receipts-2026-11-14/report.json` + `.raw.jsonl` |
| Attempt 2 | `5fc47a6` (4 ms batch-sizing region, seed 3011) | `receipts-2026-11-14/attempt-2-batched/protocol.json` (`2d80c8df…`, commit `b82570b`) | `…/attempt-2-batched/report.json` + `.raw.jsonl` |

Re-derive attempt 1 with the harness revision named above (the current harness adds registered fields to the protocol).

- **Correctness gates passed in both attempts.** All 9 timed ports built and printed the oracle answer with Khan native, clang C and rustc (cold, 3 clean rebuilds, 3 edit rebuilds, rustc incremental, 10 first-launch copies each); all five checks per refusal port matched (`R005`, `R005`, `R002`; Rust panics with 101). No build, launch or probe failure is hidden.
- **Port ledger (14 ports).** 9 passing (correct on every tool and phase), 3 `baseline-unavailable` (the refusal ports: Khan and Rust refuse correctly, C has no defined refusal), 2 `unsupported` (`check-elimination-evidence`: the probe confirmed exactly one `khan_buffer_get` and one `khan_buffer_set` call site in the sieve, i.e. checks are retained and no elimination instrumentation exists; `buffer-f64-kernels`: `E0205`). Pass rate 9/14 = 0.643 by construction; it is not a P002-G02 verdict.
- **Steady state failed the variance gate.** Attempt 1: 1 of 36 groups measured, 26 failed (CV ceiling 0.2), 9 `unmeasured` (3% sensitivity control not established or undetected). Attempt 2: 0 measured, 27 failed, 9 `unmeasured`. All four `PERF-CPU` aggregates are `failed`; the doubled-execution control also failed in every case (CV ceiling, and undetected for `sum-squares-30000` in attempt 2). Per-arm CV of 0.07–4.6 on a loaded host is the dominant finding; pinning was not tried because every allowed CPU was already busy.
- **Unadmitted point estimates** (median baseline ÷ median Khan, retained in the reports but excluded from statistics): Khan's checked-buffer ports are far slower than clang and Rust (about 0.16–0.20 on the sieve, 0.05 on the histogram and matmul, 0.01 on insertion sort in both attempts); scalar ports collatz, mandelbrot and modpow sit near 1.0 with wide spread. These are indications of retained losses, not measurements, because no group passed the stability gate.
- **Build phases (descriptive medians over cases, attempt 2, loaded host).** Khan native build about 2.6 s cold / 3.1 s clean / 2.8 s after the edit; clang 0.12–0.15 s; rustc 0.14–0.15 s, with `-C incremental` 0.13 s initial, 0.16 s no-change and 0.18 s after the edit (no incremental speed-up observable at this size). Khan and clang incremental phases are `unsupported`.
- **Workload size.** Startup-floor ratios (baseline process time ÷ a one-line C program) were 0.1–70 in attempt 2; `gcd-sum-1000` and `sieve-count-2000000` fell below the registered 5 there (`meaningful_workload: false`; the sieve ratio is 20 in attempt 1) because the load dominated their short runs.

To obtain a verdict, rerun on a quiet machine under a new preregistration (the registration commands above; use a new seed) and retain every report. Both retained attempts must be listed with any later result.

### Limits

No governor or cache control (affinity only when registered); one host, one kernel, one compiler pin. A debug Khan CLI times Khan builds slowly. Fixed
inputs are visible to optimizers, so these are process timings, not arithmetic throughput, and no qualification, publication
or superiority claim follows. Check-elimination evidence is unavailable until the compiler gains range-analysis
instrumentation (retained runtime checks are recorded instead). GPU schedules are not part of this set; their preregistered run is `tools/gpu_sched_bench.py` (`benchmarks/gpu-sched/receipts-2026-11-15/`, non-quiet host, every series `unmeasured`).
