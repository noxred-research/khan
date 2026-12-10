//! P003-T02 / K005-AC02: region arena escape rejection, promotion, destruction order,
//! Weak cycles and audited unsafe capabilities, through the public Rust API.
//! Specification: docs/spec/region-arenas.md. These do not admit Khan source regions.
use khan::ownership::{
    AccessKind, BasicBlock, BlockId, Capabilities, LoanId, LoanKind, Op, OwnershipProgram, Place,
    Region as ModelRegion, Terminator, VerificationLimits, verify,
};
use khan::shared_payload::{
    ConfinedEdge, Error, Limits, LocalPayload, LocalStrong, PayloadRef, PayloadType, ScalarValue,
};
use khan::shared_runtime::LocalShared;
use khan::shared_runtime::region::{
    Capability, Promote, Region, RegionError, RegionLimits, promote, promote_boxed,
};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "khan-region-arena-{}-{}",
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
            "#[path = {:?}]\npub mod shared_runtime;\nuse shared_runtime::region::*;\n#[allow(unused_imports)]\n\
             use shared_runtime::*;\n{body}\n",
            runtime()
        ),
    )
    .unwrap();
    let mut command = Command::new("rustc");
    command
        .arg(&source)
        .args(["--edition=2024", "--crate-name", name, "-A", "dead_code"]);
    if !executable {
        command.args(["--crate-type", "lib"]);
    }
    command.arg("-o").arg(dir.join(name)).output().unwrap()
}

// ---- Escaping arena loans reject -----------------------------------------------

#[test]
fn escaping_loans_and_non_static_promotions_are_rejected_by_actual_rustc() {
    let scratch = Scratch::new();
    let passing = r#"
struct Node<'r> { value: u32, next: std::cell::Cell<Option<&'r Node<'r>>> }
fn sum<'r>(region: &'r Region) -> u32 {
    let a = region.alloc_pod(Node { value: 1, next: std::cell::Cell::new(None) });
    let b = region.alloc_pod(Node { value: 2, next: std::cell::Cell::new(Some(a)) });
    a.next.set(Some(b));
    a.value + b.next.get().unwrap().value
}
fn main() {
    let mut region = Region::new();
    assert_eq!(sum(&region), 3);
    let copy: String = promote(region.alloc(String::from("kept")));
    region.reset();
    drop(region);
    assert_eq!(copy, "kept");
}
"#;
    let result = compile(&scratch.0, "passing", passing, false);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let cases: &[(&str, &str, &str)] = &[
        (
            "loan_outlives_region",
            "fn main() { let r: &mut u32; { let region = Region::new(); r = region.alloc(1u32); } *r += 1; }",
            "E0597",
        ),
        (
            "region_dropped_under_loan",
            "fn main() { let region = Region::new(); let r = region.alloc(1u32); drop(region); *r += 1; }",
            "E0505",
        ),
        (
            "region_moved_under_loan",
            "fn main() { let region = Region::new(); let r = region.alloc(1u32); let moved = region; *r += 1; let _ = moved; }",
            "E0505",
        ),
        (
            "reset_under_loan",
            "fn main() { let mut region = Region::new(); let r = region.alloc(1u32); region.reset(); *r += 1; }",
            "E0502",
        ),
        (
            "returned_from_function",
            "fn leak() -> &'static u32 { let region = Region::new(); region.alloc(1u32) }",
            "E0515",
        ),
        (
            "stored_in_longer_lived_collection",
            "fn main() { let mut kept: Vec<&mut u32> = Vec::new(); { let region = Region::new(); kept.push(region.alloc(1u32)); } println!(\"{}\", kept.len()); }",
            "E0597",
        ),
        (
            "loan_into_owning_value",
            "fn main() { let region = Region::new(); let a = region.alloc(1u32); region.alloc(Box::new(a)); }",
            "E0597",
        ),
        (
            "borrowed_local_into_owning_value",
            "fn main() { let local = 5u32; let region = Region::new(); region.alloc(&local); }",
            "E0597",
        ),
        (
            "drop_glue_requires_the_pod_path",
            "pub fn probe() { let region = Region::new(); region.alloc_pod(String::new()); }",
            "E0080",
        ),
        (
            "promote_of_a_borrowing_value",
            "struct Holds<'a>(&'a u32); impl<'a> Promote for Holds<'a> { fn promote(&self) -> Self { Holds(self.0) } }",
            "E0478",
        ),
        (
            "region_is_not_send",
            "fn require<T: Send>() {} fn main() { require::<Region>(); }",
            "E0277",
        ),
        (
            "region_is_not_sync",
            "fn require<T: Sync>() {} fn main() { require::<Region>(); }",
            "E0277",
        ),
        (
            "raw_loan_is_not_send",
            "fn require<T: Send>() {} fn main() { require::<RawLoan<u32>>(); }",
            "E0277",
        ),
        (
            "resolve_requires_unsafe",
            "fn main() { let region = Region::new(); let v = region.alloc(1u32); let raw = region.escape_raw(&*v, \"s\").unwrap(); let _ = region.resolve(raw, \"s\"); }",
            "E0133",
        ),
        (
            "borrowing_destructor_requires_unsafe",
            "fn main() { let region = Region::new(); let _ = region.alloc_borrowing(1u32, \"s\"); }",
            "E0133",
        ),
        (
            "assume_init_requires_unsafe",
            "fn main() { let region = Region::new(); let slot = region.alloc_uninit::<u32>().unwrap(); let _ = slot.assume_init(\"s\"); }",
            "E0133",
        ),
    ];
    for (name, body, code) in cases {
        let result = compile(&scratch.0, name, body, false);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success(), "{name} compiled:\n{stderr}");
        assert!(
            stderr.contains(&format!("error[{code}]")),
            "{name}: expected {code}\n{stderr}"
        );
    }
}

