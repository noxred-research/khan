module {
  llvm.func @khan_fail(i32) attributes {sym_visibility = "private"}
  llvm.func @khan_print_i64(i64, i8) attributes {sym_visibility = "private"}
  llvm.func @khan_print_i32(i32, i8) attributes {sym_visibility = "private"}
  llvm.func @khan_print_bool(i8, i8) attributes {sym_visibility = "private"}
  llvm.func @khan_print_f32(f32, i8) attributes {sym_visibility = "private"}
  llvm.func @khan_print_f64(f64, i8) attributes {sym_visibility = "private"}
  llvm.func @khan_buffer_new(i64) -> i64 attributes {sym_visibility = "private"}
  llvm.func @khan_buffer_move(i64) -> i64 attributes {sym_visibility = "private"}
  llvm.func @khan_buffer_len(i64) -> i64 attributes {sym_visibility = "private"}
  llvm.func @khan_buffer_get(i64, i64) -> i64 attributes {sym_visibility = "private"}
  llvm.func @khan_buffer_set(i64, i64, i64) attributes {sym_visibility = "private"}
  llvm.func @khan_buffer_drop(i64, i8) attributes {sym_visibility = "private"}
  llvm.func @khan_6d61696e() {
    llvm.br ^bb1
  ^bb1:  // pred: ^bb0
    %0 = llvm.mlir.constant(2.750000e+00 : f64) : f64
    %1 = llvm.call @khan_cast_f64_i32(%0) : (f64) -> i32
    %2 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i32(%1, %2) : (i32, i8) -> ()
    %3 = llvm.mlir.constant(-2.750000e+00 : f64) : f64
    %4 = llvm.call @khan_cast_f64_i32(%3) : (f64) -> i32
    %5 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i32(%4, %5) : (i32, i8) -> ()
    %6 = llvm.mlir.constant(1.500000e+00 : f32) : f32
    %7 = llvm.call @khan_cast_f32_i64(%6) : (f32) -> i64
    %8 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%7, %8) : (i64, i8) -> ()
    %9 = llvm.mlir.constant(-5.000000e-01 : f64) : f64
    %10 = llvm.call @khan_cast_f64_i32(%9) : (f64) -> i32
    %11 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i32(%10, %11) : (i32, i8) -> ()
    %12 = llvm.mlir.constant(2147483647.9000001 : f64) : f64
    %13 = llvm.call @khan_cast_f64_i32(%12) : (f64) -> i32
    %14 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i32(%13, %14) : (i32, i8) -> ()
    %15 = llvm.mlir.constant(-2147483648.9000001 : f64) : f64
    %16 = llvm.call @khan_cast_f64_i32(%15) : (f64) -> i32
    %17 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i32(%16, %17) : (i32, i8) -> ()
    %18 = llvm.mlir.constant(9007199254740993 : i64) : i64
    %19 = llvm.mlir.constant(0x4340000000000000 : f64) : f64
    %20 = llvm.call @khan_cast_f64_i64(%19) : (f64) -> i64
    %21 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%20, %21) : (i64, i8) -> ()
    llvm.return
  }
  llvm.func @khan_cast_f32_i64(%arg0: f32) -> i64 attributes {sym_visibility = "private"} {
    %0 = llvm.intr.trunc(%arg0) : (f32) -> f32
    %1 = llvm.mlir.constant(-9.22337203E+18 : f32) : f32
    %2 = llvm.mlir.constant(9.22337203E+18 : f32) : f32
    %3 = llvm.fcmp "oge" %0, %1 : f32
    %4 = llvm.fcmp "olt" %0, %2 : f32
    %5 = llvm.and %3, %4 : i1
    %6 = llvm.mlir.constant(true) : i1
    %7 = llvm.xor %5, %6 : i1
    llvm.cond_br %7, ^bb1, ^bb2
  ^bb1:  // 2 preds: ^bb0, ^bb1
    %8 = llvm.mlir.constant(4 : i32) : i32
    llvm.call @khan_fail(%8) : (i32) -> ()
    llvm.br ^bb1
  ^bb2:  // pred: ^bb0
    %9 = llvm.fptosi %0 : f32 to i64
    llvm.return %9 : i64
  }
  llvm.func @khan_cast_f64_i32(%arg0: f64) -> i32 attributes {sym_visibility = "private"} {
    %0 = llvm.intr.trunc(%arg0) : (f64) -> f64
    %1 = llvm.mlir.constant(0xC1E0000000000000 : f64) : f64
    %2 = llvm.mlir.constant(0x41E0000000000000 : f64) : f64
    %3 = llvm.fcmp "oge" %0, %1 : f64
    %4 = llvm.fcmp "olt" %0, %2 : f64
    %5 = llvm.and %3, %4 : i1
    %6 = llvm.mlir.constant(true) : i1
    %7 = llvm.xor %5, %6 : i1
    llvm.cond_br %7, ^bb1, ^bb2
  ^bb1:  // 2 preds: ^bb0, ^bb1
    %8 = llvm.mlir.constant(4 : i32) : i32
    llvm.call @khan_fail(%8) : (i32) -> ()
    llvm.br ^bb1
  ^bb2:  // pred: ^bb0
    %9 = llvm.fptosi %0 : f64 to i32
    llvm.return %9 : i32
  }
  llvm.func @khan_cast_f64_i64(%arg0: f64) -> i64 attributes {sym_visibility = "private"} {
    %0 = llvm.intr.trunc(%arg0) : (f64) -> f64
    %1 = llvm.mlir.constant(-9.2233720368547758E+18 : f64) : f64
    %2 = llvm.mlir.constant(9.2233720368547758E+18 : f64) : f64
    %3 = llvm.fcmp "oge" %0, %1 : f64
    %4 = llvm.fcmp "olt" %0, %2 : f64
    %5 = llvm.and %3, %4 : i1
    %6 = llvm.mlir.constant(true) : i1
    %7 = llvm.xor %5, %6 : i1
    llvm.cond_br %7, ^bb1, ^bb2
  ^bb1:  // 2 preds: ^bb0, ^bb1
    %8 = llvm.mlir.constant(4 : i32) : i32
    llvm.call @khan_fail(%8) : (i32) -> ()
    llvm.br ^bb1
  ^bb2:  // pred: ^bb0
    %9 = llvm.fptosi %0 : f64 to i64
    llvm.return %9 : i64
  }
}

