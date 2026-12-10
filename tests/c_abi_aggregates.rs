//! Copy aggregates across the generated C export ABI, checked against real
//! C and C++ compilers on the recorded host (System V x86-64 only).
#[path = "common/c_abi_harness.rs"]
mod harness;
use harness::*;
use khan::{
    Limits,
    c_abi::{Artifact, Export, Value, generate},
    check::LanguageProfile,
    compile_with_profile,
};
use std::{fs, process::Command, sync::LazyLock};
fn shapes_source() -> String {
    let mut text = shape_records();
    for shape in SHAPES {
        let name = shape.name;
        let parameters = shape
            .fields
            .iter()
            .map(|(n, t)| format!("{n} {t}"))
            .collect::<Vec<_>>()
            .join(", ");
        let pushes = shape
            .fields
            .iter()
            .map(|(n, _)| *n)
            .collect::<Vec<_>>()
            .join(" ");
        let results = shape
            .fields
            .iter()
            .map(|(_, t)| *t)
            .collect::<Vec<_>>()
            .join(",");
        let projections = shape
            .fields
            .iter()
            .map(|(n, _)| format!("v field.get {name} {n}"))
            .collect::<Vec<_>>()
            .join(" ");
        text += &format!(
            "fn id_{name}(v {name}) -> {name} effects [] {{ v }}\nfn make_{name}({parameters}) -> {name} effects [] {{ {pushes} record.new {name} }}\nfn split_{name}(v {name}) -> ({results}) effects [] {{ {projections} }}\n"
        );
    }
    text
}
fn shape_exports() -> Vec<Export> {
    SHAPES
        .iter()
        .flat_map(|s| {
            ["id", "make", "split"].map(|kind| {
                export(
                    &format!("{kind}_{}", s.name),
                    &format!("api_{kind}_{}", s.name),
                )
            })
        })
        .collect()
}
static SHAPES_ARTIFACT: LazyLock<Artifact> =
    LazyLock::new(|| generate(&checked(&shapes_source()), &shape_exports()).unwrap());
fn shape_artifact() -> &'static Artifact {
    &SHAPES_ARTIFACT
}

