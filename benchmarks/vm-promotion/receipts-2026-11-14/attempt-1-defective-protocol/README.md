# Attempt 1: defective protocol (not admitted, not cited by the decision)

Protocol digest `47db8a83503e99a0fec03b207ab60235d8a64b184349f3082ee4807871b36400` (seed 20261114, 60 repetitions,
variance ceiling 0.5, 100 ms region floor, maximum batch 65,536). It is retained in full because discarding a failed
attempt would hide why attempt 2 changed parameters.

What happened, in order:

1. `raw-node.jsonl.gz`: the Node environment ran to completion (4,289 rows). `node-report.json` is its analysis. Two
   protocol defects, both independent of any VM/Wasm comparison outcome, made it unusable:
   - `compiled-wasm` on `square-sum` needs a batch of about 2e5 for a 100 ms region (about 0.5 us per call), above the
     registered 65,536 batch ceiling, so its pilot ended `batch_limit` and three series per environment were `unmeasured`.
   - The 3% sensitivity delay was sized from the pilot taken at the start of the run, which was 17% slower than the
     steady measured regions. The measured delay fraction was 3.62%, above the 2.7%..3.3% admission band, so the control
     was not admitted (it did detect the effect: interval lower bound 1.006). Under the registered rule every comparison
     in the environment became `unmeasured`.
2. `raw-chrome-interrupted-1.jsonl.gz`: the Chrome environment stopped producing rows at 03:17:56 with 1,279 of 2,400
   measured regions written. The headed Chrome process had disappeared (cause not established; other agents were using
   the host and killing browsers is a plausible but unverified explanation) and the driver waited forever because it did
   not handle a closed DevTools socket. No `page-error` row exists.
3. `raw-chrome-stopped-2.jsonl.gz`: a second Chrome attempt with the same protocol was stopped by hand after 520 rows
   because the two defects above had already been identified from the Node data.

Attempt 2 fixes the defects (batch ceiling 2^20; the sensitivity delay is 3% of the same repetition's own undelayed
warmup region; the Chrome driver fails fast on a closed DevTools connection or 900 s without rows) and raises the
variance ceiling from 0.5 to 0.75 after the interrupted Chrome attempt showed per-arm coefficients of variation up to
0.6 on GPU-VM and compiled-WGSL regions on this loaded host. That last change is informed by attempt-1 stability data,
not by any ratio; the paired bootstrap interval remains the uncertainty carrier. No other parameter changed.
