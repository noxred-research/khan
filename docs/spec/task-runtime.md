# Typed native CPU task runtime

This component implements a native Rust host API for the task-runtime part of
PLAN-P003-T03. It does **not** implement Khan source task syntax, channels,
Transfer/Share capabilities, an erased ABI, a Worker scheduler, GPU jobs, or a
qualification claim. Source feature gates remain unchanged. Rust `Send` and
`Sync` are host constraints, not Khan type capabilities or proof of cross-layer
compiler support.

Implementation: `runtime/task_runtime.rs`. Public consumers:
`tests/task_runtime.rs`. Standalone boundary corpus:
`runtime/task_runtime_tests.rs`.

## Public API and bounds

- `scope(NonZeroUsize, body) -> ScopeReport<R>` creates a lexical native scope.
  Its higher-ranked body receives `&TaskScope<'scope, 'env>`.
- `TaskScope::spawn(input, run) -> Result<Task<'scope, R>, SpawnError<T>>`
  consumes one `T`; `run: FnOnce(T, Cancellation) -> R`.
  Input and closure require `Send + 'scope`; output requires `Send + 'env`,
  where `'env` is the enclosing scope's environment, not the fresh child scope.
  Borrowed host inputs and results borrowing that outer environment remain legal.
  A result cannot retain a task handle or other control tied to this fresh scope,
  including through a destructor-bearing aggregate. Otherwise abandoned-result
  teardown could retire a dependency before its enclosing destructor joins it.
  Rust checks these lifetime and exclusive/shared borrow constraints.
- `Task::join(self) -> TaskOutcome<R>` consumes its handle. Outcomes are
  `Completed(R)`, `Cancelled`, and `Panicked(PanicPayload)`.
- `TaskScope::cancellation()` returns the scope's cancellation token.
  `Cancellation::{new, cancel, is_cancelled, wait_cancelled}` implements a
  monotonic cooperative request. Cloning a token copies coordination authority,
  not payload ownership.
- `bounded_channel<T: Send>(NonZeroUsize, &Cancellation)` returns one
  `Sender<T>` and one `Receiver<T>`. Messages may borrow host data when Rust
  lifetimes permit it. No implicit `T: Clone`, retain, or copy occurs.
- `Sender::{send, try_send}` consumes one `T`. Success transfers it into the
  FIFO. Every returned `SendError<T>` contains the **same incoming `T`**.
  `Sender::fork()` explicitly duplicates an endpoint, not a message.
- `Receiver::{receive, try_receive}` requires `&mut self` and consumes the next
  FIFO owner. Neither receiver nor task handle implements `Clone` or `Copy`.

`SpawnFailure` distinguishes `Full`, `Cancelled`, `Closed`, and
`Thread(std::io::Error)`. `SpawnError<T>::input` returns the original input on
admission rejection and ordinary OS thread-creation failure. The closure is
consumed on every path; resources it captures follow Rust destruction rules.
An unwind from that closure's destructor is a panic, not an ordinary returned
spawn error. Allocation failure follows Rust allocator abort behavior.

## Admission, join, and lexical teardown

The scope limit bounds **admitted, unjoined tasks**, including completed tasks
whose result handles were dropped or forgotten. Admission never blocks. Each
successful affine join makes its slot reusable, only after the native child has
finished and its result has been taken. The registry has exactly the configured
number of slots; it does not accumulate completed jobs across joins.

The scope, not the result handle, owns native join obligations and result roots.
Dropping a task handle is nonblocking and does not release admission. Forgetting
one cannot detach a thread, release its host borrow, or leak its task result.
Rust `mem::forget` can still leak the small empty handle/coordination allocations;
this API is not a general defense against deliberate host memory leaks.

On every body exit, including panic:

1. Close admission and move the scope-owned jobs to the teardown list.
2. Request cooperative cancellation and wake associated channel operations.
3. Join **all** jobs before retiring any unclaimed result. This allows one child
   to consume another child's task handle during teardown without losing its
   result to an early discard.
4. Destroy every remaining result once. Record unobserved task panics and result
   cleanup panics separately. A caught result destructor panic does not skip
   subsequent jobs' cleanup.
5. Return `ScopeReport<R>` only after native threads finish.

`ScopeReport::body` preserves the body's value or original panic payload.
`unjoined_panics` counts child panic results not consumed by an explicit join.
`cleanup_panics` counts panics destroying unclaimed results. Inspect all three;
a successful body alone does not mean its children succeeded. A joined panic is
an observed child outcome, not a second unjoined failure. Child panic requests
fail-fast cancellation of siblings; cancellation is not rollback of their side
effects. `cancelled` records the request state just before routine teardown,
so a routine teardown request alone does not label a normal body cancelled.

Native code runs on `std::thread::Builder::spawn_scoped`, with
`std::thread::scope` providing the final lifetime backstop. This is not a thread
pool, work-stealing scheduler, or promised parallel speedup. Host scope objects
are borrowed by their body; nested independent scopes are allowed. This API does
not promise recursively spawning through a child-captured parent scope object.

An actual acyclic destructor-join reproduction returned a result containing an
earlier task handle. Ordered retirement consumed that dependency before the
enclosing result's destructor called `join`. The public output bound now rejects
fresh-scope controls in results at compilation; this does not depend on hidden
destructor dependency inference or a guessed cleanup order. Task handles may
still move into another running child's input and be joined during execution.

## Cancellation and progress

Cancellation never forcibly kills a native thread. A task not yet running user
code checks the request, destroys its input and closure, and publishes
`TaskOutcome::Cancelled`. Once user code begins, the closure owns the decision
how to observe cancellation. Its normal return remains `Completed(R)`, even if
a request races that return. A closure may use its own typed `R` to report
cooperative early exit; the runtime does not relabel or discard a valid result.
`wait_cancelled` blocks without polling. Noncooperating tasks, blocked host I/O,
and cyclic child joins can prevent scope return indefinitely. No deadline,
preemption, fairness, or progress guarantee applies to them.

Channels use a mutex/condition-variable wakeup gate shared with their supplied
cancellation token. Checking cancellation/channel predicates and entering a
wait happen under that same gate; cancel, send, receive, close, and disconnect
notify it. No timed polling or registration callback is needed. Associated
channels serialize their brief state transitions through the gate; unrelated
cancellation domains do not share it. No user closure or payload destructor runs
under channel locks. Test-only waiter counters and a separate observation
condition variable prove actual blocking before test actions, without sleeps or
production waiter-accounting overhead.

## FIFO, capacity, closure, and ownership

Capacity is positive; there is no zero-capacity rendezvous mode. Queued messages
never exceed capacity. FIFO order is **successful enqueue order**, linearized
under the wakeup gate, not a promise about racing producer invocation order or
waiting-producer fairness. A full blocking send retains its incoming owner until
space or a terminal outcome. It never publishes a partial message.

Send outcome precedence:

1. Receiver disconnected: `Disconnected`.
2. Explicit sender-side close: `Closed`.
3. Cancellation requested: `Cancelled`.
4. Free slot: transfer and succeed.
5. Full nonblocking operation: `Full`; otherwise wait and recheck.

`Sender::close()` is graceful and idempotent: reject future sends and wake all
waiters, but preserve already queued messages for FIFO consumption.
Dropping the last sender wakes receivers; they consume the remaining FIFO, then
return `ReceiveError::Disconnected`. Dropping one of several senders does not
close their shared channel.

Receive outcome precedence:

1. Explicit receiver close: `Closed`.
2. Cancellation requested: `Cancelled`, including when owners remain queued.
3. Nonempty FIFO: consume one owner.
4. Empty graceful-close FIFO: `Closed`.
5. Empty FIFO with no senders: `Disconnected`.
6. Empty nonblocking operation: `Empty`; otherwise wait and recheck.

`Receiver::close()` disconnects and removes the queue under locks, then destroys
queued owners outside locks exactly once. It is idempotent; receiver drop uses
the same path. Blocked senders wake and return their unchanged incoming owner.
Cancellation wakes operations but does not destroy queue contents inside
`cancel()`: queued owners stay rooted until receiver close/drop. A retained host
receiver can deliberately outlive a task scope; cancellation is not an implicit
channel destructor. A sender-side graceful close likewise retains queued owners
until consumed or the receiver closes. Every ordinary close/disconnect path
thus either consumes or destroys each queued owner once, with no dangling
blocked operation or implicit retain. Deliberately forgotten endpoints can leak
host allocations, as with standard Rust ownership containers.

## Panic and authority boundary

An input destructor panic or task closure panic becomes `Panicked` when Rust
unwinding is enabled. A destructor panic while discarding an unclaimed result
becomes a cleanup count and teardown continues. Ordinary channel operations
execute no user code under locks; receiver-close payload destructor unwinds only
after the queue is detached and senders notified. Rust queue destruction drops
remaining elements during unwinding. Double panic during destruction aborts,
as does `panic=abort`; neither is a recoverable task outcome. The runtime also
aborts if destroying a caught cleanup panic payload starts another unwind,
rather than skipping remaining jobs. Panic payloads returned to callers remain
ordinary caller-owned Rust values.

The component adds **no unsafe `Send`/`Sync` implementations**. Existing
`AtomicShared<T>`/`AtomicWeak<T>` can cross only when `T: Send + Sync`.
`LocalShared<T>`/`LocalWeak<T>` cannot cross spawn or channel boundaries.
Atomic ownership of `Cell<T>` or a nested local family also does not acquire
transfer authority. Moving atomic handles never grants mutable payload access:
`payload()` still returns an immutable borrow. A `Send` channel permits moving
an exclusive non-`Sync` host payload such as `Cell<T>`; that differs from sharing
an atomic shared owner's immutable payload across threads.

## Parent integration and checks

Export beside the existing shared runtime in `src/lib.rs`:

```rust
#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
#[path = "../runtime/task_runtime.rs"]
pub mod task_runtime;
```

Parent can run from repository root:

```sh
rustc --edition=2024 --test khan/runtime/task_runtime.rs -o /tmp/khan-task-runtime-tests
/tmp/khan-task-runtime-tests
cargo test --manifest-path khan/Cargo.toml --test task_runtime
cargo test --manifest-path khan/Cargo.toml --lib task_runtime::tests
```