/// C test body for one scalar-only shape: both directions, by value, through
/// identity, construction from scalars and projection into scalars.
fn shape_body(shape: &Shape, seed: usize) -> String {
    let name = shape.name;
    let ty = format!("khan_c_{name}");
    let values = shape
        .fields
        .iter()
        .enumerate()
        .map(|(i, (_, t))| c_value(t, seed + i))
        .collect::<Vec<_>>();
    let mut text = format!("{{ {ty} v; memset(&v, 0xA5, sizeof v);\n");
    for (i, (f, _)) in shape.fields.iter().enumerate() {
        text += &format!("  v.k_{f} = {};\n", values[i]);
    }
    // identity
    text += &format!("  {ty} r = api_id_{name}(v);\n");
    for (f, _) in shape.fields {
        text += &format!("  assert(r.k_{f} == v.k_{f});\n");
    }
    // projection (argument direction independent of the result direction)
    if shape.fields.len() == 1 {
        let (f, t) = shape.fields[0];
        text += &format!(
            "  {} p0 = api_split_{name}(v);\n  assert(p0 == v.k_{f});\n",
            c_type(t)
        );
    } else {
        for (i, (_, t)) in shape.fields.iter().enumerate() {
            text += &format!("  {} p{i} = 0;\n", c_type(t));
        }
        let pointers = (0..shape.fields.len())
            .map(|i| format!("&p{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        text += &format!("  api_split_{name}(v, {pointers});\n");
        for (i, (f, _)) in shape.fields.iter().enumerate() {
            text += &format!("  assert(p{i} == v.k_{f});\n");
        }
    }
    // construction (result direction independent of the argument direction);
    // any nonzero boolean input must come back as exactly 1.
    let arguments = shape
        .fields
        .iter()
        .enumerate()
        .map(|(i, (_, t))| {
            if *t == "bool" {
                "7".to_owned()
            } else {
                values[i].clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    text += &format!("  {ty} m = api_make_{name}({arguments});\n");
    for (f, _) in shape.fields {
        text += &format!("  assert(m.k_{f} == v.k_{f});\n");
    }
    text += "}\n";
    text
}
/// The generator's layout must equal the target compiler's, asserted again here
/// with the numbers the generator published.
fn layout_body(artifact: &Artifact) -> String {
    let mut text = String::new();
    for aggregate in artifact.aggregates() {
        text += &format!(
            "assert(sizeof({0}) == {1} && offsetof({0}, k_{2}) == 0);\n",
            aggregate.name, aggregate.size, aggregate.fields[0].name
        );
        for field in &aggregate.fields {
            text += &format!(
                "assert(offsetof({}, {}) == {});\n",
                aggregate.name, field.c_name, field.offset
            );
        }
    }
    text
}

#[test]
fn published_layouts_match_every_target_compiler() {
    let artifact = shape_artifact();
    let table = artifact
        .aggregates()
        .iter()
        .map(|a| (a.name.as_str(), a.size, a.align))
        .collect::<Vec<_>>();
    for (name, size, align) in [
        ("khan_c_S4", 4, 4),
        ("khan_c_F8", 8, 4),
        ("khan_c_S16", 16, 8),
        ("khan_c_T12", 12, 4),
        ("khan_c_Mixed", 24, 8),
        ("khan_c_Pad17", 24, 8),
    ] {
        assert!(table.contains(&(name, size, align)), "{name} {table:?}");
    }
    let mixed = artifact
        .aggregates()
        .iter()
        .find(|a| a.name == "khan_c_Mixed")
        .unwrap();
    assert_eq!(
        mixed.fields.iter().map(|f| f.offset).collect::<Vec<_>>(),
        [0, 8, 16, 20]
    );
    every_caller(
        artifact,
        &format!("{}puts(\"ok\");return 0;", layout_body(artifact)),
    );
}

#[test]
fn scalar_record_shapes_round_trip_by_value_in_every_size_class() {
    let artifact = shape_artifact();
    let mut body = String::new();
    for (seed, shape) in SHAPES.iter().enumerate() {
        body += &shape_body(shape, seed);
    }
    body += "puts(\"ok\");return 0;";
    every_caller(artifact, &body);
}

#[test]
fn interfaces_publish_values_and_dependency_ordered_aggregates() {
    let artifact = shape_artifact();
    let interface = artifact
        .interfaces()
        .iter()
        .find(|i| i.symbol == "api_split_Mixed")
        .unwrap();
    assert_eq!(interface.inputs.len(), 1);
    assert_eq!(interface.outputs.len(), 4);
    let Value::Record(index) = interface.inputs[0] else {
        panic!("{interface:?}")
    };
    assert_eq!(artifact.aggregates()[index].name, "khan_c_Mixed");
    assert!(
        artifact
            .header()
            .contains("khan_c_Mixed api_id_Mixed(khan_c_Mixed k_arg0);")
    );
    assert!(artifact.header().contains(
        "void api_split_Mixed(khan_c_Mixed k_arg0, int32_t *k_out0, int64_t *k_out1, float *k_out2, uint32_t *k_out3);"
    ));
    // Classification evidence in the generated IR: coerced registers for the
    // eight/sixteen byte records, byval and sret beyond sixteen bytes.
    let ir = artifact.llvm_ir();
    assert!(
        ir.contains("define <2 x float> @api_id_F8(<2 x float> %arg0_0)"),
        "F8"
    );
    assert!(ir.contains("define i32 @api_id_S4(i32 %arg0_0)"), "S4");
    assert!(ir.contains("define i64 @api_id_S8(i64 %arg0_0)"), "S8");
    assert!(
        ir.contains("define { i64, double } @api_id_S16(i64 %arg0_0, double %arg0_1)"),
        "S16"
    );
    assert!(
        ir.contains("define { double, i64 } @api_id_R16(double %arg0_0, i64 %arg0_1)"),
        "R16"
    );
    assert!(
        ir.contains("define { double, double } @api_id_D16(double %arg0_0, double %arg0_1)"),
        "D16"
    );
    assert!(
        ir.contains("define { i64, i32 } @api_id_T12(i64 %arg0_0, i32 %arg0_1)"),
        "T12"
    );
    assert!(
        ir.contains(
            "define { <2 x float>, float } @api_id_F12(<2 x float> %arg0_0, float %arg0_1)"
        ),
        "F12"
    );
    assert!(
        ir.contains("define void @api_id_Big(ptr noalias sret({ i64, i64, i64 }) align 8 %agg.result, ptr byval({ i64, i64, i64 }) align 8 %arg0)"),
        "Big"
    );
    // The hidden result pointer carries the record's own alignment, not the
    // eight-byte alignment of memory-passed arguments.
    assert!(
        ir.contains("define void @api_id_Five(ptr noalias sret({ i32, i32, float, i32, i32 }) align 4 %agg.result, ptr byval({ i32, i32, float, i32, i32 }) align 8 %arg0)"),
        "Five"
    );
}

fn nested_source() -> &'static str {
    "record Inner { a i64, b f64 }\nrecord Outer { inner Inner, tag bool, n i32 }\nrecord Pair2 { first Inner, second Inner }\nrecord Half { x f32 }\nrecord Halves { l Half, r Half }\n\
fn id_outer(v Outer) -> Outer effects [] { v }\n\
fn make_outer(inner Inner, tag bool, n i32) -> Outer effects [] { inner tag n record.new Outer }\n\
fn split_outer(v Outer) -> (Inner, bool, i32) effects [] { v field.get Outer inner v field.get Outer tag v field.get Outer n }\n\
fn swap_pair(v Pair2) -> Pair2 effects [] { v field.get Pair2 second v field.get Pair2 first record.new Pair2 }\n\
fn id_halves(v Halves) -> Halves effects [] { v }\n\
fn sum_halves(v Halves) -> f32 effects [] { v field.get Halves l field.get Half x v field.get Halves r field.get Half x + }\n"
}
fn nested_exports() -> Vec<Export> {
    vec![
        export("id_outer", "api_id_outer"),
        export("make_outer", "api_make_outer"),
        export("split_outer", "api_split_outer"),
        export("swap_pair", "api_swap_pair"),
        export("id_halves", "api_id_halves"),
        export("sum_halves", "api_sum_halves"),
    ]
}

#[test]
fn nested_records_cross_by_value_and_through_output_pointers() {
    let artifact = generate(&checked(nested_source()), &nested_exports()).unwrap();
    let names = artifact
        .aggregates()
        .iter()
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>();
    // Children are defined before the records that contain them.
    let position = |n: &str| names.iter().position(|x| *x == n).unwrap();
    assert!(position("khan_c_Inner") < position("khan_c_Outer"));
    assert!(position("khan_c_Inner") < position("khan_c_Pair2"));
    assert!(position("khan_c_Half") < position("khan_c_Halves"));
    let outer = artifact
        .aggregates()
        .iter()
        .find(|a| a.name == "khan_c_Outer")
        .unwrap();
    assert_eq!((outer.size, outer.align), (24, 8));
    every_caller(
        &artifact,
        &format!(
            "{}\
khan_c_Inner in = {{ INT64_C(-5), 2.5 }};\n\
khan_c_Outer o = {{ in, 1, 77 }};\n\
khan_c_Outer r = api_id_outer(o);\n\
assert(r.k_inner.k_a == -5 && r.k_inner.k_b == 2.5 && r.k_tag == 1 && r.k_n == 77);\n\
khan_c_Outer m = api_make_outer(in, 9, 78);\n\
assert(m.k_inner.k_a == -5 && m.k_inner.k_b == 2.5 && m.k_tag == 1 && m.k_n == 78);\n\
khan_c_Inner si; uint32_t st = 0; int32_t sn = 0;\n\
api_split_outer(o, &si, &st, &sn);\n\
assert(si.k_a == -5 && si.k_b == 2.5 && st == 1 && sn == 77);\n\
khan_c_Inner other = {{ 11, -0.5 }};\n\
khan_c_Pair2 pair = {{ in, other }};\n\
khan_c_Pair2 swapped = api_swap_pair(pair);\n\
assert(swapped.k_first.k_a == 11 && swapped.k_first.k_b == -0.5 && swapped.k_second.k_a == -5 && swapped.k_second.k_b == 2.5);\n\
khan_c_Halves h = {{ {{ 1.5f }}, {{ 2.25f }} }};\n\
khan_c_Halves back = api_id_halves(h);\n\
assert(back.k_l.k_x == 1.5f && back.k_r.k_x == 2.25f);\n\
assert(api_sum_halves(h) == 3.75f);\n\
puts(\"ok\");return 0;",
            layout_body(&artifact)
        ),
    );
}

fn registers_source() -> &'static str {
    "record I16 { a i64, b i64 }\nrecord D16 { a f64, b f64 }\nrecord S16 { a i64, b f64 }\nrecord Big { a i64, b i64, c i64 }\nrecord F8 { a f32, b f32 }\n\
fn spill_ints(a i64, b i64, c i64, d i64, e i64, s I16, t I16, f i64) -> i64 effects [trap] {\n\
  a b + c + d + e + s field.get I16 a 3 * + s field.get I16 b 5 * + t field.get I16 a 7 * + t field.get I16 b 11 * + f 13 * +\n}\n\
fn spill_floats(a f64, b f64, c f64, d f64, e f64, f f64, g f64, h f64, s D16, z f64) -> f64 effects [] {\n\
  a b + c + d + e + f + g + h + s field.get D16 a 3.0 * + s field.get D16 b 5.0 * + z 7.0 * +\n}\n\
fn sret_then_pair(a i64, b i64, c i64, d i64, p I16, e i64) -> Big effects [] {\n\
  a b + c + d + p field.get I16 a p field.get I16 b + e record.new Big\n}\n\
fn mixed_signature(a i32, p S16, b f64, q Big, c bool, r F8) -> f64 effects [] {\n\
  a f64.cast p field.get S16 a f64.cast + p field.get S16 b + b + q field.get Big c f64.cast + c if { 100.0 } else { 0.0 } + r field.get F8 a f64.cast + r field.get F8 b f64.cast +\n}\n"
}

fn register_exports() -> Vec<Export> {
    vec![
        export("spill_ints", "api_spill_ints"),
        export("spill_floats", "api_spill_floats"),
        export("sret_then_pair", "api_sret_then_pair"),
        export("mixed_signature", "api_mixed_signature"),
    ]
}

#[test]
fn register_exhaustion_moves_whole_aggregates_to_memory_like_the_target_compiler() {
    let artifact = generate(&checked(registers_source()), &register_exports()).unwrap();
    let ir = artifact.llvm_ir();
    // Five integer registers are taken, so each two-register record is passed
    // in memory and the later scalar still receives the sixth register.
    assert!(
        ir.contains("ptr byval({ i64, i64 }) align 8 %arg5, ptr byval({ i64, i64 }) align 8 %arg6, i64 %arg7)"),
        "{ir}"
    );
    every_caller(
        &artifact,
        "khan_c_I16 s = { 2, 3 }, t = { 4, 5 };\n\
assert(api_spill_ints(1, 2, 3, 4, 5, s, t, 6) == 1 + 2 + 3 + 4 + 5 + 2 * 3 + 3 * 5 + 4 * 7 + 5 * 11 + 6 * 13);\n\
khan_c_D16 d = { 0.5, 0.25 };\n\
assert(api_spill_floats(1, 2, 3, 4, 5, 6, 7, 8, d, 9.0) == 36.0 + 0.5 * 3 + 0.25 * 5 + 9.0 * 7);\n\
khan_c_I16 p = { 10, 20 };\n\
khan_c_Big big = api_sret_then_pair(1, 2, 3, 4, p, 99);\n\
assert(big.k_a == 10 && big.k_b == 30 && big.k_c == 99);\n\
khan_c_S16 sp = { 30, 0.5 }; khan_c_Big q = { 1, 2, 40 }; khan_c_F8 f8 = { 0.5f, 0.25f };\n\
assert(api_mixed_signature(10, sp, 1.0, q, 5, f8) == 10.0 + 30 + 0.5 + 1.0 + 40 + 100.0 + 0.5 + 0.25);\n\
puts(\"ok\");return 0;",
    );
}

#[test]
fn null_aggregate_output_pointer_rejects_before_khan_runs() {
    let artifact = generate(&checked(nested_source()), &nested_exports()).unwrap();
    let dir = directory();
    write_library(&artifact, &dir);
    for (index, call) in [
        "api_split_outer(o, NULL, &t, &n);",
        "api_split_outer(o, &i, NULL, &n);",
        "api_split_outer(o, &i, &t, NULL);",
    ]
    .into_iter()
    .enumerate()
    {
        let tool = Toolchain {
            compiler: "clang",
            standard: "-std=c11",
            optimization: "-O1",
            cpp: false,
        };
        let executable = build_caller(
            &dir,
            &format!("int main(void){{khan_c_Outer o = {{{{1, 2.0}}, 1, 3}}; khan_c_Inner i; uint32_t t; int32_t n; (void)i; (void)t; (void)n; puts(\"before\"); {call} puts(\"after{index}\"); return 0;}}"),
            tool,
        )
        .unwrap_or_else(|f| panic!("{}", String::from_utf8_lossy(&f.stderr)));
        let output = Command::new(executable).output().unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"before\n");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("R107: null C ABI output pointer"),
            "{output:?}"
        );
    }
}

#[test]
fn generic_record_instances_get_distinct_deterministic_names() {
    let source = "record Box generic [T] where [T Copy] { value T }\nrecord Pair generic [T U] where [T Copy U Copy] { first T, second U }\n\
fn unwrap(b Pair[Box[i64] bool]) -> i64 effects [] { b field.get Pair[Box[i64] bool] first field.get Box[i64] value }\n\
fn rebox(b Box[f64]) -> Box[f64] effects [] { b }\n";
    let forward = generate(
        &checked(source),
        &[export("unwrap", "api_unwrap"), export("rebox", "api_rebox")],
    )
    .unwrap();
    let reverse = generate(
        &checked(source),
        &[export("rebox", "api_rebox"), export("unwrap", "api_unwrap")],
    )
    .unwrap();
    assert_eq!(forward.header(), reverse.header());
    assert_eq!(forward.llvm_ir(), reverse.llvm_ir());
    let names = forward
        .aggregates()
        .iter()
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "khan_c_Box_f64",
            "khan_c_Box_i64",
            "khan_c_Pair_Box_i64_bool"
        ]
    );
    every_caller(
        &forward,
        &format!(
            "{}\
khan_c_Pair_Box_i64_bool p = {{ {{ INT64_C(41) }}, 1 }};\n\
assert(api_unwrap(p) == 41);\n\
khan_c_Box_f64 b = {{ -0.125 }};\n\
assert(api_rebox(b).k_value == -0.125);\n\
puts(\"ok\");return 0;",
            layout_body(&forward)
        ),
    );
}

