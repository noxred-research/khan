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
    %0 = llvm.mlir.constant(16777217 : i64) : i64
    %1 = llvm.mlir.constant(0x4B800000 : f32) : f32
    %2 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f32(%1, %2) : (f32, i8) -> ()
    %3 = llvm.mlir.constant(16777217 : i64) : i64
    %4 = llvm.mlir.constant(0x4B800000 : f32) : f32
    %5 = llvm.fpext %4 : f32 to f64
    %6 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f64(%5, %6) : (f64, i8) -> ()
    %7 = llvm.mlir.constant(9007199254740993 : i64) : i64
    %8 = llvm.mlir.constant(0x4340000000000000 : f64) : f64
    %9 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f64(%8, %9) : (f64, i8) -> ()
    %10 = llvm.mlir.constant(3 : i64) : i64
    %11 = llvm.mlir.constant(3.000000e+00 : f64) : f64
    %12 = llvm.mlir.constant(2.000000e+00 : f64) : f64
    %13 = llvm.fdiv %11, %12 : f64
    %14 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f64(%13, %14) : (f64, i8) -> ()
    %15 = llvm.mlir.constant(-1 : i32) : i32
    %16 = llvm.mlir.constant(-1.000000e+00 : f32) : f32
    %17 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f32(%16, %17) : (f32, i8) -> ()
    %18 = llvm.mlir.constant(2.500000e+00 : f64) : f64
    %19 = llvm.call @khan_cast_f64_f32(%18) : (f64) -> f32
    %20 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f32(%19, %20) : (f32, i8) -> ()
    %21 = llvm.mlir.constant(1.000000e-01 : f64) : f64
    %22 = llvm.call @khan_cast_f64_f32(%21) : (f64) -> f32
    %23 = llvm.fpext %22 : f32 to f64
    %24 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f64(%23, %24) : (f64, i8) -> ()
    llvm.return
  }
  llvm.func @khan_cast_f64_f32(%arg0: f64) -> f32 attributes {sym_visibility = "private"} {
    %0 = llvm.intr.fabs(%arg0) : (f64) -> f64
    %1 = llvm.mlir.constant(3.4028234663852886E+38 : f64) : f64
    %2 = llvm.mlir.constant(0x7FF0000000000000 : f64) : f64
    %3 = llvm.fcmp "ogt" %0, %1 : f64
    %4 = llvm.fcmp "olt" %0, %2 : f64
    %5 = llvm.and %3, %4 : i1
    llvm.cond_br %5, ^bb1, ^bb2
  ^bb1:  // 2 preds: ^bb0, ^bb1
    %6 = llvm.mlir.constant(4 : i32) : i32
    llvm.call @khan_fail(%6) : (i32) -> ()
    llvm.br ^bb1
  ^bb2:  // pred: ^bb0
    %7 = llvm.fptrunc %arg0 : f64 to f32
    llvm.return %7 : f32
  }
}

