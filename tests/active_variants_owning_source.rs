use khan::{
    check::LanguageProfile,
    eval::{self, ResourceTrace, Value},
};
const TYPES: &str = "record Empty {} record Pair {left Buffer<i64>,right Buffer<i64>,marker i64} enum Choice {Owned Pair,Scalar i64,Empty Empty}";
fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Default::default(),
        LanguageProfile::ActiveVariantsExperiment0,
    )
}
#[test]
fn actual_owning_constructor_match_transfers_payload_and_cleans_active_only() {
    for (construct, want, releases) in [
        (
            "2 buffer.new 3 buffer.new 42 record.new Pair enum.new Choice Owned",
            42,
            vec![24, 16],
        ),
        ("91 enum.new Choice Scalar", 91, vec![]),
        ("record.new Empty enum.new Choice Empty", 0, vec![]),
    ] {
        let source = format!(
            "{TYPES} fn main()->i64 effects [allocation trap] {{ {construct} enum.match Choice {{ Owned {{let p p field.get Pair marker p drop}} Scalar {{}} Empty {{drop 0}} }} }}"
        );
        let program = compile(&source).unwrap();
        let mut trace = ResourceTrace::new(16).unwrap();
        let result = eval::execute_with_resource_trace(
            &program,
            "main",
            vec![],
            &Default::default(),
            &mut trace,
        )
        .unwrap();
        assert_eq!(result.values, vec![Value::I64(want)]);
        assert_eq!(trace.releases(), releases);
    }
}
#[test]
fn genuine_unknown_tag_function_input_matches_exhaustively() {
    let source = format!(
        "{TYPES} fn eliminate(take e Choice)->i64 effects [] {{e enum.match Choice {{Owned {{let p p field.get Pair marker p drop}} Scalar {{}} Empty {{drop 0}}}}}} fn main()->i64 effects [allocation trap] {{2 buffer.new 3 buffer.new 42 record.new Pair enum.new Choice Owned eliminate}}"
    );
    let program = compile(&source).unwrap();
    assert_eq!(
        eval::execute(&program, "main", vec![], &Default::default())
            .unwrap()
            .values,
        vec![Value::I64(42)]
    );
}

#[test]
fn owning_factory_result_remains_unknown_until_actual_source_match() {
    let source = format!(
        "{TYPES} fn make()->Choice effects [allocation trap] {{2 buffer.new 3 buffer.new 77 record.new Pair enum.new Choice Owned}} fn main()->i64 effects [allocation trap] {{make enum.match Choice {{Owned {{let p p field.get Pair marker p drop}} Scalar {{}} Empty {{drop 0}}}}}}"
    );
    let program = compile(&source).unwrap();
    assert_eq!(
        eval::execute(&program, "main", vec![], &Default::default())
            .unwrap()
            .values,
        vec![Value::I64(77)]
    );
}

