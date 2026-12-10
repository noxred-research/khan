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
    %v1 = arith.constant -9223372036854775808 : i64
    %v2 = arith.constant -1 : i64
    %v3 = func.call @khan_checked_rem_i64(%v1, %v2) : (i64, i64) -> i64
    %m1 = arith.constant 1 : i8
    func.call @khan_print_i64(%v3, %m1) : (i64, i8) -> ()
    func.return
  }
  func.func private @khan_checked_rem_i64(%a: i64, %b: i64) -> i64 {
    %zero = arith.constant 0 : i64
    %is_zero = arith.cmpi eq, %b, %zero : i64
    cf.cond_br %is_zero, ^zero, ^check_overflow
  ^zero:
    %error_zero = arith.constant 1 : i32
    func.call @khan_fail(%error_zero) : (i32) -> ()
    cf.br ^zero
  ^check_overflow:
    %minimum = arith.constant -9223372036854775808 : i64
    %minus_one = arith.constant -1 : i64
    %left = arith.cmpi eq, %a, %minimum : i64
    %right = arith.cmpi eq, %b, %minus_one : i64
    %bad = arith.andi %left, %right : i1
    cf.cond_br %bad, ^overflow, ^valid
  ^overflow:
    %error_overflow = arith.constant 2 : i32
    func.call @khan_fail(%error_overflow) : (i32) -> ()
    cf.br ^overflow
  ^valid:
    %result = arith.remsi %a, %b : i64
    func.return %result : i64
  }
}
