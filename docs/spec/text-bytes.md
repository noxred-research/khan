---
normative: true
language_profile: text-bytes-experiment-0
date: 2026-10-11
---

# Experimental owned Text and Bytes

The explicitly selected `text-bytes-experiment-0` profile executes owned UTF-8
Text and arbitrary Bytes through the canonical parser, checked KIR, ownership
verifier and bounded reference runner. It includes the existing record, generic
and authorized module machinery. Old Legacy, RowEffects, AnnotatedGenerics and
Data profiles keep their existing identifier/type namespaces and do not admit
the new owned families or operations.

The [executable example](../../examples/text-bytes.kh) distinguishes byte length
from Unicode scalar count and copies a checked substring. From the workspace
root, using an already built CLI:

```sh
khan/target/debug/khan run khan/examples/text-bytes.kh --language-profile text-bytes-experiment-0
```

Its output is `9`, `4`, `128512`, `😀` and `İ`, each followed by a newline.
The explicit experimental native LLVM route now executes this profile under
the private `octets-native-0` contract. Standalone Wasm builds use the reviewed
`text-bytes-wasm-0` contract and schema-5 host runtime. MLIR, constant evaluation,
C adapters and JIT/editor sessions remain closed, including
programs with no octet instructions.

```sh
khan/target/debug/khan build khan/examples/text-bytes.kh --language-profile text-bytes-experiment-0 --experimental-llvm -o /tmp/khan-text-bytes
/tmp/khan-text-bytes
```

The executable returns the same example output. Native Text/Bytes leaves use
exact payload kinds within the existing token issuer and ownership-event heap.
Owning record transactions use KPT2/KPX2 descriptors and v2-only native imports;
old v1 descriptor/transaction imports reject the new format. UTF-8 decode errors
retain their byte offset, typed take/init/replace preserves leaf types, and
terminal cleanup drains initialized fields. This private layout is not a public
C string/aggregate ABI. Native payload/work quotas differ from the reference
metadata reservations and do not qualify physical execution time or memory.

```sh
khan/target/debug/khan build khan/examples/text-bytes.kh --language-profile text-bytes-experiment-0 --target wasm32-web -o /tmp/khan-text-bytes.wasm
```

Load the resulting module and `.web.json` through `web/wasm-runtime.mjs`, or
submit their copied bytes and metadata to `web/worker-runtime.mjs`. Output
requires an explicit callback. Public wrappers accept and return scalar values;
owned Text/Bytes and record values remain internal. Schema 5 binds the complete
canonical type graph, module digest, embedded ABI record, KPT2 layout digest,
exact helper signatures and private memory before initialization. Declaration
names preserve their exact Unicode spelling, including a leading BOM; duplicate
JSON keys and mismatched physical exports reject.

The instance shares a 16 MiB payload/4,096-handle budget across buffers and
octets, plus 4,096 roots and 1 MiB metadata/transaction ceilings. Octet work is
cumulative across calls (8,388,608 units), as is output (1 MiB). UTF-8 decode
keeps the original invalid-byte offset. Failed attempts charge work, callback
reentry rejects, and traps drain owners and poison the instance. Real Node
Worker tests cover copied transport, cancellation, deadlines and subsequent job
recovery. Browser and forced-termination destructor qualification remain open.

Private source packages select this profile through manifest schema 5 and
prepared lock version 6. Resolution captures source without executable storage
authority. Semantic preparation binds the verified KIR, complete type/layout
context, public export surface, compiler/target identity and requested limits
before installing a new lock/cache state. Invalid source may retain diagnostic
capture; compiler work/capacity failures propagate and never become successful
capture. Failed preparation preserves the previous state.

Reference, native LLVM and Wasm use `reference-text-bytes-0`, `octets-native-0`
and `text-bytes-wasm-0` respectively. Locked reference execution cannot request
more than its pinned 1,000,000 steps; smaller requested budgets remain valid.
Wrong source, profile, target, layout, runtime or limit records reject before
entry/output. MLIR and richer C/JS owner adapters remain unadmitted. See the
[source package contract](packages.md) for filesystem and installation limits.

## Literals and exact bytes

`"text"` creates an owned Text value. `b"bytes"` creates an owned Bytes value.
Both support `\"`, `\\`, `\0`, `\n`, `\r` and `\t`. Text supports a braced
Unicode scalar escape such as `\u{301}`; surrogates and values above U+10FFFF
reject. Bytes supports exactly two hexadecimal digits after `\x`; unescaped
non-ASCII bytes reject. Text source may contain ordinary non-ASCII UTF-8.
Unescaped newlines and malformed or unterminated escapes reject TX002.
Literal spans retain original source byte offsets. Decoding charges every
inspected scalar/escape before advancing or allocating, including bounded
diagnostic recovery. Editable AST payload growth is checked before KIR cloning.

