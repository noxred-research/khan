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
    %v0 = arith.constant 0x3FB999999999999A : f64
    %v1 = arith.constant 0x3FC999999999999A : f64
    %v2 = arith.addf %v0, %v1 : f64
    %m0 = arith.constant 1 : i8
    func.call @khan_print_f64(%v2, %m0) : (f64, i8) -> ()
    %v3 = arith.constant 0x3FF0000000000000 : f64
    %v4 = arith.constant 0x0000000000000000 : f64
    %v5 = arith.divf %v3, %v4 : f64
    %m1 = arith.constant 1 : i8
    func.call @khan_print_f64(%v5, %m1) : (f64, i8) -> ()
    %v6 = arith.constant 0xBFF0000000000000 : f64
    %v7 = arith.constant 0x0000000000000000 : f64
    %v8 = arith.divf %v6, %v7 : f64
    %m2 = arith.constant 1 : i8
    func.call @khan_print_f64(%v8, %m2) : (f64, i8) -> ()
    %v9 = arith.constant 0x0000000000000000 : f64
    %v10 = arith.constant 0x0000000000000000 : f64
    %v11 = arith.divf %v9, %v10 : f64
    %m3 = arith.constant 1 : i8
    func.call @khan_print_f64(%v11, %m3) : (f64, i8) -> ()
    %v12 = arith.cmpf oeq, %v11, %v11 : f64
    %m4 = arith.constant 1 : i8
    %m5 = arith.extui %v12 : i1 to i8
    func.call @khan_print_bool(%m5, %m4) : (i8, i8) -> ()
    %v13 = arith.cmpf une, %v11, %v11 : f64
    %m6 = arith.constant 1 : i8
    %m7 = arith.extui %v13 : i1 to i8
    func.call @khan_print_bool(%m7, %m6) : (i8, i8) -> ()
    %v14 = arith.constant 0x3FF0000000000000 : f64
    %v15 = arith.cmpf olt, %v11, %v14 : f64
    %m8 = arith.constant 1 : i8
    %m9 = arith.extui %v15 : i1 to i8
    func.call @khan_print_bool(%m9, %m8) : (i8, i8) -> ()
    %v16 = arith.constant 0x3FF0000000000000 : f64
    %v17 = arith.cmpf ogt, %v11, %v16 : f64
    %m10 = arith.constant 1 : i8
    %m11 = arith.extui %v17 : i1 to i8
    func.call @khan_print_bool(%m11, %m10) : (i8, i8) -> ()
    %v18 = arith.constant 0x0000000000000000 : f64
    %v19 = arith.negf %v18 : f64
    %m12 = arith.constant 1 : i8
    func.call @khan_print_f64(%v19, %m12) : (f64, i8) -> ()
    %v20 = arith.constant 0x8000000000000000 : f64
    %v21 = arith.constant 0x0000000000000000 : f64
    %v22 = arith.cmpf oeq, %v20, %v21 : f64
    %m13 = arith.constant 1 : i8
    %m14 = arith.extui %v22 : i1 to i8
    func.call @khan_print_bool(%m14, %m13) : (i8, i8) -> ()
    %v23 = arith.constant 0x3DCCCCCD : f32
    %v24 = arith.constant 0x3E4CCCCD : f32
    %v25 = arith.addf %v23, %v24 : f32
    %m15 = arith.constant 1 : i8
    func.call @khan_print_f32(%v25, %m15) : (f32, i8) -> ()
    %v26 = arith.constant 0x4B800000 : f32
    %v27 = arith.constant 0x3F800000 : f32
    %v28 = arith.addf %v26, %v27 : f32
    %m16 = arith.constant 1 : i8
    func.call @khan_print_f32(%v28, %m16) : (f32, i8) -> ()
    %v29 = arith.constant 0x3FF0000000000000 : f64
    %v30 = arith.constant 0x4008000000000000 : f64
    %v31 = arith.divf %v29, %v30 : f64
    %m17 = arith.constant 1 : i8
    func.call @khan_print_f64(%v31, %m17) : (f64, i8) -> ()
    %v32 = arith.constant 0x3F800000 : f32
    %v33 = arith.constant 0x40400000 : f32
    %v34 = arith.divf %v32, %v33 : f32
    %m18 = arith.constant 1 : i8
    func.call @khan_print_f32(%v34, %m18) : (f32, i8) -> ()
    func.return
  }
}
