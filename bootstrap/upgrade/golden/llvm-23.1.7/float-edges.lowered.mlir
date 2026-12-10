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
    %0 = llvm.mlir.constant(1.000000e-01 : f64) : f64
    %1 = llvm.mlir.constant(2.000000e-01 : f64) : f64
    %2 = llvm.mlir.constant(0.30000000000000004 : f64) : f64
    %3 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f64(%2, %3) : (f64, i8) -> ()
    %4 = llvm.mlir.constant(1.000000e+00 : f64) : f64
    %5 = llvm.mlir.constant(0.000000e+00 : f64) : f64
    %6 = llvm.mlir.constant(0x7FF0000000000000 : f64) : f64
    %7 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f64(%6, %7) : (f64, i8) -> ()
    %8 = llvm.mlir.constant(-1.000000e+00 : f64) : f64
    %9 = llvm.mlir.constant(0.000000e+00 : f64) : f64
    %10 = llvm.mlir.constant(0xFFF0000000000000 : f64) : f64
    %11 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f64(%10, %11) : (f64, i8) -> ()
    %12 = llvm.mlir.constant(0.000000e+00 : f64) : f64
    %13 = llvm.mlir.constant(0.000000e+00 : f64) : f64
    %14 = llvm.mlir.constant(0x7FF8000000000000 : f64) : f64
    %15 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f64(%14, %15) : (f64, i8) -> ()
    %16 = llvm.fcmp "oeq" %14, %14 : f64
    %17 = llvm.mlir.constant(1 : i8) : i8
    %18 = llvm.zext %16 : i1 to i8
    llvm.call @khan_print_bool(%18, %17) : (i8, i8) -> ()
    %19 = llvm.fcmp "une" %14, %14 : f64
    %20 = llvm.mlir.constant(1 : i8) : i8
    %21 = llvm.zext %19 : i1 to i8
    llvm.call @khan_print_bool(%21, %20) : (i8, i8) -> ()
    %22 = llvm.mlir.constant(1.000000e+00 : f64) : f64
    %23 = llvm.fcmp "olt" %14, %22 : f64
    %24 = llvm.mlir.constant(1 : i8) : i8
    %25 = llvm.zext %23 : i1 to i8
    llvm.call @khan_print_bool(%25, %24) : (i8, i8) -> ()
    %26 = llvm.mlir.constant(1.000000e+00 : f64) : f64
    %27 = llvm.fcmp "ogt" %14, %26 : f64
    %28 = llvm.mlir.constant(1 : i8) : i8
    %29 = llvm.zext %27 : i1 to i8
    llvm.call @khan_print_bool(%29, %28) : (i8, i8) -> ()
    %30 = llvm.mlir.constant(0.000000e+00 : f64) : f64
    %31 = llvm.mlir.constant(-0.000000e+00 : f64) : f64
    %32 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f64(%31, %32) : (f64, i8) -> ()
    %33 = llvm.mlir.constant(-0.000000e+00 : f64) : f64
    %34 = llvm.mlir.constant(0.000000e+00 : f64) : f64
    %35 = llvm.mlir.constant(true) : i1
    %36 = llvm.mlir.constant(1 : i8) : i8
    %37 = llvm.zext %35 : i1 to i8
    llvm.call @khan_print_bool(%37, %36) : (i8, i8) -> ()
    %38 = llvm.mlir.constant(1.000000e-01 : f32) : f32
    %39 = llvm.mlir.constant(2.000000e-01 : f32) : f32
    %40 = llvm.mlir.constant(3.000000e-01 : f32) : f32
    %41 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f32(%40, %41) : (f32, i8) -> ()
    %42 = llvm.mlir.constant(0x4B800000 : f32) : f32
    %43 = llvm.mlir.constant(1.000000e+00 : f32) : f32
    %44 = llvm.mlir.constant(0x4B800000 : f32) : f32
    %45 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f32(%44, %45) : (f32, i8) -> ()
    %46 = llvm.mlir.constant(1.000000e+00 : f64) : f64
    %47 = llvm.mlir.constant(3.000000e+00 : f64) : f64
    %48 = llvm.mlir.constant(0.33333333333333331 : f64) : f64
    %49 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f64(%48, %49) : (f64, i8) -> ()
    %50 = llvm.mlir.constant(1.000000e+00 : f32) : f32
    %51 = llvm.mlir.constant(3.000000e+00 : f32) : f32
    %52 = llvm.mlir.constant(0.333333343 : f32) : f32
    %53 = llvm.mlir.constant(1 : i8) : i8
    llvm.call @khan_print_f32(%52, %53) : (f32, i8) -> ()
    llvm.return
  }
}

