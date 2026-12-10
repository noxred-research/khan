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
    %v0 = arith.constant 0x4006000000000000 : f64
    %v1 = func.call @khan_cast_f64_i32(%v0) : (f64) -> i32
    %m0 = arith.constant 1 : i8
    func.call @khan_print_i32(%v1, %m0) : (i32, i8) -> ()
    %v2 = arith.constant 0xC006000000000000 : f64
    %v3 = func.call @khan_cast_f64_i32(%v2) : (f64) -> i32
    %m1 = arith.constant 1 : i8
    func.call @khan_print_i32(%v3, %m1) : (i32, i8) -> ()
    %v4 = arith.constant 0x3FC00000 : f32
    %v5 = func.call @khan_cast_f32_i64(%v4) : (f32) -> i64
    %m2 = arith.constant 1 : i8
    func.call @khan_print_i64(%v5, %m2) : (i64, i8) -> ()
    %v6 = arith.constant 0xBFE0000000000000 : f64
    %v7 = func.call @khan_cast_f64_i32(%v6) : (f64) -> i32
    %m3 = arith.constant 1 : i8
    func.call @khan_print_i32(%v7, %m3) : (i32, i8) -> ()
    %v8 = arith.constant 0x41DFFFFFFFF9999A : f64
    %v9 = func.call @khan_cast_f64_i32(%v8) : (f64) -> i32
    %m4 = arith.constant 1 : i8
    func.call @khan_print_i32(%v9, %m4) : (i32, i8) -> ()
    %v10 = arith.constant 0xC1E00000001CCCCD : f64
    %v11 = func.call @khan_cast_f64_i32(%v10) : (f64) -> i32
    %m5 = arith.constant 1 : i8
    func.call @khan_print_i32(%v11, %m5) : (i32, i8) -> ()
    %v12 = arith.constant 9007199254740993 : i64
    %v13 = arith.sitofp %v12 : i64 to f64
    %v14 = func.call @khan_cast_f64_i64(%v13) : (f64) -> i64
    %m6 = arith.constant 1 : i8
    func.call @khan_print_i64(%v14, %m6) : (i64, i8) -> ()
    func.return
  }
  func.func private @khan_cast_f32_i64(%input: f32) -> i64 {
    %rounded = math.trunc %input : f32
    %low = arith.constant 0xDF000000 : f32
    %high = arith.constant 0x5F000000 : f32
    %within_low = arith.cmpf oge, %rounded, %low : f32
    %within_high = arith.cmpf olt, %rounded, %high : f32
    %valid_range = arith.andi %within_low, %within_high : i1
    %true = arith.constant true
    %bad = arith.xori %valid_range, %true : i1
    cf.cond_br %bad, ^bad_cast, ^valid
  ^bad_cast:
    %error_bad_cast = arith.constant 4 : i32
    func.call @khan_fail(%error_bad_cast) : (i32) -> ()
    cf.br ^bad_cast
  ^valid:
    %result = arith.fptosi %rounded : f32 to i64
    func.return %result : i64
  }
  func.func private @khan_cast_f64_i32(%input: f64) -> i32 {
    %rounded = math.trunc %input : f64
    %low = arith.constant 0xC1E0000000000000 : f64
    %high = arith.constant 0x41E0000000000000 : f64
    %within_low = arith.cmpf oge, %rounded, %low : f64
    %within_high = arith.cmpf olt, %rounded, %high : f64
    %valid_range = arith.andi %within_low, %within_high : i1
    %true = arith.constant true
    %bad = arith.xori %valid_range, %true : i1
    cf.cond_br %bad, ^bad_cast, ^valid
  ^bad_cast:
    %error_bad_cast = arith.constant 4 : i32
    func.call @khan_fail(%error_bad_cast) : (i32) -> ()
    cf.br ^bad_cast
  ^valid:
    %result = arith.fptosi %rounded : f64 to i32
    func.return %result : i32
  }
  func.func private @khan_cast_f64_i64(%input: f64) -> i64 {
    %rounded = math.trunc %input : f64
    %low = arith.constant 0xC3E0000000000000 : f64
    %high = arith.constant 0x43E0000000000000 : f64
    %within_low = arith.cmpf oge, %rounded, %low : f64
    %within_high = arith.cmpf olt, %rounded, %high : f64
    %valid_range = arith.andi %within_low, %within_high : i1
    %true = arith.constant true
    %bad = arith.xori %valid_range, %true : i1
    cf.cond_br %bad, ^bad_cast, ^valid
  ^bad_cast:
    %error_bad_cast = arith.constant 4 : i32
    func.call @khan_fail(%error_bad_cast) : (i32) -> ()
    cf.br ^bad_cast
  ^valid:
    %result = arith.fptosi %rounded : f64 to i64
    func.return %result : i64
  }
}
