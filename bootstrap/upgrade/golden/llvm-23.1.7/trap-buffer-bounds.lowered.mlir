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
    %2 = llvm.mlir.constant(3 : i64) : i64
    %3 = llvm.call @khan_buffer_new(%2) : (i64) -> i64
    %4 = llvm.call @khan_buffer_move(%3) : (i64) -> i64
    %5 = llvm.mlir.constant(5 : i64) : i64
    %6 = llvm.mlir.constant(1 : i64) : i64
    llvm.call @khan_buffer_set(%4, %5, %6) : (i64, i64, i64) -> ()
    %7 = llvm.mlir.constant(0 : i64) : i64
    %8 = llvm.call @khan_buffer_get(%4, %7) : (i64, i64) -> i64
    %9 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%8, %9) : (i64, i8) -> ()
    %10 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_buffer_drop(%4, %10) : (i64, i8) -> ()
    llvm.return
  }
}

