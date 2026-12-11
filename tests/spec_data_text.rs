//! Executable assertions for `docs/spec/data-types.md`, `text-bytes.md`,
//! the numeric-atomic descriptor rules of `scalar-semantics.md`, and the
//! checkable parts of ADR-K018 (safe indexing).

use khan::{
    ast::Type,
    check::LanguageProfile,
    cpu_atomic_contract::Scope,
    eval::{RunLimits, execute},
    source::Limits,
    type_context::{
        Capabilities, NominalIdentity, RawTypeTable, TypeContext, TypeContextError,
        TypeContextLimits, TypeDefinition,
    },
};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const KHAN: &str = env!("CARGO_BIN_EXE_khan");

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("khan-spec-data-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn file(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn khan(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(KHAN).args(args).output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

// ---- DATA-001: the constructor example -------------------------------------

/// data-types.md: the constructor example constructs and projects `Box[i64]` and
/// `Box[bool]` through checked generic words and prints exactly `42` and `true`;
/// the retained records example prints `2`.
#[test]
fn constructor_and_record_examples_print_their_documented_output() {
    let run = |source: &str| {
        let checked = khan::compile_with_profile(
            source,
            &Limits::default(),
            LanguageProfile::DataTypesExperiment0,
        )
        .unwrap();
        execute(&checked, "main", vec![], &RunLimits::default())
            .unwrap()
            .output
    };
    let constructors =
        std::fs::read_to_string(Path::new(ROOT).join("examples/constructors.kh")).unwrap();
    let records = std::fs::read_to_string(Path::new(ROOT).join("examples/records.kh")).unwrap();
    assert_eq!(run(&constructors), "42\ntrue\n");
    assert_eq!(run(&records), "2\n");
    // The documented `--language-profile data-types-experiment-0` CLI route agrees.
    for (example, expected) in [("constructors.kh", "42\ntrue\n"), ("records.kh", "2\n")] {
        let path = Path::new(ROOT).join("examples").join(example);
        let output = khan(&[
            "run".as_ref(),
            path.as_os_str(),
            "--language-profile".as_ref(),
            "data-types-experiment-0".as_ref(),
        ]);
        assert!(
            output.status.success(),
            "{example}: {}",
            text(&output.stderr)
        );
        assert_eq!(text(&output.stdout), expected, "{example}");
    }
    // Without the explicit profile the same text is rejected (legacy grammar).
    let path = Path::new(ROOT).join("examples/constructors.kh");
    assert!(!khan(&["check".as_ref(), path.as_os_str()]).status.success());
}

// ---- SCALAR-032/033/036, SCALARMM-006a: numeric atomic descriptors --------------

fn context(types: Vec<TypeDefinition>) -> TypeContext {
    TypeContext::validate(&RawTypeTable { types }, &TypeContextLimits::default()).unwrap()
}

fn reject(types: Vec<TypeDefinition>) -> TypeContextError {
    TypeContext::validate(&RawTypeTable { types }, &TypeContextLimits::default()).unwrap_err()
}

fn field(name: &str, ty: usize) -> khan::type_context::Field {
    khan::type_context::Field {
        name: name.into(),
        ty,
    }
}

fn nominal(name: &str) -> NominalIdentity {
    NominalIdentity {
        source_digest: [3; 32],
        declaration: name.into(),
        arguments: vec![],
    }
}

/// scalar-semantics.md: distinct ProcessAtomic/ThreadAtomic{scalar} descriptors
/// restricted to i32/i64/bool; affine owning leaves (not Copy, not Numeric);
/// process cells derive Transfer and Share, thread cells derive neither, and no
/// record, variant or atomic-shared wrapper launders a thread cell.
#[test]
fn atomic_cell_descriptors_derive_transfer_and_share_exactly_as_documented() {
    for scalar in [Type::I32, Type::I64, Type::Bool] {
        let process = context(vec![TypeDefinition::ProcessAtomic { scalar }]);
        let thread = context(vec![TypeDefinition::ThreadAtomic { scalar }]);
        let cell = |share: bool| Capabilities {
            copy: false,
            transfer: share,
            share,
            numeric: false,
            integer: false,
        };
        assert_eq!(
            process.capabilities_of(Type::Defined(0)).unwrap(),
            cell(true),
            "{scalar:?}"
        );
        assert_eq!(
            thread.capabilities_of(Type::Defined(0)).unwrap(),
            cell(false),
            "{scalar:?}"
        );
        assert_eq!(
            process.cpu_atomic(Type::Defined(0)),
            Some((Scope::Process, scalar))
        );
        assert_eq!(
            thread.cpu_atomic(Type::Defined(0)),
            Some((Scope::Thread, scalar))
        );
        // Records and tagged unions meet over their leaves: a thread cell anywhere
        // removes Transfer/Share; a process cell next to a Copy leaf keeps them.
        for (cell_def, transferable) in [
            (TypeDefinition::ProcessAtomic { scalar }, true),
            (TypeDefinition::ThreadAtomic { scalar }, false),
        ] {
            let c = context(vec![
                cell_def,                             // 0
                TypeDefinition::Primitive(Type::I64), // 1
                TypeDefinition::Record {
                    identity: nominal("Holder"),
                    fields: vec![field("cell", 0), field("n", 1)],
                }, // 2
                TypeDefinition::TaggedUnion {
                    identity: nominal("Choice"),
                    variants: vec![
                        khan::type_context::Variant {
                            name: "None".into(),
                            fields: vec![],
                        },
                        khan::type_context::Variant {
                            name: "Some".into(),
                            fields: vec![field("holder", 2)],
                        },
                    ],
                }, // 3
                TypeDefinition::AtomicShared { payload: 0 }, // 4
            ]);
            for index in [2usize, 3, 4] {
                let caps = c.capabilities_of(Type::Defined(index)).unwrap();
                assert!(!caps.copy, "{index} owns an affine cell");
                assert_eq!(
                    (caps.transfer, caps.share),
                    (transferable, transferable),
                    "type {index} over {scalar:?} process={transferable}"
                );
            }
        }
    }
    // Only i32, i64 and bool are admitted atomics; no unsigned/float/pointer cell,
    // no cell over a defined or buffer type, and descriptors cannot repeat.
    for scalar in [
        Type::F32,
        Type::F64,
        Type::BufferI64,
        Type::Defined(0),
        Type::Defined(1),
    ] {
        for thread in [false, true] {
            let cell = if thread {
                TypeDefinition::ThreadAtomic { scalar }
            } else {
                TypeDefinition::ProcessAtomic { scalar }
            };
            assert_eq!(
                reject(vec![TypeDefinition::Primitive(Type::I32), cell]),
                TypeContextError::InvalidAtomicScalar { owner: 1 },
                "{scalar:?} thread={thread}"
            );
        }
    }
    assert_eq!(
        reject(vec![
            TypeDefinition::ProcessAtomic { scalar: Type::I32 },
            TypeDefinition::ProcessAtomic { scalar: Type::I32 },
        ]),
        TypeContextError::DuplicateAtomic { owner: 1 }
    );
}

/// scalar-semantics.md: numeric-cell keys occupy a separate canonical domain
/// (legacy keys unchanged), and the existing source route rejects unsupported
/// cells even when no source word uses them.
#[test]
fn atomic_cell_keys_are_separate_and_source_routes_reject_unused_cells() {
    let legacy = TypeContext::legacy();
    let mut table = RawTypeTable::legacy().types;
    table.push(TypeDefinition::ProcessAtomic { scalar: Type::I64 });
    table.push(TypeDefinition::ThreadAtomic { scalar: Type::I64 });
    let with_cells = context(table);
    let hashes = [
        with_cells.hash_of(Type::Defined(6)).unwrap(),
        with_cells.hash_of(Type::Defined(7)).unwrap(),
    ];
    assert_ne!(hashes[0], hashes[1], "scope is part of the key");
    for scalar in [
        Type::I64,
        Type::I32,
        Type::Bool,
        Type::F32,
        Type::F64,
        Type::BufferI64,
    ] {
        let legacy_hash = legacy.hash_of(scalar).unwrap();
        assert_eq!(
            with_cells.hash_of(scalar).unwrap(),
            legacy_hash,
            "legacy key for {scalar:?} unchanged"
        );
        assert!(!hashes.contains(&legacy_hash));
    }
    // The ordinary source checker refuses any cell descriptor, used or not.
    for cell in [
        TypeDefinition::ProcessAtomic { scalar: Type::I32 },
        TypeDefinition::ThreadAtomic { scalar: Type::Bool },
    ] {
        let limits = Limits::default();
        let tokens = khan::lexer::lex("fn main() { }", &limits).unwrap();
        let mut program = khan::parser::parse(&tokens, &limits).unwrap();
        program.types.types.push(cell);
        let error = khan::check::check(program, &limits).err().unwrap();
        assert_eq!(error.code, "DT001");
        assert_eq!(
            error.message,
            "numeric atomic descriptors have no executable source representation, including unused entries"
        );
    }
}

/// scalar-semantics.md source typing of the atomic constructors under the
/// private CPU profile: only i32/i64/bool, cells are affine (no dup) and not
/// Numeric, and the constructor and scope must match. These rejections happen in
/// type inference, before any resource-budget stage.
#[test]
fn cpu_profile_atomic_source_types_reject_laundering_and_unsupported_scalars() {
    let scratch = Scratch::new("cpu-atomic");
    let check = |name: &str, body: &str| {
        let path = scratch.file(
            name,
            format!("fn main() effects [allocation trap] {{ {body} }}"),
        );
        let out = khan(&[
            "check".as_ref(),
            path.as_os_str(),
            "--language-profile".as_ref(),
            "cpu-concurrency-experiment-0".as_ref(),
        ]);
        assert!(!out.status.success(), "{body}");
        text(&out.stderr)
    };
    let stderr = check("f32.kh", "0.0f32 atomic.new [f32] scope.process drop");
    assert!(
        stderr.contains("CPU001: atomic operations require an explicit ground i32, i64 or bool"),
        "{stderr}"
    );
    let stderr = check("f64.kh", "0i64 atomic.new [f64] scope.thread drop");
    assert!(
        stderr.contains("CPU001: atomic operations require an explicit ground i32, i64 or bool"),
        "{stderr}"
    );
    // Cells are not Copy: dup is rejected for process and thread cells alike.
    for scope in ["process", "thread"] {
        let stderr = check(
            "dup.kh",
            &format!("0i32 atomic.new [i32] scope.{scope} let c c dup drop drop"),
        );
        assert!(
            stderr.contains("E0205: dup requires a Copy value"),
            "{scope}: {stderr}"
        );
    }
    // Cells are not Numeric and not scalars.
    let stderr = check("neg.kh", "0i32 atomic.new [i32] scope.process neg");
    assert!(
        stderr.contains("E0205: numeric operand required"),
        "{stderr}"
    );
    let stderr = check("add.kh", "0i32 atomic.new [i32] scope.process 1i32 +");
    assert!(
        stderr.contains("E0205: nominal/ground types differ: type#"),
        "{stderr}"
    );
    let stderr = check("print.kh", "0i32 atomic.new [i32] scope.process println");
    assert!(
        stderr.contains("E0205: buffer printing is not implemented"),
        "{stderr}"
    );
    // The constructor scope and the access scope must agree; widths must agree.
    let stderr = check(
        "scope.kh",
        "0i32 atomic.new [i32] scope.thread let c c atomic.load [i32] order.acquire scope.process drop c drop",
    );
    assert!(
        stderr.contains("E0205: nominal/ground types differ: type#"),
        "{stderr}"
    );
    let stderr = check("width.kh", "0i32 atomic.new [i64] scope.process drop");
    assert!(
        stderr.contains("E0205: nominal/ground types differ: i32 and i64"),
        "{stderr}"
    );
}

/// scalar-semantics.md: an `in Atomic[T]` (or same-thread `in ThreadAtomic[T]`)
/// operand authorizes only the typed synchronized-access words with the matching
/// scope; neither a generic Copy binder, an ordinary integer, nor arithmetic on a
/// cell grants interior mutation.
#[test]
fn cpu_profile_in_atomic_authorizes_only_typed_synchronized_access() {
    let scratch = Scratch::new("cpu-in-atomic");
    let check = |name: &str, source: &str| {
        let path = scratch.file(name, source);
        khan(&[
            "check".as_ref(),
            path.as_os_str(),
            "--language-profile".as_ref(),
            "cpu-concurrency-experiment-0".as_ref(),
        ])
    };
    let load = "c atomic.load [i32] order.acquire scope.process";
    let store = "c 1i32 atomic.store [i32] order.release scope.process";
    for (name, body, ret) in [("load.kh", load, " -> i32"), ("store.kh", store, "")] {
        let out = check(
            name,
            &format!(
                "fn f(in c Atomic[i32]){ret} effects [] {{ {body} }} fn main() effects [] {{}}"
            ),
        );
        assert!(out.status.success(), "{name}: {}", text(&out.stderr));
        assert_eq!(text(&out.stdout), "checked 2 functions\n");
    }
    for (name, source, expected) in [
        // Wrong constructor/scope pairing is a type error, in both directions.
        (
            "thread-as-process.kh",
            "fn f(in c ThreadAtomic[i32]) -> i32 effects [] { c atomic.load [i32] order.acquire scope.process } fn main() effects [] {}",
            "E0205: nominal/ground types differ: type#",
        ),
        (
            "process-as-thread.kh",
            "fn f(in c Atomic[i32]) -> i32 effects [] { c atomic.load [i32] order.acquire scope.thread } fn main() effects [] {}",
            "E0205: nominal/ground types differ: type#",
        ),
        // A generic Copy binder is not an atomic cell.
        (
            "generic.kh",
            "word w generic [T] where [T Copy] [T -- i32] effects [] { atomic.load [i32] order.acquire scope.process } fn main() effects [] {}",
            "G002: template w: generic types cannot be equated: parameter 0:0 and type#",
        ),
        // Ordinary arithmetic or assignment on a loaned cell is not mutation.
        (
            "arith.kh",
            "fn f(in c Atomic[i32]) effects [] { c 1i32 + } fn main() effects [] {}",
            "E0205: nominal/ground types differ: type#",
        ),
        (
            "assign.kh",
            "fn f(in c Atomic[i32]) effects [] { c 1i32 = } fn main() effects [] {}",
            "E0203: unknown word or binding =",
        ),
        // A plain integer parameter is not an atomic operand.
        (
            "plain-int.kh",
            "fn f(c i32) -> i32 effects [] { c atomic.load [i32] order.acquire scope.process } fn main() effects [] {}",
            "E0205",
        ),
    ] {
        let out = check(name, source);
        assert!(!out.status.success(), "{name}");
        assert!(
            text(&out.stderr).contains(expected),
            "{name}: {}",
            text(&out.stderr)
        );
    }
}

/// scalar-semantics.md CPU-A7: bool cells are 1-byte canonical storage, i32 cells
/// 4-byte, i64 cells 8-byte, with minimum alignments 1, 4 and 8; containing
/// layouts keep each cell's alignment (no packing, no overlap).
#[test]
fn host_atomic_cells_have_the_documented_size_alignment_and_keep_it_in_containers() {
    use khan::cpu_atomic::{Atomic, ThreadAtomic};
    use std::mem::{align_of, offset_of, size_of};
    assert_eq!(
        (size_of::<Atomic<bool>>(), align_of::<Atomic<bool>>()),
        (1, 1)
    );
    assert_eq!(
        (size_of::<Atomic<i32>>(), align_of::<Atomic<i32>>()),
        (4, 4)
    );
    assert_eq!(
        (size_of::<Atomic<i64>>(), align_of::<Atomic<i64>>()),
        (8, 8)
    );
    assert_eq!(
        (
            size_of::<ThreadAtomic<bool>>(),
            align_of::<ThreadAtomic<bool>>()
        ),
        (1, 1)
    );
    assert_eq!(
        (
            size_of::<ThreadAtomic<i32>>(),
            align_of::<ThreadAtomic<i32>>()
        ),
        (4, 4)
    );
    assert_eq!(
        (
            size_of::<ThreadAtomic<i64>>(),
            align_of::<ThreadAtomic<i64>>()
        ),
        (8, 8)
    );
    #[repr(C)]
    struct Holder {
        flag: Atomic<bool>,
        wide: Atomic<i64>,
        mid: Atomic<i32>,
        local: ThreadAtomic<bool>,
    }
    assert_eq!(offset_of!(Holder, flag), 0);
    assert_eq!(
        offset_of!(Holder, wide),
        8,
        "i64 cell stays 8-aligned behind a 1-byte cell"
    );
    assert_eq!(offset_of!(Holder, mid), 16);
    assert_eq!(offset_of!(Holder, local), 20);
    assert_eq!(align_of::<Holder>(), 8);
    assert_eq!(size_of::<Holder>(), 24);
}

// ---- ADR-K018: safe indexing ---------------------------------------------------

/// ADR-K018 (CPU half): an out-of-range, negative or overflowing index/length
/// raises a defined trap with the source span, before any access: empty
/// allocations admit no element, negative inputs and byte-length overflow are
/// rejected, and nothing wraps or clamps.
#[test]
fn cpu_checked_indexing_traps_with_defined_codes_before_any_access() {
    let run = |body: &str| {
        let source = format!("fn main() {{ {body} }}");
        execute(
            &khan::compile(&source).unwrap(),
            "main",
            vec![],
            &RunLimits::default(),
        )
        .map(|result| result.output)
    };
    let code = |body: &str| run(body).expect_err(body).code;
    assert_eq!(
        code("4 buffer.new let b b 4 buffer.get println b buffer.drop"),
        "R005"
    );
    assert_eq!(
        code("4 buffer.new let b b -1 buffer.get println b buffer.drop"),
        "R005"
    );
    assert_eq!(
        code("0 buffer.new let b b 0 buffer.get println b buffer.drop"),
        "R005"
    );
    assert_eq!(
        code("1 buffer.new let b b 9223372036854775807 buffer.get println b buffer.drop"),
        "R005"
    );
    assert_eq!(
        code("4 buffer.new let b b 4 9 buffer.set b buffer.drop"),
        "R005"
    );
    assert_eq!(
        code("4 buffer.new let b b -1 9 buffer.set b buffer.drop"),
        "R005"
    );
    assert_eq!(code("-1 buffer.new buffer.drop"), "R105");
    // Element count times element size overflows the byte length: rejected.
    assert_eq!(code("9223372036854775807 buffer.new buffer.drop"), "R105");
    // A zero-length allocation is valid and has length 0; in-range access works
    // and the failing store leaves earlier stores observable but writes nothing.
    assert_eq!(
        run("0 buffer.new let b b buffer.len println b buffer.drop").unwrap(),
        "0\n"
    );
    let source = "fn main() { 4 buffer.new let b b 3 9 buffer.set b 3 buffer.get println b 4 9 buffer.set b buffer.drop }";
    let checked = khan::compile(source).unwrap();
    let mut sink = Vec::new();
    let failure =
        khan::eval::execute_with_writer(&checked, "main", vec![], &RunLimits::default(), &mut sink)
            .unwrap_err();
    assert_eq!(String::from_utf8(sink).unwrap(), "9\n");
    assert_eq!(failure.code, "R005");
    assert_eq!(
        failure.span.start,
        source.rfind("buffer.set").unwrap(),
        "span points at the failing store"
    );
    // Unchecked or masked-access words do not exist in the checked profile.
    for word in [
        "buffer.get.unchecked",
        "buffer.unchecked",
        "buffer.get.masked",
        "tile.load.masked",
    ] {
        assert_eq!(
            khan::compile(&format!("fn main() {{ 1 buffer.new {word} }}"))
                .err()
                .unwrap()
                .code,
            "E0203",
            "{word}"
        );
    }
}

/// ADR-K018 (GPU lowering half, no device): the elementwise profile only lets the
/// proved invocation index address storage; adding even a zero offset is rejected
/// with E0503; and the emitted WGSL guards every storage access with an explicit
/// length check that records the failing index in the fault word before returning,
/// rather than a clamp/select that would hide an out-of-range load.
#[test]
fn gpu_index_proof_and_emitted_wgsl_guard_precede_every_storage_access() {
    let scratch = Scratch::new("gpu-guard");
    let build = |name: &str, source: &str| {
        let kernel = scratch.file(&format!("{name}.kh"), source);
        let wgsl = scratch.0.join(format!("{name}.wgsl"));
        let out = khan(&[
            "build".as_ref(),
            kernel.as_os_str(),
            "--target".as_ref(),
            "webgpu-wgsl".as_ref(),
            "-o".as_ref(),
            wgsl.as_os_str(),
        ]);
        (out, wgsl)
    };
    // Proved index only.
    let (rejected, wgsl) = build(
        "offset",
        "kernel bad(in x Buffer<u32>, inout y Buffer<u32>) {\n    y gpu.index x gpu.index 0u32 gpu.add.wrap gpu.load gpu.store\n}\n",
    );
    assert!(!rejected.status.success());
    assert!(
        text(&rejected.stderr).contains("E0503: GPU accesses require the proved gpu.index; arbitrary/scatter indexing is unsupported"),
        "{}",
        text(&rejected.stderr)
    );
    assert!(!wgsl.exists(), "a rejected kernel installs no artifact");
    // Accepted kernel: the guard text precedes every storage access.
    let (built, wgsl) = build(
        "ok",
        "kernel ok(in x Buffer<u32>, inout y Buffer<u32>) {\n    y gpu.index x gpu.index gpu.load gpu.store\n}\n",
    );
    assert!(built.status.success(), "{}", text(&built.stderr));
    let shader = std::fs::read_to_string(&wgsl).unwrap();
    let guard = shader
        .find("if (i >= arrayLength(&b0) || i >= arrayLength(&b1)) {\n    _ = atomicMin(&fault, i);\n    return;\n  }")
        .expect("explicit per-binding length guard that records the faulting index");
    let first_load = shader.find("b0[").expect("load");
    let first_store = shader.find("b1[").expect("store");
    assert!(
        guard < first_load && guard < first_store,
        "guard must dominate every access:\n{shader}"
    );
    assert!(
        shader.contains("if (i >= params.length) { return; }"),
        "dispatch-size guard"
    );
    assert!(
        !shader.contains("clamp(") && !shader.contains("select(") && !shader.contains(" % "),
        "no clamped/masked/modulo index substitute:\n{shader}"
    );
}

// ---- TEXT-005 / TEXT-006: the Wasm loader contract ------------------------------

fn node_json(script: &str, args: &[&Path]) -> serde_json::Value {
    let loader = Path::new(ROOT).join("web/wasm-runtime.mjs");
    let output = Command::new("node")
        .args(["--input-type=module", "-e", script])
        .arg(&loader)
        .args(args)
        .output()
        .expect("node (v24) must be on PATH to execute the emitted Wasm");
    assert!(
        output.status.success(),
        "{}\n{}",
        text(&output.stdout),
        text(&output.stderr)
    );
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", text(&output.stdout)))
}

fn build_text_wasm(scratch: &Scratch, name: &str, source: &str) -> (PathBuf, PathBuf) {
    let kh = scratch.file(&format!("{name}.kh"), source);
    let wasm = scratch.0.join(format!("{name}.wasm"));
    let out = khan(&[
        "build".as_ref(),
        kh.as_os_str(),
        "--language-profile".as_ref(),
        "text-bytes-experiment-0".as_ref(),
        "--target".as_ref(),
        "wasm32-web".as_ref(),
        "-o".as_ref(),
        wasm.as_os_str(),
    ]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let manifest = wasm.with_extension("web.json");
    (wasm, manifest)
}

const TEXT_MAIN: &str = r#"fn main() effects [allocation trap host-io] {
    "İ😀e\u{301}" let text
    text text.len println
    text text.scalars println
    text 1 text.scalar println
    text 2 6 text.slice.copy text.print
    "\n" text.print
    b"\xc4\xb0" bytes.decode text.print
    "\n" text.print
}
"#;

/// text-bytes.md: the schema-5 module is loaded with its `.web.json` through
/// `web/wasm-runtime.mjs`; output needs an explicit callback; the wrapper table
/// exposes scalar-only entries; the documented instance ceilings are the
/// manifest's defaults and exactly one unit above any of them is refused; output
/// is cumulative; a failing output callback traps, drains owners and poisons.
#[test]
fn text_wasm_loader_requires_output_authority_and_pins_instance_ceilings() {
    let scratch = Scratch::new("text-loader");
    let (wasm, manifest_path) = build_text_wasm(&scratch, "text", TEXT_MAIN);
    let script = r#"
import {readFile} from 'node:fs/promises';import {pathToFileURL} from 'node:url';
const {instantiatePackage}=await import(pathToFileURL(process.argv[1]));
const bytes=await readFile(process.argv[2]);const manifest=JSON.parse(await readFile(process.argv[3],'utf8'));
const res={manifest:Object.fromEntries(['schema_version','abi_version','language_profile','max_memory_bytes','max_resource_bytes','max_resource_handles','max_octet_work','max_output_bytes'].map(k=>[k,manifest[k]])),
  functions:manifest.functions};
async function attempt(label,fn){try{res[label]={ok:true,v:(await fn())??null};}catch(e){res[label]={ok:false,code:e.code??null,message:String(e.message)};}}
await attempt('no-output',()=>instantiatePackage(manifest,bytes,{}));
await attempt('run',async()=>{let out='';const p=await instantiatePackage(manifest,bytes,{output:s=>out+=s});p.call('main');const s=p.snapshot();p.dispose();return {out,s};});
for(const [k,v] of [['max_resource_bytes',16777217],['max_resource_handles',4097],['max_octet_work',8388609],['max_output_bytes',1048577],['max_memory_bytes',16777217]])
  await attempt(`${k}+1`,()=>instantiatePackage({...manifest,[k]:v},bytes,{output:()=>{}}));
await attempt('output-option+1',()=>instantiatePackage(manifest,bytes,{output:()=>{},maxOutputBytes:1048577}));
await attempt('cumulative-output',async()=>{let o='';const p=await instantiatePackage(manifest,bytes,{output:s=>o+=s,maxOutputBytes:25});const r=[];
  for(let i=0;i<2;i++){try{p.call('main');r.push('ok');}catch(e){r.push(e.code);}}const s=p.snapshot();return {r,o,state:s.state,h:s.resource_handles,b:s.resource_bytes};});
await attempt('callback-throws',async()=>{const p=await instantiatePackage(manifest,bytes,{output:()=>{throw new Error('boom');}});let code;try{p.call('main');}catch(e){code=e.code;}const s=p.snapshot();return {code,state:s.state,h:s.resource_handles,b:s.resource_bytes};});
await attempt('reentry',async()=>{let p;let inner='none';p=await instantiatePackage(manifest,bytes,{output:()=>{try{p.call('main');inner='accepted';}catch(e){inner=e.message;}}});let outer='ok';try{p.call('main');}catch(e){outer=e.code;}return {inner,outer,state:p.snapshot().state};});
process.stdout.write(JSON.stringify(res));
"#;
    let json = node_json(script, &[&wasm, &manifest_path]);
    // Schema 5 identity and the documented defaults.
    assert_eq!(json["manifest"]["schema_version"], 5);
    assert_eq!(json["manifest"]["abi_version"], "text-bytes-wasm-0");
    assert_eq!(
        json["manifest"]["language_profile"],
        "text-bytes-experiment-0"
    );
    assert_eq!(json["manifest"]["max_resource_bytes"], 16_777_216);
    assert_eq!(json["manifest"]["max_resource_handles"], 4096);
    assert_eq!(json["manifest"]["max_octet_work"], 8_388_608);
    assert_eq!(json["manifest"]["max_output_bytes"], 1_048_576);
    assert_eq!(json["manifest"]["max_memory_bytes"], 16_777_216);
    // The public wrapper table is scalar-only (here: the zero-argument entry).
    let functions = json["functions"].as_object().unwrap();
    assert_eq!(functions.len(), 1);
    assert_eq!(functions["main"]["inputs"], serde_json::json!([]));
    assert_eq!(functions["main"]["outputs"], serde_json::json!([]));
    // Output requires an explicit callback.
    assert_eq!(json["no-output"]["ok"], false);
    assert_eq!(
        json["no-output"]["message"],
        "module requires explicit output authority"
    );
    assert_eq!(json["run"]["v"]["out"], "9\n4\n128512\n😀\nİ\n");
    assert_eq!(json["run"]["v"]["s"]["state"], "ready");
    for field in ["resource_bytes", "resource_handles", "resource_roots"] {
        assert_eq!(json["run"]["v"]["s"][field], 0, "{field}");
    }
    // One unit above each documented ceiling is refused before initialization.
    for (key, message) in [
        ("max_resource_bytes+1", "invalid resource byte budget"),
        ("max_resource_handles+1", "invalid resource handle budget"),
        ("max_octet_work+1", "invalid octet/output limits"),
        ("max_output_bytes+1", "invalid octet/output limits"),
        ("max_memory_bytes+1", "invalid feature/memory contract"),
        ("output-option+1", "invalid output budget"),
    ] {
        assert_eq!(json[key]["ok"], false, "{key}");
        assert_eq!(json[key]["message"], message, "{key}");
    }
    // Output is cumulative across calls (the first call prints 19 bytes of 25),
    // exhaustion is R104 and poisons the instance with every owner drained.
    assert_eq!(
        json["cumulative-output"]["v"]["r"],
        serde_json::json!(["ok", "R104"])
    );
    assert_eq!(json["cumulative-output"]["v"]["state"], "poisoned");
    assert_eq!(json["cumulative-output"]["v"]["h"], 0);
    assert_eq!(json["cumulative-output"]["v"]["b"], 0);
    assert_eq!(json["callback-throws"]["v"]["code"], "R104");
    assert_eq!(json["callback-throws"]["v"]["state"], "poisoned");
    assert_eq!(json["callback-throws"]["v"]["h"], 0);
    assert_eq!(json["callback-throws"]["v"]["b"], 0);
    // Calling back into a running instance from the output callback is rejected
    // without disturbing the outer call.
    assert_eq!(json["reentry"]["v"]["inner"], "Wasm instance is executing");
    assert_eq!(json["reentry"]["v"]["outer"], "ok");
    assert_eq!(json["reentry"]["v"]["state"], "ready");
}

/// text-bytes.md: octet work is cumulative across calls (8,388,608 default),
/// failed attempts charge work and poison, the 16 MiB payload and 4,096 handle
/// ceilings are shared across buffers and octets, and a trap drains owners.
#[test]
fn text_wasm_octet_work_payload_and_handles_are_cumulative_and_shared() {
    let scratch = Scratch::new("text-budget");
    let source = r#"
fn work() -> i64 effects [allocation trap] { "abcdefghijklmnop" let t t text.len }
fn bad() -> i64 effects [allocation trap] { b"\xff" bytes.decode let t t text.len }
fn buf() -> i64 effects [allocation trap] { 4 buffer.new let b b buffer.len b buffer.drop }
fn txt() -> i64 effects [allocation trap] { "x" let t t text.len }
fn both() -> i64 effects [allocation trap] { 4 buffer.new let b "x" let t b buffer.len t text.len + b buffer.drop }
fn exact() -> i64 effects [allocation trap] { 2097152 buffer.new let b b buffer.len b buffer.drop }
fn beyond() -> i64 effects [allocation trap] { 2097153 buffer.new let b b buffer.len b buffer.drop }
fn shared_fit() -> i64 effects [allocation trap] { 2097151 buffer.new let b "abcdefgh" let t b buffer.len t text.len + b buffer.drop }
fn shared_over() -> i64 effects [allocation trap] { 2097151 buffer.new let b "abcdefghi" let t b buffer.len t text.len + b buffer.drop }
fn main() effects [] {}
"#;
    let (wasm, manifest_path) = build_text_wasm(&scratch, "budget", source);
    let script = r#"
import {readFile} from 'node:fs/promises';import {pathToFileURL} from 'node:url';
const {instantiatePackage}=await import(pathToFileURL(process.argv[1]));
const bytes=await readFile(process.argv[2]);const manifest=JSON.parse(await readFile(process.argv[3],'utf8'));
async function fresh(patch,calls){
  const p=await instantiatePackage({...manifest,...patch},bytes,{output:()=>{}});
  const r=[];for(const c of calls){try{r.push(String(p.call(c)));}catch(e){r.push(e.code??e.message);}}
  const s=p.snapshot();return {r,state:s.state,h:s.resource_handles,b:s.resource_bytes};
}
const res={};
// Work is cumulative: one call of `work` costs between 41 and 64 units.
res.work_default=await fresh({}, Array(20).fill('work'));
res.work_64=await fresh({max_octet_work:64}, ['work','work','work']);
res.work_40=await fresh({max_octet_work:40}, ['work']);
res.trap=await fresh({}, ['bad','work']);
res.handles_1=[await fresh({max_resource_handles:1},['buf']),await fresh({max_resource_handles:1},['txt']),await fresh({max_resource_handles:1},['both'])];
res.handles_2=await fresh({max_resource_handles:2},['both']);
for(const c of ['exact','beyond','shared_fit','shared_over'])res[c]=await fresh({},[c]);
process.stdout.write(JSON.stringify(res));
"#;
    let json = node_json(script, &[&wasm, &manifest_path]);
    let all_ok =
        |value: &serde_json::Value| value["r"].as_array().unwrap().iter().all(|v| v == "16");
    assert!(all_ok(&json["work_default"]) && json["work_default"]["state"] == "ready");
    // A 64-unit allowance admits one call and the second exhausts it (R100),
    // after which the instance is poisoned and refuses further calls.
    assert_eq!(json["work_64"]["r"][0], "16");
    assert_eq!(json["work_64"]["r"][1], "R100");
    assert_eq!(json["work_64"]["r"][2], "Wasm instance is poisoned");
    assert_eq!(json["work_64"]["state"], "poisoned");
    // A single call already exceeds 40 units: the failed attempt is charged.
    assert_eq!(json["work_40"]["r"][0], "R100");
    assert_eq!(json["work_40"]["state"], "poisoned");
    // An invalid-UTF-8 decode traps (TX102), poisons, and no owner stays live.
    assert_eq!(json["trap"]["r"][0], "TX102");
    assert_eq!(json["trap"]["r"][1], "Wasm instance is poisoned");
    assert_eq!(json["trap"]["state"], "poisoned");
    assert_eq!(
        (json["trap"]["h"].clone(), json["trap"]["b"].clone()),
        (0.into(), 0.into())
    );
    // A single handle is enough for a buffer or a text, not for both: the
    // handle budget is one pool shared across buffers and octets.
    assert_eq!(json["handles_1"][0]["r"][0], "4");
    assert_eq!(json["handles_1"][1]["r"][0], "1");
    assert_eq!(json["handles_1"][2]["r"][0], "R105");
    assert_eq!(json["handles_2"]["r"][0], "5");
    // 16 MiB payload: exactly 2,097,152 i64 elements fit; one more does not; and
    // the same payload pool is shared with octets (8 more bytes fit, 9 do not).
    assert_eq!(json["exact"]["r"][0], "2097152");
    assert_eq!(json["beyond"]["r"][0], "R105");
    assert_eq!(json["shared_fit"]["r"][0], "2097159");
    assert_eq!(json["shared_over"]["r"][0], "R105");
}

// ---- SCALAR-020: the Wasm float formatter against the Rust oracle ------------------

fn node_tests(file: &str, names: &[&str]) {
    let pattern = names
        .iter()
        .map(|name| {
            name.chars()
                .flat_map(|c| {
                    if "\\^$.|?*+()[]{}".contains(c) {
                        vec!['\\', c]
                    } else {
                        vec![c]
                    }
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("|");
    let output = Command::new("node")
        .current_dir(ROOT)
        .args(["--test", "--test-reporter=tap", "--test-timeout=600000"])
        .arg(format!("--test-name-pattern={pattern}"))
        .arg(file)
        .output()
        .expect("node (v24) must be on PATH to run the Wasm host tests");
    let stdout = text(&output.stdout);
    assert!(
        output.status.success(),
        "{file}: {stdout}\n{}",
        text(&output.stderr)
    );
    assert!(stdout.contains("# fail 0"), "{stdout}");
    for name in names {
        assert!(
            stdout.lines().any(|line| {
                let line = line.trim_start();
                line.starts_with("ok ") && line.contains(&format!("- {name}"))
            }),
            "node test `{name}` did not pass in {file}:\n{stdout}"
        );
    }
}

/// scalar-semantics.md: the Wasm host formats binary32 separately from JS
/// binary64, expands exponent notation, keeps signed zero and checks binary64
/// decimal midpoints; a seeded actual-Rust formatting oracle (compiled with
/// `rustc` from the repository's own source of `Display`) must agree.
#[test]
fn wasm_float_formatters_match_the_actual_rust_display_oracle() {
    node_tests(
        "web/test/format-scalars.test.mjs",
        &[
            "formatters match actual Rust from_bits Display for fixed-seed float bits and edges",
            "formatters preserve signed zero, nonfinite spelling and fixed decimal notation",
        ],
    );
}
