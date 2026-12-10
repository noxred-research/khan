# Private cross-target scorecard (P008-T05)

A factual, private scorecard assembled from the benchmark reports already retained in this repository. It measures nothing itself: every row copies one report entry (state, verdict, numbers), cites it by JSON pointer into a pinned report, and binds it to raw evidence. Failed, unmeasured, unsupported and baseline-unavailable entries are kept beside measured ones, and regressions are kept beside wins. The scorecard is not qualified, authorizes no publication and makes no universal performance claim; it does not satisfy K016-AC04 (no tuning-cost series, no equal-budget GPU baselines).

- Data: [`scorecard-v1.json`](scorecard-v1.json); schema: [`schema-v1.json`](schema-v1.json).
- Builder and validator: `tools/scorecard.py` (`--write` derives the data and the table below; with no argument it checks). Mutation tests: `tools/test_scorecard.py`.
- Sources: [CPU ports](../cpu-ports/receipts-2026-11-14/report.json), [web](../web/receipts-2026-11-14/report.json), [VM promotion](../vm-promotion/receipts-2026-11-14/report.json) and the three [scalar process baselines](../README.md); limitations come from `.planning/implementation/semantics-audit.json` and `evidence/profiles/bundles-v1/`.

## What the validator enforces

- Pinned reports, raw files and limitation sources hash to their recorded SHA-256.
- A row's state, verdict and numbers equal the cited report entry, and the committed rows equal a fresh derivation, so a dropped failed, unmeasured or unsupported row is drift.
- A `measured` row cites raw evidence that resolves: web and VM series digests are recomputed from the retained JSONL measurement rows; CPU-port groups count their paired observations in the raw file; scalar rows compare the warm samples with their observations.
- A faster/slower/win verdict appears only on an admitted, measured row.
- Narrative text that claims general superiority (for example "fastest", "faster than all", "outperforms every", "best-in-class", "universally", "production-ready", "qualified") is rejected.
- The known-limitations section lists every open semantics-audit divergence and every profile-bundle row that is unsupported, unmeasured or observed-failures.

## Scorecard

<!-- scorecard:begin -->
| Suite | Rows | State / verdict counts |
|---|---:|---|
| CPU ports: Khan native against Clang C and Rust, two preregistered attempts | 90 | baseline-unavailable: 6, failed: 26, failed/not-admitted: 35, measured/win: 1, unmeasured: 18, unsupported: 4 |
| Browser/Node WebAssembly and WebGPU benchmarks | 48 | measured: 6, measured/candidate_faster: 4, measured/candidate_slower: 12, measured/unresolved: 26 |
| VM promotion: CPU/GPU VM against compiled Wasm/WGSL | 51 | measured: 2, unmeasured: 38, unsupported: 11 |
| Scalar whole-process baselines (CLI, native build, C baseline) | 36 | measured: 36 |

| Report | SHA-256 | Raw receipts |
|---|---|---|
| `benchmarks/cpu-ports/receipts-2026-11-14/report.json` | `91a76ccd6fb51a2d…` | `report.json.raw.jsonl` `ca24afeb6b71…` |
| `benchmarks/cpu-ports/receipts-2026-11-14/attempt-2-batched/report.json` | `27275b87e7636701…` | `report.json.raw.jsonl` `d759b9e29301…` |
| `benchmarks/web/receipts-2026-11-14/report.json` | `00d06c5eee6b6a08…` | `raw-chrome.jsonl` `7d1b4fb9d001…`, `raw-node.jsonl` `7ef458a1614e…` |
| `benchmarks/vm-promotion/receipts-2026-11-14/report.json` | `e70569357bc89d51…` | `raw-chrome.jsonl` `827180dfe7c9…`, `raw-node.jsonl` `8247a8a9cb1c…` |
| `benchmarks/local-baseline-2026-10-10.json` | `a10cfbe4b9c000e2…` | samples embedded in the report |
| `benchmarks/local-baseline-kir-2026-10-10.json` | `12fb982585998967…` | samples embedded in the report |
| `benchmarks/local-baseline-resource-extensions-2026-10-10.json` | `51a82fc9c376069e…` | samples embedded in the report |

**Known limitations**

- Host load average at start was [22.689453125, 22.78466796875, 22.78662109375] on 32 logical CPUs; the report status is failed, 1 of 36 groups are measured and 9 of 14 ports pass.
- Host load average at start was [50.7568359375, 33.7080078125, 27.88037109375] on 32 logical CPUs; the report status is failed, 0 of 36 groups are measured and 9 of 14 ports pass.
- 36 of 36 VM promotion comparisons are unmeasured; no promotion claim is made.
- 26 of 42 web comparisons are unresolved, 12 show the Khan arm slower and 4 faster, all on one host and unqualified.
- K016-AC04 (cold compile, tuning cost, warm execution and end-to-end cost with equal budgets per baseline) is not satisfied: this scorecard has no tuning-cost series and no equal-budget GPU baselines.
- Semantics audit at `7fc8d9e935`: 6 rules are divergent, 46 are implemented but untested and 210 are proposal-only at the audited commit.
  - `ADR-K004-015` divergent: still divergent: O300 cursor budget on the atomic spawn repro
  - `ADR-K004-002~TaskMem` divergent: still divergent: same repro
  - `TASKRT-082` divergent: still divergent: same repro
  - `TASKRT-094` divergent: partly fixed: single empty generic declaration checks; Box/Transfer/Share declaration still O300
  - `TASKRT-095` divergent: still divergent: outer.kh O300
  - `TASKRT-101` divergent: still divergent: completed.kh O300