Text has no normalization, implicit replacement or implicit grapheme indexing.
NUL is an ordinary byte/scalar and survives output and encoding. Bytes may
contain invalid UTF-8, including zero and 255. Text validity is established at
construction or checked decoding, not inferred from an arbitrary byte handle.

## Operations and ownership

Inputs below are listed from lowest to highest operand-stack position.

| Word | Input → output | Contract |
| --- | --- | --- |
| `text.len`, `bytes.len` | Owner → i64 | Read byte length. |
| `text.byte`, `bytes.get` | Owner, i64 index → i64 | Checked byte index; unsigned result 0..255. |
| `text.scalars` | Text → i64 | Count Unicode scalar values. |
| `text.scalar` | Text, i64 index → i64 | Checked scalar index; return its Unicode scalar integer. |
| `text.copy`, `bytes.copy` | Owner → new owner | Explicit independent same-kind storage. |
| `text.slice.copy`, `bytes.slice.copy` | Owner, i64 start, i64 end → new owner | Half-open byte range; Text endpoints must be scalar boundaries. |
| `text.encode` | Text → Bytes | Consume the actual owner move and reuse allocation. |
| `bytes.decode` | Bytes → Text | Consume the actual owner move; strict UTF-8 validation. |
| `text.print` | Text → | Write exact UTF-8 bytes, without a newline. |

Reads, copies and slice copies preserve named owners through scoped borrowing;
temporary receivers are cleaned up after the operation. `dup` and `over` cannot
copy an owner. `let`, `take` and owned results use the existing affine transfer
rules; `in`/`inout` parameters retain their declared loan permissions. Text and
Bytes keep distinct sealed ownership leaf types even though the private
reference storage shares the existing owner machinery with buffers.

Owned record construction, scoped projections, partial field take/init/replace
and generic constructors retain those exact leaf identities. Substituting Bytes
or Buffer for a Text field rejects before installation. Borrowed inputs cannot
be consumed or returned as owners. Normal and terminal cleanup release only
initialized storage in the existing ownership-event order.

Negative/out-of-range indexes and invalid ranges report TX101; splitting a Text
scalar reports TX103. Invalid UTF-8 decode reports TX102 and the original invalid
byte offset, without replacement. The preceding consuming move has already
committed; decode failure traps and cleans up that owner rather than restoring
its source binding. Prior output is retained.

Literal/copy allocation has an allocation effect; operations retain their trap
effect, and printing also requires host-io. Scan/copy/output work charges the
same invocation step ledger before traversal. Reference heap reservations charge
payload bytes plus 192 logical bytes per octet allocation for storage/handle
metadata; records have their existing additional accounting. Allocation,
output, stack/frame and source/verification budgets remain active. These logical
reservations are not physical process memory or timing bounds.

## Host boundary, evidence and continuation

The reference Rust `Value::Octets` carrier retains a sealed type/context identity
and exposes immutable bytes or valid text. Host-side cloning creates an
independent value; it is not source Copy. Foreign-context or wrong-kind arguments
reject before execution effects. This does not provide a public C/JS borrowed
string ABI or a returned-loan interface.

[Production source/runtime tests](../../tests/text_bytes.rs) include Unicode,
malformed bytes, ownership/partial records, generic/module provenance, quotas,
raw AST/KIR mutations and actual CLI profile gates. They retain compatibility
controls for old dotted names, nominal Text/Bytes and module aliases. Independent
review and frozen integrated checks remain scoped evidence, not whole-language
qualification.

The [combined active-variant reference profile](active-variants.md) now composes
owned Text/Bytes payloads with consuming matches and loop renewal. Its distinct
identity does not inherit this profile's backend or package contracts.

Still required: complete native/browser/package qualification, full active
variant semantics/storage, typed recoverable decode/error payloads, equality/order/hash,
concatenation/update, general/static/persistent views, pinned grapheme
segmentation, C-string and JS adapters, returned loans, sharing and the rest of
the original plans and ADRs. Everything remains private and local.

The separate [lexical view profiles](text-views.md) now provide scoped immutable
byte ranges through source/reference execution. Their borrowed extents retain
the original allocation and permission; they grant no artifact contract.
