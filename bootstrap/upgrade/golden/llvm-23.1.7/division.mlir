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
    %v0 = arith.constant -7 : i64
    %v1 = arith.constant 2 : i64
    %v2 = func.call @khan_checked_div_i64(%v0, %v1) : (i64, i64) -> i64
    %m0 = arith.constant 1 : i8
    func.call @khan_print_i64(%v2, %m0) : (i64, i8) -> ()
    %v3 = arith.constant -7 : i64
    %v4 = arith.constant 2 : i64
    %v5 = func.call @khan_checked_rem_i64(%v3, %v4) : (i64, i64) -> i64
    %m1 = arith.constant 1 : i8
    func.call @khan_print_i64(%v5, %m1) : (i64, i8) -> ()
    %v6 = arith.constant 7 : i64
    %v7 = arith.constant -2 : i64
    %v8 = func.call @khan_checked_div_i64(%v6, %v7) : (i64, i64) -> i64
    %m2 = arith.constant 1 : i8
    func.call @khan_print_i64(%v8, %m2) : (i64, i8) -> ()
    %v9 = arith.constant 7 : i64
    %v10 = arith.constant -2 : i64
    %v11 = func.call @khan_checked_rem_i64(%v9, %v10) : (i64, i64) -> i64
    %m3 = arith.constant 1 : i8
    func.call @khan_print_i64(%v11, %m3) : (i64, i8) -> ()
    %v12 = arith.constant -7 : i64
    %v13 = arith.constant -2 : i64
    %v14 = func.call @khan_checked_div_i64(%v12, %v13) : (i64, i64) -> i64
    %m4 = arith.constant 1 : i8
    func.call @khan_print_i64(%v14, %m4) : (i64, i8) -> ()
    %v15 = arith.constant -7 : i64
    %v16 = arith.constant -2 : i64
    %v17 = func.call @khan_checked_rem_i64(%v15, %v16) : (i64, i64) -> i64
    %m5 = arith.constant 1 : i8
    func.call @khan_print_i64(%v17, %m5) : (i64, i8) -> ()
    %v18 = arith.constant -7 : i32
    %v19 = arith.constant 2 : i32
    %v20 = func.call @khan_checked_div_i32(%v18, %v19) : (i32, i32) -> i32
    %m6 = arith.constant 1 : i8
    func.call @khan_print_i32(%v20, %m6) : (i32, i8) -> ()
    %v21 = arith.constant -7 : i32
    %v22 = arith.constant 2 : i32
    %v23 = func.call @khan_checked_rem_i32(%v21, %v22) : (i32, i32) -> i32
    %m7 = arith.constant 1 : i8
    func.call @khan_print_i32(%v23, %m7) : (i32, i8) -> ()
    %v24 = arith.constant -9223372036854775808 : i64
    %v25 = arith.constant 1 : i64
    %v26 = func.call @khan_checked_div_i64(%v24, %v25) : (i64, i64) -> i64
    %m8 = arith.constant 1 : i8
    func.call @khan_print_i64(%v26, %m8) : (i64, i8) -> ()
    %v27 = arith.constant -9223372036854775808 : i64
    %v28 = arith.constant 1 : i64
    %v29 = func.call @khan_checked_rem_i64(%v27, %v28) : (i64, i64) -> i64
    %m9 = arith.constant 1 : i8
    func.call @khan_print_i64(%v29, %m9) : (i64, i8) -> ()
    %v30 = arith.constant -2147483648 : i32
    %v31 = arith.constant 1 : i32
    %v32 = func.call @khan_checked_div_i32(%v30, %v31) : (i32, i32) -> i32
    %m10 = arith.constant 1 : i8
    func.call @khan_print_i32(%v32, %m10) : (i32, i8) -> ()
    func.return
  }
  func.func private @khan_checked_div_i32(%a: i32, %b: i32) -> i32 {
    %zero = arith.constant 0 : i32
    %is_zero = arith.cmpi eq, %b, %zero : i32
    cf.cond_br %is_zero, ^zero, ^check_overflow
  ^zero:
    %error_zero = arith.constant 1 : i32
    func.call @khan_fail(%error_zero) : (i32) -> ()
    cf.br ^zero
  ^check_overflow:
    %minimum = arith.constant -2147483648 : i32
    %minus_one = arith.constant -1 : i32
    %left = arith.cmpi eq, %a, %minimum : i32
    %right = arith.cmpi eq, %b, %minus_one : i32
    %bad = arith.andi %left, %right : i1
    cf.cond_br %bad, ^overflow, ^valid
  ^overflow:
    %error_overflow = arith.constant 2 : i32
    func.call @khan_fail(%error_overflow) : (i32) -> ()
    cf.br ^overflow
  ^valid:
    %result = arith.divsi %a, %b : i32
    func.return %result : i32
  }
  func.func private @khan_checked_div_i64(%a: i64, %b: i64) -> i64 {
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
    %result = arith.divsi %a, %b : i64
    func.return %result : i64
  }
  func.func private @khan_checked_rem_i32(%a: i32, %b: i32) -> i32 {
    %zero = arith.constant 0 : i32
    %is_zero = arith.cmpi eq, %b, %zero : i32
    cf.cond_br %is_zero, ^zero, ^check_overflow
  ^zero:
    %error_zero = arith.constant 1 : i32
    func.call @khan_fail(%error_zero) : (i32) -> ()
    cf.br ^zero
  ^check_overflow:
    %minimum = arith.constant -2147483648 : i32
    %minus_one = arith.constant -1 : i32
    %left = arith.cmpi eq, %a, %minimum : i32
    %right = arith.cmpi eq, %b, %minus_one : i32
    %bad = arith.andi %left, %right : i1
    cf.cond_br %bad, ^overflow, ^valid
  ^overflow:
    %error_overflow = arith.constant 2 : i32
    func.call @khan_fail(%error_overflow) : (i32) -> ()
    cf.br ^overflow
  ^valid:
    %result = arith.remsi %a, %b : i32
    func.return %result : i32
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
