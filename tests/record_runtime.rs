use khan::{
    Limits,
    check::LanguageProfile,
    eval::{RunLimits, Value, execute},
};

fn checked(source: &str) -> khan::CheckedProgram {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap()
}

#[test]
fn records_construct_project_and_cross_calls() {
    let program = checked(
        "record Point { x i64, y i64 } fn get(p Point) -> i64 effects [] { p field.get Point y } fn main() -> i64 effects [] { 1 2 record.new Point get }",
    );
    let result = execute(&program, "main", vec![], &RunLimits::default()).unwrap();
    assert_eq!(result.values, vec![Value::I64(2)]);
}

#[test]
fn nested_records_and_empty_nominals_retain_their_context() {
    let program = checked(
        "record Empty {} record Point { x i64, y i64 } record Box { empty Empty, point Point } fn main() -> Box effects [] { record.new Empty 4 9 record.new Point record.new Box } fn get(b Box) -> i64 effects [] { b field.get Box point field.get Point y }",
    );
    let record = execute(&program, "main", vec![], &RunLimits::default())
        .unwrap()
        .values;
    assert_eq!(
        execute(&program, "get", record.clone(), &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(9)]
    );
    let other = checked(
        "record Empty {} record Point { x i64, y i64 } record Box { empty Empty, point Point } fn get(b Box) -> i64 effects [] { b field.get Box point field.get Point y }",
    );
    assert_eq!(
        execute(&other, "get", record, &RunLimits::default())
            .unwrap_err()
            .code,
        "R010"
    );
}

#[test]
fn record_allocations_charge_heap_before_materializing_fields() {
    let program = checked(
        "record Pair { x i64, y i64 } fn main() -> Pair effects [] { 1 2 record.new Pair }",
    );
    let limits = RunLimits {
        max_heap_bytes: 1,
        ..RunLimits::default()
    };
    assert_eq!(
        execute(&program, "main", vec![], &limits).unwrap_err().code,
        "R105"
    );
}

#[test]
fn record_fields_cannot_be_printed_or_compared_as_scalars() {
    for body in ["1 record.new R println", "1 record.new R dup == drop"] {
        let source = format!("record R {{ x i64 }} fn main() effects [host-io] {{ {body} }}");
        assert!(
            khan::compile_with_profile(
                &source,
                &Limits::default(),
                LanguageProfile::DataTypesExperiment0
            )
            .is_err()
        );
    }
}

#[test]
fn immutable_record_copies_share_storage_and_released_storage_is_reusable() {
    let value = checked("record R { x i64 } fn main() -> R effects [] { 1 record.new R }");
    let budget = (1..2048)
        .find(|bytes| {
            execute(
                &value,
                "main",
                vec![],
                &RunLimits {
                    max_heap_bytes: *bytes,
                    ..RunLimits::default()
                },
            )
            .is_ok()
        })
        .unwrap();
    let copies =
        checked("record R { x i64 } fn main() -> (R, R) effects [] { 1 record.new R dup }");
    let result = execute(
        &copies,
        "main",
        vec![],
        &RunLimits {
            max_heap_bytes: budget,
            ..RunLimits::default()
        },
    )
    .unwrap();
    assert_eq!(result.values[0], result.values[1]);
    let looped = checked(
        "record R { x i64 } fn main() -> i64 effects [nontermination-possible] { 0 while { dup 100 < } { 1 + dup record.new R drop } }",
    );
    assert_eq!(
        execute(
            &looped,
            "main",
            vec![],
            &RunLimits {
                max_heap_bytes: budget,
                ..RunLimits::default()
            }
        )
        .unwrap()
        .values,
        vec![Value::I64(100)]
    );
    let combined = checked(
        "record R { x i64 } fn main() -> i64 effects [allocation trap] { 1 record.new R let r 1 buffer.new buffer.len r field.get R x + }",
    );
    assert_eq!(
        execute(
            &combined,
            "main",
            vec![],
            &RunLimits {
                max_heap_bytes: budget,
                ..RunLimits::default()
            }
        )
        .unwrap_err()
        .code,
        "R105"
    );
}

