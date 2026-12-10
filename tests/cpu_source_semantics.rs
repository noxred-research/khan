use khan::{check::LanguageProfile, source::Limits};

fn cpu(source: &str) -> Result<khan::check::CheckedProgram, khan::source::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::CpuConcurrencyExperiment0,
    )
}

const OUTER_CAPTURE: &str = r#"
fn size(in b Buffer<i64>) -> i64 effects [] { b buffer.len }
fn main() -> i64 effects [allocation trap nontermination-possible] {
    3 buffer.new let b
    1 task.scope jobs {
        b task.spawn jobs size []
        task.spawn.match {
            task.join task.join.match {} { 0 } { drop 0 }
        } { 0 } { 0 } { 0 } { 0 } { 0 }
    }
    b buffer.drop
}
"#;

#[test]
fn borrowed_capture_root_strictly_encloses_scope() {
    let checked =
        cpu(OUTER_CAPTURE).expect("outer Buffer capture must prove its full scope lifetime");
    assert_eq!(
        checked.profile(),
        LanguageProfile::CpuConcurrencyExperiment0
    );
    let ir = khan::kir::lower(&checked)
        .expect("checked CPU source retains its independently verified IR");
    assert!(ir.resource_ir().functions().contains_key("main"));
}

#[test]
fn early_join_does_not_authorize_body_local_capture_root() {
    let source = r#"
fn size(in b Buffer<i64>) -> i64 effects [] { b buffer.len }
fn main() -> i64 effects [allocation trap nontermination-possible] {
    1 task.scope jobs {
        3 buffer.new let b
        b task.spawn jobs size []
        task.spawn.match {
            task.join task.join.match {} { 0 } { drop 0 }
        } { 0 } { 0 } { 0 } { 0 } { 0 }
        b buffer.drop
    }
}
"#;
    assert!(
        cpu(source).is_err(),
        "joining early must not shorten the fresh scope"
    );
}

#[test]
fn completed_borrowed_and_scalar_results_keep_original_outer_root() {
    let source = r#"
fn inspect(in b Buffer<i64>) -> (in b Buffer<i64>, i64) effects [] {
    b b buffer.len
}
fn main() -> i64 effects [allocation trap nontermination-possible] {
    3 buffer.new let b
    1 task.scope jobs {
        b task.spawn jobs inspect []
        task.spawn.match {
            task.join task.join.match {} { b 0 } { drop b 0 }
        } { b 0 } { b 0 } { b 0 } { b 0 } { b 0 }
    }
    swap buffer.len +
    b buffer.drop
}
"#;
    cpu(source).expect("joint returned-loan handoff must preserve the outer Buffer root");
}

#[test]
fn synchronous_endpoint_loan_preserves_single_cleanup_obligation() {
    let source = r#"
fn close(in sender Sender[i64]) effects [trap] {
    sender channel.sender.close [i64]
}
fn main() effects [allocation trap nontermination-possible] {
    1 task.scope jobs {
        2 channel.new jobs [i64] let receiver let sender
        sender close
        receiver channel.receiver.close [i64]
        receiver drop sender drop
    }
}
"#;
    cpu(source).expect("synchronous control loans must preserve exact scope and endpoint owner");
}

#[test]
fn endpoint_cannot_escape_scope_even_for_immediate_drop() {
    let source = r#"
fn main() effects [allocation trap nontermination-possible] {
    1 task.scope jobs { 2 channel.new jobs [i64] }
    drop drop
}
"#;
    assert!(
        cpu(source).is_err(),
        "scope-qualified endpoints cannot become outer stack results"
    );
}

#[test]
fn numeric_atomic_scope_and_order_are_nominal_static_facts() {
    for body in [
        "0i32 atomic.new [i32] scope.thread let cell cell atomic.load [i32] order.relaxed scope.process drop cell drop",
        "0i32 atomic.new [i32] scope.process let cell cell atomic.load [i32] order.release scope.process drop cell drop",
        "false atomic.new [bool] scope.process let cell cell true atomic.fetch_add [bool] order.relaxed scope.process drop cell drop",
    ] {
        let source = format!("fn main() effects [allocation trap] {{ {body} }}");
        assert!(
            cpu(&source).is_err(),
            "accepted invalid nominal atomic operation: {body}"
        );
    }
}

