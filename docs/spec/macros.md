---
normative: true
language_profile: macro-expansion-experiment-0
date: 2026-10-14
---

# Macro expansion and isolated build worker

This implements the P007-T04 / ADR-K017 compile-time execution package for the
private experimental compiler. It is a **source-to-source** pre-pass: the
production lexer, checker and reference evaluator are reused unchanged, and the
parser, AST and evaluator gain no macro nodes. It does not approve K017, mark any
criterion verified, or qualify the sandbox against a hostile native-code worker.

Two properties are kept separate everywhere, including in the manifest:

* **Deterministic declared-input transform.** The expansion depends only on the
  canonical request bytes (source, declared pinned inputs, seed, budgets,
  compiler identity, profile). `macros::expand` provides exactly this, in-process,
  and claims **no** operating-system isolation (`os-isolation none`).
* **Observed OS sandbox.** `macros::host::IsolatedExpander` runs the same code in
  a Linux bubblewrap sandbox and records what the supervisor observed
  (`os-isolation observed-bwrap` plus namespace identities, limits and digests).
  Configuration alone never produces that claim; a denied or unavailable sandbox
  is the explicit error `MX601`, never an unconfined run.

## Surface grammar

Macros are token-tree transformers over the ordinary Khan token stream. They run
before parsing; declarations are removed from the output and no macro syntax may
survive (`MX004`).

```ebnf
declaration = macro_decl | comptime_decl ;                 (* top level only *)
macro_decl  = "macro", name, "{", arm, { [ ";" | "," ], arm }, "}" ;
arm         = "(", pattern, ")", "=>", "{", template, "}" ;
comptime_decl = "comptime", "{", khan_source, "}" ;
pattern     = { pat_item } ;
pat_item    = token | group(pattern) | "$"name":"fragment
            | "$", "(", pattern, ")", [ "," | ";" ], ( "*" | "+" ) ;
fragment    = "tt" | "ident" | "int" | "lit" | "ty" | "block" ;
template    = { tpl_item } ;
tpl_item    = token | group(template) | "$"name
            | "$", "(", template, ")", [ "," | ";" ], ( "*" | "+" )
            | "$eval", "(", function, { argument }, ")"
            | "$include", "(", input_name, ")"
            | "$rand", "(", low, high, ")" ;
invocation  = name"!", ( "(" tokens ")" | "[" tokens "]" | "{" tokens "}" ) ;
```

`name!` is one lexer atom, so an invocation is that atom immediately followed by a
delimited group. Declarations are visible to the whole file. `$x:tt` is exactly one
token or one delimited group, so arguments that contain nested invocations are
matched with `$( $x:tt )*`. Matching is greedy and has no backtracking; the first
arm that consumes the entire argument wins. `*` matches zero or more and `+` one or
more repetitions (a `+` pattern with no elements fails to match; a template `+` over
an empty sequence is `MX003`), each with an optional `,` or `;` separator; a variable
must be used at the same repetition depth at which it was matched.

Transform semantics: expansion is a token-level source-to-source transform, not a
text-preserving one. The output is the deterministic token pretty-print (single
spaces, one newline after each top-level `}`); comments and original whitespace are
not reproduced. Exactness is carried by the map, not the formatting: every output
token has an origin (original-source byte range, macro-template token or generated
value), and the original bytes, expanded bytes and `span_map_bytes()` together are
the witnessed identity.

Hygiene: a template-introduced binder is (a) the atom after a template-introduced
`let` and (b) each parameter name of a template-introduced
`fn name ( p T, ... ) [-> r] { body }` (`word` signatures have no parameter names).
Binder scope is lexical: a `let` binder from its token to the end of the enclosing
template group, and a `fn` parameter in its parameter list and the following braced
body. Within scope, template-introduced occurrences of that spelling are renamed
`name_m<expansion>` (extended with `x` until it collides with no atom anywhere in the
request); outside it the same spelling is untouched. Atoms substituted from the call
site are never renamed, including inside a binder's scope, so a template cannot
capture a user binding and a user atom cannot be captured by a template one. Free
names resolve where the expansion lands.