#[test]
fn a_destructor_that_unwinds_aborts_without_resuming_cleanup() {
    let scratch = Scratch::new();
    let body = r#"
struct Bomb;
impl Drop for Bomb { fn drop(&mut self) { panic!("destructor failure"); } }
struct Later;
impl Drop for Later { fn drop(&mut self) { println!("later destructor ran"); } }
fn main() {
    let region = Region::new();
    region.alloc(Later);
    region.alloc(Bomb);
    println!("before");
    drop(region);
    println!("after region drop");
}
"#;
    let build = compile(&scratch.0, "bomb", body, true);
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(scratch.0.join("bomb")).output().unwrap();
    assert!(!run.status.success());
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(run.status.signal(), Some(6), "terminated by abort");
    }
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stdout.contains("before"), "{stdout}");
    assert!(
        !stdout.contains("later destructor ran"),
        "no resumed cleanup: {stdout}"
    );
    assert!(!stdout.contains("after region drop"));
    assert!(
        stderr.contains("region arena: destructor-failure"),
        "{stderr}"
    );
}

#[test]
fn quota_exhaustion_of_the_infallible_form_is_a_terminal_trap() {
    let scratch = Scratch::new();
    let body = r#"
struct Loud;
impl Drop for Loud { fn drop(&mut self) { println!("destructor ran"); } }
fn main() {
    let region = Region::with_limits(RegionLimits { max_objects: 1, ..RegionLimits::default() }).unwrap();
    region.alloc(1u8);
    region.alloc(Loud);
    println!("unreachable");
}
"#;
    let build = compile(&scratch.0, "quota", body, true);
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(scratch.0.join("quota")).output().unwrap();
    assert!(!run.status.success());
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        !stdout.contains("destructor ran") && !stdout.contains("unreachable"),
        "{stdout}"
    );
    assert!(String::from_utf8_lossy(&run.stderr).contains("region arena: quota-exhausted"));
}

// ---- Model correspondence -------------------------------------------------------

fn program(operations: Vec<Op>) -> OwnershipProgram {
    OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![BasicBlock {
            id: BlockId(0),
            operations,
            terminator: Terminator::Return,
        }],
    }
}
fn verdict(operations: Vec<Op>) -> Result<(), &'static str> {
    verify(&program(operations), &VerificationLimits::default())
        .map(|_| ())
        .map_err(|e| e.code)
}
fn scoped(place: u32, region: u32) -> Op {
    Op::Allocate {
        place: Place(place),
        region: ModelRegion(region),
        capabilities: Capabilities {
            transfer: false,
            share: false,
        },
    }
}

