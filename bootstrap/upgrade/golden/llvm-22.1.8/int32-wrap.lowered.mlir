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
    %0 = llvm.mlir.constant(2147483647 : i32) : i32
    %1 = llvm.mlir.constant(1 : i32) : i32
    %2 = llvm.mlir.constant(-2147483648 : i32) : i32
    %3 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i32(%2, %3) : (i32, i8) -> ()
    %4 = llvm.mlir.constant(-2147483648 : i32) : i32
    %5 = llvm.mlir.constant(1 : i32) : i32
    %6 = llvm.mlir.constant(2147483647 : i32) : i32
    %7 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i32(%6, %7) : (i32, i8) -> ()
    %8 = llvm.mlir.constant(65536 : i32) : i32
    %9 = llvm.mlir.constant(65536 : i32) : i32
    %10 = llvm.mlir.constant(0 : i32) : i32
    %11 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i32(%10, %11) : (i32, i8) -> ()
    %12 = llvm.mlir.constant(2147483647 : i32) : i32
    %13 = llvm.mlir.constant(2 : i32) : i32
    %14 = llvm.mlir.constant(-2 : i32) : i32
    %15 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i32(%14, %15) : (i32, i8) -> ()
    %16 = llvm.mlir.constant(-2147483648 : i32) : i32
    %17 = llvm.mlir.constant(0 : i32) : i32
    %18 = llvm.mlir.constant(-2147483648 : i32) : i32
    %19 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i32(%18, %19) : (i32, i8) -> ()
    %20 = llvm.mlir.constant(2147483647 : i32) : i32
    %21 = llvm.mlir.constant(2147483647 : i64) : i64
    %22 = llvm.mlir.constant(1 : i64) : i64
    %23 = llvm.add %21, %22 : i64
    %24 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%23, %24) : (i64, i8) -> ()
    %25 = llvm.mlir.constant(-1 : i32) : i32
    %26 = llvm.mlir.constant(-1 : i64) : i64
    %27 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i64(%26, %27) : (i64, i8) -> ()
    %28 = llvm.mlir.constant(3000 : i64) : i64
    %29 = llvm.call @khan_cast_i64_i32(%28) : (i64) -> i32
    %30 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_i32(%29, %30) : (i32, i8) -> ()
    llvm.return
  }
  llvm.func @khan_cast_i64_i32(%arg0: i64) -> i32 attributes {sym_visibility = "private"} {
    %0 = llvm.mlir.constant(-2147483648 : i64) : i64
    %1 = llvm.mlir.constant(2147483647 : i64) : i64
    %2 = llvm.icmp "slt" %arg0, %0 : i64
    %3 = llvm.icmp "sgt" %arg0, %1 : i64
    %4 = llvm.or %2, %3 : i1
    llvm.cond_br %4, ^bb1, ^bb2
  ^bb1:  // 2 preds: ^bb0, ^bb1
    %5 = llvm.mlir.constant(4 : i32) : i32
    llvm.call @khan_fail(%5) : (i32) -> ()
    llvm.br ^bb1
  ^bb2:  // pred: ^bb0
    %6 = llvm.trunc %arg0 : i64 to i32
    llvm.return %6 : i32
  }
}