#[test]
fn confined_weak_capture_does_not_gain_transfer_from_empty_state() {
    let source = r#"
fn confined(take weak LocalWeak[i64]) effects [trap] { weak drop }
fn main() effects [allocation trap nontermination-possible] {
    1 task.scope jobs {
        local.weak.empty [i64] task.spawn jobs confined []
        task.spawn.match { drop } { drop } { drop } { drop } { drop } { drop }
    }
}
"#;
    let error = cpu(source).expect_err("empty local weak remains confined");
    assert!(
        error.message.contains("Transfer"),
        "wrong capture rejection: {error}"
    );
}

#[test]
fn raw_ast_and_raw_kir_cannot_mint_cpu_source_authority() {
    let limits = Limits::default();
    let tokens = khan::lexer::lex(OUTER_CAPTURE, &limits).expect("valid CPU tokens");
    let parsed = khan::parser::parse_with_profile(
        &tokens,
        &limits,
        LanguageProfile::CpuConcurrencyExperiment0,
    )
    .expect("valid CPU syntax is not a source checking certificate");
    assert!(
        khan::check::check_with_profile(
            parsed,
            &limits,
            LanguageProfile::CpuConcurrencyExperiment0,
        )
        .is_err()
    );
    let checked = cpu(OUTER_CAPTURE).expect("original source has the private frontend route");
    let ir = khan::kir::lower(&checked).expect("verified CPU frontend IR");
    assert!(khan::kir::verify(ir.into_program(), &Default::default()).is_err());
}

#[test]
fn old_profile_predicates_do_not_admit_cpu_execution() {
    let profile = LanguageProfile::CpuConcurrencyExperiment0;
    assert!(profile.is_cpu());
    assert!(!profile.is_shared());
    assert!(!profile.is_data());
    assert!(!profile.is_returned_loans());
    assert!(
        khan::compile_with_profile(
            OUTER_CAPTURE,
            &Limits::default(),
            LanguageProfile::SharedOwnershipExperiment0,
        )
        .is_err()
    );
}

#[test]
fn ordered_owned_result_pack_and_rejected_captures_keep_full_data_closure() {
    let source = r#"
fn inspect(take buffer Buffer<i64>, take text Text, take bytes Bytes) -> (Buffer<i64>, Text, Bytes, i64) effects [trap] {
    buffer buffer.len text text.len + bytes bytes.len + let total
    buffer text bytes total
}
fn main() -> i64 effects [allocation trap nontermination-possible] {
    1 task.scope jobs {
        4 buffer.new "hé" b"\0A" task.spawn jobs inspect []
        task.spawn.match {
            task.join task.join.match {
                let total drop drop buffer.drop total
            } { 0 } { drop 0 }
        } { drop drop buffer.drop 0 }
          { drop drop buffer.drop 0 }
          { drop drop buffer.drop 0 }
          { drop drop buffer.drop 0 }
          { drop drop buffer.drop 0 }
    }
}
"#;
    let checked = cpu(source)
        .expect("complete owned pack must keep ordered Buffer/Text/Bytes and scalar slots");
    let worker = &checked.signatures()["inspect"];
    assert_eq!(worker.inputs.len(), 3);
    assert_eq!(worker.outputs.len(), 4);
    assert_eq!(worker.result_loans, vec![None; 4]);
}

#[test]
fn returned_control_loan_cannot_switch_to_equal_typed_input() {
    let source = r#"
fn wrong(in first Sender[i64], in second Sender[i64]) -> in first Sender[i64] effects [] {
    second
}
fn main() effects [] {}
"#;
    assert!(
        cpu(source).is_err(),
        "equal control sorts do not prove input-relative identity"
    );
}

#[test]
fn unused_generic_control_loan_keeps_rigid_input_identity() {
    let source = r#"
word wrong generic [T] where [T Transfer] [in Sender[T] in Sender[T] -- in arg0 Sender[T]] effects [] {
    swap drop
}
fn main() effects [] {}
"#;
    assert!(
        cpu(source).is_err(),
        "unused control templates must prove the exact annotated input"
    );
}

#[test]
fn owned_scope_result_can_supply_a_later_fresh_scope() {
    let source = r#"
fn size(in buffer Buffer<i64>) -> i64 effects [] { buffer buffer.len }
fn main() -> i64 effects [allocation trap nontermination-possible] {
    1 task.scope first { 3 buffer.new } let buffer
    1 task.scope second {
        buffer task.spawn second size []
        task.spawn.match {
            task.join task.join.match {} { 0 } { drop 0 }
        } { 0 } { 0 } { 0 } { 0 } { 0 }
    }
    buffer buffer.drop
}
"#;
    cpu(source)
        .expect("owned scope publication must rehome storage before a later fresh borrow scope");
}