/// The runtime rules mirror the abstract region verifier of `ownership-core.md`:
/// a loan cannot outlive its region (O102), a region cannot close while storage
/// is retained (O102), scoped storage cannot be transferred out (O102), and legal
/// promotion is a new root-heap allocation made while the arena value is readable.
#[test]
fn abstract_region_verifier_rejects_the_same_escapes_the_runtime_rejects() {
    let begin = || Op::BeginRegion {
        region: ModelRegion(1),
    };
    let end = || Op::EndRegion {
        region: ModelRegion(1),
    };
    // Promotion: read the scoped value, allocate a fresh root-heap owner, then
    // close the region and transfer only the heap copy out.
    assert_eq!(
        verdict(vec![
            begin(),
            scoped(1, 1),
            Op::Access {
                place: Place(1),
                kind: AccessKind::Read
            },
            scoped(2, 0),
            Op::Drop { place: Place(1) },
            end(),
            Op::TransferOut { place: Place(2) },
        ]),
        Ok(())
    );
    // A loan of arena storage that claims the longer-lived root region.
    assert_eq!(
        verdict(vec![
            begin(),
            scoped(1, 1),
            Op::Borrow {
                loan: LoanId(1),
                place: Place(1),
                kind: LoanKind::Shared,
                region: ModelRegion(0),
            },
        ]),
        Err("O102")
    );
    // The region closes while its storage is still retained.
    assert_eq!(verdict(vec![begin(), scoped(1, 1), end()]), Err("O102"));
    // Arena storage is moved out as if it were a heap owner.
    assert_eq!(
        verdict(vec![
            begin(),
            scoped(1, 1),
            Op::TransferOut { place: Place(1) },
            end(),
        ]),
        Err("O102")
    );
    // Storage destroyed while a loan of it is live (the runtime form is E0505/E0502).
    assert_eq!(
        verdict(vec![
            begin(),
            scoped(1, 1),
            Op::Borrow {
                loan: LoanId(1),
                place: Place(1),
                kind: LoanKind::Shared,
                region: ModelRegion(1),
            },
            Op::Drop { place: Place(1) },
            end(),
        ]),
        Err("O101")
    );
}

// ---- Promotion of closed payload carriers --------------------------------------

fn limits() -> Limits {
    Limits::default()
}

fn same(
    a: PayloadRef<'_, khan::shared_payload::Confined>,
    b: PayloadRef<'_, khan::shared_payload::Confined>,
) {
    assert!(
        a.ty().as_ref() == b.ty().as_ref(),
        "schema identity differs"
    );
    match (a.scalar(), b.scalar()) {
        (Some(x), Some(y)) => {
            // Bit-exact, including NaN payloads and signed zero.
            let bits = |v: ScalarValue| match v {
                ScalarValue::F32(f) => u64::from(f.to_bits()),
                ScalarValue::F64(f) => f.to_bits(),
                ScalarValue::I32(i) => i as u64,
                ScalarValue::I64(i) => i as u64,
                ScalarValue::Bool(v) => u64::from(v),
                ScalarValue::Unit => 0,
            };
            assert_eq!((x.kind(), bits(x)), (y.kind(), bits(y)));
        }
        (None, None) => {}
        _ => panic!("scalar presence differs"),
    }
    assert_eq!(a.text(), b.text());
    assert_eq!(a.bytes(), b.bytes());
    assert_eq!(a.buffer_i64(), b.buffer_i64());
    assert_eq!(a.variant_tag(), b.variant_tag());
    assert_eq!(a.field_count(), b.field_count());
    for index in 0..a.field_count().unwrap_or(0) {
        same(a.field(index).unwrap(), b.field(index).unwrap());
    }
    match (a.edge(), b.edge()) {
        (Some(ConfinedEdge::LocalStrong(x)), Some(ConfinedEdge::LocalStrong(y))) => {
            assert!(
                std::ptr::eq(x.payload(), y.payload()),
                "edge identity differs"
            );
        }
        (Some(ConfinedEdge::LocalWeak(x)), Some(ConfinedEdge::LocalWeak(y))) => {
            assert!(x.ty().as_ref() == y.ty().as_ref());
        }
        (None, None) => {}
        _ => panic!("edge presence or family differs"),
    }
}

