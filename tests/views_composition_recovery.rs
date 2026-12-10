use khan::{
    check::LanguageProfile as P,
    eval::{self, ResourceTrace, RunLimits, Value},
};

const TYPES: &str = "enum Inner generic[T] where[T Copy]{TextCase Text,Meta T} enum Outer generic[T] where[T Copy]{Wrapped Inner[T],Meta T}";
fn compile(source: &str) -> khan::CheckedProgram {
    khan::compile_with_profile(source, &Default::default(), P::TextViewsVariantsExperiment0)
        .unwrap()
}

#[test]
fn large_generic_nested_payload_view_cannot_be_an_implicit_copy() {
    let text = "a".repeat(4096) + "İ😀";
    let source = format!(
        "{TYPES} word use generic[T] where[T Copy][Outer[T] -- i64] effects[allocation trap]{{enum.match Outer[T]{{Wrapped{{enum.match Inner[T]{{TextCase{{0 4096 text.slice.with {{text.scalars}}}} Meta{{drop 0}}}}}} Meta{{drop 0}}}}}} fn main()->i64 effects[allocation trap]{{\"{text}\" enum.new Inner[bool] TextCase enum.new Outer[bool] Wrapped generic.call use[bool]}}"
    );
    let limits = RunLimits {
        max_heap_bytes: 6000,
        ..Default::default()
    };
    let mut trace = ResourceTrace::new(8).unwrap();
    assert_eq!(
        eval::execute_with_resource_trace(&compile(&source), "main", vec![], &limits, &mut trace)
            .unwrap()
            .values,
        vec![Value::I64(4096)]
    );
    assert_eq!(trace.releases(), &[4294]);
    let copy = source.replace(
        "text.slice.with {text.scalars}",
        "text.slice.copy text.scalars",
    );
    assert_eq!(
        eval::execute(&compile(&copy), "main", vec![], &limits)
            .unwrap_err()
            .code,
        "R105"
    );
}

#[test]
fn generic_nested_match_enters_recursive_borrow_on_normal_test_thread() {
    let source = format!(
        "{TYPES} fn recurse(n i64,in t Text)->i64 effects[trap nontermination-possible]{{n 0 > if{{t 0 1 text.slice.with {{n 1 - swap recurse}}}}else{{t text.len}}}} word use generic[T] where[T Copy][Outer[T] -- i64] effects[trap nontermination-possible]{{enum.match Outer[T]{{Wrapped{{enum.match Inner[T]{{TextCase{{60 swap recurse}} Meta{{drop 0}}}}}} Meta{{drop 0}}}}}} fn main()->i64 effects[allocation trap nontermination-possible]{{\"x\" enum.new Inner[bool] TextCase enum.new Outer[bool] Wrapped generic.call use[bool]}}"
    );
    let p = compile(&source);
    for (limits, code) in [
        (RunLimits::default(), "R101"),
        (
            RunLimits {
                max_stack_values: 8,
                ..Default::default()
            },
            "R105",
        ),
    ] {
        let mut trace = ResourceTrace::new(8).unwrap();
        assert_eq!(
            eval::execute_with_resource_trace(&p, "main", vec![], &limits, &mut trace)
                .unwrap_err()
                .code,
            code
        );
        assert_eq!(trace.releases(), &[193]);
    }
}

