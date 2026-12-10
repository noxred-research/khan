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
    %0 = llvm.mlir.constant(1000 : i64) : i64
    %1 = llvm.call @khan_buffer_new(%0) : (i64) -> i64
    %2 = llvm.call @khan_buffer_move(%1) : (i64) -> i64
    %3 = llvm.mlir.constant(0 : i64) : i64
    llvm.br ^bb2(%3 : i64)
  ^bb2(%4: i64):  // 2 preds: ^bb1, ^bb3
    %5 = llvm.mlir.constant(1000 : i64) : i64
    %6 = llvm.icmp "slt" %4, %5 : i64
    llvm.cond_br %6, ^bb3(%4 : i64), ^bb4(%4 : i64)
  ^bb3(%7: i64):  // pred: ^bb2
    %8 = llvm.mul %7, %7 : i64
    llvm.call @khan_buffer_set(%2, %7, %8) : (i64, i64, i64) -> ()
    %9 = llvm.mlir.constant(1 : i64) : i64
    %10 = llvm.add %7, %9 : i64
    llvm.br ^bb2(%10 : i64)
  ^bb4(%11: i64):  // pred: ^bb2
    %12 = llvm.mlir.constant(0 : i64) : i64
    %13 = llvm.mlir.constant(0 : i64) : i64
    llvm.br ^bb5(%12, %13 : i64, i64)
  ^bb5(%14: i64, %15: i64):  // 2 preds: ^bb4, ^bb6
    %16 = llvm.mlir.constant(1000 : i64) : i64
    %17 = llvm.icmp "slt" %15, %16 : i64
    llvm.cond_br %17, ^bb6(%14, %15 : i64, i64), ^bb7(%14, %15 : i64, i64)
  ^bb6(%18: i64, %19: i64):  // pred: ^bb5
    %20 = llvm.call @khan_buffer_get(%2, %19) : (i64, i64) -> i64
    %21 = llvm.add %20, %18 : i64
    %22 = llvm.mlir.constant(1 : i64) : i64
    %23 = llvm.add %19, %22 : i64
    llvm.br ^bb5(%21, %23 : i64, i64)
  ^bb7(%24: i64, %25: i64):  // pred: ^bb5
    %26 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%24, %26) : (i64, i8) -> ()
    %27 = llvm.call @khan_buffer_len(%2) : (i64) -> i64
    %28 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%27, %28) : (i64, i8) -> ()
    %29 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_buffer_drop(%2, %29) : (i64, i8) -> ()
    llvm.return
  }
}

