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
    %0 = llvm.mlir.constant(true) : i1
    %1 = llvm.mlir.constant(true) : i1
    %2 = llvm.mlir.constant(1 : i8) : i8
    %3 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_bool(%3, %2) : (i8, i8) -> ()
    %4 = llvm.mlir.constant(true) : i1
    %5 = llvm.mlir.constant(false) : i1
    %6 = llvm.mlir.constant(1 : i8) : i8
    %7 = llvm.mlir.constant(0 : i8) : i8
    llvm.call @khan_print_bool(%7, %6) : (i8, i8) -> ()
    %8 = llvm.mlir.constant(false) : i1
    %9 = llvm.mlir.constant(false) : i1
    %10 = llvm.mlir.constant(1 : i8) : i8
    %11 = llvm.mlir.constant(0 : i8) : i8
    llvm.call @khan_print_bool(%11, %10) : (i8, i8) -> ()
    %12 = llvm.mlir.constant(true) : i1
    %13 = llvm.mlir.constant(false) : i1
    %14 = llvm.mlir.constant(1 : i8) : i8
    %15 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_bool(%15, %14) : (i8, i8) -> ()
    %16 = llvm.mlir.constant(true) : i1
    %17 = llvm.mlir.constant(true) : i1
    %18 = llvm.mlir.constant(false) : i1
    %19 = llvm.mlir.constant(1 : i8) : i8
    %20 = llvm.zext %18 : i1 to i8
    llvm.call @khan_print_bool(%20, %19) : (i8, i8) -> ()
    %21 = llvm.mlir.constant(false) : i1
    %22 = llvm.mlir.constant(true) : i1
    %23 = llvm.mlir.constant(1 : i8) : i8
    %24 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_bool(%24, %23) : (i8, i8) -> ()
    %25 = llvm.mlir.constant(3 : i64) : i64
    %26 = llvm.mlir.constant(3 : i64) : i64
    %27 = llvm.mlir.constant(true) : i1
    %28 = llvm.mlir.constant(1 : i8) : i8
    %29 = llvm.zext %27 : i1 to i8
    llvm.call @khan_print_bool(%29, %28) : (i8, i8) -> ()
    %30 = llvm.mlir.constant(3 : i64) : i64
    %31 = llvm.mlir.constant(4 : i64) : i64
    %32 = llvm.mlir.constant(true) : i1
    %33 = llvm.mlir.constant(1 : i8) : i8
    %34 = llvm.zext %32 : i1 to i8
    llvm.call @khan_print_bool(%34, %33) : (i8, i8) -> ()
    %35 = llvm.mlir.constant(-1 : i64) : i64
    %36 = llvm.mlir.constant(0 : i64) : i64
    %37 = llvm.mlir.constant(true) : i1
    %38 = llvm.mlir.constant(1 : i8) : i8
    %39 = llvm.zext %37 : i1 to i8
    llvm.call @khan_print_bool(%39, %38) : (i8, i8) -> ()
    %40 = llvm.mlir.constant(5 : i32) : i32
    %41 = llvm.mlir.constant(5 : i32) : i32
    %42 = llvm.mlir.constant(true) : i1
    %43 = llvm.mlir.constant(1 : i8) : i8
    %44 = llvm.zext %42 : i1 to i8
    llvm.call @khan_print_bool(%44, %43) : (i8, i8) -> ()
    %45 = llvm.mlir.constant(5 : i64) : i64
    %46 = llvm.mlir.constant(4 : i64) : i64
    %47 = llvm.mlir.constant(true) : i1
    %48 = llvm.mlir.constant(1 : i8) : i8
    %49 = llvm.zext %47 : i1 to i8
    llvm.call @khan_print_bool(%49, %48) : (i8, i8) -> ()
    %50 = llvm.mlir.constant(4 : i64) : i64
    %51 = llvm.mlir.constant(5 : i64) : i64
    %52 = llvm.mlir.constant(false) : i1
    %53 = llvm.mlir.constant(1 : i8) : i8
    %54 = llvm.zext %52 : i1 to i8
    llvm.call @khan_print_bool(%54, %53) : (i8, i8) -> ()
    %55 = llvm.mlir.constant(true) : i1
    %56 = llvm.mlir.constant(false) : i1
    %57 = llvm.mlir.constant(false) : i1
    %58 = llvm.mlir.constant(1 : i8) : i8
    %59 = llvm.zext %57 : i1 to i8
    llvm.call @khan_print_bool(%59, %58) : (i8, i8) -> ()
    llvm.return
  }
}