The standalone corpus covers bounded admission/reuse, borrowed inputs,
dropped/forgotten handles, joined/unjoined child panics, body unwind, cleanup
panic, child-to-child join during teardown, cancellation versus valid returns,
FIFO transfer, failed-send identity/destruction, actual blocked send/receive
wakeup on capacity/closure/disconnect/cancel, queued-owner retirement, and
scope teardown waking channel operations. Public consumers execute atomic
strong/weak publication and standalone Rust programs. Rust compiler consumers
reject local families through both spawn and channels, non-shareable atomic
payloads, duplicate joins, moved sends, escaped handles/borrows, cloned affine
handles, and mutation through atomic payload access.

On 2026-10-14, all 16 standalone scenarios and five independently compiled public
consumer scenarios passed. The combined task/shared runtime suite passed all
30 scenarios in an optimized ThreadSanitizer build with an instrumented standard
library and no reports. The scoped receipt is
`NATIVE-RUNTIME-COMPONENTS-FINAL-SCOPED-RECEIPT.json` in the private recovery
evidence. Compiler capability integration, whole compiler builds and plan/ADR
qualification remain separate gates.

## Typed numeric atomic host consumers

The separate `cpu_atomic` Rust component integrates with this real task/channel
API and `shared_runtime::AtomicShared`. It provides process `Atomic<T>` and
confined `ThreadAtomic<T>` for i32/i64/bool; ordinary Rust type checking rejects
publishing confined cells even through nested shared/weak wrappers. Its public
consumers exercise actual ownership transfer, release/acquire publication,
shared aliases, concurrent old-value returns and local-cell arithmetic.