#[test]
fn header_inclusion_is_repeatable_and_conflicting_definitions_or_layouts_fail() {
    let artifact = generate(&checked(nested_source()), &nested_exports()).unwrap();
    let dir = directory();
    write_library(&artifact, &dir);
    let tool = Toolchain {
        compiler: "clang",
        standard: "-std=c11",
        optimization: "-O0",
        cpp: false,
    };
    // build_caller already includes the header twice.
    build_caller(&dir, "int main(void){return 0;}", tool).unwrap();
    // A second header from a different program that defines the same type name
    // with another layout must not be silently skipped by the include guard.
    let other = generate(
        &checked("record Inner { a i32 }\nfn id(v Inner) -> Inner effects [] { v }\n"),
        &[export("id", "other_id")],
    )
    .unwrap();
    fs::write(dir.join("other.h"), other.header()).unwrap();
    let conflict = build_caller(
        &dir,
        "#include \"other.h\"\nint main(void){return 0;}",
        tool,
    )
    .unwrap_err();
    assert!(
        String::from_utf8_lossy(&conflict.stderr)
            .contains("conflicting generated definition of khan_c_Inner"),
        "{conflict:?}"
    );
    // The layout assertions reject a header edited to disagree with the layout.
    let tampered = artifact
        .header()
        .replacen("int64_t k_a;", "int64_t k_a; int32_t extra;", 1);
    assert_ne!(tampered, artifact.header());
    fs::write(dir.join("exports.h"), tampered).unwrap();
    let layout = build_caller(&dir, "int main(void){return 0;}", tool).unwrap_err();
    assert!(
        String::from_utf8_lossy(&layout.stderr).contains("Khan C layout of khan_c_Inner"),
        "{layout:?}"
    );
}