`comptime { ... }` blocks are ordinary Khan source (no macro syntax), compiled once
with the request's profile by `compile_with_profile`. `$eval(f 1 2)` runs the
pure scalar function `f` through `const_eval::evaluate` (so purity analysis,
effect rejection `CE003`, and runtime budgets apply) and splices each result as a
literal token. `$include(name)` splices a declared input: `tokens` inputs are lexed
with the production lexer and may not contain `$`, `name!`, `macro` or `comptime`
(`MX204`); `octets` inputs become one escaped `b"\x.."` literal. `$rand(lo hi)`
yields an `i64` in `[lo, hi]` and requires a granted seed (`MX007` otherwise). The
generator is Khan-owned SplitMix64 with rejection sampling
(`khan-splitmix64-reject-v1`); identical request bytes give identical output, the
seed and algorithm are in the manifest, and the first output for seed 0 is
`0xE220A8397B1DCDAF`.

## Rust API (`khan::macros`)

| Item | Role |
|---|---|
| `ExpandRequest::new(source_id, source, compiler_sha256)` | Source, profile (default Legacy), `MacroLimits`, strictly ascending `DeclaredInput`s, optional seed. `validate()` re-hashes every input against its pin (`MX201`). |
| `DeclaredInput::new(name, kind, pinned_sha256, bytes)` | The pin is the grant. `host::capture_input(root, relative, name, kind, pin, max)` reads a file by relative, `O_NOFOLLOW`, regular-file, bounded components only (`MX205`). |
| `expand(&ExpandRequest) -> Result<Expansion, MacroError>` | In-process deterministic expansion. |
| `compile_expanded(&ExpandRequest)` / `compile_expansion(&Expansion, &ExpandRequest)` | Expand then call `compile_with_profile`; diagnostics are mapped back to original source (`MappedDiagnostic`). |
| `Expansion` | A *trusted* result: produced by `expand` in this process or by a fresh observed run of the pinned worker. Fields are private (`expanded()`, `map()`, `expansion_records()`, `manifest()`); nothing edits one. `locate`, `map_diagnostic`, `span_map_bytes()`, `manifest_text()`, `to_untrusted()`, `derives_same_as()`. |
| `UntrustedExpansion` | Anything decoded from bytes (`wire::decode_expansion`, `ExpansionCache::get`). Public fields, because it may be forged. `validate` is structural only; `into_verified(&req, producer)` mints an `Expansion` solely by exact agreement with a producer's rederivation. |
| `wire::{encode_request, request_digest, encode_expansion, decode_*}` | Canonical, length-bounded encodings; `request_digest` is the identity key. |
| `validate_expansion(&req, &untrusted)` | Structural provenance check (digests, token tiling, origin text, records, inputs). It cannot know whether a computed value (`$eval`, `$rand`, included bytes) is the true result. |
| `ExpansionCache` (Unix) | Directory-descriptor-pinned store of *candidates* (`get`, `put`, `evict`, `get_or_expand`). A hit is accepted only if the caller's producer rederives the same expansion; the cache never mints trust or an isolation claim. |
| `host::{inspect_binary, inspect_worker, IsolatedExpander, Sandbox, SandboxLimits, worker_main, install_worker_seccomp}` (Linux/glibc) | Sandboxed expansion and the worker entry point. |

`compile_expansion` and cache publication first call `Expansion::verify_request`,
which validates the request and rejects any canonical-request digest mismatch
before compilation/publication. Original bytes, source id, profile, grants and
their pins, seed, limits and compiler identity must all match the sealed expansion.
Rejection is `MX622`; `MappedDiagnostic.source_id` retains the expansion's original
source identity rather than adopting the mismatched request's.

The compiler's private `SourceWitness` still witnesses the checked **expanded**
source. It does not silently become an original-to-expanded transform certificate.
`Expansion::source_bundle(&matching_request)` separately captures an immutable
`DerivedSourceBundle`: actual original bytes, canonical request bytes (which also
contain the original source and grants), expanded bytes, exact `span_map_bytes()`,
and manifest bytes. Only a sealed expansion and its exact request construct it.
Its domain-separated digest is SHA-256 of `KMXBND\x01\0`, then each of canonical
request, expanded, map and manifest bytes preceded by its 64-bit little-endian byte
length. Read-only getters expose the captured bytes and digest. This derived bundle
is not a compiler certificate, authentication, or sandbox proof; the manifest alone
is not a witness. CLI/package owners retain the bundle alongside their actual
source drift checks and checked-program witness.

