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
    %v0 = arith.constant 16777217 : i64
    %v1 = arith.sitofp %v0 : i64 to f32
    %m0 = arith.constant 1 : i8
    func.call @khan_print_f32(%v1, %m0) : (f32, i8) -> ()
    %v2 = arith.constant 16777217 : i64
    %v3 = arith.sitofp %v2 : i64 to f32
    %v4 = arith.extf %v3 : f32 to f64
    %m1 = arith.constant 1 : i8
    func.call @khan_print_f64(%v4, %m1) : (f64, i8) -> ()
    %v5 = arith.constant 9007199254740993 : i64
    %v6 = arith.sitofp %v5 : i64 to f64
    %m2 = arith.constant 1 : i8
    func.call @khan_print_f64(%v6, %m2) : (f64, i8) -> ()
    %v7 = arith.constant 3 : i64
    %v8 = arith.sitofp %v7 : i64 to f64
    %v9 = arith.constant 0x4000000000000000 : f64
    %v10 = arith.divf %v8, %v9 : f64
    %m3 = arith.constant 1 : i8
    func.call @khan_print_f64(%v10, %m3) : (f64, i8) -> ()
    %v11 = arith.constant -1 : i32
    %v12 = arith.sitofp %v11 : i32 to f32
    %m4 = arith.constant 1 : i8
    func.call @khan_print_f32(%v12, %m4) : (f32, i8) -> ()
    %v13 = arith.constant 0x4004000000000000 : f64
    %v14 = func.call @khan_cast_f64_f32(%v13) : (f64) -> f32
    %m5 = arith.constant 1 : i8
    func.call @khan_print_f32(%v14, %m5) : (f32, i8) -> ()
    %v15 = arith.constant 0x3FB999999999999A : f64
    %v16 = func.call @khan_cast_f64_f32(%v15) : (f64) -> f32
    %v17 = arith.extf %v16 : f32 to f64
    %m6 = arith.constant 1 : i8
    func.call @khan_print_f64(%v17, %m6) : (f64, i8) -> ()
    func.return
  }
  func.func private @khan_cast_f64_f32(%input: f64) -> f32 {
    %absolute = math.absf %input : f64
    %maximum = arith.constant 0x47EFFFFFE0000000 : f64
    %infinity = arith.constant 0x7FF0000000000000 : f64
    %too_large = arith.cmpf ogt, %absolute, %maximum : f64
    %finite = arith.cmpf olt, %absolute, %infinity : f64
    %bad = arith.andi %too_large, %finite : i1
    cf.cond_br %bad, ^bad_cast, ^valid
  ^bad_cast:
    %error_bad_cast = arith.constant 4 : i32
    func.call @khan_fail(%error_bad_cast) : (i32) -> ()
    cf.br ^bad_cast
  ^valid:
    %result = arith.truncf %input : f64 to f32
    func.return %result : f32
  }
}