#[test]
fn owning_empty_and_unsupported_aggregates_are_rejected_explicitly() {
    let owning = checked(
        "record Own { b Buffer<i64> }\nrecord Plain { a i64 }\nfn id(take o Own) -> Own effects [] { o }\nfn plain(p Plain) -> Plain effects [] { p }\nfn scalar() -> i64 effects [] { 7 }\n",
    );
    // An owning record anywhere in the program refuses every export, including
    // exports whose own signatures are Copy or scalar.
    for function in ["id", "plain", "scalar"] {
        let error = generate(&owning, &[export(function, "api_own")]).unwrap_err();
        assert_eq!(error.code, "C003", "{function}: {error:?}");
        assert!(
            error.message.contains("owning or resource records"),
            "{error:?}"
        );
    }
    let empty = checked(
        "record Empty {}\nrecord One { a i64 }\nfn make() -> Empty effects [] { record.new Empty }\nfn one() -> One effects [] { 1 record.new One }\n",
    );
    let error = generate(&empty, &[export("make", "api_make")]).unwrap_err();
    assert_eq!(error.code, "C003");
    assert!(error.message.contains("no portable C layout"), "{error:?}");
    // Unused empty records do not block a sound export.
    assert!(generate(&empty, &[export("one", "api_one")]).is_ok());
    // Generated type names are reserved from export symbols.
    for symbol in ["khan_c_One", "khan_c_x"] {
        assert_eq!(
            generate(&empty, &[export("one", symbol)]).unwrap_err().code,
            "C002",
            "{symbol}"
        );
    }
    // Other data profiles keep their whole-program refusal.
    let text = compile_with_profile(
        "fn id(x i64) -> i64 effects [] { x }",
        &Limits::default(),
        LanguageProfile::TextBytesExperiment0,
    )
    .unwrap();
    assert_eq!(
        generate(&text, &[export("id", "api_id")]).unwrap_err().code,
        "C003"
    );
}