#[test]
fn actual_partial_payload_transfer_restoration_and_cleanup_run() {
    let source = format!(
        "{TYPES} fn main()->i64 effects [allocation trap] {{2 buffer.new 3 buffer.new 42 record.new Pair enum.new Choice Owned enum.match Choice {{Owned {{let p p field.take Pair left let detached p field.get Pair marker detached p field.init Pair left p drop}} Scalar {{}} Empty {{drop 0}}}}}}"
    );
    let program = compile(&source).unwrap();
    let mut trace = ResourceTrace::new(16).unwrap();
    let result = eval::execute_with_resource_trace(
        &program,
        "main",
        vec![],
        &Default::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(result.values, vec![Value::I64(42)]);
    assert_eq!(trace.releases(), &[24, 16]);
}

#[test]
fn inactive_arm_partial_errors_and_overlapping_loan_still_reject() {
    for body in [
        "let p p field.take Pair left buffer.drop p field.take Pair left buffer.drop p drop 0",
        "let p p field.with Pair left in {p field.take Pair left buffer.drop buffer.len} drop p drop 0",
    ] {
        let source = format!(
            "{TYPES} fn main()->i64 effects [trap] {{9 enum.new Choice Scalar enum.match Choice {{Owned {{{body}}} Scalar {{}} Empty {{drop 0}}}}}}"
        );
        let err = compile(&source).unwrap_err();
        assert!(matches!(err.code, "O104" | "O101" | "E0300"), "{err:?}");
    }
}

#[test]
fn scalar_and_empty_cases_still_have_affine_parent_obligations() {
    for construct in [
        "9 enum.new Choice Scalar",
        "record.new Empty enum.new Choice Empty",
    ] {
        assert!(
            compile(&format!(
                "{TYPES} fn main() effects [] {{{construct} dup drop drop}}"
            ))
            .is_err()
        );
    }
    let source = format!(
        "{TYPES} fn bad(in e Choice)->i64 effects [] {{e enum.match Choice {{Owned {{let p p field.get Pair marker p drop}} Scalar {{}} Empty {{drop 0}}}}}} fn main() effects [] {{}}"
    );
    assert!(compile(&source).is_err());
}

#[test]
fn consuming_match_makes_original_parent_unusable() {
    let source = format!(
        "{TYPES} fn main() effects [] {{9 enum.new Choice Scalar let e e enum.match Choice {{Owned {{drop 0}} Scalar {{}} Empty {{drop 0}}}} drop e drop}}"
    );
    assert!(compile(&source).is_err());
}

#[test]
fn actual_nested_and_loop_owning_matches_restore_live_quota() {
    let nested = format!(
        "{TYPES} fn main()->i64 effects [allocation trap] {{2 buffer.new 3 buffer.new 42 record.new Pair enum.new Choice Owned enum.match Choice {{Owned {{enum.new Choice Owned enum.match Choice {{Owned {{let p p field.get Pair marker p drop}} Scalar {{}} Empty {{drop 0}}}}}} Scalar {{}} Empty {{drop 0}}}}}}"
    );
    let program = compile(&nested).unwrap();
    let mut trace = ResourceTrace::new(32).unwrap();
    assert_eq!(
        eval::execute_with_resource_trace(
            &program,
            "main",
            vec![],
            &Default::default(),
            &mut trace
        )
        .unwrap()
        .values,
        vec![Value::I64(42)]
    );
    assert_eq!(trace.releases(), &[24, 16]);
    let looping = format!(
        "{TYPES} fn main()->i64 effects [allocation trap nontermination-possible] {{0 while {{dup 3 <}} {{1 + 2 buffer.new 3 buffer.new 42 record.new Pair enum.new Choice Owned enum.match Choice {{Owned {{let p p field.get Pair marker p drop}} Scalar {{}} Empty {{drop 0}}}} drop}}}}"
    );
    let program = compile(&looping).unwrap();
    let mut trace = ResourceTrace::new(32).unwrap();
    assert_eq!(
        eval::execute_with_resource_trace(
            &program,
            "main",
            vec![],
            &Default::default(),
            &mut trace
        )
        .unwrap()
        .values,
        vec![Value::I64(3)]
    );
    assert_eq!(trace.releases(), &[24, 16, 24, 16, 24, 16]);
}

#[test]
fn raw_owning_switch_omission_wrong_tag_and_bypass_predecessor_reject() {
    use khan::kir::{self, InstructionKind as I, Terminator as T};
    let source = format!(
        "{TYPES} fn main()->i64 effects [allocation trap] {{2 buffer.new 3 buffer.new 42 record.new Pair enum.new Choice Owned enum.match Choice {{Owned {{let p p field.get Pair marker p drop}} Scalar {{}} Empty {{drop 0}}}}}}"
    );
    let original = kir::lower(&compile(&source).unwrap())
        .unwrap()
        .into_program();
    let mut missing = original.clone();
    let T::TagSwitch { cases, .. } = &mut missing.functions[0]
        .blocks
        .iter_mut()
        .find(|b| matches!(b.terminator, T::TagSwitch { .. }))
        .unwrap()
        .terminator
    else {
        unreachable!()
    };
    cases.pop();
    assert_eq!(
        kir::verify(missing, &Default::default()).unwrap_err().code,
        "K006"
    );
    let mut wrong = original.clone();
    let I::VariantPayload { variant, .. } = &mut wrong.functions[0]
        .blocks
        .iter_mut()
        .flat_map(|b| &mut b.instructions)
        .find(|i| matches!(i.kind, I::VariantPayload { variant: 0, .. }))
        .unwrap()
        .kind
    else {
        unreachable!()
    };
    *variant = 1;
    assert_eq!(
        kir::verify(wrong, &Default::default()).unwrap_err().code,
        "K006"
    );
    let mut bypass = original;
    let function = &mut bypass.functions[0];
    let next = function
        .blocks
        .iter()
        .flat_map(|b| {
            b.parameters
                .iter()
                .copied()
                .chain(b.instructions.iter().flat_map(|i| i.kind.outputs()))
        })
        .map(|v| v.id.0)
        .max()
        .unwrap()
        + 1;
    let block = kir::BlockId(function.blocks.len());
    let condition = kir::Value {
        id: kir::ValueId(next),
        ty: khan::ast::Type::Bool.into(),
    };
    let switch = function
        .blocks
        .iter_mut()
        .find(|b| matches!(b.terminator, T::TagSwitch { .. }))
        .unwrap();
    let T::TagSwitch { cases, .. } = &mut switch.terminator else {
        unreachable!()
    };
    let owned = cases[0].1.clone();
    let scalar = cases[1].1.clone();
    assert!(owned.arguments.is_empty() && scalar.arguments.is_empty());
    cases[1].1.target = block;
    function.blocks.push(kir::BasicBlock {
        id: block,
        parameters: vec![],
        instructions: vec![kir::Instruction {
            kind: I::Constant {
                output: condition,
                value: khan::ast::Literal::Bool(false),
            },
            span: Default::default(),
        }],
        terminator: T::Branch {
            condition,
            then_edge: scalar,
            else_edge: owned,
        },
    });
    assert_eq!(
        kir::verify(bypass, &Default::default()).unwrap_err().code,
        "K006"
    );
}

#[test]
fn old_profiles_keep_generated_prefix_user_names() {
    for profile in [
        LanguageProfile::Legacy,
        LanguageProfile::DataTypesExperiment0,
    ] {
        let source = if profile == LanguageProfile::Legacy {
            "fn main()->i64 {1 let _khan_variant_match_1 _khan_variant_match_1}"
        } else {
            "fn main()->i64 effects [] {1 let _khan_variant_match_1 _khan_variant_match_1}"
        };
        let program = khan::compile_with_profile(source, &Default::default(), profile).unwrap();
        assert_eq!(
            eval::execute(&program, "main", vec![], &Default::default())
                .unwrap()
                .values,
            vec![Value::I64(1)]
        );
    }
}

#[test]
fn mixed_call_outputs_and_case_changing_owner_phi_execute() {
    for flag in ["true", "false"] {
        let source = format!(
            "{TYPES} fn make()->(Buffer<i64>,Choice,i64) effects [allocation trap] {{1 buffer.new 9 enum.new Choice Scalar 7}} fn main()->i64 effects [allocation trap] {{make let n let e buffer.drop {flag} if {{e drop 2 buffer.new 3 buffer.new 42 record.new Pair enum.new Choice Owned}} else {{e}} enum.match Choice {{Owned {{let p p field.get Pair marker p drop}} Scalar {{}} Empty {{drop 0}}}} n +}}"
        );
        let program = compile(&source).unwrap();
        let mut trace = ResourceTrace::new(16).unwrap();
        let result = eval::execute_with_resource_trace(
            &program,
            "main",
            vec![],
            &Default::default(),
            &mut trace,
        )
        .unwrap();
        assert_eq!(
            result.values,
            vec![Value::I64(if flag == "true" { 49 } else { 16 })]
        );
        assert_eq!(
            trace.releases(),
            if flag == "true" {
                vec![8, 24, 16]
            } else {
                vec![8]
            }
        );
    }
}

#[test]
fn every_inactive_arm_checks_trap_suffix_and_unknown_return_contract() {
    let valid = format!(
        "{TYPES} fn make()->Choice effects [] {{7 enum.new Choice Scalar}} fn main()->i64 effects [trap] {{9 enum.new Choice Scalar enum.match Choice {{Owned {{drop trap make drop}} Scalar {{}} Empty {{drop 0}}}}}}"
    );
    let program = compile(&valid).unwrap();
    assert_eq!(
        eval::execute(&program, "main", vec![], &Default::default())
            .unwrap()
            .values,
        vec![Value::I64(9)]
    );
    let invalid = valid.replace("make drop", "make dup drop drop");
    assert!(compile(&invalid).is_err());
}

#[test]
fn owning_direct_dispatch_keeps_existing_depth_and_effect_caps() {
    for depth in [90usize, 127, 255] {
        let mut body = "".to_string();
        for _ in 0..depth {
            body = format!("enum.new U S enum.match U {{B {{buffer.drop 0}} S {{{body}}}}}");
        }
        let limits = khan::Limits {
            max_depth: if depth == 255 { 256 } else { 128 },
            ..Default::default()
        };
        let live = format!("enum U {{B Buffer<i64>,S i64}} fn main()->i64 effects [] {{7 {body}}}");
        if depth == 255 {
            assert_eq!(
                khan::compile_with_profile(
                    &live,
                    &limits,
                    LanguageProfile::ActiveVariantsExperiment0
                )
                .unwrap_err()
                .code,
                "EF900"
            );
            // Existing source effect analysis stops at the real trap. Checker,
            // source mapping and omitted ownership validation still traverse
            // all 255 direct controls on the ordinary test thread.
            let omitted = format!(
                "enum U {{B Buffer<i64>,S i64}} fn main()->i64 effects [trap] {{trap 7 {body}}}"
            );
            let program = khan::compile_with_profile(
                &omitted,
                &limits,
                LanguageProfile::ActiveVariantsExperiment0,
            )
            .unwrap();
            assert!(eval::execute(&program, "main", vec![], &Default::default()).is_err());
        } else {
            let program = khan::compile_with_profile(
                &live,
                &limits,
                LanguageProfile::ActiveVariantsExperiment0,
            )
            .unwrap();
            assert_eq!(
                eval::execute(&program, "main", vec![], &Default::default())
                    .unwrap()
                    .values,
                vec![Value::I64(7)]
            );
        }
    }
}

#[test]
fn unused_union_descriptors_cannot_downgrade_into_old_profiles() {
    let program = compile(&format!("{TYPES} fn main()->i64 effects [] {{42}} ")).unwrap();
    let tokens = khan::lexer::lex(
        &format!("{TYPES} fn main()->i64 effects [] {{42}} "),
        &Default::default(),
    )
    .unwrap();
    let ast = khan::parser::parse_with_profile(
        &tokens,
        &Default::default(),
        LanguageProfile::ActiveVariantsExperiment0,
    )
    .unwrap();
    assert_eq!(
        khan::check::check_with_profile(
            ast,
            &Default::default(),
            LanguageProfile::DataTypesExperiment0
        )
        .unwrap_err()
        .code,
        "DT001"
    );
    let raw = khan::kir::lower(&program).unwrap().into_program();
    for profile in [
        LanguageProfile::Legacy,
        LanguageProfile::DataTypesExperiment0,
    ] {
        let mut downgraded = raw.clone();
        downgraded.profile = profile;
        assert_eq!(
            khan::kir::verify(downgraded, &Default::default())
                .unwrap_err()
                .code,
            "K006"
        );
    }
}

#[test]
fn module_semantic_identity_retains_exact_variant_profile() {
    use khan::modules::{ModuleLimits, ModuleSource};
    let identity = |profile| {
        let source = ModuleSource {
            id: "root".into(),
            name: "root".into(),
            text: "module root; fn main() effects [] {}".into(),
            imports: Default::default(),
        };
        let limits = ModuleLimits {
            language_profile: profile,
            ..Default::default()
        };
        let package = khan::modules::compile_package("root", &[source], &limits).unwrap();
        package
            .program()
            .generics()
            .unwrap()
            .source_identity()
            .semantic_sha256()
            .to_owned()
    };
    let old = identity(LanguageProfile::DataTypesExperiment0);
    assert_eq!(
        old,
        "e07d6973d270518d765870e08c229c73f78cfe5c2dc2c12f05f3b4ecf86506e6"
    );
    assert_ne!(old, identity(LanguageProfile::ActiveVariantsExperiment0));
}

#[test]
fn empty_variant_profile_cannot_claim_old_wasm_layout() {
    let checked = compile("fn main() effects [] {}").unwrap();
    let kir = khan::kir::lower(&checked).unwrap();
    assert_eq!(
        khan::native::partial_wasm_layout_sha256(&kir)
            .unwrap_err()
            .code,
        "B001"
    );
    let old = khan::compile_with_profile(
        "fn main() effects [] {}",
        &Default::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    assert!(khan::native::partial_wasm_layout_sha256(&khan::kir::lower(&old).unwrap()).is_ok());
}

#[test]
fn new_and_old_reference_recursion_reach_existing_frame_guard_and_cleanup() {
    let old = "fn recurse(n i64)->i64 effects [allocation trap nontermination-possible] {1 buffer.new let b true if {n 0 == if {b drop 0} else {n 1 - recurse let answer b drop answer}} else {b drop 0}} fn main()->i64 effects [allocation trap nontermination-possible] {60 recurse}";
    let active = "enum V {B Buffer<i64>,N i64} fn recurse(n i64)->i64 effects [allocation trap nontermination-possible] {1 buffer.new enum.new V B enum.match V {B {let b n 0 == if {b drop 0} else {n 1 - recurse let answer b drop answer}} N {}}} fn main()->i64 effects [allocation trap nontermination-possible] {60 recurse}";
    for (source, profile, count) in [
        (old, LanguageProfile::DataTypesExperiment0, 43),
        (active, LanguageProfile::ActiveVariantsExperiment0, 43),
    ] {
        let program = khan::compile_with_profile(source, &Default::default(), profile).unwrap();
        let mut trace = ResourceTrace::new(64).unwrap();
        let err = eval::execute_with_resource_trace(
            &program,
            "main",
            vec![],
            &Default::default(),
            &mut trace,
        )
        .unwrap_err();
        assert_eq!(err.code, "R101");
        assert_eq!(trace.releases(), vec![8; count]);
    }
}
