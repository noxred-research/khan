# Fair CPU and GPU web benchmarks (P013-T04)

This records a measured, preregistered comparison of Khan's browser outputs with comparable toolchains, for P013-T04
and the K029-AC02/AC08 and K030-AC04 evidence rules (contributing browser evidence for K016-AC04). It qualifies no
profile, browser, device or release, authorizes no publication and accepts no ADR; every ADR stays Proposed. It reuses
the [VM promotion protocol](vm-promotion.md) and `khan/tools/benchmark.py`'s balanced-pair schedule, paired bootstrap,
variance gate and controls: one protocol, not two.

## What is compared

**CPU** (Node 24 and headed Chrome, both V8; plain `WebAssembly` API for every arm, no JS glue): three scalar `i32`
algorithms at a runtime argument `n = 1000`, so no optimizer sees the bound.

| Workload | Algorithm | Expected |
|---|---|---:|
| `square-sum` | sum of `i*i` | 333,833,500 |
| `gcd-sum` | sum of Euclid `gcd(i, 12345)` | 3,816 |
| `collatz-sum` | sum of Collatz step counts (data-dependent trip counts; not closed-form) | 59,542 |

| Arm | Toolchain (pinned in `khan/benchmarks/web/toolchains.json`) |
|---|---|
| `khan` | `khan build --target wasm32-web` (checked arithmetic, `scalar-wasm-0`), no post-processing |
| `khan-wasm-opt` | the same Khan module after `wasm-opt -O3` (Binaryen 126, default features) |
| `rust-wrapping` | rustc 1.97.1 `wasm32-unknown-unknown`, `-C opt-level=3 -C panic=abort -C codegen-units=1`, overflow checks off |
| `rust-checked` | the same Rust source with `-C overflow-checks=on` (traps like Khan's checked arithmetic) |
| `c-emscripten` | Emscripten 6.0.9 (emsdk tag 6.0.9), `emcc -O3 -sSTANDALONE_WASM=1 --no-entry` |
| `assemblyscript` | AssemblyScript 0.28.20, `asc -O3 --runtime stub --noAssert` |

The table above and the receipts under `benchmarks/web/receipts-2026-11-14` describe the toolchains and engines of the first recorded run (Emscripten 6.0.9, AssemblyScript 0.28.20, Rust 1.97.1, Node 24.18.0, Chrome 157). `tools/web_bench.py` now names Emscripten 7.0.4 (emsdk commit `99d0465494c73df3359db63d2205aefadf8eccfd`), AssemblyScript 0.28.21 and the Node environment `node-26-host-native-cpu-v1`. `benchmarks/web/receipts-2026-12-10` is the second recorded run (seed 20261210, 60 repetitions): Node 26.15.0 and headed Chrome 158.0.8127.107 under `xvfb-run` with the WebGPU flags above on the RTX 5080. Node: 17 of 17 series measured. Chrome: 26 measured and 5 unmeasured because the variance ceiling was exceeded (ratios retained for audit, not admitted). It replaces nothing in the first run; `benchmarks/web/toolchains.json` is the pin of the newer run and the first run's copy is `receipts-2026-11-14/toolchains.json`.

Sources are in `khan/benchmarks/web/cases/cpu/{khan,rust,c,as}/`, written to the same algorithm. Khan is the candidate
in every CPU comparison (ratio above 1 means Khan took less time). All three algorithms compile in every toolchain, so no
CPU arm is unsupported. No buffer-backed CPU workload is measured: CPU copy cost is none by construction (scalar
arguments and results), and larger-memory behaviour is not covered.

**GPU** (headed Chrome on a physical adapter): three elementwise kernels Khan can compile, each at 65,536 and 4,194,240
elements (65,535 workgroups of 64: the device dispatch ceiling and Khan's target ceiling):
`vector-add-f32`, `vector-add-u32` (wrapping) and fused `saxpy-relu-f32` (`max(a*x + y, 0)`, `a = 3`).

| Arm | Meaning |
|---|---|
| `hand-raw` | hand-written WGSL (`cases/gpu/hand/`): one `arrayLength` guard, no fault word |
| `khan-raw` | Khan-compiled WGSL (`khan build --target webgpu-wgsl --workgroup-size 64`) run through the **identical** raw WebGPU harness: same device, buffers, bind-group layout (`auto`), dispatch, upload and readback code |
| `khan-runtime` | the same Khan WGSL through the production `GpuRuntime` (typed storage, packed parameters, finite-float domain grant, fault-word readback), on its own device of the same adapter |

`khan-raw` versus `hand-raw` isolates shader quality; `khan-runtime` versus `khan-raw` isolates the production runtime's
cost. Khan WGSL carries a length uniform, a bounds fault word and a padded-tail guard; the hand shader does not. Both use
workgroup size 64.

## Numeric contracts and feature choices (recorded before collection)

- CPU: results are `i32`; every intermediate fits `i32`, so no arm overflows. Khan traps on overflow and zero division,
  `rust-checked` traps on overflow, `rust-wrapping`, C and AssemblyScript wrap or are unchecked; none of them triggers.
  Division follows truncation in all arms.
- GPU `f32`: inputs and results are small integer values, exact in `f32` whether or not an implementation contracts
  `a*x + y`; results are compared as bit patterns. GPU `u32`: modulo-2^32 wrapping addition on every arm.
- Each Wasm module's imports, exports, custom sections, `target_features` (where present) and exact compiler flags are
  in `cpu-manifest.json`. Rust's default `wasm32-unknown-unknown` target features, Emscripten's and AssemblyScript's
  default feature sets and every flag are in `toolchains.json`. Memory defaults differ by toolchain (Emscripten
  allocates 16 MiB initial linear memory by default, AssemblyScript's stub runtime 0 pages) and are reported, not
  equalized.
- Oracles: Python integers and `struct` compute the expected CPU values and GPU `(sum, index-weighted sum)` output
  checksums; the in-engine runner checks every invocation after its timed region ends, so verification is never timed.

## Protocol

`khan/tools/web_bench.py` (`prepare`, `register`, `run`, `analyze`; tests `khan/tools/test_web_bench.py`; Markdown
tables from a report by `khan/tools/web_bench_report.py`), runner `khan/benchmarks/web/runner.mjs` with Node and Chrome
entries (`node.mjs`, `chrome.mjs`, `page.html`). `register` writes an exclusive protocol file pinning artifacts,
harness, toolchain pin file, tool and host identities, the seeded schedule of both environments and every rule below,
and prints its SHA-256; `run` refuses a changed protocol, artifact or harness.

- **Steady (warm) regions:** per arm, a batch of complete invocations is doubled until three pilot regions reach
  `max(100 ms, 100 x timer resolution)`; each repetition runs the balanced AB/BA schedule with its own warmup region
  before every measured region. 60 repetitions per series; every wrong or incomplete result voids the region.
- **Timing scopes.** CPU: one exported call (`execute`). GPU raw arms: `upload` (host `writeBuffer` of every input and
  queue completion), `dispatch` (submit and queue completion), `readback` (copy, `mapAsync`, host copy). `khan-runtime`:
  `alloc_upload`, `dispatch_readback_combined` (device-to-host readback and fault-word check are not separable inside
  `GpuRuntime`), `dispose`. The end-to-end invocation is the sum, and it is the compared quantity. Device-side kernel
  time (timestamp queries) is not used.
- **Cold samples:** separately, 60 CPU and 30 GPU fresh constructions per arm and workload: CPU `compile`,
  `instantiate`, `first_call`; raw GPU `device`, `module` (shader compile), `pipeline`, `alloc`, `first_invoke`;
  `khan-runtime` package/runtime creation and a combined first invocation. They run inside an already running
  process or page, not a cold page load, and engine compile caches may be warm after the first sample, so the first
  sample's total is retained alongside the median.
- **Loop-elimination probe (informational, not a gate):** per CPU arm and workload, 30 alternating regions at `n/2` and
  `n`; a factor below 1.6 is labelled `does-not-scale` (optimizer elimination or constant work suspected).
- **Memory domains, never substituted for one another:** Wasm linear-memory bytes (`memory.buffer.byteLength` at bind and
  after the schedule), module bytes, requested GPU allocation bytes (a requested size, not process or driver memory),
  and JS heap bytes (Chrome `performance.memory`, coarse; Node `process.memoryUsage`). Browser-process and GPU-driver
  memory have no instrumentation here and are `unmeasured`.
- **Admission:** a comparison is `measured` only with a complete oracle-correct denominator, both arms' coefficient of
  variation at most 0.75 and its domain's 2x control (CPU or GPU) measured. The 3% sensitivity control is recorded per
  environment; it gates only "no measurable difference" statements (K029-AC08), never a ratio. Verdicts:
  `candidate_faster` (interval lower bound above 1), `candidate_slower` (upper bound below 1), otherwise `unresolved`. No
  performance threshold is registered.
- **Scorecard (K029-AC04 shape):** one `measured`/`unmeasured`/`failed` state per workload/comparison/environment, an
  independent `support_maturity: experimental`, and a lint that rejects a measured row without a raw-sample digest.

The control gating differs from the VM promotion protocol (where both controls gated every comparison and, on a loaded
host, left everything unmeasured) because this protocol separates ratio claims from null claims. That is a design change
made before this collection, recorded in the preregistration notes.

## Reporting rules (written before the recorded run)

Only `measured` series are cited as results. Khan-versus-other-toolchain ratios describe those toolchains' outputs under
the stated flags and engine; they are not statements about languages. A `khan-raw` versus `hand-raw` result describes
this shader pair on this adapter, not WGSL generation in general. No unsupported or `unmeasured` comparison is scored as a
win or a loss; an `unresolved` interval is not evidence of equality unless the sensitivity control passed in that
environment.

## Recorded run (2026-11-14)

Attempt 2 protocol digest `1b961a92dd94a882ec592107ce4578f2ca638fec11a00693448a54623023244e` (seed 20261117, 60 repetitions,
variance ceiling 0.75, 100 ms region floor, batch ceiling 8,388,608). Retained under
`khan/benchmarks/web/receipts-2026-11-14/`: `protocol.json`, `raw-node.jsonl` (6,315 rows), `raw-chrome.jsonl` (10,288 rows)
with SHA-256 values in `report.json`, the exact prepared artifacts (every module, WGSL file, manifest, oracle and build
identity), and `attempt-1-chrome-page-starved/` (an earlier complete Node run plus the failed Chrome attempt and why). The
toolchain pins are `khan/benchmarks/web/toolchains.json` (Emscripten 6.0.9 emsdk tag `6.0.9`, commit
`5eb0bde7585670252e8ba05e9d361627bffd08b5`, source sha256 `c5e3ed2e...5530`; AssemblyScript 0.28.20 tarball sha256
`26696c1b...cb`; hashes of the installed clang, wasm-ld and wasm-opt; rustc 1.97.1; Binaryen 126). Everything was
installed under `/buildspace/workspace/khan-offline-toolchains-2026-10-14/web-bench/`; nothing global, no repository
dependency changed.

Environments: Node v24.18.0 (WebGPU absent; no GPU row) and Chrome 157.0.8103.78, headed under `xvfb-run`, WebGPU
available on a physical NVIDIA Blackwell adapter (`isFallbackAdapter: false`), on a host at load average 27-45.

**Outcome under the registered rules:** all 42 comparison series are `measured` (Chrome 27: 15 CPU and 12 GPU; Node 15
CPU), plus the controls (4 in Chrome, 2 in Node), every scorecard row has a raw-sample digest, and both controls of both domains passed in both environments, including the 3% sensitivity control
(measured delay fractions 3.02%-3.06%, intervals above 1), so null statements are permitted in both environments. No
wrong or incomplete result occurred in any region, and no budget was exhausted.

### CPU: Khan versus other Wasm toolchains (candidate = Khan; ratio above 1 means Khan took less time)

Verdicts (interval excludes 1), Chrome / Node:

| Baseline | square-sum | gcd-sum | collatz-sum |
|---|---|---|---|
| `rust-wrapping` | unresolved 1.00 [0.955, 1.06] / 1.01 [0.963, 1.07] | unresolved 1.00 / 1.00 | unresolved 1.01 / 1.00 [0.998, 1.002] |
| `rust-checked` | **Khan faster** 1.74 [1.66, 1.81] / 1.91 [1.86, 1.97] | unresolved 1.01 / 1.00 | **Khan slower** 0.897 [0.879, 0.936] / 0.852 [0.848, 0.854] |
| `c-emscripten` | **Khan slower** 0.643 [0.604, 0.687] / 0.535 [0.501, 0.583] | unresolved 0.991 / 1.00 | unresolved 1.00 / 1.004 [1.000, 1.008] |
| `assemblyscript` | unresolved 1.00 / 1.01 | **Khan slower** 0.978 [0.964, 0.994] / unresolved 1.00 | **Khan slower** 0.903 [0.883, 0.918] / 0.878 [0.875, 0.881] |
| `khan-wasm-opt` | unresolved 1.00 / 1.00 | **Khan faster** 1.04 [1.03, 1.06] / 1.05 [1.05, 1.06] | unresolved 1.01 / 1.00 |

Medians per invocation, Chrome: `square-sum` 0.63-0.65 us for most arms (C 0.41 us, `rust-checked` 1.13 us), `gcd-sum`
8.4 us in every arm, `collatz-sum` 31 us (`rust-checked` and AssemblyScript 27-28 us). Interpretation limits:

- Because the sensitivity control passed, "unresolved" here means the intervals contain 1 and the harness could resolve a 3%
  effect at those sample counts: Khan's checked-arithmetic output is, to the measured resolution, **not distinguishable from
  Rust/Wasm without overflow checks** on all three workloads in both engines, and is **faster than Rust with overflow checks
  on `square-sum` but slower on `collatz-sum`** (about 10-15%). Khan is about 10% slower than AssemblyScript and
  Rust-checked on `collatz-sum`; `wasm-opt -O3` improves Khan's `gcd-sum` by 4-5% and nothing else.
- **`square-sum` is not an arithmetic-throughput comparison.** The informational scale probe shows time does not scale with
  the requested work for it (factor n over n/2: C 1.03, Khan 1.31, Rust-wrapping 1.30, AssemblyScript 1.31; only
  `rust-checked` 1.56): the optimizers in those toolchains replace or restructure the loop, and a fixed call cost
  dominates. Its ratios compare what each toolchain's optimizer emits, which is the stated scope. `gcd-sum` and `collatz-sum`
  scale (factors 2.1-2.5 for n over n/2, all arms) and are the arithmetic comparisons.
- Cold costs, Chrome medians: module compile 0.2-0.3 ms, instantiation 0.1-0.2 ms, first call 0-0.1 ms for every arm
  (about 0.3-0.5 ms total, p95 1.1-2.3 ms; 100 us timer resolution makes sub-timer phases coarse). Module bytes: Khan 676-931,
  Khan after `wasm-opt` 585-803, Rust 107-679, Emscripten C 274-378, AssemblyScript 87-136.
- Memory domains: Wasm linear memory at bind is 2 MiB for Khan (and Khan after wasm-opt), 1-1.1 MiB for Rust, 16.1 MiB
  for Emscripten, 0 for AssemblyScript's stub runtime. These are each toolchain's defaults, not equalized, and linear
  memory never grew during the run. The Chrome JS heap rose from 2.2 MB to 451 MB (peak observed 458 MB) over the run,
  with the cause not attributed (GPU upload and readback copies are the obvious candidate but were not isolated); it is a coarse JS-heap signal, not process memory. Process and GPU
  driver memory are `unmeasured`.
- Copy cost: none by construction (scalar arguments and results).

### GPU: Khan WGSL versus hand-written WGSL (Chrome, physical adapter)

`khan-raw` versus `hand-raw`, identical harness, ratio of median end-to-end (upload + dispatch + readback) per invocation:

| Workload | 65,536 elements | 4,194,240 elements |
|---|---|---|
| `vector-add-f32` | unresolved 1.01 [0.976, 1.03] | unresolved 1.07 [0.969, 1.14] |
| `vector-add-u32` | unresolved 0.998 [0.979, 1.03] | unresolved 0.962 [0.912, 1.08] |
| `saxpy-relu-f32` | unresolved 1.01 [0.977, 1.05] | unresolved 0.921 [0.856, 1.07] |

All six intervals contain 1, and the small-size intervals are within about 3% either way, so at 65,536 elements the
sensitivity control (3% at CV 0.14, passing) supports "no measurable difference in end-to-end time" for these three
kernels on this adapter. At 4,194,240 elements the intervals are wider (CVs 0.32-0.38, intervals up to +/-10%) and no
difference is resolved at the 3% level, so no equality claim is made there. Dispatch alone (queue completion of the
submitted pass) is about 2.2-2.5 ms in both arms at both sizes and does not separate the shaders; end-to-end time is
dominated by upload (0.3 ms and 26-32 ms) and readback (2.2 ms and 11.6-13.6 ms). The 2.2 ms dispatch floor at 65,536
elements is queue-completion latency, not kernel time (no timestamp queries), so a kernel-quality difference smaller
than that latency cannot be seen by this harness. The Khan shader carries a length uniform, a fault word and two guards the
hand shader lacks; none of that is resolved as a cost here.

`khan-runtime` versus `khan-raw` (the production runtime's extra work: typed allocation per call, finite-float domain grant,
fault-word readback, disposal): at 4,194,240 elements the runtime is **slower**: 0.413-0.523 times the raw rate on the three
kernels (about 2x-2.4x the end-to-end time; `alloc_upload` 56-79 ms versus 26-32 ms raw upload), and at 65,536 elements 0.82-0.83
(slower) for the two vector-add kernels and unresolved (1.03 [0.915, 1.14]) for `saxpy-relu-f32`. This runtime cost
is a measured property of the current `GpuRuntime` path, not of Khan's generated shader. Its phases are reported as
`alloc_upload` / `dispatch_readback_combined` / `dispose`; readback and dispatch are not separable inside `GpuRuntime`.

Cold GPU samples (medians over 30 fresh constructions): raw device request 91-100 ms, shader module 0.4-0.6 ms, pipeline
creation 1.1-1.5 ms, buffer allocation and bind group 1.2-6.4 ms, first invocation 3.7-6.1 ms (65,536 elements) or
52-61 ms (4,194,240); totals 104-114 ms and 171-191 ms respectively, with no resolvable shader-source difference. The
production runtime's package-and-device creation takes 93-103 ms with a 11-14 ms (65,536) or 130-144 ms (4,194,240) combined
first invocation, totals 108-119 ms and 249-259 ms. WebGPU device creation dominates cold cost; the browser may cache shader
compilation across samples, so the first sample total is retained next to each median in the report.

GPU memory domain: requested allocation bytes are reported per arm (for 4,194,240 `vector-add` elements, raw arms 67,107,840
bytes including staging and, for Khan, 20 bytes of uniform and fault word; the runtime 50,330,880). These are requested sizes,
not process, driver or VRAM residency, which remain `unmeasured`.

### What this does and does not establish

- Measured, within one adapter, driver, browser build and a loaded host: Khan's compiled-Wasm output is within a few percent of
  Rust/Wasm (wrapping) and Emscripten C on two loop-bound algorithms in V8; in this unqualified measurement it is faster than
  Rust with overflow checks on one workload and slower on another; Khan WGSL and hand-written WGSL are not distinguishable in end-to-end time at the tested
  sizes beyond about 3% (65,536 elements) and 10% (4,194,240); the production `GpuRuntime` adds about 1.2x-2.4x end-to-end time
  over the same shader in a raw harness.
- Not established: other engines, browsers, adapters, drivers or machines; larger or buffer-backed CPU workloads; device-side
  kernel time; process and GPU memory; competitor ports beyond these three CPU algorithms and three GPU kernels; any
  qualification, release or publication claim. K029-AC02/AC08 and K030-AC04 gain executed, receipted evidence for a local
  experiment and stay open criteria; P013-T04 is in progress, not verified.