#[test]
fn field_names_without_a_c_spelling_and_giant_records_are_refused() {
    let tagged =
        checked("record Tagged { _hidden i64 }\nfn id(v Tagged) -> Tagged effects [] { v }\n");
    let error = generate(&tagged, &[export("id", "api_id")]).unwrap_err();
    assert_eq!(error.code, "C003", "{error:?}");
    assert!(error.message.contains("_hidden"), "{error:?}");
    // Each level quadruples the by-value size; level 8 reaches 2 MiB, past the
    // 1 MiB aggregate budget, before the native emitter is consulted.
    let mut source = String::from("record L0 { a i64, b i64, c i64, d i64 }\n");
    for level in 1..=9 {
        let previous = level - 1;
        source += &format!(
            "record L{level} {{ a L{previous}, b L{previous}, c L{previous}, d L{previous} }}\n"
        );
    }
    source += "fn id(v L9) -> L9 effects [] { v }\n";
    let error = generate(&checked(&source), &[export("id", "api_id")]).unwrap_err();
    assert_eq!(error.code, "C004", "{error:?}");
    assert!(error.message.contains("size budget"), "{error:?}");
}

#[test]
fn noncanonical_boolean_members_normalize_in_both_directions() {
    every_caller(
        shape_artifact(),
        "khan_c_Flags v; memset(&v, 0, sizeof v); v.k_a = 5; v.k_b = 0;\n\
khan_c_Flags r = api_id_Flags(v);\n\
assert(r.k_a == 1 && r.k_b == 0);\n\
uint32_t a = 9, b = 9;\n\
api_split_Flags(v, &a, &b);\n\
assert(a == 1 && b == 0);\n\
khan_c_Flags m = api_make_Flags(0xFFFFFFFFu, 3);\n\
assert(m.k_a == 1 && m.k_b == 1);\n\
khan_c_B4 s; s.k_a = 0x80000000u;\n\
assert(api_id_B4(s).k_a == 1 && api_split_B4(s) == 1);\n\
puts(\"ok\");return 0;",
    );
}

