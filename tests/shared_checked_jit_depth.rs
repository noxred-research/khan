#![cfg(all(
    target_arch = "x86_64",
    target_os = "linux",
    target_env = "gnu",
    target_has_atomic = "ptr"
))]

use khan::{
    CheckedProgram,
    check::LanguageProfile,
    eval::{RunLimits, Value},
    jit::{NativeRunError, NativeRunResult, ScalarJit},
    modules::{ModuleLimits, ModuleSource, compile_package},
    source::Span,
};

fn checked(source: &str) -> CheckedProgram {
    khan::generics::compile_with_profile(
        source,
        &Default::default(),
        &Default::default(),
        LanguageProfile::SharedOwnershipExperiment0,
    )
    .unwrap()
}

fn depth_limit(depth: usize) -> RunLimits {
    RunLimits {
        max_call_depth: depth,
        ..Default::default()
    }
}

fn operation_span(source: &str, context: &str, operation: &str) -> Span {
    assert_eq!(source.matches(context).count(), 1);
    let start = source.find(context).unwrap() + context.rfind(operation).unwrap();
    let span = Span::new(start, start + operation.len());
    assert_eq!(&source[span.start..span.end], operation);
    span
}

fn clean_error(error: &NativeRunError, code: &str) {
    assert_eq!(error.diagnostic.code, code);
    assert_eq!(error.output, "");
    assert_eq!(error.live_buffer_handles, 0);
    assert_eq!(error.live_buffer_bytes, 0);
    assert!(!error.cleanup_trace_truncated);
}

fn clean_result(result: &NativeRunResult, expected: i64) {
    assert_eq!(result.values, [Value::I64(expected)]);
    assert_eq!(result.output, "");
    assert_eq!(result.live_buffer_handles, 0);
    assert_eq!(result.live_buffer_bytes, 0);
    assert!(!result.cleanup_trace_truncated);
    assert!(!result.released_bytes.is_empty());
}

#[test]
fn actual_orc_shared_external_entry_reserves_exactly_one_frame() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for family in ["local", "atomic"] {
        let program = checked(&format!(
            r#"
            fn main()->i64 effects [allocation trap] {{
                42 {family}.shared.new[i64] let owner
                owner {family}.shared.payload[i64]
                owner {family}.shared.drop[i64]
            }}
            "#
        ));
        let entry_span = program.program().functions[0].span;
        let function = jit.compile(&program, "main").unwrap();
        for _ in 0..2 {
            let error = function.run(&[], &depth_limit(0)).unwrap_err();
            clean_error(&error, "R101");
            assert_eq!(error.diagnostic.span, entry_span);
            assert!(error.released_bytes.is_empty());
            let result = function.run(&[], &depth_limit(1)).unwrap();
            clean_result(&result, 42);
        }
    }
}

#[test]
fn actual_orc_nested_shared_recursion_reports_denied_call_and_reuses_depth_slots() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let source = format!(
            r#"
            fn descend(n i64, in owner {strong}[i64])->i64 effects [nontermination-possible] {{
                n 0 == if {{owner {family}.shared.payload[i64]}}
                else {{n 1 - owner relay}}
            }}
            fn relay(n i64, in owner {strong}[i64])->i64 effects [nontermination-possible] {{
                n owner descend
            }}
            fn main(n i64)->i64 effects [allocation trap nontermination-possible] {{
                7 {family}.shared.new[i64] let owner
                n owner descend let first
                n owner descend first +
                owner {family}.shared.drop[i64]
            }}
            "#
        );
        let root_call = operation_span(&source, "n owner descend let first", "descend");
        let descend_call = operation_span(&source, "n 1 - owner relay", "relay");
        let relay_call = operation_span(&source, "n owner descend\n", "descend");
        let function = jit.compile(&checked(&source), "main").unwrap();
        // main, descend(2), relay(1), descend(1), relay(0), descend(0).
        // The second sibling call must reuse every slot released by the first.
        let result = function.run(&[Value::I64(2)], &depth_limit(6)).unwrap();
        clean_result(&result, 14);
        for (depth, span) in [
            (1, root_call),
            (2, descend_call),
            (3, relay_call),
            (4, descend_call),
            (5, relay_call),
        ] {
            let error = function
                .run(&[Value::I64(2)], &depth_limit(depth))
                .unwrap_err();
            clean_error(&error, "R101");
            assert_eq!(error.diagnostic.span, span, "depth {depth}");
            assert!(!error.released_bytes.is_empty());
            let result = function.run(&[Value::I64(2)], &depth_limit(6)).unwrap();
            clean_result(&result, 14);
        }
    }
}

