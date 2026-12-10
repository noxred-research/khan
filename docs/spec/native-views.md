---
normative: true
native_contract: lexical-octets-native-v1
language_profiles:
  - text-views-experiment-0
  - text-views-variants-experiment-0
date: 2026-10-11
---

# Explicit standalone native lexical octet views

`lexical-octets-native-v1` is a separately selected, experimental standalone
LLVM contract. It does not extend `octets-native-0`, the old descriptor schemas,
or the authority of either source profile. Selecting a view language profile
alone does not enable native artifacts. The original LLVM routes continue to
reject views and combined owning variants.

The contract accepts original checked standalone source under
`text-views-experiment-0` or `text-views-variants-experiment-0`. It lowers through
sealed, verified KIR, including the canonical lexical begin/end instructions
and source permission checks. It rejects package-bound source and foreign calls.

## Selection

For an executable:

```sh
khan build main.kh \
  --language-profile text-views-experiment-0 \
  --native-contract lexical-octets-native-v1 \
  --experimental-llvm -o main
```

For LLVM output, replace `--experimental-llvm` with `--emit llvm`. For generic
or nested owning variants, select `text-views-variants-experiment-0` instead.
Neither selection changes the reference evaluator's limits or accounting.

The native flag is accepted only by standalone `build`, with executable LLVM
selection or LLVM emission. It cannot combine with `--target`, MLIR or C
emission, or `--link-c`. Package commands and the REPL do not accept this flag.
The native selection grants no Wasm, GPU, package/manifest/lock, checked-JIT,
editor execution, Worker/loader or public C adapter authority. Wasm requires the
separate explicit contract below. Private runtime test calls do not establish a
public aggregate C ABI.

## Borrowed extents

Source forms and permission rules remain those of the lexical view experiments:

```khan profile=text-views-experiment-0
fn count(in t Text)->i64 effects [trap] { t text.scalars }
fn main() effects [allocation trap host-io] {
  "İ😀\0" let t
  t 2 6 text.slice.with { count println }
  t text.len println
}
```

```output
1
7
```

The receiver, start and end form a half-open byte range. A Text view requires
UTF-8 scalar boundaries; a Bytes view permits arbitrary octet boundaries.
Negative, reversed or out-of-range extents report `TX101`. Invalid Text
endpoints report `TX103`. Empty extents and an endpoint at the allocation end
are valid. Printing preserves NUL and exact selected UTF-8 bytes; it does not
normalize text or promise grapheme boundaries.

A view retains the exact Text/Bytes family, original owner generation, selected
extent and lexical ancestry. Nested extents compose onto the same original
allocation. Construction does not copy payload bytes or create an owning handle.
Shared `in` calls preserve the selected extent. Reads, printing and explicit
copies operate only within that extent. Strict decoding of an explicit Bytes
copy retains `TX102` byte-offset semantics.

The view is immutable and non-owning. It cannot escape its lexical scope, become
an owned binding or aggregate member, cross a `take`/exclusive boundary, or be
returned as a loan. An explicit independent copy can leave the scope as an owner
and incurs the usual payload and owner charges. Named origins remain live;
temporary origins are cleaned up after the lexical body.

An active lease prevents origin move, drop, conversion and overlapping partial
record transfers. Authenticated disjoint record siblings remain usable. Child
views end before their ancestors. Stale tokens, wrong families, forged tokens,
ancestor-first termination and use through owned-only helpers fail with `R106`.
Origin generations and allocations cannot be reused while leases remain live.

## Private runtime boundary

The producer registers a distinct view-enabled context using the private helper
`khan_partial_types_register_views_v1`. Its arguments are the immutable typed v2
descriptor pointer and length, followed by payload-byte, owner, active-view and
cumulative-work ceilings; it returns the context token. A context registered
through `khan_partial_types_register_v1` or `khan_partial_types_register_v2`
cannot issue views or upgrade to the new context.

`khan_octets_view_begin_v1(token, family, start, end)` authenticates an owner or
parent view, checks bounds and scalar boundaries, then publishes a view token.
`khan_octets_view_end_v1(token)` ends an authenticated child-free view. The
versioned view read/copy/print helpers accept authenticated owners or views while
retaining selected extents:

