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

define i64 @khan_636f6c6c61747a(i64 %0) {
  br label %2

2:                                                ; preds = %1
  %3 = phi i64 [ %0, %1 ]
  br label %4

4:                                                ; preds = %25, %2
  %5 = phi i64 [ %28, %25 ], [ 0, %2 ]
  %6 = phi i64 [ %27, %25 ], [ %3, %2 ]
  %7 = icmp ne i64 %6, 1
  br i1 %7, label %8, label %13

8:                                                ; preds = %4
  %9 = phi i64 [ %5, %4 ]
  %10 = phi i64 [ %6, %4 ]
  %11 = call i64 @khan_checked_rem_i64(i64 %10, i64 2)
  %12 = icmp eq i64 %11, 0
  br i1 %12, label %16, label %20

13:                                               ; preds = %4
  %14 = phi i64 [ %5, %4 ]
  %15 = phi i64 [ %6, %4 ]
  ret i64 %14

16:                                               ; preds = %8
  %17 = phi i64 [ %9, %8 ]
  %18 = phi i64 [ %10, %8 ]
  %19 = call i64 @khan_checked_div_i64(i64 %18, i64 2)
  br label %25

20:                                               ; preds = %8
  %21 = phi i64 [ %9, %8 ]
  %22 = phi i64 [ %10, %8 ]
  %23 = mul i64 %22, 3
  %24 = add i64 %23, 1
  br label %25

25:                                               ; preds = %16, %20
  %26 = phi i64 [ %21, %20 ], [ %17, %16 ]
  %27 = phi i64 [ %24, %20 ], [ %19, %16 ]
  %28 = add i64 %26, 1
  br label %4
}

define i64 @khan_73756d5f746f(i64 %0) {
  br label %2

2:                                                ; preds = %1
  %3 = phi i64 [ %0, %1 ]
  br label %4

4:                                                ; preds = %8, %2
  %5 = phi i64 [ %11, %8 ], [ 0, %2 ]
  %6 = phi i64 [ %12, %8 ], [ 1, %2 ]
  %7 = icmp sle i64 %6, %3
  br i1 %7, label %8, label %13

8:                                                ; preds = %4
  %9 = phi i64 [ %5, %4 ]
  %10 = phi i64 [ %6, %4 ]
  %11 = add i64 %10, %9
  %12 = add i64 %10, 1
  br label %4

13:                                               ; preds = %4
  %14 = phi i64 [ %5, %4 ]
  %15 = phi i64 [ %6, %4 ]
  ret i64 %14
}

define i64 @khan_636c617373696679(i64 %0) {
  br label %2

2:                                                ; preds = %1
  %3 = phi i64 [ %0, %1 ]
  %4 = icmp slt i64 %3, 0
  br i1 %4, label %5, label %6

5:                                                ; preds = %2
  br label %17

6:                                                ; preds = %2
  %7 = icmp eq i64 %3, 0
  br i1 %7, label %8, label %9

8:                                                ; preds = %6
  br label %15

9:                                                ; preds = %6
  %10 = icmp sgt i64 %3, 100
  br i1 %10, label %11, label %12

11:                                               ; preds = %9
  br label %13

12:                                               ; preds = %9
  br label %13

13:                                               ; preds = %11, %12
  %14 = phi i64 [ 1, %12 ], [ 2, %11 ]
  br label %15

15:                                               ; preds = %8, %13
  %16 = phi i64 [ %14, %13 ], [ 0, %8 ]
  br label %17

17:                                               ; preds = %5, %15
  %18 = phi i64 [ %16, %15 ], [ -1, %5 ]
  ret i64 %18
}

define void @khan_6d61696e() {
  br label %1

1:                                                ; preds = %0
  %2 = call i64 @khan_636f6c6c61747a(i64 27)
  call void @khan_print_i64(i64 %2, i8 1)
  %3 = call i64 @khan_636f6c6c61747a(i64 1)
  call void @khan_print_i64(i64 %3, i8 1)
  %4 = call i64 @khan_636f6c6c61747a(i64 6)
  call void @khan_print_i64(i64 %4, i8 1)
  %5 = call i64 @khan_73756d5f746f(i64 100)
  call void @khan_print_i64(i64 %5, i8 1)
  %6 = call i64 @khan_636c617373696679(i64 -5)
  call void @khan_print_i64(i64 %6, i8 1)
  %7 = call i64 @khan_636c617373696679(i64 0)
  call void @khan_print_i64(i64 %7, i8 1)
  %8 = call i64 @khan_636c617373696679(i64 50)
  call void @khan_print_i64(i64 %8, i8 1)
  %9 = call i64 @khan_636c617373696679(i64 500)
  call void @khan_print_i64(i64 %9, i8 1)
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
