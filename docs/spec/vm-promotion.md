# Optional VM promotion measurement and decision (P012-T06)

This document records the promotion decision for the two optional execution families
of ADR-K030 (internal design record):
the bytecode CPU VM and the bounded WebGPU VM. The decision follows the criteria registered before the analysis; it
rests on a correctness record and on observations that are **not admitted**: the timing-harness sensitivity control
failed in both environments, so every comparison is `unmeasured` and no ratio is a measured result. The families are
compared with the production families (compiled Wasm and compiled WGSL) on the same algorithms. The document implements
the protocol and artifact part of K030-AC04 and the artifact rules of K029-AC02/AC04 for a local experiment. It
qualifies no profile, browser, device or release, authorizes no publication and accepts no ADR; every ADR stays
Proposed.

**The VM is a resource-bounded execution mechanism, not an obfuscation, tamper-resistance or confidentiality
mechanism.** Bytecode, interpreter text and (for the CPU VM) linear memory are visible to the embedding page, no VM
state is hidden or encrypted in GPU memory, and fuel bounds instruction count, not wall-clock time (ADR-K030
consequences; ADR-K029 non-claims; ADR-K006 states that defined behavior is not a security sandbox).

## Modes and the same algorithms

Three frozen workloads. Every result fits `i32`; each mode's result is checked after every invocation against an
independent oracle (Rust loops/closed forms in `promotion_corpus.rs`, Python loops/`math.gcd` in `vm_promotion.py`) that
shares no code with the VM, the Wasm backend or the WGSL emitters.

| Workload | Algorithm | n | Expected | Lane instruction counts |
|---|---|---:|---:|---|
| `square-sum` | sum of `i*i` | 1000 | 333,833,500 | identical in every lane (all lanes at one program counter) |
| `gcd-sum` | sum of Euclid `gcd(i, 12345)` | 1000 | 3,816 | data dependent, 12 distinct counts (47..212) |
| `triangular-sum` | sum over `i` of `1 + ... + i` | 500 | 20,958,500 | lane `i` loops `i` times: 500 pairwise-distinct counts (33..8017) |

`triangular-sum` uses n = 500 because 1000 lanes at 16k+ slots exceed the VM's 16,777,216 dispatch-work ceiling
(`common-vm.md`). It is the pairwise-distinct-program-counter workload of K030-AC04; `square-sum` is the
all-lanes-at-one-program-counter workload.

