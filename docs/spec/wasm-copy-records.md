---
normative: true
language_profile: data-types-experiment-0
date: 2026-10-11
---

# Internal Copy records in WebAssembly

The standalone and authorized module/package data profile emits real Wasm through the production LLVM/Clang
route. The production Node loader and Worker execute record constructors, field
access, nested/empty records, generic helpers, calls, joins and loops. JavaScript
entry points remain supported scalar signatures. Public record arguments/results,
borrowed views, Wasm ownership proofs and browser qualification remain open.

## Schema 2 and physical exports

The sidecar has schema_version 2, kind khan-web-package, experimental true and
abi_version copy-records-wasm-0. Its mandatory language_profile is
data-types-experiment-0. resource_mode is exactly none or buffer-i64-v0. The
embedded khan.abi custom section uses kind khan-wasm-abi and the same semantic
schema/profile/type/function data, without a self-referential module path/digest.

Default exports select declared eligible wrappers with zero or one scalar result
and scalar arguments. Record/resource interfaces and internal multiple-result
helpers stay physically hidden. Explicit unsupported aggregate selection is B008
before output installation; inferred/private interfaces cannot acquire public
eligibility. For locked schema-v4 packages, selection is restricted to the
root's eligible public concrete functions and ordinary main; imported functions,
private helpers, aggregate/resource interfaces, multiple-result helpers and
generic instances remain hidden. Alias selection cannot duplicate the same
physical function.

The loader validates actual Wasm import/export signatures, memory/table maxima,
start-section absence and exact function maps before instantiation. Every schema2
function export must be declared, scalar and callable; extra/aliased helper or
imported-function exports are rejected. Memory and immutable i32 __heap_base are
the permitted nonfunction support exports. No raw instance or memory view is
exposed by the call wrapper.

Schema1 scalar-wasm-0 and resource-wasm-0 keep their own existing contracts,
including legacy scalar fixtures without an embedded record. Schema2 always
requires exactly one bounded embedded record. Relabeling an unchanged module as
schema1, deleting fields or substituting a sidecar cannot downgrade its contract.

## Canonical type descriptors

The types array contains the six primitive identities and admitted record
descriptors, strictly sorted by unique 64-character lowercase SHA-256 ID.
Primitive entries contain id, kind primitive and name. Record entries contain
id, kind record, identity and ordered fields. Identity contains source_sha256,
declaration and ordered arguments referencing descriptor IDs; each field has
name and type. No arena index or caller-supplied Copy boolean is accepted.

Canonical hashing uses the implemented ground-type version1 byte protocol:
khan-ground-type, NUL, v1, NUL, followed by an explicit kind tag. Primitives add
their stable tag0..5. Records add the source digest bytes, u64 little-endian
length-framed UTF-8 declaration, argument count and child hashes, then ordered
field count and length-framed UTF-8 names/child hashes. Table order and invocation
IDs do not enter type identity. Generic record applications reuse this exact
schema and version1 ground hash: arguments contain ordered grounded descriptor
IDs, and fields contain the substituted ground layout. Nested and phantom
arguments are retained. The backend consumes ground descriptors; no symbolic
constructor arena, template or runtime dictionary crosses the Wasm boundary.
JavaScript independently recomputes every hash before instantiation; malformed labels/graphs cannot merely declare valid IDs.

The standalone contract bounds descriptors to4,096 nodes,65,536 argument/field
edges and1MiB encoded metadata. Declaration names are ASCII identifiers of at
most256 bytes; fields use ASCII identifier characters plus dots, also at most256.
These producer rules are narrower than general raw-context UTF-8 identity labels.
Duplicate primitive names/IDs/nominal identities/field names, dangling references,
cycles and unsupported
families fail. Iterative graph validation derives Copy from actual payloads;
Buffer<i64> is valid primitive metadata but cannot be a Copy record field.

