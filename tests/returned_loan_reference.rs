use khan::{
    Limits,
    check::LanguageProfile,
    eval::{self, ResourceTrace, RunLimits},
};

fn compile(source: &str) -> khan::CheckedProgram {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::ReturnedLoansExperiment0,
    )
    .unwrap()
}

fn run(source: &str, expected: &str, releases: &[usize]) {
    let program = compile(source);
    let mut trace = ResourceTrace::new(32).unwrap();
    let result = eval::execute_with_resource_trace(
        &program,
        "main",
        vec![],
        &RunLimits::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(result.output, expected);
    assert!(result.values.is_empty());
    assert_eq!(trace.releases(), releases);
    assert!(!trace.truncated());
}

#[test]
fn root_view_reads_then_ends_without_dropping_owner() {
    run(
        r#"
        fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b }
        fn main() effects [allocation trap host-io] {
            1 buffer.new let b
            b 0 7 buffer.set
            b view let v
            v 0 buffer.get println
            v drop
            b 0 9 buffer.set
            b 0 buffer.get println
        }
    "#,
        "7\n9\n",
        &[8],
    );
}

#[test]
fn exclusive_result_mutates_actual_owner_and_named_reads_do_not_clone_control() {
    run(
        r#"
        fn edit(inout b Buffer<i64>) -> inout b Buffer<i64> effects [] { b }
        fn main() effects [allocation trap host-io] {
            1 buffer.new let b
            b edit let v
            v 0 7 buffer.set
            v 0 buffer.get println
            v 0 9 buffer.set
            v 0 buffer.get println
            v drop
            b 0 buffer.get println
        }
    "#,
        "7\n9\n9\n",
        &[8],
    );
}

#[test]
fn shared_child_suspends_exclusive_parent_until_child_ends() {
    run(
        r#"
        fn edit(inout b Buffer<i64>) -> inout b Buffer<i64> effects [] { b }
        fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b }
        fn main() effects [allocation trap host-io] {
            1 buffer.new let b
            b edit let parent
            parent 0 7 buffer.set
            parent view let child
            child 0 buffer.get println
            parent 0 buffer.get println
            child drop
            parent 0 9 buffer.set
            parent drop
            b 0 buffer.get println
        }
    "#,
        "7\n7\n9\n",
        &[8],
    );
}

#[test]
fn nested_field_handoff_releases_whole_root_call_lock() {
    run(
        r#"
        record Pair { left Buffer<i64>, right Buffer<i64> }
        record Outer { pair Pair, marker i64 }
        fn left(inout o Outer) -> inout o.pair.left Buffer<i64> effects [] {
            o field.borrow Outer pair inout field.borrow Pair left inout
        }
        fn main() effects [allocation trap host-io] {
            1 buffer.new 2 buffer.new record.new Pair 99 record.new Outer let o
            o left let v
            v 0 7 buffer.set
            v 0 buffer.get println
            o field.get Outer marker println
            v drop
            o field.with Outer pair inout { field.with Pair right inout { 0 9 buffer.set } }
            o field.with Outer pair in { field.with Pair right in { 0 buffer.get } } println
        }
    "#,
        "7\n99\n9\n",
        &[16, 8],
    );
}

#[test]
fn disjoint_exclusive_results_publish_together_and_end_independently() {
    run(
        r#"
        record Pair { left Buffer<i64>, right Buffer<i64> }
        fn split(inout p Pair) -> (inout p.left Buffer<i64>, inout p.right Buffer<i64>) effects [] {
            p field.borrow Pair left inout
            p field.borrow Pair right inout
        }
        fn main() effects [allocation trap host-io] {
            1 buffer.new 2 buffer.new record.new Pair let p
            p split let right let left
            left 0 7 buffer.set
            right 0 9 buffer.set
            left 0 buffer.get println
            left drop
            right 0 buffer.get println
            right drop
        }
    "#,
        "7\n9\n",
        &[16, 8],
    );
}

#[test]
fn move_invalidates_old_binding_without_releasing_owner() {
    run(
        r#"
        fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b }
        fn main() effects [allocation trap host-io] {
            1 buffer.new let b
            b 0 7 buffer.set
            b view let old
            old let moved
            moved 0 buffer.get println
            moved drop
            b 0 9 buffer.set
            b 0 buffer.get println
        }
    "#,
        "7\n9\n",
        &[8],
    );
}

#[test]
fn word_input_and_recursive_wrapper_preserve_authentic_provenance() {
    run(
        r#"
        word view [in Buffer<i64> -- in arg0 Buffer<i64>] effects [] { }
        fn relay(in b Buffer<i64>, depth i64) -> in b Buffer<i64> effects [trap nontermination-possible] {
            depth 0 == if { b view } else { b depth 1 - relay }
        }
        fn main() effects [allocation trap host-io nontermination-possible] {
            1 buffer.new let b
            b 0 7 buffer.set
            b 3 relay let v
            v 0 buffer.get println
            v drop
            b 0 9 buffer.set
            b 0 buffer.get println
        }
    "#,
        "7\n9\n",
        &[8],
    );
}

