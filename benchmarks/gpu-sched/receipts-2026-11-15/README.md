# Scheduled tiled matmul: preregistered balanced-pair run, 2026-11-15 (non-quiet host, no claim)

Protocol `protocol.json` (SHA-256 in `protocol.sha256`: `51ab015928673783d50f58553525b286e3cddf83a69268b43d126d74d039036c`)
was frozen by `tools/gpu_sched_bench.py register` before any timed repetition; `raw.jsonl` holds every
timed process (480 of 480 outputs correct) and `report.json` is derived from it by `analyze`. Tasks:
P006-T02, P006-T03, P006-T04, P006-T05 (nothing verified).

**Result: every comparison is `unmeasured`; no performance claim is made.** The registered quiet rule
(1-minute load average at most 6.0 and GPU utilization at most 5 % before and after both processes of
a pair) held in 0 of 480 processes: load ran 7.5 to 26.8 (median 11.9) on 24 cores while other agents
ran, and the GPU was shared with a desktop session, a Chrome GPU process and an idle inference
service (sampled utilization 0 to 93 %, median 14.5 %). Variance was far above the registered
ceiling (CV 0.14 to 1.0 against 0.2) and both timing controls failed (the 2x canary measured a ratio
of 1.05 instead of at least 1.5; the 3 % sensitivity canary was neither calibrated nor detected). The
observed ratios below are retained for audit only.

| Series (baseline to candidate) | Observed ratio of medians | 95 % bootstrap interval | CV baseline / candidate |
|---|---:|---|---|
| Khan 8x8 baseline to heuristic, sq1024 | 2.84 | 2.59 to 2.99 | 0.60 / 0.72 |
| Khan 8x8 baseline to heuristic, ragged1000 | 2.56 | 2.14 to 3.32 | 0.55 / 0.63 |
| Khan 8x8 baseline to heuristic, batched16x256 | 1.88 | 1.74 to 4.26 | 0.79 / 1.00 |
| cuBLAS sgemm to Khan heuristic, sq1024 | 0.31 | 0.24 to 0.33 | 0.16 / 0.79 |
| cuBLAS sgemm to Khan heuristic, ragged1000 | 0.30 | 0.26 to 0.32 | 0.14 / 0.85 |
| cuBLAS sgemm to Khan heuristic, batched16x256 | 0.24 | 0.15 to 0.27 | 0.15 / 0.92 |

Ratio is baseline median per-invocation duration over candidate median (greater than 1: candidate faster).
The cuBLAS pair would be judged against the proposed, not approved, PERF-GPU-SPEC alpha ratio 0.80
(`khan/tools/benchmark_thresholds.json` snapshot); it is `unmeasured`, and its timing scope differs from
the Khan arm (library call plus synchronize versus the Khan production launch with fault-word readback),
so it is a library-dispatch comparison, not a kernel-only one. The internal pair has no registered threshold.

What is established independent of load: every Khan output equals an independent numpy sequential-f32
oracle bit for bit (all three shapes, baseline and heuristic schedules, 360 of 360 Khan processes), and
every cuBLAS output is inside the forward-error bound of an f64 reference (120 of 120).

## Reproduce

```sh
export CUDA_DISABLE_PTX_JIT=1
cargo build --release --manifest-path khan/Cargo.toml --example gpu_sched_bench
python3 khan/tools/gpu_sched_bench.py prepare  --dir <new-dir> --khan-binary <target>/release/examples/gpu_sched_bench
python3 khan/tools/gpu_sched_bench.py register --dir <new-dir> --repetitions 30 --seed <new-seed>
python3 khan/tools/gpu_sched_bench.py run      --dir <new-dir> --protocol-sha256 <printed digest>
python3 khan/tools/gpu_sched_bench.py analyze  --dir <new-dir> --protocol-sha256 <printed digest>
```

A verdict needs a quiet host and GPU; rerun under a new preregistration (new seed, new directory) and
keep this attempt listed with any later result. Operand files (24 MB), the arm binaries and the
`register` scratch outputs are not retained: they regenerate from the recorded seed and binary digests
(`oracles.json`, `protocol.json`). `tools/test_gpu_sched_bench.py` (14 tests, synthetic rows) covers the
quiet rule, verdict derivation, protocol integrity and oracles.
