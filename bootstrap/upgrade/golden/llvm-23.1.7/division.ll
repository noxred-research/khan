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
  %2 = call i64 @khan_checked_div_i64(i64 -7, i64 2)
  call void @khan_print_i64(i64 %2, i8 1)
  %3 = call i64 @khan_checked_rem_i64(i64 -7, i64 2)
  call void @khan_print_i64(i64 %3, i8 1)
  %4 = call i64 @khan_checked_div_i64(i64 7, i64 -2)
  call void @khan_print_i64(i64 %4, i8 1)
  %5 = call i64 @khan_checked_rem_i64(i64 7, i64 -2)
  call void @khan_print_i64(i64 %5, i8 1)
  %6 = call i64 @khan_checked_div_i64(i64 -7, i64 -2)
  call void @khan_print_i64(i64 %6, i8 1)
  %7 = call i64 @khan_checked_rem_i64(i64 -7, i64 -2)
  call void @khan_print_i64(i64 %7, i8 1)
  %8 = call i32 @khan_checked_div_i32(i32 -7, i32 2)
  call void @khan_print_i32(i32 %8, i8 1)
  %9 = call i32 @khan_checked_rem_i32(i32 -7, i32 2)
  call void @khan_print_i32(i32 %9, i8 1)
  %10 = call i64 @khan_checked_div_i64(i64 -9223372036854775808, i64 1)
  call void @khan_print_i64(i64 %10, i8 1)
  %11 = call i64 @khan_checked_rem_i64(i64 -9223372036854775808, i64 1)
  call void @khan_print_i64(i64 %11, i8 1)
  %12 = call i32 @khan_checked_div_i32(i32 -2147483648, i32 1)
  call void @khan_print_i32(i32 %12, i8 1)
  ret void
}

define i32 @khan_checked_div_i32(i32 %0, i32 %1) {
  %3 = icmp eq i32 %1, 0
  br i1 %3, label %4, label %5

4:                                                ; preds = %4, %2
  call void @khan_fail(i32 1)
  br label %4

5:                                                ; preds = %2
  %6 = icmp eq i32 %0, -2147483648
  %7 = icmp eq i32 %1, -1
  %8 = and i1 %6, %7
  br i1 %8, label %9, label %10

9:                                                ; preds = %9, %5
  call void @khan_fail(i32 2)
  br label %9

10:                                               ; preds = %5
  %11 = sdiv i32 %0, %1
  ret i32 %11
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

define i32 @khan_checked_rem_i32(i32 %0, i32 %1) {
  %3 = icmp eq i32 %1, 0
  br i1 %3, label %4, label %5

4:                                                ; preds = %4, %2
  call void @khan_fail(i32 1)
  br label %4

5:                                                ; preds = %2
  %6 = icmp eq i32 %0, -2147483648
  %7 = icmp eq i32 %1, -1
  %8 = and i1 %6, %7
  br i1 %8, label %9, label %10

9:                                                ; preds = %9, %5
  call void @khan_fail(i32 2)
  br label %9

10:                                               ; preds = %5
  %11 = srem i32 %0, %1
  ret i32 %11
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
