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
    %v0 = arith.constant 0 : i64
    cf.br ^b1(%v0 : i64)
  ^b1(%v1: i64):
    %v2 = arith.constant 10 : i64
    %v3 = arith.cmpi slt, %v1, %v2 : i64
    cf.cond_br %v3, ^b2(%v1 : i64), ^b3(%v1 : i64)
  ^b2(%v4: i64):
    %v6 = arith.constant 1 : i64
    %v7 = arith.addi %v4, %v6 : i64
    cf.br ^b1(%v7 : i64)
  ^b3(%v5: i64):
    %v8 = arith.constant 10 : i64
    %v9 = arith.cmpi eq, %v5, %v8 : i64
    cf.cond_br %v9, ^b4(%v5 : i64), ^b5(%v5 : i64)
  ^b4(%v10: i64):
    %v12 = arith.constant 42 : i64
    %m0 = arith.constant 1 : i8
    func.call @khan_print_i64(%v12, %m0) : (i64, i8) -> ()
    cf.br ^b6(%v10 : i64)
  ^b5(%v11: i64):
    %v13 = arith.constant 99 : i64
    %m1 = arith.constant 1 : i8
    func.call @khan_print_i64(%v13, %m1) : (i64, i8) -> ()
    cf.br ^b6(%v11 : i64)
  ^b6(%v14: i64):
    func.return
  }
}
