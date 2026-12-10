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
  func.func @khan_636f6c6c61747a(%arg0: i64) -> i64 {
    cf.br ^b0(%arg0 : i64)
  ^b0(%v0: i64):
    %v1 = arith.constant 0 : i64
    cf.br ^b1(%v1, %v0 : i64, i64)
  ^b1(%v2: i64, %v3: i64):
    %v4 = arith.constant 1 : i64
    %v5 = arith.cmpi ne, %v3, %v4 : i64
    cf.cond_br %v5, ^b2(%v2, %v3 : i64, i64), ^b3(%v2, %v3 : i64, i64)
  ^b2(%v6: i64, %v7: i64):
    %v10 = arith.constant 2 : i64
    %v11 = func.call @khan_checked_rem_i64(%v7, %v10) : (i64, i64) -> i64
    %v12 = arith.constant 0 : i64
    %v13 = arith.cmpi eq, %v11, %v12 : i64
    cf.cond_br %v13, ^b4(%v6, %v7 : i64, i64), ^b5(%v6, %v7 : i64, i64)
  ^b3(%v8: i64, %v9: i64):
    func.return %v8 : i64
  ^b4(%v14: i64, %v15: i64):
    %v18 = arith.constant 2 : i64
    %v19 = func.call @khan_checked_div_i64(%v15, %v18) : (i64, i64) -> i64
    cf.br ^b6(%v14, %v19 : i64, i64)
  ^b5(%v16: i64, %v17: i64):
    %v20 = arith.constant 3 : i64
    %v21 = arith.muli %v17, %v20 : i64
    %v22 = arith.constant 1 : i64
    %v23 = arith.addi %v21, %v22 : i64
    cf.br ^b6(%v16, %v23 : i64, i64)
  ^b6(%v24: i64, %v25: i64):
    %v26 = arith.constant 1 : i64
    %v27 = arith.addi %v24, %v26 : i64
    cf.br ^b1(%v27, %v25 : i64, i64)
  }
  func.func @khan_73756d5f746f(%arg0: i64) -> i64 {
    cf.br ^b0(%arg0 : i64)
  ^b0(%v0: i64):
    %v1 = arith.constant 0 : i64
    %v2 = arith.constant 1 : i64
    cf.br ^b1(%v1, %v2 : i64, i64)
  ^b1(%v3: i64, %v4: i64):
    %v5 = arith.cmpi sle, %v4, %v0 : i64
    cf.cond_br %v5, ^b2(%v3, %v4 : i64, i64), ^b3(%v3, %v4 : i64, i64)
  ^b2(%v6: i64, %v7: i64):
    %v10 = arith.addi %v7, %v6 : i64
    %v11 = arith.constant 1 : i64
    %v12 = arith.addi %v7, %v11 : i64
    cf.br ^b1(%v10, %v12 : i64, i64)
  ^b3(%v8: i64, %v9: i64):
    func.return %v8 : i64
  }
  func.func @khan_636c617373696679(%arg0: i64) -> i64 {
    cf.br ^b0(%arg0 : i64)
  ^b0(%v0: i64):
    %v1 = arith.constant 0 : i64
    %v2 = arith.cmpi slt, %v0, %v1 : i64
    cf.cond_br %v2, ^b1, ^b2
  ^b1:
    %v3 = arith.constant -1 : i64
    cf.br ^b9(%v3 : i64)
  ^b2:
    %v4 = arith.constant 0 : i64
    %v5 = arith.cmpi eq, %v0, %v4 : i64
    cf.cond_br %v5, ^b3, ^b4
  ^b3:
    %v6 = arith.constant 0 : i64
    cf.br ^b8(%v6 : i64)
  ^b4:
    %v7 = arith.constant 100 : i64
    %v8 = arith.cmpi sgt, %v0, %v7 : i64
    cf.cond_br %v8, ^b5, ^b6
  ^b5:
    %v9 = arith.constant 2 : i64
    cf.br ^b7(%v9 : i64)
  ^b6:
    %v10 = arith.constant 1 : i64
    cf.br ^b7(%v10 : i64)
  ^b7(%v11: i64):
    cf.br ^b8(%v11 : i64)
  ^b8(%v12: i64):
    cf.br ^b9(%v12 : i64)
  ^b9(%v13: i64):
    func.return %v13 : i64
  }
  func.func @khan_6d61696e() -> () {
    cf.br ^b0
  ^b0:
    %v0 = arith.constant 27 : i64
    %v1 = func.call @khan_636f6c6c61747a(%v0) : (i64) -> i64
    %m0 = arith.constant 1 : i8
    func.call @khan_print_i64(%v1, %m0) : (i64, i8) -> ()
    %v2 = arith.constant 1 : i64
    %v3 = func.call @khan_636f6c6c61747a(%v2) : (i64) -> i64
    %m1 = arith.constant 1 : i8
    func.call @khan_print_i64(%v3, %m1) : (i64, i8) -> ()
    %v4 = arith.constant 6 : i64
    %v5 = func.call @khan_636f6c6c61747a(%v4) : (i64) -> i64
    %m2 = arith.constant 1 : i8
    func.call @khan_print_i64(%v5, %m2) : (i64, i8) -> ()
    %v6 = arith.constant 100 : i64
    %v7 = func.call @khan_73756d5f746f(%v6) : (i64) -> i64
    %m3 = arith.constant 1 : i8
    func.call @khan_print_i64(%v7, %m3) : (i64, i8) -> ()
    %v8 = arith.constant -5 : i64
    %v9 = func.call @khan_636c617373696679(%v8) : (i64) -> i64
    %m4 = arith.constant 1 : i8
    func.call @khan_print_i64(%v9, %m4) : (i64, i8) -> ()
    %v10 = arith.constant 0 : i64
    %v11 = func.call @khan_636c617373696679(%v10) : (i64) -> i64
    %m5 = arith.constant 1 : i8
    func.call @khan_print_i64(%v11, %m5) : (i64, i8) -> ()
    %v12 = arith.constant 50 : i64
    %v13 = func.call @khan_636c617373696679(%v12) : (i64) -> i64
    %m6 = arith.constant 1 : i8
    func.call @khan_print_i64(%v13, %m6) : (i64, i8) -> ()
    %v14 = arith.constant 500 : i64
    %v15 = func.call @khan_636c617373696679(%v14) : (i64) -> i64
    %m7 = arith.constant 1 : i8
    func.call @khan_print_i64(%v15, %m7) : (i64, i8) -> ()
    func.return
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
