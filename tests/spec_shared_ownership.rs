//! Executed assertions for `shared-ownership.md` sections 1, 7.3, 8 (lexical cleanup)
//! and 11.2/11.4/11.5 (native and selected Wasm routes). Everything here drives real
//! compiled source: the reference evaluator, the `khan` CLI (native LLVM and the
//! shared Wasm targets), the emitted modules and, through Node, the real private
//! loader. None of it fakes a runtime result.
#![cfg(all(
    target_arch = "x86_64",
    target_os = "linux",
    target_env = "gnu",
    target_has_atomic = "ptr"
))]

use khan::{
    check::LanguageProfile,
    eval::{self, RunLimits},
};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

const PROFILE: &str = "shared-ownership-experiment-0";

// ---------------------------------------------------------------------------
// Observation allocator: in-order sizes of deallocations on the current thread.
// ---------------------------------------------------------------------------

const LOG_CAPACITY: usize = 4096;
thread_local! {
    static LOGGING: Cell<bool> = const { Cell::new(false) };
    static LOG_LEN: Cell<usize> = const { Cell::new(0) };
    static LOG: [Cell<usize>; LOG_CAPACITY] = const { [const { Cell::new(0) }; LOG_CAPACITY] };
}
struct Observing;
unsafe impl GlobalAlloc for Observing {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        let _ = LOGGING.try_with(|logging| {
            if logging.get() {
                let _ = LOG_LEN.try_with(|length| {
                    let at = length.get();
                    if at < LOG_CAPACITY {
                        let _ = LOG.try_with(|log| log[at].set(layout.size()));
                        length.set(at + 1);
                    }
                });
            }
        });
        unsafe { System.dealloc(pointer, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Observing = Observing;

fn observe<R>(body: impl FnOnce() -> R) -> (R, Vec<usize>) {
    LOG_LEN.with(|length| length.set(0));
    LOGGING.with(|logging| logging.set(true));
    let result = body();
    LOGGING.with(|logging| logging.set(false));
    let frees =
        LOG_LEN.with(|length| LOG.with(|log| log[..length.get()].iter().map(Cell::get).collect()));
    (result, frees)
}

fn compile(source: &str) -> khan::CheckedProgram {
    khan::generics::compile_with_profile(
        source,
        &Default::default(),
        &Default::default(),
        LanguageProfile::SharedOwnershipExperiment0,
    )
    .unwrap()
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "khan-spec-shared-own-{}-{name}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.join(name);
        fs::write(&path, text).unwrap();
        path
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn khan(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(arguments)
        .output()
        .unwrap()
}
fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
fn path(value: &Path) -> &str {
    value.to_str().unwrap()
}
fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
fn is_digest(value: &Json) -> bool {
    value.as_str().is_some_and(|value| {
        value.len() == 64
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// Build a standalone shared Wasm module; returns `(wasm, sidecar)` paths.
fn build_wasm(
    dir: &Scratch,
    source: &Path,
    target: &str,
    output: &str,
    exports: &[(&str, &str)],
) -> (PathBuf, PathBuf) {
    let out = dir.join(output);
    let mut arguments = vec![
        "build",
        path(source),
        "--language-profile",
        PROFILE,
        "--target",
        target,
        "-o",
        path(&out),
    ];
    let pairs: Vec<String> = exports.iter().map(|(a, b)| format!("{a}={b}")).collect();
    for pair in &pairs {
        arguments.push("--export");
        arguments.push(pair);
    }
    let result = khan(&arguments);
    assert!(
        result.status.success(),
        "build {target} failed: {}",
        text(&result.stderr)
    );
    let sidecar = out.with_extension("web.json");
    (out, sidecar)
}

// ---------------------------------------------------------------------------
// SHAREDOWN-008 / SHAREDOWN-087 -- lexical cleanup (reference evaluator)
// ---------------------------------------------------------------------------

const BIG: [usize; 3] = [1000, 2000, 3000];
fn payload(c: char, size: usize) -> String {
    c.to_string().repeat(size)
}
/// Deallocation order of the three distinctly sized text payloads.
fn payload_order(frees: Vec<usize>) -> Vec<usize> {
    frees
        .into_iter()
        .filter(|size| BIG.contains(size))
        .collect()
}
fn handles(family: &str) -> String {
    format!(
        "\"{}\" {family}.shared.new[Text] \"{}\" {family}.shared.new[Text] \"{}\" {family}.shared.new[Text]",
        payload('a', 1000),
        payload('b', 2000),
        payload('c', 3000)
    )
}

#[test]
fn locals_params_and_payload_fields_release_in_reverse_order_and_escapees_transfer_first() {
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let effects = "effects [allocation trap nontermination-possible]";
        let limits = RunLimits::default();
        let new =
            |c: char, size: usize| format!("\"{}\" {family}.shared.new[Text]", payload(c, size));

        // Locals drop in reverse declaration order at scope end.
        let program = compile(&format!(
            "fn main() {effects} {{ {} let a {} let b {} let c }}",
            new('a', 1000),
            new('b', 2000),
            new('c', 3000)
        ));
        let (result, frees) = observe(|| eval::execute(&program, "main", vec![], &limits));
        result.unwrap();
        assert_eq!(payload_order(frees), [3000, 2000, 1000], "{family} locals");

        // Owned parameters drop in reverse parameter order at callee exit.
        let program = compile(&format!(
            "fn sink(take a {strong}[Text], take b {strong}[Text], take c {strong}[Text]) {effects} {{}}\n\
             fn main() {effects} {{ {} sink }}",
            handles(family)
        ));
        let (result, frees) = observe(|| eval::execute(&program, "main", vec![], &limits));
        result.unwrap();
        assert_eq!(payload_order(frees), [3000, 2000, 1000], "{family} params");

        // The ordinary diagnostic propagates through cleanup: the trap's cleanup
        // releases the live owners in reverse order and the error is returned.
        let program = compile(&format!(
            "fn main() {effects} {{ {} let a {} let b trap }}",
            new('a', 1000),
            new('b', 2000)
        ));
        let (result, frees) = observe(|| eval::execute(&program, "main", vec![], &limits));
        assert_eq!(result.unwrap_err().code, "R012", "{family}");
        assert_eq!(payload_order(frees), [2000, 1000], "{family} error path");

        // An escaping owner transfers out before cleanup: only the non-escaping
        // locals are released (in reverse order) and the returned owner stays live
        // until the host drops it.
        let program = compile(&format!(
            "fn pick()->{strong}[Text] {effects} {{ {} let a {} let b {} let c a }}",
            new('a', 1000),
            new('b', 2000),
            new('c', 3000)
        ));
        let (result, frees) = observe(|| eval::execute(&program, "pick", vec![], &limits));
        let result = result.unwrap();
        assert_eq!(
            payload_order(frees),
            [3000, 2000],
            "{family} escaping owner"
        );
        assert_eq!(result.values.len(), 1);
        let (_, frees) = observe(|| drop(result));
        assert_eq!(
            payload_order(frees),
            [1000],
            "{family} escapee released by its new owner"
        );

        // Payload aggregates drop initialized fields in reverse order.
        let program = compile(&format!(
            "record Trio {{ a Text, b Text, c Text }}\n\
             fn main() {effects} {{ \"{}\" \"{}\" \"{}\" record.new Trio {family}.shared.new[Trio] let owner }}",
            payload('a', 1000),
            payload('b', 2000),
            payload('c', 3000)
        ));
        let (result, frees) = observe(|| eval::execute(&program, "main", vec![], &limits));
        result.unwrap();
        assert_eq!(
            payload_order(frees),
            [3000, 2000, 1000],
            "{family} payload fields"
        );
    }
}

// ---------------------------------------------------------------------------
// SHAREDOWN-008 -- native terminal failure cleanup
// ---------------------------------------------------------------------------

#[test]
fn native_failure_with_live_shared_owner_cleans_terminally_and_keeps_its_diagnostic() {
    let dir = Scratch::new("native-fail");
    for family in ["local", "atomic"] {
        let source = dir.write(
            &format!("{family}.kh"),
            &format!(
                "fn main() effects [allocation trap nontermination-possible host-io] {{\n\
                 \"live\" {family}.shared.new[Text] let owner\n\
                 owner {family}.shared.payload[Text] text.len println\n\
                 trap\n}}\n"
            ),
        );
        let binary = dir.join(&format!("{family}.native"));
        let build = khan(&[
            "build",
            path(&source),
            "--language-profile",
            PROFILE,
            "--experimental-llvm",
            "-o",
            path(&binary),
        ]);
        assert!(build.status.success(), "{}", text(&build.stderr));
        let run = Command::new(&binary).output().unwrap();
        // Output before the failure is preserved, the failure keeps its own
        // diagnostic, and the process terminates with the failure status after
        // terminal cleanup (a corrupted cleanup would abort/signal instead).
        assert_eq!(text(&run.stdout), "4\n", "{family}");
        assert_eq!(text(&run.stderr), "R012: explicit trap\n", "{family}");
        assert_eq!(run.status.code(), Some(1), "{family}: {run:?}");
    }
}

// ---------------------------------------------------------------------------
// SHAREDOWN-079 / 080 / 149 / SHAREDRT-021 -- atomic ordering mapping pins
// ---------------------------------------------------------------------------

fn compact(source: &str) -> String {
    source.split_whitespace().collect()
}
/// Text of the item starting at `anchor`, through its balanced closing brace.
fn item(source: &str, anchor: &str) -> String {
    let start = source
        .find(anchor)
        .unwrap_or_else(|| panic!("missing `{anchor}`"));
    let rest = &source[start..];
    let mut depth = 0usize;
    for (offset, byte) in rest.bytes().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return compact(&rest[..=offset]);
                }
            }
            _ => {}
        }
    }
    panic!("unterminated `{anchor}`");
}

#[test]
fn host_and_native_atomic_counts_use_the_documented_orderings() {
    // The count orderings are not observable by a schedule-limited test, so the
    // production sources are pinned to the table in shared-runtime.md and
    // shared-ownership.md SH-14: relaxed checked CAS increments, Acquire upgrade,
    // Release decrements with a terminal Acquire read of the zero this operation
    // wrote, AcqRel/Relaxed extraction, and no fetch_add anywhere.
    let host = include_str!("../runtime/shared_ownership.rs");
    let increment = item(host, "fn atomic_increment(");
    assert!(increment.contains("letmutcurrent=counter.load(Ordering::Relaxed);"));
    assert!(
        increment
            .contains("counter.compare_exchange_weak(current,current+1,success,Ordering::Relaxed)")
    );
    let strong = item(host, "impl<T> AtomicShared<T>");
    let weak = item(host, "impl<T> AtomicWeak<T>");
    // Strong retain / downgrade / nonempty weak retain: Relaxed checked CAS.
    assert!(strong.contains("fnretain(&self)->Self{letblock=unsafe{self.pointer.as_ref()};atomic_increment(&block.strong,block.limit(),Ordering::Relaxed,false);"), "{strong}");
    assert!(
        strong.contains("atomic_increment(&block.weak,block.limit(),Ordering::Relaxed,false);"),
        "{strong}"
    );
    assert!(
        weak.contains("atomic_increment(&block.weak,block.limit(),Ordering::Relaxed,false);"),
        "{weak}"
    );
    // Weak upgrade: Acquire on the successful nonzero CAS; zero is a miss.
    assert!(
        weak.contains("atomic_increment(&block.strong,block.limit(),Ordering::Acquire,true)"),
        "{weak}"
    );
    // Extraction: AcqRel success, Relaxed failure.
    assert!(
        strong.contains(".compare_exchange(1,0,Ordering::AcqRel,Ordering::Relaxed)"),
        "{strong}"
    );
    let strong_drop = item(host, "impl<T> Drop for AtomicShared<T>");
    assert!(
        strong_drop.contains("fetch_sub(1,Ordering::Release)==1"),
        "{strong_drop}"
    );
    assert!(
        strong_drop.contains("block.strong.load(Ordering::Acquire);"),
        "{strong_drop}"
    );
    let weak_release = item(host, "unsafe fn atomic_release_weak<T>");
    assert!(weak_release.contains("block.weak.fetch_sub(1,Ordering::Release)==1"));
    assert!(weak_release.contains("block.weak.load(Ordering::Acquire);"));
    for counter in ["strong", "weak", "counter", "count"] {
        assert!(
            !host.contains(&format!("{counter}.fetch_add")),
            "no increment may use fetch_add"
        );
    }

    // The same mapping in the native counted kernel linked into compiled code.
    let kernel = include_str!("../runtime/shared_kernel.rs");
    for counter in ["strong", "weak", "counter", "count"] {
        assert!(
            !kernel.contains(&format!("{counter}.fetch_add")),
            "native kernel uses fetch_add"
        );
    }
    let increment = item(
        kernel,
        "unsafe fn increment(&self, weak: bool, upgrade: bool)",
    );
    assert!(increment.contains("letmutn=count.load(Ordering::Relaxed);"));
    assert!(increment.contains(
        "count.compare_exchange_weak(n,n+1,ifupgrade{Ordering::Acquire}else{Ordering::Relaxed},Ordering::Relaxed,)"
    ) || increment.contains(
        "count.compare_exchange_weak(n,n+1,ifupgrade{Ordering::Acquire}else{Ordering::Relaxed},Ordering::Relaxed)"
    ), "{increment}");
    assert!(increment.contains("ifn>=self.limit(){returnErr(121);}"));
    let decrement = item(kernel, "unsafe fn decrement(&self, weak: bool)");
    assert!(decrement.contains("letold=count.fetch_sub(1,Ordering::Release);"));
    assert!(decrement.contains("ifcount.load(Ordering::Acquire)!=0{returnErr(126);}"));
    let extract = item(kernel, "unsafe fn extract(&self)");
    assert!(extract.contains(".compare_exchange(1,0,Ordering::AcqRel,Ordering::Relaxed)"));
}

// ---------------------------------------------------------------------------
// Minimal Wasm binary reader (types, imports, functions, tables, memories,
// exports, custom sections) for admission-surface assertions.
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct Wasm {
    types: Vec<(Vec<u8>, Vec<u8>)>,
    /// (module, name, kind, index-or-limits-flag)
    imports: Vec<(String, String, u8, u32)>,
    import_functions: usize,
    functions: Vec<u32>,
    tables: usize,
    table_max: Vec<Option<u32>>,
    /// (flags, min, max) for defined memories
    memories: Vec<(u8, u32, Option<u32>)>,
    imported_memories: Vec<(u8, u32, Option<u32>)>,
    exports: Vec<(String, u8, u32)>,
    customs: Vec<(String, Vec<u8>)>,
}
struct Cursor<'a>(&'a [u8], usize);
impl Cursor<'_> {
    fn byte(&mut self) -> u8 {
        let value = self.0[self.1];
        self.1 += 1;
        value
    }
    fn leb(&mut self) -> u32 {
        let (mut value, mut shift) = (0u64, 0);
        loop {
            let byte = self.byte();
            value |= u64::from(byte & 0x7f) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                return u32::try_from(value).unwrap();
            }
        }
    }
    fn name(&mut self) -> String {
        let length = self.leb() as usize;
        let value = String::from_utf8(self.0[self.1..self.1 + length].to_vec()).unwrap();
        self.1 += length;
        value
    }
    fn limits(&mut self) -> (u8, u32, Option<u32>) {
        let flags = self.byte();
        let min = self.leb();
        let max = (flags & 1 != 0).then(|| self.leb());
        (flags, min, max)
    }
}
impl Wasm {
    fn parse(bytes: &[u8]) -> Self {
        assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
        let mut module = Wasm::default();
        let mut at = Cursor(bytes, 8);
        while at.1 < bytes.len() {
            let id = at.byte();
            let size = at.leb() as usize;
            let end = at.1 + size;
            let mut section = Cursor(bytes, at.1);
            match id {
                0 => {
                    let name = section.name();
                    module.customs.push((name, bytes[section.1..end].to_vec()));
                }
                1 => {
                    for _ in 0..section.leb() {
                        assert_eq!(section.byte(), 0x60);
                        let parameters = (0..section.leb()).map(|_| section.byte()).collect();
                        let results = (0..section.leb()).map(|_| section.byte()).collect();
                        module.types.push((parameters, results));
                    }
                }
                2 => {
                    for _ in 0..section.leb() {
                        let (m, n) = (section.name(), section.name());
                        let kind = section.byte();
                        let detail = match kind {
                            0 => section.leb(),
                            1 => {
                                section.byte();
                                section.limits().1
                            }
                            2 => {
                                let limits = section.limits();
                                module.imported_memories.push(limits);
                                u32::from(limits.0)
                            }
                            3 => {
                                section.byte();
                                u32::from(section.byte())
                            }
                            _ => panic!("unknown import kind {kind}"),
                        };
                        if kind == 0 {
                            module.import_functions += 1;
                        }
                        module.imports.push((m, n, kind, detail));
                    }
                }
                3 => module.functions = (0..section.leb()).map(|_| section.leb()).collect(),
                4 => {
                    for _ in 0..section.leb() {
                        section.byte();
                        module.tables += 1;
                        module.table_max.push(section.limits().2);
                    }
                }
                5 => {
                    for _ in 0..section.leb() {
                        module.memories.push(section.limits());
                    }
                }
                7 => {
                    for _ in 0..section.leb() {
                        let name = section.name();
                        let kind = section.byte();
                        module.exports.push((name, kind, section.leb()));
                    }
                }
                _ => {}
            }
            at.1 = end;
        }
        module
    }
    fn export(&self, name: &str) -> &(String, u8, u32) {
        self.exports
            .iter()
            .find(|(export, ..)| export == name)
            .unwrap_or_else(|| panic!("missing export {name}"))
    }
    /// Core signature of an exported/imported function by function index.
    fn signature(&self, index: u32) -> &(Vec<u8>, Vec<u8>) {
        let index = index as usize;
        let function_import = self
            .imports
            .iter()
            .filter(|(_, _, kind, _)| *kind == 0)
            .nth(index);
        let type_index = match function_import {
            Some((.., ty)) if index < self.import_functions => *ty as usize,
            _ => self.functions[index - self.import_functions] as usize,
        };
        &self.types[type_index]
    }
    fn export_signature(&self, name: &str) -> (Vec<u8>, Vec<u8>) {
        let (_, kind, index) = self.export(name);
        assert_eq!(*kind, 0, "{name} is not a function export");
        self.signature(*index).clone()
    }
}
const I32: u8 = 0x7f;
const I64: u8 = 0x7e;