#[test]
fn matched_view_work_is_extent_bounded_and_output_quota_is_cumulative() {
    let text = "a".repeat(4096) + "😀";
    let source = format!(
        "enum U{{T Text,N i64}} fn read(take u U)->i64 effects[trap]{{u enum.match U{{T{{4096 4100 text.slice.with {{text.scalars}}}} N{{}}}}}} fn main()->i64 effects[allocation trap]{{\"{text}\" enum.new U T read}}"
    );
    let limits = RunLimits {
        max_steps: 4300,
        ..Default::default()
    };
    assert_eq!(
        eval::execute(&compile(&source), "main", vec![], &limits)
            .unwrap()
            .values,
        vec![Value::I64(1)]
    );
    let whole = source.replace("4096 4100 text.slice.with {text.scalars}", "text.scalars");
    assert_eq!(
        eval::execute(&compile(&whole), "main", vec![], &limits)
            .unwrap_err()
            .code,
        "R100"
    );
    let p = compile(
        "enum U{T Text,N i64} fn read(take u U) effects[trap host-io]{u enum.match U{T{let t t 6 7 text.slice.with {text.print} t 6 7 text.slice.with {text.print}} N{drop}}} fn main() effects[allocation trap host-io]{\"prefix\\0suffix\" enum.new U T read}",
    );
    let mut output = Vec::new();
    assert_eq!(
        eval::execute_with_writer(
            &p,
            "main",
            vec![],
            &RunLimits {
                max_output_bytes: 1,
                ..Default::default()
            },
            &mut output
        )
        .unwrap_err()
        .code,
        "R104"
    );
    assert_eq!(output, b"\0");
}

#[test]
fn active_payload_view_keeps_utf8_boundary_diagnostics_and_original_cleanup() {
    for (start, end, code) in [
        (1, 2, "TX103"),
        (2, 5, "TX103"),
        (-1, 6, "TX101"),
        (6, 2, "TX101"),
        (0, 7, "TX101"),
    ] {
        let source = format!(
            "enum U{{T Text,N i64}} fn read(take u U)->i64 effects[trap]{{u enum.match U{{T{{{start} {end} text.slice.with {{text.len}}}} N{{}}}}}} fn main()->i64 effects[allocation trap]{{\"İ😀\" enum.new U T read}}"
        );
        let mut trace = ResourceTrace::new(8).unwrap();
        assert_eq!(
            eval::execute_with_resource_trace(
                &compile(&source),
                "main",
                vec![],
                &Default::default(),
                &mut trace
            )
            .unwrap_err()
            .code,
            code
        );
        assert_eq!(trace.releases(), &[198]);
    }
}

#[test]
fn old_component_dotted_names_preserve_user_namespace() {
    for profile in [
        P::DataTypesExperiment0,
        P::TextBytesExperiment0,
        P::ActiveVariantsExperiment0,
        P::TextVariantsExperiment0,
    ] {
        let p = khan::compile_with_profile("fn text.slice.with()->i64 effects[]{41} fn bytes.slice.with()->i64 effects[]{1} fn main()->i64 effects[trap]{text.slice.with bytes.slice.with +}", &Default::default(), profile).unwrap();
        assert_eq!(
            eval::execute(&p, "main", vec![], &Default::default())
                .unwrap()
                .values,
            vec![Value::I64(42)]
        );
    }
}

#[test]
fn nested_active_view_raw_region_end_mutants_have_no_authority() {
    use khan::kir::InstructionKind as I;
    let p = compile(
        "enum U{T Text,N i64} fn read(take u U)->i64 effects[trap]{u enum.match U{T{0 4 text.slice.with {0 4 text.slice.with {text.len}}} N{}}} fn main()->i64 effects[allocation trap]{\"😀\" enum.new U T read}",
    );
    let raw = khan::kir::lower(&p).unwrap().into_program();
    for mutation in 0..3 {
        let mut wrong = raw.clone();
        let block = wrong
            .functions
            .iter_mut()
            .flat_map(|f| &mut f.blocks)
            .find(|b| {
                b.instructions
                    .iter()
                    .filter(|i| matches!(i.kind, I::OctetProjectEnd { .. }))
                    .count()
                    == 2
            })
            .unwrap();
        let begins: Vec<_> = block
            .instructions
            .iter()
            .filter_map(|i| match i.kind {
                I::OctetProjectBegin {
                    output,
                    input,
                    region,
                    ..
                } => Some((output, input, region)),
                _ => None,
            })
            .collect();
        let ends: Vec<_> = block
            .instructions
            .iter()
            .enumerate()
            .filter_map(|(n, i)| matches!(i.kind, I::OctetProjectEnd { .. }).then_some(n))
            .collect();
        match mutation {
            0 => block.instructions.swap(ends[0], ends[1]),
            1 => {
                block.instructions[ends[0]].kind = I::OctetProjectEnd {
                    projection: begins[0].1,
                    region: begins[0].2,
                }
            }
            2 => {
                block.instructions[ends[0]].kind = I::OwnerDrop {
                    owner: begins[1].0,
                    conditional: false,
                }
            }
            _ => unreachable!(),
        }
        assert!(
            khan::kir::verify(wrong, &Default::default()).is_err(),
            "mutation {mutation}"
        );
    }
}

