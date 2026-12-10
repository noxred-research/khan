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
  llvm.func @khan_636f6c6c61747a(%arg0: i64) -> i64 {
    llvm.br ^bb1(%arg0 : i64)
  ^bb1(%0: i64):  // pred: ^bb0
    %1 = llvm.mlir.constant(0 : i64) : i64
    llvm.br ^bb2(%1, %0 : i64, i64)
  ^bb2(%2: i64, %3: i64):  // 2 preds: ^bb1, ^bb7
    %4 = llvm.mlir.constant(1 : i64) : i64
    %5 = llvm.icmp "ne" %3, %4 : i64
    llvm.cond_br %5, ^bb3(%2, %3 : i64, i64), ^bb4(%2, %3 : i64, i64)
  ^bb3(%6: i64, %7: i64):  // pred: ^bb2
    %8 = llvm.mlir.constant(2 : i64) : i64
    %9 = llvm.call @khan_checked_rem_i64(%7, %8) : (i64, i64) -> i64
    %10 = llvm.mlir.constant(0 : i64) : i64
    %11 = llvm.icmp "eq" %9, %10 : i64
    llvm.cond_br %11, ^bb5(%6, %7 : i64, i64), ^bb6(%6, %7 : i64, i64)
  ^bb4(%12: i64, %13: i64):  // pred: ^bb2
    llvm.return %12 : i64
  ^bb5(%14: i64, %15: i64):  // pred: ^bb3
    %16 = llvm.mlir.constant(2 : i64) : i64
    %17 = llvm.call @khan_checked_div_i64(%15, %16) : (i64, i64) -> i64
    llvm.br ^bb7(%14, %17 : i64, i64)
  ^bb6(%18: i64, %19: i64):  // pred: ^bb3
    %20 = llvm.mlir.constant(3 : i64) : i64
    %21 = llvm.mul %19, %20 : i64
    %22 = llvm.mlir.constant(1 : i64) : i64
    %23 = llvm.add %21, %22 : i64
    llvm.br ^bb7(%18, %23 : i64, i64)
  ^bb7(%24: i64, %25: i64):  // 2 preds: ^bb5, ^bb6
    %26 = llvm.mlir.constant(1 : i64) : i64
    %27 = llvm.add %24, %26 : i64
    llvm.br ^bb2(%27, %25 : i64, i64)
  }
  llvm.func @khan_73756d5f746f(%arg0: i64) -> i64 {
    llvm.br ^bb1(%arg0 : i64)
  ^bb1(%0: i64):  // pred: ^bb0
    %1 = llvm.mlir.constant(0 : i64) : i64
    %2 = llvm.mlir.constant(1 : i64) : i64
    llvm.br ^bb2(%1, %2 : i64, i64)
  ^bb2(%3: i64, %4: i64):  // 2 preds: ^bb1, ^bb3
    %5 = llvm.icmp "sle" %4, %0 : i64
    llvm.cond_br %5, ^bb3(%3, %4 : i64, i64), ^bb4(%3, %4 : i64, i64)
  ^bb3(%6: i64, %7: i64):  // pred: ^bb2
    %8 = llvm.add %7, %6 : i64
    %9 = llvm.mlir.constant(1 : i64) : i64
    %10 = llvm.add %7, %9 : i64
    llvm.br ^bb2(%8, %10 : i64, i64)
  ^bb4(%11: i64, %12: i64):  // pred: ^bb2
    llvm.return %11 : i64
  }
  llvm.func @khan_636c617373696679(%arg0: i64) -> i64 {
    llvm.br ^bb1(%arg0 : i64)
  ^bb1(%0: i64):  // pred: ^bb0
    %1 = llvm.mlir.constant(0 : i64) : i64
    %2 = llvm.icmp "slt" %0, %1 : i64
    llvm.cond_br %2, ^bb2, ^bb3
  ^bb2:  // pred: ^bb1
    %3 = llvm.mlir.constant(-1 : i64) : i64
    llvm.br ^bb10(%3 : i64)
  ^bb3:  // pred: ^bb1
    %4 = llvm.mlir.constant(0 : i64) : i64
    %5 = llvm.icmp "eq" %0, %4 : i64
    llvm.cond_br %5, ^bb4, ^bb5
  ^bb4:  // pred: ^bb3
    %6 = llvm.mlir.constant(0 : i64) : i64
    llvm.br ^bb9(%6 : i64)
  ^bb5:  // pred: ^bb3
    %7 = llvm.mlir.constant(100 : i64) : i64
    %8 = llvm.icmp "sgt" %0, %7 : i64
    llvm.cond_br %8, ^bb6, ^bb7
  ^bb6:  // pred: ^bb5
    %9 = llvm.mlir.constant(2 : i64) : i64
    llvm.br ^bb8(%9 : i64)
  ^bb7:  // pred: ^bb5
    %10 = llvm.mlir.constant(1 : i64) : i64
    llvm.br ^bb8(%10 : i64)
  ^bb8(%11: i64):  // 2 preds: ^bb6, ^bb7
    llvm.br ^bb9(%11 : i64)
  ^bb9(%12: i64):  // 2 preds: ^bb4, ^bb8
    llvm.br ^bb10(%12 : i64)
  ^bb10(%13: i64):  // 2 preds: ^bb2, ^bb9
    llvm.return %13 : i64
  }
  llvm.func @khan_6d61696e() {
    llvm.br ^bb1
  ^bb1:  // pred: ^bb0
    %0 = llvm.mlir.constant(27 : i64) : i64
    %1 = llvm.call @khan_636f6c6c61747a(%0) : (i64) -> i64
    %2 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%1, %2) : (i64, i8) -> ()
    %3 = llvm.mlir.constant(1 : i64) : i64
    %4 = llvm.call @khan_636f6c6c61747a(%3) : (i64) -> i64
    %5 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%4, %5) : (i64, i8) -> ()
    %6 = llvm.mlir.constant(6 : i64) : i64
    %7 = llvm.call @khan_636f6c6c61747a(%6) : (i64) -> i64
    %8 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%7, %8) : (i64, i8) -> ()
    %9 = llvm.mlir.constant(100 : i64) : i64
    %10 = llvm.call @khan_73756d5f746f(%9) : (i64) -> i64
    %11 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%10, %11) : (i64, i8) -> ()
    %12 = llvm.mlir.constant(-5 : i64) : i64
    %13 = llvm.call @khan_636c617373696679(%12) : (i64) -> i64
    %14 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%13, %14) : (i64, i8) -> ()
    %15 = llvm.mlir.constant(0 : i64) : i64
    %16 = llvm.call @khan_636c617373696679(%15) : (i64) -> i64
    %17 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%16, %17) : (i64, i8) -> ()
    %18 = llvm.mlir.constant(50 : i64) : i64
    %19 = llvm.call @khan_636c617373696679(%18) : (i64) -> i64
    %20 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%19, %20) : (i64, i8) -> ()
    %21 = llvm.mlir.constant(500 : i64) : i64
    %22 = llvm.call @khan_636c617373696679(%21) : (i64) -> i64
    %23 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%22, %23) : (i64, i8) -> ()
    llvm.return
  }
  llvm.func @khan_checked_div_i64(%arg0: i64, %arg1: i64) -> i64 attributes {sym_visibility = "private"} {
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
    %9 = llvm.sdiv %arg0, %arg1 : i64
    llvm.return %9 : i64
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

