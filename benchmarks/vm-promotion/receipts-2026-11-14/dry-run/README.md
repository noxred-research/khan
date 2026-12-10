# Pre-registration dry runs (not evidence)

These runs debugged the harness before the real preregistration. They used a 10 ms region floor (200 ms for
the control-noise run), their own throwaway protocol (`protocol.json`, seed 101) and the same code path. They
are retained because discarding them would hide why the real protocol registers a 0.5 variance ceiling:
with the benchmark.py default of 0.2, the compiled-Wasm timing controls themselves exceeded the ceiling on this
shared host (load average 27..35 on 24 logical CPUs). The 200 ms control-noise run (60 repetitions) measured
coefficient of variation 0.36..0.42 with heavy right tails (for example per-invocation 8.1 us minimum, 9.0 us
median, 33 us maximum). Dry-run ratios and states are not admitted and are not cited by the decision record.
