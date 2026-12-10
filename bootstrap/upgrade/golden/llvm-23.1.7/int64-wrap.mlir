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
    %v0 = arith.constant 9223372036854775807 : i64
    %v1 = arith.constant 1 : i64
    %v2 = arith.addi %v0, %v1 : i64
    %m0 = arith.constant 1 : i8
    func.call @khan_print_i64(%v2, %m0) : (i64, i8) -> ()
    %v3 = arith.constant -9223372036854775808 : i64
    %v4 = arith.constant 1 : i64
    %v5 = arith.subi %v3, %v4 : i64
    %m1 = arith.constant 1 : i8
    func.call @khan_print_i64(%v5, %m1) : (i64, i8) -> ()
    %v6 = arith.constant 9223372036854775807 : i64
    %v7 = arith.constant 2 : i64
    %v8 = arith.muli %v6, %v7 : i64
    %m2 = arith.constant 1 : i8
    func.call @khan_print_i64(%v8, %m2) : (i64, i8) -> ()
    %v9 = arith.constant -9223372036854775808 : i64
    %m3 = arith.constant 0 : i64
    %v10 = arith.subi %m3, %v9 : i64
    %m4 = arith.constant 1 : i8
    func.call @khan_print_i64(%v10, %m4) : (i64, i8) -> ()
    %v11 = arith.constant -9223372036854775808 : i64
    %v12 = arith.constant -1 : i64
    %v13 = arith.muli %v11, %v12 : i64
    %m5 = arith.constant 1 : i8
    func.call @khan_print_i64(%v13, %m5) : (i64, i8) -> ()
    %v14 = arith.constant 9223372036854775807 : i64
    %m6 = arith.constant 0 : i64
    %v15 = arith.subi %m6, %v14 : i64
    %m7 = arith.constant 1 : i8
    func.call @khan_print_i64(%v15, %m7) : (i64, i8) -> ()
    func.return
  }
}
