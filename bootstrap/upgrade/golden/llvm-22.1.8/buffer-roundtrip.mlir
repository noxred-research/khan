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
    %v0 = arith.constant 1000 : i64
    %v1 = func.call @khan_buffer_new(%v0) : (i64) -> i64
    %v2 = func.call @khan_buffer_move(%v1) : (i64) -> i64
    %v3 = arith.constant 0 : i64
    cf.br ^b1(%v3 : i64)
  ^b1(%v4: i64):
    %v5 = arith.constant 1000 : i64
    %v6 = arith.cmpi slt, %v4, %v5 : i64
    cf.cond_br %v6, ^b2(%v4 : i64), ^b3(%v4 : i64)
  ^b2(%v7: i64):
    %v9 = arith.muli %v7, %v7 : i64
    func.call @khan_buffer_set(%v2, %v7, %v9) : (i64, i64, i64) -> ()
    %v10 = arith.constant 1 : i64
    %v11 = arith.addi %v7, %v10 : i64
    cf.br ^b1(%v11 : i64)
  ^b3(%v8: i64):
    %v12 = arith.constant 0 : i64
    %v13 = arith.constant 0 : i64
    cf.br ^b4(%v12, %v13 : i64, i64)
  ^b4(%v14: i64, %v15: i64):
    %v16 = arith.constant 1000 : i64
    %v17 = arith.cmpi slt, %v15, %v16 : i64
    cf.cond_br %v17, ^b5(%v14, %v15 : i64, i64), ^b6(%v14, %v15 : i64, i64)
  ^b5(%v18: i64, %v19: i64):
    %v22 = func.call @khan_buffer_get(%v2, %v19) : (i64, i64) -> i64
    %v23 = arith.addi %v22, %v18 : i64
    %v24 = arith.constant 1 : i64
    %v25 = arith.addi %v19, %v24 : i64
    cf.br ^b4(%v23, %v25 : i64, i64)
  ^b6(%v20: i64, %v21: i64):
    %m0 = arith.constant 1 : i8
    func.call @khan_print_i64(%v20, %m0) : (i64, i8) -> ()
    %v26 = func.call @khan_buffer_len(%v2) : (i64) -> i64
    %m1 = arith.constant 1 : i8
    func.call @khan_print_i64(%v26, %m1) : (i64, i8) -> ()
    %m2 = arith.constant 1 : i8
    func.call @khan_buffer_drop(%v2, %m2) : (i64, i8) -> ()
    func.return
  }
}