#[test]
fn whole_text_and_bytes_results_remain_immutable_and_release_only_owners() {
    run(
        r#"
        fn text_view(in t Text) -> in t Text effects [] { t }
        fn bytes_view(in b Bytes) -> in b Bytes effects [] { b }
        fn main() effects [allocation trap host-io] {
            "hello" let t
            t text_view let tv
            tv text.len println
            tv drop
            b"abc" let b
            b bytes_view let bv
            bv bytes.len println
            bv drop
        }
    "#,
        "5\n3\n",
        &[195, 197],
    );
}

#[test]
fn bounds_trap_unwinds_nested_views_once_and_preserves_prior_output() {
    let program = compile(
        r#"
        fn edit(inout b Buffer<i64>) -> inout b Buffer<i64> effects [] { b }
        fn fail(inout b Buffer<i64>) effects [trap host-io] {
            b edit let child
            child 0 9 buffer.set
            child 0 buffer.get println
            child 3 buffer.get drop
        }
        fn main() effects [allocation trap host-io] {
            1 buffer.new let b
            b edit let parent
            parent fail
            parent drop
        }
    "#,
    );
    let mut output = Vec::new();
    assert_eq!(
        eval::execute_with_writer(&program, "main", vec![], &RunLimits::default(), &mut output,)
            .unwrap_err()
            .code,
        "R005"
    );
    assert_eq!(output, b"9\n");
    let mut trace = ResourceTrace::new(16).unwrap();
    assert_eq!(
        eval::execute_with_resource_trace(
            &program,
            "main",
            vec![],
            &RunLimits::default(),
            &mut trace,
        )
        .unwrap_err()
        .code,
        "R005"
    );
    assert_eq!(trace.releases(), &[8]);
}

#[test]
fn budget_failure_at_each_executed_step_releases_each_owner_at_most_once() {
    let program = compile(
        r#"
        fn edit(inout b Buffer<i64>) -> inout b Buffer<i64> effects [] { b }
        fn main() effects [allocation trap] {
            1 buffer.new let b
            b edit let parent
            parent edit let child
            child 0 9 buffer.set
            child drop
            parent drop
        }
    "#,
    );
    let successful = eval::execute(&program, "main", vec![], &RunLimits::default()).unwrap();
    for max_steps in 0..successful.steps {
        let limits = RunLimits {
            max_steps,
            ..RunLimits::default()
        };
        let mut trace = ResourceTrace::new(16).unwrap();
        let error =
            eval::execute_with_resource_trace(&program, "main", vec![], &limits, &mut trace)
                .unwrap_err();
        assert_eq!(error.code, "R100", "step limit {max_steps}");
        assert!(
            trace.releases().is_empty() || trace.releases() == [8],
            "step limit {max_steps}"
        );
    }
}

#[test]
fn public_value_boundary_rejects_view_results_before_output() {
    let program = compile(
        r#"
        fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [host-io trap] { 7 println b }
        fn main() effects [] { }
    "#,
    );
    let mut output = Vec::new();
    let owner = eval::Value::Buffer(khan::resources::OwnedBuffer::from_vec(vec![1]));
    let error = eval::execute_with_writer(
        &program,
        "view",
        vec![owner],
        &RunLimits::default(),
        &mut output,
    )
    .unwrap_err();
    assert_eq!(error.code, "R106");
    assert!(output.is_empty());
}

#[test]
fn whole_record_view_and_retained_field_child_restore_parent_access() {
    run(
        r#"
        record Box { data Buffer<i64>, marker i64 }
        fn edit(inout b Box) -> inout b Box effects [] { b }
        fn main() effects [allocation trap host-io] {
            1 buffer.new 99 record.new Box let b
            b edit let parent
            parent field.borrow Box data inout let child
            child 0 7 buffer.set
            parent field.get Box marker println
            child drop
            parent field.with Box data inout { 0 9 buffer.set }
            parent drop
            b field.with Box data in { 0 buffer.get } println
        }
    "#,
        "99\n9\n",
        &[8],
    );
}

#[test]
fn two_shared_results_keep_independent_controls() {
    run(
        r#"
        fn views(in b Buffer<i64>) -> (in b Buffer<i64>, in b Buffer<i64>) effects [] { b b }
        fn main() effects [allocation trap host-io] {
            1 buffer.new let b
            b 0 7 buffer.set
            b views let second let first
            first drop
            second 0 buffer.get println
            second drop
            b 0 9 buffer.set
            b 0 buffer.get println
        }
    "#,
        "7\n9\n",
        &[8],
    );
}

