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
    %0 = llvm.mlir.constant(9223372036854775807 : i64) : i64
    %1 = llvm.mlir.constant(1 : i64) : i64
    %2 = llvm.mlir.constant(-9223372036854775808 : i64) : i64
    %3 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%2, %3) : (i64, i8) -> ()
    %4 = llvm.mlir.constant(-9223372036854775808 : i64) : i64
    %5 = llvm.mlir.constant(1 : i64) : i64
    %6 = llvm.mlir.constant(9223372036854775807 : i64) : i64
    %7 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%6, %7) : (i64, i8) -> ()
    %8 = llvm.mlir.constant(9223372036854775807 : i64) : i64
    %9 = llvm.mlir.constant(2 : i64) : i64
    %10 = llvm.mlir.constant(-2 : i64) : i64
    %11 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%10, %11) : (i64, i8) -> ()
    %12 = llvm.mlir.constant(-9223372036854775808 : i64) : i64
    %13 = llvm.mlir.constant(0 : i64) : i64
    %14 = llvm.mlir.constant(-9223372036854775808 : i64) : i64
    %15 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%14, %15) : (i64, i8) -> ()
    %16 = llvm.mlir.constant(-9223372036854775808 : i64) : i64
    %17 = llvm.mlir.constant(-1 : i64) : i64
    %18 = llvm.mlir.constant(-9223372036854775808 : i64) : i64
    %19 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%18, %19) : (i64, i8) -> ()
    %20 = llvm.mlir.constant(9223372036854775807 : i64) : i64
    %21 = llvm.mlir.constant(0 : i64) : i64
    %22 = llvm.mlir.constant(-9223372036854775807 : i64) : i64
    %23 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%22, %23) : (i64, i8) -> ()
    llvm.return
  }
}