#[test]
fn command_line_emits_the_same_aggregate_artifacts_as_the_library() {
    let dir = directory();
    let text = "record P { a i64, b f64 }\nfn id(v P) -> P effects [] { v }\nfn sum(v P) -> f64 effects [] { v field.get P a f64.cast v field.get P b + }\n";
    let source = dir.join("agg.kh");
    fs::write(&source, text).unwrap();
    let header = dir.join("exports.h");
    let llvm = dir.join("library.ll");
    for (emit, output) in [("c-header", &header), ("c-llvm", &llvm)] {
        run(Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("build")
            .arg(&source)
            .args([
                "--language-profile",
                "data-types-experiment-0",
                "--emit",
                emit,
            ])
            .args(["--export", "id=cli_id", "--export", "sum=cli_sum", "-o"])
            .arg(output));
    }
    let artifact = generate(
        &checked(text),
        &[export("id", "cli_id"), export("sum", "cli_sum")],
    )
    .unwrap();
    assert_eq!(fs::read_to_string(&header).unwrap(), artifact.header());
    assert_eq!(fs::read_to_string(&llvm).unwrap(), artifact.llvm_ir());
    assemble_library(&dir);
    let tool = Toolchain {
        compiler: "clang",
        standard: "-std=c11",
        optimization: "-O2",
        cpp: false,
    };
    let executable = build_caller(
        &dir,
        "int main(void){ khan_c_P p = { 7, 0.5 }; khan_c_P q = cli_id(p); assert(q.k_a == 7 && q.k_b == 0.5); assert(cli_sum(p) == 7.5); puts(\"ok\"); return 0; }",
        tool,
    )
    .unwrap_or_else(|f| panic!("{}", String::from_utf8_lossy(&f.stderr)));
    assert_eq!(run(&mut Command::new(executable)).stdout, b"ok\n");
}