Origins are original-source byte ranges: `Source` (verbatim), `Template` (a token
introduced by a macro template, with its expansion id) and `Generated` (`$eval`,
`$include`, `$rand`). `ExpansionRecord`s give the macro, call span, definition
span, parent expansion and depth. A diagnostic on a macro-made token reports the
outermost invocation span and the innermost-first macro trace.

## Budgets and error codes

`MAX_INPUTS` (256), `MAX_INPUT_BYTES` (16 MiB per input), and
`MAX_REQUEST_BYTES` (64 MiB for the complete canonical payload) are public quotas
for source/grant acquisition. `ExpandRequest::canonical_request_bytes()` computes
the exact payload length without allocating or hashing: source, every declared
input including unused ones, names, digest strings, profile/compiler metadata,
21 limits, seed and all canonical framing. It rejects overflow as
`MX101 [request-bytes]` (too many inputs is `MX202`). `validate` runs this first,
before full input digest scans. Wire encoding/digesting and cache publication,
bundle capture and the isolated host share that preflight. Encoders return
`Result`, never allocate a whole rejected payload before checking its size.
Wire decoding also rejects oversized raw frames before decoding/copying fields.

Every budget is a hard limit, charged before the corresponding allocation or work.
Defaults (`MacroLimits::default()`): source 1 MiB, 100 000 lexer tokens, nesting
128, 256 macros, expansion depth 64, 10 000 expansions, 1 000 000 match steps,
4096 repetitions (exactly the cap is accepted; only a positive-length candidate beyond
it is `MX107`), 1 000 000 generated tokens, 64 MiB generated bytes (`MX114`: text plus
96 bytes per generated token, charged before every substitution, repetition and
`$include` allocation), 100 000 output tokens, 1 MiB output,
1024 evals, eval 1 000 000 analysis / 100 000 execution steps and 1 MiB heap.
Nesting and expansion depth are capped at 256 so recursion cannot exhaust a
default stack; the engine also bounds the combined recursion depth.

`MX001` delimiter/lexer syntax, `MX002` unknown macro or no matching arm,
`MX003` macro definition, `MX004` residual/smuggled macro syntax, `MX005` comptime
compile, `MX006` eval, `MX007` randomness; budgets `MX101`…`MX114` (the `budget`
field names the violated budget); `MX201` pin drift, `MX202` invalid
request/grant, `MX203` undeclared input, `MX204` macro syntax in an input, `MX205`
input capture; `MX301` cache integrity, `MX302` cache I/O, `MX303` cache conflict;
`MX601` sandbox unsupported, `MX602` identity mismatch, `MX610` wall time,
`MX611` CPU time, `MX612` memory, `MX613` output size, `MX614` forbidden system
call (seccomp SIGSYS), `MX620` protocol,
`MX621` abnormal worker exit, `MX622` provenance validation failed, `MX623`
cleanup failed, `MX624` worker refused to run.

## Sandbox

Prerequisites (Linux x86_64/glibc): a `bwrap` that can create unprivileged user,
IPC, mount, network, PID, UTS and cgroup namespaces; `/proc` on the host; the
`khan-macro-worker` binary. The reviewed identities are explicit inputs:

1. `inspect_binary(bwrap)` and `inspect_worker(worker)` produce the SHA-256 of
   the binary and of every ELF `DT_NEEDED` dependency (including the loader), each
   keyed by the path it is mapped at. RPATH/RUNPATH is refused. A caller pins those
   values; at every run they are recomputed and must match exactly (`MX602`).
2. `bwrap` is executed from the very inode that was hashed. The worker and its
   dependencies are copied from memfds into an otherwise empty root with
   `--ro-bind-data`, which is then remounted read-only. No host path is bound.