const SURFACE_SOURCE: &str = "\
fn square(x i64)->i64 effects [trap] {x x *}\n\
fn show() effects [trap host-io] {7 println}\n\
fn boom() effects [trap] {trap}\n\
fn bad() effects [allocation trap] {b\"\\xff\" bytes.decode drop}\n\
fn main() effects [trap host-io] {7 println}\n";
const SURFACE_EXPORTS: &[(&str, &str)] = &[
    ("square", "square"),
    ("show", "show"),
    ("boom", "boom"),
    ("bad", "bad"),
    ("main", "main"),
];
const SIDE_SOURCE: &str = "fn square(x i64)->i64 effects [trap] {x}\nfn main() effects [] {}\n";

fn sidecar(path: &Path) -> Json {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}
fn keys(value: &Json) -> BTreeSet<String> {
    value.as_object().unwrap().keys().cloned().collect()
}
fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| name.to_string()).collect()
}

struct Built {
    wasm: PathBuf,
    sidecar: PathBuf,
}

/// Build the surface source for both targets, the atomic one twice and a second
/// source for the local target, in parallel.
fn surface_builds(dir: &Scratch) -> (Built, Built, Built, Built) {
    let surface = dir.write("surface.kh", SURFACE_SOURCE);
    let side = dir.write("side.kh", SIDE_SOURCE);
    let (local, atomic, again, other) = std::thread::scope(|scope| {
        let local = scope.spawn(|| {
            build_wasm(
                dir,
                &surface,
                "wasm32-local-shared-v1",
                "local.wasm",
                SURFACE_EXPORTS,
            )
        });
        let atomic = scope.spawn(|| {
            build_wasm(
                dir,
                &surface,
                "wasm32-atomic-shared-v1",
                "atomic.wasm",
                SURFACE_EXPORTS,
            )
        });
        let again = scope.spawn(|| {
            build_wasm(
                dir,
                &surface,
                "wasm32-atomic-shared-v1",
                "atomic2.wasm",
                SURFACE_EXPORTS,
            )
        });
        let other = scope.spawn(|| {
            build_wasm(
                dir,
                &side,
                "wasm32-local-shared-v1",
                "side.wasm",
                &[("square", "square")],
            )
        });
        (
            local.join().unwrap(),
            atomic.join().unwrap(),
            again.join().unwrap(),
            other.join().unwrap(),
        )
    });
    let wrap = |(wasm, sidecar)| Built { wasm, sidecar };
    (wrap(local), wrap(atomic), wrap(again), wrap(other))
}

