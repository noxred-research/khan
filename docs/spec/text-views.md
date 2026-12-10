---
normative: true
language_profile: text-views-experiment-0
date: 2026-10-11
---

# Private lexical Text and Bytes views

This separately selected source/reference experiment extends the canonical
Text/Bytes, record, generic and authorized-module pipeline. Existing profiles
keep their namespaces and contracts. The default backend routes admit no native,
Wasm, GPU, C, constant, JIT/editor or package contract, including empty programs.
Standalone source can explicitly select the separate experimental
[native or schema-6 Wasm view contract](native-views.md); neither widens old routes.
Public returned loans and general region binders remain separate required work.

`text.slice.with { body }` and `bytes.slice.with { body }` mirror existing
compiler-understood `field.with` projections. Input stack operands, from lowest
to highest, are the receiver, i64 start and i64 end. The body receives an
immutable, noncopy projection of the half-open byte range, retaining the exact
Text/Bytes family and original allocation/path permission. No payload is copied
or allocated. Named origins stay live; temporary origins end after the body.

Negative, reversed and out-of-range offsets report TX101. Text endpoints must be
UTF8 scalar boundaries (TX103); Bytes permits arbitrary octet endpoints. Text
validity was established by its original construction. Empty and end ranges are
valid. Nested ranges compose checked offsets against the same original payload.
Byte/scalar reads, printing and explicit copies address only the selected extent.
NUL survives output; no normalization or grapheme-boundary promise is introduced.

The typed KIR begin/end instructions and sealed ownership projection introduce
and end a shared loan and lexical region. Source/type checking does not grant
independent ownership. The loan prevents overlapping origin movement, drop,
conversion or mutation; authenticated disjoint record siblings remain usable.
Shared `in` calls may read the projection. Taking it, granting exclusive access,
packing it, binding it as an owner, or returning/leaving it on the body stack is
rejected. An explicit independent copy may leave the scope as an owner. Borrowed
view extent and permission survive nested calls and control flow. Code omitted
after a trap still replays the same ownership transitions and may not bypass them.

Owning payload reservations retain their existing heap accounting. Borrowed
control objects add no owning heap/drop event. Their shared per-invocation
counter permits at most `RunLimits.max_stack_values` active objects, each bounded
by256 logical metadata bytes; checked size/count arithmetic and scope/error
drops enforce this allowance. Nested calls share it. Metadata exhaustion reports
R105. View construction charges one unit in the existing invocation step ledger;
scans/output/copies charge actual selected bytes. Existing stack, call-frame,
source, verification, payload and output limits remain active. These logical
bounds do not constitute a process-memory sandbox.

Normal and failed paths retain initialized-owner cleanup in the established
ownership-event order. A bounds failure restores a popped older temporary guard
before outer terminal cleanup. View controls end before their origin is retired.
Old Buffer/Text/mixed record minimum heap thresholds are compared against a
separately linked actual production library and remain unchanged.

[Actual source tests](../../tests/text_views.rs) cover Unicode/bytes/NUL/empty and
nested ranges, no-copy heap and selected-work controls, generic/unused/module
provenance, private fields, partial siblings, branches/loops, escapes and
permission conflicts, raw AST/KIR/profile mutations, cleanup, quota reuse and
real CLI non-admission on the default routes. This private slice contributes to
P001-T04/P003-T01 and K004; it is not whole Text/Bytes or memory-safety
qualification. Complete native qualification, browser-qualified Wasm views,
package views, general regions/returned loans, static/persistent views,
sharing, recoverable errors, other required operations, pinned graphemes and
rich C/JS adapters remain required.

The separate `text-views-variants-experiment-0` profile admits standalone
reference execution with generic Copy constructors and nested owning sums.
[Composition controls](../../tests/views_generic_nested_composition.rs),
[guard and layout controls](../../tests/views_composition_recovery.rs) and
[independent source controls](../../tests/views_composition_independent.rs)
verify the combined contract. This does not enable module/package artifacts or
the default backend routes. The separate native contract admits a bounded
standalone subset explicitly. Existing profile names and enum ordinals remain
unchanged.