#[test]
fn imported_generic_nested_views_keep_existing_cross_source_contract_closed() {
    use khan::modules::{ModuleLimits, ModuleSource, compile_package};
    use std::collections::BTreeMap;
    let root = ModuleSource {
        id: "a-root".into(), name: "root".into(),
        text: "module root; use lib as l; fn main() effects[allocation trap host-io]{true l.make generic.call l.read[bool] println false l.make generic.call l.read[bool] println}".into(),
        imports: BTreeMap::from([("lib".into(), "z-library".into())]),
    };
    let library = ModuleSource {
        id: "z-library".into(), name: "lib".into(),
        text: "module lib; enum Inner generic[T] where[T Copy]{T Text,B Bytes,M T} pub enum Outer generic[T] where[T Copy]{Wrapped Inner[T],Meta T} pub fn make(flag bool)->Outer[bool] effects[allocation trap]{flag if{\"İ😀\" enum.new Inner[bool] T}else{b\"\\xff\\0\" enum.new Inner[bool] B} enum.new Outer[bool] Wrapped} pub word read generic[T] where[T Copy][Outer[T] -- i64] effects[trap]{enum.match Outer[T]{Wrapped{enum.match Inner[T]{T{2 6 text.slice.with {text.scalars}} B{0 1 bytes.slice.with {0 bytes.get}} M{drop 0}}} Meta{drop 0}}}".into(),
        imports: BTreeMap::new(),
    };
    let error = compile_package(
        "a-root",
        &[root, library],
        &ModuleLimits {
            language_profile: P::TextViewsVariantsExperiment0,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(error.diagnostic.code, "M003");
    assert_eq!(error.source_id.as_deref(), Some("z-library"));
    assert!(
        error
            .diagnostic
            .message
            .contains("distinct module/package contract")
    );
}

#[test]
fn combined_empty_raw_retag_cannot_gain_view_artifact_or_jit_authority() {
    let jit = khan::jit::ScalarJit::load_pinned_local_llvm().unwrap();
    for source in [
        "fn main() effects[]{}",
        "enum U{T Text,N i64} fn main() effects[]{}",
    ] {
        let p = compile(source);
        assert_eq!(jit.compile(&p, "main").err().unwrap().code, "J002");
        assert_eq!(
            khan::native::emit_checked_llvm(&p, "main")
                .unwrap_err()
                .code,
            "J002"
        );
        let original = khan::kir::lower(&p).unwrap().into_program();
        for profile in [
            P::TextViewsVariantsExperiment0,
            P::TextViewsExperiment0,
            P::TextVariantsExperiment0,
        ] {
            let mut raw = original.clone();
            raw.profile = profile;
            if let Ok(ir) = khan::kir::verify(raw, &Default::default()) {
                assert!(khan::native::emit_verified_llvm(&ir, Some("main")).is_err());
                assert!(khan::native::emit_text_wasm_llvm(&ir, &["main".into()]).is_err());
                assert!(khan::c_abi::generate_verified(&ir, &[]).is_err());
                assert!(khan::mlir::emit(&ir).is_err());
            }
        }
    }
}
