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
    %0 = llvm.mlir.constant(0 : i64) : i64
    llvm.br ^bb2(%0 : i64)
  ^bb2(%1: i64):  // 2 preds: ^bb1, ^bb3
    %2 = llvm.mlir.constant(10 : i64) : i64
    %3 = llvm.icmp "slt" %1, %2 : i64
    llvm.cond_br %3, ^bb3(%1 : i64), ^bb4(%1 : i64)
  ^bb3(%4: i64):  // pred: ^bb2
    %5 = llvm.mlir.constant(1 : i64) : i64
    %6 = llvm.add %4, %5 : i64
    llvm.br ^bb2(%6 : i64)
  ^bb4(%7: i64):  // pred: ^bb2
    %8 = llvm.mlir.constant(10 : i64) : i64
    %9 = llvm.icmp "eq" %7, %8 : i64
    llvm.cond_br %9, ^bb5(%7 : i64), ^bb6(%7 : i64)
  ^bb5(%10: i64):  // pred: ^bb4
    %11 = llvm.mlir.constant(42 : i64) : i64
    %12 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%11, %12) : (i64, i8) -> ()
    llvm.br ^bb7(%10 : i64)
  ^bb6(%13: i64):  // pred: ^bb4
    %14 = llvm.mlir.constant(99 : i64) : i64
    %15 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%14, %15) : (i64, i8) -> ()
    llvm.br ^bb7(%13 : i64)
  ^bb7(%16: i64):  // 2 preds: ^bb5, ^bb6
    llvm.return
  }
}