#[test]
fn actual_orc_shared_package_depth_uses_imported_caller_not_callee_declaration() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let base = format!(
            r#"module base;
            # Keep the callee declaration distinct from either caller operation.
            pub fn read(in owner {strong}[i64], fail bool)->i64 effects [trap] {{
                fail if {{trap}}
                owner {family}.shared.payload[i64]
            }}
            "#
        );
        let bridge = format!(
            r#"module bridge; use base as b;
            pub fn relay(fail bool)->i64 effects [allocation trap] {{
                42 {family}.shared.new[i64] let owner
                owner fail b.read let read_value
                owner {family}.shared.drop[i64]
                read_value
            }}
            "#
        );
        let root = r#"module root; use bridge as b;
            pub fn answer(fail bool)->i64 effects [allocation trap] {fail b.relay}
            fn main() effects [] {}
            "#;
        let root_call = operation_span(root, "fail b.relay", "b.relay");
        let imported_call = operation_span(&bridge, "owner fail b.read", "b.read");
        let callee_trap = operation_span(&base, "{trap}", "trap");
        let package = compile_package(
            "z-root.kh",
            &[
                ModuleSource {
                    id: "a-base.kh".into(),
                    name: "base".into(),
                    text: base,
                    imports: Default::default(),
                },
                ModuleSource {
                    id: "m-bridge.kh".into(),
                    name: "bridge".into(),
                    text: bridge,
                    imports: [("base".into(), "a-base.kh".into())].into_iter().collect(),
                },
                ModuleSource {
                    id: "z-root.kh".into(),
                    name: "root".into(),
                    text: root.into(),
                    imports: [("bridge".into(), "m-bridge.kh".into())]
                        .into_iter()
                        .collect(),
                },
            ],
            &ModuleLimits {
                language_profile: LanguageProfile::SharedOwnershipExperiment0,
                ..Default::default()
            },
        )
        .unwrap();
        let function = jit.compile_package(&package, "answer").unwrap();
        for (depth, source_id, span) in [
            (1, "z-root.kh", root_call),
            (2, "m-bridge.kh", imported_call),
        ] {
            let error = function
                .run(&[Value::Bool(false)], &depth_limit(depth))
                .unwrap_err();
            clean_error(&error, "R101");
            assert_eq!(error.source_id.as_deref(), Some(source_id));
            assert_eq!(error.diagnostic.span, span);
            if depth == 2 {
                assert!(!error.released_bytes.is_empty());
            }
            let result = function
                .run(&[Value::Bool(false)], &depth_limit(3))
                .unwrap();
            clean_result(&result, 42);
        }
        // Successful entry must restore the callee's own operation mapping.
        // A nonreturning child must unwind its caller-owned reservation once.
        let error = function
            .run(&[Value::Bool(true)], &depth_limit(3))
            .unwrap_err();
        clean_error(&error, "R012");
        assert_eq!(error.source_id.as_deref(), Some("a-base.kh"));
        assert_eq!(error.diagnostic.span, callee_trap);
        assert!(!error.released_bytes.is_empty());
        let result = function
            .run(&[Value::Bool(false)], &depth_limit(3))
            .unwrap();
        clean_result(&result, 42);
    }
}