// ---------------------------------------------------------------------------
// SHAREDOWN-152/155/156/164/170/171/173/176 -- manifest, module and surface
// ---------------------------------------------------------------------------

#[test]
fn shared_wasm_manifest_module_and_import_export_surface_match_the_contract() {
    let dir = Scratch::new("surface");
    let (local, atomic, again, other) = surface_builds(&dir);
    let source_digest = sha256(SURFACE_SOURCE.as_bytes());

    for (built, mode) in [(&local, "local"), (&atomic, "atomic")] {
        let manifest = sidecar(&built.sidecar);
        let bytes = fs::read(&built.wasm).unwrap();
        assert!(bytes.len() <= 8 * 1024 * 1024);
        assert!(fs::metadata(&built.sidecar).unwrap().len() <= 1024 * 1024);

        // Schema 8: exact top-level fields and nested record keys.
        assert_eq!(
            keys(&manifest),
            set(&[
                "schema_version",
                "kind",
                "abi_version",
                "language_profile",
                "resource_mode",
                "feature_set",
                "target_contract",
                "source_contract_sha256",
                "physical_layout_sha256",
                "runtime_fingerprint_sha256",
                "memory",
                "runtime_limits",
                "sources",
                "functions",
                "module",
            ]),
            "{mode}"
        );
        assert_eq!(manifest["schema_version"], 8);
        assert_eq!(manifest["kind"], "khan-wasm-shared-package");
        assert_eq!(manifest["language_profile"], PROFILE);
        assert_eq!(manifest["resource_mode"], "compiled-rust-shared");
        assert_eq!(
            manifest["abi_version"],
            format!("khan-shared-wasm32-checked-{mode}-v1")
        );
        assert_eq!(
            manifest["feature_set"],
            if mode == "local" {
                "mvp"
            } else {
                "atomics-bulk-memory"
            }
        );
        assert_eq!(
            keys(&manifest["target_contract"]),
            set(&[
                "triple",
                "data_layout",
                "little_endian",
                "pointer_bits",
                "count_bits",
                "count_limit",
                "handle_size",
                "handle_alignment",
                "family_mode",
                "artifact_version",
                "runtime_version",
                "allocator_version",
                "failure_version",
            ])
        );
        let target = &manifest["target_contract"];
        assert_eq!(target["triple"], "wasm32-unknown-unknown");
        assert_eq!(target["little_endian"], true);
        assert_eq!(target["pointer_bits"], 32);
        assert_eq!(target["count_bits"], 32);
        assert_eq!(target["count_limit"], 2147483647u64);
        assert_eq!(target["handle_size"], 24);
        assert_eq!(target["handle_alignment"], 8);
        assert_eq!(target["family_mode"], mode);
        assert_eq!(
            keys(&manifest["memory"]),
            set(&["initial_pages", "maximum_pages", "shared", "stack_bytes"])
        );
        let pages = if mode == "local" { 512 } else { 1024 };
        assert_eq!(manifest["memory"]["initial_pages"], pages);
        assert_eq!(manifest["memory"]["maximum_pages"], pages);
        assert_eq!(manifest["memory"]["shared"], mode == "atomic");
        assert_eq!(manifest["memory"]["stack_bytes"], 8 * 1024 * 1024);

        // Compiled ceilings are fixed in the sidecar: 16 MiB, 4096 owners, 10M steps,
        // 1 MiB output and the 16-call depth.
        assert_eq!(
            manifest["runtime_limits"],
            json!({
                "max_steps": 10_000_000,
                "max_call_depth": 16,
                "max_resource_bytes": 16_777_216,
                "max_resource_handles": 4096,
                "max_output_bytes": 1_048_576,
            })
        );

        // Digests are lowercase hex; the sources table binds each original display
        // name and source digest; the module digest covers the final bytes.
        for field in [
            "source_contract_sha256",
            "physical_layout_sha256",
            "runtime_fingerprint_sha256",
        ] {
            assert!(is_digest(&manifest[field]), "{field}");
        }
        assert_eq!(manifest["sources"].as_array().unwrap().len(), 1);
        assert_eq!(manifest["sources"][0]["id"], 0);
        assert_eq!(
            manifest["sources"][0]["name"],
            path(&dir.join("surface.kh"))
        );
        assert_eq!(manifest["sources"][0]["sha256"], source_digest.as_str());
        assert_eq!(keys(&manifest["module"]), set(&["path", "sha256"]));
        let file = built.wasm.file_name().unwrap().to_str().unwrap();
        assert_eq!(manifest["module"]["path"], file, "safe basename");
        assert!(!file.contains('/'));
        assert_eq!(manifest["module"]["sha256"], sha256(&bytes).as_str());

        // Functions map selected names to uniform entry exports and scalar types.
        assert_eq!(
            keys(&manifest["functions"]),
            set(&["square", "show", "boom", "bad", "main"])
        );
        let square = &manifest["functions"]["square"];
        assert_eq!(
            keys(square),
            set(&["export", "inputs", "outputs", "callable"])
        );
        assert_eq!(square["callable"], true);
        assert_eq!(square["export"], "khan_wasm_entry_737175617265");
        assert_eq!(square["inputs"], json!(["i64"]));
        assert_eq!(square["outputs"], json!(["i64"]));
        assert_eq!(manifest["functions"]["main"]["inputs"], json!([]));
        assert_eq!(manifest["functions"]["main"]["outputs"], json!([]));

        // The embedded khan.abi record equals the sidecar except `module`.
        let wasm = Wasm::parse(&bytes);
        let embedded: Vec<&Vec<u8>> = wasm
            .customs
            .iter()
            .filter(|(name, _)| name == "khan.abi")
            .map(|(_, payload)| payload)
            .collect();
        assert_eq!(embedded.len(), 1);
        let embedded: Json = serde_json::from_slice(embedded[0]).unwrap();
        let mut stripped = manifest.clone();
        stripped.as_object_mut().unwrap().remove("module");
        assert_eq!(
            embedded, stripped,
            "{mode}: embedded record differs from sidecar"
        );

        // Binary admission surface. Exactly one memory; the only function import
        // is the bounded output callback; no WASI/ambient function, table or
        // global import; at most one funcref table with an explicit maximum.
        let function_imports: Vec<_> = wasm.imports.iter().filter(|i| i.2 == 0).collect();
        assert_eq!(function_imports.len(), 1, "{mode}");
        assert_eq!(
            (
                function_imports[0].0.as_str(),
                function_imports[0].1.as_str()
            ),
            ("env", "khan_wasm_output_v1")
        );
        assert_eq!(wasm.signature(0).clone(), (vec![I32, I32], vec![I32]));
        assert!(
            wasm.imports
                .iter()
                .all(|i| i.2 == 0 || (i.2 == 2 && i.1 == "memory"))
        );
        assert!(wasm.tables <= 1);
        assert!(
            wasm.table_max
                .iter()
                .all(|max| max.is_some_and(|m| m <= 65536))
        );
        if mode == "atomic" {
            assert_eq!(wasm.imports.len(), 2);
            assert!(
                wasm.memories.is_empty(),
                "atomic memory is imported, not defined"
            );
            assert_eq!(wasm.imported_memories, [(0x03, 1024, Some(1024))]);
            assert!(
                wasm.imports
                    .iter()
                    .any(|i| i.0 == "env" && i.1 == "memory" && i.2 == 2)
            );
        } else {
            assert_eq!(wasm.imports.len(), 1);
            assert!(wasm.imported_memories.is_empty());
            assert_eq!(
                wasm.memories,
                [(0x01, 512, Some(512))],
                "private fixed memory"
            );
        }

        // Exports are exactly the selected uniform entries, the private lifecycle
        // helpers, memory and (Atomic only) the TLS/stack controls.
        let mut expected = set(&[
            "memory",
            "khan_wasm_context_new_v1",
            "khan_wasm_context_inputs_v1",
            "khan_wasm_context_outputs_v1",
            "khan_wasm_context_report_v1",
            "khan_wasm_context_finish_v1",
            "khan_wasm_context_drop_v1",
            "khan_wasm_bootstrap_status_v1",
            "khan_wasm_bootstrap_alloc_v1",
        ]);
        for name in ["square", "show", "boom", "bad", "main"] {
            expected.insert(format!(
                "khan_wasm_entry_{}",
                name.bytes().map(|b| format!("{b:02x}")).collect::<String>()
            ));
        }
        if mode == "atomic" {
            expected.extend(set(&[
                "__wasm_init_tls",
                "__tls_size",
                "__tls_align",
                "__stack_pointer",
            ]));
        }
        let actual: BTreeSet<String> = wasm.exports.iter().map(|e| e.0.clone()).collect();
        assert_eq!(actual, expected, "{mode} export inventory");
        assert_eq!(actual.len(), wasm.exports.len(), "duplicate export");

        // Core signatures of the private lifecycle (shared-ownership.md 11.5) and the
        // uniform entry wrapper `i32(context, input_cells, output_cells)`.
        assert_eq!(
            wasm.export_signature("khan_wasm_context_new_v1"),
            (vec![I64, I32, I32, I32, I32, I32, I32], vec![I32])
        );
        for name in ["inputs", "outputs", "report", "finish", "drop"] {
            assert_eq!(
                wasm.export_signature(&format!("khan_wasm_context_{name}_v1")),
                (vec![I32], vec![I32]),
                "{name}"
            );
        }
        assert_eq!(
            wasm.export_signature("khan_wasm_bootstrap_status_v1"),
            (vec![], vec![I32])
        );
        assert_eq!(
            wasm.export_signature("khan_wasm_bootstrap_alloc_v1"),
            (vec![I32, I32], vec![I32])
        );
        for name in manifest["functions"].as_object().unwrap().values() {
            assert_eq!(
                wasm.export_signature(name["export"].as_str().unwrap()),
                (vec![I32, I32, I32], vec![I32])
            );
        }
        if mode == "atomic" {
            assert_eq!(
                wasm.export_signature("__wasm_init_tls"),
                (vec![I32], vec![])
            );
            for global in ["__tls_size", "__tls_align", "__stack_pointer"] {
                assert_eq!(wasm.export(global).1, 3, "{global} is a global");
            }
        } else {
            assert!(
                !actual.contains("__wasm_init_tls"),
                "Local has no TLS controls"
            );
        }
        // Counting/owner machinery is linked into the module: no checked callback is
        // left as an import and the exports expose no count/owner API.
        assert!(
            actual
                .iter()
                .all(|name| !name.contains("shared_") && !name.contains("retain"))
        );
    }

    // Target-contract / layout / runtime identities.
    let local_manifest = sidecar(&local.sidecar);
    let atomic_manifest = sidecar(&atomic.sidecar);
    let again_manifest = sidecar(&again.sidecar);
    let other_manifest = sidecar(&other.sidecar);
    assert_ne!(
        local_manifest["runtime_fingerprint_sha256"], atomic_manifest["runtime_fingerprint_sha256"],
        "Local and Atomic link different runtimes"
    );
    assert_ne!(
        local_manifest["target_contract"],
        atomic_manifest["target_contract"]
    );
    assert_ne!(
        local_manifest["physical_layout_sha256"], atomic_manifest["physical_layout_sha256"],
        "physical layout identity binds the family mode"
    );
    for field in [
        "source_contract_sha256",
        "physical_layout_sha256",
        "runtime_fingerprint_sha256",
        "target_contract",
    ] {
        assert_eq!(
            atomic_manifest[field], again_manifest[field],
            "{field} not reproducible"
        );
    }
    // source_contract_sha256 names the existing checked source contract: it changes
    // with the source while the linked runtime fingerprint does not.
    assert_ne!(
        local_manifest["source_contract_sha256"],
        other_manifest["source_contract_sha256"]
    );
    assert_eq!(
        local_manifest["runtime_fingerprint_sha256"],
        other_manifest["runtime_fingerprint_sha256"]
    );
    assert_eq!(
        other_manifest["sources"][0]["name"],
        path(&dir.join("side.kh"))
    );
    assert_eq!(
        other_manifest["sources"][0]["sha256"],
        sha256(SIDE_SOURCE.as_bytes()).as_str()
    );
}

