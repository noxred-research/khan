// Khan verified scalar/resource KIR-Core. Target validation requires actual MLIR tools.
module {
  func.func private @khan_fail(i32)
  func.func private @khan_print_i64(i64, i8)
  func.func private @khan_print_i32(i32, i8)
  func.func private @khan_print_bool(i8, i8)
  func.func private @khan_print_f32(f32, i8)
  func.func private @khan_print_f64(f64, i8)
  func.func private @khan_buffer_new(i64) -> i64
  func.func private @khan_buffer_move(i64) -> i64
  func.func private @khan_buffer_len(i64) -> i64
  func.func private @khan_buffer_get(i64, i64) -> i64
  func.func private @khan_buffer_set(i64, i64, i64)
  func.func private @khan_buffer_drop(i64, i8)
  func.func @khan_6d61696e() -> () {
    cf.br ^b0
  ^b0:
    %v0 = arith.constant 1 : i64
    %m0 = arith.constant 1 : i8
    func.call @khan_print_i64(%v0, %m0) : (i64, i8) -> ()
    %v1 = arith.constant 2147483648 : i64
    %v2 = func.call @khan_cast_i64_i32(%v1) : (i64) -> i32
    %m1 = arith.constant 1 : i8
    func.call @khan_print_i32(%v2, %m1) : (i32, i8) -> ()
    func.return
  }
  func.func private @khan_cast_i64_i32(%input: i64) -> i32 {
    %low = arith.constant -2147483648 : i64
    %high = arith.constant 2147483647 : i64
    %below = arith.cmpi slt, %input, %low : i64
    %above = arith.cmpi sgt, %input, %high : i64
    %bad = arith.ori %below, %above : i1
    cf.cond_br %bad, ^bad_cast, ^valid
  ^bad_cast:
    %error_bad_cast = arith.constant 4 : i32
    func.call @khan_fail(%error_bad_cast) : (i32) -> ()
    cf.br ^bad_cast
  ^valid:
    %result = arith.trunci %input : i64 to i32
    func.return %result : i32
  }
}