#[test]
fn omitted_match_keeps_continuing_rows_when_first_arm_traps() {
    let source = r#"
fn size(in buffer Buffer<i64>) -> i64 effects [] { buffer buffer.len }
fn main() -> i64 effects [allocation trap nontermination-possible] {
    3 buffer.new let buffer
    1 task.scope jobs {
        buffer task.spawn jobs size [] let launch
        trap
        launch task.spawn.match { drop trap } { 0 } { 0 } { 0 } { 0 } { 0 }
        buffer.len
    }
    buffer buffer.drop
}
"#;
    let error = cpu(source).expect_err("every continuing rejection arm leaves i64, not Buffer");
    assert_eq!(
        error.span.start,
        source
            .rfind("buffer.len")
            .expect("bad operation is present")
    );
}

#[test]
fn synchronous_sender_result_borrows_exact_input_without_forking() {
    let source = r#"
fn echo(in sender Sender[i64]) -> in sender Sender[i64] effects [] { sender }
fn main() -> i64 effects [allocation trap nontermination-possible] {
    1 task.scope jobs {
        1 channel.new jobs [i64] let receiver let sender
        sender echo channel.sender.close [i64]
        sender drop
        receiver drop
    }
    0
}
"#;
    cpu(source).expect("whole borrowed Sender result must preserve its one owning endpoint");
}

#[test]
fn synchronous_receiver_result_preserves_exclusive_input_loan() {
    let source = r#"
fn echo(inout receiver Receiver[i64]) -> inout receiver Receiver[i64] effects [] { receiver }
fn main() -> i64 effects [allocation trap nontermination-possible] {
    1 task.scope jobs {
        1 channel.new jobs [i64] let receiver let sender
        receiver echo channel.receiver.close [i64]
        receiver drop
        sender drop
    }
    0
}
"#;
    cpu(source).expect("whole exclusive Receiver result must preserve original loan ancestry");
}

#[test]
fn narrowed_receiver_result_cannot_recover_exclusive_permission() {
    let source = r#"
fn narrow(inout receiver Receiver[i64]) -> in receiver Receiver[i64] effects [] { receiver }
fn main() -> i64 effects [allocation trap nontermination-possible] {
    1 task.scope jobs {
        1 channel.new jobs [i64] let receiver let sender
        receiver narrow channel.receiver.close [i64]
        receiver drop
        sender drop
    }
    0
}
"#;
    assert!(
        cpu(source).is_err(),
        "an immutable returned loan cannot authorize Receiver close"
    );
}

#[test]
fn borrowed_control_result_cannot_derive_from_taken_input() {
    let source = r#"
fn wrong(take sender Sender[i64]) -> in sender Sender[i64] effects [] { sender }
fn main() effects [] {}
"#;
    assert!(
        cpu(source).is_err(),
        "taking a control cannot promise an input-relative borrowed result"
    );
}

#[test]
fn admitted_capture_protects_root_before_spawn_outcome_is_inspected() {
    let source = r#"
fn touch(inout buffer Buffer<i64>) -> i64 effects [] { 0 }
fn main() -> i64 effects [allocation trap nontermination-possible] {
    3 buffer.new let buffer
    1 task.scope jobs {
        buffer task.spawn jobs touch [] let launch
        buffer buffer.len drop
        launch task.spawn.match {
            task.join task.join.match {} { 0 } { drop 0 }
        } { 0 } { 0 } { 0 } { 0 } { 0 }
    }
    buffer buffer.drop
}
"#;
    assert!(
        cpu(source).is_err(),
        "admission must acquire protection before returning TaskSpawn"
    );
}

#[test]
fn joined_no_loan_result_restores_root_before_outcome_is_inspected() {
    let source = r#"
fn touch(inout buffer Buffer<i64>) -> i64 effects [] { 0 }
fn main() -> i64 effects [allocation trap nontermination-possible] {
    3 buffer.new let buffer
    1 task.scope jobs {
        buffer task.spawn jobs touch []
        task.spawn.match {
            task.join let outcome
            buffer buffer.len let length
            outcome task.join.match { drop length } { length } { drop length }
        } { buffer buffer.len }
          { buffer buffer.len }
          { buffer buffer.len }
          { buffer buffer.len }
          { buffer buffer.len }
    }
    buffer buffer.drop
}
"#;
    cpu(source)
        .expect("actual join handoff must retire captures before publishing a no-loan outcome");
}

