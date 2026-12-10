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
  func.func @khan_66696c6c(%arg0: i64) -> () {
    cf.br ^b0(%arg0 : i64)
  ^b0(%v0: i64):
    %v1 = arith.constant 0 : i64
    cf.br ^b1(%v1 : i64)
  ^b1(%v2: i64):
    %v3 = func.call @khan_buffer_len(%v0) : (i64) -> i64
    %v4 = arith.cmpi slt, %v2, %v3 : i64
    cf.cond_br %v4, ^b2(%v2 : i64), ^b3(%v2 : i64)
  ^b2(%v5: i64):
    %v7 = arith.constant 1 : i64
    %v8 = arith.addi %v5, %v7 : i64
    func.call @khan_buffer_set(%v0, %v5, %v8) : (i64, i64, i64) -> ()
    %v9 = arith.constant 1 : i64
    %v10 = arith.addi %v5, %v9 : i64
    cf.br ^b1(%v10 : i64)
  ^b3(%v6: i64):
    func.return
  }
  func.func @khan_73756d(%arg0: i64) -> i64 {
    cf.br ^b0(%arg0 : i64)
  ^b0(%v0: i64):
    %v1 = arith.constant 0 : i64
    %v2 = arith.constant 0 : i64
    cf.br ^b1(%v1, %v2 : i64, i64)
  ^b1(%v3: i64, %v4: i64):
    %v5 = func.call @khan_buffer_len(%v0) : (i64) -> i64
    %v6 = arith.cmpi slt, %v4, %v5 : i64
    cf.cond_br %v6, ^b2(%v3, %v4 : i64, i64), ^b3(%v3, %v4 : i64, i64)
  ^b2(%v7: i64, %v8: i64):
    %v11 = func.call @khan_buffer_get(%v0, %v8) : (i64, i64) -> i64
    %v12 = arith.addi %v11, %v7 : i64
    %v13 = arith.constant 1 : i64
    %v14 = arith.addi %v8, %v13 : i64
    cf.br ^b1(%v12, %v14 : i64, i64)
  ^b3(%v9: i64, %v10: i64):
    func.return %v9 : i64
  }
  func.func @khan_7472616e73666572(%arg0: i64) -> i64 {
    cf.br ^b0(%arg0 : i64)
  ^b0(%v0: i64):
    %v1 = func.call @khan_buffer_move(%v0) : (i64) -> i64
    %m0 = arith.constant 1 : i8
    func.call @khan_buffer_drop(%v0, %m0) : (i64, i8) -> ()
    func.return %v1 : i64
  }
  func.func @khan_6d61696e() -> () {
    cf.br ^b0
  ^b0:
    %v0 = arith.constant 4 : i64
    %v1 = func.call @khan_buffer_new(%v0) : (i64) -> i64
    %v2 = func.call @khan_buffer_move(%v1) : (i64) -> i64
    func.call @khan_66696c6c(%v2) : (i64) -> ()
    %v3 = func.call @khan_73756d(%v2) : (i64) -> i64
    %m0 = arith.constant 1 : i8
    func.call @khan_print_i64(%v3, %m0) : (i64, i8) -> ()
    %v4 = func.call @khan_buffer_move(%v2) : (i64) -> i64
    %v5 = func.call @khan_7472616e73666572(%v4) : (i64) -> i64
    %v6 = func.call @khan_buffer_move(%v5) : (i64) -> i64
    %v7 = func.call @khan_buffer_len(%v6) : (i64) -> i64
    %m1 = arith.constant 1 : i8
    func.call @khan_print_i64(%v7, %m1) : (i64, i8) -> ()
    %v8 = arith.constant 3 : i64
    %v9 = func.call @khan_buffer_get(%v6, %v8) : (i64, i64) -> i64
    %m2 = arith.constant 1 : i8
    func.call @khan_print_i64(%v9, %m2) : (i64, i8) -> ()
    %m3 = arith.constant 1 : i8
    func.call @khan_buffer_drop(%v6, %m3) : (i64, i8) -> ()
    %m4 = arith.constant 1 : i8
    func.call @khan_buffer_drop(%v2, %m4) : (i64, i8) -> ()
    func.return
  }
}