/// Normalized LLVM signature: result type and one entry per parameter, with
/// attributes that do not affect register assignment dropped and the memory
/// conventions reduced to their kind and alignment.
type Signature = (String, Vec<String>);

fn split_top_level(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let (mut depth, mut current) = (0i32, String::new());
    for ch in text.chars() {
        match ch {
            '<' | '{' | '(' => depth += 1,
            '>' | '}' | ')' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(std::mem::take(&mut current));
                continue;
            }
            _ => {}
        }
        current.push(ch);
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    parts
}
fn alignment(text: &str) -> &str {
    let rest = text.split("align ").nth(1).expect("alignment");
    rest.split(|c: char| !c.is_ascii_digit()).next().unwrap()
}
fn normalized_words(text: &str) -> String {
    text.split_whitespace()
        .filter(|word| {
            !matches!(
                *word,
                "noundef" | "signext" | "zeroext" | "dso_local" | "nonnull" | "internal"
            ) && !word.starts_with('%')
                && !word.starts_with('#')
        })
        .collect::<Vec<_>>()
        .join(" ")
}
fn lowered(ir: &str) -> std::collections::BTreeMap<String, Signature> {
    let mut found = std::collections::BTreeMap::new();
    for line in ir.lines().filter(|l| l.starts_with("define ")) {
        let Some((head, rest)) = line.split_once(" @") else {
            continue;
        };
        let Some((name, rest)) = rest.split_once('(') else {
            continue;
        };
        if !name.starts_with("api_") && !name.starts_with("cli_") {
            continue;
        }
        let params = rest.rsplit_once(')').expect("parameter list").0;
        let result = normalized_words(head.trim_start_matches("define "));
        let params = split_top_level(params)
            .iter()
            .map(|p| {
                if p.contains("sret(") {
                    format!("sret align {}", alignment(p))
                } else if p.contains("byval(") {
                    format!("byval align {}", alignment(p))
                } else {
                    let word = normalized_words(p);
                    // Output pointers: clang adds pointer-only attributes.
                    if word.starts_with("ptr") {
                        "ptr".to_owned()
                    } else {
                        word
                    }
                }
            })
            .collect();
        found.insert(name.to_owned(), (result, params));
    }
    found
}
/// The target compiler's own lowering of every generated prototype, compiled
/// from definitions derived from the generated header, must equal the wrapper
/// signatures the generator emitted.
fn assert_lowering_matches(artifact: &Artifact) -> usize {
    let dir = directory();
    let mut stubs = String::from("#include \"exports.h\"\n#include <string.h>\n");
    for line in artifact.header().lines() {
        let Some(prototype) = line.strip_suffix(");") else {
            continue;
        };
        if !prototype.contains(" api_") && !prototype.contains(" cli_") {
            continue;
        }
        let result = prototype.split(" api_").next().unwrap();
        let body = if result == "void" {
            "{}".to_owned()
        } else {
            format!("{{ {result} r; memset(&r, 0, sizeof r); return r; }}")
        };
        stubs += &format!("{prototype}) {body}\n");
    }
    fs::write(dir.join("exports.h"), artifact.header()).unwrap();
    fs::write(dir.join("stubs.c"), stubs).unwrap();
    run(Command::new("clang")
        .args(["-std=c11", "-O0", "-S", "-emit-llvm", "-o"])
        .arg(dir.join("stubs.ll"))
        .arg(dir.join("stubs.c")));
    let reference = lowered(&fs::read_to_string(dir.join("stubs.ll")).unwrap());
    let generated = lowered(artifact.llvm_ir());
    assert_eq!(
        generated.len(),
        artifact.interfaces().len(),
        "{generated:?}"
    );
    for (symbol, signature) in &generated {
        assert_eq!(
            Some(signature),
            reference.get(symbol),
            "{symbol}: generated wrapper differs from the target compiler lowering"
        );
    }
    generated.len()
}

#[test]
fn generated_wrapper_signatures_equal_the_target_compiler_lowering() {
    let shapes = assert_lowering_matches(shape_artifact());
    assert_eq!(shapes, SHAPES.len() * 3);
    let nested = generate(&checked(nested_source()), &nested_exports()).unwrap();
    assert_eq!(assert_lowering_matches(&nested), 6);
    let registers = generate(&checked(registers_source()), &register_exports()).unwrap();
    assert_eq!(assert_lowering_matches(&registers), 4);
}
