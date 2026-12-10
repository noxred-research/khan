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
    %2 = llvm.mlir.constant(-9223372036854775808 : i64) : i64
    %3 = llvm.mlir.constant(-1 : i64) : i64
    %4 = llvm.call @khan_checked_rem_i64(%2, %3) : (i64, i64) -> i64
    %5 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%4, %5) : (i64, i8) -> ()
    llvm.return
  }
  llvm.func @khan_checked_rem_i64(%arg0: i64, %arg1: i64) -> i64 attributes {sym_visibility = "private"} {
    %0 = llvm.mlir.constant(0 : i64) : i64
    %1 = llvm.icmp "eq" %arg1, %0 : i64
    llvm.cond_br %1, ^bb1, ^bb2
  ^bb1:  // 2 preds: ^bb0, ^bb1
    %2 = llvm.mlir.constant(1 : i32) : i32
    llvm.call @khan_fail(%2) : (i32) -> ()
    llvm.br ^bb1
  ^bb2:  // pred: ^bb0
    %3 = llvm.mlir.constant(-9223372036854775808 : i64) : i64
    %4 = llvm.mlir.constant(-1 : i64) : i64
    %5 = llvm.icmp "eq" %arg0, %3 : i64
    %6 = llvm.icmp "eq" %arg1, %4 : i64
    %7 = llvm.and %5, %6 : i1
    llvm.cond_br %7, ^bb3, ^bb4
  ^bb3:  // 2 preds: ^bb2, ^bb3
    %8 = llvm.mlir.constant(2 : i32) : i32
    llvm.call @khan_fail(%8) : (i32) -> ()
    llvm.br ^bb3
  ^bb4:  // pred: ^bb2
    %9 = llvm.srem %arg0, %arg1 : i64
    llvm.return %9 : i64
  }
}

