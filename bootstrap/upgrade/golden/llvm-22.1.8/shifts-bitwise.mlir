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
    %v0 = arith.constant 1 : i32
    %v1 = arith.constant 31 : i32
    %v2 = func.call @khan_checked_shl_i32(%v0, %v1) : (i32, i32) -> i32
    %m0 = arith.constant 1 : i8
    func.call @khan_print_i32(%v2, %m0) : (i32, i8) -> ()
    %v3 = arith.constant -8 : i32
    %v4 = arith.constant 1 : i32
    %v5 = func.call @khan_checked_shr_i32(%v3, %v4) : (i32, i32) -> i32
    %m1 = arith.constant 1 : i8
    func.call @khan_print_i32(%v5, %m1) : (i32, i8) -> ()
    %v6 = arith.constant 1 : i64
    %v7 = arith.constant 63 : i64
    %v8 = func.call @khan_checked_shl_i64(%v6, %v7) : (i64, i64) -> i64
    %m2 = arith.constant 1 : i8
    func.call @khan_print_i64(%v8, %m2) : (i64, i8) -> ()
    %v9 = arith.constant -1 : i64
    %v10 = arith.constant 63 : i64
    %v11 = func.call @khan_checked_shr_i64(%v9, %v10) : (i64, i64) -> i64
    %m3 = arith.constant 1 : i8
    func.call @khan_print_i64(%v11, %m3) : (i64, i8) -> ()
    %v12 = arith.constant 1 : i64
    %v13 = arith.constant 0 : i64
    %v14 = func.call @khan_checked_shl_i64(%v12, %v13) : (i64, i64) -> i64
    %m4 = arith.constant 1 : i8
    func.call @khan_print_i64(%v14, %m4) : (i64, i8) -> ()
    %v15 = arith.constant 2147483647 : i32
    %v16 = arith.constant 1 : i32
    %v17 = func.call @khan_checked_shl_i32(%v15, %v16) : (i32, i32) -> i32
    %m5 = arith.constant 1 : i8
    func.call @khan_print_i32(%v17, %m5) : (i32, i8) -> ()
    %v18 = arith.constant 12 : i64
    %v19 = arith.constant 10 : i64
    %v20 = arith.andi %v18, %v19 : i64
    %m6 = arith.constant 1 : i8
    func.call @khan_print_i64(%v20, %m6) : (i64, i8) -> ()
    %v21 = arith.constant 12 : i64
    %v22 = arith.constant 10 : i64
    %v23 = arith.ori %v21, %v22 : i64
    %m7 = arith.constant 1 : i8
    func.call @khan_print_i64(%v23, %m7) : (i64, i8) -> ()
    %v24 = arith.constant 12 : i64
    %v25 = arith.constant 10 : i64
    %v26 = arith.xori %v24, %v25 : i64
    %m8 = arith.constant 1 : i8
    func.call @khan_print_i64(%v26, %m8) : (i64, i8) -> ()
    %v27 = arith.constant -1 : i64
    %v28 = arith.constant 5 : i64
    %v29 = arith.xori %v27, %v28 : i64
    %m9 = arith.constant 1 : i8
    func.call @khan_print_i64(%v29, %m9) : (i64, i8) -> ()
    func.return
  }
  func.func private @khan_checked_shl_i32(%a: i32, %b: i32) -> i32 {
    %width = arith.constant 32 : i32
    %bad = arith.cmpi uge, %b, %width : i32
    cf.cond_br %bad, ^bad_shift, ^valid
  ^bad_shift:
    %error_bad_shift = arith.constant 3 : i32
    func.call @khan_fail(%error_bad_shift) : (i32) -> ()
    cf.br ^bad_shift
  ^valid:
    %result = arith.shli %a, %b : i32
    func.return %result : i32
  }
  func.func private @khan_checked_shl_i64(%a: i64, %b: i64) -> i64 {
    %width = arith.constant 64 : i64
    %bad = arith.cmpi uge, %b, %width : i64
    cf.cond_br %bad, ^bad_shift, ^valid
  ^bad_shift:
    %error_bad_shift = arith.constant 3 : i32
    func.call @khan_fail(%error_bad_shift) : (i32) -> ()
    cf.br ^bad_shift
  ^valid:
    %result = arith.shli %a, %b : i64
    func.return %result : i64
  }
  func.func private @khan_checked_shr_i32(%a: i32, %b: i32) -> i32 {
    %width = arith.constant 32 : i32
    %bad = arith.cmpi uge, %b, %width : i32
    cf.cond_br %bad, ^bad_shift, ^valid
  ^bad_shift:
    %error_bad_shift = arith.constant 3 : i32
    func.call @khan_fail(%error_bad_shift) : (i32) -> ()
    cf.br ^bad_shift
  ^valid:
    %result = arith.shrsi %a, %b : i32
    func.return %result : i32
  }
  func.func private @khan_checked_shr_i64(%a: i64, %b: i64) -> i64 {
    %width = arith.constant 64 : i64
    %bad = arith.cmpi uge, %b, %width : i64
    cf.cond_br %bad, ^bad_shift, ^valid
  ^bad_shift:
    %error_bad_shift = arith.constant 3 : i32
    func.call @khan_fail(%error_bad_shift) : (i32) -> ()
    cf.br ^bad_shift
  ^valid:
    %result = arith.shrsi %a, %b : i64
    func.return %result : i64
  }
}