#[test]
fn borrowed_word_input_can_end_without_owning_cleanup() {
    run(
        r#"
        word discard [in Buffer<i64> --] effects [] { drop }
        fn main() effects [allocation trap host-io] {
            1 buffer.new let b
            b discard
            b 0 9 buffer.set
            b 0 buffer.get println
        }
    "#,
        "9\n",
        &[8],
    );
}

#[test]
fn source_rejects_view_duplication_storage_consumption_and_stale_bindings() {
    for tail in [
        "v dup drop drop",
        "v 1 over drop drop drop",
        "v buffer.drop",
        "b buffer.drop v drop",
        "v 0 7 buffer.set",
        "v let next v buffer.len drop next drop",
        "v record.new Box drop",
        "v view let child v drop child drop",
    ] {
        let source = format!(
            "record Box {{ data Buffer<i64> }} fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] {{ b }} fn main() effects [allocation trap] {{ 1 buffer.new let b b view let v {tail} }}"
        );
        assert!(
            khan::compile_with_profile(
                &source,
                &Limits::default(),
                LanguageProfile::ReturnedLoansExperiment0,
            )
            .is_err(),
            "accepted invalid source: {tail}"
        );
    }
}

#[test]
fn source_rejects_wrong_paths_local_owners_and_temporary_call_sources() {
    for source in [
        "record Pair { left Buffer<i64>, right Buffer<i64> } fn wrong(in p Pair) -> in p.left Buffer<i64> effects [] { p field.borrow Pair right in }",
        "fn wrong(in b Buffer<i64>) -> in b Buffer<i64> effects [allocation trap] { 1 buffer.new let local local }",
        "fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b } fn main() effects [allocation trap] { 1 buffer.new view drop }",
        "fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b let implicit implicit }",
    ] {
        assert!(
            khan::compile_with_profile(
                source,
                &Limits::default(),
                LanguageProfile::ReturnedLoansExperiment0,
            )
            .is_err(),
            "accepted invalid source: {source}"
        );
    }
}

#[test]
fn temporary_exclusive_parent_survives_until_both_shared_results_end() {
    run(
        r#"
        fn edit(inout b Buffer<i64>) -> inout b Buffer<i64> effects [] { b }
        fn split(in b Buffer<i64>) -> (in b Buffer<i64>, in b Buffer<i64>) effects [] { b b }
        fn main() effects [allocation trap host-io] {
            1 buffer.new let b
            b 0 7 buffer.set
            b edit split let second let first
            first drop
            second 0 buffer.get println
            second drop
            b 0 9 buffer.set
            b 0 buffer.get println
        }
    "#,
        "7\n9\n",
        &[8],
    );
}

#[test]
fn checked_return_handoff_collapses_named_callee_local_ancestors() {
    run(
        r#"
        record Pair { left Buffer<i64>, right Buffer<i64> }
        fn edit(inout p Pair) -> inout p Pair effects [] { p }
        fn left(inout p Pair) -> inout p.left Buffer<i64> effects [] {
            p edit let local_parent
            local_parent field.borrow Pair left inout
        }
        fn main() effects [allocation trap host-io] {
            1 buffer.new 2 buffer.new record.new Pair let p
            p left let v
            v 0 7 buffer.set
            p field.with Pair right inout { 0 9 buffer.set }
            v 0 buffer.get println
            v drop
            p field.with Pair right in { 0 buffer.get } println
        }
    "#,
        "7\n9\n",
        &[16, 8],
    );
}

#[test]
fn disjoint_field_replacement_preserves_returned_left_storage_control() {
    run(
        r#"
        record Pair { left Buffer<i64>, right Buffer<i64> }
        fn left(inout p Pair) -> inout p.left Buffer<i64> effects [] {
            p field.borrow Pair left inout
        }
        fn main() effects [allocation trap host-io] {
            1 buffer.new 2 buffer.new record.new Pair let p
            p left let v
            v 0 7 buffer.set
            3 buffer.new p field.replace Pair right
            v 0 buffer.get println
            v 0 9 buffer.set
            v drop
            p field.with Pair left in { 0 buffer.get } println
            p field.with Pair right in { buffer.len } println
        }
    "#,
        "7\n9\n3\n",
        &[16, 24, 8],
    );
}

#[test]
fn exclusive_text_inputs_can_return_shared_immutable_views_in_functions_and_words() {
    run(
        r#"
        fn text_view(inout t Text) -> in t Text effects [] { t }
        word text_view_stack [inout Text -- in arg0 Text] effects [] { }
        fn main() effects [allocation trap host-io] {
            "hello" let t
            t text_view let first
            first text.len println
            first drop
            t text_view_stack let second
            second text.len println
            second drop
            t text.len println
        }
    "#,
        "5\n5\n5\n",
        &[197],
    );
}

