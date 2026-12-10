; ModuleID = 'LLVMDialectModule'
source_filename = "LLVMDialectModule"

declare void @khan_fail(i32)

declare void @khan_print_i64(i64, i8)

declare void @khan_print_i32(i32, i8)

declare void @khan_print_bool(i8, i8)

declare void @khan_print_f32(float, i8)

declare void @khan_print_f64(double, i8)

declare i64 @khan_buffer_new(i64)

declare i64 @khan_buffer_move(i64)

declare i64 @khan_buffer_len(i64)

declare i64 @khan_buffer_get(i64, i64)

declare void @khan_buffer_set(i64, i64, i64)

declare void @khan_buffer_drop(i64, i8)

define void @khan_6d61696e() {
  br label %1

1:                                                ; preds = %0
  %2 = call i64 @khan_buffer_new(i64 1000)
  %3 = call i64 @khan_buffer_move(i64 %2)
  br label %4

4:                                                ; preds = %7, %1
  %5 = phi i64 [ %10, %7 ], [ 0, %1 ]
  %6 = icmp slt i64 %5, 1000
  br i1 %6, label %7, label %11

7:                                                ; preds = %4
  %8 = phi i64 [ %5, %4 ]
  %9 = mul i64 %8, %8
  call void @khan_buffer_set(i64 %3, i64 %8, i64 %9)
  %10 = add i64 %8, 1
  br label %4

11:                                               ; preds = %4
  %12 = phi i64 [ %5, %4 ]
  br label %13

13:                                               ; preds = %17, %11
  %14 = phi i64 [ %21, %17 ], [ 0, %11 ]
  %15 = phi i64 [ %22, %17 ], [ 0, %11 ]
  %16 = icmp slt i64 %15, 1000
  br i1 %16, label %17, label %23

17:                                               ; preds = %13
  %18 = phi i64 [ %14, %13 ]
  %19 = phi i64 [ %15, %13 ]
  %20 = call i64 @khan_buffer_get(i64 %3, i64 %19)
  %21 = add i64 %20, %18
  %22 = add i64 %19, 1
  br label %13

23:                                               ; preds = %13
  %24 = phi i64 [ %14, %13 ]
  %25 = phi i64 [ %15, %13 ]
  call void @khan_print_i64(i64 %24, i8 1)
  %26 = call i64 @khan_buffer_len(i64 %3)
  call void @khan_print_i64(i64 %26, i8 1)
  call void @khan_buffer_drop(i64 %3, i8 1)
  ret void
}

!llvm.module.flags = !{!0}

!0 = !{i32 2, !"Debug Info Version", i32 3}