3. `--unshare-all --die-with-parent --new-session --clearenv --cap-drop ALL`,
   fixed argv, no inherited environment, and every inherited descriptor except
   the explicit ones made close-on-exec before exec (the worker closes any
   remainder). Bubblewrap sets the deterministic `PWD=/` after `--chdir /`;
   no other environment grant exists.
4. Supervisor-applied `RLIMIT_CPU` (soft = ceil(cpu_ms/1000) s, hard +1),
   `RLIMIT_AS`, `RLIMIT_NOFILE` (`max_fds` + mapped files + 16), `RLIMIT_CORE=0`,
   `RLIMIT_MEMLOCK=0`, `RLIMIT_MSGQUEUE=0`, and a **supervisor-loaded seccomp
   filter** (`bwrap --seccomp`, which also sets `no_new_privs`) that applies to
   whatever program is executed, not only to the cooperative worker: it kills the
   process (SIGSYS, reported `MX614`) on `fork`/`vfork`/`clone*`, sockets,
   `ptrace`, `process_vm_*`, namespace/mount calls, `io_uring`, `bpf`, key and
   module syscalls and every non-x86_64 ABI, and admits only the single `execve`
   that starts the reviewed program. A hostile native worker therefore cannot skip
   the filter by not installing it, cannot raise its hard limits, cannot disable
   the filter (`prctl(PR_SET_SECCOMP, 0)` fails and the filter stays) and sees no
   host file, environment, network or process; `IsolatedExpander::new` refuses
   `SandboxLimits { syscall_filter: false, .. }`, which exists only to measure the
   namespace layer alone. `RLIMIT_NPROC` is deliberately not set: it counts every
   process of the host user, so a low value would break the supervisor itself;
   process creation is stopped by the filter, the PID namespace and the wall
   deadline instead. The worker lowers `RLIMIT_NOFILE` to exactly `max_fds`, `RLIMIT_FSIZE` and
   `RLIMIT_CORE` to 0, then installs a seccomp filter (after the dynamic loader
   finished) that kills the process on `execve*`, `fork`/`vfork`/`clone*`, sockets,
   `ptrace`, `process_vm_*`, namespace/mount calls, `io_uring`, `bpf`, key and
   module syscalls and every non-x86_64 ABI. The worker exits 70 and runs nothing
   if any restriction cannot be installed.
5. The supervisor polls bounded stdin/stdout/stderr/info pipes. Wall-time
   expiry or output overflow SIGKILLs the process group; the sandbox's PID
   namespace ends all descendants, and reaping is bounded by `cleanup_ms`.

`SandboxLimits::default()`: 10 s CPU, 20 s wall, 1 GiB address space, 16 MiB
output, 16 descriptors, 8 KiB retained stderr, 2 s cleanup. The manifest records
bwrap/worker/dependency digests, the host and sandbox identity of each observed
namespace (`ipc mnt net pid uts`, plus `cgroup`/`user` when reported), the applied
limits, CPU and wall time used, and the worker's own report of its filter
(self-reported, so labelled `worker-reported`).

Time and entropy are not denied at the operating-system level (the vDSO clock and
`getrandom` are needed by the Rust runtime); the macro language simply has no
operation that reads them, and the only randomness is the seeded generator above.
`tests/macro_sandbox.rs` runs a real hostile native probe that never installs a
filter: file reads and writes (all `ENOENT`/`EROFS`-class errno, host files
untouched), sockets, fork bombs, `vfork`/`clone3`, `ptrace`, `unshare`, `mount`,
`io_uring`, `bpf` and filter-disable attempts (each `MX614`), limit-raising
(`EPERM`), an 8 GiB mapping (`ENOMEM`), memory blowup (`MX612`), CPU burning with
`SIGXCPU` ignored (`MX611`) and sleeping (`MX610`). Still outside what this proves:
a kernel, bubblewrap or seccomp-filter vulnerability, speculative-execution and
timing channels (the vDSO clock is allowed), the exercised x86-64 Linux/glibc
host only (other architectures refuse to run rather than run unfiltered, `MX601`),
and worker identities that were never reviewed. The filter, namespaces and limits
remain defence in depth; this is not a qualification of the sandbox.

