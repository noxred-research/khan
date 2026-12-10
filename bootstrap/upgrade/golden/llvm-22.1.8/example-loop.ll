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
  br label %2

2:                                                ; preds = %5, %1
  %3 = phi i64 [ %7, %5 ], [ 0, %1 ]
  %4 = icmp slt i64 %3, 10
  br i1 %4, label %5, label %8

5:                                                ; preds = %2
  %6 = phi i64 [ %3, %2 ]
  %7 = add i64 %6, 1
  br label %2

8:                                                ; preds = %2
  %9 = phi i64 [ %3, %2 ]
  %10 = icmp eq i64 %9, 10
  br i1 %10, label %11, label %13

11:                                               ; preds = %8
  %12 = phi i64 [ %9, %8 ]
  call void @khan_print_i64(i64 42, i8 1)
  br label %15

13:                                               ; preds = %8
  %14 = phi i64 [ %9, %8 ]
  call void @khan_print_i64(i64 99, i8 1)
  br label %15

15:                                               ; preds = %11, %13
  %16 = phi i64 [ %14, %13 ], [ %12, %11 ]
  ret void
}

!llvm.module.flags = !{!0}

!0 = !{i32 2, !"Debug Info Version", i32 3}
