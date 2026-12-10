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
  func.func @khan_737175617265(%arg0: i64) -> i64 {
    cf.br ^b0(%arg0 : i64)
  ^b0(%v0: i64):
    %v1 = arith.muli %v0, %v0 : i64
    func.return %v1 : i64
  }
  func.func @khan_7477696365(%arg0: i64) -> i64 {
    cf.br ^b0(%arg0 : i64)
  ^b0(%v0: i64):
    %v1 = arith.addi %v0, %v0 : i64
    func.return %v1 : i64
  }
  func.func @khan_6d61696e() -> () {
    cf.br ^b0
  ^b0:
    %v0 = arith.constant 12 : i64
    %v1 = func.call @khan_737175617265(%v0) : (i64) -> i64
    %v2 = func.call @khan_7477696365(%v1) : (i64) -> i64
    %m0 = arith.constant 1 : i8
    func.call @khan_print_i64(%v2, %m0) : (i64, i8) -> ()
    func.return
  }
}