// ---------------------------------------------------------------------------
// SHAREDOWN-156 -- public entry signatures and default selection
// ---------------------------------------------------------------------------

#[test]
fn shared_wasm_entries_admit_only_five_scalar_types_and_root_original_functions() {
    let dir = Scratch::new("entries");
    let source = dir.write(
        "entries.kh",
        "fn text_in(in x Text)->i64 effects [] {0}\n\
         fn two()->(i64,i64) effects [] {1 2}\n\
         fn ok(x i64)->i64 effects [] {x}\n\
         fn echo_i32(x i32)->i32 effects [] {x}\n\
         fn echo_bool(x bool)->bool effects [] {x}\n\
         fn echo_f32(x f32)->f32 effects [] {x}\n\
         fn echo_f64(x f64)->f64 effects [] {x}\n\
         fn main() effects [] {}\n",
    );
    let target = "wasm32-local-shared-v1";
    for (export, message) in [
        (
            "text_in",
            "B008: checked shared Wasm entry requires scalar inputs and zero or one scalar result",
        ),
        (
            "two",
            "B008: checked shared Wasm entry requires scalar inputs and zero or one scalar result",
        ),
        (
            "nothere",
            "B008: Wasm entry is not an original source entry in the permitted root surface",
        ),
    ] {
        let out = dir.join("rejected.wasm");
        let result = khan(&[
            "build",
            path(&source),
            "--language-profile",
            PROFILE,
            "--target",
            target,
            "-o",
            path(&out),
            "--export",
            &format!("{export}={export}"),
        ]);
        assert_eq!(result.status.code(), Some(1), "{export}");
        assert!(
            text(&result.stderr).contains(message),
            "{export}: {}",
            text(&result.stderr)
        );
        assert!(
            !out.exists(),
            "{export}: no module may be installed on rejection"
        );
    }
    let (_, default_sidecar) = build_wasm(&dir, &source, target, "default.wasm", &[]);
    assert_eq!(
        keys(&sidecar(&default_sidecar)["functions"]),
        set(&["main"]),
        "default standalone selection uses main"
    );
    let (_, scalar_sidecar) = build_wasm(
        &dir,
        &source,
        target,
        "scalars.wasm",
        &[
            ("ok", "ok"),
            ("echo_i32", "echo_i32"),
            ("echo_bool", "echo_bool"),
            ("echo_f32", "echo_f32"),
            ("echo_f64", "echo_f64"),
        ],
    );
    let functions = &sidecar(&scalar_sidecar)["functions"];
    for (name, ty) in [
        ("ok", "i64"),
        ("echo_i32", "i32"),
        ("echo_bool", "bool"),
        ("echo_f32", "f32"),
        ("echo_f64", "f64"),
    ] {
        assert_eq!(functions[name]["inputs"], json!([ty]), "{name}");
        assert_eq!(functions[name]["outputs"], json!([ty]), "{name}");
    }
}

// ---------------------------------------------------------------------------
// SHAREDOWN-158 -- CLI routes and output protection
// ---------------------------------------------------------------------------

