//! Executed assertions for native-views.md, owning-records.md,
//! partial-records.md, resources.md and returned-loans.md rules that previously
//! had no executed test (P008-T01 semantics audit gap closure).

use khan::check::LanguageProfile;
use khan::eval::{RunLimits, execute};
use khan::{Limits, compile_with_profile};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const KHAN: &str = env!("CARGO_BIN_EXE_khan");

const VIEWS: &str = "text-views-experiment-0";
const VARIANTS: &str = "text-views-variants-experiment-0";
const NATIVE_CONTRACT: &str = "lexical-octets-native-v1";
const DATA_TYPES: &str = "data-types-experiment-0";
const RETURNED: &str = "returned-loans-experiment-0";

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "khan-spec-rv-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn khan(args: &[&dyn AsRef<std::ffi::OsStr>]) -> Output {
    Command::new(KHAN)
        .args(args.iter().map(|a| a.as_ref()))
        .output()
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn sha256_hex(parts: &[&[u8]]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part);
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------
// native-views.md

/// Build a standalone native-view LLVM artifact; returns (success, stderr, text).
fn view_llvm(
    scratch: &Scratch,
    profile: &str,
    source: &str,
    extra: &[&str],
) -> (bool, String, String) {
    let input = scratch.write("main.kh", source);
    let output = scratch.path("main.ll");
    let _ = fs::remove_file(&output);
    let mut args: Vec<&dyn AsRef<std::ffi::OsStr>> = vec![
        &"build",
        &input,
        &"--language-profile",
        &profile,
        &"--native-contract",
        &NATIVE_CONTRACT,
        &"--emit",
        &"llvm",
    ];
    for flag in extra {
        args.push(flag);
    }
    args.push(&"-o");
    args.push(&output);
    let result = khan(&args);
    let text = fs::read_to_string(&output).unwrap_or_default();
    (result.status.success(), stderr(&result), text)
}

const IDENTITY_PREFIX: &str = "; lexical native source/layout/helper/limits sha256 ";

/// Splits the emitted module into (identity hash, text the identity covers).
fn identity(text: &str) -> (String, &str) {
    let at = text.rfind(IDENTITY_PREFIX).expect("layout identity line");
    let line = &text[at + IDENTITY_PREFIX.len()..];
    assert!(
        line.ends_with('\n') && line.trim_end().len() == 64,
        "{line:?}"
    );
    (line.trim_end().to_owned(), &text[..at])
}

const VIEW_SOURCE: &str = "fn count(in t Text)->i64 effects [trap] { t text.scalars }\nfn main() effects [allocation trap host-io] { \"ab\" let t t 0 1 text.slice.with { count println } }\n";

/// native-views.md: the new layout identity uses a new hash domain and binds
/// exact source bytes, source profile, typed descriptor, helper declarations,
/// selected limits and emitted code, without reinterpreting the old descriptor
/// identity.
#[test]
fn native_view_layout_identity_binds_domain_source_profile_limits_and_code() {
    let scratch = Scratch::new("identity");
    let (ok, err, text) = view_llvm(&scratch, VIEWS, VIEW_SOURCE, &[]);
    assert!(ok, "{err}");
    let (hash, covered) = identity(&text);

    // Exact formula: new domain, profile name, length-prefixed source bytes, emitted text.
    let expected = sha256_hex(&[
        b"KHAN-LEXICAL-OCTETS-NATIVE-V1\0",
        VIEWS.as_bytes(),
        &(VIEW_SOURCE.len() as u64).to_le_bytes(),
        VIEW_SOURCE.as_bytes(),
        covered.as_bytes(),
    ]);
    assert_eq!(hash, expected);
    // It is not the bare digest of the emitted code (the domain matters) ...
    assert_ne!(hash, sha256_hex(&[covered.as_bytes()]));
    // ... and the old typed-descriptor layout identity stays a separate, unchanged line.
    let layout = covered
        .lines()
        .find_map(|l| l.strip_prefix("; private partial layout-sha256 "))
        .expect("descriptor layout identity line retained");
    assert_eq!(layout.len(), 64);
    assert_ne!(layout, hash);

    // Same inputs, same identity (deterministic).
    let (_, _, again) = view_llvm(&scratch, VIEWS, VIEW_SOURCE, &[]);
    assert_eq!(identity(&again).0, hash);

    // Exact source bytes: a trailing newline changes the identity.
    let changed = format!("{VIEW_SOURCE}\n");
    let (ok, err, text) = view_llvm(&scratch, VIEWS, &changed, &[]);
    assert!(ok, "{err}");
    let (source_hash, covered) = identity(&text);
    assert_ne!(source_hash, hash);
    assert_eq!(
        source_hash,
        sha256_hex(&[
            b"KHAN-LEXICAL-OCTETS-NATIVE-V1\0",
            VIEWS.as_bytes(),
            &(changed.len() as u64).to_le_bytes(),
            changed.as_bytes(),
            covered.as_bytes(),
        ])
    );

    // Selected limits: each ceiling is part of the identity.
    for (flag, value) in [
        ("--native-view-heap-bytes", "1048576"),
        ("--native-view-owners", "64"),
        ("--native-view-controls", "8"),
        ("--native-view-work", "1000"),
    ] {
        let (ok, err, text) = view_llvm(&scratch, VIEWS, VIEW_SOURCE, &[flag, value]);
        assert!(ok, "{flag}: {err}");
        let (limited, _) = identity(&text);
        assert_ne!(limited, hash, "{flag} must change the identity");
    }

    // Source profile: the same bytes under the sibling view profile differ.
    let (ok, err, text) = view_llvm(&scratch, VARIANTS, VIEW_SOURCE, &[]);
    assert!(ok, "{err}");
    let (variant_hash, covered) = identity(&text);
    assert_ne!(variant_hash, hash);
    assert_eq!(
        variant_hash,
        sha256_hex(&[
            b"KHAN-LEXICAL-OCTETS-NATIVE-V1\0",
            VARIANTS.as_bytes(),
            &(VIEW_SOURCE.len() as u64).to_le_bytes(),
            VIEW_SOURCE.as_bytes(),
            covered.as_bytes(),
        ])
    );
}

