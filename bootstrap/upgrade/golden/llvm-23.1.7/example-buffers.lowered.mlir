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
  llvm.func @khan_66696c6c(%arg0: i64) {
    llvm.br ^bb1(%arg0 : i64)
  ^bb1(%0: i64):  // pred: ^bb0
    %1 = llvm.mlir.constant(0 : i64) : i64
    llvm.br ^bb2(%1 : i64)
  ^bb2(%2: i64):  // 2 preds: ^bb1, ^bb3
    %3 = llvm.call @khan_buffer_len(%0) : (i64) -> i64
    %4 = llvm.icmp "slt" %2, %3 : i64
    llvm.cond_br %4, ^bb3(%2 : i64), ^bb4(%2 : i64)
  ^bb3(%5: i64):  // pred: ^bb2
    %6 = llvm.mlir.constant(1 : i64) : i64
    %7 = llvm.add %5, %6 : i64
    llvm.call @khan_buffer_set(%0, %5, %7) : (i64, i64, i64) -> ()
    %8 = llvm.mlir.constant(1 : i64) : i64
    %9 = llvm.add %5, %8 : i64
    llvm.br ^bb2(%9 : i64)
  ^bb4(%10: i64):  // pred: ^bb2
    llvm.return
  }
  llvm.func @khan_73756d(%arg0: i64) -> i64 {
    llvm.br ^bb1(%arg0 : i64)
  ^bb1(%0: i64):  // pred: ^bb0
    %1 = llvm.mlir.constant(0 : i64) : i64
    %2 = llvm.mlir.constant(0 : i64) : i64
    llvm.br ^bb2(%1, %2 : i64, i64)
  ^bb2(%3: i64, %4: i64):  // 2 preds: ^bb1, ^bb3
    %5 = llvm.call @khan_buffer_len(%0) : (i64) -> i64
    %6 = llvm.icmp "slt" %4, %5 : i64
    llvm.cond_br %6, ^bb3(%3, %4 : i64, i64), ^bb4(%3, %4 : i64, i64)
  ^bb3(%7: i64, %8: i64):  // pred: ^bb2
    %9 = llvm.call @khan_buffer_get(%0, %8) : (i64, i64) -> i64
    %10 = llvm.add %9, %7 : i64
    %11 = llvm.mlir.constant(1 : i64) : i64
    %12 = llvm.add %8, %11 : i64
    llvm.br ^bb2(%10, %12 : i64, i64)
  ^bb4(%13: i64, %14: i64):  // pred: ^bb2
    llvm.return %13 : i64
  }
  llvm.func @khan_7472616e73666572(%arg0: i64) -> i64 {
    llvm.br ^bb1(%arg0 : i64)
  ^bb1(%0: i64):  // pred: ^bb0
    %1 = llvm.call @khan_buffer_move(%0) : (i64) -> i64
    %2 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_buffer_drop(%0, %2) : (i64, i8) -> ()
    llvm.return %1 : i64
  }
  llvm.func @khan_6d61696e() {
    llvm.br ^bb1
  ^bb1:  // pred: ^bb0
    %0 = llvm.mlir.constant(4 : i64) : i64
    %1 = llvm.call @khan_buffer_new(%0) : (i64) -> i64
    %2 = llvm.call @khan_buffer_move(%1) : (i64) -> i64
    llvm.call @khan_66696c6c(%2) : (i64) -> ()
    %3 = llvm.call @khan_73756d(%2) : (i64) -> i64
    %4 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%3, %4) : (i64, i8) -> ()
    %5 = llvm.call @khan_buffer_move(%2) : (i64) -> i64
    %6 = llvm.call @khan_7472616e73666572(%5) : (i64) -> i64
    %7 = llvm.call @khan_buffer_move(%6) : (i64) -> i64
    %8 = llvm.call @khan_buffer_len(%7) : (i64) -> i64
    %9 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%8, %9) : (i64, i8) -> ()
    %10 = llvm.mlir.constant(3 : i64) : i64
    %11 = llvm.call @khan_buffer_get(%7, %10) : (i64, i64) -> i64
    %12 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%11, %12) : (i64, i8) -> ()
    %13 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_buffer_drop(%7, %13) : (i64, i8) -> ()
    %14 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_buffer_drop(%2, %14) : (i64, i8) -> ()
    llvm.return
  }
}

