//! `Buffer<i64>` across the C boundary as copied pointer/length pairs: inputs
//! are copied for the call and never retained, outputs are copied into caller
//! storage of stated capacity, and every misuse the wrapper can see terminates
//! with its own runtime code. Checked against real C and C++ compilers.
#[path = "common/c_abi_harness.rs"]
mod harness;
use harness::*;
use khan::{
    c_abi::{Array, Artifact, Value, generate},
    compile,
};
use std::process::Command;

const SOURCE: &str = "\
fn length(in b Buffer<i64>)->i64{b buffer.len}\n\
fn third(in b Buffer<i64>)->i64{b 2 buffer.get}\n\
fn eat(take b Buffer<i64>)->i64{b 0 buffer.get let x b drop x}\n\
fn iota3()->Buffer<i64>{3 buffer.new let b b 0 10 buffer.set b 1 20 buffer.set b 2 30 buffer.set b}\n\
fn zeros(n i64)->Buffer<i64>{n buffer.new}\n\
fn rev3(in b Buffer<i64>)->Buffer<i64>{3 buffer.new let r r 0 b 2 buffer.get buffer.set r 1 b 1 buffer.get buffer.set r 2 b 0 buffer.get buffer.set r}\n\
fn both(in b Buffer<i64>, k i64)->(Buffer<i64>, i64){3 buffer.new let r r 0 b 0 buffer.get buffer.set r 1 b 1 buffer.get buffer.set r 2 k buffer.set r k 2 *}\n\
fn pair(in a Buffer<i64>, in b Buffer<i64>)->(i64, Buffer<i64>, Buffer<i64>){a 0 buffer.get b 0 buffer.get + 1 buffer.new let x x 0 7 buffer.set 2 buffer.new let y y 1 8 buffer.set x y}\n";

fn artifact() -> Artifact {
    generate(
        &compile(SOURCE).unwrap(),
        &[
            export("length", "api_length"),
            export("third", "api_third"),
            export("eat", "api_eat"),
            export("iota3", "api_iota3"),
            export("zeros", "api_zeros"),
            export("rev3", "api_rev3"),
            export("both", "api_both"),
            export("pair", "api_pair"),
        ],
    )
    .unwrap()
}

#[test]
fn array_signatures_are_pointer_length_pairs_with_a_stated_contract() {
    let artifact = artifact();
    let header = artifact.header();
    assert!(header.contains("int64_t api_length(const int64_t *k_arg0, size_t k_arg0_len);"));
    assert!(header.contains(
        "void api_iota3(int64_t *k_out0, size_t k_out0_capacity, size_t *k_out0_length);"
    ));
    assert!(header.contains(
        "void api_both(const int64_t *k_arg0, size_t k_arg0_len, int64_t k_arg1, int64_t *k_out0, size_t k_out0_capacity, size_t *k_out0_length, int64_t *k_out1);"
    ));
    assert!(header.contains("LP64"));
    let interface = |symbol: &str| {
        artifact
            .interfaces()
            .iter()
            .find(|i| i.symbol == symbol)
            .unwrap()
    };
    assert_eq!(
        interface("api_length").inputs,
        [Value::Array(Array::Borrowed)]
    );
    assert_eq!(interface("api_eat").inputs, [Value::Array(Array::Owned)]);
    assert_eq!(interface("api_iota3").outputs, [Value::Array(Array::Owned)]);
}

#[test]
fn arrays_are_copied_in_and_out_and_every_buffer_is_released() {
    every_program(
        &artifact(),
        "#ifdef __cplusplus\nextern \"C\"\n#endif\nunsigned long long khan_runtime_live_buffer_handles(void);\n\
int main(void) {\n\
  int64_t data[4] = { 10, 20, 30, 40 };\n\
  assert(api_length(data, 4) == 4);\n\
  assert(api_third(data, 4) == 30);\n\
  assert(data[0] == 10 && data[3] == 40);\n\
  assert(api_eat(data, 4) == 10);\n\
  assert(api_length(NULL, 0) == 0);\n\
  int64_t out[8]; size_t n = 99;\n\
  memset(out, 0x7f, sizeof out);\n\
  api_iota3(out, 8, &n);\n\
  assert(n == 3 && out[0] == 10 && out[1] == 20 && out[2] == 30);\n\
  assert(out[3] == 0x7f7f7f7f7f7f7f7fLL);\n\
  api_iota3(out, 3, &n);\n\
  assert(n == 3);\n\
  api_rev3(data, 4, out, 8, &n);\n\
  assert(n == 3 && out[0] == 30 && out[1] == 20 && out[2] == 10);\n\
  api_zeros(0, NULL, 0, &n);\n\
  assert(n == 0);\n\
  api_zeros(5, out, 8, &n);\n\
  assert(n == 5 && out[4] == 0);\n\
  int64_t r2[3]; size_t m = 0; int64_t product = 0;\n\
  api_both(data, 4, 6, r2, 3, &m, &product);\n\
  assert(m == 3 && r2[0] == 10 && r2[1] == 20 && r2[2] == 6 && product == 12);\n\
  int64_t px[1], py[2]; size_t nx = 0, ny = 0; int64_t total = 0;\n\
  api_pair(data, 4, data, 4, &total, px, 1, &nx, py, 2, &ny);\n\
  assert(total == 20 && nx == 1 && px[0] == 7 && ny == 2 && py[1] == 8);\n\
  for (int i = 0; i < 2000; ++i) {\n\
    assert(api_length(data, 4) == 4);\n\
    assert(api_eat(data, 4) == 10);\n\
    api_rev3(data, 4, out, 8, &n);\n\
  }\n\
  assert(khan_runtime_live_buffer_handles() == 0);\n\
  puts(\"ok\");\n  return 0;\n}\n",
    );
}