fn text(value: &str) -> LocalPayload {
    LocalPayload::text(value.into(), limits()).unwrap()
}

fn record(fields: Vec<LocalPayload>) -> LocalPayload {
    let types: Vec<_> = fields.iter().map(|f| f.ty().clone()).collect();
    let ty = PayloadType::record(&types, limits()).unwrap();
    LocalPayload::record(ty, fields, limits()).unwrap()
}

#[test]
fn payload_promotion_is_an_exact_copy_with_retained_edges() {
    let shared = LocalStrong::new(text("shared leaf"), limits()).unwrap();
    let weak = shared.downgrade();
    let edge = |e: ConfinedEdge| {
        let (family, strength) = match &e {
            ConfinedEdge::LocalStrong(_) => (
                khan::shared_payload::Family::Local,
                khan::shared_payload::Strength::Strong,
            ),
            _ => (
                khan::shared_payload::Family::Local,
                khan::shared_payload::Strength::Weak,
            ),
        };
        let payload = match &e {
            ConfinedEdge::LocalStrong(v) => v.ty().clone(),
            ConfinedEdge::LocalWeak(v) => v.ty().clone(),
            _ => unreachable!(),
        };
        let ty = PayloadType::shared(family, strength, &payload, limits()).unwrap();
        LocalPayload::edge(ty, e, limits()).unwrap()
    };
    let region = Region::new();
    let original = region.alloc(record(vec![
        LocalPayload::scalar(
            ScalarValue::F64(f64::from_bits(0x7ff8_0000_dead_0001)),
            limits(),
        )
        .unwrap(),
        LocalPayload::scalar(ScalarValue::F32(-0.0), limits()).unwrap(),
        LocalPayload::scalar(ScalarValue::I32(i32::MIN), limits()).unwrap(),
        LocalPayload::scalar(ScalarValue::Unit, limits()).unwrap(),
        text("héllo"),
        LocalPayload::bytes(vec![0, 255, 7], limits()).unwrap(),
        LocalPayload::buffer_i64(vec![i64::MIN, 0, i64::MAX], limits()).unwrap(),
        record(vec![text("inner"), record(vec![])]),
        edge(ConfinedEdge::LocalStrong(shared.retain())),
        edge(ConfinedEdge::LocalWeak(weak.retain())),
    ]));
    let copy = original.promote(limits()).unwrap();
    same(original.view(), copy.view());
    // Edges are retained, so the copy keeps the shared payload alive on its own.
    let region_ptr = region.id();
    drop(region);
    assert_ne!(region_ptr, 0);
    same(copy.view(), copy.view());
    let probe = shared.retain();
    assert_eq!(
        probe.try_unwrap(limits()).err().map(|r| r.error),
        Some(Error::NotUnique),
        "the copy holds its own retain"
    );
    assert!(weak.upgrade().is_some());
    drop(copy);
    assert!(
        shared.try_unwrap(limits()).is_ok(),
        "the copy's retain is released"
    );
    assert!(weak.upgrade().is_none());
}

#[test]
fn payload_promotion_checks_admission_first_and_is_iterative() {
    let leaf = LocalPayload::scalar(ScalarValue::I64(9), limits()).unwrap();
    let strong = LocalStrong::new(text("alive"), limits()).unwrap();
    let ty = PayloadType::shared(
        khan::shared_payload::Family::Local,
        khan::shared_payload::Strength::Strong,
        strong.ty(),
        limits(),
    )
    .unwrap();
    let edge =
        LocalPayload::edge(ty, ConfinedEdge::LocalStrong(strong.retain()), limits()).unwrap();
    let pair = record(vec![leaf, edge]);
    let tight = Limits {
        max_nodes: 1,
        ..limits()
    };
    assert_eq!(pair.promote(tight).err(), Some(Error::NodeLimit));
    // The refused promotion retained nothing.
    drop(pair);
    assert!(strong.try_unwrap(limits()).is_ok());

    // 30,000 nested records on a 256 KiB stack: recursion would overflow.
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let mut value = LocalPayload::scalar(ScalarValue::I64(1), limits()).unwrap();
            for _ in 0..30_000 {
                value = record(vec![value]);
            }
            let copy = value.promote(limits()).unwrap();
            let mut a = value.view();
            let mut b = copy.view();
            let mut depth = 0;
            while let (Some(x), Some(y)) = (a.field(0), b.field(0)) {
                a = x;
                b = y;
                depth += 1;
            }
            assert_eq!(depth, 30_000);
            assert_eq!(a.scalar(), b.scalar());
            drop(copy);
            drop(value);
        })
        .unwrap()
        .join()
        .unwrap();
}

