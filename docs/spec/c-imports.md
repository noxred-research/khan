---
normative: true
language_profile: unsafe-c-imports-0
date: 2026-10-10
---

# Experimental scalar and Copy-record C imports

Khan can declare fixed scalar C functions, and functions taking and returning checked Copy records of those scalars, and call their actual linked implementations through the experimental native LLVM backend. Combined with [C exports](c-abi.md), this permits an actual C caller to enter Khan, have Khan call C, and receive the result. This is a limited implementation of P002-T04 and ADR-K015; it does not accept the proposed ADR or complete its callback, ownership and platform qualification criteria.

Record imports (data-types-experiment-0, System V x86-64 only) use the layouts, struct definitions and calling-convention lowering specified in [C exports, Copy aggregates](c-abi.md#copy-aggregates) and [Aggregate imports](c-abi.md#aggregate-imports); the paragraphs below describe the scalar surface and apply to record imports except where that section says otherwise. Admission requires a Copy record, so an owning record in an extern signature is rejected with E0209 or K001 by the checker and F001 by header and native generation. Every backend other than native LLVM refuses foreign calls whatever their types.

## Declaration and explicit unsafe call

```khan check
extern c fn foreign_add(left i64, right i64) -> i64;

fn result() -> i64 {
    20 22 unsafe.call foreign_add
}
```

`extern c fn` introduces a declaration, terminated by a semicolon, with no Khan body. Its source name is its exact external C symbol. Parameters use ordinary scalar value syntax, or a Copy record name in the data profile. Forward declarations and calls are resolved before checking bodies. Import aliases, variadics, pointers, callbacks, buffers and foreign ownership modes are excluded. `c` is contextual in the declaration and remains a legal ordinary parameter name.

Only `unsafe.call name` may invoke an imported function. A plain `name` call is rejected with F002, and `unsafe.call` cannot target a local Khan function or an undeclared symbol. The call consumes its declared input stack and produces its declared output stack. The explicit marker identifies the unsafe foreign operation; it does not establish that the foreign implementation is correct. A Khan wrapper may contain the unsafe call and expose a normal Khan signature, but its author owns the foreign contract.

The AST represents imports as `FunctionKind::ExternC` and calls as `NodeKind::ForeignCall`. Constructed ASTs undergo the same checks: imported bodies, implicit foreign calls and buffer interfaces cannot bypass source checking.

## C representation and implementation obligations

The wire types are the same as `c-scalar-out-0`: `i32`/`i64` use `int32_t`/`int64_t`, `f32`/`f64` use `float`/`double`, and `bool` uses `uint32_t`. Khan passes booleans as zero or one and normalizes every nonzero foreign boolean result to true. A zero-result function returns C `void`; one result returns directly. Multiple results return C `void` and append one typed output pointer per result in Khan stack order.

For `extern c fn foreign_pair() -> (i64, bool);`, the prototype is:

```c
void foreign_pair(int64_t *k_out0, uint32_t *k_out1);
```

The compiler creates separate correctly typed, aligned stack objects for these result slots. It allocates them once in the Khan function prologue and initializes each slot to zero before every dynamic call, including loop iterations. It reads the slots after a normal return. Initialization avoids reading indeterminate storage; it is **not** a check that C wrote every promised result. The C implementation must assign all outputs, stay within the supplied objects, retain no pointers to them and return normally according to the declared prototype.

The foreign implementation must not unwind, throw or `longjmp` across Khan frames, interfere with Khan runtime ownership state, or use its arguments under a conflicting prototype. Khan traps after or during a foreign boundary terminate the process using the existing runtime failure rule. Prior output is retained. There is no recoverable foreign error status, callback recovery contract, fault isolation or sandbox. Unsafe C can violate process memory safety; scalar-only signatures do not change that fact.

## Foreign boundary guard (P008-T03, PF08)

The contract above is trusted, but its most common violations are now detected instead of silently continuing with skipped Khan cleanups. Every foreign call in a native LLVM module is an `invoke` under a per-function landing pad (personality `__gcc_personality_v0`), bracketed by `khan_foreign_enter`/`khan_foreign_leave` with the calling frame address, and every C export first calls `khan_foreign_entry_check`. The runtime (`runtime/native.rs`) turns violations into `R13x` diagnostics followed by `abort()` (SIGABRT, no Khan cleanup):

| Code | Violation |
|---|---|
| `R130` | A C++ exception or other unwind left the foreign callee and reached a Khan frame, including when a caller above Khan would have caught it. |
| `R131` | The foreign callee left Khan frames by `longjmp` or another non-local exit: a recorded foreign frame is dead when the process exits or when an export is entered again. |
| `R132` | Re-entry from foreign code into Khan exceeded 256 nested foreign calls on one thread. |
| `R133` | The live buffer bytes or handles changed across a foreign call (for example foreign code called `khan_buffer_new`), which a conforming import cannot do. Checked only while a single thread uses Khan; once a second thread enters a foreign call the comparison is disabled for the process, while `R130`-`R132` stay active per thread. |

`tests/c_abi_foreign_unwind.rs` runs real C and C++ foreign code (clang, gcc, clang++, g++) for each code, for scalar and Copy-record imports, and shows that well-behaved code, including one level of re-entry and thousands of calls, is unaffected. Modules without foreign imports contain none of this. Still trusted: foreign code that corrupts memory outside the buffer accounting, uses its arguments under a conflicting prototype, or violates the contract in ways that leave these counters unchanged; `longjmp` that is never followed by process exit or re-entry; signal-handler or thread tricks outside the checked paths. This is not a sandbox, and no checking is done on platforms other than the exercised x86-64 Linux/glibc toolchain.

## Verified IR and generated declarations

`ForeignCall { callee, arguments, outputs }` is an explicit unsafe effect in typed KIR. It is distinct from a checked local `Call`. The verifier checks operand definitions, dominance, scalar result types, supported symbol syntax, bounded arity and globally identical prototypes for each external symbol. A foreign symbol cannot collide with a Khan function name, encoded native implementation symbol or the reserved runtime symbols. Export generation also rejects aliases that would interpose an imported symbol.

The SSA resource verifier receives the same checked IR. Foreign calls have no buffer operands or results, so they neither manufacture ownership facts nor transfer a hidden resource through this interface. Local buffers remain subject to ordinary source ownership checking and cleanup. This establishes the Khan-side interface only; it does not prove behavior of linked C code.

`kir::foreign_prototypes(&VerifiedProgram)` derives a deterministic map from the actual foreign-call instructions. The sealed verifier rejects conflicting prototypes, including in directly constructed IR. Unused source import declarations are not emitted as native functions, effects or prototypes. `c_abi::imports_header(&VerifiedProgram)` emits the needed C11/C++ declarations and scalar representation assertions. A generated export header includes these same import declarations when its program calls imports.

Foreign implementations should include the generated header. The actual C compiler then diagnoses a conflicting definition, as an integration test demonstrates. This checks the source definition against the generated prototype; it is not a runtime check of an arbitrary prebuilt object, proof of all C behavior or a cryptographic artifact binding. Remaining application, macro and linker namespace collisions are the foreign build's responsibility.

Imports use the existing C symbol restrictions, at most 64 scalar arguments and 16 results per declaration, and at most 128 distinct called external symbols per verified module. Frontend/KIR bounds remain active. F001 identifies invalid foreign interfaces, F002 invalid call syntax, F003 conflicting/colliding KIR prototypes and F004 unsupported execution paths.

## Unsupported paths fail before effects

The reference evaluator has no foreign resolver. Before execution, it checks every block of the selected entry's transitive local call graph, including untaken branches, and rejects any foreign effect before output or buffer allocation. Selecting an extern declaration as the entry also fails. Unrelated pure functions remain executable.

Constant evaluation rejects foreign effects during its transitive purity analysis. MLIR emission rejects a module containing foreign calls before producing IR. The compiler's Wasm build rejects extern declarations/foreign calls; this experiment does not invent a browser import ABI or host resolver. `kir::reject_foreign_calls` supplies the common checked-IR preflight for unsupported backends. Only the explicitly experimental native LLVM path emits the real C calls.

## Executed evidence

`tests/c_imports.rs` compiles actual C definitions against generated headers, assembles the actual emitted LLVM module with `llvm-as`, links it with the native runtime and runs the result. It covers C→Khan→C scalar/mixed-result calls, bool normalization, void calls, one million repeated multiresult calls with initialized reused slots, prototype mismatch diagnosed by Clang, ordinary/undeclared-call rejection, constructed AST/IR bypass attempts, resource-interface rejection and output preservation on an arithmetic trap after a foreign call. It also checks reference, constant and MLIR rejection before effects, including transitive calls and untaken branches.

Observed local execution uses Clang/LLVM 23.1.7 on x86-64 Linux. This is implementation evidence for the exercised environment, not an approved toolchain pin or evidence for AArch64, Windows, macOS, browsers, callbacks, records, public pointer/length loans or arbitrary foreign libraries.

The CLI emits the import header with `khan build source.kh --emit c-imports -o imports.h`. For executable builds, repeat `--link-c file.c` with `--experimental-llvm`. At most16 regular UTF-8 C translation units of1MiB each are snapshotted into the private build directory. Each compiles with the generated header forcibly included, so a conflicting definition fails before output installation. C source changes during compilation are rejected, and output cannot replace a language/C input or its hard-link alias.

These are standalone translation units with system headers; an adjacent private include tree is not implicitly copied or searched. Arbitrary prebuilt objects, automatic library resolution, transitive header/toolchain hashing and a C compilation sandbox are outside this CLI contract. The native output is installed only after successful compile/link and input checks; source artifacts emitted by separate commands are individually atomic rather than one transactional package.