#[test]
fn shared_wasm_cli_routes_emit_llvm_abi_and_protected_module_pair() {
    let dir = Scratch::new("routes");
    let source = dir.write("a.kh", SIDE_SOURCE);
    let base = |extra: &[&str]| {
        let mut arguments = vec!["build", path(&source), "--language-profile", PROFILE];
        arguments.extend_from_slice(extra);
        khan(&arguments)
    };
    let target = "wasm32-atomic-shared-v1";

    // --emit llvm writes the artifact's LLVM text; --emit abi writes the contract.
    let llvm = dir.join("out.ll");
    let result = base(&["--target", target, "--emit", "llvm", "-o", path(&llvm)]);
    assert!(result.status.success(), "{}", text(&result.stderr));
    let ir = fs::read_to_string(&llvm).unwrap();
    assert!(ir.starts_with(
        "; khan-shared-wasm32-checked-atomic-v1\ntarget triple = \"wasm32-unknown-unknown\"\n"
    ));
    let abi = dir.join("out.abi.json");
    let result = base(&["--target", target, "--emit", "abi", "-o", path(&abi)]);
    assert!(result.status.success(), "{}", text(&result.stderr));
    let contract = sidecar(&abi);
    assert_eq!(contract["schema_version"], 8);
    assert_eq!(
        contract["abi_version"],
        "khan-shared-wasm32-checked-atomic-v1"
    );
    assert!(
        contract.get("module").is_none(),
        "the abi contract is the module-less record"
    );

    // Default output: `.wasm` plus the matching `.web.json`, and the ABI contract is
    // exactly the embedded/sidecar record without `module`.
    let (wasm, side) = build_wasm(&dir, &source, target, "built.wasm", &[("square", "square")]);
    assert!(wasm.exists() && side.exists());
    let mut written = sidecar(&side);
    written.as_object_mut().unwrap().remove("module");
    let abi_square = dir.join("square.abi.json");
    let result = base(&[
        "--target",
        target,
        "--emit",
        "abi",
        "-o",
        path(&abi_square),
        "--export",
        "square=square",
    ]);
    assert!(result.status.success(), "{}", text(&result.stderr));
    assert_eq!(
        sidecar(&abi_square),
        written,
        "abi route and sidecar disagree"
    );

    // Output protections cover both files and the extension.
    let wrong = dir.join("built.txt");
    let result = base(&["--target", target, "-o", path(&wrong)]);
    assert_eq!(result.status.code(), Some(1));
    assert!(text(&result.stderr).contains("Wasm output requires .wasm"));
    assert!(!wrong.exists());
    let alias = dir.write("alias.web.json", SIDE_SOURCE);
    let result = khan(&[
        "build",
        path(&alias),
        "--language-profile",
        PROFILE,
        "--target",
        target,
        "-o",
        path(&dir.join("alias.wasm")),
    ]);
    assert_eq!(result.status.code(), Some(1));
    assert!(
        text(&result.stderr).contains("refusing to overwrite source or its hard-link alias"),
        "{}",
        text(&result.stderr)
    );
    let pair_wasm = dir.write("pair.wasm", "occupied");
    fs::hard_link(&pair_wasm, dir.join("pair.web.json")).unwrap();
    let result = base(&["--target", target, "-o", path(&pair_wasm)]);
    assert_eq!(result.status.code(), Some(1));
    assert!(text(&result.stderr).contains("artifact destinations must not alias each other"));
    assert_eq!(fs::read_to_string(&pair_wasm).unwrap(), "occupied");

    // Only llvm/abi are valid emit routes for the shared Wasm targets; the native
    // switch and the legacy wasm32-web target are refused.
    let result = base(&[
        "--target",
        target,
        "--emit",
        "wasm",
        "-o",
        path(&dir.join("e.out")),
    ]);
    assert!(text(&result.stderr).contains("shared Wasm supports --emit llvm or abi"));
    let result = base(&[
        "--target",
        target,
        "--experimental-llvm",
        "-o",
        path(&dir.join("e.wasm")),
    ]);
    assert!(text(&result.stderr).contains("--experimental-llvm is a native-only option"));
    let result = base(&["--target", "wasm32-web", "-o", path(&dir.join("w.wasm"))]);
    assert_eq!(result.status.code(), Some(1));
    assert!(text(&result.stderr).starts_with("SH001: source sharing refuses"));
}

// ---------------------------------------------------------------------------
// SHAREDOWN-159 / 156 -- checked namespace, real wasm32 layout, source ABI
// ---------------------------------------------------------------------------

#[test]
fn wasm_llvm_uses_the_checked_namespace_real_wasm32_layout_and_the_documented_abi() {
    let dir = Scratch::new("llvm");
    let source = dir.write("a.kh", SURFACE_SOURCE);
    let mut layouts = Vec::new();
    for target in ["wasm32-local-shared-v1", "wasm32-atomic-shared-v1"] {
        let llvm = dir.join(&format!("{target}.ll"));
        let result = khan(&[
            "build",
            path(&source),
            "--language-profile",
            PROFILE,
            "--target",
            target,
            "--emit",
            "llvm",
            "-o",
            path(&llvm),
            "--export",
            "square=square",
            "--export",
            "main=main",
        ]);
        assert!(result.status.success(), "{}", text(&result.stderr));
        let ir = fs::read_to_string(&llvm).unwrap();
        // Real Wasm32 target layout: 32-bit pointers, not a retargeted native triple.
        assert!(ir.contains("target triple = \"wasm32-unknown-unknown\""));
        let layout = ir
            .lines()
            .find_map(|line| line.strip_prefix("target datalayout = "))
            .unwrap()
            .to_string();
        assert!(layout.contains("-p:32:32-"), "{layout}");
        assert!(!layout.contains("p:64"), "{layout}");
        layouts.push(layout);
        // Every checked callback uses the distinct khan_wasm_checked_ namespace; the
        // native JIT names (khan_jit_) never appear.
        assert!(
            !ir.contains("khan_jit_"),
            "{target}: native JIT callback name in wasm IR"
        );
        let declared: Vec<&str> = ir
            .lines()
            .filter_map(|line| line.strip_prefix("declare "))
            .filter_map(|line| line.split('@').nth(1))
            .filter_map(|line| line.split('(').next())
            .filter(|name| name.starts_with("khan_"))
            .collect();
        assert!(declared.len() > 30, "{declared:?}");
        for name in &declared {
            assert!(
                name.starts_with("khan_wasm_checked_") || *name == "khan_wasm_output_v1",
                "{target}: unexpected khan callback {name}"
            );
        }
        for shape in [
            "declare i32 @khan_wasm_checked_tick(ptr, i32, i32)",
            "declare i32 @khan_wasm_checked_enter(ptr, i32, i32)",
            "declare void @khan_wasm_checked_leave(ptr)",
            "declare i32 @khan_wasm_checked_status(ptr)",
            "declare void @khan_wasm_checked_fail(ptr, i32, i32, i32)",
            "declare void @khan_wasm_checked_print_i64(ptr, i64, i8 zeroext)",
            "declare i32 @khan_wasm_checked_shared_new_v1(ptr, i32, ptr, ptr)",
            "declare i32 @khan_wasm_checked_shared_upgrade_v1(ptr, i32, ptr, i32, ptr)",
            "declare i32 @khan_wasm_checked_shared_unwrap_v1(ptr, i32, ptr, i32, ptr, ptr)",
        ] {
            assert!(ir.contains(shape), "{target}: missing {shape}");
        }
        // Source ABI: i32(context, [data,mask,guard] inputs, [result,mask,storage]
        // outputs); uniform external wrapper: i32(context, input_cells, output_cells).
        assert!(ir.contains(
            "define i32 @khan_737175617265(ptr %ctx, ptr %arg0, ptr %argmask0, ptr %argguard0, ptr %out0, ptr %outmask0, ptr %outstorage0) {"
        ));
        assert!(ir.contains(
            "define i32 @khan_wasm_entry_737175617265(ptr %ctx, ptr %inputs, ptr %outputs) {"
        ));
        assert!(ir.contains(
            "define i32 @khan_wasm_entry_6d61696e(ptr %ctx, ptr %inputs, ptr %outputs) {"
        ));
        // Counting lives in the linked Rust kernel, not in emitted instructions.
        for instruction in ["atomicrmw", "cmpxchg", "fence"] {
            assert!(!ir.contains(instruction), "{target}: {instruction}");
        }
    }
    assert_eq!(layouts[0], layouts[1]);

    // The native checked JIT of the same source keeps the unchanged khan_jit_ names
    // and never uses the Wasm namespace.
    let program = compile(SURFACE_SOURCE);
    let native = khan::native::emit_checked_llvm(&program, "main").unwrap();
    assert!(native.contains("@khan_jit_status(ptr %ctx)"), "{native}");
    assert!(native.contains("@khan_jit_enter(ptr %ctx"));
    assert!(!native.contains("khan_wasm_checked_"));
    assert!(native.contains("define i32 @khan_jit_entry(ptr %ctx, ptr %inputs, ptr %outputs)"));
}

// ---------------------------------------------------------------------------
// Raw lifecycle engine (Node) -- SHAREDOWN-162/164/165/166/177
// ---------------------------------------------------------------------------

const RAW_SCRIPT: &str = r#"
import fs from 'node:fs';
import path from 'node:path';
const manifestPath = process.argv[2];
const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
const bytes = fs.readFileSync(path.join(path.dirname(manifestPath), manifest.module.path));
let memory, printed = '';
const env = {khan_wasm_output_v1(address, length) {
  printed += Buffer.from(memory.buffer, address, length).toString('utf8'); return 0; }};