// ---- Destruction order and Weak cycles through the public API -------------------

#[test]
fn public_region_orders_destruction_and_keeps_weak_cycle_semantics() {
    struct Node {
        name: &'static str,
        log: Rc<RefCell<Vec<&'static str>>>,
        child: RefCell<Option<LocalShared<Node>>>,
        parent: RefCell<khan::shared_runtime::LocalWeak<Node>>,
    }
    impl Drop for Node {
        fn drop(&mut self) {
            self.log.borrow_mut().push(self.name);
        }
    }
    let log = Rc::new(RefCell::new(Vec::new()));
    let node = |name| {
        LocalShared::new(Node {
            name,
            log: log.clone(),
            child: RefCell::new(None),
            parent: RefCell::new(khan::shared_runtime::LocalWeak::empty()),
        })
    };
    let watcher;
    {
        let region = Region::new();
        let first = region.alloc(node("first-handle"));
        let second = region.alloc(node("second-handle"));
        let child = node("child-of-second");
        *child.payload().parent.borrow_mut() = second.downgrade();
        *second.payload().child.borrow_mut() = Some(child);
        watcher = first.downgrade();
        let _ = first;
    }
    // Reverse registration: second-handle's payload first (it owns the child), then first-handle.
    assert_eq!(
        *log.borrow(),
        ["second-handle", "child-of-second", "first-handle"]
    );
    assert!(watcher.upgrade().is_none());
    watcher.release();
}

#[test]
fn promote_trait_is_implemented_for_the_documented_host_types_only() {
    fn exact<T: Promote + PartialEq + std::fmt::Debug>(value: T) {
        assert_eq!(promote(&value), value);
    }
    exact(5u8);
    exact(-5i128);
    exact('λ');
    exact(String::from("text"));
    exact(vec![Some(1u16), None]);
    exact((1u8, String::from("a"), [1.5f32, 2.5], Box::new(7i64)));
    let region = Region::new();
    let boxed = promote_boxed(region.alloc(vec![String::from("deep")]));
    drop(region);
    assert_eq!(*boxed, ["deep"]);
}

// ---- Audit ---------------------------------------------------------------------

#[test]
fn every_unsafe_capability_use_is_audited_with_its_site() {
    let region = Region::with_limits(RegionLimits {
        max_audit_records: 8,
        ..RegionLimits::default()
    })
    .unwrap();
    let value = region.alloc(5u32);
    let raw = region.escape_raw(&*value, "audit:escape").unwrap();
    assert_eq!(*unsafe { region.resolve(raw, "audit:resolve") }.unwrap(), 5);
    let mut slot = region.alloc_uninit::<u32>().unwrap();
    unsafe { slot.as_mut_ptr().write(6) };
    assert_eq!(*unsafe { slot.assume_init("audit:init") }.unwrap(), 6);
    let borrowing = unsafe { region.alloc_borrowing(&*value, "audit:borrowing") }.unwrap();
    assert_eq!(**borrowing, 5);
    let sites: Vec<_> = region
        .audit_log()
        .iter()
        .map(|record| (record.capability, record.site))
        .collect();
    assert_eq!(
        sites,
        [
            (Capability::RawEscape, "audit:escape"),
            (Capability::RawResolve, "audit:resolve"),
            (Capability::UninitStorage, "audit:init"),
            (Capability::BorrowingDestructor, "audit:borrowing"),
        ]
    );
    // The safe operations are never audited.
    region.alloc(1u8);
    region.alloc_pod(2u8);
    assert_eq!(region.audit_log().len(), 4);
    assert_eq!(
        Region::with_limits(RegionLimits {
            max_bytes: 0,
            ..RegionLimits::default()
        })
        .unwrap_err(),
        RegionError::InvalidLimits
    );
}
