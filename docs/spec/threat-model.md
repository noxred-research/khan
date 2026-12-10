---
normative: false
language_profile: none
date: 2026-11-14
---

# Project-wide threat and soundness dossier (P008-T03)

This dossier extends the ownership soundness dossier ([verification README](../../verification/README.md)) to the six areas that the vulnerability scope in `LICENSING_AND_GOVERNANCE.md` asks to be scoped explicitly: compiler inputs, macros, packages, browser compilation, infrastructure and unsafe operations. The ownership verifier is carried as a seventh, inherited area. It is a private, unqualified review aid: nothing here is a security qualification, authorizes publication or replaces the independent review.

The record is [`verification/threat-model.json`](../../verification/threat-model.json); the gate is `verification/check_threat_model.py` with mutation tests in `verification/test_threat_model.py`. Each area lists its assets, trust boundaries, attacker capabilities and out-of-scope items.

## Summary

<!-- threat-model:begin -->
| Area | Claims (tested / argued / proved) | Threats | Findings (open / mitigated / closed) |
|---|---|---:|---|
| Compiler inputs (`compiler-inputs`) | 3 (3 / 0 / 0) | 2 | 1 / 0 / 0 (PF06) |
| Macros and compile-time execution (`macros`) | 3 (3 / 0 / 0) | 2 | 0 / 1 / 0 (PF01) |
| Packages, locks and release artifacts (`packages`) | 4 (3 / 1 / 0) | 2 | 1 / 0 / 1 (PF03, PF07) |
| Browser compilation and host authority (`browser-compilation`) | 4 (4 / 0 / 0) | 2 | 1 / 0 / 1 (PF02, PF05) |
| Infrastructure and delivery contracts (`infrastructure`) | 3 (2 / 1 / 0) | 1 | 1 / 0 / 0 (PF04) |
| Unsafe operations (foreign calls and C boundary) (`unsafe-operations`) | 2 (2 / 0 / 0) | 1 | 0 / 1 / 0 (PF08) |
| Ownership verifier soundness (inherited) (`ownership-soundness`) | 2 (1 / 0 / 1) | 1 | 0 / 0 / 0 |

Release blockers: F001, F002, F003, F004, F005, F006, F008, PF01, PF02, PF03, PF04, PF06, PF08. Review status: `unsigned`; signature authenticated: no.

| Finding | Area | Class | Status | Regression | Title |
|---|---|---|---|---|---|
| `PF01` | `macros` | argued | mitigated (blocker) | `a_hostile_worker_that_never_installs_a_filter_still_runs_under_the_supervisors`, `every_escape_syscall_is_killed_by_the_supervisor_filter_and_reported_as_mx614`, `the_filter_not_the_namespaces_is_what_stops_sockets_and_processes`, `a_hostile_worker_cannot_read_or_write_any_file_and_every_attempt_has_a_typed_errno`, `a_hostile_worker_cannot_raise_its_limits_and_huge_mappings_fail_with_enomem`, `a_hostile_worker_that_ignores_sigxcpu_is_still_stopped_by_the_hard_cpu_limit`, `memory_blowup_and_time_abuse_by_the_hostile_worker_keep_their_typed_budget_errors` | The macro sandbox seccomp filter was applied only by the cooperative worker; it is now loaded by the supervisor and tested against a real hostile native worker, but the sandbox is still not qualified |
| `PF02` | `browser-compilation` | argued | open (blocker) | `every weakened variant is flagged by the lint rule that guards it, so a fixture cannot pass under a different policy unnoticed` | A malicious host or same-origin script is outside the host-authority threat model |
| `PF03` | `packages` | argued | open (blocker) | none: open release blocker | Release signer identity, key custody, recovery and rotation are unqualified external gates |
| `PF04` | `infrastructure` | argued | open (blocker) | none: open release blocker | No deployed Cloudflare, GitHub or Access state is observed by this repository |
| `PF05` | `browser-compilation` | tested | closed | `web-manifest: a non-array scheduler list is refused with M019, not a TypeError (was a.every is not a function)`, `authority-manifest: a non-array scheduler list is refused with M019, not a TypeError (was a.every is not a function)`, `host-package-imports: an invalid UTF-8 import name is refused with H005, not a TypeError`, `wasm-import-reader: an invalid UTF-8 import name is refused with H005, not a TypeError`, `wasm-feature-inspector: an invalid UTF-8 name is refused with F013, not a TypeError` | Five fuzz-registered web-validator defects threw untyped TypeErrors instead of typed refusals |
| `PF06` | `compiler-inputs` | tested | open (blocker) | none: open release blocker | Legal CPU-concurrency programs are rejected by an over-conservative checker cursor budget (O300) |
| `PF07` | `packages` | tested | closed | `test_symlinked_base_maps_both_spellings_of_every_prefix` | Builds made through a symlinked directory were not byte-reproducible |
| `PF08` | `unsafe-operations` | argued | mitigated (blocker) | `a_cpp_exception_thrown_by_a_scalar_import_aborts_with_r130_instead_of_reaching_the_catching_caller`, `a_cpp_exception_thrown_by_a_record_import_aborts_with_r130`, `a_longjmp_over_khan_frames_aborts_with_r131_when_the_process_exits_or_re_enters`, `foreign_code_that_changes_buffer_accounting_aborts_with_r133`, `unbounded_re_entry_from_foreign_code_hits_the_nesting_limit_with_r132`, `every_foreign_call_is_an_invoke_under_a_landing_pad_and_exports_check_the_guard` | A foreign implementation is trusted not to unwind, longjmp or touch Khan runtime state; unwinds, longjmps and accounting changes are now detected, other violations are not |

Inherited from the ownership dossier: `F001` (open), `F002` (open), `F003` (open), `F004` (open), `F005` (open), `F006` (open), `F007` (closed), `F008` (mitigated).
<!-- threat-model:end -->

## Rules the gate enforces

- Every claim carries exactly one class. A `tested` claim cites at least one executable test that resolves: a Rust `#[test]` function that is not `#[ignore]`d, a Python `test_*` function, a Node `test('<exact name>'` literal or an existing gate script. An `argued` claim cites quoted source text that exists and never uses theorem or proof wording. A `proved` claim cites theorems from the pinned Lean checker inventory that are stated in the cited Lean sources.
- Every finding quotes real source text. A `mitigated` or `closed` finding links a resolving regression test; a `closed` finding records its resolution; `release_blocker` is true exactly while the finding is not closed. A finding without a regression stays an open release blocker.
- Every area has at least one claim and one threat, every claim is cited by a threat, and every threat names existing claims and findings. Inherited findings must equal the ownership dossier they cite by digest.
- The reviewer slot is `unsigned` with no reviewer or signature. A signature must come from a named reviewer who is not an author and must cover the current content digest. The gate never authenticates a signature (B-REVIEW), and `--release` fails while blockers or the signature are open.
- `--run` executes every distinct cited test (cargo `--exact`, `unittest`, `node --test` with an exact name pattern) and fails on a failed, missing or filtered-out test; without it the gate checks that each test exists and is executable, not that it passes.
- Author-supplied `verified` booleans are rejected anywhere in the record.

Claims are evidence of what the named tests assert on this host, not proof of absence of vulnerabilities. Assumptions and exclusions are listed per claim; the open findings are the known gaps.
