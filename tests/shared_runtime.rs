//! Consumer-side Rust API tests. These do not admit Khan source sharing.
use khan::shared_runtime::{AtomicShared, AtomicWeak, LocalShared, LocalWeak};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "khan-shared-runtime-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn runtime() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime/shared_ownership.rs")
}
fn compile(dir: &Path, name: &str, body: &str, executable: bool) -> std::process::Output {
    let source = dir.join(format!("{name}.rs"));
    fs::write(
        &source,
        format!(
            "#[path = {:?}]\npub mod shared_runtime;\nuse shared_runtime::*;\n{body}\n",
            runtime()
        ),
    )
    .unwrap();
    let mut command = Command::new("rustc");
    command
        .arg(&source)
        .args(["--edition=2024", "--crate-name", name]);
    if !executable {
        command.args(["--crate-type", "lib"]);
    }
    command.arg("-o").arg(dir.join(name)).output().unwrap()
}

#[test]
fn public_consumer_borrows_and_moves_real_values() {
    let first = LocalShared::new(String::from("local"));
    let held = first.retain();
    first.release();
    let borrowed = held.payload();
    assert_eq!(borrowed, "local");
    let weak = held.downgrade();
    let extracted = held.try_unwrap().ok().unwrap();
    assert_eq!(extracted, "local");
    assert!(weak.upgrade().is_none());
    let owner = AtomicShared::new(vec![3, 5, 8]);
    let retained = owner.retain();
    owner.release();
    let result = std::thread::spawn(move || {
        assert_eq!(retained.payload(), &[3, 5, 8]);
        retained.try_unwrap().ok().unwrap()
    })
    .join()
    .unwrap();
    assert_eq!(result, [3, 5, 8]);
    assert!(LocalWeak::<i64>::empty().upgrade().is_none());
    assert!(
        std::thread::spawn(|| AtomicWeak::<i64>::empty().upgrade().is_none())
            .join()
            .unwrap()
    );
}