Descriptor identity, field order, arguments and source labels match embedded and
sidecar data semantically, independently of JSON object-key order. Function maps,
language profile and resource mode also match exactly. Memory/resource grants
may narrow existing ceilings; they cannot enlarge them or rewrite type/function
identity. Actual module declarations must fit narrowed memory/table grants.

## Snapshot, resource and execution boundaries

Schema2 metadata is snapshotted as bounded plain data before asynchronous digest
work. Sparse/accessor arrays and oversized inputs reject before visiting their
elements. Owned module bytes are copied before asynchronous hashing. Mutating
the caller's inputs during hashing cannot change the accepted contract or bytes.

resource_mode none rejects resource budgets/imports. buffer-i64-v0 requires
positive max_resource_bytes and max_resource_handles and uses the existing
private generation-checked Buffer runtime. Budgets may narrow16MiB/4,096 ceilings.
Record storage is LLVM SSA/linear-memory stack storage, not a new public resource
handle or host heap adapter. Mixed record/buffer programs keep verified ownership
and cleanup; traps, output failures and disposal poison/release existing resources.

The same metadata/binary checks run inside production Workers. Actual Node tests
exercise scalar field projections, internal buffers, callback reentry/poisoning,
resource grant isolation and termination/deadlines of an infinite record loop.
These are real Wasm-engine and Worker observations, not a CPU model substitution.
Direct loader execution still has no instruction-fuel/hard CPU deadline; Worker
scheduling does not establish process-wide memory or confidential erasure bounds.

## Production and trust limits

Wasm builds retain LLVM `-O2` and explicitly pass Clang `--no-wasm-opt`, whose
[official driver reference](https://clang.llvm.org/docs/ClangCommandLineReference.html#cmdoption-clang-wasm-opt)
documents control of the separate Wasm optimizer. The pinned local driver would
otherwise invoke Binaryen after linking and merge equivalent exported wrappers.
The actual constructor regression retains both a true-valued Box projection and
a true-valued Pair projection as distinct physical functions. Loader rejection
of duplicate physical mappings remains enforced; this compiler fix controls the
tool stages rather than broadening that ABI policy.

Producer JSON is streamed with byte charging before append/copy. The ABI payload
reserves512 bytes from1MiB for the sidecar envelope, limits the Data basename to
255 bytes with the existing ASCII letter/digit/underscore/dot/hyphen path rule,
and checks complete sidecar size before installing the Wasm output.
The artifact cap remains8MiB and memory ceiling16MiB. Native descriptor expansion
admission is conservative and is not an exact Wasm stack/layout or RSS contract.

Canonical hashes and embedded agreement provide self-consistency for owned,
hashed bytes. They do not authenticate a producer, reconstruct source witnesses,
verify arbitrary instruction-body ownership or prove the advertised feature set.
Trusted compiler artifacts and authenticated manifest/digest provenance remain
required for general distribution. Wasm engine validation remains separate from
the bounded declaration reader.

The original43-case conformance corpus is unchanged. A separate frozen20-case
Copy-record corpus exercises check/reference/native/Wasm, with independently
specified scalar outputs and static diagnostic families. Invalid sources have
reject-only check cells; they do not become simulated runtime passes.

Locked schema-v4 package fixtures also execute the original Point module graph
through reference, native LLVM, the production Node loader and an actual Worker,
with exact output `2\n5\n`. Their physical exports contain only the selected
root scalar wrappers and entry. These local checks do not qualify distribution
or browser/device platforms.

Actual private v4 constructor-package fixtures also execute imported Box[i64],
Box[bool] and Box[Box[i64]] through reference, native LLVM and the production
Wasm loader with exact output `42\ntrue\n13\n`. The three record descriptors
retain original declaration/source identity and ordered argument IDs; physical
function exports contain only main. This extends the internal Copy-record
experiment and retains scalar-only host entry points.

Data editors, general module/package distribution, owning aggregates,
variants, Unicode text/bytes, shared families, public foreign adapters, GPU and
all cross-target/browser/MLIR/qualification work remain required. This schema2
stage enables internal Copy records only and performs no publication.