- Profile `aarch64-linux-native-cpu` (unsupported): `abi.unavailable` unsupported, `runtime.unavailable` unsupported, `safety.unavailable` unsupported, `performance.unavailable` unsupported
- Profile `amd-gfx-hip-rocm-linux` (unsupported): `abi.unavailable` unsupported, `runtime.unavailable` unsupported, `safety.unavailable` unsupported, `performance.unavailable` unsupported
- Profile `chrome-android` (unsupported): `abi.unavailable` unsupported, `runtime.unavailable` unsupported, `safety.unavailable` unsupported, `performance.unavailable` unsupported
- Profile `macos-native` (unsupported): `abi.unavailable` unsupported, `runtime.unavailable` unsupported, `safety.unavailable` unsupported, `performance.unavailable` unsupported
- Profile `playwright-chromium-1255-linux-x86_64` (experimental): `abi.js-binding-scalar` unmeasured, `runtime.wasm-spec-numeric-differential` unmeasured, `runtime.numeric-selftest-wgsl-builtins` unmeasured, `runtime.numeric-selftest-khan-wgsl` unmeasured, `runtime.webgpu-cts-subset` unmeasured, `safety.policy` observed-failures, `performance.budgets` observed-failures
- Profile `playwright-firefox-1572-linux-x86_64` (experimental): `runtime.webgpu-wgsl` unsupported, `runtime.numeric-selftest-wgsl-builtins` unmeasured, `runtime.numeric-selftest-khan-wgsl` unmeasured, `runtime.webgpu-cts-subset` unmeasured, `safety.policy` observed-failures, `performance.budgets` observed-failures
- Profile `playwright-webkit-2388-linux-x86_64` (unsupported): `abi.js-binding-scalar` unmeasured, `abi.web-dist-manifest` unsupported, `runtime.cpu-handoff` unsupported, `runtime.offline-update` unsupported, `runtime.bundlers` unsupported, `runtime.webgpu-wgsl` unsupported, `runtime.wasm-spec-numeric-differential` unmeasured, `runtime.numeric-selftest-wgsl-builtins` unmeasured, `runtime.numeric-selftest-khan-wgsl` unmeasured, `runtime.webgpu-cts-subset` unmeasured, `safety.host-authority` unsupported, `safety.policy` unsupported, `performance.budgets` unsupported
- Profile `safari-ios` (unsupported): `abi.unavailable` unsupported, `runtime.unavailable` unsupported, `safety.unavailable` unsupported, `performance.unavailable` unsupported
- Profile `safari-webkit-macos` (unsupported): `abi.unavailable` unsupported, `runtime.unavailable` unsupported, `safety.unavailable` unsupported, `performance.unavailable` unsupported
- Profile `system-chrome-linux-x86_64` (experimental): `safety.policy` observed-failures, `performance.budgets` observed-failures
- Profile `system-chrome-swiftshader-linux-x86_64` (experimental): `abi.not-run` unmeasured, `safety.not-run` unmeasured, `performance.not-run` unmeasured
- Profile `system-edge-linux-x86_64` (experimental): `safety.policy` observed-failures, `performance.budgets` observed-failures
- Profile `system-epiphany-linux-x86_64` (experimental): `runtime.webgpu-wgsl` unsupported, `runtime.numeric-selftest-wgsl-builtins` unmeasured, `runtime.numeric-selftest-khan-wgsl` unmeasured, `runtime.webgpu-cts-subset` unmeasured, `safety.policy` observed-failures, `performance.budgets` observed-failures
- Profile `system-firefox-linux-x86_64` (experimental): `runtime.webgpu-wgsl` unsupported, `runtime.numeric-selftest-wgsl-builtins` unmeasured, `runtime.numeric-selftest-khan-wgsl` unmeasured, `runtime.webgpu-cts-subset` unmeasured, `safety.policy` observed-failures, `performance.budgets` observed-failures
- Profile `windows-x86_64-native-and-browsers` (unsupported): `abi.unavailable` unsupported, `runtime.unavailable` unsupported, `safety.unavailable` unsupported, `performance.unavailable` unsupported
- Profile `x86_64-linux-glibc-native-cpu` (experimental): `performance.cpu-ports-attempt-1` observed-failures, `performance.cpu-ports-attempt-2` observed-failures
<!-- scorecard:end -->