#[test]
fn nested_body_can_target_an_authenticated_enclosing_scope() {
    let source = r#"
fn answer() -> i64 effects [] { 7 }
fn main() -> i64 effects [allocation trap nontermination-possible] {
    1 task.scope outer {
        1 task.scope inner {
            task.spawn outer answer []
        }
        task.spawn.match {
            task.join task.join.match {} { 0 } { drop 0 }
        } { 0 } { 0 } { 0 } { 0 } { 0 }
    }
}
"#;
    cpu(source).expect("a live outer binder and its control remain valid through a nested scope");
}

#[test]
fn enclosing_scope_capture_guard_survives_inner_scope_exit() {
    let source = r#"
fn size(in buffer Buffer<i64>) -> i64 effects [] { buffer buffer.len }
fn main() -> i64 effects [allocation trap nontermination-possible] {
    3 buffer.new let buffer
    1 task.scope outer {
        1 task.scope inner {
            buffer task.spawn outer size []
        }
        task.spawn.match {
            task.join task.join.match {} { 0 } { drop 0 }
        } { 0 } { 0 } { 0 } { 0 } { 0 }
    }
    buffer buffer.drop
}
"#;
    cpu(source).expect("a borrowed outer-scope capture must not acquire an inner-scope guard");
}

#[test]
fn failed_worker_keeps_committed_inout_slot_replacement() {
    let source = r#"
record Slot { data Buffer<i64> }
fn replace(inout slot Slot) -> i64 effects [allocation trap] {
    7 buffer.new slot field.replace Slot data
    trap
}
fn main() -> i64 effects [allocation trap nontermination-possible] {
    3 buffer.new record.new Slot let slot
    1 task.scope jobs {
        slot task.spawn jobs replace []
        task.spawn.match {
            task.join task.join.match {} { 0 } {
                drop slot field.with Slot data in { buffer.len }
            }
        } { 0 } { 0 } { 0 } { 0 } { 0 }
    }
    slot drop
}
"#;
    cpu(source)
        .expect("safe failure must expose the actual initialized installed slot, not old leaves");
}

#[test]
fn partial_inout_trap_has_domain_cleanup_instead_of_a_return_promise() {
    let source = r#"
record Slot { data Buffer<i64> }
fn remove(inout slot Slot) -> i64 effects [trap] {
    slot field.take Slot data buffer.drop
    trap
}
fn main() -> i64 effects [allocation trap nontermination-possible] {
    3 buffer.new record.new Slot let slot
    1 task.scope jobs {
        slot task.spawn jobs remove []
        task.spawn.match {
            task.join task.join.match {} { 0 } { drop 0 }
        } { 0 } { 0 } { 0 } { 0 } { 0 }
    }
    slot drop
}
"#;
    cpu(source).expect(
        "incomplete trapped input must use nonreturning domain cleanup, not be repaired or banned",
    );
}

#[test]
fn normal_worker_return_still_requires_initialized_inout_storage() {
    let source = r#"
record Slot { data Buffer<i64> }
fn remove(inout slot Slot) -> i64 effects [] {
    slot field.take Slot data buffer.drop
    0
}
fn main() -> i64 effects [allocation trap nontermination-possible] {
    3 buffer.new record.new Slot let slot
    1 task.scope jobs {
        slot task.spawn jobs remove []
        task.spawn.match {
            task.join task.join.match {} { 0 } { drop 0 }
        } { 0 } { 0 } { 0 } { 0 } { 0 }
    }
    slot drop
}
"#;
    assert!(
        cpu(source).is_err(),
        "ordinary K004 initialization must also hold at worker normal return"
    );
}

#[test]
fn failed_worker_poststate_preserves_replaced_variant_selection() {
    let source = r#"
enum State { Empty i64, Full Text }
record Slot { state State }
fn change(inout slot Slot) -> i64 effects [allocation trap] {
    "new" enum.new State Full slot field.replace Slot state
    trap
}
fn main() -> i64 effects [allocation trap nontermination-possible] {
    0 enum.new State Empty record.new Slot let slot
    1 task.scope jobs {
        slot task.spawn jobs change []
        task.spawn.match {
            task.join task.join.match {} { 0 } {
                drop slot field.borrow Slot state in
                enum.match State { Empty { drop 0 } Full { text.len } }
            }
        } { 0 } { 0 } { 0 } { 0 } { 0 }
    }
    slot drop
}
"#;
    cpu(source).expect(
        "safe failed poststate must preserve the actual installed variant, not entry selection",
    );
}

