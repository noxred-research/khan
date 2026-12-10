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

define void @khan_66696c6c(i64 %0) {
  br label %2

2:                                                ; preds = %1
  %3 = phi i64 [ %0, %1 ]
  br label %4

4:                                                ; preds = %8, %2
  %5 = phi i64 [ %11, %8 ], [ 0, %2 ]
  %6 = call i64 @khan_buffer_len(i64 %3)
  %7 = icmp slt i64 %5, %6
  br i1 %7, label %8, label %12

8:                                                ; preds = %4
  %9 = phi i64 [ %5, %4 ]
  %10 = add i64 %9, 1
  call void @khan_buffer_set(i64 %3, i64 %9, i64 %10)
  %11 = add i64 %9, 1
  br label %4

12:                                               ; preds = %4
  %13 = phi i64 [ %5, %4 ]
  ret void
}

define i64 @khan_73756d(i64 %0) {
  br label %2

2:                                                ; preds = %1
  %3 = phi i64 [ %0, %1 ]
  br label %4

4:                                                ; preds = %9, %2
  %5 = phi i64 [ %13, %9 ], [ 0, %2 ]
  %6 = phi i64 [ %14, %9 ], [ 0, %2 ]
  %7 = call i64 @khan_buffer_len(i64 %3)
  %8 = icmp slt i64 %6, %7
  br i1 %8, label %9, label %15

9:                                                ; preds = %4
  %10 = phi i64 [ %5, %4 ]
  %11 = phi i64 [ %6, %4 ]
  %12 = call i64 @khan_buffer_get(i64 %3, i64 %11)
  %13 = add i64 %12, %10
  %14 = add i64 %11, 1
  br label %4

15:                                               ; preds = %4
  %16 = phi i64 [ %5, %4 ]
  %17 = phi i64 [ %6, %4 ]
  ret i64 %16
}

define i64 @khan_7472616e73666572(i64 %0) {
  br label %2

2:                                                ; preds = %1
  %3 = phi i64 [ %0, %1 ]
  %4 = call i64 @khan_buffer_move(i64 %3)
  call void @khan_buffer_drop(i64 %3, i8 1)
  ret i64 %4
}

define void @khan_6d61696e() {
  br label %1

1:                                                ; preds = %0
  %2 = call i64 @khan_buffer_new(i64 4)
  %3 = call i64 @khan_buffer_move(i64 %2)
  call void @khan_66696c6c(i64 %3)
  %4 = call i64 @khan_73756d(i64 %3)
  call void @khan_print_i64(i64 %4, i8 1)
  %5 = call i64 @khan_buffer_move(i64 %3)
  %6 = call i64 @khan_7472616e73666572(i64 %5)
  %7 = call i64 @khan_buffer_move(i64 %6)
  %8 = call i64 @khan_buffer_len(i64 %7)
  call void @khan_print_i64(i64 %8, i8 1)
  %9 = call i64 @khan_buffer_get(i64 %7, i64 3)
  call void @khan_print_i64(i64 %9, i8 1)
  call void @khan_buffer_drop(i64 %7, i8 1)
  call void @khan_buffer_drop(i64 %3, i8 1)
  ret void
}

!llvm.module.flags = !{!0}

!0 = !{i32 2, !"Debug Info Version", i32 3}