| Mode | Source and route | Shape per invocation |
|---|---|---|
| `compiled-wasm` | `cases/*-serial.kh` → `khan build --target wasm32-web`; module compiled once, instance created once, exported `main(n)` called | one serial call; `n` is a runtime argument so the optimizer cannot fold the loop |
| `cpu-vm` | the same `cases/*-serial.kh` → `source::from_kir` → verified common32 image → production `common32-wasm-v1` host (`createSession`, one session per Wasm instance) | one lane, fuel 2^31, quantum 65,536, resumed to completion |
| `compiled-wgsl` | `cases/square-sum-kernel.kh` → `khan build --target webgpu-wgsl` → `GpuRuntime.submitKernel` | `n` invocations, host sums the output buffer |
| `gpu-vm-switch`, `gpu-vm-select` | `square-sum`: the same kernel through `source::from_kernel`; `gcd-sum`, `triangular-sum`: `cases/*-lane.kh` (scalar function of the lane's own element) through `source::from_kir` with one initial register row per lane → `wgsl::emit` (both dispatch forms) → `createGpuVmSession` | `n` lanes, workgroup size 1, quantum sized once from the native run so every lane halts in one dispatch (9, 212 and 8,017 slots), host sums lane outputs |

The compiled-WGSL arm and the GPU-VM arms use separate `GpuRuntime` instances (a runtime admits one package family).
The serial and lane/kernel formulations are different decompositions of the same sum: they are not instruction-level
identical programs, and no language-level speed claim follows from a ratio between them.

## Unsupported operations, recorded exactly

An unsupported workload is never scored. Exact results from actually running `khan build --target webgpu-wgsl` on the
nearest kernel spellings (retained verbatim in `receipts-2026-11-14/artifacts/compiled-wgsl.json`):

| Mode | Workload | Attempt | Result |
|---|---|---|---|
| compiled WGSL | `gcd-sum` | Euclid loop in a kernel | `E0503: unsupported GPU word/call/collective: while` |
| compiled WGSL | `gcd-sum` | single remainder step | `E0503: unsupported GPU word/call/collective: %` |
| compiled WGSL | `triangular-sum` | data-dependent loop in a kernel | `E0503: unsupported GPU word/call/collective: while` |

The elementwise kernel profile has no loops, branches, division or remainder (`gpu.md`). Opcode level, from
`vm/schema/instructions.json` (53 opcodes): `CALL`, `RET` and `HOST_IMPORT` are not `gpu_legal`, so no program using them
can run on the GPU VM; `CALL`, `RET` and `RESERVED_UNIMPLEMENTED` are not implemented on the CPU either, so the
Legacy source adapter refuses calls (the serial sources inline Euclid's loop). Every `compiled-wgsl` row for a workload
outside `square-sum`, and every GPU row in an engine without WebGPU, stays in the denominator as `unmeasured` with its
reason.

## Protocol

The tool is `khan/tools/vm_promotion.py`; the in-engine runner is `khan/vm/web/promotion-runner.mjs` with a Node entry
(`promotion-node.mjs`) and a real headed Chrome driver (`promotion-chrome.mjs`, `promotion-browser.html`). It reuses
`benchmark.py`'s `balanced-pair-shuffle-v2` schedule algorithm (a unit test proves identical draws), paired percentile
bootstrap (10,000 resamples, 95%), coefficient-of-variation gate and control rules; there is one protocol, not two.

1. `prepare` builds all artifacts (Khan sources → Wasm, VM images, WGSL packages, `common32-wasm-v1.wasm` with
   `build_wasm.py`'s flags) and exercises the unsupported attempts.
2. `register` writes an exclusive protocol file pinning artifact, harness, tool and host identities, both environments'
   schedules (seeded), the pilot rule, controls and the variance ceiling, and prints its SHA-256. `run` refuses a
   protocol whose digest differs or whose artifacts or harness changed.
3. Per environment the runner records a timer probe and a WebGPU probe, binds every arm/workload (recording the exact
   reason when unsupported), doubles a per-arm batch until three pilot regions are at least
   `max(100 ms, 100 × timer resolution)` (every attempt retained; a failed attempt is never erased), then executes the
   balanced AB/BA schedule: each arm gets its own warmup region immediately before its measured region. Every
   invocation inside a region is checked against the oracle; one wrong or incomplete (`status != Complete`) result voids
   the region.
4. 20 series per environment × 60 repetitions: six comparison families × three workloads, plus two controls. Controls run
   on compiled Wasm: a `double` control (production call executed twice; needs interval lower bound > 1 and observed
   factor ≥ 1.5) and a 3% sensitivity control (measured busy-wait; actual fraction 2.7%–3.3%; interval lower bound > 1).
   If either control fails, every comparison in that environment is `unmeasured` and the ratios stay in the report only
   for audit.
5. Startup is measured separately: 60 samples per arm/workload of engine construction (instance, device, pipeline) plus
   the first invocation, inside an already running process/page. It is not a cold page load.
6. `analyze` computes everything from the retained raw JSONL (SHA-256 recorded): per-invocation ratios of medians with
   intervals, CV, distributions without outlier removal, phase medians (admission/allocation/upload, dispatch+readback,
   host reduction), and completed-work numerators (algorithm elements requested versus completed, VM instructions
   executed, VM padding slots). Statuses: `measured` (complete, stable, controls valid), `unmeasured` (unsupported,
   uncalibrated, incomplete, unstable or invalid controls), `failed` (wrong or incomplete result). A scorecard keeps one
   state per workload/comparison/environment with an independent `support_maturity: experimental` field; a lint rejects
   a measured row without a raw-sample digest. No threshold is registered for VM promotion, so ratios are reported
   without a pass line.

Reproduce from the repository root (Node 24, Rust 1.97.1, Chrome, `xvfb-run`):

```sh
python3 khan/tools/vm_promotion.py prepare --artifacts /tmp/vmp-artifacts --khan khan/target/debug/khan --wasm-target-dir /tmp/vmp-wasm
python3 khan/tools/vm_promotion.py register --artifacts /tmp/vmp-artifacts --output protocol.json --seed 20261115 \
  --repetitions 60 --cv-ceiling 0.75 --region-floor-ms 100 --maximum-batch 1048576 --node "$(which node)" --chrome /usr/bin/google-chrome
python3 khan/tools/vm_promotion.py run --protocol protocol.json --protocol-sha256 <printed digest> \
  --artifacts /tmp/vmp-artifacts --out-dir out --node "$(which node)" --chrome /usr/bin/google-chrome
python3 khan/tools/vm_promotion.py analyze --protocol protocol.json --protocol-sha256 <printed digest> \
  --raw node=out/raw-node.jsonl chrome=out/raw-chrome.jsonl --output out/report.json
python3 khan/tools/vm_promotion_report.py out/report.json   # Markdown tables from the retained report
```

`python3 khan/tools/test_vm_promotion.py` and `node --test khan/vm/web/test-promotion.mjs` test the schedule, admission,
control, scorecard and runner rules (`KHAN_VM_PROMOTION_ARTIFACTS` additionally runs the Node environment against real
artifacts). Retained receipts for the recorded run are under `khan/benchmarks/vm-promotion/receipts-2026-11-14/`.

## Decision criteria (written before the analysis was run)

These criteria were committed after the defective attempt 1 had been registered and partly collected (its Node
analysis and part of its Chrome rows were seen) and before attempt 2, the recorded run, was registered. They were not
changed afterwards. They cite only admitted (`measured`) series. An `unmeasured` or `failed` series can
support neither a go nor a measured claim.

- **Go (continue as an experimental optional mode)** for a mode requires: correct on every workload it supports in each
  environment where it ran (no failed series), its costs separated into startup, admission/transfer and execution, and a
  stated use that does not depend on speed. A go never promotes a mode into the production default and never qualifies it.
- **GPU VM real use case** requires an admitted series in which a GPU-VM arm is faster than **both** compiled Wasm and
  the CPU VM on the same workload (interval lower bound of baseline/candidate above 1) in some environment profile, or a
  workload that no cheaper mode can run. "The compiled WGSL kernel cannot express the loop" is not by itself a use case:
  compiled Wasm and the CPU VM run these workloads.
- **Defer** otherwise: the mode stays in the repository with its tests, unchanged status, and an explicit reopening
  condition. Deferring never deletes the mode.
- **Dispatch form per profile** (`switch` versus `select-chain`): record an admitted ratio for the same-program-counter
  workload and for the pairwise-distinct workload. Without an admitted series, record `switch` (the ADR default) as
  the default and the profile as `unmeasured` for the choice.

## Recorded run (2026-11-14) and decision

Attempt 2 protocol digest `d5839b7ef42520c6ea921c115a4d7d9dd2aa9ee1eb753c741981a90e4195fd4c` (seed 20261115,
60 repetitions, variance ceiling 0.75, 100 ms region floor, batch ceiling 1,048,576). Retained under
`khan/benchmarks/vm-promotion/receipts-2026-11-14/`: `protocol.json`, `raw-node.jsonl` (4,469 rows) and
`raw-chrome.jsonl` (5,504 rows) with SHA-256 values in `report.json`, the report itself, the exact prepared artifacts,
`attempt-1-defective-protocol/` (defective earlier attempt, why it was abandoned and what changed) and `dry-run/`
(harness debugging, not evidence). Nothing was discarded.

Environment profiles run (no comparison series was admitted in either):

- `chrome-headed-xvfb-webgpu-v1`: Chrome 157.0.8103.78, headed under `xvfb-run`, loopback origin, fresh private profile,
  `--enable-unsafe-webgpu --ignore-gpu-blocklist --use-angle=vulkan --no-sandbox`. **WebGPU is available** here: adapter
  vendor `nvidia`, architecture `blackwell`, `isFallbackAdapter: false` (physical device, RTX 5090 per `nvidia-smi` in the
  protocol; another process held about 11 GB of its memory and the 24-thread host ran at load average 27-38).
- `node-24-host-native-v1`: Node v24.18.0. **WebGPU is unavailable** (`navigator.gpu` is undefined); every compiled-WGSL and
  GPU-VM row there is `unmeasured` with that reason.

Outcome under the registered rules: **no comparison series was admitted.** Both environments' `control-double` passed
(slowdown 1.97 [1.88, 2.05] in Chrome, 2.06 [1.99, 2.18] in Node) but `control-sensitivity` did not: the measured delay
fractions were in band (2.97% and 3.10%) yet the intervals include 1 (Chrome [0.971, 1.07], Node [0.98, 1.10]) at
coefficients of variation 0.17-0.30. The harness on this loaded host cannot resolve a 3% effect with 60 pairs, so the
registered rule marks every comparison in both environments `unmeasured`. 36 scorecard rows are `unmeasured`; none
`measured`, none `failed`. No wrong or incomplete result occurred in any region (zero non-support failures in both raw
files; every region's results matched the oracle and every VM run ended `Complete`). The sensitivity-control failure is
reported as it is: it is not a reason to rerun until it passes.

The ratios below were computed from the same retained rows and are shown because the effect sizes are far larger than
the control's resolution; they are **unadmitted observations**, not measured results, and the decision does not depend on
them except where stated.

| Observation (Chrome profile, baseline/candidate ratio of median per-invocation times; interval) | square-sum | gcd-sum | triangular-sum |
|---|---:|---:|---:|
| CPU VM vs compiled Wasm | 4.2e-4 [3.6e-4, 5.1e-4] | 2.1e-3 [1.9e-3, 2.4e-3] | 8.7e-4 [8.5e-4, 9.3e-4] |
| GPU VM (switch) vs compiled Wasm | 2.0e-5 [1.9e-5, 2.2e-5] | 2.8e-4 [2.3e-4, 2.9e-4] | 1.1e-3 [1.0e-3, 1.3e-3] |
| GPU VM (switch) vs CPU VM | 0.055 [0.047, 0.061] | 0.12 [0.12, 0.14] | 1.53 [1.42, 1.68] |
| GPU VM (switch) vs compiled WGSL | 0.114 [0.090, 0.135] | unsupported | unsupported |
| compiled WGSL vs compiled Wasm | 1.7e-4 [1.5e-4, 2.3e-4] | unsupported | unsupported |
| GPU VM select-chain vs switch | 0.976 [0.867, 1.07] | 0.985 [0.932, 1.08] | 0.821 [0.787, 0.926] |

Values below 1 mean the candidate (second name) took longer. Per-invocation medians: compiled Wasm 0.65-0.75 us (square-sum),
9.0 us (gcd-sum), 28 us (triangular-sum); CPU VM 1.8 ms, 4.3 ms, 33 ms; GPU VM about 34 ms, 35 ms, 25 ms; compiled WGSL
3.8 ms. The Node profile shows the CPU-VM-versus-Wasm gap alone (1.8e-3..3.8e-4). Phase medians (Chrome): GPU VM session
creation 5-8 ms plus dispatch and readback 17-26 ms per invocation; compiled WGSL buffer allocation/upload 0.7 ms plus
dispatch and readback 3.1 ms; CPU VM per-session admission 1.4-1.9 ms plus execution 0.3-30 ms.

Completed-work numerators (equal to the requested elements in every admitted region; VM instruction counts are interpreter
steps, not timings): on `triangular-sum` the GPU VM (switch) executed 966,000,000 instruction slots plus 958,080,000 halted-lane padding
slots (49.8% of all slots), while `square-sum` had no padding (all lanes at one program counter) and `gcd-sum` 43%. This is
the K030 divergence cost made visible as slot counts; it is not itself a timing.

Startup observations (60 samples each, taken inside an already running page/process, not a cold page load; these are
retained raw samples, not admitted scorecard rows), Chrome medians of engine construction plus first invocation:
compiled Wasm 5 ms, CPU VM 12-53 ms, compiled WGSL 115 ms, GPU VM 152-174 ms. Node: compiled Wasm 0.6-0.9 ms,
CPU VM 3-41 ms.

### Go / defer per optional mode

| Mode | Decision | Basis and conditions |
|---|---|---|
| CPU VM (`common32-wasm-v1`) | **Go, as an experimental optional mode** | Correct on all three workloads in both profiles with zero failed or incomplete regions; startup, per-session admission and execution costs are separately recorded. Its use is fuel-bounded, cooperatively resumable execution of independently verified bytecode, which compiled Wasm cannot offer; it is **not** a performance mode (no admitted ratio, and the unadmitted observation is a gap of three to four orders of magnitude to compiled Wasm). It stays outside the qualified baseline, keeps `experimental-unqualified` status and is not promoted into any default route. |
| GPU VM (`common32-gpu-v1`) | **Defer** | No admitted series shows it faster than both compiled Wasm and the CPU VM, so a real use case is not established by this evidence. The observations, which are not admitted, show it slower than compiled Wasm by three to five orders of magnitude on every workload, slower than the CPU VM on two of three, and faster than the CPU VM only on the pairwise-distinct-program-counter workload where about half of all lane slots are halted-lane padding. That the elementwise WGSL profile cannot express `gcd-sum` or `triangular-sum` is real but is not a use case: compiled Wasm and the CPU VM run them. Code, tests and the 2026-10-14 physical-device differential evidence stay unchanged. **Reopen when** a concrete dynamic-workload use case exists that compiled Wasm, the CPU VM and compiled WGSL cannot serve, or when a re-registered run (larger problems, a controlled machine, a sensitivity control that passes) admits a series where it beats both. |
| Compiled WGSL | not an optional VM mode; no promotion decision | Supports only `square-sum` of the three workloads (exact `E0503` refusals recorded above). Where measured it was slower than compiled Wasm per invocation (unadmitted). Unchanged. |
| Compiled Wasm | not an optional VM mode; no promotion decision | Production family; included as the baseline and the timing-control carrier. |

### Dispatch strategy per environment profile

K030 asks for the dispatch form to be recorded per environment profile from measurements under all-lanes-same-pc
(`square-sum`) and pairwise-distinct-pc (`triangular-sum`). With no admitted series, no profile has a measured choice.

| Profile | Recorded dispatch strategy | Status of the choice |
|---|---|---|
| `chrome-headed-xvfb-webgpu-v1` (Chrome 157, NVIDIA Blackwell, physical) | `switch` (the ADR default) | **unmeasured**. Unadmitted observation: select-chain/switch 0.976 [0.867, 1.07] on same-pc, 0.821 [0.787, 0.926] on distinct-pc (select-chain slower), 0.985 on `gcd-sum`. The same-pc interval spans 1. No claim that `select-chain` is safer, branch-free, uniform or constant-time. |
| `node-24-host-native-v1` | none: no GPU VM | **unmeasured**; WebGPU absent, recorded as an observed fact of the profile (`navigator.gpu` is undefined). |
| any other browser, adapter, driver or mobile profile | none | not run; no inference from these results |

### Non-claims

- The VM, in both families, is a resource-bounded execution mechanism. Fuel bounds instruction count, not wall-clock time and
  not a GPU dispatch already submitted. It is not obfuscation, tamper resistance or confidentiality: bytecode, WGSL
  text, guest memory and observations are visible to the embedding page and host.
- No performance result is inferred from feasibility; the earlier 118-case/48-negative physical differential run
  establishes correct execution, nothing about speed.
- Small problems, one machine under uncontrolled load, one driver and one browser build. No qualification, no
  publication, no ADR acceptance, no complete task or criterion: K030-AC04 and K029-AC02/AC04 gain executed,
  receipted evidence for a local experiment (raw samples, workload equivalence, startup/copy/compute separation,
  unsupported programs, scorecard with raw-sample-digest lint) while remaining open as acceptance criteria.

## Source re-pin after rustfmt (2026-11-14)

`khan/vm/examples/promotion_corpus.rs` was reformatted by `cargo fmt` so that `make vm` passes its format check. Its digest therefore differs
from the one the preregistered protocol pins (`510ae9d2…c958f` before, `368a9848…053e` after). Nothing was re-measured and the protocol and raw
receipts are unchanged. The change is layout only: the token stream is equal modulo whitespace and trailing commas, and the generator run before
and after the reformat writes 19 byte-identical files that also equal the retained `artifacts/` directory.
`receipts-2026-11-14/source-repins.json` records both digests; `vm_promotion.verify_inputs` accepts a harness digest that differs from the
preregistration only when that exact (path, preregistered digest, current digest) triple is listed there (`SourceRepinTests`).
