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
  llvm.func @khan_6469766d6f64(%arg0: i64, %arg1: i64) -> !llvm.struct<(i64, i64)> {
    llvm.br ^bb1(%arg0, %arg1 : i64, i64)
  ^bb1(%0: i64, %1: i64):  // pred: ^bb0
    %2 = llvm.call @khan_checked_div_i64(%0, %1) : (i64, i64) -> i64
    %3 = llvm.call @khan_checked_rem_i64(%0, %1) : (i64, i64) -> i64
    %4 = llvm.mlir.poison : !llvm.struct<(i64, i64)>
    %5 = llvm.insertvalue %2, %4[0] : !llvm.struct<(i64, i64)> 
    %6 = llvm.insertvalue %3, %5[1] : !llvm.struct<(i64, i64)> 
    llvm.return %6 : !llvm.struct<(i64, i64)>
  }
  llvm.func @khan_666962(%arg0: i64) -> i64 {
    llvm.br ^bb1(%arg0 : i64)
  ^bb1(%0: i64):  // pred: ^bb0
    %1 = llvm.mlir.constant(2 : i64) : i64
    %2 = llvm.icmp "slt" %0, %1 : i64
    llvm.cond_br %2, ^bb2, ^bb3
  ^bb2:  // pred: ^bb1
    llvm.br ^bb4(%0 : i64)
  ^bb3:  // pred: ^bb1
    %3 = llvm.mlir.constant(1 : i64) : i64
    %4 = llvm.sub %0, %3 : i64
    %5 = llvm.call @khan_666962(%4) : (i64) -> i64
    %6 = llvm.mlir.constant(2 : i64) : i64
    %7 = llvm.sub %0, %6 : i64
    %8 = llvm.call @khan_666962(%7) : (i64) -> i64
    %9 = llvm.add %5, %8 : i64
    llvm.br ^bb4(%9 : i64)
  ^bb4(%10: i64):  // 2 preds: ^bb2, ^bb3
    llvm.return %10 : i64
  }
  llvm.func @khan_69735f6576656e(%arg0: i64) -> i1 {
    llvm.br ^bb1(%arg0 : i64)
  ^bb1(%0: i64):  // pred: ^bb0
    %1 = llvm.mlir.constant(0 : i64) : i64
    %2 = llvm.icmp "eq" %0, %1 : i64
    llvm.cond_br %2, ^bb2, ^bb3
  ^bb2:  // pred: ^bb1
    %3 = llvm.mlir.constant(true) : i1
    llvm.br ^bb4(%3 : i1)
  ^bb3:  // pred: ^bb1
    %4 = llvm.mlir.constant(1 : i64) : i64
    %5 = llvm.sub %0, %4 : i64
    %6 = llvm.call @khan_69735f6f6464(%5) : (i64) -> i1
    llvm.br ^bb4(%6 : i1)
  ^bb4(%7: i1):  // 2 preds: ^bb2, ^bb3
    llvm.return %7 : i1
  }
  llvm.func @khan_69735f6f6464(%arg0: i64) -> i1 {
    llvm.br ^bb1(%arg0 : i64)
  ^bb1(%0: i64):  // pred: ^bb0
    %1 = llvm.mlir.constant(0 : i64) : i64
    %2 = llvm.icmp "eq" %0, %1 : i64
    llvm.cond_br %2, ^bb2, ^bb3
  ^bb2:  // pred: ^bb1
    %3 = llvm.mlir.constant(false) : i1
    llvm.br ^bb4(%3 : i1)
  ^bb3:  // pred: ^bb1
    %4 = llvm.mlir.constant(1 : i64) : i64
    %5 = llvm.sub %0, %4 : i64
    %6 = llvm.call @khan_69735f6576656e(%5) : (i64) -> i1
    llvm.br ^bb4(%6 : i1)
  ^bb4(%7: i1):  // 2 preds: ^bb2, ^bb3
    llvm.return %7 : i1
  }
  llvm.func @khan_6d61696e() {
    llvm.br ^bb1
  ^bb1:  // pred: ^bb0
    %0 = llvm.mlir.constant(-7 : i64) : i64
    %1 = llvm.mlir.constant(2 : i64) : i64
    %2 = llvm.call @khan_6469766d6f64(%0, %1) : (i64, i64) -> !llvm.struct<(i64, i64)>
    %3 = llvm.extractvalue %2[0] : !llvm.struct<(i64, i64)> 
    %4 = llvm.extractvalue %2[1] : !llvm.struct<(i64, i64)> 
    %5 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%4, %5) : (i64, i8) -> ()
    %6 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%3, %6) : (i64, i8) -> ()
    %7 = llvm.mlir.constant(17 : i64) : i64
    %8 = llvm.mlir.constant(5 : i64) : i64
    %9 = llvm.call @khan_6469766d6f64(%7, %8) : (i64, i64) -> !llvm.struct<(i64, i64)>
    %10 = llvm.extractvalue %9[0] : !llvm.struct<(i64, i64)> 
    %11 = llvm.extractvalue %9[1] : !llvm.struct<(i64, i64)> 
    %12 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%11, %12) : (i64, i8) -> ()
    %13 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%10, %13) : (i64, i8) -> ()
    %14 = llvm.mlir.constant(15 : i64) : i64
    %15 = llvm.call @khan_666962(%14) : (i64) -> i64
    %16 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%15, %16) : (i64, i8) -> ()
    %17 = llvm.mlir.constant(10 : i64) : i64
    %18 = llvm.call @khan_69735f6576656e(%17) : (i64) -> i1
    %19 = llvm.mlir.constant(1 : i8) : i8
    %20 = llvm.zext %18 : i1 to i8
    llvm.call @khan_print_bool(%20, %19) : (i8, i8) -> ()
    %21 = llvm.mlir.constant(7 : i64) : i64
    %22 = llvm.call @khan_69735f6576656e(%21) : (i64) -> i1
    %23 = llvm.mlir.constant(1 : i8) : i8
    %24 = llvm.zext %22 : i1 to i8
    llvm.call @khan_print_bool(%24, %23) : (i8, i8) -> ()
    %25 = llvm.mlir.constant(7 : i64) : i64
    %26 = llvm.call @khan_69735f6f6464(%25) : (i64) -> i1
    %27 = llvm.mlir.constant(1 : i8) : i8
    %28 = llvm.zext %26 : i1 to i8
    llvm.call @khan_print_bool(%28, %27) : (i8, i8) -> ()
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