#[test]
fn rust_capability_and_affinity_compile_boundaries() {
    let scratch = Scratch::new();
    let passing = r#"
fn send<T: Send>() {} fn sync<T: Sync>() {}
fn main() {
    send::<AtomicShared<String>>(); sync::<AtomicShared<String>>();
    send::<AtomicWeak<String>>(); sync::<AtomicWeak<String>>();
    let local = LocalShared::new(std::cell::Cell::new(1));
    assert_eq!(local.payload().get(), 1);
    let atomic_locally_used = AtomicShared::new(std::cell::Cell::new(2));
    assert_eq!(atomic_locally_used.payload().get(), 2);
}
"#;
    let result = compile(&scratch.0, "passing", passing, false);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let mut cases: Vec<(String, String, &str)> = Vec::new();
    for family in ["LocalShared", "LocalWeak"] {
        for bound in ["Send", "Sync"] {
            cases.push((
                format!("{}_{}", family.to_lowercase(), bound.to_lowercase()),
                format!(
                    "fn require<T: {bound}>() {{}} fn main() {{ require::<{family}<i64>>(); }}"
                ),
                "E0277",
            ));
        }
    }
    for family in ["AtomicShared", "AtomicWeak"] {
        for bound in ["Send", "Sync"] {
            cases.push((format!("{}_cell_{}", family.to_lowercase(), bound.to_lowercase()),
                format!("fn require<T: {bound}>() {{}} fn main() {{ require::<{family}<std::cell::Cell<i64>>>(); }}"), "E0277"));
            // MutexGuard is Sync but not Send. No user marker grants authority.
            cases.push((format!("{}_guard_{}", family.to_lowercase(), bound.to_lowercase()),
                format!("fn require<T: {bound}>() {{}} fn main() {{ require::<{family}<std::sync::MutexGuard<'static, i64>>>(); }}"), "E0277"));
        }
    }
    for family in ["LocalShared", "LocalWeak", "AtomicShared", "AtomicWeak"] {
        for bound in ["Copy", "Clone"] {
            cases.push((
                format!("{}_{}", family.to_lowercase(), bound.to_lowercase()),
                format!(
                    "fn require<T: {bound}>() {{}} fn main() {{ require::<{family}<i64>>(); }}"
                ),
                "E0277",
            ));
        }
        if family.ends_with("Shared") {
            cases.push((format!("{}_borrow_release", family.to_lowercase()),
                format!("fn main() {{ let h = {family}::new(String::from(\"pinned\")); let view = h.payload(); h.release(); println!(\"{{view}}\"); }}"), "E0505"));
            cases.push((format!("{}_borrow_unwrap", family.to_lowercase()),
                format!("fn main() {{ let h = {family}::new(String::from(\"pinned\")); let view = h.payload(); let _result = h.try_unwrap(); println!(\"{{view}}\"); }}"), "E0505"));
            cases.push((format!("{}_mutable_payload", family.to_lowercase()),
                format!("fn main() {{ let h = {family}::new(String::new()); h.payload().push_str(\"forbidden\"); }}"), "E0596"));
            cases.push((format!("{}_moved", family.to_lowercase()),
                format!("fn main() {{ let h = {family}::new(1); let moved = h; h.release(); moved.release(); }}"), "E0382"));
        } else {
            cases.push((
                format!("{}_no_payload", family.to_lowercase()),
                format!("fn main() {{ let h = {family}::<i64>::empty(); let _ = h.payload(); }}"),
                "E0599",
            ));
            cases.push((format!("{}_empty_moved", family.to_lowercase()),
                format!("fn main() {{ let h = {family}::<i64>::empty(); let moved = h; h.release(); moved.release(); }}"), "E0382"));
        }
    }
    cases.push((
        "nested_local".into(),
        "fn require<T: Send>() {} fn main() { require::<AtomicShared<LocalShared<i64>>>(); }"
            .into(),
        "E0277",
    ));
    cases.push(("raw_handle".into(), "fn main() { let _ = AtomicShared::<i64> { pointer: std::ptr::NonNull::dangling(), payload_type: std::marker::PhantomData }; }".into(), "E0451"));
    for (name, body, code) in cases {
        let result = compile(&scratch.0, &name, &body, false);
        assert!(!result.status.success(), "{name} compiled unexpectedly");
        let diagnostic = String::from_utf8_lossy(&result.stderr);
        assert!(diagnostic.contains(code), "{name}: {diagnostic}");
    }
}

#[test]
fn allocator_returns_null_before_any_handle_publication() {
    let scratch = Scratch::new();
    let body = r#"
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, Ordering};
static FAIL_NEXT: AtomicBool = AtomicBool::new(false);
struct Allocator;
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if FAIL_NEXT.swap(false, Ordering::SeqCst) { std::ptr::null_mut() }
        else { unsafe { System.alloc(layout) } }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout); }
    }
}
#[global_allocator] static ALLOCATOR: Allocator = Allocator;
fn main() {
    let atomic = std::env::args().nth(1).unwrap() == "atomic";
    let input = String::from("fully initialized owned input");
    FAIL_NEXT.store(true, Ordering::SeqCst);
    if atomic { let _published = AtomicShared::new(input); }
    else { let _published = LocalShared::new(input); }
    panic!("allocation unexpectedly published a handle");
}
"#;
    let built = compile(&scratch.0, "allocation_failure", body, true);
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    for family in ["local", "atomic"] {
        let result = Command::new(scratch.0.join("allocation_failure"))
            .arg(family)
            .output()
            .unwrap();
        assert!(!result.status.success());
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(result.status.signal(), Some(6));
        }
        let diagnostic = String::from_utf8_lossy(&result.stderr);
        assert!(
            diagnostic.contains("shared ownership: allocation-failure"),
            "{family}: {diagnostic}"
        );
        assert!(!diagnostic.contains("unexpectedly published"));
    }
}
