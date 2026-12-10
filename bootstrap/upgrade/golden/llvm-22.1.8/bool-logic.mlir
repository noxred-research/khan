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
    %v0 = arith.constant true
    %v1 = arith.constant true
    %v2 = arith.andi %v0, %v1 : i1
    %m0 = arith.constant 1 : i8
    %m1 = arith.extui %v2 : i1 to i8
    func.call @khan_print_bool(%m1, %m0) : (i8, i8) -> ()
    %v3 = arith.constant true
    %v4 = arith.constant false
    %v5 = arith.andi %v3, %v4 : i1
    %m2 = arith.constant 1 : i8
    %m3 = arith.extui %v5 : i1 to i8
    func.call @khan_print_bool(%m3, %m2) : (i8, i8) -> ()
    %v6 = arith.constant false
    %v7 = arith.constant false
    %v8 = arith.ori %v6, %v7 : i1
    %m4 = arith.constant 1 : i8
    %m5 = arith.extui %v8 : i1 to i8
    func.call @khan_print_bool(%m5, %m4) : (i8, i8) -> ()
    %v9 = arith.constant true
    %v10 = arith.constant false
    %v11 = arith.ori %v9, %v10 : i1
    %m6 = arith.constant 1 : i8
    %m7 = arith.extui %v11 : i1 to i8
    func.call @khan_print_bool(%m7, %m6) : (i8, i8) -> ()
    %v12 = arith.constant true
    %m8 = arith.constant true
    %v13 = arith.xori %m8, %v12 : i1
    %m9 = arith.constant 1 : i8
    %m10 = arith.extui %v13 : i1 to i8
    func.call @khan_print_bool(%m10, %m9) : (i8, i8) -> ()
    %v14 = arith.constant false
    %m11 = arith.constant true
    %v15 = arith.xori %m11, %v14 : i1
    %m12 = arith.constant 1 : i8
    %m13 = arith.extui %v15 : i1 to i8
    func.call @khan_print_bool(%m13, %m12) : (i8, i8) -> ()
    %v16 = arith.constant 3 : i64
    %v17 = arith.constant 3 : i64
    %v18 = arith.cmpi eq, %v16, %v17 : i64
    %m14 = arith.constant 1 : i8
    %m15 = arith.extui %v18 : i1 to i8
    func.call @khan_print_bool(%m15, %m14) : (i8, i8) -> ()
    %v19 = arith.constant 3 : i64
    %v20 = arith.constant 4 : i64
    %v21 = arith.cmpi ne, %v19, %v20 : i64
    %m16 = arith.constant 1 : i8
    %m17 = arith.extui %v21 : i1 to i8
    func.call @khan_print_bool(%m17, %m16) : (i8, i8) -> ()
    %v22 = arith.constant -1 : i64
    %v23 = arith.constant 0 : i64
    %v24 = arith.cmpi slt, %v22, %v23 : i64
    %m18 = arith.constant 1 : i8
    %m19 = arith.extui %v24 : i1 to i8
    func.call @khan_print_bool(%m19, %m18) : (i8, i8) -> ()
    %v25 = arith.constant 5 : i32
    %v26 = arith.constant 5 : i32
    %v27 = arith.cmpi sle, %v25, %v26 : i32
    %m20 = arith.constant 1 : i8
    %m21 = arith.extui %v27 : i1 to i8
    func.call @khan_print_bool(%m21, %m20) : (i8, i8) -> ()
    %v28 = arith.constant 5 : i64
    %v29 = arith.constant 4 : i64
    %v30 = arith.cmpi sgt, %v28, %v29 : i64
    %m22 = arith.constant 1 : i8
    %m23 = arith.extui %v30 : i1 to i8
    func.call @khan_print_bool(%m23, %m22) : (i8, i8) -> ()
    %v31 = arith.constant 4 : i64
    %v32 = arith.constant 5 : i64
    %v33 = arith.cmpi sge, %v31, %v32 : i64
    %m24 = arith.constant 1 : i8
    %m25 = arith.extui %v33 : i1 to i8
    func.call @khan_print_bool(%m25, %m24) : (i8, i8) -> ()
    %v34 = arith.constant true
    %v35 = arith.constant false
    %v36 = arith.cmpi eq, %v34, %v35 : i1
    %m26 = arith.constant 1 : i8
    %m27 = arith.extui %v36 : i1 to i8
    func.call @khan_print_bool(%m27, %m26) : (i8, i8) -> ()
    func.return
  }
}
