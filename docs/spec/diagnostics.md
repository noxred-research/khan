# Bounded frontend diagnostics and repairs

The explicit [data profile](data-types.md) currently uses complete strict source
checking and reports its first error under work/retention reservations. It does
not use declaration recovery or offer EOF edits. `analyze_package` checks the
complete authorized Data module graph under reporting reservations and returns
its first deterministic error, mapped to the original unit when possible.
`analyze_module` alone returns M001: imported nominal types require that graph.
Neither report grants Data LSP or REPL authority. The multi-error recovery
contract below applies to the existing scalar/resource profiles.

`diagnostics::analyze` reports lexical, syntax and semantic errors for an actual
standalone source and selected language profile. It returns diagnostics, safe
fix-its, logical work, truncation and whether semantic checking was entered.
The report exposes no recovered AST, checked certificate or executable code.
Strict `compile`/`compile_with_profile` still return the first error and mint
an exact original-source certificate only after the complete input succeeds.

Recovery never grants successful acceptance. Contaminated atoms such as
`fooλbar` are discarded as a whole, with an E0002 span for the unsupported
scalar; their ASCII pieces are not joined. Declaration attempts reset failed
generic binder state. Structured blocks can report multiple malformed literals
or unexpected punctuation while advancing under a bound. Credible following
declaration headers remain available after erroneous types, `let`, `unsafe.call`
or `generic.call` payloads. Valid ordinary identifiers and strict parsing retain
their original behavior. Recovered instructions are never passed to the checker.

If lexical/syntax reports are clean, the unchanged strict compiler checks the
original text again. It retains the first current type/effect/ownership error;
this is not general semantic error recovery. Checker errors carry no speculative
fix-its. `semantic_checked` records entering that phase, not successful typing,
execution or qualification.

`analyze_module` selects the real module grammar only from an explicit
`ModuleSource` name/ID/import-route context. It performs local syntax and route
checks without minting module authority. A standalone report never gains module
semantics by recognizing a `module` prefix. `analyze_package` diagnoses supplied
units in sorted source-ID order, then enters the unchanged module graph compiler
only after clean reports. Actual source errors retain their owning local byte
spans; genuinely package-wide errors have no invented source owner.

Defaults are 32 diagnostics, 4,000,000 logical work units and 64 KiB retained
message/edit/record bytes. Configured ranges are 2–256 diagnostics, 1–16,000,000
work and 256 bytes–1 MiB retained data. R900 distinguishes exhausted or invalid
report budgets from ill-typed input, and `truncated` forbids treating a partial
report as complete. A terminal slot and byte reservation keep exhaustion
reportable. Package source labels share the pool; a source-less resource error
is used when the full actual owner label cannot fit. No identity is shortened or
manufactured to evade the budget.

Work charges include scans, token/identifier copies, recovery synchronization
and conservative reservations for strict rechecking. Optional repair work can
be omitted when insufficient budget remains. The existing frontend source,
token, nesting and checker limits remain separate. Report quotas are logical
retained-data/work bounds; they do not measure allocator overhead, stack/RSS,
CPU time or all temporary allocations inside the strict checker.

A compiler-produced repair currently covers only a single unambiguous missing
closer at real input EOF, with no earlier corruption or ambiguous delimiter
stack. The candidate edit must parse through the strict original-profile
grammar before being offered. A closing brace after an unterminated `#` comment
gets a preceding LF so it is not still commented out. Module repairs validate
the actual module grammar and supplied routes. Incomplete signatures/control
forms and multiple missing closers receive no invented code. Parsing a proposed
repair is not a promise that its repaired program is well-typed.

The CLI enables structured reporting explicitly:

```sh
khan/target/debug/khan check "$source_file" --diagnostics
```

The JSON record is `khan-diagnostic-report`, schema version 1, with half-open
UTF-8 byte spans. It reports semantic checking, truncation, work and diagnostics
with code/message/span/fix-it entries. Errors still exit unsuccessfully.
Successful reports have no errors and have entered semantic checking. The
command never executes source or applies edits. `run` refuses `--diagnostics`;
duplicate flags also fail. Normal `check` retains its existing first-error path.

Locked packages accept the same flag with their existing explicit workspace,
target/profile and lock contracts. Resolution and lock validation precede
reporting, input snapshots are checked before and after, and changed inputs
cannot produce an admitted report. `khan-package-diagnostic-report` contains
per-source reports plus source-less package-wide diagnostics. Neither report
format is publication or release evidence.

The [memory-only LSP](lsp.md) publishes multiple current compiler diagnostics
and offers versioned quick fixes only to clients announcing literal-action and
versioned-document-edit support. Original bytes map through UTF-16/CRLF
positions. Client-supplied diagnostics cannot grant arbitrary edits: URI,
version, exact snapshot hash, index and byte/range identity must match a
recomputed compiler report. Closed, invalid, unauthorized and stale documents
cannot supply fixes. Versioned workspace edits are returned for client review;
the server does not write or execute them.

Executed tests cover source/profile/code fidelity, intrablock recovery, binder
isolation, declaration synchronization, UTF-8 spans, comment EOF repairs,
module/package ownership and budgets, immutable locked inputs, UTF-16 editor
positions and stale/forged edit contexts. The separate foundation corpus tests
5,000 distinct normalized seeded programs across 50 families: 2,500 independently
checked reference executions and 2,500 asserted diagnostic failures. That is
local supported-subset coverage, not proof, complete language coverage, backend
qualification or completion of P001/P007. Broader semantic recovery, general
repair inference and all remaining original requirements stay open.

`tests/recovery_mutation.rs` adds a seeded malformed-input mutation corpus over a frozen subset of
that corpus (`tests/fixtures/recovery-corpus.json`, 250 programs, every case with family index 3 mod 20,
125 accepted and 125 rejected, with the selection and the manifest digest recorded in the fixture).
A fully specified xorshift64 generator applies token deletion, vocabulary insertion (including
non-ASCII, an unterminated string and `#`) and adjacent-token swap, and every fourth mutant stacks two further edits:
12,000 mutants. For each mutant the recovering analyzer is run twice and under a two-diagnostic cap and a tiny work cap, and compared
with the direct compiler: reports are identical across runs; the diagnostic count, retained work and fix-it
spans stay within the limits and on character boundaries; every code has the stable letters-then-digits shape;
truncation ends with `R900`; a count-capped report is a prefix of the full report; a source the compiler accepts is reported clean
and a rejected one is never reported clean; recovery never reports its first diagnostic after the direct
first error; and when syntax is clean the semantic phase returns the direct diagnostic unchanged. One difference is
intentional and fixed by the test: a zero-width end-of-tokens error is anchored by recovery at the real end of the source
(so an EOF repair can be offered) while the direct parser anchors it at the end of the last token. Mutants of rejected
programs are not claimed to be recovered into the same set of diagnostics as the direct parser (recovery deliberately
re-synchronizes at declaration boundaries). Local coverage only; not a proof of recovery completeness.