- `khan_octets_view_len_v1` and `khan_octets_view_byte_v1`;
- `khan_octets_view_scalars_v1` and `khan_octets_view_scalar_v1`;
- `khan_octets_view_copy_v1` and `khan_octets_view_print_v1`.

These are compiler/runtime implementation interfaces, not user C declarations.
Existing owned helper names still reject view tokens. Views use the shared
generation/slot issuer with a distinct non-owner payload family. A view token
cannot authenticate as a numeric/octet owner or record member, or authorize
move, installation, conversion or destruction. Descriptor v2 retains its
existing typed membership rules; it acquires no public sum or view schema.

The new layout identity uses a new hash domain and binds exact source bytes,
source profile, typed descriptor, helper declarations, selected limits and
emitted code. It does not reinterpret old descriptor/layout identities.

## Owning variants and storage boundaries

The combined profile supports generic Copy parameters, nested owning sums,
record payloads, calls with runtime-selected cases, returned owning sums and
case changes across control-flow edges. Its private carrier contains an active
`i32` tag and one typed slot per case. Only the selected payload is initialized,
extracted, renewed or destroyed. Tag checks protect extraction and switches.
Carrier transfers copy metadata/tokens, not the owned payload bytes.

Scalar and record payloads retain typed runtime membership. Placeholder
descriptor rows used for sum layout are not passed as runtime sum/owner
authority. This carrier is not a public aggregate ABI.

Records containing sums are rejected with `NV003`; wrapping such a record in
another aggregate does not grant storage authority. Type products, nesting and
function frame/scratch admission remain bounded. Exceeding the native storage
model reports `NV004`.

## Limits and terminal cleanup

Standalone builds may narrow these independent limits:

| CLI ceiling | Default and maximum | Unit |
| --- | ---: | --- |
| `--native-view-heap-bytes` | 16777216 | Live owning payload bytes |
| `--native-view-owners` | 4096 | Live owning handles |
| `--native-view-controls` | 1024 | Active view controls |
| `--native-view-work` | 262144 | Cumulative native work |

Ceiling options require the explicit contract flag. View controls must be
positive; payload, owner and work ceilings may be zero. Values exceeding fixed
ceilings or zero view controls fail producer admission with `NV002`. Selecting
the contract with a non-view profile or without original standalone source
authority fails with `NV001`.

Payload and owner exhaustion, or active-view metadata exhaustion, reports
`R105`. View metadata is separate from payload bytes and live owners, and shares
the fixed issuer capacity. Failed operations consume bounded cumulative work
without publishing a token, lease or ownership event. Native instructions and
terminators charge the shared octet work ledger through `khan_views_tick_v1`;
selected scans, output and copies also charge their work. Exhaustion reports
`R100`. The selected work ceiling narrows the instruction/octet ledger, not the
separate bounded ownership-transaction budget; it is not an elapsed-time limit.
Calls use `khan_views_enter_v1`/`khan_views_leave_v1` to enforce the
128-frame guard (`R101`); increasing the host thread stack is not a substitute.

| Storage admission model | Maximum | Unit |
| --- | ---: | --- |
| Type product | 4096 | Logical bytes |
| Type nesting | 64 | Depth |
| Function frame/scratch | 8192 | Logical bytes |

These are logical admission models, not measured physical stack, process heap,
elapsed-time or operating-system sandbox limits. Raw pointers at the private
native boundary still require readable caller-supplied storage. No physical
process sandbox or whole-program safety qualification is implied.

Normal completion and traps end child views before ancestors, without allocating
during terminal drain, then destroy initialized owners in the established
deterministic cleanup order. Views add no payload-release event. Returned owning
entry values are destroyed by the standalone entry wrapper. Native Text/Bytes
release units are actual payload byte lengths; they do not include the reference
evaluator's 192-byte owning control reservation. Native and reference release
oracles must therefore remain separate.

## Regression surface and non-grants

