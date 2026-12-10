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
    %0 = llvm.mlir.constant(-7 : i64) : i64
    %1 = llvm.mlir.constant(2 : i64) : i64
    %2 = llvm.call @khan_checked_div_i64(%0, %1) : (i64, i64) -> i64
    %3 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%2, %3) : (i64, i8) -> ()
    %4 = llvm.mlir.constant(-7 : i64) : i64
    %5 = llvm.mlir.constant(2 : i64) : i64
    %6 = llvm.call @khan_checked_rem_i64(%4, %5) : (i64, i64) -> i64
    %7 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%6, %7) : (i64, i8) -> ()
    %8 = llvm.mlir.constant(7 : i64) : i64
    %9 = llvm.mlir.constant(-2 : i64) : i64
    %10 = llvm.call @khan_checked_div_i64(%8, %9) : (i64, i64) -> i64
    %11 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%10, %11) : (i64, i8) -> ()
    %12 = llvm.mlir.constant(7 : i64) : i64
    %13 = llvm.mlir.constant(-2 : i64) : i64
    %14 = llvm.call @khan_checked_rem_i64(%12, %13) : (i64, i64) -> i64
    %15 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%14, %15) : (i64, i8) -> ()
    %16 = llvm.mlir.constant(-7 : i64) : i64
    %17 = llvm.mlir.constant(-2 : i64) : i64
    %18 = llvm.call @khan_checked_div_i64(%16, %17) : (i64, i64) -> i64
    %19 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%18, %19) : (i64, i8) -> ()
    %20 = llvm.mlir.constant(-7 : i64) : i64
    %21 = llvm.mlir.constant(-2 : i64) : i64
    %22 = llvm.call @khan_checked_rem_i64(%20, %21) : (i64, i64) -> i64
    %23 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%22, %23) : (i64, i8) -> ()
    %24 = llvm.mlir.constant(-7 : i32) : i32
    %25 = llvm.mlir.constant(2 : i32) : i32
    %26 = llvm.call @khan_checked_div_i32(%24, %25) : (i32, i32) -> i32
    %27 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i32(%26, %27) : (i32, i8) -> ()
    %28 = llvm.mlir.constant(-7 : i32) : i32
    %29 = llvm.mlir.constant(2 : i32) : i32
    %30 = llvm.call @khan_checked_rem_i32(%28, %29) : (i32, i32) -> i32
    %31 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i32(%30, %31) : (i32, i8) -> ()
    %32 = llvm.mlir.constant(-9223372036854775808 : i64) : i64
    %33 = llvm.mlir.constant(1 : i64) : i64
    %34 = llvm.call @khan_checked_div_i64(%32, %33) : (i64, i64) -> i64
    %35 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%34, %35) : (i64, i8) -> ()
    %36 = llvm.mlir.constant(-9223372036854775808 : i64) : i64
    %37 = llvm.mlir.constant(1 : i64) : i64
    %38 = llvm.call @khan_checked_rem_i64(%36, %37) : (i64, i64) -> i64
    %39 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%38, %39) : (i64, i8) -> ()
    %40 = llvm.mlir.constant(-2147483648 : i32) : i32
    %41 = llvm.mlir.constant(1 : i32) : i32
    %42 = llvm.call @khan_checked_div_i32(%40, %41) : (i32, i32) -> i32
    %43 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i32(%42, %43) : (i32, i8) -> ()
    llvm.return
  }
  llvm.func @khan_checked_div_i32(%arg0: i32, %arg1: i32) -> i32 attributes {sym_visibility = "private"} {
    %0 = llvm.mlir.constant(0 : i32) : i32
    %1 = llvm.icmp "eq" %arg1, %0 : i32
    llvm.cond_br %1, ^bb1, ^bb2
  ^bb1:  // 2 preds: ^bb0, ^bb1
    %2 = llvm.mlir.constant(1 : i32) : i32
    llvm.call @khan_fail(%2) : (i32) -> ()
    llvm.br ^bb1
  ^bb2:  // pred: ^bb0
    %3 = llvm.mlir.constant(-2147483648 : i32) : i32
    %4 = llvm.mlir.constant(-1 : i32) : i32
    %5 = llvm.icmp "eq" %arg0, %3 : i32
    %6 = llvm.icmp "eq" %arg1, %4 : i32
    %7 = llvm.and %5, %6 : i1
    llvm.cond_br %7, ^bb3, ^bb4
  ^bb3:  // 2 preds: ^bb2, ^bb3
    %8 = llvm.mlir.constant(2 : i32) : i32
    llvm.call @khan_fail(%8) : (i32) -> ()
    llvm.br ^bb3
  ^bb4:  // pred: ^bb2
    %9 = llvm.sdiv %arg0, %arg1 : i32
    llvm.return %9 : i32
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
  llvm.func @khan_checked_rem_i32(%arg0: i32, %arg1: i32) -> i32 attributes {sym_visibility = "private"} {
    %0 = llvm.mlir.constant(0 : i32) : i32
    %1 = llvm.icmp "eq" %arg1, %0 : i32
    llvm.cond_br %1, ^bb1, ^bb2
  ^bb1:  // 2 preds: ^bb0, ^bb1
    %2 = llvm.mlir.constant(1 : i32) : i32
    llvm.call @khan_fail(%2) : (i32) -> ()
    llvm.br ^bb1
  ^bb2:  // pred: ^bb0
    %3 = llvm.mlir.constant(-2147483648 : i32) : i32
    %4 = llvm.mlir.constant(-1 : i32) : i32
    %5 = llvm.icmp "eq" %arg0, %3 : i32
    %6 = llvm.icmp "eq" %arg1, %4 : i32
    %7 = llvm.and %5, %6 : i1
    llvm.cond_br %7, ^bb3, ^bb4
  ^bb3:  // 2 preds: ^bb2, ^bb3
    %8 = llvm.mlir.constant(2 : i32) : i32
    llvm.call @khan_fail(%8) : (i32) -> ()
    llvm.br ^bb3
  ^bb4:  // pred: ^bb2
    %9 = llvm.srem %arg0, %arg1 : i32
    llvm.return %9 : i32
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