These consumers do not enable the source contract below. Source task packets,
native borrowed-root leases, fresh receiving execution state and compiler/
backend/package authority remain separate work.
The bounded CPU-MM1 model described in
[scalar semantics](scalar-semantics.md#implemented-native-atomic-and-bounded-model-components)
checks only its declared trusted-program atomic domain, not this runtime's
implementation or a complete source concurrency semantics.

## Whole-domain accounting and caller-thread output

The native Rust `cpu_domain` and `cpu_output` components implement shared
accounting, cancellation, diagnostic identity and acknowledged output. They do
not construct source workers or make existing evaluator/native/JIT heaps Send.
Their caller-supplied site metadata does not authenticate source execution.

`CpuDomain::new(CpuLimits)` validates ceilings. `reserve(Resources)` atomically
precharges a complete live-resource request and returns a move-only
`Reservation`. The caller must reserve before allocation/publication and retain
the token through actual storage retirement or native thread join. Moving data,
finishing a thread or dropping a context does not reset cumulative work/output.
Reservations retain their accounting independently of the domain object.
Scope registry weak allocations remain charged until actual weak retirement or
domain disposal, even after the logical live-scope count becomes zero.

The domain uses monotonic checked scope/context generations, downward-only
scope cancellation, and epoch/condition waits without polling timeouts.
`CpuContext::debit_work(amount, &site)` turns fuel exhaustion into a sticky
source-positioned domain shutdown and wakes waiters. Bare domain debit/reserve
methods remain preflight primitives; they do not invent source failure sites.
`CpuContextId` and `Failure::origin()` preserve the originating domain-qualified
context through propagation, observation, escalation and slot reuse. Tickets
order publication, not wall-clock events. Ordinary handled errors stay distinct
from nonsuppressible writer/domain/cleanup failures.

`CpuContext::prepare_failure` physically prepares diagnostic storage before an
irreversible operation. `PreparedFailure::publish` assigns its ticket and fills
reserved error state without allocation or a new quota check. Writer failure
publication precedes arbitrary host error/panic payload destruction.

`CpuOutputProducer::new(domain, root_context)` returns the root producer and
caller-owned `CpuOutputDispatcher`. Move the producer to the execution thread;
call `dispatcher.run(&mut writer)` on the caller before joining that thread.
The ordinary writer needs no Send bound. Explicit `fork(context)` creates a
producer for the same domain. A producer is Send, not Sync or Clone, and
`print(&mut self, text, site)` permits only one outstanding acknowledgement.
The dispatcher runs until all producers and pending requests retire.

Each print reserves its complete cumulative byte allowance before enqueue.
Owned chunks contain at most512 bytes, preserve UTF-8 scalar boundaries and
NUL, and count against global pending chunk/byte allowances while awaiting ACK,
including an executing callback. History grows geometrically before the writer
callback with old-plus-new peak capacity charged. A successful ACK allocates
nothing. Cancellation before dispatch rejects a request without fabricated I/O
failure; a successful in-flight write may ACK despite cancellation. Sticky
context/domain failures are checked after consuming that ACK.

Writer error or panic publishes original R104/site/context, requests domain
cancellation and rejects queued unwritten requests while still draining
producers. A failing chunk can leave a physical sink prefix without entering
acknowledged history. Pre-write history allocation/quota failure instead
reports R105 at the emitting site and never invokes the writer for that chunk.
No source callback, writer, payload destructor or join runs under runtime locks.

`OutputReport::acknowledged` is an `OutputBytes` owner, not a detachable Vec.
`as_slice()`/`AsRef<[u8]>` expose read-only bytes; moving the owner moves every
capacity reservation. Storage drops before its charges release. No raw Vec
extraction or mutable capacity escape bypasses accounting.

Independent native consumers observe a moved32-element Buffer-like Rust owner
at its original allocation with sum992 across two real threads, caller-thread
non-Send output, UTF-8/NUL preservation and fully retired job/thread/pending
counts. A separate failing writer leaves600 physical bytes but only512
acknowledged bytes; original R104/context survives, both threads join and moved
history stays charged. These are actual host-component consumers, not original
Khan CPU source, native lease, generated thunk or target qualification.

## Native primitive roots and guarded range leases

The native Rust `cpu_storage` component owns actual Text, Bytes and `Buffer<i64>`
allocations. `CpuText::new`, `CpuBytes::new` and `CpuBuffer::new` adopt the original
String or Vec, including spare capacity. Admission failures return that exact
input through `Rejected<T>`. Owners are affine; no implicit clone, source strong
retain, copy-on-write, payload snapshot or Buffer rekey implements a move.
These are host-native primitives, not source CPU carrier or ABI qualification.

Root identities never reuse an allocation generation. Loan slots separately
check their generation, bounds, permission and parent ancestry. Read claims may
overlap; any overlapping write claim excludes conflicting owner or lease access.
Empty ranges contain no conflicting elements, but every surviving claim still
prevents reshape or logical kind conversion. A sublease may outlive its parent
and owner because it independently pins native backing and accounting.

Text/Bytes backing stays immutable. Text validates UTF-8 once when necessary,
retains that proof across logical kind roundtrips and checks scalar boundaries
when creating text leases. `CpuTextLease::as_str` borrows pinned validated storage
without repeated whole-payload scans. Logical conversion preserves allocation,
capacity and root identity; failure returns the original owner unchanged.
Octet sublease ranges are relative to their parent lease.

Buffers keep the actual Vec under a safe mutex. `get` and `set` hold a checked
root gate and then the data gate for one scalar operation. No mutable reference,
slice, callback or mutex guard escapes. Buffer leases use relative scalar indices
and absolute reborrow ranges. Disjoint write leases may run on real native
threads. Read delegation cannot grant write permission.

`resize` rejects all surviving claims, including empty or ancestry-retained
claims. Growth within capacity reuses storage. Growth beyond capacity prepares
and charges an old-plus-new replacement before changing state, preserves root
identity, and retires detached old storage after releasing both gates. Work,
allocation or quota failure leaves original contents and capacity unchanged.

Payload capacity, backing metadata, root metadata and loan-table capacity stay
charged through their actual retained lifetimes. Parent records remain charged
while descendants need ancestry, but retired parents do not falsely protect
ranges outside surviving children. Retirement is iterative and allocation-free.
Concurrent parent/child retirement was reproduced as a native SIGABRT; the fixed
sweep stops if another sweep already retired that exact generation. Initial
own-key validation and replacement-slot generation checks remain intact.

This component does not yet provide complete aggregate/variant/family carriers,
source-authenticated type/layout tables, lexical source scope proofs, compiler
capture/result packets, generated worker thunks or source CPU execution.
Existing evaluator, local count inventories and JIT session objects stay
thread-confined. The proposed source CPU profile remains closed.

## Authenticated reference images and fresh native roots

`reference_image::ReferenceImage::from_checked` consumes an original-source
`CheckedProgram` and binds a zero-host-argument reference entry. The image owns
immutable AST, checked signatures, pure typed KIR, the exact semantic type arena,
join/field authorities, shared schema data and original source/provenance facts.
Confined resource certificates retire on the exporting thread. Raw AST checking,
source digests and reconstructed names cannot manufacture an image.

The existing reference boundary still rejects foreign calls, extern entries,
returned host loans and unsupported owning host interfaces before effects.
Package entries must belong to the root and retain checked export permission.
Legacy packages and experimental legacy-root fallbacks expose only their
authenticated `main` launch. Standalone inferred/private reference entries keep
their existing reference policy; this API does not grant a foreign ABI export.

Image clones share immutable code, not evaluator values, heaps, loans, scopes,
fuel or local count inventories. `reference_native::execute` moves the image
into a fresh native root and creates/drops all evaluator state there. Returned
values retire locally. No general source capture/result packet crosses threads.

The caller reserves job, native-thread and stack resources before spawning and
retains those reservations through the actual join. Its `Write` implementation
stays on the caller and need not be `Send`. Output dispatch runs before joining.
The acknowledged report preserves complete accepted chunks and the original
source/writer failure. Writer failures remain nonsuppressible through draining
and unwind handling. Unexpected root unwind does not invent an opcode location
or promise completed source cleanup.

Source sites use the retained unit ID, falling back to its supplied name and
then `<source>` only for unnamed standalone input. Digests cover exact original
bytes; ordinary opcode spans retain checked virtual package coordinates.
Spanless evaluator startup/metadata failures keep their original diagnostic.
Their authenticated entry declaration identifies a `Runtime` origin, not an
opcode. Arbitrary nonempty spans outside retained units still reject.

`RunLimits` continues to govern source heap, fuel and frames. The native domain
accounts for admission and acknowledged output, not all source allocations or
source work. Output uses the lesser of the reference limit and the native output
ceiling. Existing direct reference writer APIs keep their original behavior.

Original-source cases cover both shared families with owning Text/Bytes payloads,
weak/count transitions, concurrent fresh returned-loan execution and imported
unit failures with exact diagnostic/digest/span and acknowledged prefix.
This implementation serves existing profiles only. The source CPU profile,
cross-thread capture/loan/result ABI, full native aggregate/family carriers,
source channels/atomics and LLVM/MLIR/ORC/package CPU cutover remain closed.

## Native CPU semantic layouts and numeric-cell owners

`cpu_layout::CpuTypeTable` copies only the selected reachable descriptor closure
from a validated `TypeContext`. Each `CpuType` retains exact opaque semantic
identity and CPU-domain identity. Independent tables over the same context and
domain interoperate; foreign contexts, domains and numerically equal indices do
not. This authenticates semantic metadata, not source bytes, executable code,
foreign provenance or a compiled worker ABI.

The table covers scalar/Text/Bytes/Buffer leaves, nominal records, all variant
arms, both strong/weak families, all upgrade/unwrap outcomes, recursive metadata,
and distinct process/thread numeric cells. Capabilities come from the validated
whole descriptor, not active/dead runtime state. Missing strong companions in
valid semantic contexts use normalized family/payload identities without
inventing a source TypeId. Intrinsic arm order remains unchanged.

Construction authenticates every root before allocating copied table storage.
Traversal is iterative and bounded by4096 nodes/roots,65536 edges/arms,1MiB
live/peak copied metadata and one million local work units. Actual domain work
remains cumulative. Growing a vector admits old-plus-new capacity and refunds
retired local byte budget only after deallocation. Every table/type pin carries
external accounting until its data allocation retires.

`cpu_storage::CpuAtomicCell<T>` owns stable charged process storage.
`CpuAtomicCellLease<T>` retains that same root, generation, backing, accounting
and exact read/write ancestry after owner or parent-lease retirement.
`CpuThreadAtomicCell<T>` keeps its canonical thread-confined scalar inline and
offers no transferable lease or process promotion. Only i32/i64/bool are admitted.

These owners delegate every canonical numeric/order/CAS/shift/boolean operation
to `cpu_atomic`. Atomic interior mutation requires Read authority; a Read lease
does not grant ordinary mutable storage. A Write claim excludes overlapping
owner, ancestor and sibling operations. Shared permission-state guards remain
held through actual numeric access, allowing real concurrent read-authorized
atomic operations. Publication, reshape and retirement require exclusive guards.
No native data, general mutable reference or locking guard escapes.

Scalar payload and aligned Arc metadata are charged once through actual backing
pins, including one-byte AtomicBool padding. Tentative/retired loan-table vectors
and charges retire after the root gate unlocks, including failed growth.
`CpuCellError` distinguishes domain/access admission from unchanged canonical
atomic errors. Failure does not invent replacement values or undo earlier writes.

An independent public consumer compiles imported generic source into three exact
nominal layouts, runs five native workers, obtains update result4800 and a
retired exclusive-lease result21, and restores every live resource. Actual rustc
consumers reject thread-cell Send and Sync. Selected strict Miri covers shared
operation gates, physical scalar/backing pins and final semantic type lifetime.

These APIs authenticate semantic layouts and primitive storage only. The next
native layer combines them into initialized values and counted families. Neither
layer supplies lexical task controls, capture/returned-loan/result packets or
source backend/package CPU admission. Old payload schemas and profiles retain
their existing refusals.

## Native initialized CPU values and counted families

`cpu_values::CpuValue` owns genuinely transferable native data.
`CpuLocalValue` keeps a separate confined inventory and may wrap an already-native
subtree without rebuilding its allocations. The sealed representations cover
scalar/Text/Bytes/Buffer/process-cell leaves, records, every active variant,
both strong/weak families and all guarded upgrade/unwrap outcomes. Thread cells
and Local-family controls remain confined, including empty and inactive cases.
Cached all-arm capabilities never depend on current runtime contents.

Aggregate slots track actual initialized fields. Field take leaves a missing
slot; whole move or counted-payload admission rejects incomplete storage.
Replacement validates incoming type, domain and complete movable storage before
installation. The storage guard records the new owner/tag before old initialized
fields retire in reverse order outside locks. Pre-install failure returns the
original incoming owner. No rollback, backup or automatic repair occurs.
Zero-leaf aggregates retain their own native root obligation.

Read facades never expose mutable payload owners, backing Arcs or guards.
`CpuValueLease` carries only native pins, exact typed paths, generation-checked
claims and the original logical owner's lifetime. It can reify an eligible
subtree from a confined outer aggregate or LocalShared while that original
logical owner remains borrowed on its owning thread. No local count operation
or confined metadata crosses. Write paths cannot cross SharedPayload.

Internal Data claims protect actual projected values; ancestor Stability claims
retain effective descendant permission without falsely excluding disjoint
nested terminal roots. Whole-parent Read and descendant Write conflict in both
admission orders. Scalar fields use their containing slot as a terminal Data
claim. Read derivation narrows inherited Write ancestry through ledger children,
so retiring a broad parent leaves only the surviving child's footprint.
Explicit process-atomic mutation still uses Read interior authority; ordinary
Buffer/aggregate mutation requires Write.

`cpu_families` supplies Local, atomic-local and transferable-atomic strong/weak
wrappers over the existing proven counted engines. Each logical obligation has
a distinct charged root. Admission precedes counter changes. Embedded counted
edges are opaque ownership leaves: moving one strong alias does not move its
shared payload or invalidate another originating strong's payload loan.
Actual payload creation/extraction still checks the complete owned payload.
Paired physical accounting survives dead weak and terminal implicit-weak guards.

Stable aggregate/edge pins retire through `Arc::into_inner`. Preallocated
continuations drain initialized fields iteratively without allocation.
Slot vectors and frame boxes deallocate before their charges retire.
Temporary traversal/extraction capacity follows actual active fields, not a
wide inactive arm. Native wrapper removal remains allocation-free even with no
spare metadata and preserves partial state. Thread scalar bytes use their
existing root debit and are not billed again as wrapper metadata.

Actual regression runs pass17 and fail9 cases before these ownership fixes.
The corrected native scope passes181 cases inside the complete827-case library.
Strict all-target Clippy and nine exact strict-provenance/tree-borrows Miri
selectors pass; each Miri selector runs one test. A warning-free separate public
consumer uses three original imported nominal layouts and seven native workers,
obtains3000 atomic updates, preserves roots/partial slots/changed tags and retires
all live resources. Actual rustc rejects both Send and Sync at all five confined
value/family type arguments. Pinned-nightly naming deprecation warnings remain
visible; no warning suppression or toolchain upgrade is added.

The nine-file unchanged-baseline quality scope remains nonclean:424 findings,
128 gating clone/duplication findings,296 new-symbol findings and zero
acknowledgments. These native component receipts do not substitute for a full
command matrix, independent acceptance or source CPU execution. Compiler-owned
scope/capture/result proof, whole-domain partial-inout failure, source task/
channel/atomic execution and reference/LLVM/MLIR/ORC/package CPU cutover remain
unimplemented; front-end checking and verified-KIR lowering exist only under the
private profile described below.

## Proposed source CPU contract — P003-T03 (front end admitted, execution not implemented)

Everything above describes the implemented Rust host component and its historical
evidence. Everything below is a proposed compiler/runtime contract. The private
profile name is **`cpu-concurrency-experiment-0`**. It is distinct from
`shared-ownership-experiment-0`. Observed admission (CLI probes on commit `7fc8d9e`,
P008-T01 audit; the same probes are listed in
[scalar-semantics.md](scalar-semantics.md#proposed-cpu-concurrency-and-atomic-numeric-extension)):
selecting the profile makes `khan check` and `khan inspect --kir` accept
`task.scope`, `channel.new`, `atomic.*` and `atomic.shared.new` programs through the
parser, checker and verified-KIR lowering, and no other profile accepts them.
Execution and code emission are closed: `khan run` reports `R010`, `khan const`
`CE002`, and the default, `--experimental-llvm`, `--emit llvm` and `wasm32-web`
builds `B008`; the REPL reports `Q100`. Reading this proposal enables nothing.
No implementation receipt, target qualification, completed task or accepted ADR is
claimed here.

The proposal composes the ordinary [scalar semantics](scalar-semantics.md), the
complete selected ownership/payload closure in [shared ownership](shared-ownership.md),
explicit [input-relative returned loans](returned-loans.md), and the proposed
numeric atomic contract in scalar-semantics.md. The proposed execution domain is
one native process on `x86_64-unknown-linux-gnu`, with coherent native 8-, 32-,
64-bit and pointer-width atomics. Reference execution, standalone LLVM AOT,
pinned MLIR AOT and checked ORC each need their own admitted implementation of
this contract. None can substitute scalar-only workers for its owning, borrowed,
shared, weak, atomic or multiple-result cases.

### CPU-T01 — Exact source grammar and interfaces

The new profile alone reserves the following intrinsic forms. Existing profiles,
identifiers, builtin meanings and package encodings remain unchanged. Reuse
ordinary postfix operand order, `let`, block syntax, comma-separated `fn`
interfaces, explicit bracket type applications and the existing six effect
labels. There are no Rust closures, quotations, lifetime apostrophes, implicit
captures, dynamic function pointers, detached launches or `async`/`await`.

```ebnf
task_scope    = "task.scope", scope_name, block ;
worker_ref    = qualified_declaration, "[", { type_expr }, "]" ;
spawn         = "task.spawn", scope_name, worker_ref ;
spawn_match   = "task.spawn.match", block, block, block, block, block, block ;
join          = "task.join" ;
join_match    = "task.join.match", block, block, block ;
channel_new   = "channel.new", scope_name, "[", type_expr, "]" ;
channel_op    = ("channel.send" | "channel.try_send" |
                 "channel.receive" | "channel.try_receive" |
                 "channel.sender.fork" | "channel.sender.close" |
                 "channel.receiver.close"), "[", type_expr, "]" ;
send_match    = "channel.send.match", block, block, block, block, block ;
receive_match = "channel.receive.match", block, block, block, block, block ;
control_op    = "task.cancel", scope_name
              | "task.cancel.current" | "task.cancelled"
              | "task.wait_cancelled" | "task.error.propagate" ;
control_type  = ("Task" | "TaskSpawn" | "TaskOutcome"), "[", worker_ref, "]"
              | ("Sender" | "Receiver" | "ChannelSend" | "ChannelReceive"),
                "[", type_expr, "]"
              | "TaskError" ;
```

`type_expr` includes all already selected ground, nominal, generic, family and
outcome types, `Buffer<i64>`, and the proposed `Atomic[T]`/`ThreadAtomic[T]`.
`scope_name` is a fresh lexical binder, not a value or runtime string. It cannot
shadow any live binding/declaration and cannot be captured or exported.
`qualified_declaration` resolves through existing authorized module routes.
`worker_ref` uses empty `[]` for a concrete declaration and exact ordered
arguments for a generic word. Generic `fn`, inferred worker signatures,
inferred effects, overload selection and implicit generic arguments remain
excluded. Ordinary synchronous inferred helpers remain available where their
existing rules permit them, but are not launch interfaces.

A worker is an ordinary checked named `fn` or explicitly signed `word`.
Its written inputs are its **entire explicit capture/argument list**. Values
preceding `task.spawn` supply those inputs in declaration order, lowest first,
just like a normal call. No surrounding binding is captured by name lookup.
`fn` inputs become fresh named worker bindings; `word` inputs enter its fresh
operand stack. Every borrowed result keeps its written input ordinal, tagged
path and permission. Zero results are an empty ordered pack, not a new `Unit`
type; multiple results retain their original order and individual categories.

`Task[worker []]` is a control type indexed by that authenticated declaration's
complete interface, not a user-defined generic application or function pointer.
Generic worker arguments participate in the key. Its result pack is the
worker's complete zero/one/multiple-result signature. Runtime loan substitutions
and scope regions are separately verified control facts, not erased by this
spelling. Interface-key dependency cycles reject; recursive function bodies
with finite interfaces retain normal checked recursion. These control types
have no public constructors, field projection, numeric cast or serialization.

Stack interfaces below use `I` for the complete worker input list, `O` for its
ordered results, and `K` for the original value/`take` inputs in input order,
omitting borrowed inputs. These are notation, not new source pack types.

| Operation | Typed interface and permission |
|---|---|
| `n task.scope s { body }` | Consume positive `i64` limit `n`; preserve the incoming stack prefix. Check `body` as a lexical block. Publish its escaping result suffix only after successful structured teardown. |
| `I task.spawn s worker [types]` | Check all exact worker modes and captures; consume value/`take` arguments; produce affine `TaskSpawn[worker [types]]`. Admission never waits for a task slot. |
| `task.spawn.match { admitted } { full } { cancelled } { closed } { quota } { thread }` | Consume one TaskSpawn. The first block receives `Task[worker [types]]`. Each rejection block receives the same recovered `K`; borrowed inputs remain with their caller and acquire no surviving job lease. No native error object or fabricated replacement input is substituted. |
| `h task.join` | Consume exactly one `Task[worker [types]]`; wait for actual completion and cleanup; produce `TaskOutcome[worker [types]]` only at CPU-T03's safe outcome boundary. Domain failure instead takes the nonreturning source error edge after structured drain. |
| `task.join.match { completed } { cancelled } { failed }` | Consume TaskOutcome. Blocks receive respectively `O`, nothing, or one owned `TaskError`. No arm catches incomplete-inout domain failure. |
| `n channel.new s [T]` | Consume positive `i64` capacity; produce `Sender[T] Receiver[T]`, in that order, with scope `s` and its cancellation domain. |
| `sender value channel.send [T]` / `channel.try_send [T]` | Borrow sender immutably, consume exactly one owned/value `T`, produce affine `ChannelSend[T]`. A named sender remains bound. |
| `channel.send.match { sent } { full } { closed } { disconnected } { cancelled }` | Consume ChannelSend. Sent receives nothing; every other block receives the identical incoming `T`. Blocking send never produces Full. |
| `receiver channel.receive [T]` / `channel.try_receive [T]` | Exclusively borrow Receiver; produce affine `ChannelReceive[T]`; preserve a named receiver. |
| `channel.receive.match { received } { empty } { closed } { disconnected } { cancelled }` | Consume ChannelReceive. Received obtains one owned/value `T`; other blocks receive nothing. Blocking receive never produces Empty. |
| `sender channel.sender.fork [T]` | Immutable sender borrow produces one additional affine Sender; duplicate endpoint authority explicitly, never a payload. |
| `sender channel.sender.close [T]` | Immutable sender borrow gracefully closes all senders for this queue; preserve its binding. |
| `receiver channel.receiver.close [T]` | Exclusive receiver borrow disconnects and retires its queue; preserve a closed receiver binding. |
| `task.cancel s` / `task.cancel.current` | Request monotonic cooperative cancellation in named scope / current execution cancellation context; produce no value. |
| `task.cancelled` / `task.wait_cancelled` | Query current context to produce `bool` / block until requested and produce nothing. Reject when no active task/scope cancellation context exists. |
| `error task.error.propagate` | Consume TaskError, fail current task/body with its original diagnostic and provenance; no normal successor or invented result. |

All match blocks preserve the untouched stack prefix and obey ordinary exact
type, permission, initialization, owner and loan joins. A terminating arm still
checks its omitted source. Even empty active outcome arms remain affine.
`drop` dispatches only the selected live arm. Dropping TaskSpawn rejection
destroys its recovered owners; dropping an admitted arm abandons its handle,
not its scope-owned job. Dropping TaskOutcome observes a failure or destroys
completed results; dropping ChannelSend failure destroys its recovered input.
There is no general user Result/Option constructor behind these intrinsics.

TaskError is an opaque, bounded owned diagnostic record: original diagnostic
code/message, actual captured source identity/span, task identity and failure
ticket. It contains no Rust panic payload, evaluator value, pointer or new
authority. It is non-Copy, Transfer and Share as a closed immutable diagnostic
record, and may be explicitly dropped to observe a joined failure or propagated.
Source code cannot fabricate it or clear a cleanup or writer failure by
dropping another error.

### CPU-T02 — Lexical structure, controls and capability closure

Each scope has a fresh region. Handles, channel endpoints and their outcome
wrappers are affine; `dup`, `over`, implicit assignment copy and hidden retain
reject. A receiver has one owner and no fork operation. Sender fork checks its
endpoint/count quota before publication; overflow cannot wrap.

Control parameters may move through authenticated synchronous calls or into
another child of the same scope, preserving their actual region and single
cleanup obligation. This permits moving an earlier sibling's Task into a later
worker and joining it there. A worker cannot capture its parent's scope binder
to spawn siblings; it may open a new, independently bounded nested scope.
Cancellation of an ancestor propagates downward; a nested request does not
silently cancel its ancestor. Propagating a nested failure can fail the enclosing
worker and then request cancellation of that worker's sibling domain.

Task/Sender/Receiver controls and their control-bearing outcomes derive Transfer
under their declared payload/interface requirements; none derives Copy,
Numeric, Integer or Share. Sender/Receiver and channel outcomes require the
admitted message type's Transfer bound and executable carrier. Task and its
spawn/outcome wrappers require the indexed worker's complete capture/result
carrier obligations: transferred data and controls prove Transfer, immutable
data captures prove Share, exclusive captures prove Transfer, and borrowed
results use CPU-T03's native-lease contract. Generic interfaces must expose
those same universal obligations before specialization.

A cross-thread control move requires **both** Transfer and independent exact
scope/retention proof. Transfer does not extend its lifetime or permit
detachment. Borrowing a control across a launch remains excluded: explicitly
fork a sender and move that endpoint, or move a Task/Receiver. Normal
synchronous control loans retain their exact operation permissions.

Control sorts are excluded from ordinary generic data type arguments and from
record/variant fields, channel message types and sharing payload arguments.
Only explicit control parameters/captures and their dedicated intrinsic
outcomes admit them. A generic binder T ranges over admitted data, never these
scoped controls; `where [T Transfer]` cannot erase a control's interface or
region by substituting Task, Sender, Receiver or their wrappers for T.
An explicit generic interface may still name `Sender[T]` with data binder T,
preserving the endpoint constructor, payload bound and independent scope
constraints. Imports/exports retain those exact sorts and obligations.

No control can escape its scope through a result, outer binding, channel
payload, aggregate, sharing payload, global, persistent REPL binding or external
entry. In particular, a task result cannot contain a Task, Sender, Receiver,
scope or cancellation control tied to that fresh scope, even indirectly.
Abandoned-result destruction must never depend on joining a control hidden
inside that result. Ordinary owned result data and explicitly related outer
loans are not scope controls. Raw syntax/type descriptors cannot forge their
region or bypass this transitive check.

The data closure is not limited to scalars: it includes owned Text, Bytes,
`Buffer<i64>`, complete owned records, every ordinary variant, all four
Local/Atomic strong/weak families, all four guarded upgrade/unwrap outcomes,
nested combinations and the already selected finite regular recursive metadata.
Only initialized active variant storage moves or drops, but capabilities meet
**all** variants, including empty arms. Zero-leaf affine aggregates still own
their aggregate obligation. Partial owners must be restored before a whole
capture, send or result transfer. Strong cycles retain the existing safe-leak
boundary and do not become collected by task teardown.

| Boundary/data kind | Required source proof |
|---|---|
| `take T` capture, owned task result or channel message | `Transfer(T)` plus complete movable storage, no embedded scoped loans and executable transfer/drop plan. |
| `in T` capture of non-Copy storage | `Share(T)` plus the exact lexical/native-lease conditions in CPU-T03. This does not require moving the origin owner. |
| `inout T` capture | `Transfer(T)` plus exclusive native lease and ordinary supported writable storage. It does not grant shared-payload mutation. |
| Copy value capture/result/message | Copy behavior stays explicit value behavior; cross-thread use still proves Transfer. Numeric/Integer/Copy bounds alone do not imply Transfer or Share. |
| `LocalShared[T]`, `LocalWeak[T]` | Neither Transfer nor Share, even when empty/dead or T is Copy. They may be created, used and retired independently inside each execution thread. |
| `AtomicShared[T]`, `AtomicWeak[T]` | Both Transfer and Share require `Transfer(T) && Share(T)`; atomic lifetime counts alone prove neither. Empty/dead weak has no exception. |
| Proposed `Atomic[i32]`, `Atomic[i64]`, `Atomic[bool]` | Affine, Transfer and Share; no Copy/Numeric/Integer. Only explicit numeric atomic operations may change their interiors. |
| Proposed `ThreadAtomic[i32]`, `ThreadAtomic[i64]`, `ThreadAtomic[bool]` | Affine, neither Transfer nor Share. `scope.thread` is authenticated nominal identity, not runtime-only refinement of Atomic. No task/channel publication or implicit promotion. |
| Explicit scoped control capture | Its declared payload/interface derives Transfer, and the actual control belongs to the destination's same lexical scope with preserved retention proof. No Share, lifetime extension or substitution as an ordinary generic data argument follows. |

Scalars, ordinary owned storage and structural aggregates use the selected
type-context derivation, not a Rust trait guess. Records meet fields; sums and
intrinsic outcomes meet every arm; recursive semantic SCCs use the existing
bounded greatest-fixed-point derivation after layout validity. Atomic wrapping
cannot launder a local handle, ThreadAtomic or unsupported destructor. Both
families remain usable locally without transfer bounds.

`AtomicShared[Atomic[T]]` and nested supported aggregate payloads containing
process Atomic leaves are an explicit **new-profile-only** payload extension.
They use the existing sharing operation spellings and exact numeric atomic
interfaces in scalar-semantics.md. `scope.process` operations require Atomic;
`scope.thread` operations require ThreadAtomic. No other `Cell`, `RefCell`,
unsafe interior mutation or user assertion becomes admissible. The old sharing
profile, payload schemas and target ABIs retain their old closure.

Generic workers are checked universally before specialization, including unused
templates. Preserve rigid declaration/binder identity and normalized conjunctive
`where [T Transfer T Share]` bounds. Passing `T` by value across a thread needs
an exported Transfer obligation. Borrowing it immutably needs Share. Publishing
an atomic strong/weak with payload T needs both. Control-region obligations and
supported non-Copy borrowed-storage admission remain additional constraints;
bounds do not invent a generic NonCopy capability. Ground instances receive
independent source, effects, KIR, ownership and native-carrier checks. No later
runtime scope/count/tag observation repairs a missing universal/exported bound.
In particular, a generic data call with a Task/Sender/Receiver substitution
rejects even when that explicit control derives Transfer. An explicitly typed
`Sender[T]` interface instead checks T's Transfer bound and preserves its
control region through source, KIR, imports and native dispatch.

### CPU-T03 — Explicit borrowed captures and returned-loan handoff

Borrowed capture is legal, but only through an explicit worker `in`/`inout`
input. It is a structured lease, not an existing evaluator view sent to a
thread. Every actual root and every ancestor loan must belong to the environment
**strictly enclosing the fresh task.scope region** and outlive the entire scope.
A body-local owner, temporary, inner lexical range view or fresh task result
control cannot supply that origin, even if the programmer intends an early join.
This conservative rule also makes abandoned handles safe. It does not shorten
ordinary lexical loans through guessed last use.

A launch authenticates the actual root/generation, projected type, tagged
RecordField/SharedPayload path, selected initialized case, permission and every
parent-loan edge. Shared captures may overlap only shared authority. An
exclusive capture suspends every overlapping parent/sibling operation; disjoint
validated record fields may remain usable. Ordinary owner move, drop,
overwrite, unwrap and whole-field extraction remain blocked while overlapping
capture or descendant-result leases exist.

Normal worker return preserves the existing K004 requirement that every inout
input is initialized. A trap establishes no post-return initialization promise.
Buffer writes remain in the same stable allocation. Whole-field or handle-slot
replacement validates/reserves the complete incoming value first, installs it
under the exclusive storage guard, records the actual initialized case, then
retires the old owner outside the lock. Failure before installation leaves the
original slot; failure after installation leaves the actual new slot. Neither
path restores old contents or undoes earlier output/writes.

The ordinary Failed(TaskError) boundary is available only after every borrowed
inout root is known initialized and all child access/loan obligations can close
safely. A cancelled child obeys the same condition before exposing Cancelled.
When those conditions hold, join may expose its failed/cancelled arm and restore
caller access under the actual initialized poststate, including committed
mutations and replacements.

If a trap/cancellation leaves any borrowed inout root incomplete, fail the
**entire invocation/domain** with the original child diagnostic and ticket;
for cancellation without a diagnostic, use `cpu-cancelled`. Atomically latch
domain failure before releasing access protection. Do not publish an ordinary
TaskOutcome, enter a parent failed/cancelled match arm or resume source use of
the partial root. This condition crosses nested scope/task boundaries and is
not catchable by a surrounding task.join.match. Stop source resumption at the
existing domain failure checkpoints, cancel/wake and join all descendants,
end their loans, then clean actual partial initialization masks and remaining
live owners exactly once in established ownership order. Extracted owners
follow their actual current owner; missing fields are not visited as live.

There is no repair journal, automatic reinsertion, backup, resurrection,
snapshot rollback or hidden restriction on otherwise supported field.take,
drop, send, construction or consuming-call operations merely to allow catching
a trap. Quarantine only when safe complete cleanup cannot be established.
Never return successful values or a usable parent owner with an incomplete
poststate.

Immutable projections may name an eligible Share subtree without transporting
its enclosing confined owner. For example, a supported Text payload projected
from an outer LocalShared may be reified into a **new CPU native Text lease**,
provided its original local strong obligation remains pinned on its owning
thread. No LocalShared/LocalWeak handle, local-family count operation, existing
local payload-view control or mutable payload permission crosses. A projected
record containing any local handle or ThreadAtomic still fails Share. This new
lease reification is not admission of such view transfer under the old sharing
or returned-loan profiles. An `inout` path remains field-only and cannot cross
any SharedPayload boundary; Text/Bytes retain immutable-view restrictions.

The worker may call normal authenticated borrowed helpers and return exactly
the relationship its signature declares: for example, `-> in input.payload Text`
or a validated `inout input.field Buffer<i64>`. Normalize each result to its
worker input ordinal, path, type and permission before renaming. Substitute the
**actual launch input root and ancestry**, not a fresh call allocation or
callee-local handle. Copy payloads/fields return values, not retained loans.
Universal borrowed-result checking still proves supported non-Copy storage.
Borrowed results from `take`, local owners, local upgrades, hidden retains,
alternative unspecified inputs, ranges or unrelated captures reject.

The scope owns capture leases and result roots, independently of user handles.
Hold full capture protection until an affine join has joined the native child
and authenticated its complete result pack. On Completed, atomically replace
transient capture leases with exactly the declared returned footprints and
parent edges, preserving protection throughout. Publish all results together.
On Cancelled/Failed with initialized inout roots, end child loans before
releasing capture leases and publish no result loans. Otherwise take the
domain-failure path above without releasing a usable parent view.
Quota failure cannot publish a partial multi-result handoff.
The slot becomes reusable only after this handoff or failed-result retirement.

A joined view may outlive task.scope only if its original outer owner and every
surviving ancestor outlive its destination. It must carry independent native
lease authority containing no fresh-scope control. Transferring that view
transfers its loan, not payload ownership. Ending an ancestor first rejects.
Returning a view farther through an ordinary source function still needs that
function's own explicit input-owner annotation. Views never enter channel data,
shared payloads, owning records, globals, host results or persistent sessions.

Dropping a Task/TaskSpawn/TaskOutcome does not retire an origin early. For an
unjoined job, keep its captures protected until scope teardown has joined all
jobs and destroyed/ended their remaining results. No guessed destructor order,
host `R: 'env`, extra source retain or leaked handle substitutes for this rule.

### CPU-T04 — Real carriers, native roots and fresh execution state

The compiler must introduce a **CPU-profile-only owning-storage and lease ABI**.
Existing reference `Rc`, `Cell`, `RefCell`, OwnerBinding, LoanControl, evaluator
Runtime, writer and per-invocation compiled heaps remain thread-confined.
Do not transport them, wrap them in unsafe Send/Sync, or claim capability bits
make them transferable. Existing TransferPayload stores owned data, not these
borrowed leases or the new Atomic/ThreadAtomic extension.

The new runtime allocates source data in its CPU representation from the start:

1. A domain owns an immutable authenticated type/layout table, a generation-
   checked owner/root registry, thread-safe quota/error/loan ledgers and real
   transferable owned data. It never owns a shared `&mut` evaluator or JIT
   session. Root, thread, control and allocation identities are domain-bound;
   addresses and recycled slot indices alone are not identities.
2. Transferable storage owns the original String, byte/vector allocation,
   Buffer capacity, active record/variant fields, qualified atomic shared/weak
   obligations or process Atomic cell. Moves transfer those owners without a
   source copy, retain or Buffer data rekey. Confined local controls and
   ThreadAtomic stay in the owning thread's separate local inventory.
3. An eligible borrowed subtree uses stable thread-safe owning backing plus
   a native lease record. Writable backing uses safe mutex-guarded owned slots;
   immutable backing may use Arc-owned storage. An exclusive lease authorizes
   a guarded slot operation, not an `&mut` reference escaping the guard.
   Parent bindings stay local and cannot access overlapping slots. Holding
   another Arc pin does not permit Arc::get_mut; there is no copy-on-write,
   snapshot restoration or unchecked uniqueness assumption. Confined
   aggregate/local-family metadata may refer to eligible backing, but that
   metadata and its local count machinery never enter a Send carrier.
4. A bounded recursive lease plan covers every borrowed record field and
   actual active variant/storage leaf. It authenticates each family/payload
   boundary and retains exact root/generation/path/permission/parent data.
   A lease ticket contains only thread-safe backing pins and native-ledger
   authority. Dropping it touches only thread-safe accounting/storage; it
   cannot run a local count operation or access the parent evaluator.
   The parent's original logical owner/strong obligation remains live and
   cannot move/drop until its loans end. A physical backing pin is not a new
   source owner or guest strong retain.
5. A launch packet contains all moved inputs, explicit value bits, eligible
   lease tickets and region-qualified transferred controls. The runtime
   prepares schemas, receiver binding shells, result slots, cleanup cursors
   and every ledger debit before consuming/publishing inputs. The host
   closure captures only immutable executable metadata and runtime slots,
   never an additional source-owned capture outside this recoverable packet.
6. The receiving thread builds fresh operand stacks, named bindings, local
   count inventory, loan proxies, fuel/depth context and cleanup state.
   Received loans resolve tickets through the native registry; no raw
   pointer/reference outlives its operation pin/guard. It reuses exact
   descriptor and source authority, not numerically equal foreign TypeIds.
   Return packets similarly contain actual transferable owners or independently
   owned native lease tickets, never that thread's Rc views.

The private generated worker thunk ABI is
`i32 (CpuThreadContext*, CpuLaunchPacket*, CpuResultPacket*)`, returning zero
only for a fully cleaned Completed pack. Status 1 is Cancelled, 2 is ordinary
Failed, 3 is quarantined runtime failure and 4 is domain failure requiring
structured drain; other statuses reject. Status 1/2 requires CPU-T03's safe
initialized-inout outcome boundary. Status 4 never becomes an ordinary source
TaskOutcome, even when final domain cleanup succeeds. The result packet uses
the same tag and never publishes uninitialized outputs. These are opaque
runtime-owned storage pointers, not Rust aggregate layout or a public C ABI. Packet/context
headers bind `khan-cpu-concurrency-v1`, domain identity, exact worker/interface
key, source provenance and initialized-field masks. Result slots are allocated
before launch. Every callback uses a new `khan_cpu_v1_` namespace and receives
the actual CpuThreadContext; an old native/shared/checked context pointer
rejects before dereference. The target record binds field offsets, alignments,
status/tag mapping and generated glue fingerprints. Worker completion publishes
the packet with Release; join/result acquisition uses Acquire. Enqueue/dequeue
provide the same Release/Acquire publication of message initialization.

Preflight the whole pack before destructive conversion. Failure before launch
returns the exact original owners/value bits and releases tentative native
leases; it does not replace allocations, retain handles or clone data. Once
accepted, the job owns the packet. Early cancellation destroys it exactly once.
Immutable projection and scalar/Buffer access execute under validated pins and
appropriate guards; no user source callback, writer, destructor, channel wait
or task join runs under root/channel/loan locks. Native lookup follows the same
tagged paths, type/domain generations and lease permissions as source/KIR.

This requires real closed owned/borrowed carrier implementations and generated
active-arm move/drop/projection glue across the full closure. A descriptor bit,
host Rust `Send`, borrowed slice into evaluator storage or representative Buffer
experiment is not that implementation. Local family allocation/drop stays on
its execution thread; transferable data finalization may happen on another
qualified thread. Process Atomic interiors follow their separate ordering
contract and never expose ordinary mutable payload pointers.

### CPU-T05 — Bounded channels and exact ownership recovery

Channels belong to their lexical scope and cannot outlive it. Capacity must be
positive and no greater than the admitted domain capacity quota. There is no
zero-capacity rendezvous, unbounded queue, broadcast, receiver clone, message
copy, implicit retain, borrowed message or hidden task-control payload.
T must belong to the complete transferable data closure in CPU-T02.

Successful send linearizes at enqueue under the cancellation/channel gate.
Successful receive linearizes at removal under that gate. FIFO is successful
enqueue order, not racing invocation order or producer fairness. A blocked
sender owns its unchanged incoming message until success or rejection; it
never publishes a partially moved aggregate. Receiver ownership prevents
competing receives through the same endpoint.

Source outcome precedence is exactly the host component's:

| Send, first applicable | Receive, first applicable |
|---|---|
| Receiver disconnected: Disconnected | Explicit receiver close: Closed |
| Explicit sender close: Closed | Cancellation requested: Cancelled, even with queued data |
| Cancellation requested: Cancelled | Nonempty FIFO: receive next owner |
| Free capacity: transfer and Sent | Empty gracefully closed FIFO: Closed |
| Nonblocking full: Full; otherwise wait/recheck | Empty FIFO with no senders: Disconnected |
| | Nonblocking empty: Empty; otherwise wait/recheck |

Graceful sender close is idempotent and preserves queued data for draining.
Dropping the last sender wakes receivers but does not destroy their FIFO.
Dropping one fork does not close other senders. Receiver close/drop is
idempotent: detach the queue and disconnect under the gate, wake all waiters,
then destroy each detached active owner outside locks. Blocked sends return
their identical incoming message. Cancellation wakes waits, but never destroys
queued data inside cancel or silently drains it ahead of receive precedence.
Queued owners remain charged/rooted until received or receiver teardown.

The gate must couple predicate checks and sleeping so cancel, enqueue,
dequeue, close and disconnect cannot lose wakeups. Source waits may also wake
for domain failure/fuel shutdown, then propagate that original failure after
retiring their still-owned inputs. This is an error edge, not an invented
successful send/receive or replacement Cancelled result that masks a trap.
No polling timeout, fair scheduling, deadlock detection or preemption is
promised. Cyclic sends/receives/joins or a noncooperating task can block forever.

### CPU-T06 — Outcomes, teardown and deterministic error authority

Admission first validates the typed capture pack. Under the scope gate,
runtime rejection precedence is Closed, Cancelled, Full, then Quota; native
thread-creation failure is Thread after successful reservation. Full means the
configured admitted-unjoined scope slots are exhausted. Quota means a distinct
domain allowance cannot reserve the complete launch. Both ordinary rejection
and OS failure recover the original `K`; no worker source instruction runs.
Failed attempts still spend performed validation/work budget. Unrecoverable
allocator abort is not falsely returned as Thread/Quota.

Each admitted job receives a nonreused domain task identity and admission
sequence. Its slot remains occupied after completion, handle drop or handle
abandonment, until a successful affine join or scope retirement. Join waits
for the real native child, its nested scopes and cleanup; handle destruction
alone never frees admission or detaches work.

Before running its first source instruction, a child checks cancellation.
A pre-start request retires its packet and publishes Cancelled. Once running,
only explicit cooperative checks/channel results, output acknowledgement
cancellation and mandatory failure/fuel checks control exit. A valid ordinary
return remains Completed even when
cancellation races it; do not relabel or discard it. A child returning a
ChannelReceive Cancelled outcome may choose its ordinary declared result.
There is no forced thread kill or automatic rollback.
A cancellation checkpoint that stops a body publishes no body result; it
propagates cooperative Cancelled after teardown to its enclosing worker.
If the root stops this way without any substantive failure, its external
scalar invocation fails with distinct diagnostic `cpu-cancelled`, not fabricated
successful values. This does not turn an already completed body into cancellation.

Ordinary source arithmetic/bounds/trap/quota failures request sibling
cancellation. They become Failed(TaskError) after child frame/loan/owner cleanup
only when CPU-T03's initialized borrowed-inout boundary holds; otherwise they
fail the entire domain without a catchable join outcome. This is a new explicit
task-outcome boundary, not general recoverable exception syntax. A caught
unexpected host unwind becomes a bounded runtime-failure TaskError only after
the runtime proves quiescent cleanup and that same initialized boundary; a raw
Rust payload never crosses source/ABI boundaries. Count overflow,
admitted-destructor violation, double panic and the sharing runtime's other
terminal process-abort paths retain their terminal policy and cannot be caught
by task.join.match.
No cleanup guarantee is claimed after process abort.

On every task.scope body exit, including error:

1. Stage body results; close admission and snapshot every scope-owned job.
2. Record whether cancellation was already requested, then request routine
   teardown cancellation and wake channel/output waits.
3. Join all jobs before destroying any unclaimed task result. A running
   child may still consume another child handle during this phase.
4. End unclaimed result loans before capture leases. Retire unclaimed owned
   results, then close remaining scope channels and retire queued owners.
   Continue all cleanup that remains proven safe after an ordinary failure.
5. Settle scopes, native leases, output acknowledgements and every owner/control
   obligation. Only then publish staged body results or propagate failure.

Within each execution thread, the first substantive source/runtime diagnostic
is sticky; cancellation fallout and cleanup diagnostics never overwrite it.
For cross-thread aggregation, allocate a monotonic failure ticket under one
domain error gate at first publication. This is the specified total
linearization order, not wall-clock order or a scheduler-independent result.
Propagating TaskError preserves its original ticket/source; it does not create
a newer error or replace it with a join-site diagnostic.

Joining an ordinary Failed outcome marks the job failure observed; dropping
that TaskError handles it, while task.error.propagate makes the same ticket an
unhandled body/worker failure. Unjoined Failed outcomes remain unhandled.
Domain failures from incomplete borrowed inout roots, writer failures and
cleanup/quarantine failures are never suppressible by a source outcome drop.
At a failed scope/invocation boundary, select the
lowest-ticket unhandled substantive failure, preserve its original diagnostic,
and report bounded secondary task/cleanup counts separately. If only teardown
fails, its first failure is primary. A cancellation request without an unhandled
failure does not erase successful body/results. Routine teardown alone does
not label a normally completed body cancelled.

Only one first-failure record per job/context plus bounded domain writer and
cleanup records is retained; repeated propagation cannot grow an error log.
Reserve a terminal error slot so exhausted diagnostics remain reportable.
Task admission, failure-ticket and allocation generations cannot wrap/reuse.
Cleanup keeps lexical reverse declaration/owned-parameter order and reverse
initialized record-field order; no total payload-destruction order across
threads is promised.

Cleanup failure or uncertain native state forbids a successful result.
Retain/quarantine affected roots, leases, code and budget reservations until
quiescence is proved; never guess that a native thread stopped or free an
uncertain allocation. Defined nonreturning failure may end the process, but
does not mean unexecuted cleanup occurred. No API returns successful scalar
outputs after failed teardown, silently clears errors, or retries destruction.

### CPU-T07 — Caller-owned output and bounded acknowledgement dispatch

Keep existing reference and checked APIs accepting `&mut dyn Write` unchanged:
an ordinary caller writer need not be Send. It remains on the invoking host
thread. Never move the writer, evaluator output buffer or host callback into
a guest thread, add a Send requirement silently, or execute foreign callbacks
from workers under the name of output support.

For this profile, both the root guest execution and all children construct
fresh state on native execution threads from a transferable immutable
authenticated executable image. The caller runs an output/acknowledgement
dispatcher until the root and every descendant have joined. It does not
block in an ordinary root-thread join while workers wait for acknowledgements.
Thus root/worker task joins, channel waits, nested scope teardown and full
output queues cannot by themselves prevent the caller from servicing output.
This new reference route does not move the caller's CheckedProgram if it
contains Rc state; the producer exports a separately validated owned immutable
image, with exact retained source/type/effect/resource authority.

Each producer formats into owned bounded chunks of at most 512 bytes and
waits for an acknowledgement before crossing that output operation. Text
chunks end on UTF-8 scalar boundaries and preserve NUL. Check the complete
print's output-byte allowance before its first chunk; reserve pending bytes
globally before enqueue. The dispatcher serializes chunks in accepted queue
order. Each producer preserves its own order; separate print operations from
racing threads may interleave at chunk boundaries. No source print is falsely
claimed globally atomic.

Only fully acknowledged chunks enter returned output history. Writer failure
records original R104 and the emitting source/span, requests domain
cancellation, rejects pending acknowledgements and wakes blocked producers
and channel/task waits. Earlier acknowledged chunks remain. A partially
written failing chunk may exist physically in the caller sink without
appearing as a complete acknowledged chunk; no bytes are rolled back.
Queued-but-unwritten chunks are not sent after dispatcher failure.
Cancellation before dispatch rejects/wakes a pending request without inventing
an I/O failure; its producer takes the cooperative cancellation cleanup edge.
An already executing successful write may acknowledge its committed chunk.
No later guest effects proceed past a failed output callback.

Writer panic/callback failure receives the same guarded boundary treatment;
never unwind through generated C callbacks. Invocation reentry from a writer
into that same executing domain rejects before guest entry. A nonreturning
writer itself can prevent progress; there is no forced host-call interruption
or deadline guarantee. The dispatcher still drains completion/cleanup messages
after output fails, until all threads and operation pins are quiescent.

### CPU-T08 — Whole-domain limits and accounting

The proposed contract has the following hard ceilings; caller limits may
lower them, never raise them. Values are selected proposal limits, not claims
about today's RunLimits fields or host runtime defaults.

| Allowance | Hard domain ceiling |
|---|---|
| Simultaneously admitted, unjoined jobs | 64 across all nested scopes; each scope additionally uses its positive supplied limit, at most 64 |
| Simultaneously live scopes / channels / sender+receiver endpoints | 64 / 64 / 4096 |
| Per-channel capacity / total reserved queue slots | 4096 / 8192 |
| Ordinary owned roots / live native loan records, including hidden ancestors | 4096 / 8192 |
| Combined live source payload, including owned capacities and live shared payloads | 16 MiB |
| Retained CPU control/type/lease/packet/error metadata | 8 MiB |
| Cumulative source KIR work/fuel / acknowledged-or-reserved output bytes | 10,000,000 / 1 MiB |
| Pending output chunks / bytes, including in-flight acknowledgement | 64 / 32 KiB |
| Source call frames per execution thread / nominal thread stack | 16 / 8 MiB |
| Reserved root-plus-child native stack bytes | 520 MiB, at most 65 execution threads |

Existing stricter source, descriptor, generic, path, by-value depth, heap, frame,
spill and codegen limits still apply. Define physical native stack admission
separately from logical source-frame limits; these numbers do not prove machine
stack usage, RSS, allocator overhead or a sandbox.

All children, nested scopes, joins, failed attempts, conversion work and cleanup
share the one invocation ledger. No child receives a fresh fuel/heap/output
budget. Fuel debits and reservation publication are atomic under domain
accounting; exhaustion sets the original source failure and wakes sleepers.
Blocked time consumes no busy-poll fuel. Thread stack reservations release
only after real join; admitted-job slots release only after result handoff or
retirement. Receiver queue slots stay reserved while the channel exists;
queued and blocked-input payloads stay charged to their live allocation.
Completion/transfer does not refund cumulative work/output.

An allocation's payload bytes remain charged once to their domain until actual
retirement, regardless of owner moves, channel transit, retained atomic handles
or extracted results. Distinct allocations charge separately. Loan metadata and
pins add their own charge without pretending to duplicate payload bytes.
Atomic shared/weak operations preserve count overflow limits and exact payload/
dead-control accounting. Confined local/ThreadAtomic storage still consumes
the same domain limits. Strong cycles or quarantine keep their live charges;
the runtime cannot reset counters to claim physical reclamation.

Precharge checked size arithmetic, actual vector capacity, recursive lease-plan
edges, packet shells, active-arm drop cursors, code/type image metadata and
concurrent preflight peaks before allocation/publication. Failed work stays
spent; tentative live reservations release only for storage proved unpublished
and retired. Reserve enough infallible terminal cleanup/error state before
launch. No allocator call, source callback or metadata growth may be required
after an irreversible unwrap claim or to close a live scope safely.

### CPU-T09 — Source/KIR proof, effects and backend integration

The source compiler authenticates the original worker declaration, type
arguments, scope, exact captures/modes and all result relationships. Typed KIR
must represent scope enter/exit, packet construction, launch rejection/success
alternatives, affine task move/join, endpoint fork/close, enqueue/dequeue
transfers, cancellation checks and native loan acquisition/handoff/end
explicitly. These are proposed required semantic operations, not names of
already implemented KIR variants.

Independent SSA/resource verification must establish:

- Complete initialized input packs and actual move operands on every Take,
  send, successful receive and owned result; one cleanup obligation per owner.
- Exact active outcome/tag authority and same incoming identities on rejection;
  no compiler-inserted retain/copy, forged tag or hidden transfer on failure.
- Scope/control regions, ancestor cancellation relationships, nonescaping result
  packs, admitted/unjoined jobs and queue roots through every branch/backedge.
- Full joint input/result/poststate alternatives and body-wide lifetime safety,
  including recursive workers/helpers. Substitute actual roots and explicit
  borrowed input ordinals together, never independently chosen tuple components.
- Authentic tagged paths, domain/generation, selected cases, parent suspension,
  no overlap/permission escalation, and result pins independent of retired jobs.
- Fully initialized normal inout poststates and actual initialized replacement
  cases; runtime failure-boundary checks preventing an incomplete borrowed root
  from reaching a catchable outcome or resumed parent. Partial failure cleanup
  follows actual masks/owners, without repair or speculative traversal.
- Terminal/error edges ending loans before owners, structured nested joins and
  channel/packet/result cleanup. Omitted/unreachable source cannot bypass mode,
  generic, region, type or reserved-operation checks.
- Exact source/type/layout/effect agreement and admitted per-backend carrier
  plans. Unknown intrinsics, foreign contexts, stale generation, transplanted
  control facts and hand-constructed source-profile KIR reject.
- Natural loops renew per-iteration identities at each actual backedge. The
  source verifier derives the loop (the header plus every block reaching the
  latch without passing the header) from the original CFG and passes its exact
  event-node ranges and body-defined SSA values to the ownership kernel, which
  retires only those source events, root stamps and restoration facts so the
  next iteration issues them afresh and the carried cursor again equals the
  header state. Renewal is budgeted work. A live allocation, restoration or
  control value born in the body would alias the next iteration's identical
  coordinates and rejects with O107; header parameters are rebound by the edge,
  and identities outside the loop are never renewed. Any remaining disagreement
  with the header state is still the ordinary O200 backedge failure.

Do not extend public raw verifier APIs to mint executable CPU authority.
A raw typed graph, ownership proof, source-looking span, digest, capability bit
or cloned old shared certificate is insufficient. Every transformed executable
must independently reverify its typed SSA, resources and effects while retaining
the exact original-source witness and authenticated launch relationships.

Keep the six existing effect labels. Scope creation, spawn, channel creation
and sender fork conservatively contribute `allocation trap`. Spawn additionally
joins the worker's **declared** effect upper bound, including transitive
launches, so moving/dropping a handle cannot erase worker effects. Scope
teardown, join, blocking send/receive and wait_cancelled contribute
`nontermination-possible`; communication contributes `trap` for defined
domain failures. Query/cancel/match have no direct effect beyond selected arms,
their cleanup and propagated operations. TaskError propagation contributes
`trap` and has no normal successor. Destruction uses the selected conservative
`D(T)` summaries, including abandoned results and queued owners. Existing
sharing and numeric atomic classifications remain authoritative. Source and
KIR derive effects independently; no `thread-safe` capability/effect is invented.

Each proposed backend uses the same checked source interface and semantic
task/channel/lease boundary, but supplies an independent physical mapping:

- **Reference:** run from the authenticated immutable image; construct fresh
  receiving evaluator state per execution thread; use real native owned/lease
  carriers and the caller-side dispatcher. Never clone/move existing Runtime.
- **LLVM AOT:** emit real worker entry thunks, generated active-arm transfer/
  cleanup glue and checked status-returning source frames using the new CPU
  context. Only the outer executable failure boundary may terminate after
  structured drain; calling old fatal `khan_fail` from a recoverable child
  must not bypass sibling joins or masquerade as Failed.
- **Pinned MLIR AOT:** lower those same verified operations, layouts, source
  maps and explicit error edges through the real pinned pipeline and native
  runtime. No scalar rewrite, textual target-triple swap or LLVM-route
  execution counted as an MLIR consumer.
- **Checked ORC:** prepare/materialize every reachable worker before execution
  and pin immutable code/type/source images and tracker dependencies through
  all descendants, outputs, callbacks and cleanup. Session mutation, engine
  controls, SDK pins and public invocation/reentry gates remain caller-owned.
  Worker entries are private generated native thunks, not calls to public
  NativeFunction::run from foreign threads. Each thread creates a fresh CPU
  context. Close/reset/unload cannot release code while any domain thread,
  result/loan, output request or quarantined operation still needs it.

Old native counted blocks bind their invocation/context; atomic counters do not
make those blocks publishable between CPU tasks. The new CPU ABI needs
thread-safe **domain-owned** type/control/allocation identity and immutable
validated hooks plus separate per-thread execution contexts. Old native-v2 and
checked-JIT invocations retain their current mismatch/reentry rejection.
No shared mutable heap/context borrow, cross-invocation handle import or
reuse of an old context becomes legal through this proposal.

All four external routes retain scalar-only entry inputs/results. Internal
functions/workers retain the full ownership and ordered multi-result closure.
The new profile is rejected by constant evaluation, public C imports/exports,
foreign callbacks (even scalar-shaped), host owner/loan exports, JS/Worker
messaging, all Wasm targets, GPU/device launch and asynchronous adapters.
Such routes need independent thread/capture/lifetime/error contracts. The
bounded caller output dispatcher is the only specified host-effect bridge.
Unsupported reachable effects, worker entries, payloads or target operations
fail preflight before source output/allocation/thread launch; no fallback to
reference, scalar execution, another target or foreign Rust closure is allowed.

### CPU-T10 — Profile, package, ABI and authenticity cutover

The proposed CPU contract uses domain tag `khan-cpu-concurrency-v1`; it is a
new private ABI family, never an alias for an existing sharing ABI. Select
distinct target identities `reference-cpu-concurrency-v1`,
`native-llvm-cpu-concurrency-v1`, `native-mlir-cpu-concurrency-v1` and
`checked-jit-cpu-concurrency-v1`. Each binds exact target triple, DataLayout,
count width/ceiling/order, numeric atomic model/order/scope/alignment mapping,
runtime/source bytes, compiler/toolchain identity, checked failure policy,
carrier/lease/drop protocol and all effective limits. Existing ABI IDs and
descriptor versions remain byte-for-byte unchanged.

Use the next package manifest schema **8** and lock header **`khan-lock-v9`**.
The existing package parser admits schemas only through 7, and its current
sharing lock header is v8; these new versions are proposed, not admitted.
Reuse the existing closed TOML-compatible `Khan.toml` grammar, with exactly the
existing modular header fields, `schema_version = 8`,
`language_profile = "cpu-concurrency-experiment-0"`, `publish = false`, explicit
`[sources]` and optional `[dependencies]`. Do not add a second manifest syntax,
new manifest limit/target fields or a separate CPU artifact container.
Every dependency, including unused transitive packages, requires schema8 and
the same CPU source profile. Manifest7/lock8 and all older schemas retain their
exact meanings and reject CPU semantics; a flag cannot relabel them.
Source capture, dependency ordering, visibility/direct-import/root-entry
authority and original nominal declaration identity reuse existing package
rules unchanged.

Canonical interface records include binder ordinals/bounds; exact family,
Atomic versus ThreadAtomic scope identity and payload closure; ordered input
modes; zero/multiple result categories; each explicit input ordinal/tagged
loan path/permission; control-region restrictions; declared effects; worker
declaration/ground arguments; target/runtime ABI and schema versions. Canonical
implementation records additionally bind actual launch/call graphs, typed KIR,
complete joint lifetime/poststate facts, native carrier/lease/drop plans and
output protocol. Domain-separate these records from old returned-loan/sharing
hashes. Runtime TypeId/slot/thread addresses are never persistent identities.

Reuse the existing deterministic tab-separated lock records and ordering for
package profile, compiler SHA-256, target, root, language-profile, manifests,
captured sources and dependency edges. Package records retain manifest schema
and exact language profile. The final SHA-256 binds all preceding canonical
records and never includes itself. No new recursive record/value encoding,
general-purpose type-tag system or alternate hashing convention is introduced.

Lock9 additionally requires the following versioned contract records, in this
order before its prepared semantic record and final graph hash:

| Record | Required contract identity |
|---|---|
| `cpu-source-contract` | `khan-cpu-concurrency-v1` |
| `cpu-type-contract` | `cpu-concurrency-types-v1` |
| `cpu-worker-contract` | `cpu-concurrency-workers-v1` |
| `cpu-lease-contract` | `cpu-native-leases-v1` |
| `cpu-atomic-contract` | `CPU-MM1`, with exact numeric width/order/scope mapping |
| `artifact-abi` | The selected reference/LLVM/MLIR/checked-JIT CPU identity above |

Prepare `source-cpu-concurrency-semantic-v1` through the existing sealed
semantic-contract machinery, recording its exact hexadecimal canonical bytes
and SHA-256 in the same framing used for current prepared storage contracts.
Reuse existing canonical source, nominal type, binder, effect, joint lifetime,
tagged-loan, visibility and target-layout encoders. Add separately
domain-separated CPU type/control, worker/capture, native-lease and runtime
records for the complete inventories above. New control applications retain
their distinct intrinsic sort, original worker key/arguments or payload key,
derived capabilities and region restrictions; they cannot alias an ordinary
nominal constructor. Atomic and ThreadAtomic keep distinct intrinsic identities.
All fields, bounds, returned paths, active-arm glue, failure policies, effective
limits and numeric mappings participate in prepared identity.

Reference immutable images, native ELF/object files, emitted LLVM/MLIR modules
and ORC-owned code retain their existing physical forms. Their generated
metadata/descriptors carry an explicit CPU profile/target/runtime marker and
the corresponding prepared contract and layout/glue fingerprints, using the
existing metadata-generation and validation machinery. No marker relabels
an old shared-native-v2 context or descriptor as a CPU control. Standalone
preparation authenticates its original source witness without inventing a
package lock; package preparation authenticates the captured graph and lock9.

Lock validation recompiles/prepares the actual captured source under the
effective limits and compares the complete canonical bytes and physical target
contract, not only hashes. Unknown, missing, duplicate, reordered or truncated
records, stale source, wrong schema/profile/ABI, changed graphs or changed
contracts reject before output, allocation or thread launch. There is no
unlocked, old-schema or alternate-target fallback. A new lock/output is an
explicit nondestructive operation under existing installation/freshness rules;
this proposal neither rewrites old locks nor grants publisher authenticity.

Authenticate original standalone input units or the actual captured locked
package graph, including exact source bytes, declaration/template spans,
authorized routes and source freshness before artifact installation. Preserve
that immutable witness through specialization, executable-image construction,
backend preparation, caching and actual worker dispatch. Generated worker
thunks bind original declaration identity, not a flattened/generated name.
Reconstructed snippets, hand-built AST/KIR, a caller-supplied source hash,
equivalent-looking declarations or a host Rust test cannot authorize execution.
Hashes index canonical records; exact authenticated bytes/contracts decide
reuse. Unknown/missing/duplicate records, old descriptors, changed bounds or
loans, mismatched runtime/target and forged provenance reject before effects.

### CPU-T11 — Consumer-visible acceptance scenarios

These are required future positive/negative consumers, not executed tests or
new evidence. Derive expectations from this contract independently of the
implementation. Run the same original standalone and locked-package source on
each proposed backend, with actual linked runtime/artifact dispatch and exact
source diagnostics. Cover scalar and non-scalar closure together.

| Scenario | Required visible behavior |
|---|---|
| Ordered packs | Launch workers returning zero results, mixed scalars, Text/Bytes/Buffer owners, nested records/variants and multiple borrowed/owned results. Join exposes exactly declared order/categories; no synthetic Unit or scalar-only substitute. |
| Ownership transfer | Move an initialized Buffer with spare capacity through launch, channel, worker result and join; move nested atomic strong/weak and guarded outcomes. Observe original contents/owner obligation without retain/copy; moved names reject. |
| Scoped control capability | Move an explicitly typed transferable Sender/Receiver or earlier Task into a same-scope worker; preserve payload/interface bounds and actual control region. Reject crossing the scope, control borrowing across launch, aggregate/message storage or substituting that control for ordinary generic `T Transfer`. An explicit `Sender[T]` generic interface remains legal with T's data bounds and exact scope constraints. |
| Local and process/thread atomic closure | Construct/use local strong/weak and ThreadAtomic inside each thread. Reject capturing/sending those handles, even empty/dead or nested. Admit qualified AtomicShared/Weak and Atomic leaves with full payload bounds; reject atomic wrapping of confined storage and scope mismatch. |
| Recursive and empty cases | Transfer regular weak-back-edge records and actual nested variant/outcome arms, including empty affine cases. Invalid by-value cycles, wrong nominal context and inactive-owner destruction reject. |
| Explicit outer borrowing | Capture an outer Buffer/record by shared/exclusive lease; disjoint fields behave independently. Child mutations become visible after join; overlapping caller access, move/drop/unwrap and ancestor-ending reject while leased. |
| Inout failure poststate | Replace a borrowed handle slot or modify Buffer data and trap with all roots initialized: join may expose TaskError and actual writes/replacements remain. Trap after field.take leaves an inout hole: the entire domain fails with the original diagnostic, no parent failed arm resumes, all descendants join and actual partial owners clean once. Nested scopes cannot catch this domain failure. |
| Returned origin | Return a whole/field/strong-payload view explicitly rooted in the worker's borrowed input. Keep it after task.scope only with its authentic outer owner/ancestors alive. Another retained strong never reparents it. Reject local/take-backed, misindexed, range and partially published results. |
| Projected confined origin | Borrow a Share Text subtree from an outer local strong through CPU native backing; origin remains confined and loan-pinned. No worker local-count operation occurs. Reject projecting a subtree containing local handles/ThreadAtomic or mutable shared payloads. |
| Abandonment and early exit | Drop handles/outcomes, exit body normally or fail while children block. Scope still joins all children, ends views and destroys unclaimed/queued owners once. Body-local borrowed capture and fresh-control result escape reject statically. |
| Recovery and quotas | Exhaust scope slots, domain quota or native thread creation. Each rejection arm recovers identical incoming owners/value bits; borrowed parents regain exactly prior permissions. Joined slots become reusable; abandoned completed slots do not. |
| FIFO and terminal precedence | Race producers and close/cancel/disconnect; observe only permitted successful enqueue FIFO and the exact precedence table. Failed full/blocking sends recover their own incoming allocations, never queued substitutes. |
| Queue retirement | Cancel with queued data, gracefully close senders, close/drop receiver and drop final sender. Preserve/drain or retire owners exactly as specified; cancellation alone neither destroys FIFO nor reports a successful receive. |
| Failure identity | Trap in a child, join/handle or propagate its TaskError, and separately abandon a failure. Preserve originating code/source/span/ticket; cancel siblings without rollback. A valid completed return racing cancellation stays Completed. |
| First error and cleanup | Publish competing child/body/writer failures through the error gate. Select the earliest unhandled ticket in that specified order; observed errors do not reappear. Cleanup failure/uncertainty cannot produce successful values or erase original failure. |
| Non-Send output | Supply an ordinary non-Send writer; print from root and children while root/children block on channels/joins. Caller dispatch continues, acknowledged chunks preserve producer order, writer failure wakes all producers and retains the actual source error/prefix. |
| Shared budgets | Nest scopes and repeatedly spawn/join/move retained shared graphs. Total fuel/bytes/metadata/output remain bounded by one domain; completed, blocked, cyclic and quarantined storage cannot reset or evade charges. |
| Authenticity and code lifetime | Execute original package/source workers on real reference/LLVM/MLIR/ORC routes; change profile, source, ABI, generic bounds or returned paths and require pre-effect rejection. ORC reset/close cannot unload live worker/cleanup code. |
| Hostile source/KIR | Reject duplicate joins/receivers, hidden capture, forged lease/root/generation, borrowed channel data, missing moves/cleanup, omitted-source bypasses, altered effect/worker identity and scalar-shaped foreign callbacks before execution. |
| Terminal boundary | Exercise modeled ordinary failure cleanup separately from subprocess count-overflow/destructor abort. Never describe abort as recoverable cancellation, guaranteed whole-domain cleanup or rollback. |

P003-T03 remains unimplemented at the source/compiler/backend boundary until
these contracts have real end-to-end implementations and independent evidence.
The existing Rust task/channel component remains useful runtime machinery, not
a substitute for those source, lease, package, output and target obligations.