fn expect_nv004(scratch: &Scratch, source: &str, what: &str, message: &str) {
    let (ok, err, text) = view_llvm(scratch, VARIANTS, source, &[]);
    assert!(!ok, "{what} must be rejected");
    assert!(err.contains("NV004:"), "{what}: {err}");
    assert!(err.contains(message), "{what}: {err}");
    assert!(
        text.is_empty(),
        "{what}: rejected route published an artifact"
    );
}

/// native-views.md: storage admission maxima are 4096 logical bytes per type
/// product, 64 type nesting levels and 8192 logical bytes of function
/// frame/scratch; exceeding any of them reports `NV004`.
#[test]
fn native_view_storage_admission_maxima_are_exact() {
    let scratch = Scratch::new("maxima");

    // Type product: a record costs 16 bytes plus 8 per scalar field.
    // 16 + 8*510 = 4096 is admitted, 16 + 8*511 = 4104 is not.
    let product = |fields: usize| {
        let members = (0..fields)
            .map(|i| format!("f{i} i64"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("record P {{ {members} }}\nfn main() effects [] {{}}\n")
    };
    let (ok, err, _) = view_llvm(&scratch, VARIANTS, &product(510), &[]);
    assert!(ok, "4096-byte product is admitted: {err}");
    expect_nv004(
        &scratch,
        &product(511),
        "4104-byte product",
        "native view type product exceeds bounded layout contract",
    );

    // Type nesting: levels of nested records above 64 reject as depth. (A type
    // this deep also exhausts the 8192-byte frame of any function that uses it,
    // so a 62-level chain is the deepest fully admitted one and 64 levels pass
    // the depth rule but stop at the frame maximum.)
    let nested = |levels: usize| {
        let mut source = String::from("record N0 { x Bytes }\n");
        for depth in 1..levels {
            source.push_str(&format!("record N{depth} {{ x N{} }}\n", depth - 1));
        }
        source.push_str(&format!(
            "fn f(take v N{}) effects [] {{}}\nfn main() effects [] {{}}\n",
            levels - 1
        ));
        source
    };
    let (ok, err, _) = view_llvm(&scratch, VARIANTS, &nested(62), &[]);
    assert!(ok, "a 62-level chain is admitted: {err}");
    expect_nv004(
        &scratch,
        &nested(64),
        "64 nesting levels (frame maximum, not depth)",
        "native view logical frame allowance exhausted",
    );
    expect_nv004(
        &scratch,
        &nested(65),
        "65 nesting levels",
        "native view type depth exceeds bounded layout contract",
    );

    // Function frame/scratch: 192 bytes of fixed scratch plus 16 logical bytes
    // (two 8-byte slots) per i64 value. 192 + 16*500 = 8192 is admitted, 501
    // values (8208) are not.
    let frame = |values: usize| format!("fn main() effects [] {{{}}}\n", " 1 drop".repeat(values));
    let (ok, err, _) = view_llvm(&scratch, VARIANTS, &frame(500), &[]);
    assert!(ok, "8192-byte frame is admitted: {err}");
    expect_nv004(
        &scratch,
        &frame(501),
        "8208-byte frame",
        "native view logical frame allowance exhausted",
    );
}

// ---------------------------------------------------------------------------
// owning-records.md

fn data_types(source: &str) -> khan::Diagnostic {
    compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .expect_err(source)
}

/// owning-records.md: dup, over, equality, printing, arithmetic, numeric casts
/// and scalar foreign conversion cannot copy or reinterpret an owning record.
#[test]
fn owning_records_cannot_be_copied_compared_printed_cast_or_passed_to_c() {
    let record = "record Pair {left Buffer<i64>,right Buffer<i64>}\n";
    let program = |body: &str| {
        format!(
            "{record}extern c fn foreign_add(left i64, right i64) -> i64;\n\
             fn main() effects [allocation trap host-io] {{ 1 buffer.new 2 buffer.new record.new Pair let p {body} }}\n"
        )
    };
    // Sanity: the same record is accepted when none of the forbidden operations is used.
    compile_with_profile(
        &program("p drop"),
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .expect("a plain record program checks");
    for (body, message) in [
        ("p dup let q", "dup requires a Copy value"),
        ("p p over", "over requires a Copy value"),
        ("p p == println", "== requires compatible scalar operands"),
        ("p p + println", "+ requires compatible scalar operands"),
        ("p println", "buffer printing is not implemented"),
        ("p i32.cast println", "numeric operand required"),
        ("p i64.cast println", "numeric operand required"),
        ("p f64.cast println", "numeric operand required"),
        (
            "p 1 unsafe.call foreign_add println",
            "nominal/ground types differ",
        ),
    ] {
        let error = data_types(&program(body));
        assert_eq!(error.code, "E0205", "{body}: {error:?}");
        assert!(
            error.message.contains(message),
            "{body}: expected `{message}` in `{}`",
            error.message
        );
    }
}

/// owning-records.md: native physical aggregate expansion has a conservative
/// 16 MiB ceiling, independent of logical limits; a small reused nominal
/// descriptor DAG exceeding it rejects before rendering.
#[test]
fn native_physical_aggregate_expansion_ceiling_is_exactly_16_mib() {
    // R0 { x i64 } = 16 bytes; R_n { a R_(n-1), b R_(n-1) } = 8 + 2*R_(n-1),
    // i.e. 24 * 2^n - 8 bytes. `Own` adds an 8-byte buffer and these children.
    // Choose children so Own is exactly 16 MiB (accepted) and 16 MiB + 8 (rejected).
    let sized = |target: usize| -> String {
        let size = |n: u32| 24usize * (1usize << n) - 8;
        let mut remaining = target - 16;
        let mut parts = Vec::new();
        for n in (0..=19).rev() {
            while remaining >= size(n) {
                parts.push(n);
                remaining -= size(n);
            }
        }
        assert_eq!(remaining % 8, 0);
        let deepest = *parts.iter().max().unwrap();
        let mut source = String::from("record R0 {x i64}\n");
        for n in 1..=deepest {
            source.push_str(&format!("record R{n} {{a R{}, b R{}}}\n", n - 1, n - 1));
        }
        let mut fields = vec!["b Buffer<i64>".to_owned()];
        fields.extend(parts.iter().enumerate().map(|(i, n)| format!("c{i} R{n}")));
        fields.extend((0..remaining / 8).map(|i| format!("s{i} i64")));
        source.push_str(&format!(
            "record Own {{{}}}\nfn main() effects [allocation trap host-io] {{}}\n",
            fields.join(", ")
        ));
        source
    };
    let scratch = Scratch::new("physical");
    let build = |source: &str| {
        let input = scratch.write("main.kh", source);
        let output = scratch.path("out.ll");
        let _ = fs::remove_file(&output);
        let result = khan(&[
            &"build",
            &input,
            &"--language-profile",
            &DATA_TYPES,
            &"--emit",
            &"llvm",
            &"-o",
            &output,
        ]);
        (result.status.success(), stderr(&result), output.exists())
    };
    let (ok, err, published) = build(&sized(16 * 1024 * 1024));
    assert!(ok && published, "exactly 16 MiB is admitted: {err}");
    let (ok, err, published) = build(&sized(16 * 1024 * 1024 + 8));
    assert!(!ok, "16 MiB + 8 bytes must be rejected");
    assert!(
        err.contains("B001: native record physical expansion allowance exhausted"),
        "{err}"
    );
    assert!(!published, "rejected expansion published an artifact");
}

// ---------------------------------------------------------------------------
// partial-records.md corpus structure

/// partial-records.md: the immutable source corpus keeps its original pending
/// declarations; the native v2 corpus promotes only the twelve observed native
/// cells, preserving all fifteen sources, oracles, goldens and sixty cells; its
/// Wasm cells remain pending.
#[test]
fn native_v2_corpus_promotes_only_twelve_native_cells_of_the_immutable_source_corpus() {
    let root = Path::new(ROOT).join("conformance");
    let source_bytes = fs::read(root.join("partial-records-source-v1.json")).unwrap();
    let source: Value = serde_json::from_slice(&source_bytes).unwrap();
    let native: Value =
        serde_json::from_slice(&fs::read(root.join("partial-records-native-v2.json")).unwrap())
            .unwrap();

    // Immutable: the native corpus pins the exact digest of the untouched source corpus.
    assert_eq!(
        native["change_record"]["previous_corpus_sha256"],
        sha256_hex(&[&source_bytes]),
    );
    assert_eq!(
        native["change_record"]["previous_version"],
        source["corpus_version"]
    );

    let cells = |corpus: &Value| -> Vec<(String, String, String)> {
        corpus["cases"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|case| {
                case["environments"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(env, cell)| {
                        (
                            case["id"].as_str().unwrap().to_owned(),
                            env.clone(),
                            cell["support"].as_str().unwrap().to_owned(),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    };
    let before = cells(&source);
    let after = cells(&native);
    // All fifteen cases and sixty cells (four environments each) are preserved.
    assert_eq!(source["cases"].as_array().unwrap().len(), 15);
    assert_eq!(native["cases"].as_array().unwrap().len(), 15);
    assert_eq!(before.len(), 60);
    assert_eq!(after.len(), 60);
    let count = |cells: &[(String, String, String)], env: &str, support: &str| {
        cells
            .iter()
            .filter(|(_, e, s)| e == env && s == support)
            .count()
    };
    // Historical labels: native and Wasm are pending in the immutable corpus.
    assert_eq!(count(&before, "native", "pending"), 12);
    assert_eq!(count(&before, "wasm", "pending"), 12);
    assert_eq!(count(&before, "native", "required"), 0);
    // Promotion: exactly the twelve native cells become required; Wasm stays pending.
    assert_eq!(count(&after, "native", "required"), 12);
    assert_eq!(count(&after, "native", "pending"), 0);
    assert_eq!(count(&after, "wasm", "pending"), 12);
    assert_eq!(count(&after, "native", "not_applicable"), 3);
    let changed: Vec<_> = before
        .iter()
        .zip(&after)
        .filter(|(a, b)| a != b)
        .map(|(a, _)| (a.0.clone(), a.1.clone()))
        .collect();
    assert_eq!(changed.len(), 12);
    assert!(changed.iter().all(|(_, env)| env == "native"));
    let mut promoted: Vec<_> = native["change_record"]["promoted_cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            assert_eq!(p["environment"], "native");
            assert_eq!(p["previous_support"], "pending");
            assert_eq!(p["support"], "required");
            (
                p["case_id"].as_str().unwrap().to_owned(),
                "native".to_owned(),
            )
        })
        .collect();
    let mut changed_sorted = changed.clone();
    promoted.sort();
    changed_sorted.sort();
    assert_eq!(promoted, changed_sorted);

    // Sources, categories, profiles and oracles are byte-identical per case; in
    // the promoted cells only `support` and its reason differ.
    for (old, new) in source["cases"]
        .as_array()
        .unwrap()
        .iter()
        .zip(native["cases"].as_array().unwrap())
    {
        for field in ["id", "category", "language_profile", "source", "oracle"] {
            assert_eq!(old[field], new[field], "{} {field}", old["id"]);
        }
        for (env, old_cell) in old["environments"].as_object().unwrap() {
            let new_cell = &new["environments"][env];
            for (key, value) in old_cell.as_object().unwrap() {
                if env == "native" && (key == "support" || key == "reason") {
                    continue;
                }
                assert_eq!(*value, new_cell[key], "{} {env} {key}", old["id"]);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Node-driven Wasm host rules

/// Runs `node --test` for named tests of one web test file and requires each
/// named test to appear as passed and no failure anywhere.
fn node_tests(file: &str, names: &[&str]) {
    let mut command = Command::new("node");
    command
        .current_dir(ROOT)
        .env("KHAN_WASM_TEST_CLI", KHAN)
        .args(["--test", "--test-reporter=tap", "--test-timeout=600000"]);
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
    command
        .arg(format!("--test-name-pattern={pattern}"))
        .arg(file);
    let output = command
        .output()
        .expect("node (v24) must be on PATH to run the Wasm host tests");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{file}: {text}\n{}",
        stderr(&output)
    );
    assert!(
        !text.contains("\nnot ok") && !text.starts_with("not ok"),
        "{text}"
    );
    assert!(text.contains("# fail 0"), "{text}");
    for name in names {
        assert!(
            text.lines().any(|line| {
                let line = line.trim_start();
                line.starts_with("ok ") && line.contains(&format!("- {name}"))
            }),
            "node test `{name}` did not pass in {file}:\n{text}"
        );
    }
}

/// partial-records.md: forced termination of synchronously looping Wasm verifies
/// isolate and scheduler removal (the job reports `terminated`, no active or
/// queued work remains) while the final cleanup callback stays unobservable.
#[test]
fn forced_worker_termination_removes_isolate_and_scheduler_state() {
    node_tests(
        "web/test/partial-wasm.test.mjs",
        &[
            "real partial-root infinite Worker cancels, terminates, expires and rejects output callbacks with started controls",
        ],
    );
}

/// partial-records.md: partial roots and legacy leaves keep their token
/// encodings; a shared issuer permanently reserves the physical upper-half
/// partner namespaces of partial roots, including retired roots; failed
/// issuance changes neither the counter nor its reservation frontier.
#[test]
fn shared_issuer_reserves_partial_partner_namespaces_and_failed_issuance_changes_nothing() {
    node_tests(
        "web/test/partial-owner-namespace.test.mjs",
        &[
            "physical partner reservation fixes original actual-factory namespace collision in both directions",
            "physical reservations survive root retirement and complete instance disposal",
            "interleaved lower profiles reserve a bounded conservative frontier while upper legacy limit stays intact",
            "last partial physical reservation and rejected factories leave namespace counters unchanged",
        ],
    );
}

/// returned-loans.md: `khan_returned_handoff_v2` counts path length in steps;
/// each record-field step is two i64 cells `[0, ordinal]`; tag 1 reserves shared
/// payload and every nonzero tag rejects before any owner/control mutation; the
/// whole bounded transaction is validated first and charged per wire cell.
#[test]
fn returned_handoff_v2_wire_cells_reject_nonzero_tags_atomically_and_charge_every_cell() {
    node_tests(
        "web/test/returned-buffer-runtime.test.mjs",
        &[
            "tagged field handoff rejects malformed steps atomically and preserves original controls and storage",
            "handoff charges actual wire traversal and rejects work exhaustion before mutation",
        ],
    );
}

fn emit_returned_llvm(source: &str) -> String {
    let checked = compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::ReturnedLoansExperiment0,
    )
    .unwrap();
    let kir = khan::kir::lower(&checked).unwrap();
    khan::native::emit_verified_llvm(&kir, Some("main")).unwrap()
}

/// returned-loans.md: handoff path length counts steps, not wire cells, and
/// size/work calculations charge both cells per step. The compiler reserves
/// `inputs + 2 + sum(2 * steps + 4)` cells for a function's handoff scratch.
#[test]
fn returned_handoff_scratch_charges_two_cells_per_record_field_step() {
    // Two results, one field step each: 1 input + 2 + 2 * (2*1 + 4) = 15 cells.
    let two_fields = emit_returned_llvm(include_str!("../examples/returned-loan-fields.kh"));
    assert!(two_fields.contains("%returned_scratch = alloca [15 x i64], align 8"));
    assert!(
        two_fields.contains("call void @khan_returned_handoff_v2(ptr %returned_scratch, i64 15)")
    );

    let source = |result: &str, body: &str| {
        format!(
            "record Boxed {{payload Buffer<i64>}} record Outer {{boxed Boxed}}\n\
             fn f(in o Outer) -> {result} effects [] {{ {body} }}\n\
             fn main() effects [] {{}}\n"
        )
    };
    // Whole input (zero steps): 1 + 2 + (0 + 4) = 7 cells.
    let whole = emit_returned_llvm(&source("in o Outer", "o"));
    assert!(whole.contains("alloca [7 x i64]"), "{whole}");
    // One step: 1 + 2 + (2 + 4) = 9 cells.
    let one = emit_returned_llvm(&source("in o.boxed Boxed", "o field.borrow Outer boxed in"));
    assert!(one.contains("alloca [9 x i64]"), "{one}");
    // Two steps: 1 + 2 + (4 + 4) = 11 cells (4 for the steps, not 2).
    let two = emit_returned_llvm(&source(
        "in o.boxed.payload Buffer<i64>",
        "o field.borrow Outer boxed in field.borrow Boxed payload in",
    ));
    assert!(two.contains("alloca [11 x i64]"), "{two}");
}

/// resources.md: the Wasm wrapper clears its private payload table when a trap
/// poisons the instance; host quotas count live logical data (freed buffers do
/// not accumulate); source failures do not promise rollback of prior output.
#[test]
fn resource_wasm_trap_clears_the_payload_table_and_quotas_count_live_data_only() {
    let scratch = Scratch::new("wasm-table");
    let source = "fn length(in b Buffer<i64>)->i64{b buffer.len} \
        fn churn(){100 while{dup 0 >}{1 buffer.new length drop 1 -} drop} \
        fn two(){1 buffer.new let a 1 buffer.new let b a drop b drop} \
        fn trap_with_live(){7 println 1 buffer.new let b b -1 buffer.get println} \
        fn ownership()->i64{1 buffer.new let b b 0 42 buffer.set b 0 buffer.get}";
    let input = scratch.write("table.kh", source);
    let wasm = scratch.path("table.wasm");
    let built = khan(&[&"build", &input, &"--target", &"wasm32-web", &"-o", &wasm]);
    assert!(built.status.success(), "{}", stderr(&built));
    let runtime = Path::new(ROOT).join("web/wasm-runtime.mjs");
    let script = scratch.write(
        "table.mjs",
        &format!(
            r#"import {{instantiatePackage}} from 'file://{runtime}';
import fs from 'node:fs';
const manifest = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const bytes = new Uint8Array(fs.readFileSync(process.argv[3]));
const result = {{}};
const open = async (patch) => {{
  let output = '';
  const runtime = await instantiatePackage({{...manifest, ...patch}}, bytes, {{output: t => output += t}});
  return {{runtime, text: () => output}};
}};
const attempt = (runtime, name) => {{ try {{ runtime.call(name); return 'ok'; }} catch (e) {{ return e.code ?? String(e.message); }} }};
{{
  const {{runtime, text}} = await open({{}});
  result.trap = attempt(runtime, 'trap_with_live');
  result.output = text();
  const snap = runtime.snapshot();
  result.state = snap.state; result.bytes = snap.resource_bytes; result.handles = snap.resource_handles;
  result.after = attempt(runtime, 'ownership');
  runtime.dispose();
}}
{{
  // One live 8-byte buffer at a time never exceeds an 8-byte / 1-handle quota,
  // even though 100 buffers pass through; two live buffers do.
  const {{runtime}} = await open({{max_resource_bytes: 8, max_resource_handles: 1}});
  result.churn = attempt(runtime, 'churn');
  result.two = attempt(runtime, 'two');
  runtime.dispose();
}}
console.log(JSON.stringify(result));
"#,
            runtime = runtime.display()
        ),
    );
    let output = Command::new("node")
        .arg(&script)
        .arg(scratch.path("table.web.json"))
        .arg(&wasm)
        .output()
        .expect("node (v24) must be on PATH");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        stderr(&output)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["trap"], "R005");
    // Output printed before the trap is retained: no transactional rollback.
    assert_eq!(result["output"], "7\n");
    assert_eq!(result["state"], "poisoned");
    assert_eq!(result["bytes"], 0);
    assert_eq!(result["handles"], 0);
    assert!(
        result["after"].as_str().unwrap().contains("poisoned"),
        "{result}"
    );
    assert_eq!(result["churn"], "ok");
    assert_eq!(result["two"], "R105");
}

// ---------------------------------------------------------------------------
// Returned-loan tagged-path migration source (returned-loans.md)

/// An independent source with an ordinary field named `payload`, nested
/// projections, exclusive-to-shared weakening and two input origins.
const TAGGED_PATH_SOURCE: &str = r#"
record Boxed { payload Buffer<i64> }
record Outer { boxed Boxed, spare Buffer<i64> }
fn both(inout o Outer, in b Boxed) -> (in o.boxed.payload Buffer<i64>, in b.payload Buffer<i64>) effects [] {
    o field.borrow Outer boxed inout field.borrow Boxed payload in
    b field.borrow Boxed payload in
}
fn main() effects [allocation trap host-io] {
    1 buffer.new record.new Boxed 2 buffer.new record.new Outer let o
    1 buffer.new record.new Boxed let b
    o field.with Outer boxed inout { field.with Boxed payload inout { 0 31 buffer.set } }
    b field.with Boxed payload inout { 0 37 buffer.set }
    o b both let second let first
    first 0 buffer.get println
    second 0 buffer.get println
    first drop second drop
    o field.with Outer spare in { 0 buffer.get println }
    b field.with Boxed payload in { 0 buffer.get 16 + println }
}
"#;
const TAGGED_PATH_OUTPUT: &str = "31\n37\n0\n53\n";

static RUNTIME_LIBRARY: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let work = Scratch::new("runtime");
    let library = work.path("runtime.a");
    let built = Command::new("rustc")
        .arg(Path::new(ROOT).join("runtime/native.rs"))
        .args([
            "--crate-type=staticlib",
            "--edition=2024",
            "-C",
            "panic=abort",
            "-O",
            "-o",
        ])
        .arg(&library)
        .output()
        .expect("rustc builds the native runtime");
    assert!(built.status.success(), "{}", stderr(&built));
    fs::read(library).unwrap()
});

const OBSERVER: &str = r#"#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
extern uint64_t khan_runtime_live_buffer_bytes(void);
extern uint64_t khan_runtime_live_buffer_handles(void);
extern uint64_t khan_runtime_live_partial_roots(void);
extern uint64_t khan_runtime_live_returned_views(void);
extern uint64_t khan_runtime_live_returned_record_bytes(void);
static void observe(void) {
    if (khan_runtime_live_buffer_bytes() || khan_runtime_live_buffer_handles() || khan_runtime_live_partial_roots() || khan_runtime_live_returned_views() || khan_runtime_live_returned_record_bytes()) _Exit(90);
    fputs("returned-resources-zero\n", stderr);
}
__attribute__((constructor)) static void start(void) { if (atexit(observe)) _Exit(91); }
"#;

fn run_linked(scratch: &Scratch, llvm: &str) -> Output {
    let input = scratch.write("input.ll", llvm);
    let observer = scratch.write("observe.c", OBSERVER);
    let runtime = scratch.path("runtime.a");
    fs::write(&runtime, &*RUNTIME_LIBRARY).unwrap();
    let exe = scratch.path("program");
    let linked = Command::new("clang")
        .args(["-O2", "-Werror", "-Wno-override-module"])
        .arg(&input)
        .arg(&observer)
        .arg(&runtime)
        .args(["-ldl", "-lpthread", "-lm", "-o"])
        .arg(&exe)
        .output()
        .expect("clang links the returned-loan program");
    assert!(linked.status.success(), "{}", stderr(&linked));
    Command::new(exe).output().unwrap()
}

/// returned-loans.md: the tagged-path migration source prints `31\n37\n0\n53\n`
/// on the reference evaluator, actual native LLVM, pinned text-MLIR and the
/// production Wasm host; native and Wasm consumers observe zero retained
/// controls and storage.
#[test]
fn tagged_path_migration_source_prints_31_37_0_53_on_every_backend() {
    let checked = compile_with_profile(
        TAGGED_PATH_SOURCE,
        &Limits::default(),
        LanguageProfile::ReturnedLoansExperiment0,
    )
    .unwrap();
    let reference = execute(&checked, "main", vec![], &RunLimits::default()).unwrap();
    assert_eq!(reference.output, TAGGED_PATH_OUTPUT);

    let kir = khan::kir::lower(&checked).unwrap();
    let native_llvm = khan::native::emit_verified_llvm(&kir, Some("main")).unwrap();
    let driver = khan::mlir::Driver::local();
    let mlir = khan::mlir::emit_returned_with_driver(&kir, Some("main"), &driver).unwrap();
    let mlir_llvm = driver.validate_and_translate(&mlir).unwrap();
    for (name, llvm) in [("native LLVM", native_llvm), ("text MLIR", mlir_llvm)] {
        let scratch = Scratch::new("tagged-native");
        let result = run_linked(&scratch, &llvm);
        assert!(result.status.success(), "{name}: {result:?}");
        assert_eq!(
            String::from_utf8_lossy(&result.stdout),
            TAGGED_PATH_OUTPUT,
            "{name}"
        );
        assert!(
            stderr(&result).contains("returned-resources-zero"),
            "{name}: {result:?}"
        );
    }

    // Production Wasm host through the returned-loan scalar consumer.
    let scratch = Scratch::new("tagged-wasm");
    let input = scratch.write("tagged.kh", TAGGED_PATH_SOURCE);
    let wasm = scratch.path("tagged.wasm");
    let built = khan(&[
        &"build",
        &input,
        &"--language-profile",
        &RETURNED,
        &"--target",
        &"wasm32-web",
        &"-o",
        &wasm,
    ]);
    assert!(built.status.success(), "{}", stderr(&built));
    let consumer = Command::new("node")
        .arg(Path::new(ROOT).join("web/returned-consumer.mjs"))
        .arg(scratch.path("tagged.web.json"))
        .arg(&wasm)
        .output()
        .expect("node (v24) must be on PATH");
    assert!(consumer.status.success(), "{}", stderr(&consumer));
    assert_eq!(
        String::from_utf8_lossy(&consumer.stdout),
        TAGGED_PATH_OUTPUT
    );
}

// ---------------------------------------------------------------------------
// Shared-affine verifier boundary (returned-loans.md, shared-ownership.md 1.6)

mod shared_affine {
    use khan::ast::{
        InterfaceSort, LoanPathStep, ParameterMode, ResultLoan, SignatureOrigin, Type,
    };
    use khan::check::LanguageProfile;
    use khan::kir::{
        self, BasicBlock, BlockId, Function, Instruction, InstructionKind, Program,
        SourceInterface, Terminator, Value, ValueId,
    };
    use khan::ownership::{LoanKind, Region};
    use khan::shared_source_types::{self, SourceTypeLimits, SourceTypes};
    use khan::type_context::SharedHandleFamily;

    fn source(roots: &[&str]) -> SourceTypes {
        shared_source_types::compile("", roots, &SourceTypeLimits::default()).unwrap()
    }
    fn ty(source: &SourceTypes, root: usize) -> Type {
        source
            .context()
            .ground_type_of(&source.roots()[root])
            .unwrap()
    }
    fn value(id: usize, ty: impl Into<InterfaceSort>) -> Value {
        Value {
            id: ValueId(id),
            ty: ty.into(),
        }
    }
    fn instruction(kind: InstructionKind) -> Instruction {
        Instruction {
            kind,
            span: Default::default(),
        }
    }
    fn interface() -> SourceInterface {
        SourceInterface {
            signature_origin: SignatureOrigin::Explicit,
            declared_effects: None,
            export_allowed: false,
        }
    }
    fn program(
        source: &SourceTypes,
        parameters: Vec<Value>,
        modes: Vec<ParameterMode>,
        outputs: Vec<InterfaceSort>,
        instructions: Vec<Instruction>,
        returned: Vec<Value>,
    ) -> Program {
        Program {
            controls: vec![],
            types: source.context().raw_table(),
            profile: LanguageProfile::ReturnedLoansExperiment0,
            source_interfaces: [("f".into(), interface())].into(),
            functions: vec![Function {
                name: "f".into(),
                inputs: parameters.iter().map(|v| v.ty).collect(),
                input_modes: modes,
                result_loans: vec![None; outputs.len()],
                outputs,
                entry: BlockId(0),
                source_names: Default::default(),
                blocks: vec![BasicBlock {
                    id: BlockId(0),
                    parameters,
                    instructions,
                    terminator: Terminator::Return(returned),
                }],
            }],
        }
    }
    fn verify(
        source: &SourceTypes,
        program: Program,
    ) -> Result<kir::SharedAffineProgram, khan::Diagnostic> {
        kir::verify_shared_affine(source, source.roots(), program, &Default::default())
    }
    fn payload_borrow(input: Value, output: Value) -> Instruction {
        instruction(InstructionKind::SharedPayloadBorrow { input, output })
    }
    fn end_view(input: Value) -> Instruction {
        instruction(InstructionKind::ViewEnd {
            input,
            conditional: false,
        })
    }

    /// returned-loans.md: the non-executable shared-affine verifier checks
    /// immutable strong payload result paths; sealed typed projections preserve
    /// the exact original input ordinal, payload chain and caller region; source
    /// exits use canonical `source_returned_borrows` facts rather than duplicating
    /// generic `returned_borrows`; the generic verifier stays closed to the same
    /// program, and readonly forwarding of the actual payload view refuses
    /// mutable and consuming arguments.
    #[test]
    fn payload_result_paths_and_readonly_forwarding_use_canonical_source_facts() {
        let family = SharedHandleFamily::AtomicStrong;
        let source = source(&["AtomicShared[Text]", "Text"]);
        let owner = value(0, ty(&source, 0));
        let payload = value(1, ty(&source, 1));

        // Returned payload view.
        let mut returned = program(
            &source,
            vec![owner],
            vec![ParameterMode::In],
            vec![payload.ty],
            vec![payload_borrow(owner, payload)],
            vec![payload],
        );
        let path = vec![LoanPathStep::SharedPayload { family }];
        returned.functions[0].result_loans = vec![Some(ResultLoan {
            input: 0,
            path: path.clone(),
            mode: ParameterMode::In,
        })];
        let proof = verify(&source, returned.clone()).unwrap();
        let exits = proof.ownership("f").unwrap().exit_summaries();
        assert!(!exits.is_empty());
        for exit in exits {
            // Canonical source facts, not a duplicated generic summary.
            assert!(exit.returned_borrows.is_empty());
            assert_eq!(exit.source_returned_borrows.len(), 1);
            let relation = &exit.source_returned_borrows[0];
            assert_eq!(relation.input_ordinal(), 0);
            assert_eq!(relation.owner_input_ordinal(), 0);
            assert_eq!(relation.path(), path.as_slice());
            assert_eq!(relation.kind(), LoanKind::Shared);
            assert_eq!(relation.region(), Region(0));
            let chain: Vec<_> = relation
                .payload_chain()
                .map(|(handle, _, _)| handle.shared_handle().unwrap().0)
                .collect();
            assert_eq!(chain, [family]);
            assert_eq!(exit.retained_allocations, 0);
            assert_eq!(exit.returned_allocations, 0);
            assert_eq!(exit.pending_jobs, 0);
        }
        // Boundary: only constructed authenticated typed KIR; the generic verifiers refuse it.
        let raw = proof.ownership("f").unwrap().program();
        assert!(
            raw.blocks
                .iter()
                .flat_map(|b| &b.operations)
                .any(|op| matches!(op, khan::ownership::Op::ReturnSourceBorrowedResults { .. }))
        );
        assert!(khan::ownership::verify(raw, &Default::default()).is_err());
        assert!(kir::verify(returned.clone(), &Default::default()).is_err());
        // Forged relationships are rejected: wrong input ordinal, wrong payload family.
        let mut wrong_input = returned.clone();
        wrong_input.functions[0].result_loans[0]
            .as_mut()
            .unwrap()
            .input = 1;
        assert!(verify(&source, wrong_input).is_err());
        let mut wrong_family = returned.clone();
        wrong_family.functions[0].result_loans[0]
            .as_mut()
            .unwrap()
            .path = vec![LoanPathStep::SharedPayload {
            family: SharedHandleFamily::LocalStrong,
        }];
        assert!(verify(&source, wrong_family).is_err());
        let mut exclusive = returned;
        exclusive.functions[0].result_loans[0]
            .as_mut()
            .unwrap()
            .mode = ParameterMode::InOut;
        assert!(verify(&source, exclusive).is_err());

        // Readonly forwarding of an actual payload view to a source-bound callee.
        let reborrow = value(2, payload.ty);
        let mut forwarding = program(
            &source,
            vec![owner],
            vec![ParameterMode::In],
            vec![],
            vec![
                payload_borrow(owner, payload),
                instruction(InstructionKind::ViewBorrow {
                    input: payload,
                    output: reborrow,
                    path: vec![],
                    mode: ParameterMode::In,
                }),
                instruction(InstructionKind::Call {
                    callee: "inspect".into(),
                    arguments: vec![reborrow],
                    outputs: vec![],
                }),
                end_view(reborrow),
                end_view(payload),
            ],
            vec![],
        );
        let input = value(0, payload.ty);
        let mut callee = program(
            &source,
            vec![input],
            vec![ParameterMode::In],
            vec![],
            vec![instruction(InstructionKind::OctetOperation {
                operation: khan::octets::Operation::TextLen,
                input,
                indices: vec![],
                output: Some(value(1, Type::I64)),
            })],
            vec![],
        )
        .functions
        .remove(0);
        callee.name = "inspect".into();
        forwarding
            .source_interfaces
            .insert("inspect".into(), interface());
        forwarding.functions.push(callee);
        let proof = verify(&source, forwarding.clone()).unwrap();
        for exit in proof.ownership("f").unwrap().exit_summaries() {
            assert_eq!(
                (
                    exit.retained_allocations,
                    exit.returned_allocations,
                    exit.pending_jobs
                ),
                (0, 0, 0)
            );
        }
        assert!(kir::verify(forwarding.clone(), &Default::default()).is_err());
        for mode in [ParameterMode::InOut, ParameterMode::Take] {
            let mut mutable = forwarding.clone();
            mutable.functions[1].input_modes[0] = mode;
            assert!(verify(&source, mutable).is_err(), "{mode:?}");
        }
    }
}