#[test]
fn exclusive_bytes_input_returns_shared_immutable_payload() {
    run(
        r#"
        fn bytes_view(inout b Bytes) -> in b Bytes effects [] { b }
        word bytes_view_stack [inout Bytes -- in arg0 Bytes] effects [] { }
        fn main() effects [allocation trap host-io] {
            b"abc" let b
            b bytes_view let first
            first bytes.len println
            first drop
            b bytes_view_stack let second
            second bytes.len println
            second drop
        }
    "#,
        "3\n3\n",
        &[195],
    );
}

#[test]
fn exclusive_octet_result_annotations_remain_rejected() {
    for source in [
        "fn bad(inout t Text) -> inout t Text effects [] { t }",
        "word bad [inout Text -- inout arg0 Text] effects [] { }",
        "fn bad(inout b Bytes) -> inout b Bytes effects [] { b }",
        "word bad [inout Bytes -- inout arg0 Bytes] effects [] { }",
    ] {
        assert!(
            khan::compile_with_profile(
                source,
                &Limits::default(),
                LanguageProfile::ReturnedLoansExperiment0,
            )
            .is_err(),
            "accepted exclusive immutable result: {source}"
        );
    }
}

#[test]
fn recursive_returned_inputs_reach_frame_guard_and_release_owner_once() {
    let program = compile(
        "fn recurse(in b Buffer<i64>) -> in b Buffer<i64> effects [nontermination-possible] { b recurse } \
         fn main() effects [allocation trap nontermination-possible] { 1 buffer.new let b b recurse drop }",
    );
    let mut trace = ResourceTrace::new(1).unwrap();
    let diagnostic = eval::execute_with_resource_trace(
        &program,
        "main",
        vec![],
        &RunLimits::default(),
        &mut trace,
    )
    .unwrap_err();
    assert_eq!(diagnostic.code, "R101");
    assert_eq!(trace.releases(), &[8]);
    assert!(!trace.truncated());
}

#[test]
fn configured_control_frame_ceiling_rejects_before_nested_io_and_releases_owner() {
    let program = compile(
        "fn main() effects [allocation trap host-io] { \
         1 buffer.new let b b 0 7 buffer.set \
         true if { b 0 buffer.get println } }",
    );
    let mut trace = ResourceTrace::new(1).unwrap();
    let diagnostic = eval::execute_with_resource_trace(
        &program,
        "main",
        vec![],
        &RunLimits {
            max_control_frames: 1,
            ..RunLimits::default()
        },
        &mut trace,
    )
    .unwrap_err();
    assert_eq!(diagnostic.code, "R101");
    assert_eq!(trace.releases(), &[8]);
    assert!(!trace.truncated());

    let mut trace = ResourceTrace::new(1).unwrap();
    let result = eval::execute_with_resource_trace(
        &program,
        "main",
        vec![],
        &RunLimits {
            max_control_frames: 2,
            ..RunLimits::default()
        },
        &mut trace,
    )
    .unwrap();
    assert_eq!(result.output, "7\n");
    assert!(result.values.is_empty());
    assert_eq!(trace.releases(), &[8]);
    assert!(!trace.truncated());
}

#[test]
fn named_payload_field_composes_without_shared_payload_authority() {
    run(
        r#"
        record Boxed {payload Buffer<i64>}
        record Outer {boxed Boxed}
        fn payload(in b Boxed)->in b.payload Buffer<i64> effects [] {
            b field.borrow Boxed payload in
        }
        fn nested(in o Outer)->in o.boxed.payload Buffer<i64> effects [] {
            o field.borrow Outer boxed in payload
        }
        fn main() effects [allocation trap host-io] {
            1 buffer.new record.new Boxed record.new Outer let o
            o nested let v v buffer.len println v drop o drop
        }
        "#,
        "1\n",
        &[8],
    );
}

#[test]
fn result_slot_admission_precedes_callee_output() {
    let outputs = vec!["i64"; 16].join(", ");
    let source = format!(
        "fn wide() -> ({outputs}) effects [trap host-io] {{ 99 println {} }} \
         fn main() effects [trap host-io] {{ wide {} }}",
        "0 ".repeat(16),
        "drop ".repeat(16)
    );
    let program = compile(&source);
    let mut output = Vec::new();
    let diagnostic = eval::execute_with_writer(
        &program,
        "main",
        vec![],
        &RunLimits {
            max_steps: 16,
            ..RunLimits::default()
        },
        &mut output,
    )
    .unwrap_err();
    assert_eq!(diagnostic.code, "R100");
    assert_eq!(output, b"");
}