## Result integrity and the trust boundary

A computed value is not self-evidently correct: a width-preserving edit of an
`$eval` literal with resealed digests is structurally valid. Digests in a file, a
reply or a cache entry are public and prove nothing about who produced them, so
this package does not use them as authentication and adds no host secret.

* Trust is a type. `Expansion` can only be created by `expand` or by
  `IsolatedExpander`, which mints one only from a fresh run of the reviewed,
  digest-pinned worker whose sandbox the host observed. Decoded data is an
  `UntrustedExpansion`, which the compiler entry points do not accept.
* `UntrustedExpansion::into_verified` and `ExpansionCache::get_or_expand` mint or
  serve a result only when an independent producer rederives exactly the same
  expansion, map and records. A cache hit therefore pays the producer's cost; the
  isolation claim of the result is the *fresh* run's. A cache file's recorded
  execution is a historical claim and is downgraded to `InProcess` on load.
* If rederivation must stay isolated, pass an `IsolatedExpander` as the producer.
  Rederivation never silently runs untrusted comptime in the calling process.
* One compromised pinned worker could lie consistently; `expand_cross_checked`
  requires two independently reviewed producers (for example separately built
  workers) to agree.
* The cache directory is opened once and used by descriptor
  (`openat`/`linkat`/`unlinkat`); renaming or symlink-substituting its path cannot
  redirect reads, publication or eviction. It must be owned by the caller and not
  group/other-writable.

## Scope of K017-AC04

The manifest records the build-capability grants this engine actually has
(declared pinned inputs, the seed) and generated-source provenance (origin map,
digests, observed sandbox). It deliberately does **not** execute or grant external
or privileged generators: K017 requires those to run in a separate, visibly
non-hermetic workflow, so the manifest line is
`external-generators not-executed-by-this-engine`, which is not an audit of any
generator. K017-AC04 is therefore not completed by this package; generator grants
and their provenance remain pending in that separate workflow and in the package
metadata owner's schema.

## Explicit private CLI

```sh
cargo build --locked --offline --manifest-path khan/Cargo.toml --bins
khan/target/debug/khan macro-identity khan/target/debug/khan-macro-worker -o /private/new-review.json
# Independently review the descriptor and pinned binaries before expansion.
khan/target/debug/khan expand /private/input.kh --review /private/new-review.json -o /private/new-expanded.kh --run
```

`macro-identity` captures identities; it does not grant review or publication
approval. `expand` requires the closed schema-v1 review descriptor and exact
current compiler identity. Linux/glibc isolation has no unconfined fallback.
`--check` checks expanded source; `--run` also executes the production reference
entry. Both preserve mapped diagnostics. Optional `--seed` and
`--input-root ROOT --input NAME:tokens|octets:SHA256:RELATIVE_PATH` grant only
explicit inputs. The CLI acquires at most 32 MiB across file grants, at most
16 MiB each and 256 grants; canonical request preflight independently caps 64 MiB.

All outputs must be new: `.kh`, `.macro.map.bin`, `.macro.request.bin`,
`.macro.manifest.txt` and `.macro.json`. The request retains original source and
grants; the receipt binds all derivation bytes, the source bundle and compiler.
The compiler witness remains expanded-source-only. Existing outputs, source
aliases, duplicate JSON keys and mismatched worker/compiler pins are rejected.

## Verification

```sh
cargo build --manifest-path khan/Cargo.toml --bin khan-macro-worker
cargo test --manifest-path khan/Cargo.toml --test macros --test macro_cache --test macro_sandbox
```

`tests/macros.rs` and `tests/macro_cache.rs` cover expansion, hygiene, budgets,
inputs, randomness, provenance forgeries and the cache. `tests/macro_sandbox.rs`
runs the real worker and a throwaway probe (compiled with `rustc` at test time and
never installed) through the real sandbox: files, environment, network, process
creation, inherited descriptors, CPU/wall/memory/output/descriptor exhaustion,
cleanup, identity pinning, unsupported-sandbox reporting, and the worker's real
seccomp filter in re-executed child processes. These are local observations on the
host that ran them, not release qualification.
