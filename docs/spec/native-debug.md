# Private scalar native debugging

`scalar-dwarf-native-v1` is an opt-in, standalone Legacy scalar debug contract.
It is a native-debug prerequisite for P007, not a DAP implementation or qualification.
No LLDB, lldb-dap, GPU, JIT, browser, package, or full-target claim follows from it.

## Explicit routes

```sh
khan build fixture.kh --experimental-llvm \
  --native-debug scalar-dwarf-native-v1 -o private-program
khan build fixture.kh --experimental-llvm \
  --native-debug scalar-dwarf-native-v1 --emit llvm -o private-program.ll
```

Both routes require `--experimental-llvm`. Only `--emit llvm` is admitted as an
inspection artifact for the real LLVM assembler. Executables use Clang `-O0 -g`;
the trusted Rust runtime keeps its existing optimized, non-debug static-library
build. For debug builds only, `llvm-objcopy --strip-debug` removes inherited Rust
standard-library debug sections from that private runtime archive before linking.
Code, ordinary symbols, and unwind data remain. Khan IR/object debug sections and
the final executable are never stripped. This isolates the explicitly non-debug
runtime and avoids unrelated mixed-runtime DWARF string-offset contributions.
The full linked executable must still pass DWARF verification; no runtime errors
are filtered or ignored. The runtime is not source-debug qualified by this contract.

The five existing scalar types are admitted: `i64`, `i32`, `bool`, `f32`, `f64`.
Functions return zero or one scalar. Multi-output signatures are rejected with
`ND001` before metadata allocation; no tuple-return debug ABI is claimed. Ordinary
native multi-output emission remains unchanged.
Legacy `Buffer<i64>` and all other resource/aggregate values are rejected,
including internal temporaries and unused resource functions. C declarations and
foreign calls are rejected even when unreachable. No ABI handle is advertised as
a source payload. Packages, module witnesses/import routes, other language
profiles, C wrappers/exports/imports, `--link-c`, lexical native-view contracts,
Wasm, GPU, JIT, MLIR, and non-build commands are outside this authority.

Without `--native-debug`, existing native emission and optimization routes stay
unchanged. No old native cache, schema, partial layout, or JIT authority changes.

## Source authority and private artifacts

The checked library entry point is:

```rust
pub fn emit_debug_llvm(
    program: &CheckedProgram,
    entry: &str,
    source: &str,
    source_basename: &str,
) -> Result<String, Diagnostic>
```

The emitter internally requires the compiler-owned original source witness.
It compares the exact original UTF-8 bytes with `source`, rejects module/multi-unit
witnesses, and checks each original function declaration identity and span.
Rechecking a public raw AST does not recreate witness authority. No public raw
witness, proof getter, raw-AST debug entry, or verified-KIR debug entry is exposed.

`source_basename` is debugger identity, not permission to read files. It must be
a nonempty relative ASCII basename of letters, digits, underscore, dot, or hyphen;
`.` and `..` are rejected. The CLI derives it from the requested source filename.
Other UTF-8 filename bytes become `_HH`; no absolute host directory enters the
generated debug metadata. This transformation can produce identical basenames
for different requested files; the exact source hash still distinguishes bytes.

The CLI separately owns the requested source path and captured source bytes.
It rereads that requested source before installing the debug artifact and refuses
installation if bytes changed during compilation. The library does not acquire
filesystem permission from a basename or witness. Debuggers may need an
operator-selected source directory or explicit remapping for transformed names.
No automatic remap, source download, source lookup capability, or filesystem
permission is granted.

Debug outputs must be new. Exclusive same-filesystem hard-link installation
refuses existing files and symlinks, including paths created during compilation.
Private staging directories use Unix mode `0700` in the creating `mkdir` syscall,
not a later chmod. LLVM outputs use `0600` and
executables `0700`. Existing source/output protection remains in force. Platforms
without Unix permission semantics fail closed. Operators must keep these files
outside website exports, docs-export trees, and release artifacts; nothing here
publishes them or silently makes an arbitrary output directory private.

## Actual metadata and available values

The LLVM module contains real `DICompileUnit`, `DIFile`, `DISubprogram`,
`DISubroutineType`, scalar basic types, lexical scopes, `DILocation`,
`DILocalVariable`, LLVM 23 `#dbg_value` records, and debug module flags. Source
function names and the exact encoded LLVM linkage names are both recorded.
Khan has no assigned standard DWARF language code. `DW_LANG_C_plus_plus` is an
explicit debug-name compatibility carrier, not Khan's source-language identity.
The producer records `sourceLanguage:Khan debugNameCarrier:C++` and the source hash.
This encoding exists because GDB's C and unknown-language symbol readers search
linkage names, while its C++ reader retains original `DW_AT_name` separately from
the real encoded `DW_AT_linkage_name`. A custom `0x8000` language did not support
the required original-name breakpoint in the observed local GDB run. C11 would
not supply the required separate source/linkage-name behavior either.

This is not a C++ frontend, C++ syntax, C++ ABI qualification, or a C++ expression
evaluation contract. Only the already-admitted Khan scalar values and source names
are described. GDB uses `set language c++` for this narrow name/value presentation
and no target function calls or arbitrary source expressions. LLVM accelerator
tables are omitted with `nameTableKind: None`; GDB indexes the complete, verified
DIEs itself. No encoded-name breakpoint fallback or fabricated alias substitutes
for `break square` acceptance.

