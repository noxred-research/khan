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
    %v0 = arith.constant 2147483647 : i32
    %v1 = arith.constant 1 : i32
    %v2 = arith.addi %v0, %v1 : i32
    %m0 = arith.constant 1 : i8
    func.call @khan_print_i32(%v2, %m0) : (i32, i8) -> ()
    %v3 = arith.constant -2147483648 : i32
    %v4 = arith.constant 1 : i32
    %v5 = arith.subi %v3, %v4 : i32
    %m1 = arith.constant 1 : i8
    func.call @khan_print_i32(%v5, %m1) : (i32, i8) -> ()
    %v6 = arith.constant 65536 : i32
    %v7 = arith.constant 65536 : i32
    %v8 = arith.muli %v6, %v7 : i32
    %m2 = arith.constant 1 : i8
    func.call @khan_print_i32(%v8, %m2) : (i32, i8) -> ()
    %v9 = arith.constant 2147483647 : i32
    %v10 = arith.constant 2 : i32
    %v11 = arith.muli %v9, %v10 : i32
    %m3 = arith.constant 1 : i8
    func.call @khan_print_i32(%v11, %m3) : (i32, i8) -> ()
    %v12 = arith.constant -2147483648 : i32
    %m4 = arith.constant 0 : i32
    %v13 = arith.subi %m4, %v12 : i32
    %m5 = arith.constant 1 : i8
    func.call @khan_print_i32(%v13, %m5) : (i32, i8) -> ()
    %v14 = arith.constant 2147483647 : i32
    %v15 = arith.extsi %v14 : i32 to i64
    %v16 = arith.constant 1 : i64
    %v17 = arith.addi %v15, %v16 : i64
    %m6 = arith.constant 1 : i8
    func.call @khan_print_i64(%v17, %m6) : (i64, i8) -> ()
    %v18 = arith.constant -1 : i32
    %v19 = arith.extsi %v18 : i32 to i64
    %m7 = arith.constant 1 : i8
    func.call @khan_print_i64(%v19, %m7) : (i64, i8) -> ()
    %v20 = arith.constant 3000 : i64
    %v21 = func.call @khan_cast_i64_i32(%v20) : (i64) -> i32
    %m8 = arith.constant 1 : i8
    func.call @khan_print_i32(%v21, %m8) : (i32, i8) -> ()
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