if (manifest.memory.shared) {
  memory = new WebAssembly.Memory({initial: manifest.memory.initial_pages, maximum: manifest.memory.maximum_pages, shared: true});
  env.memory = memory;
}
const instance = new WebAssembly.Instance(new WebAssembly.Module(bytes), {env});
const ex = instance.exports; memory = ex.memory;
const out = {shared: manifest.memory.shared, imports: WebAssembly.Module.imports(new WebAssembly.Module(bytes)).map(i => `${i.module}.${i.name}:${i.kind}`)};
if (manifest.memory.shared) {
  const size = Number(ex.__tls_size.value), align = Number(ex.__tls_align.value);
  const stack = ex.khan_wasm_bootstrap_alloc_v1(8388608, 16) >>> 0;
  ex.__stack_pointer.value = stack + 8388608;
  const tls = ex.khan_wasm_bootstrap_alloc_v1(Math.max(size, 1), align) >>> 0;
  ex.__wasm_init_tls(tls);
  out.tls = {size, align, stack, stackAligned: stack % 16 === 0, tls, tlsAligned: tls % align === 0,
    disjoint: stack + 8388608 <= tls || tls + Math.max(size, 1) <= stack, inMemory: tls + size <= memory.buffer.byteLength};
}
out.bootstrap = ex.khan_wasm_bootstrap_status_v1();
const create = (steps = 1000000n, depth = 16, bytes_ = 16777216, handles = 4096, output = 1048576, inputs = 0, outputs = 0) => {
  const context = ex.khan_wasm_context_new_v1(steps, depth, bytes_, handles, output, inputs, outputs) >>> 0;
  return [context, ex.khan_wasm_bootstrap_status_v1()];
};
out.refused = {
  steps: create(10000001n), depth: create(1000000n, 17), resource: create(1000000n, 16, 16777217),
  handles: create(1000000n, 16, 16777216, 4097), output: create(1000000n, 16, 16777216, 4096, 1048577),
  outputCells: create(1000000n, 16, 16777216, 4096, 1048576, 0, 2),
};
const bootstrapAlloc = (bytes_, alignment) => [ex.khan_wasm_bootstrap_alloc_v1(bytes_, alignment) >>> 0, ex.khan_wasm_bootstrap_status_v1()];
out.bootstrapAlloc = {zero: bootstrapAlloc(0, 8), notPower: bootstrapAlloc(8, 3), huge: bootstrapAlloc(8, 131072), exhausted: bootstrapAlloc(0x7fffffff, 8)};
const reportOf = context => {
  const address = ex.khan_wasm_context_report_v1(context) >>> 0, v = new DataView(memory.buffer, address, 64);
  return {address, aligned: address % 8 === 0, inMemory: address + 64 <= memory.buffer.byteLength,
    version: v.getUint32(0, true), status: v.getUint32(4, true), source: v.getUint32(8, true), start: v.getUint32(12, true),
    end: v.getUint32(16, true), flags: v.getUint32(20, true), errorOffset: v.getBigUint64(24, true).toString(),
    steps: v.getBigUint64(32, true).toString(), outputBytes: v.getBigUint64(40, true).toString(),
    liveBytes: v.getBigUint64(48, true).toString(), owners: v.getUint32(56, true), views: v.getUint32(60, true)};
};
const run = (name, args) => {
  const f = manifest.functions[name];
  const [context, bootstrap] = create(1000000n, 16, 16777216, 4096, 1048576, f.inputs.length, f.outputs.length);
  if (context === 0) return {created: false, bootstrap};
  const inputs = ex.khan_wasm_context_inputs_v1(context) >>> 0, outputs = ex.khan_wasm_context_outputs_v1(context) >>> 0;
  const view = new DataView(memory.buffer);
  args.forEach((value, i) => view.setBigInt64(inputs + i * 8, value, true));
  printed = '';
  const entry = ex[f.export](context, inputs, outputs);
  const secondContext = create();
  const dropEarly = ex.khan_wasm_context_drop_v1(context);
  const finish = ex.khan_wasm_context_finish_v1(context);
  const report = reportOf(context);
  const result = f.outputs.length ? new DataView(memory.buffer).getBigInt64(outputs, true).toString() : null;
  const cells = {inputsAligned: inputs % 8 === 0 || f.inputs.length === 0, outputsAligned: outputs % 8 === 0 || f.outputs.length === 0};
  const drop = ex.khan_wasm_context_drop_v1(context);
  return {created: true, entry, secondContext, dropEarly, finish, drop, report, result, printed, cells};
};
out.square = run('square', [12n]);
out.show = run('show', []);
out.boom = run('boom', []);
out.bad = run('bad', []);
out.recreated = create()[0] !== 0;
console.log(JSON.stringify(out));
"#;

fn node(arguments: &[&str]) -> Output {
    Command::new("node")
        .args(arguments)
        .output()
        .expect("node must be on PATH for the shared Wasm tests")
}

