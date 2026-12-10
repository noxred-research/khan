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
    %0 = llvm.mlir.constant(1 : i64) : i64
    %1 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%0, %1) : (i64, i8) -> ()
    %2 = llvm.mlir.constant(0.000000e+00 : f64) : f64
    %3 = llvm.mlir.constant(0.000000e+00 : f64) : f64
    %4 = llvm.mlir.constant(0x7FF8000000000000 : f64) : f64
    %5 = llvm.call @khan_cast_f64_i32(%4) : (f64) -> i32
    %6 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i32(%5, %6) : (i32, i8) -> ()
    llvm.return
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
}