#[test]
fn host_record_import_charges_nested_ancestors_before_copying_children() {
    let program = checked(
        "record Leaf { x i64 } record Outer { child Leaf } fn make() -> Outer effects [] { 7 record.new Leaf record.new Outer } fn get(r Outer) -> i64 effects [] { r field.get Outer child field.get Leaf x }",
    );
    let values = execute(&program, "make", vec![], &RunLimits::default())
        .unwrap()
        .values;
    let budget = (1..2048)
        .find(|bytes| {
            execute(
                &program,
                "get",
                values.clone(),
                &RunLimits {
                    max_heap_bytes: *bytes,
                    ..RunLimits::default()
                },
            )
            .is_ok()
        })
        .unwrap();
    let limits = RunLimits {
        max_heap_bytes: budget - 1,
        ..RunLimits::default()
    };
    assert_eq!(
        execute(&program, "get", values.clone(), &limits)
            .unwrap_err()
            .code,
        "R105"
    );
    assert_eq!(
        execute(&program, "get", values, &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(7)]
    );
}

#[test]
fn returned_empty_records_keep_descriptor_lifetime_and_nominal_identity() {
    let values = {
        let program = checked(
            "record A {} record B {} fn main() -> (A, B) effects [] { record.new A record.new B }",
        );
        execute(&program, "main", vec![], &RunLimits::default())
            .unwrap()
            .values
    };
    let (Value::Record(a), Value::Record(b)) = (&values[0], &values[1]) else {
        panic!("expected immutable records");
    };
    assert!(a.fields().is_empty());
    assert!(b.fields().is_empty());
    assert_ne!(a.type_id(), b.type_id());
    assert_ne!(values[0], values[1]);
    assert_ne!(
        a.type_context().canonical_hash(a.type_id()).unwrap(),
        b.type_context().canonical_hash(b.type_id()).unwrap()
    );
    assert_eq!(values[0].to_string(), "A[0 fields]");
    assert_eq!(values[1].to_string(), "B[0 fields]");
}

fn shared_record_source(depth: usize) -> String {
    let mut source = "record R0 { x f64 }".to_owned();
    for index in 1..=depth {
        source.push_str(&format!(
            " record R{index} {{ a R{}, b R{} }}",
            index - 1,
            index - 1
        ));
    }
    source.push_str(&format!(
        " fn make(x f64) -> R{depth} effects [] {{ x record.new R0"
    ));
    for index in 1..=depth {
        source.push_str(&format!(" dup record.new R{index}"));
    }
    source.push_str(" }");
    source
}

#[test]
fn record_debug_does_not_expand_shared_fields_or_the_complete_context() {
    use std::fmt::Write;
    struct BoundedSink {
        bytes: usize,
    }
    impl std::fmt::Write for BoundedSink {
        fn write_str(&mut self, value: &str) -> std::fmt::Result {
            if value.len() > 1_048_576usize.saturating_sub(self.bytes) {
                return Err(std::fmt::Error);
            }
            self.bytes += value.len();
            Ok(())
        }
    }
    let program = checked(&shared_record_source(8));
    let values = execute(
        &program,
        "make",
        vec![Value::F64(1.0)],
        &RunLimits::default(),
    )
    .unwrap()
    .values;
    let mut sink = BoundedSink { bytes: 0 };
    write!(&mut sink, "{values:#?}").expect("debug must remain bounded for shared record values");
    assert!(
        sink.bytes < 1024,
        "debug expanded {} bytes for nine storage nodes",
        sink.bytes
    );
}

#[test]
#[ignore = "private helper invoked by the guarded shared-DAG equality test"]
fn record_equality_deep_dag_probe_child() {
    if std::env::var_os("KHAN_RECORD_EQ_DEEP_PROBE").is_none() {
        return;
    }
    let program = checked(&shared_record_source(64));
    let make = |value| {
        execute(
            &program,
            "make",
            vec![Value::F64(value)],
            &RunLimits::default(),
        )
        .unwrap()
        .values
    };
    let one = make(1.0);
    assert_eq!(one, one.clone());
    assert_eq!(one, make(1.0));
    assert_ne!(one, make(2.0));
    let nan = make(f64::NAN);
    assert_ne!(nan, nan.clone());
    assert_eq!(make(-0.0), make(0.0));
    let other = checked(&shared_record_source(64));
    let foreign = execute(&other, "make", vec![Value::F64(1.0)], &RunLimits::default())
        .unwrap()
        .values;
    assert_ne!(one, foreign);
}

#[test]
fn record_equality_completes_for_linear_storage_with_a_huge_shared_expansion() {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "record_equality_deep_dag_probe_child",
            "--ignored",
            "--nocapture",
        ])
        .env("KHAN_RECORD_EQ_DEEP_PROBE", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(
                status.success(),
                "shared record equality child failed: {status}"
            );
            break;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("shared record equality did not terminate within the process guard");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
