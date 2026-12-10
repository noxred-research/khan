//! Copy aggregates imported from C: Khan calls real C functions that take and
//! return records by value, under the System V x86-64 convention, with the C
//! side compiled by clang, gcc, clang++ and g++.
#[path = "common/c_abi_harness.rs"]
mod harness;
use harness::*;
use khan::{
    c_abi::{Artifact, Value, generate},
    kir,
};
use std::sync::LazyLock;

/// Foreign effect row of the wrapper functions; the checker requires every
/// function to declare what an unsafe call may do.
const EFFECTS: &str =
    "effects [allocation trap nontermination-possible host-io device-launch unsafe-contract]";

fn names(shape: &Shape) -> (Vec<String>, Vec<String>, String) {
    let params = shape
        .fields
        .iter()
        .map(|(n, t)| format!("{n} {t}"))
        .collect::<Vec<_>>();
    let pushes = shape.fields.iter().map(|(n, _)| (*n).to_owned()).collect();
    let results = shape
        .fields
        .iter()
        .map(|(_, t)| (*t).to_owned())
        .collect::<Vec<_>>()
        .join(", ");
    (params, pushes, results)
}
fn shapes_source() -> String {
    let mut text = shape_records();
    for shape in SHAPES {
        let name = shape.name;
        let (params, pushes, results) = names(shape);
        let params = params.join(", ");
        let pushes = pushes.join(" ");
        text += &format!(
            "extern c fn c_bump_{name}(v {name}) -> {name};\nextern c fn c_make_{name}({params}) -> {name};\nextern c fn c_split_{name}(v {name}) -> ({results});\n\
fn via_bump_{name}(v {name}) -> {name} {EFFECTS} {{ v unsafe.call c_bump_{name} }}\n\
fn via_make_{name}({params}) -> {name} {EFFECTS} {{ {pushes} unsafe.call c_make_{name} }}\n\
fn via_split_{name}(v {name}) -> ({results}) {EFFECTS} {{ v unsafe.call c_split_{name} }}\n"
        );
    }
    text
}
fn shape_exports() -> Vec<khan::c_abi::Export> {
    SHAPES
        .iter()
        .flat_map(|s| {
            ["bump", "make", "split"].map(|kind| {
                export(
                    &format!("via_{kind}_{}", s.name),
                    &format!("api_via_{kind}_{}", s.name),
                )
            })
        })
        .collect()
}
static SHAPES_ARTIFACT: LazyLock<Artifact> =
    LazyLock::new(|| generate(&checked(&shapes_source()), &shape_exports()).unwrap());