#[test]
fn copy_capture_uses_value_mode_and_rejection_recovers_value_slot() {
    let source = r#"
fn identity(value i64) -> i64 effects [] { value }
fn main() -> i64 effects [allocation trap nontermination-possible] {
    1 task.scope jobs {
        7 task.spawn jobs identity []
        task.spawn.match {
            task.join task.join.match {} { 0 } { drop 0 }
        } {} {} {} {} {}
    }
}
"#;
    cpu(source)
        .expect("Copy captures and every recovered K slot must retain explicit value behavior");
}

#[test]
fn copy_values_do_not_gain_scalar_borrow_storage() {
    for mode in ["in", "inout"] {
        let source = format!(
            "fn wrong({mode} value i64) -> i64 effects [] {{ value }} fn main() effects [] {{}}",
        );
        assert!(
            cpu(&source).is_err(),
            "Copy {mode} must not invent a native scalar lease"
        );
    }
}

#[test]
fn numeric_atomic_cells_use_exact_local_scope_and_legal_orders() {
    for scope in ["scope.process", "scope.thread"] {
        let source = format!(
            "fn main() -> i64 effects [allocation trap] {{ \
             0 atomic.new [i64] {scope} let cell \
             cell 9 atomic.store [i64] order.release {scope} \
             cell atomic.load [i64] order.acquire {scope} \
             cell drop }}",
        );
        cpu(&source).expect(
            "both nominal cell families support their own explicit local load/store operations",
        );
    }
}

#[test]
fn omitted_scalar_operands_keep_constraints_without_becoming_owners() {
    for body in [
        "trap +",
        "trap 1 +",
        "trap + 2 +",
        "trap true if { 1 + } else { 2 + } +",
    ] {
        let source = format!("fn main() -> i64 effects [trap] {{ {body} }}");
        cpu(&source).expect("omitted scalar operands retain their checked bottom-row constraints");
    }
    for body in [
        "trap 1 true +",
        "trap true if { 1 + } else { true + }",
        "trap buffer.drop",
        "trap task.join",
    ] {
        let source = format!("fn main() effects [trap] {{ {body} }}");
        assert!(
            cpu(&source).is_err(),
            "bottom rows must not erase known types or manufacture owning/control inputs: {body}",
        );
    }
}

#[test]
fn unused_template_reaches_solved_inferred_scalar_helper() {
    let source = r#"
word identity infer { dup drop }
fn bridge(value bool) -> bool effects [] { value identity }
word unused generic [T] where [T Copy] [--] effects [] { true bridge drop }
fn main() -> bool effects [] { false bridge }
"#;
    let checked = cpu(source)
        .expect("original template checking must retain solved inferred helper interfaces");
    assert_eq!(
        checked.signatures()["identity"].inputs,
        [khan::ast::Type::Bool.into()]
    );
    assert_eq!(
        checked.signatures()["identity"].outputs,
        [khan::ast::Type::Bool.into()]
    );
    assert_eq!(
        checked.signatures()["identity"].modes,
        [khan::ast::ParameterMode::Copy]
    );
}

#[test]
fn unused_template_reaches_inferred_owner_take_without_copying() {
    let source = r#"
word consume infer { buffer.drop }
fn bridge(take buffer Buffer<i64>) effects [] { buffer consume }
word unused generic [T] where [T Copy] [--] effects [allocation trap] {
    1 buffer.new bridge
}
fn main() effects [] {}
"#;
    let checked =
        cpu(source).expect("inferred owning helpers must retain their solved Take interface");
    assert_eq!(
        checked.signatures()["consume"].inputs,
        [khan::ast::Type::BufferI64.into()]
    );
    assert_eq!(
        checked.signatures()["consume"].modes,
        [khan::ast::ParameterMode::Take]
    );
    let invalid = source.replace(
        "buffer consume }",
        "buffer consume buffer buffer.len drop }",
    );
    assert!(
        cpu(&invalid).is_err(),
        "a transitive inferred helper must consume its original owning input exactly once"
    );
}

#[test]
fn empty_unused_generic_bodies_retain_complete_original_interfaces() {
    for declaration in [
        "word identity generic [T] where [T Copy] [T -- T] effects [] {}",
        "record Box generic [T] where [T Transfer T Share] { value T } \
         word identity generic [T] where [T Transfer T Share] [take Box[T] -- Box[T]] effects [] {}",
    ] {
        let source = format!("{declaration} fn main() effects [] {{}}");
        cpu(&source).expect(
            "uninstantiated empty bodies still require their entire original rigid interface proof",
        );
    }
}
