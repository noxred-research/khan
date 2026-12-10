# Private native object cache

This experimental Linux x86-64 profile stores actual ORC-produced pre-link
objects for the [checked JIT](checked-jit.md). It is opt-in and remains local.
It does not qualify K012 or another target, authenticate publishers, or sandbox
malicious code. The compiler, OS, pinned LLVM and processes of the same user
remain trusted.

`ScalarJit::load_pinned_local_llvm_with_cache(&Path)` enables the cache explicitly.
The default constructor has no disk cache. `Repl::with_private_jit_cache` and
`serve_with_backend_and_cache` provide the corresponding native REPL path.

```sh
khan/target/debug/khan repl --execution experimental-llvm-orc --jit-cache "$private_cache_dir"
```

Here `private_cache_dir` is an absolute private directory. The CLI refuses this
option without explicit experimental native execution, for reference execution
and for LSP. All options are checked before source input or cache creation.

Actual source compilation retains compiler-owned exact input units and
declaration/template extents after the full parser/checker succeeds. Cloning
preserves that witness; consuming and rechecking an AST drops raw-source
authority. In-memory keys encode relevant exact declarations/templates plus
checked AST/KIR, signatures, effects, ownership, profile and embedded spans.
Persistent batch keys additionally encode the entire original input, selected
definitions, all canonical concrete records and stable compatibility facts.
Hash equality alone never grants a hit; exact key bytes must match.

Stable compatibility includes the running executable SHA256, compiler/runtime
source fingerprints and ABI, pinned LLVM identity, explicit empty direct-LLVM
pass pipeline, numeric policy and actual LLJIT triple/layout/host CPU/features.
The running executable is pinned through `/proc/self/exe` and hashed with a
512 MiB bound. Invocation pointers and runtime function addresses are excluded
from persistent keys. New engines rebind current runtime symbols and exact
retained callee addresses, then eagerly materialize every selected body and
wrapper before publishing a code map. Source/ownership/foreign/expansion
admission still precedes every cache lookup.

Sharing uses the v4 executable-object compatibility encoding. Keys include the
closed descriptor graph, joint source lifetimes, exact physical row layout,
generated glue and the counted kernel, checked adapter and runtime sources.
Runtime/context addresses remain invocation-local and are rebound on a hit.
Every source, ownership and physical-frame admission check still runs before
reuse. A changed sharing contract rebuilds the whole sharing artifact; only an
exact unchanged artifact claims reuse. Detached handles retain their original
artifact and layout until execution and cleanup finish. This does not grant
serialized package, Wasm, foreign or source cross-thread execution authority.


The cache directory must be an absolute path of at most 4,096 bytes, owned by
the current effective user with mode 0700. A held descriptor pins directory
authority. Entries require regular single-link files owned by that user with
mode 0600; reads use no-follow/nonblocking opens. Internal version, declared
lengths, key hash, exact key bytes, object hash and stable metadata gate object
bytes before LLVM receives them. Hashes provide integrity; private ownership
and permissions provide the trust boundary.

Publication writes a held anonymous file, syncs its bytes and links it atomically
under a new name. Existing entries are never overwritten or borrowed for cleanup.
A nonblocking directory lock serializes compliant publishers. Entry count is
bounded to 256 and total logical file lengths to 512 MiB. Captured objects are
bounded to 32 MiB; canonical comparison/persistent key encoding uses a 4 MiB
arena, and source witnesses in this JIT profile admit at most 1 MiB of input
bytes. Witness metadata has a separate 1 MiB copy cap. These bounds do not
describe physical RSS, executable memory, stack size or wall-clock time.

Missing or rejected records rebuild through actual native compilation. A
hash-valid object rejected by LLVM is discarded with its failed engine before
fresh compilation; it never enters the current code map. Cache lock, budget,
write or durability failures do not cause reference execution. Directory
configuration errors fail before source input. Corrupt existing records remain
unadmitted; new-only publication can report another diagnostic until the
operator removes that record. Objects are published only after all lookups and
health checks succeed.

`take_cache_diagnostics()` reports bounded J004 failures, retaining underlying
LLVM causes. The REPL prints these through its bounded output path and can
continue using successfully rebuilt native code. `incremental_stats` reports
object-hit/publication flags; a persistent hit creates an owned engine while
compiling zero functions through LLVM. In-memory exact hits still create no
engine. These observations make no speed claim.

Actual tests cover separate-process reuse across address randomization, a
changed running executable, source/comments/profile/generic changes, partial
batch relocation, retained handles, resource cleanup, source diagnostics,
record corruption and hash-valid malformed-object rebuilds. Filesystem probes
cover pinned-directory replacement, symlinks, hardlinks, FIFOs, permissions,
publication locks and budgets. The privileged wrong-owner fixture is conditional
in the nonroot environment; its full qualification remains open.

Key and damage sweeps: one unit test flips every byte of a stored record with
three masks, truncates it to every shorter length and extends it by every length
up to a header's width; none returns an object. Every single-byte mutation and
the length mutations of a stored key miss. A second unit test encodes one
persistent key per mutation of every compatibility byte, the compatibility
length, the selected-definition subset, checked profile, body, name, signature,
effect row, added function, source offset and comment, and requires all keys to
be distinct; another does the same for package source ids, written aliases and
imported text. `persistent_jit_keys` drives the real loader: each mutation of a
shared-ownership program (constant, helper name, added function, offsets, comment,
handle family, effect row, record name, field name and field order) publishes its
own record and never loads another, and every program hits its own unchanged
record afterwards. Damage at header-field boundaries, key and object offsets of a
real record, and truncations of a shared record, each rebuild with a J004
diagnostic, never load, never replace the record and still execute correctly.
Package programs are not eligible for the persistent cache (they are leaf-origin
programs), so package identity is covered at the key encoder only.

`aot_orc_equivalence` runs the same sources through the reference evaluator, a
`khan build --experimental-llvm` executable and five ORC paths (one-entry compile,
cold publishing generation, unchanged incremental generation, full generation and a
fresh loader hitting the published object). Output, trap code and message agree for
Local and Atomic strong/weak counts, dead and empty weaks, owned Text/Bytes records,
mixed-family variants, returned loans, buffer payloads and traps with live owners.
All ORC paths release the same ordered reservations and report zero live handles and
bytes; legacy buffers also match the reference evaluator's release trace. AOT cleanup
is observed only as terminal failure status after output flush, not as a release trace.

Package incremental caching/lock identities, multiversion CPU policy, every
cache-key component's complete qualification matrix, broader filesystem/target
profiles, performance methodology, physical resource bounds and the actual
MLIR pipeline remain required. All original plans/tasks/ADRs/criteria stay in
scope; no whole task or criterion is qualified by this implementation.
