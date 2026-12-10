use khan::{
    check::LanguageProfile as P,
    eval::{self, ResourceTrace, RunLimits, Value},
};

fn compile(source: &str) -> khan::CheckedProgram {
    khan::compile_with_profile(source, &Default::default(), P::TextViewsVariantsExperiment0)
        .unwrap()
}

const TYPES: &str = "record Payload {t Text,b Bytes,n i64} enum Inner generic[T] where[T Copy]{Owned Payload,Meta T} enum Outer generic[T] where[T Copy]{Wrapped Inner[T],Meta T}";
const MAKE: &str = "fn make(flag bool)->Outer[bool] effects[allocation trap]{flag if{\"A😀İ\\0Z\" b\"\\xff\\0Q\" 41 record.new Payload enum.new Inner[bool] Owned}else{false enum.new Inner[bool] Meta} enum.new Outer[bool] Wrapped}";
const CONSUME: &str = "fn inspect(in v Text)->i64 effects[trap]{v text.len v 0 text.scalar +} word consume generic[T] where[T Copy][Outer[T] -- i64] effects[trap]{enum.match Outer[T]{Meta{drop 0} Wrapped{enum.match Inner[T]{Meta{drop 0} Owned{let p p field.with Payload t in{5 8 text.slice.with{inspect}} p field.with Payload b in{1 3 bytes.slice.with{bytes.len}} + p field.get Payload n + p drop}}}}}";

#[test]
fn unknown_nested_generic_payload_views_preserve_origin_and_independent_field_loans() {
    // Bytes5..8 are dotted-I plus NUL: byte length3, first scalar304.
    // The independent Bytes view is NUL,Q: length2. Marker41 =>350.
    let source = format!(
        "{TYPES} {MAKE} {CONSUME} fn main()->(i64,i64) effects[allocation trap]{{true make generic.call consume[bool] false make generic.call consume[bool]}}"
    );
    let mut trace = ResourceTrace::new(8).unwrap();
    let result = eval::execute_with_resource_trace(
        &compile(&source),
        "main",
        vec![],
        &RunLimits::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(result.values, vec![Value::I64(350), Value::I64(0)]);
    assert_eq!(trace.releases(), &[195, 201]);
}

#[test]
fn disjoint_loan_does_not_authorize_overlapping_origin_replacement_inside_a_view() {
    let bad = CONSUME.replace("inspect}", "text.len drop p field.take Payload t drop 0}");
    let source = format!("{TYPES} {MAKE} {bad} fn main() effects[]{{}}");
    let error = khan::compile_with_profile(
        &source,
        &Default::default(),
        P::TextViewsVariantsExperiment0,
    )
    .unwrap_err();
    assert_eq!(error.code, "O101", "{error:?}");
}

#[test]
fn nested_view_trap_releases_payload_leaves_once_in_original_reverse_order() {
    let source = format!(
        "{TYPES} {MAKE} fn consume(take e Outer[bool])->i64 effects[trap]{{e enum.match Outer[bool]{{Meta{{drop 0}} Wrapped{{enum.match Inner[bool]{{Meta{{drop 0}} Owned{{let p p field.with Payload t in{{5 8 text.slice.with{{trap}}}} 0}}}}}}}}}} fn main()->i64 effects[allocation trap]{{true make consume}}"
    );
    let mut trace = ResourceTrace::new(8).unwrap();
    let error = eval::execute_with_resource_trace(
        &compile(&source),
        "main",
        vec![],
        &RunLimits::default(),
        &mut trace,
    )
    .unwrap_err();
    assert_eq!(error.code, "R012");
    assert_eq!(trace.releases(), &[195, 201]);
}

#[test]
fn repeated_unknown_generic_payloads_restore_loans_and_do_not_reuse_active_tags() {
    let source = format!(
        "{TYPES} {MAKE} {CONSUME} fn main()->(i64,i64,i64,i64) effects[allocation trap]{{true make generic.call consume[bool] false make generic.call consume[bool] true make generic.call consume[bool] false make generic.call consume[bool]}}"
    );
    let p = compile(&source);
    let mut trace = ResourceTrace::new(8).unwrap();
    let result =
        eval::execute_with_resource_trace(&p, "main", vec![], &RunLimits::default(), &mut trace)
            .unwrap();
    assert_eq!(
        result.values,
        vec![
            Value::I64(350),
            Value::I64(0),
            Value::I64(350),
            Value::I64(0)
        ]
    );
    assert_eq!(trace.releases(), &[195, 201, 195, 201]);
}

#[test]
fn nested_generic_view_loans_end_before_explicit_origin_take_and_decoding() {
    let consume = CONSUME.replace(
        "p field.get Payload n + p drop",
        "p field.take Payload t text.encode bytes.len + p drop",
    );
    let source = format!(
        "{TYPES} {MAKE} {consume} fn main()->i64 effects[allocation trap]{{true make generic.call consume[bool]}}"
    );
    // 307 from Text extent,2 from Bytes extent,9 from the complete UTF-8 origin.
    let p = compile(&source);
    let mut trace = ResourceTrace::new(8).unwrap();
    let result =
        eval::execute_with_resource_trace(&p, "main", vec![], &RunLimits::default(), &mut trace)
            .unwrap();
    assert_eq!(result.values, vec![Value::I64(318)]);
    // Encoding transfers the original owner without allocating another payload.
    assert_eq!(trace.releases(), &[201, 195]);
}
