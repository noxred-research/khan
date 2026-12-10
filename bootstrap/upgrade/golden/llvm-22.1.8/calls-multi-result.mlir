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
  func.func @khan_6469766d6f64(%arg0: i64, %arg1: i64) -> (i64, i64) {
    cf.br ^b0(%arg0, %arg1 : i64, i64)
  ^b0(%v0: i64, %v1: i64):
    %v2 = func.call @khan_checked_div_i64(%v0, %v1) : (i64, i64) -> i64
    %v3 = func.call @khan_checked_rem_i64(%v0, %v1) : (i64, i64) -> i64
    func.return %v2, %v3 : i64, i64
  }
  func.func @khan_666962(%arg0: i64) -> i64 {
    cf.br ^b0(%arg0 : i64)
  ^b0(%v0: i64):
    %v1 = arith.constant 2 : i64
    %v2 = arith.cmpi slt, %v0, %v1 : i64
    cf.cond_br %v2, ^b1, ^b2
  ^b1:
    cf.br ^b3(%v0 : i64)
  ^b2:
    %v3 = arith.constant 1 : i64
    %v4 = arith.subi %v0, %v3 : i64
    %v5 = func.call @khan_666962(%v4) : (i64) -> i64
    %v6 = arith.constant 2 : i64
    %v7 = arith.subi %v0, %v6 : i64
    %v8 = func.call @khan_666962(%v7) : (i64) -> i64
    %v9 = arith.addi %v5, %v8 : i64
    cf.br ^b3(%v9 : i64)
  ^b3(%v10: i64):
    func.return %v10 : i64
  }
  func.func @khan_69735f6576656e(%arg0: i64) -> i1 {
    cf.br ^b0(%arg0 : i64)
  ^b0(%v0: i64):
    %v1 = arith.constant 0 : i64
    %v2 = arith.cmpi eq, %v0, %v1 : i64
    cf.cond_br %v2, ^b1, ^b2
  ^b1:
    %v3 = arith.constant true
    cf.br ^b3(%v3 : i1)
  ^b2:
    %v4 = arith.constant 1 : i64
    %v5 = arith.subi %v0, %v4 : i64
    %v6 = func.call @khan_69735f6f6464(%v5) : (i64) -> i1
    cf.br ^b3(%v6 : i1)
  ^b3(%v7: i1):
    func.return %v7 : i1
  }
  func.func @khan_69735f6f6464(%arg0: i64) -> i1 {
    cf.br ^b0(%arg0 : i64)
  ^b0(%v0: i64):
    %v1 = arith.constant 0 : i64
    %v2 = arith.cmpi eq, %v0, %v1 : i64
    cf.cond_br %v2, ^b1, ^b2
  ^b1:
    %v3 = arith.constant false
    cf.br ^b3(%v3 : i1)
  ^b2:
    %v4 = arith.constant 1 : i64
    %v5 = arith.subi %v0, %v4 : i64
    %v6 = func.call @khan_69735f6576656e(%v5) : (i64) -> i1
    cf.br ^b3(%v6 : i1)
  ^b3(%v7: i1):
    func.return %v7 : i1
  }
  func.func @khan_6d61696e() -> () {
    cf.br ^b0
  ^b0:
    %v0 = arith.constant -7 : i64
    %v1 = arith.constant 2 : i64
    %v2, %v3 = func.call @khan_6469766d6f64(%v0, %v1) : (i64, i64) -> (i64, i64)
    %m0 = arith.constant 1 : i8
    func.call @khan_print_i64(%v3, %m0) : (i64, i8) -> ()
    %m1 = arith.constant 1 : i8
    func.call @khan_print_i64(%v2, %m1) : (i64, i8) -> ()
    %v4 = arith.constant 17 : i64
    %v5 = arith.constant 5 : i64
    %v6, %v7 = func.call @khan_6469766d6f64(%v4, %v5) : (i64, i64) -> (i64, i64)
    %m2 = arith.constant 1 : i8
    func.call @khan_print_i64(%v7, %m2) : (i64, i8) -> ()
    %m3 = arith.constant 1 : i8
    func.call @khan_print_i64(%v6, %m3) : (i64, i8) -> ()
    %v8 = arith.constant 15 : i64
    %v9 = func.call @khan_666962(%v8) : (i64) -> i64
    %m4 = arith.constant 1 : i8
    func.call @khan_print_i64(%v9, %m4) : (i64, i8) -> ()
    %v10 = arith.constant 10 : i64
    %v11 = func.call @khan_69735f6576656e(%v10) : (i64) -> i1
    %m5 = arith.constant 1 : i8
    %m6 = arith.extui %v11 : i1 to i8
    func.call @khan_print_bool(%m6, %m5) : (i8, i8) -> ()
    %v12 = arith.constant 7 : i64
    %v13 = func.call @khan_69735f6576656e(%v12) : (i64) -> i1
    %m7 = arith.constant 1 : i8
    %m8 = arith.extui %v13 : i1 to i8
    func.call @khan_print_bool(%m8, %m7) : (i8, i8) -> ()
    %v14 = arith.constant 7 : i64
    %v15 = func.call @khan_69735f6f6464(%v14) : (i64) -> i1
    %m9 = arith.constant 1 : i8
    %m10 = arith.extui %v15 : i1 to i8
    func.call @khan_print_bool(%m10, %m9) : (i8, i8) -> ()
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