fn bumped(khan: &str, expression: &str) -> String {
    match khan {
        "i32" => format!("(int32_t)({expression} + 1)"),
        "i64" => format!("(int64_t)({expression} + 1)"),
        "f32" => format!("({expression} + 1.0f)"),
        "f64" => format!("({expression} + 1.0)"),
        "bool" => format!("(uint32_t)!{expression}"),
        other => panic!("{other}"),
    }
}
/// The C implementations of one shape's imports. `make` stores 5 in boolean
/// members: Khan must read any nonzero value as true.
fn implementations(shape: &Shape) -> String {
    let name = shape.name;
    let ty = format!("khan_c_{name}");
    let mut text = format!("{ty} c_bump_{name}({ty} v) {{\n");
    for (f, t) in shape.fields {
        text += &format!("  v.k_{f} = {};\n", bumped(t, &format!("v.k_{f}")));
    }
    text += "  return v;\n}\n";
    let params = shape
        .fields
        .iter()
        .map(|(f, t)| format!("{} {f}", c_type(t)))
        .collect::<Vec<_>>()
        .join(", ");
    text += &format!("{ty} c_make_{name}({params}) {{\n  {ty} r;\n  memset(&r, 0xC3, sizeof r);\n");
    for (f, t) in shape.fields {
        text += &format!(
            "  r.k_{f} = {};\n",
            if *t == "bool" {
                format!("5; (void){f}")
            } else {
                f.to_string()
            }
        );
    }
    text += "  return r;\n}\n";
    if shape.fields.len() == 1 {
        let (f, t) = shape.fields[0];
        text += &format!(
            "{} c_split_{name}({ty} v) {{ return v.k_{f}; }}\n",
            c_type(t)
        );
    } else {
        let outs = shape
            .fields
            .iter()
            .enumerate()
            .map(|(i, (_, t))| format!("{} *o{i}", c_type(t)))
            .collect::<Vec<_>>()
            .join(", ");
        text += &format!("void c_split_{name}({ty} v, {outs}) {{\n");
        for (i, (f, _)) in shape.fields.iter().enumerate() {
            text += &format!("  *o{i} = v.k_{f};\n");
        }
        text += "}\n";
    }
    text
}
/// The calls from C into Khan (which calls back into C) for one shape.
fn checks(shape: &Shape, seed: usize) -> String {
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
    // C bumps a record Khan passed by value and Khan returns the result.
    text += &format!("  {ty} b = api_via_bump_{name}(v);\n");
    for (f, t) in shape.fields {
        text += &format!("  assert(b.k_{f} == {});\n", bumped(t, &format!("v.k_{f}")));
    }
    // Khan passes a record to C (argument direction), C returns scalars.
    if shape.fields.len() == 1 {
        let (f, t) = shape.fields[0];
        text += &format!(
            "  {} p0 = api_via_split_{name}(v);\n  assert(p0 == v.k_{f});\n",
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
        text += &format!("  api_via_split_{name}(v, {pointers});\n");
        for (i, (f, _)) in shape.fields.iter().enumerate() {
            text += &format!("  assert(p{i} == v.k_{f});\n");
        }
    }
    // C builds a record from scalars (result direction), Khan returns it.
    let arguments = shape
        .fields
        .iter()
        .enumerate()
        .map(|(i, (_, t))| {
            if *t == "bool" {
                "1".to_owned()
            } else {
                values[i].clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    text += &format!("  {ty} m = api_via_make_{name}({arguments});\n");
    for (f, _) in shape.fields {
        text += &format!("  assert(m.k_{f} == v.k_{f});\n");
    }
    text += "}\n";
    text
}

#[test]
fn imports_publish_interfaces_and_declare_records_in_the_header() {
    let artifact = &*SHAPES_ARTIFACT;
    assert_eq!(artifact.imports().len(), SHAPES.len() * 3);
    let bump = artifact
        .imports()
        .iter()
        .find(|i| i.symbol == "c_bump_S16")
        .unwrap();
    assert!(matches!(bump.inputs[0], Value::Record(_)));
    let header = artifact.header();
    assert!(header.contains("khan_c_S16 c_bump_S16(khan_c_S16 k_arg0);"));
    assert!(
        header.contains("void c_split_S16(khan_c_S16 k_arg0, int64_t *k_out0, double *k_out1);")
    );
    assert!(header.contains("KHAN_C_IMPORT_c_bump_S16"));
    // The imported records are defined in the export header and, separately, by
    // the import-only header, which a C implementation may include alone.
    let kir = kir::lower(&checked(&shapes_source())).unwrap();
    let only = khan::c_abi::imports_header(&kir).unwrap();
    assert!(only.contains("struct khan_c_S16 {"));
    assert!(only.contains("khan_c_Big c_bump_Big(khan_c_Big k_arg0);"));
    assert!(!only.contains("api_via_bump"));
    // The declarations of the LLVM module use the target convention.
    let ir = artifact.llvm_ir();
    assert!(
        ir.contains("declare { i64, double } @c_bump_S16(i64, double)"),
        "S16"
    );
    assert!(
        ir.contains("declare <2 x float> @c_bump_F8(<2 x float>)"),
        "F8"
    );
    assert!(
        ir.contains("declare void @c_bump_Big(ptr noalias sret({ i64, i64, i64 }) align 8, ptr byval({ i64, i64, i64 }) align 8)"),
        "Big"
    );
}

#[test]
fn khan_calls_c_with_records_by_value_in_every_size_class() {
    let artifact = &*SHAPES_ARTIFACT;
    let mut program = String::new();
    for shape in SHAPES {
        program += &implementations(shape);
    }
    program += "int main(void){\n";
    for (seed, shape) in SHAPES.iter().enumerate() {
        program += &checks(shape, seed);
    }
    program += "puts(\"ok\");return 0;}\n";
    every_program(artifact, &program);
}

fn spill_source() -> &'static str {
    "record I16 { a i64, b i64 }\nrecord D16 { a f64, b f64 }\nrecord S16 { a i64, b f64 }\nrecord Big { a i64, b i64, c i64 }\nrecord F8 { a f32, b f32 }\n\
extern c fn c_spill_ints(a i64, b i64, c i64, d i64, e i64, s I16, t I16, f i64) -> i64;\n\
extern c fn c_spill_floats(a f64, b f64, c f64, d f64, e f64, f f64, g f64, h f64, s D16, z f64) -> f64;\n\
extern c fn c_sret_then_pair(a i64, b i64, c i64, d i64, p I16, e i64) -> Big;\n\
extern c fn c_mixed(a i32, p S16, b f64, q Big, c bool, r F8) -> f64;\n\
fn spill_ints(a i64, b i64, c i64, d i64, e i64, s I16, t I16, f i64) -> i64 EFFECTS { a b c d e s t f unsafe.call c_spill_ints }\n\
fn spill_floats(a f64, b f64, c f64, d f64, e f64, f f64, g f64, h f64, s D16, z f64) -> f64 EFFECTS { a b c d e f g h s z unsafe.call c_spill_floats }\n\
fn sret_then_pair(a i64, b i64, c i64, d i64, p I16, e i64) -> Big EFFECTS { a b c d p e unsafe.call c_sret_then_pair }\n\
fn mixed(a i32, p S16, b f64, q Big, c bool, r F8) -> f64 EFFECTS { a p b q c r unsafe.call c_mixed }\n"
}
fn spill_artifact() -> Artifact {
    generate(
        &checked(&spill_source().replace("EFFECTS", EFFECTS)),
        &[
            export("spill_ints", "api_spill_ints"),
            export("spill_floats", "api_spill_floats"),
            export("sret_then_pair", "api_sret_then_pair"),
            export("mixed", "api_mixed"),
        ],
    )
    .unwrap()
}

#[test]
fn imported_calls_follow_register_exhaustion_and_hidden_result_pointers() {
    let artifact = spill_artifact();
    let ir = artifact.llvm_ir();
    // Two memory arguments, then the sixth integer register for the last scalar.
    assert!(
        ir.contains("declare i64 @c_spill_ints(i64, i64, i64, i64, i64, ptr byval({ i64, i64 }) align 8, ptr byval({ i64, i64 }) align 8, i64)"),
        "{ir}"
    );
    // The hidden result pointer consumes rdi, so the pair no longer fits.
    assert!(
        ir.contains("declare void @c_sret_then_pair(ptr noalias sret({ i64, i64, i64 }) align 8, i64, i64, i64, i64, ptr byval({ i64, i64 }) align 8, i64)"),
        "{ir}"
    );
    every_program(
        &artifact,
        "int64_t c_spill_ints(int64_t a, int64_t b, int64_t c, int64_t d, int64_t e, khan_c_I16 s, khan_c_I16 t, int64_t f) {\n\
  return a + b + c + d + e + s.k_a * 3 + s.k_b * 5 + t.k_a * 7 + t.k_b * 11 + f * 13;\n}\n\
double c_spill_floats(double a, double b, double c, double d, double e, double f, double g, double h, khan_c_D16 s, double z) {\n\
  return a + b + c + d + e + f + g + h + s.k_a * 3 + s.k_b * 5 + z * 7;\n}\n\
khan_c_Big c_sret_then_pair(int64_t a, int64_t b, int64_t c, int64_t d, khan_c_I16 p, int64_t e) {\n\
  khan_c_Big r = { a + b + c + d, p.k_a + p.k_b, e };\n  return r;\n}\n\
double c_mixed(int32_t a, khan_c_S16 p, double b, khan_c_Big q, uint32_t c, khan_c_F8 r) {\n\
  return a + (double)p.k_a + p.k_b + b + (double)q.k_c + (c ? 100.0 : 0.0) + (double)r.k_a + (double)r.k_b;\n}\n\
int main(void) {\n\
  khan_c_I16 s = { 2, 3 }, t = { 4, 5 };\n\
  assert(api_spill_ints(1, 2, 3, 4, 5, s, t, 6) == 1 + 2 + 3 + 4 + 5 + 2 * 3 + 3 * 5 + 4 * 7 + 5 * 11 + 6 * 13);\n\
  khan_c_D16 d = { 0.5, 0.25 };\n\
  assert(api_spill_floats(1, 2, 3, 4, 5, 6, 7, 8, d, 9.0) == 36.0 + 0.5 * 3 + 0.25 * 5 + 9.0 * 7);\n\
  khan_c_I16 p = { 10, 20 };\n\
  khan_c_Big big = api_sret_then_pair(1, 2, 3, 4, p, 99);\n\
  assert(big.k_a == 10 && big.k_b == 30 && big.k_c == 99);\n\
  khan_c_S16 sp = { 30, 0.5 }; khan_c_Big q = { 1, 2, 40 }; khan_c_F8 f8 = { 0.5f, 0.25f };\n\
  assert(api_mixed(10, sp, 1.0, q, 1, f8) == 10.0 + 30 + 0.5 + 1.0 + 40 + 100.0 + 0.5 + 0.25);\n\
  puts(\"ok\");\n  return 0;\n}\n",
    );
}

fn nested_source() -> &'static str {
    "record Inner { a i64, b f64 }\nrecord Outer { inner Inner, tag bool, n i32 }\n\
extern c fn c_make_outer(inner Inner, tag bool, n i32) -> Outer;\n\
extern c fn c_split_outer(v Outer) -> (Inner, bool, i32);\n\
fn via_make(inner Inner, tag bool, n i32) -> Outer EFFECTS { inner tag n unsafe.call c_make_outer }\n\
fn via_split(v Outer) -> (Inner, bool, i32) EFFECTS { v unsafe.call c_split_outer }\n"
}

#[test]
fn nested_records_and_record_outputs_cross_through_imports() {
    let artifact = generate(
        &checked(&nested_source().replace("EFFECTS", EFFECTS)),
        &[
            export("via_make", "api_via_make"),
            export("via_split", "api_via_split"),
        ],
    )
    .unwrap();
    every_program(
        &artifact,
        "khan_c_Outer c_make_outer(khan_c_Inner inner, uint32_t tag, int32_t n) {\n\
  khan_c_Outer r; memset(&r, 0, sizeof r); r.k_inner = inner; r.k_tag = tag ? 9 : 0; r.k_n = n + 1;\n  return r;\n}\n\
void c_split_outer(khan_c_Outer v, khan_c_Inner *inner, uint32_t *tag, int32_t *n) {\n\
  *inner = v.k_inner; *tag = v.k_tag; *n = v.k_n * 2;\n}\n\
int main(void) {\n\
  khan_c_Inner in = { INT64_C(-5), 2.5 };\n\
  khan_c_Outer o = api_via_make(in, 3, 77);\n\
  assert(o.k_inner.k_a == -5 && o.k_inner.k_b == 2.5 && o.k_tag == 1 && o.k_n == 78);\n\
  khan_c_Inner si; uint32_t st = 0; int32_t sn = 0;\n\
  api_via_split(o, &si, &st, &sn);\n\
  assert(si.k_a == -5 && si.k_b == 2.5 && st == 1 && sn == 156);\n\
  puts(\"ok\");\n  return 0;\n}\n",
    );
}

#[test]
fn record_imports_in_loops_allocate_their_slots_once() {
    let source = format!(
        "record Cnt {{ n i64 }}\nextern c fn c_inc(v Cnt) -> Cnt;\n\
fn spin(limit i64) -> i64 {EFFECTS} {{ 0 record.new Cnt while {{ dup field.get Cnt n limit < }} {{ unsafe.call c_inc }} field.get Cnt n }}\n"
    );
    let artifact = generate(&checked(&source), &[export("spin", "api_spin")]).unwrap();
    // A million calls would overflow an eight megabyte stack if each call
    // allocated its slots dynamically in the loop.
    every_program(
        &artifact,
        "khan_c_Cnt c_inc(khan_c_Cnt v) { v.k_n += 1; return v; }\nint main(void) {\n  assert(api_spin(1000000) == 1000000);\n  puts(\"ok\");\n  return 0;\n}\n",
    );
    let allocas = artifact
        .llvm_ir()
        .lines()
        .filter(|l| l.contains("alloca") && l.contains("%ffi"))
        .count();
    let in_loop_body = artifact
        .llvm_ir()
        .split("\nb1:")
        .nth(1)
        .is_some_and(|rest| rest.lines().any(|l| l.contains("alloca")));
    assert!(allocas > 0 && !in_loop_body);
}

#[test]
fn a_conflicting_c_definition_of_an_imported_record_function_fails_to_compile() {
    let artifact = &*SHAPES_ARTIFACT;
    let dir = directory();
    write_library(artifact, &dir);
    let tool = Toolchain {
        compiler: "clang",
        standard: "-std=c11",
        optimization: "-O0",
        cpp: false,
    };
    let wrong = build_caller(
        &dir,
        "khan_c_S16 c_bump_S16(int64_t a, double b) { khan_c_S16 r = { a, b }; return r; }\nint main(void){return 0;}",
        tool,
    )
    .unwrap_err();
    assert!(
        String::from_utf8_lossy(&wrong.stderr).contains("conflicting types for 'c_bump_S16'"),
        "{wrong:?}"
    );
    // Only Copy records may be imported or exported by value.
    let owning = "record Own { b Buffer<i64> }\nextern c fn c_take(o Own) -> i64;\nfn call(take o Own) -> i64 effects [] { o unsafe.call c_take }\n";
    match khan::compile_with_profile(
        owning,
        &khan::Limits::default(),
        khan::check::LanguageProfile::DataTypesExperiment0,
    ) {
        Err(_) => {}
        Ok(program) => {
            let error = generate(&program, &[export("call", "api_call")]).unwrap_err();
            assert!(error.code == "C003" || error.code == "F001", "{error:?}");
        }
    }
}
