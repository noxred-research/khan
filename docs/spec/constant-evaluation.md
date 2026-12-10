---
normative: true
language_profile: constant-experiment-0
date: 2026-10-10
---

# Bounded constant evaluation

`const_eval::evaluate` executes a checked source function through the production reference evaluator after inspecting its verified typed SSA call graph. This implements the initial deterministic constant evaluator in P001-T03. It does not implement source constant declarations, macros, an external build interpreter or compile-time rewriting of calls.

The entry accepts and returns scalar values only. Internal synchronous buffers are allowed under the same ownership checks, defined indexing and heap budget as ordinary source execution. All blocks of every transitively called function must be free of output, including untaken branches. Unrelated functions may print. Direct and mutual recursion are analyzed once per function; execution still uses instruction and call/control-frame budgets. No reachable foreign calls, clocks, filesystem, network, host callbacks or dynamically chosen callees are permitted. An unrelated unsafe C declaration/call may coexist in the checked module without granting constant evaluation foreign authority.

Every IR instruction receives an explicit constant-evaluation policy. Adding an instruction requires updating the exhaustive policy match. Output instructions fail with `CE003` and foreign-call instructions with `CE004` at their source span before evaluation. The evaluator has no writer, and its output budget is forced to zero even if a caller supplies a larger runtime limit. This is an additional check against accidental output; it does not replace static purity checking.

Default limits are one million analysis steps,100,000 execution steps,4096 operand values,128 call/control frames, and1MiB of live logical buffer payload. Analysis charges all function-map entries, each visited function, each block and each inspected instruction. Exhaustion is `CE900`, separate from ordinary execution budget diagnostics, and its message names the word being analyzed, the constant entry and `ConstantLimits::max_analysis_steps`. Execution budget exits (`R100` steps, `R101` call/control frames, `R103` stack values, `R105` heap) keep their code and span; the message appends the constant entry and the `ConstantLimits::execution` field to raise. Unknown functions report `CE001`; resource-valued boundary arguments/results report `CE002`. Runtime argument/type errors, arithmetic traps, indexing and allocation failures preserve the ordinary R-code contract.

The result contains typed values and analysis/execution step counts, with no textual effect transcript. Fixed inputs and limits produce repeatable results in the installed reference environment. Floating arithmetic follows the scalar profile and does not imply bitwise equality across architectures or qualified compiler versions. The quotas bound specified logical work/storage rather than total process memory or allocator metadata.

From the workspace root:

```sh
cargo run --manifest-path khan/Cargo.toml -- const khan/examples/square.kh --function square --arg 12
cargo test --manifest-path khan/Cargo.toml --test const_eval
```

The first command returns `144`. CLI result printing is performed after successful evaluation; printing inside the selected source call graph is forbidden. `tests/const_eval.rs` covers actual calls/loops/multiple results, transitive and untaken output rejection, recursion and analysis budgets, internal buffer quotas, escaping resources, argument errors and defined arithmetic traps. A budget matrix in the same file sweeps the analysis, step, call-depth, control-frame, stack-value and heap budgets over four fixtures (loop with multiple results, nested calls, internal buffer, terminating recursion): a budget that finishes yields the identical result and step counts at every larger budget, smaller budgets fail only with that budget's own code, and the output allowance can never be used to make a reachable `println` succeed (`CE003` at every analysis budget large enough to reach it). These checks do not establish a formal effect system or full P001 completion.
