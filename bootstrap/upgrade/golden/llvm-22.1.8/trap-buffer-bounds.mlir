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
    %v1 = arith.constant 3 : i64
    %v2 = func.call @khan_buffer_new(%v1) : (i64) -> i64
    %v3 = func.call @khan_buffer_move(%v2) : (i64) -> i64
    %v4 = arith.constant 5 : i64
    %v5 = arith.constant 1 : i64
    func.call @khan_buffer_set(%v3, %v4, %v5) : (i64, i64, i64) -> ()
    %v6 = arith.constant 0 : i64
    %v7 = func.call @khan_buffer_get(%v3, %v6) : (i64, i64) -> i64
    %m1 = arith.constant 1 : i8
    func.call @khan_print_i64(%v7, %m1) : (i64, i8) -> ()
    %m2 = arith.constant 1 : i8
    func.call @khan_buffer_drop(%v3, %m2) : (i64, i8) -> ()
    func.return
  }
}