fn raw_lifecycle(dir: &Scratch, sidecar: &Path) -> Json {
    let script = dir.write("raw.mjs", RAW_SCRIPT);
    let result = node(&[path(&script), path(sidecar)]);
    assert!(result.status.success(), "{}", text(&result.stderr));
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn private_lifecycle_creation_failures_report_layout_and_tls_bootstrap_through_the_real_module() {
    let dir = Scratch::new("raw");
    let source = dir.write("surface.kh", SURFACE_SOURCE);
    let (local, atomic) = std::thread::scope(|scope| {
        let local = scope.spawn(|| {
            build_wasm(
                &dir,
                &source,
                "wasm32-local-shared-v1",
                "local.wasm",
                SURFACE_EXPORTS,
            )
        });
        let atomic = scope.spawn(|| {
            build_wasm(
                &dir,
                &source,
                "wasm32-atomic-shared-v1",
                "atomic.wasm",
                SURFACE_EXPORTS,
            )
        });
        (local.join().unwrap(), atomic.join().unwrap())
    });
    for ((_, sidecar), mode) in [(&local, "local"), (&atomic, "atomic")] {
        let observed = raw_lifecycle(&dir, sidecar);
        let shared = mode == "atomic";
        assert_eq!(observed["shared"], shared);
        // The only imports are the bounded output callback (+ the shared memory).
        let imports: BTreeSet<String> = observed["imports"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i.as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            imports,
            if shared {
                set(&["env.memory:memory", "env.khan_wasm_output_v1:function"])
            } else {
                set(&["env.khan_wasm_output_v1:function"])
            }
        );
        if shared {
            // Atomic bootstrap: aligned 8 MiB stack, nonoverlapping TLS bounded at
            // 1 MiB with a power-of-two alignment <= 65536, __wasm_init_tls accepted.
            let tls = &observed["tls"];
            assert!(tls["size"].as_u64().unwrap() <= 1 << 20, "{tls}");
            let align = tls["align"].as_u64().unwrap();
            assert!(align.is_power_of_two() && align <= 65536, "{tls}");
            assert_eq!(tls["stackAligned"], true);
            assert_eq!(tls["tlsAligned"], true);
            assert_eq!(tls["disjoint"], true);
            assert_eq!(tls["inMemory"], true);
            assert_ne!(tls["stack"], 0);
            assert_ne!(tls["tls"], 0);
        }
        assert_eq!(observed["bootstrap"], 0, "{mode}");

        // Creation failure returns no context and a private bootstrap status.
        for (name, expected) in [
            ("steps", 105),
            ("depth", 105),
            ("resource", 105),
            ("handles", 105),
            ("output", 105),
            ("outputCells", 105),
        ] {
            assert_eq!(
                observed["refused"][name],
                json!([0, expected]),
                "{mode} {name}"
            );
        }
        assert_eq!(observed["bootstrapAlloc"]["zero"], json!([0, 105]));
        assert_eq!(observed["bootstrapAlloc"]["notPower"], json!([0, 105]));
        assert_eq!(observed["bootstrapAlloc"]["huge"], json!([0, 105]));
        assert_eq!(observed["bootstrapAlloc"]["exhausted"], json!([0, 105]));

        // A successful square(12): entry/finish/drop are all 0 and the cell holds 144.
        let square = &observed["square"];
        assert_eq!(square["created"], true);
        assert_eq!(
            (&square["entry"], &square["finish"], &square["drop"]),
            (&json!(0), &json!(0), &json!(0)),
            "{mode}"
        );
        assert_eq!(square["result"], "144");
        // A second context cannot exist beside the active one (status 125) and the
        // context cannot be dropped before finish (status 125, nothing freed).
        assert_eq!(square["secondContext"], json!([0, 125]));
        assert_eq!(square["dropEarly"], 125);
        // The 64-byte report: version 1, six u32, four u64, two u32.
        let report = &square["report"];
        assert_eq!(report["aligned"], true);
        assert_eq!(report["inMemory"], true);
        assert_eq!(report["version"], 1);
        assert_eq!(report["status"], 0);
        assert_eq!(report["source"], 4294967295u64, "no source on success");
        assert_eq!(
            (&report["start"], &report["end"], &report["flags"]),
            (&json!(0), &json!(0), &json!(0))
        );
        assert_eq!(report["errorOffset"], "0");
        let steps: u64 = report["steps"].as_str().unwrap().parse().unwrap();
        assert!((1..=1_000_000).contains(&steps), "steps {steps}");
        assert_eq!(report["outputBytes"], "0");
        assert_eq!(report["liveBytes"], "0");
        assert_eq!(
            (&report["owners"], &report["views"]),
            (&json!(0), &json!(0))
        );

        // Output flows through the one private import and is accounted in the report.
        let show = &observed["show"];
        assert_eq!(show["printed"], "7\n");
        assert_eq!(show["report"]["outputBytes"], "2");
        assert_eq!(show["finish"], 0);

        // Explicit trap: status 12 (R012) is the first diagnostic with its source span;
        // flag bit 0 (UTF-8 error offset) stays clear.
        let boom = &observed["boom"];
        assert_eq!(boom["entry"], 12);
        assert_eq!(boom["report"]["status"], 12);
        assert_eq!(boom["report"]["source"], 0);
        assert!(
            boom["report"]["start"].as_u64().unwrap() < boom["report"]["end"].as_u64().unwrap()
        );
        assert_eq!(boom["report"]["flags"], 0);
        assert_eq!(boom["drop"], 0, "a certain cleanup lets the context drop");
        // Invalid UTF-8: status TX102 (202) with flag bit 0 and the byte offset.
        let bad = &observed["bad"];
        assert_eq!(bad["entry"], 202);
        assert_eq!(bad["report"]["status"], 202);
        assert_eq!(bad["report"]["flags"], 1);
        assert_eq!(bad["report"]["errorOffset"], "0");
        assert_eq!(
            observed["recreated"], true,
            "context drop re-enables creation"
        );
    }
}

// ---------------------------------------------------------------------------
// Node consumer suite -- SHAREDOWN-131/155/162/166/174/175/176/177/178/179
// ---------------------------------------------------------------------------

const EXPORTS: [&str; 19] = [
    "square",
    "main",
    "recover",
    "after_output_failure",
    "chunked_output",
    "loans",
    "recursive",
    "weak_counts",
    "binary_arm",
    "invalid_utf8",
    "quota",
    "echo_i64",
    "echo_i32",
    "echo_bool",
    "echo_f32",
    "echo_f64",
    "confined_local",
    "step_limit",
    "depth_limit",
];
const CONSUMER_TESTS: [&str; 15] = [
    "pure scalar source without host-io remains admitted after linker garbage collection",
    "real private heap route exposes only scalar calls and immutable observations",
    "every scalar cell preserves signed bounds, booleans, IEEE values and confined Local graphs",
    "source step and depth exhaustion clean live counted owners and recover",
    "original recursive payloads, active sums, counts and returned loans execute without retained resources",
    "original UTF-8 and heap quota failures preserve checked identity and clean recovery",
    "R012 keeps source report and permits a fresh context",
    "writer refusal stops source before later R012 and permits checked recovery",
    "asynchronous output is rejected, consumed and never acknowledged",
    "multi-chunk UTF-8 output keeps only complete acknowledged prefix",
    "callback cannot reenter or dispose the executing instance",
    "instruction and nested metadata inputs are owned before hashing",
    "real engine trap poisons instead of becoming source R012 or speculative cleanup",
    "a real finish trap preserves the first source diagnostic and poisons the retained owner",
    "altered authority and metadata cannot widen the original emitted binary",
];
const ATOMIC_EXIT_TEST: &str =
    "Atomic observed Node exit independently proves quiescence without guessing cleanup";

/// Build the original-source consumer fixture for `mode`, run the real Node
/// consumer suite against it and return the passed test names.
fn consumer_run(mode: &str) -> BTreeSet<String> {
    let dir = Scratch::new(&format!("consumer-{mode}"));
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (strong, weak) = if mode == "local" {
        ("LocalShared", "LocalWeak")
    } else {
        ("AtomicShared", "AtomicWeak")
    };
    let template =
        fs::read_to_string(root.join("web/test/fixtures/wasm-shared-family.kh.in")).unwrap();
    let source = template
        .replace("__FAMILY__", mode)
        .replace("__STRONG__", strong)
        .replace("__WEAK__", weak)
        .replace("__CHUNKED__", &"Aλ🙂".repeat(190));
    let full = dir.write(&format!("{mode}.kh"), &source);
    let pure = dir.write(
        &format!("{mode}-pure.kh"),
        "fn square(x i64)->i64 effects [trap] {x x *}\nfn main() effects [] {}\n",
    );
    let target = format!("wasm32-{mode}-shared-v1");
    let full_exports: Vec<(&str, &str)> = EXPORTS.iter().map(|name| (*name, *name)).collect();
    let ((_, manifest), (_, pure_manifest)) = std::thread::scope(|scope| {
        let a = scope
            .spawn(|| build_wasm(&dir, &full, &target, &format!("{mode}.wasm"), &full_exports));
        let b = scope.spawn(|| {
            build_wasm(
                &dir,
                &pure,
                &target,
                &format!("{mode}-pure.wasm"),
                &[("square", "square")],
            )
        });
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_eq!(
        sidecar(&manifest)["functions"].as_object().unwrap().len(),
        19
    );
    let pattern = if mode == "local" {
        "^local: ".to_string()
    } else {
        "^atomic: |^Atomic observed".to_string()
    };
    let key = mode.to_uppercase();
    let result = Command::new("node")
        .args([
            "--test",
            "--test-timeout=600000",
            "--test-isolation=none",
            "--test-reporter=tap",
            &format!("--test-name-pattern={pattern}"),
            path(&root.join("web/test/wasm-shared-runtime.consumer.mjs")),
        ])
        .env(format!("KHAN_SHARED_WASM_{key}_MANIFEST"), &manifest)
        .env(
            format!("KHAN_SHARED_WASM_{key}_PURE_MANIFEST"),
            &pure_manifest,
        )
        .output()
        .expect("node must be on PATH for the shared Wasm consumer tests");
    let report = text(&result.stdout);
    assert!(
        result.status.success() && !report.contains("not ok"),
        "consumer suite failed:\n{report}\n{}",
        text(&result.stderr)
    );
    report
        .lines()
        .filter_map(|line| {
            let line = line.trim_start().strip_prefix("ok ")?;
            Some(line.split_once(" - ")?.1.to_string())
        })
        .collect()
}

#[test]
fn local_shared_wasm_consumer_suite_passes_against_original_source_modules() {
    let passed = consumer_run("local");
    let expected: BTreeSet<String> = CONSUMER_TESTS
        .iter()
        .map(|name| format!("local: {name}"))
        .collect();
    assert_eq!(passed, expected);
}

#[test]
fn atomic_shared_wasm_consumer_suite_passes_through_the_dedicated_worker() {
    let passed = consumer_run("atomic");
    let mut expected: BTreeSet<String> = CONSUMER_TESTS
        .iter()
        .map(|name| format!("atomic: {name}"))
        .collect();
    expected.insert(ATOMIC_EXIT_TEST.to_string());
    assert_eq!(passed, expected);
}

// ---------------------------------------------------------------------------
// SHAREDOWN-155 / 176 -- loader byte budgets and compiled ceilings
// ---------------------------------------------------------------------------

const BUDGET_SCRIPT: &str = r#"
import fs from 'node:fs';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
const [manifestPath, runtimePath] = process.argv.slice(2);
const {instantiateSharedPackage} = await import(pathToFileURL(runtimePath).href);
const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
const bytes = new Uint8Array(fs.readFileSync(path.join(path.dirname(manifestPath), manifest.module.path)));
const results = {};
const attempt = async (name, action) => {
  try { const runtime = await action(); await runtime.dispose(); results[name] = 'accepted'; }
  catch (error) { results[name] = String(error.message); }
};
await attempt('baseline', () => instantiateSharedPackage(manifest, bytes, {output() {}}));
await attempt('moduleTooLarge', () => instantiateSharedPackage(manifest, new Uint8Array(8388609)));
await attempt('moduleEmpty', () => instantiateSharedPackage(manifest, new Uint8Array(0)));
await attempt('manifestTooLarge', () => instantiateSharedPackage(JSON.stringify(manifest) + ' '.repeat(1048577), bytes));
for (const [key, value] of [['max_steps', 10000001], ['max_call_depth', 17], ['max_resource_bytes', 16777217],
    ['max_resource_handles', 4097], ['max_output_bytes', 1048577]]) {
  await attempt(key, () => instantiateSharedPackage({...manifest, runtime_limits: {...manifest.runtime_limits, [key]: value}}, bytes));
}
console.log(JSON.stringify(results));
"#;

#[test]
fn loader_enforces_byte_budgets_and_cannot_raise_compiled_ceilings() {
    let dir = Scratch::new("budget");
    let source = dir.write("a.kh", SIDE_SOURCE);
    let (_, manifest) = build_wasm(
        &dir,
        &source,
        "wasm32-local-shared-v1",
        "a.wasm",
        &[("square", "square")],
    );
    let script = dir.write("budget.mjs", BUDGET_SCRIPT);
    let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("web/wasm-shared-runtime.mjs");
    let result = node(&[path(&script), path(&manifest), path(&runtime)]);
    assert!(result.status.success(), "{}", text(&result.stderr));
    let observed: Json = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(observed["baseline"], "accepted");
    assert_eq!(
        observed["moduleTooLarge"],
        "invalid shared Wasm byte budget"
    );
    assert_eq!(observed["moduleEmpty"], "invalid shared Wasm byte budget");
    assert_eq!(
        observed["manifestTooLarge"],
        "shared JSON byte budget exhausted"
    );
    for key in [
        "max_steps",
        "max_call_depth",
        "max_resource_bytes",
        "max_resource_handles",
        "max_output_bytes",
    ] {
        let message = observed[key].as_str().unwrap();
        assert!(message.contains(key), "{key} was not refused: {message}");
    }
    // Neither the loader nor its worker consults the process environment, so no
    // environment variable can raise a compiled ceiling.
    for file in [
        "wasm-shared-runtime.mjs",
        "wasm-shared-engine.mjs",
        "wasm-shared-contract.mjs",
        "wasm-shared-worker.mjs",
    ] {
        let loader =
            fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("web").join(file))
                .unwrap();
        assert!(
            !loader.contains("process.env"),
            "{file} reads the environment"
        );
    }
    // A scalar-only module (no host-io entry) still retains the one private output
    // import: linker garbage collection does not change the admission contract.
    let wasm = Wasm::parse(&fs::read(dir.join("a.wasm")).unwrap());
    let functions: Vec<_> = wasm.imports.iter().filter(|i| i.2 == 0).collect();
    assert_eq!(functions.len(), 1);
    assert_eq!(
        (functions[0].0.as_str(), functions[0].1.as_str()),
        ("env", "khan_wasm_output_v1")
    );
}

// ---------------------------------------------------------------------------
// SHAREDOWN-128 / 131 / 149 -- real count atomics in the linked artifacts
// ---------------------------------------------------------------------------

fn disassemble(program: &str, arguments: &[&str]) -> String {
    let result = Command::new(program)
        .args(arguments)
        .output()
        .unwrap_or_else(|error| panic!("{program} must be installed: {error}"));
    assert!(
        result.status.success(),
        "{program}: {}",
        text(&result.stderr)
    );
    text(&result.stdout)
}

#[test]
fn linked_native_and_wasm_artifacts_contain_real_count_atomics_only_for_atomic_targets() {
    let dir = Scratch::new("atomics");
    let atomic_source = "fn main() effects [allocation trap nontermination-possible host-io] {\n\
         7 atomic.shared.new[i64] let owner owner atomic.shared.retain[i64] let twin\n\
         twin atomic.shared.payload[i64] println twin atomic.shared.drop[i64] owner atomic.shared.drop[i64]\n}\n";
    let local_source = atomic_source.replace("atomic.", "local.");
    let atomic = dir.write("atomic.kh", atomic_source);
    let local = dir.write("local.kh", &local_source);

    // Native: the staged Rust kernel is linked into the executable, which runs and
    // contains lock-prefixed compare-exchange (checked increments, extraction) and
    // lock xadd (the release decrement) machine instructions.
    let binary = dir.join("native");
    let build = khan(&[
        "build",
        path(&atomic),
        "--language-profile",
        PROFILE,
        "--experimental-llvm",
        "-o",
        path(&binary),
    ]);
    assert!(build.status.success(), "{}", text(&build.stderr));
    assert_eq!(text(&Command::new(&binary).output().unwrap().stdout), "7\n");
    let machine = disassemble("objdump", &["-d", "--no-show-raw-insn", path(&binary)]);
    assert!(
        machine.contains("lock cmpxchg"),
        "no locked compare-exchange in the linked executable"
    );
    assert!(
        machine.contains("lock xadd"),
        "no locked fetch_sub in the linked executable"
    );
    assert!(
        machine
            .lines()
            .any(|line| line.contains("lock cmpxchg") && line.contains("%r")),
        "no pointer-width CAS"
    );

    // Threaded Wasm: 32-bit coherent atomics are present (compare-exchange for the
    // checked increments and extraction, rmw.sub for releases); the private Local
    // target contains no atomic instruction at all.
    let (atomic_wasm, _) = build_wasm(&dir, &atomic, "wasm32-atomic-shared-v1", "atomic.wasm", &[]);
    let (local_wasm, _) = build_wasm(&dir, &local, "wasm32-local-shared-v1", "local.wasm", &[]);
    let atomic_text = disassemble("wasm-dis", &[path(&atomic_wasm)]);
    for opcode in [
        "i32.atomic.rmw.cmpxchg",
        "i32.atomic.rmw.sub",
        "i32.atomic.load",
    ] {
        assert!(atomic_text.contains(opcode), "Atomic module lacks {opcode}");
    }
    let local_text = disassemble("wasm-dis", &[path(&local_wasm)]);
    assert!(
        !local_text.contains("atomic."),
        "Local module contains an atomic instruction"
    );
}

// ---------------------------------------------------------------------------
// SHAREDOWN-158 / 173 -- locked package route, schema 8, freshness
// ---------------------------------------------------------------------------

const PACKAGE_DEP: &str =
    "module main;\npub fn imported()->i64 effects [] {999}\nfn hidden()->i64 effects [] {888}\n";
const PACKAGE_APP: &str = "module main; use dep.main as d;\npub fn answer()->i64 effects [] {d.imported}\nfn main() effects [] {}\n";

/// A two-package workspace locked for `wasm32-local-shared-v1`.
struct Package {
    dir: Scratch,
    lock: PathBuf,
}
impl Package {
    const TARGET: &'static str = "wasm32-local-shared-v1";
    fn new(name: &str) -> Self {
        let dir = Scratch::new(name);
        let manifest = |name: &str, dependency: &str| {
            format!(
                "schema_version = 7\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"main\"\npublish = false\n\
                 language_profile = \"{PROFILE}\"\n[sources]\nmain = \"src/main.kh\"\n[dependencies]\n{dependency}"
            )
        };
        for name in ["app", "dep"] {
            fs::create_dir_all(dir.join(&format!("{name}/src"))).unwrap();
        }
        dir.write("app/Khan.toml", &manifest("app", "dep = \"dep\"\n"));
        dir.write("dep/Khan.toml", &manifest("dep", ""));
        dir.write("dep/src/main.kh", PACKAGE_DEP);
        dir.write("app/src/main.kh", PACKAGE_APP);
        let lock = dir.join("local.lock");
        let package = Self { dir, lock };
        let locked = package.run("lock", Self::TARGET, &["-o", path(&package.lock)]);
        assert!(locked.status.success(), "{}", text(&locked.stderr));
        package
    }
    fn run(&self, command: &str, target: &str, extra: &[&str]) -> Output {
        let app = self.dir.join("app");
        let mut arguments = vec![
            command,
            path(&app),
            "--workspace",
            path(&self.dir.0),
            "--target",
            target,
        ];
        arguments.extend_from_slice(extra);
        khan(&arguments)
    }
    fn build(&self, target: &str, output: &Path, extra: &[&str]) -> Output {
        let mut arguments = vec!["--locked", path(&self.lock), "-o", path(output)];
        arguments.extend_from_slice(extra);
        self.run("build", target, &arguments)
    }
}

#[test]
fn locked_package_route_keeps_schema_7_lock_8_and_binds_original_sources() {
    let package = Package::new("package-build");
    let lock_text = fs::read_to_string(&package.lock).unwrap();
    assert!(lock_text.starts_with("khan-lock-v8\n"), "{lock_text}");
    assert!(lock_text.contains("\ntarget\twasm32-local-shared-v1\n"));
    assert!(lock_text.contains("\nartifact-abi\tkhan-shared-wasm32-checked-local-v1\n"));
    assert!(lock_text.contains("\nlanguage-profile\tshared-ownership-experiment-0\n"));
    let checked = package.run("check", Package::TARGET, &["--locked", path(&package.lock)]);
    assert!(checked.status.success(), "{}", text(&checked.stderr));

    // Default package selection: root-public concrete declarations plus root main.
    let output = package.dir.join("pk.wasm");
    let built = package.build(Package::TARGET, &output, &[]);
    assert!(built.status.success(), "{}", text(&built.stderr));
    let record = sidecar(&package.dir.join("pk.web.json"));
    assert_eq!(
        record["schema_version"], 8,
        "shared Wasm artifacts use separate schema 8"
    );
    assert_eq!(keys(&record["functions"]), set(&["answer", "main"]));
    assert_eq!(record["sources"].as_array().unwrap().len(), 2);
    for (index, name, source) in [
        (0, "app/src/main.kh", PACKAGE_APP),
        (1, "dep/src/main.kh", PACKAGE_DEP),
    ] {
        assert_eq!(record["sources"][index]["id"], index);
        assert_eq!(
            record["sources"][index]["name"], name,
            "original source names are bound"
        );
        assert_eq!(
            record["sources"][index]["sha256"],
            sha256(source.as_bytes()).as_str()
        );
    }
    let bytes = fs::read(&output).unwrap();
    assert_eq!(record["module"]["path"], "pk.wasm");
    assert_eq!(record["module"]["sha256"], sha256(&bytes).as_str());
    let embedded = Wasm::parse(&bytes)
        .customs
        .into_iter()
        .find(|(name, _)| name == "khan.abi")
        .unwrap()
        .1;
    let mut stripped = record.clone();
    stripped.as_object_mut().unwrap().remove("module");
    assert_eq!(serde_json::from_slice::<Json>(&embedded).unwrap(), stripped);
}

#[test]
fn locked_package_route_refuses_foreign_entries_targets_and_stale_sources() {
    let package = Package::new("package-refuse");
    // Imported or private names never become entries, however they are spelled.
    for name in ["imported", "hidden"] {
        let rejected = package.dir.join("rejected.wasm");
        let result = package.build(
            Package::TARGET,
            &rejected,
            &["--export", &format!("{name}={name}")],
        );
        assert_eq!(result.status.code(), Some(1), "{name}");
        assert!(
            text(&result.stderr).contains("B008 at 0..0: Wasm entry is not an original source entry in the permitted root surface"),
            "{name}: {}",
            text(&result.stderr)
        );
        assert!(!rejected.exists());
    }
    // The lock authenticates the selected route: a foreign target and the legacy
    // wasm32-web target refuse before any output exists.
    let foreign = package.dir.join("foreign.wasm");
    let result = package.build("wasm32-atomic-shared-v1", &foreign, &[]);
    assert_eq!(result.status.code(), Some(1));
    assert!(
        text(&result.stderr).contains(
            "P205 at 0..0: lock differs from exact source graph/compiler/target contract"
        )
    );
    assert!(!foreign.exists());
    let result = package.run(
        "lock",
        "wasm32-web",
        &["-o", path(&package.dir.join("web.lock"))],
    );
    assert_eq!(result.status.code(), Some(1));
    assert!(
        text(&result.stderr)
            .contains("P104: shared source packages grant no serialized Wasm authority")
    );

    // Freshness: changing a locked dependency source after locking is rejected
    // against the exact source graph and installs nothing.
    package
        .dir
        .write("dep/src/main.kh", &PACKAGE_DEP.replace("999", "1000"));
    let stale = package.dir.join("stale.wasm");
    let result = package.build(Package::TARGET, &stale, &["--export", "answer=answer"]);
    assert_eq!(result.status.code(), Some(1));
    assert!(
        text(&result.stderr).contains(
            "P205 at 0..0: lock differs from exact source graph/compiler/target contract"
        )
    );
    assert!(!stale.exists() && !package.dir.join("stale.web.json").exists());
}
