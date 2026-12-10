use khan::{Limits, check::LanguageProfile};

fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
}

fn assert_loan_conflict(source: &str) {
    let diagnostic = compile(source).unwrap_err();
    assert!(
        diagnostic.code == "O101"
            || (diagnostic.code == "E0300" && diagnostic.message.starts_with("O101")),
        "expected an ownership conflict after type checking, got {diagnostic}"
    );
}

const DECLARATION: &str = "record Pair { left Buffer<i64>, right Buffer<i64>, marker i64 }";

#[test]
fn actual_sibling_copy_read_and_exclusive_projection_execute() {
    let source = format!(
        "{DECLARATION} fn main() effects [allocation trap host-io] {{
        1 buffer.new 2 buffer.new 99 record.new Pair let p
        p field.with Pair left inout {{
            p field.get Pair marker println
            p field.with Pair right inout {{ buffer.len println }}
            0 7 buffer.set
        }}
        p field.with Pair left in {{ 0 buffer.get println }}
    }}"
    );
    let checked = compile(&source).unwrap();
    let run = khan::eval::execute(&checked, "main", vec![], &Default::default()).unwrap();
    assert_eq!(run.output, "99\n2\n7\n");
}

#[test]
fn omitted_disjoint_projection_and_copy_read_use_same_rules() {
    compile(&format!(
        "{DECLARATION} fn main() effects [allocation trap] {{
        1 buffer.new 2 buffer.new 99 record.new Pair let p trap
        p field.with Pair left inout {{
            p field.get Pair marker drop
            p field.with Pair right inout {{ buffer.len drop }}
            0 7 buffer.set
        }}
    }}"
    ))
    .unwrap();
}

#[test]
fn unused_generic_disjoint_projection_checks_universally() {
    compile(
        "record Pair generic [T] where [T Copy] {left Buffer<i64>,right Buffer<i64>,marker T}
        word check generic [T] where [T Copy] [Pair[T] --] effects [trap] {
            let p p field.with Pair[T] left inout {
                p field.get Pair[T] marker drop
                p field.with Pair[T] right inout {buffer.len drop}
                0 7 buffer.set
            }
        }
        fn main() effects [] {}",
    )
    .unwrap();
    assert_loan_conflict(
        "record Pair generic [T] where [T Copy] {left Buffer<i64>,right Buffer<i64>,marker T}
        word bad generic [T] where [T Copy] [Pair[T] --] effects [] {
            let p p field.with Pair[T] left inout {
                p field.with Pair[T] left inout {buffer.len drop}
                buffer.len drop
            }
        }
        fn main() effects [] {}",
    );
}

#[test]
fn same_field_exclusive_projection_rejects() {
    for prefix in ["", "trap"] {
        assert_loan_conflict(&format!(
            "{DECLARATION} fn main() effects [allocation trap] {{
        1 buffer.new 2 buffer.new 99 record.new Pair let p {prefix}
        p field.with Pair left inout {{
            p field.with Pair left inout {{ buffer.len drop }}
            buffer.len drop
        }}
    }}"
        ));
    }
}

#[test]
fn whole_consumption_with_live_field_loan_rejects() {
    for prefix in ["", "trap"] {
        assert_loan_conflict(&format!(
            "{DECLARATION} fn main() effects [allocation trap] {{
            1 buffer.new 2 buffer.new 99 record.new Pair let p {prefix}
            p field.with Pair left inout {{p drop buffer.len drop}}
        }}"
        ));
    }
}

#[test]
fn borrowed_helper_uses_two_siblings_and_restores_parent_permissions() {
    let checked = compile(&format!(
        "{DECLARATION}
        fn copy_first(inout x Buffer<i64>, in y Buffer<i64>) effects [trap] {{
            x 0 y 0 buffer.get buffer.set
        }}
        fn main() effects [allocation trap host-io] {{
            1 buffer.new 2 buffer.new 99 record.new Pair let p
            p field.with Pair right inout {{0 23 buffer.set}}
            p field.with Pair left inout {{
                p field.with Pair right in {{copy_first}}
            }}
            p field.with Pair left in {{0 buffer.get}} println
            p field.with Pair right inout {{0 24 buffer.set}}
            p field.with Pair right in {{0 buffer.get}} println
        }}"
    ))
    .unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "23\n24\n"
    );
}

#[test]
fn shared_sibling_and_overlapping_shared_loans_allow_reads() {
    let checked = compile(&format!(
        "{DECLARATION}
        fn main() effects [allocation trap host-io] {{
            1 buffer.new 2 buffer.new 99 record.new Pair let p
            p field.with Pair left in {{
                p field.with Pair left in {{buffer.len}} println
                p field.with Pair right in {{buffer.len}} println
                buffer.len println
            }}
        }}"
    ))
    .unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "1\n2\n1\n"
    );
}
