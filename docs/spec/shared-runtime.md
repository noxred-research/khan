---
normative: false
status: implemented-component-scoped-local-evidence
date: 2026-10-15
---

# Typed native shared ownership runtime component

`runtime/shared_ownership.rs` implements a typed Rust component for the proposed
P003-T02/T04 reference-count lifecycle. Calling this component does **not** itself
enable Khan `LocalShared`, `LocalWeak`, `AtomicShared`, or `AtomicWeak` source
syntax. The separate original-source
[sharing profile](shared-ownership.md#18-private-executable-source-sharing) now
admits its selected reference/native/MLIR/checked-ORC/Wasm/package routes through
independent compiler and runtime contracts. That authority does not come from
these host APIs and does not extend to source CPU task/channel publication.
This component alone completes neither P003 nor an ADR or backend qualification,
and it does not prove concurrency correctness. Verification results belong in
the parent evidence ledger, not in this implementation description.

## Library integration

The native library integrates these declarations in `khan/src/lib.rs`:

```rust
#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
#[path = "../runtime/shared_ownership.rs"]
pub mod shared_runtime;
#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
#[path = "../runtime/shared_payload.rs"]
pub mod shared_payload;
```

No evaluator, buffer runtime, returned-loan runtime, C ABI, or code-generator
integration is supplied by this component. The standalone file uses only `std`
and can be compiled directly as a Rust test module or library.

The same file declares the sub-module `shared_runtime::region`
(`runtime/region_arena.rs`): single-threaded region arenas, arena-to-heap
promotion and audited unsafe capabilities, specified in
[region-arenas.md](region-arenas.md). `Payload::promote` in `shared_payload` is
the closed-carrier half of that promotion.

## Closed owned payload carriers

`shared_payload` is a separate concrete host-storage component. It owns scalar
values, `String`, `Vec<u8>`, `Vec<i64>`, ordered records, active variants and affine shared
edges. It supplies real owned storage, not a source owner certificate, serialized
handle or native target ABI. The native-only `shared_payload_adapter` connects
validated compiler descriptors to these actual host carriers. Original-source
execution is admitted separately by the [sharing profile](shared-ownership.md#18-private-executable-source-sharing);
the adapter itself grants no executable authority.

`LocalPayload` is thread-confined. `TransferPayload` contains only actual
Send + Sync immutable Rust storage. The concrete strong/weak pairs are
`LocalStrong`/`LocalWeak`, `AtomicLocalStrong`/`AtomicLocalWeak`, and
`AtomicStrong`/`AtomicWeak`. Atomic-local handles use atomic lifetime counts but
still contain confined storage; their counters grant no thread capability.
Local carriers can directly own qualified transferable atomic edges without
retaining them or converting their family.

`PayloadType` supplies exact storage schemas. Scalar, text and byte schemas
have intrinsic kind identity. Constructed record, variant and shared schemas
have generative retained identities, not structural interning or source nominal
identity. Aggregate construction checks immediate field identities against the
retained schema; it does not clone or traverse owned descendants. No pointer
address is exposed or persisted as a type identity. Schema metadata uses one flat
arena with indexed internal links, so recursive semantic edges do not form owning
metadata cycles or recursively expand the descriptor graph. Existing host schema
constructors retain their exact child identities through the same arena representation.

`shared_payload_adapter::adapt(context, root, AdapterLimits)` authenticates the
incoming `TypeId` through its `TypeContext` before allocating or following edges.
It reuses validated recursive semantics and adapts only the reachable closure,
including nominal ground arguments and inactive variant arms. `BufferI64` uses
a distinct owned Buffer leaf, never a scalar or Copy interpretation. Supported
primitives retain intrinsic scalar identity, without inventing a source Unit primitive.
Owned Text/Bytes/Buffers, records, tagged unions, all four strong/weak descriptors and all
four intrinsic upgrade/unwrap outcomes use the existing real payload storage.
Outcome adaptation synthesizes exact strong-handle arms even when the input table
has no separate strong descriptor. Within one adaptation, roots, fields and payload
links preserve exact identities. Constructed schemas from separate calls remain
generative and mismatched, even for the same context; reuse borrowed child views
rather than adapting each child separately.

`field_types` returns a borrowed `FieldTypes` view; `shared_payload_type` returns
a borrowed `PayloadTypeRef`. Field lookup, iteration and identity comparison neither
allocate nor retain. Explicit `to_owned` retains metadata only. Adapter limits
default to 4,096 nodes, 65,536 edges/variant arms, 1 MiB logical metadata and
1,000,000 work units. Checked charges cover traversal, synthesized nodes, staging,
capacity allowances and runtime graph admission before allocation/publication.
Exhaustion rejects the whole adaptation, not a partial or truncated schema.
Indexed metadata teardown stays flat and allocation-free after the final retain.

A trusted host can construct `Node { value: I64, weakSelf: AtomicWeak<Node> }`
with its exact typed empty weak, publish an `AtomicStrong` across a Rust thread,
extract the actual fields and observe weak death. A local weak field instead
keeps the carrier nontransferable. This adapter supplies no source witness,
authenticated declaration origin, ownership certificate or descriptor-generated
target layout. Legacy/raw-descriptor consumers continue rejecting shared
descriptors. The original-source reference, native, checked ORC and package
routes have separate admission; calling these host APIs does not grant it.

`Payload::{scalar,text,bytes,buffer_i64,record,variant,edge}` consume initialized values.
Rejected destructive operations return the original input in `Rejected<T>`,
with an `Error` describing admission, allocation, type or uniqueness failure.
Immutable `view()` projections borrow the originating owner. `into_fields`
returns the existing owned field vector; `into_leaf` moves out actual leaf
storage. Strong `new` and `try_unwrap` check receiving limits before allocation
or the unique strong-count claim. A failed unwrap returns the identical incoming
strong obligation. No implicit Clone/Copy operation creates payload counts.

Primitive carrier construction keeps scalar/text/byte/Buffer storage inline and
adds no allocation to an already-owned input. Sharing it adds one typed host control
allocation. Aggregates and shared edges reserve their boxed continuation storage
before publication. Cached logical sizes and retained schema identities avoid
quadratic descendant copying during deep construction.

Buffer construction and reserved shells charge checked vector capacity times
`size_of::<i64>()`, plus carrier metadata. Destructive extraction and rejected
construction preserve the original vector allocation and capacity.
`PayloadRef::buffer_i64` returns only an immutable slice; it grants no owner,
mutation or source-thread publication authority.

Final release closes upgrades before destruction. Crate-private retirement
guards retain the single implicit weak while the closed carrier drains children
in reverse initialized order. Preallocated parent continuations make payload
and schema teardown iterative and allocation-free. Qualified atomic edges in a
confined carrier cross only one engine boundary: transferable graphs cannot
contain confined edges. Arbitrary Rust `T::drop` in the generic host API below
does not acquire this closed-carrier bounded-teardown guarantee.

`Limits` defaults to 1,000,000 owned nodes, 64 MiB of logical owned-storage bytes
and 1,000,000 logical type nodes. Bytes include owned capacities and component
metadata, not allocator RSS, shared pointees or a process-wide heap quota.
Schema traversal, checked sizes and fallible staging precede ownership commits.
Schemas and Rust thread traits establish only this host component's storage
invariants, not Khan source capabilities, canonical exported identities,
descriptor-generated target glue, user destructors or publication qualification.

## Generic host API and obligations

The four public generic types are distinct affine handles. No type implements
`Clone` or `Copy`. `LocalShared::new(T)` and `AtomicShared::new(T)` consume a
fully initialized Rust value and create one strong obligation plus one implicit
weak obligation. No handle exposes a raw constructor, mutable payload projection,
count-based mutation operation, conversion between families, or erased pointer.

Strong operations are `payload(&self) -> &T`, `retain(&self) -> Self`,
`downgrade(&self) -> Weak<T>`, `try_unwrap(self) -> Result<T, Self>`, and
`release(self)`. Weak operations are `empty()`, `retain(&self) -> Self`,
`upgrade(&self) -> Option<Strong<T>>`, and `release(self)`. Rust `Drop` performs
the same release as explicit consumption. Empty weak owns no allocation.

`payload` borrows the **originating** strong obligation. Rust prevents moving,
overwriting, releasing, or extracting that obligation while its payload borrow
is subsequently used. Another retained strong does not reparent that borrow.
Failed extraction returns the exact incoming pointer and count obligation:
there is no compensating retain/drop or replacement handle. Successful extraction
claims strong `1 -> 0`, moves the complete payload without allocation, and releases
the implicit weak. Existing weak handles then miss, even while the extracted
value is alive and mutable as an ordinary owned Rust value.

Each allocation contains strong/weak counters and `UnsafeCell<ManuallyDrop<T>>`.
The weak counter includes exactly one implicit obligation during the live and
retiring strong phases. The final strong transition closes upgrades **before**
invoking the payload destructor. The implicit weak persists until destruction or
extraction completes. The final weak transition deallocates control storage and
never invokes the payload destructor again. Safe typed handles cannot be fabricated
from addresses. Their counted ownership pins the actual allocation; address reuse
cannot produce a stale safe weak. A future token ABI would additionally need
authenticated allocation-generation provenance, not merely this private pointer.

Local handles carry a zero-sized `Rc<T>` locality marker, not an `Rc` allocation.
They are neither `Send` nor `Sync`, including empty weak handles. Counts use
`Cell<usize>`. Atomic counts use `AtomicUsize` with checked CAS increments:

| Event | Ordering |
|---|---|
| Strong retain, downgrade, weak retain | Initial load Relaxed; checked CAS success/failure Relaxed |
| Weak upgrade | Initial load Relaxed; nonzero checked CAS success Acquire, failure Relaxed |
| Ordinary strong release | `fetch_sub(1, Release)`; final transition performs an Acquire load of the terminal zero before destruction |
| Extraction | `compare_exchange(1, 0, AcqRel, Relaxed)` |
| Explicit/implicit weak release | `fetch_sub(1, Release)`; final transition performs an Acquire load of the terminal zero before deallocation |


The final load observes this thread's zero-valued release RMW and acquires the
preceding release sequence. The implicit weak pins the strong counter through
payload destruction. The final explicit/implicit weak owns control storage until
its zero acquisition completes. No count may resurrect after zero. This uses the
same acquisition alternative documented in Rust's `Arc` implementation for
ThreadSanitizer, which cannot observe standalone fences; both ordinary and
instrumented builds use the same production loads, without suppressions.
There is no increment using `fetch_add`, no temporary count above the ceiling,
and no transition from zero back to one. Production counters are `usize` and
`COUNT_LIMIT = 2^(COUNT_BITS-1)-1`, including the implicit weak. Supported builds
require 32/64-bit pointer width and pointer-width CPU atomics. This compile-time
hardware capability check is not backend or target memory-model qualification.
Test fixtures can privately lower a per-allocation ceiling before publication;
production code contains no override or test metadata.

Allocation uses the checked `Layout` of the complete statically sized block.
This avoids separate unchecked header/payload-offset arithmetic. The nonempty
header supports zero-sized payloads, and the combined layout preserves payload
alignment. Allocation failure occurs before block initialization/publication.
No allocation, result staging, or user callback occurs between a successful
extraction claim and its move-out/implicit release.

Overflow, null allocation, invalid layout, and a payload destructor unwind are
nonreturning process-abort paths. Diagnostics are best-effort static stderr bytes:
`reference-count-overflow`, `allocation-failure`, and `destructor-failure`.
Destructor unwind hits an abort guard; it cannot return to caller cleanup,
resume through `catch_unwind`, or retry the payload destructor. Rust may run its
own payload-field unwind glue before that guard aborts. No guarantee covers
remaining fields or other owners after abort. A panic-abort build may terminate
at Rust's panic handler before the runtime diagnostic. No fallible Khan
user-destructor feature is admitted by this Rust behavior.

Strong cycles and intentionally forgotten handles leak safely. Weak back-edges
permit payload destruction; outstanding weak handles can retain dead controls.
No collector, recursive-source-type admission, bounded shared-graph teardown,
GPU physical release, or asynchronous completion guarantee is supplied.

## Rust bounds are not source admission

Atomic strong **and weak** implement `Send` and `Sync` only when `T: Send + Sync`.
The restriction applies to empty and dead weak types. It prevents movement or
sharing of local handles, `Cell` payloads, and Sync-only/non-Send payloads across
Rust threads. Atomic-family values lacking these bounds can still be used
locally. External release/acquire publication (for example thread creation or
channels) remains required for cross-thread use.

These Rust bounds establish Rust thread-safety obligations, not Khan ground
capabilities, closed payload descriptors, or immutable source semantics.
An `&T` can permit Rust interior mutation through `Cell`, `RefCell`, `Mutex`,
`UnsafeCell`, atomics, or other wrappers. The generic constructor can also hold
Rust references with valid Rust lifetimes. Neither case automatically satisfies
SH-02/05 or admits borrowed, arena, recursive, or interior-mutability Khan payloads.
No invented `Freeze` trait or unsafe user marker grants Khan authority.

A trusted compiler integration must establish, independently:

1. Authenticated family and exact ground payload identity, executable layout,
   bounded descriptor validity, and allocator/destructor agreement.
2. Complete initialization, owned input transfer, no embedded scoped/arena loan,
   no outstanding access lease, and admitted payload permission semantics.
3. Exact structural Transfer **and** Share capability checks for atomic strong
   and weak, consistently in ground checking, generics, constructors and exports.
4. Immutable-only source payload projections. Interior-mutability and recursive
   indirection require their own reviewed semantic gate; Rust `Send + Sync`
   does not grant either feature.
5. Affine resource transitions for each retain, downgrade, upgrade outcome,
   extraction outcome, and cleanup; no optimizer-inserted implicit duplication.
6. Authentic caller-loan relation for a payload view, preserving the originating
   strong obligation. Rust's reference lifetime does not generate Khan witnesses.
7. Exact native source/capability/drop descriptors, lexical cleanup, selected CPU
   publication/model profile, allocation quotas, and terminal failure ABI.

Only after those seams exist can a native erased entry point be designed.
A numeric handle, pointer-sized placeholder, opaque C retain/release stub,
unchecked descriptor callback, or `Arc` pointer is not an admitted substitute.
Other native/Wasm/GPU/VM/web routes must reject until separately qualified.

## Scenario artifacts and commands

`runtime/shared_ownership_tests.rs` contains private small-ceiling fixtures and
consumer-visible value/lifetime checks. It covers both families' retain/drop,
weak phases, exact unwrap success/failure, empty weak, count boundaries,
zero-sized/overaligned payloads, weak self-edges, strong cycle leaks and forgetting.
Atomic fixtures include both directed upgrade/drop and unwrap/upgrade schedules,
128 actual unwrap/upgrade races holding the winning upgrade until extraction
completes, 64 final-release/fan-in repetitions with eight weak participants,
paused teardown with final explicit weak release, externally synchronized
publication, final destructor visibility, and Acquire upgrade visibility through
a Release count transition. Terminal child processes cover each increment kind,
live/dead weak overflow, two near-ceiling retain contenders, and destructor panic.
The destructor child checks one callback marker and absence of resumed caller
cleanup or catch continuation.

The fan-in fixture joins every upgrading thread before requiring dead weak
observations. Joining just one participant cannot establish zero while other
participants may still own successful upgrades. Actual sanitizer execution exposed
and corrected that fixture assumption.

On 2026-10-14, all 14 standalone component tests passed under ThreadSanitizer with
an instrumented standard library, including terminal child-process scenarios.
The selected experimental checker was Rust nightly `1.101.0`
(`d080e7dff1b0fc54541545252818f8cccf995d05`), LLVM23.1.1, on x86_64 Linux.
Both ordinary and optimized standalone sanitizer builds passed. Three
independently compiled public-consumer scenarios also passed against the exact
production component, including capability failures and actual allocation failure.
These observations do not qualify a source concurrency profile, cover all
schedules or establish an independent proof. Whole compiler integration remains
separate.

`tests/shared_runtime.rs` exercises the integrated public Rust module. It invokes
`rustc` for compile-pass controls and compile-fail capability, affinity,
immutable-access, pinned-borrow and raw-handle boundaries. A real test global
allocator returns null for the next runtime allocation in each family's child
process; no failed allocation publishes a successful handle.

Parent verification commands, from `khan/` after library integration:

```sh
ulimit -c 0
cargo test --lib shared_runtime::tests -- --test-threads=1
cargo test --test shared_runtime -- --test-threads=1
```

Independent standalone runtime smoke, with outputs in a private scratch directory:

```sh
scratch="$(mktemp -d /tmp/khan-shared-runtime.XXXXXX)"
ulimit -c 0
rustc --edition=2024 --test runtime/shared_ownership.rs -o "$scratch/shared-runtime-tests"
"$scratch/shared-runtime-tests" --test-threads=1
rustc --edition=2024 --crate-type=lib runtime/shared_ownership.rs -o "$scratch/libshared_runtime.rlib"
```

These tests are not executed by the implementation worker. Run them once after
integration and record actual outputs. Core dumps should be disabled by the
parent test runner for intentional abort children. Passing tests do not enumerate
all schedules, qualify all CPU targets, replace sanitizer/model-checker evidence,
or establish a proof of the unsafe implementation.