Source spans are original UTF-8 byte offsets. DWARF line numbers and columns are
one-based; columns count UTF-8 bytes, not Unicode scalars or UTF-16 code units.
LF starts a new line; CR remains a byte. Span boundaries must be valid original
UTF-8 boundaries inside the current original function.

Each named scalar parameter refers to its actual `%argN` SSA argument, verified
against the function's source-name mapping. Local value records require all of:

- An original lexical `let` binding in the current source function.
- A unique name across that function's parameters and local bindings.
- An exact scalar definition whose actual `ValueId` carries that source name.
- Either an immediate original producer with the exact defining instruction span,
  or a real scalar SSA consumer after the binding inside its original lexical
  scope. KIR verification supplies the consumer's dominance proof.
- A scalar value and the original binding's lexical scope and location.

Aliases can refer to the same actual scalar SSA value without inventing storage.
Phi-only, shadow-ambiguous, unused non-immediate, or unavailable locals are omitted,
not invented. This is a deliberately conservative availability contract, not complete
source-variable reconstruction. Backend register allocation can still make a
value unavailable after its live range. Optimized-away values are not fabricated.

Instruction-generated operations use the original instruction span. Function
prologues, phi values, entry/wrapper bodies, synthetic control flow, and ordinary
KIR terminators have no asserted exact source stepping location. A function with
no source instructions can consequently have no exact source stepping point.
No exact terminator-stepping guarantee follows from nearby instruction metadata.

`DIFile` uses MD5 because LLVM's DWARF v5 file table supports MD5, not SHA-256.
MD5 is debugger identity only. The compilation-unit producer embeds the original
SHA-256 `sourceHash`; the private LLVM record also embeds it. Exact byte comparison
supplies source authority. A separate domain-separated `debugContractHash` binds
the sanitized basename, source bytes, and debug LLVM bytes. Its domain is
`KHAN-SCALAR-DWARF-NATIVE-V1\0`; it is not an old native cache key or permission.

## Logical allocation ceilings

Admission reserves expansion before native normalization or metadata copies.
Limits measure logical bytes/nodes, not allocator overhead, RSS, or process memory.

| Budget | Ceiling |
|---|---:|
| Original source UTF-8 bytes | 1,048,576 |
| Sanitized source basename bytes | 255 |
| Source function/name or binding-name bytes | 128 |
| Functions | 1,024 |
| Combined scalar inputs and output per function | 32 |
| Scalar outputs per function | 1 |
| Original source AST nodes | 16,384 |
| Line-start entries | 131,072 |
| DWARF UTF-8 byte column | 65,535 |
| Line-index bytes on a 64-bit host | 1,048,576 |
| Metadata nodes | 32,768 |
| Rendered metadata bytes | 8,388,608 |
| Original SSA identifier | 65,536 |
| Shared logical LLVM output bytes | 67,108,864 |

The preflight reserves conservative function, block, instruction, name, and
metadata expansion against these ceilings. An instruction or block reserves
16 KiB plus bounded parameter spelling. The function's name/instruction cross-product
also reserves 128 bytes per prospective value record before alias emission.
Metadata nodes and bytes are checked
again when emitted. No whole-source copy is needed for the line index or MD5
padding. Logical allocation quota refusal returns `ND900` before an output is staged.
Missing or unsupported authority and invalid basename identity return `ND001`;
existing parse/check failures retain their
diagnostics. No cache is read or written by the debug route.

## Local acceptance evidence

Run the dedicated test after integration freezes:

```sh
cargo test --manifest-path khan/Cargo.toml --test native_debug -- --nocapture
```

Local prerequisites: LLVM 23-compatible `llvm-as`, Clang, `llvm-dwarfdump`,
`llvm-objcopy`, `readelf`, `md5sum`, GDB, and the existing Rust runtime compiler. Missing tools
produce a named prerequisite/start failure; tests do not install or download them.

The fixed fixture uses `square(x i64)` with argument `12`, a source local
`squared = 144`, a same-SSA `alias = 144`, and two main calls producing `288`. The test assembles real LLVM,
compiles and independently verifies the Khan object, builds/runs the private
executable, verifies the whole linked artifact's actual DWARF, inspects ELF sections,
and checks the original names, encoded linkage, file checksum, source hash, line,
and UTF-8 byte column. GDB exercises `break square`, `next`, `step`, `frame`, stack,
arguments, and available local values against that same fixed executable.
Local values are inspected at line 5 before `identity`, after the multiplication
and both bindings have executed. The frame location is checked with the values;
an entry or pre-assignment stop is not allowed to claim initialized locals.
Another fixed native fixture intentionally loops forever, then exercises deadline
cleanup and checks that the actual killed target was reaped. Five-scalar debug
and ordinary native executables are also compared, and a real Clang build with a
controlled source-byte mutation must refuse installation.
Multi-output refusal tests also assemble ordinary native multi-output LLVM and
check that both debug routes leave absent or existing output paths untouched.

GDB runs batch mode with `-nx -nh`, auto-load and debuginfod disabled, a generated
fixed command file, and no user expressions or target-code evaluation. Tool and
direct target runs have deadlines; Linux timeout cleanup also captures and kills
the actual child's bounded descendant chain, allowing GDB to reap its inferior
before forcing process-group termination and reaping the spawned child. Captured
output and output-file sizes are bounded. No successful evidence is
claimed until those actual commands run locally. LLDB/lldb-dap and DAP acceptance
remain separate prerequisites.