[Production regressions](../../tests/native_views.rs) compile source with the
actual CLI, link the production runtime and execute native artifacts. Linked
observers check live payload bytes, owning handles, partial roots, trace overflow
and exact payload-release order on successful and failing paths. Low-budget
Unicode and nested Bytes cases distinguish views from explicit copies. A
timeout-bounded instruction-free infinite loop checks terminator work exhaustion;
the harness kills and reaps a native child that exceeds the wall-time bound.
Separate C controls exercise legacy-context separation and invalid token transitions;
they do not establish public C support.

This contract is an experimental standalone native slice, not full Text/Bytes,
view, memory-safety or backend qualification. General regions and returned loans,
static/persistent views, sharing, recoverable errors, records containing sums,
Wasm/Worker/loader adapters, package authority and public C/JIT adapters remain
outside its admitted boundary.

## Separate standalone Wasm contract

`lexical-octets-wasm-v1` uses schema 6. It accepts the same original checked
standalone view profiles through verified KIR, not by reinterpreting schemas
1–5 or enabling package/module/C/JIT/GPU routes.

```sh
khan build main.kh --target wasm32-web \
  --language-profile text-views-variants-experiment-0 \
  --wasm-contract lexical-octets-wasm-v1 -o main.wasm
```

`--emit llvm` emits the actual selected Wasm LLVM instead. Optional
`--wasm-view-heap-bytes`, `--wasm-view-owners`, `--wasm-view-controls` and
`--wasm-view-work` select fixed upper bounds of 16777216, 4096, 1024 and 262144,
respectively. Heap, owner and work ceilings may be zero; controls must be
positive. These ceilings are exact embedded/sidecar grants, not loader-adjustable
reinterpretations. Exhausted lexical work reports `R100`; resource/control
capacity reports `R105`.

The ABI uses `lexical-extents-active-tag-product-v1`. Its full canonical type
graph includes generic/nested sum declarations and ordered active cases.
The loader independently validates canonical identities, graph depth and
bounded carrier products, derives payload-only placeholder rows, and checks
the exact Wasm32 KPT2 layout digest. Placeholder rows represent neither source
sums nor runtime sum authority. The LLVM carrier stores the tag plus one typed
cell for each payload. Only the active case transfers or drops.
Records directly containing sums remain rejected with `NV003`.

Public wrappers expose only scalar parameters and at most one scalar result.
Zero-input `main` with aggregate outputs instead uses a void terminal wrapper
that drops the actual initialized active outputs. Internal helper interfaces
retain their typed LLVM representation; no public JS owner, view or aggregate
adapter is granted.

The distinct view helper namespace authenticates instance-private monotonically
issued view generations, origin generations, exact families and nested extents.
Borrowing allocates control metadata but never copies payload bytes or adds an
owning handle. Parent termination requires all children to end. Origin movement,
conversion, drop and overlapping transactional transfer reject while leases
remain active; authenticated disjoint siblings remain usable. UTF-8 endpoints,
selected byte/scalar accesses and explicit copies preserve `TX101`/`TX103`.
Stale, forged, foreign, relabelled and owned-only use of view tokens rejects
with `R106`.

Instruction and terminator ticks share cumulative lexical fuel with selected
read/scan/copy/output and Bytes decoding work. UTF-8 validation/decoding reserves
two units per payload byte before changing the owned value's family. This
reservation is separate from the lower-level octet work ledger; exhaustion
preserves the original Bytes owner. Even an instruction-free source loop exhausts fuel.
Traps and callback failures poison the loader and drain leases before owning
resources. Normal scope cleanup retains the established ownership release
order. `snapshot()` reports remaining work and active views without exposing
tokens or storage.

`instantiatePackage` and the existing Worker scheduler select this contract
directly. Permanent regressions are `tests/lexical_wasm.rs` and
`web/test/lexical-wasm.test.mjs`; the Rust test emits actual compiler artifacts
for direct/Node Worker behavioral checks. Node execution is not browser
qualification, and this contract is not whole-task or memory-safety
qualification. Historical native-view conformance evidence remains frozen;
new Wasm evidence belongs to a separately selected corpus.