/// Each misuse runs in its own process: the wrapper terminates with a coded
/// runtime failure before or instead of touching caller memory.
#[test]
fn array_misuse_terminates_with_distinct_runtime_codes() {
    let artifact = artifact();
    let dir = directory();
    write_library(&artifact, &dir);
    let tool = Toolchain {
        compiler: "clang",
        standard: "-std=c11",
        optimization: "-O1",
        cpp: false,
    };
    for (statement, code) in [
        // Null input with a nonzero length.
        ("api_length(NULL, 3);", "R108"),
        // Null output data with nonzero capacity, and a missing length slot.
        ("size_t n; api_zeros(1, NULL, 4, &n);", "R107"),
        ("int64_t o[4]; api_zeros(1, o, 4, NULL);", "R107"),
        // Capacity smaller than the result, including capacity zero.
        ("int64_t o[2]; size_t n; api_iota3(o, 2, &n);", "R109"),
        ("size_t n; api_iota3(NULL, 0, &n);", "R109"),
        // 24 MiB of elements exceeds the 16 MiB buffer budget.
        (
            "static int64_t big[3 * 1024 * 1024]; api_length(big, 3 * 1024 * 1024);",
            "R105",
        ),
        // A length above the signed range.
        ("int64_t o[1]; api_length(o, (size_t)1 << 63);", "R105"),
    ] {
        let executable = build_caller(
            &dir,
            &format!(
                "int main(void){{ puts(\"before\"); {statement} puts(\"after\"); return 0; }}"
            ),
            tool,
        )
        .unwrap_or_else(|f| panic!("{statement}: {}", String::from_utf8_lossy(&f.stderr)));
        let output = Command::new(executable).output().unwrap();
        assert!(!output.status.success(), "{statement}: {output:?}");
        assert_eq!(output.stdout, b"before\n", "{statement}");
        assert!(
            String::from_utf8_lossy(&output.stderr).starts_with(code),
            "{statement}: {output:?}"
        );
        let message = match code {
            "R107" => "null C ABI output pointer",
            "R108" => "null C ABI input array with nonzero length",
            "R109" => "C ABI output array capacity too small",
            _ => "buffer allocation or resource budget exhausted",
        };
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{statement}: {output:?}"
        );
    }
}

#[test]
fn mutable_array_borrows_and_arrays_in_records_are_refused() {
    let inout = compile("fn bump(inout b Buffer<i64>)->i64{b buffer.len}").unwrap();
    let error = generate(&inout, &[export("bump", "api_bump")]).unwrap_err();
    assert_eq!(error.code, "C003");
    assert!(error.message.contains("mutable foreign array"), "{error:?}");
    // Records holding buffers stay internal.
    let owning =
        checked("record Holder { b Buffer<i64> }\nfn size(in h Holder)->i64 effects [] { 0 }\n");
    assert_eq!(
        generate(&owning, &[export("size", "api_size")])
            .unwrap_err()
            .code,
        "C003"
    );
}

#[test]
fn arrays_and_records_combine_in_one_signature() {
    let source = "record Pt { x i64, y f64 }\n\
fn shift(p Pt, in b Buffer<i64>) -> (Pt, Buffer<i64>) effects [allocation trap] {\n\
  p field.get Pt x b 0 buffer.get + p field.get Pt y record.new Pt\n\
  2 buffer.new let r r 0 b 1 buffer.get buffer.set r 1 99 buffer.set r\n}\n";
    let artifact = generate(&checked(source), &[export("shift", "api_shift")]).unwrap();
    assert!(artifact.header().contains(
        "void api_shift(khan_c_Pt k_arg0, const int64_t *k_arg1, size_t k_arg1_len, khan_c_Pt *k_out0, int64_t *k_out1, size_t k_out1_capacity, size_t *k_out1_length);"
    ));
    every_caller(
        &artifact,
        "int64_t in[2] = { 5, 6 }; khan_c_Pt p = { 100, 0.5 }; khan_c_Pt q; int64_t out[4]; size_t n = 0;\n\
api_shift(p, in, 2, &q, out, 4, &n);\n\
assert(q.k_x == 105 && q.k_y == 0.5 && n == 2 && out[0] == 6 && out[1] == 99);\n\
puts(\"ok\");return 0;",
    );
}
