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

define { i64, i64 } @khan_6469766d6f64(i64 %0, i64 %1) {
  br label %3

3:                                                ; preds = %2
  %4 = phi i64 [ %0, %2 ]
  %5 = phi i64 [ %1, %2 ]
  %6 = call i64 @khan_checked_div_i64(i64 %4, i64 %5)
  %7 = call i64 @khan_checked_rem_i64(i64 %4, i64 %5)
  %8 = insertvalue { i64, i64 } poison, i64 %6, 0
  %9 = insertvalue { i64, i64 } %8, i64 %7, 1
  ret { i64, i64 } %9
}

define i64 @khan_666962(i64 %0) {
  br label %2

2:                                                ; preds = %1
  %3 = phi i64 [ %0, %1 ]
  %4 = icmp slt i64 %3, 2
  br i1 %4, label %5, label %6

5:                                                ; preds = %2
  br label %12

6:                                                ; preds = %2
  %7 = sub i64 %3, 1
  %8 = call i64 @khan_666962(i64 %7)
  %9 = sub i64 %3, 2
  %10 = call i64 @khan_666962(i64 %9)
  %11 = add i64 %8, %10
  br label %12

12:                                               ; preds = %5, %6
  %13 = phi i64 [ %11, %6 ], [ %3, %5 ]
  ret i64 %13
}

define i1 @khan_69735f6576656e(i64 %0) {
  br label %2

2:                                                ; preds = %1
  %3 = phi i64 [ %0, %1 ]
  %4 = icmp eq i64 %3, 0
  br i1 %4, label %5, label %6

5:                                                ; preds = %2
  br label %9

6:                                                ; preds = %2
  %7 = sub i64 %3, 1
  %8 = call i1 @khan_69735f6f6464(i64 %7)
  br label %9

9:                                                ; preds = %5, %6
  %10 = phi i1 [ %8, %6 ], [ true, %5 ]
  ret i1 %10
}

define i1 @khan_69735f6f6464(i64 %0) {
  br label %2

2:                                                ; preds = %1
  %3 = phi i64 [ %0, %1 ]
  %4 = icmp eq i64 %3, 0
  br i1 %4, label %5, label %6

5:                                                ; preds = %2
  br label %9

6:                                                ; preds = %2
  %7 = sub i64 %3, 1
  %8 = call i1 @khan_69735f6576656e(i64 %7)
  br label %9

9:                                                ; preds = %5, %6
  %10 = phi i1 [ %8, %6 ], [ false, %5 ]
  ret i1 %10
}

define void @khan_6d61696e() {
  br label %1

1:                                                ; preds = %0
  %2 = call { i64, i64 } @khan_6469766d6f64(i64 -7, i64 2)
  %3 = extractvalue { i64, i64 } %2, 0
  %4 = extractvalue { i64, i64 } %2, 1
  call void @khan_print_i64(i64 %4, i8 1)
  call void @khan_print_i64(i64 %3, i8 1)
  %5 = call { i64, i64 } @khan_6469766d6f64(i64 17, i64 5)
  %6 = extractvalue { i64, i64 } %5, 0
  %7 = extractvalue { i64, i64 } %5, 1
  call void @khan_print_i64(i64 %7, i8 1)
  call void @khan_print_i64(i64 %6, i8 1)
  %8 = call i64 @khan_666962(i64 15)
  call void @khan_print_i64(i64 %8, i8 1)
  %9 = call i1 @khan_69735f6576656e(i64 10)
  %10 = zext i1 %9 to i8
  call void @khan_print_bool(i8 %10, i8 1)
  %11 = call i1 @khan_69735f6576656e(i64 7)
  %12 = zext i1 %11 to i8
  call void @khan_print_bool(i8 %12, i8 1)
  %13 = call i1 @khan_69735f6f6464(i64 7)
  %14 = zext i1 %13 to i8
  call void @khan_print_bool(i8 %14, i8 1)
  ret void
}

define i64 @khan_checked_div_i64(i64 %0, i64 %1) {
  %3 = icmp eq i64 %1, 0
  br i1 %3, label %4, label %5

4:                                                ; preds = %4, %2
  call void @khan_fail(i32 1)
  br label %4

5:                                                ; preds = %2
  %6 = icmp eq i64 %0, -9223372036854775808
  %7 = icmp eq i64 %1, -1
  %8 = and i1 %6, %7
  br i1 %8, label %9, label %10

9:                                                ; preds = %9, %5
  call void @khan_fail(i32 2)
  br label %9

10:                                               ; preds = %5
  %11 = sdiv i64 %0, %1
  ret i64 %11
}

define i64 @khan_checked_rem_i64(i64 %0, i64 %1) {
  %3 = icmp eq i64 %1, 0
  br i1 %3, label %4, label %5

4:                                                ; preds = %4, %2
  call void @khan_fail(i32 1)
  br label %4

5:                                                ; preds = %2
  %6 = icmp eq i64 %0, -9223372036854775808
  %7 = icmp eq i64 %1, -1
  %8 = and i1 %6, %7
  br i1 %8, label %9, label %10

9:                                                ; preds = %9, %5
  call void @khan_fail(i32 2)
  br label %9

10:                                               ; preds = %5
  %11 = srem i64 %0, %1
  ret i64 %11
}

!llvm.module.flags = !{!0}

!0 = !{i32 2, !"Debug Info Version", i32 3}
