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
    %v1 = arith.constant 0x0000000000000000 : f64
    %v2 = arith.constant 0x0000000000000000 : f64
    %v3 = arith.divf %v1, %v2 : f64
    %v4 = func.call @khan_cast_f64_i32(%v3) : (f64) -> i32
    %m1 = arith.constant 1 : i8
    func.call @khan_print_i32(%v4, %m1) : (i32, i8) -> ()
    func.return
  }
  func.func private @khan_cast_f64_i32(%input: f64) -> i32 {
    %rounded = math.trunc %input : f64
    %low = arith.constant 0xC1E0000000000000 : f64
    %high = arith.constant 0x41E0000000000000 : f64
    %within_low = arith.cmpf oge, %rounded, %low : f64
    %within_high = arith.cmpf olt, %rounded, %high : f64
    %valid_range = arith.andi %within_low, %within_high : i1
    %true = arith.constant true
    %bad = arith.xori %valid_range, %true : i1
    cf.cond_br %bad, ^bad_cast, ^valid
  ^bad_cast:
    %error_bad_cast = arith.constant 4 : i32
    func.call @khan_fail(%error_bad_cast) : (i32) -> ()
    cf.br ^bad_cast
  ^valid:
    %result = arith.fptosi %rounded : f64 to i32
    func.return %result : i32
  }
}
