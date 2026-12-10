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
  %2 = call i32 @khan_checked_shl_i32(i32 1, i32 31)
  call void @khan_print_i32(i32 %2, i8 1)
  %3 = call i32 @khan_checked_shr_i32(i32 -8, i32 1)
  call void @khan_print_i32(i32 %3, i8 1)
  %4 = call i64 @khan_checked_shl_i64(i64 1, i64 63)
  call void @khan_print_i64(i64 %4, i8 1)
  %5 = call i64 @khan_checked_shr_i64(i64 -1, i64 63)
  call void @khan_print_i64(i64 %5, i8 1)
  %6 = call i64 @khan_checked_shl_i64(i64 1, i64 0)
  call void @khan_print_i64(i64 %6, i8 1)
  %7 = call i32 @khan_checked_shl_i32(i32 2147483647, i32 1)
  call void @khan_print_i32(i32 %7, i8 1)
  call void @khan_print_i64(i64 8, i8 1)
  call void @khan_print_i64(i64 14, i8 1)
  call void @khan_print_i64(i64 6, i8 1)
  call void @khan_print_i64(i64 -6, i8 1)
  ret void
}

define i32 @khan_checked_shl_i32(i32 %0, i32 %1) {
  %3 = icmp uge i32 %1, 32
  br i1 %3, label %4, label %5

4:                                                ; preds = %4, %2
  call void @khan_fail(i32 3)
  br label %4

5:                                                ; preds = %2
  %6 = shl i32 %0, %1
  ret i32 %6
}

define i64 @khan_checked_shl_i64(i64 %0, i64 %1) {
  %3 = icmp uge i64 %1, 64
  br i1 %3, label %4, label %5

4:                                                ; preds = %4, %2
  call void @khan_fail(i32 3)
  br label %4

5:                                                ; preds = %2
  %6 = shl i64 %0, %1
  ret i64 %6
}

define i32 @khan_checked_shr_i32(i32 %0, i32 %1) {
  %3 = icmp uge i32 %1, 32
  br i1 %3, label %4, label %5

4:                                                ; preds = %4, %2
  call void @khan_fail(i32 3)
  br label %4

5:                                                ; preds = %2
  %6 = ashr i32 %0, %1
  ret i32 %6
}

define i64 @khan_checked_shr_i64(i64 %0, i64 %1) {
  %3 = icmp uge i64 %1, 64
  br i1 %3, label %4, label %5

4:                                                ; preds = %4, %2
  call void @khan_fail(i32 3)
  br label %4

5:                                                ; preds = %2
  %6 = ashr i64 %0, %1
  ret i64 %6
}

!llvm.module.flags = !{!0}

!0 = !{i32 2, !"Debug Info Version", i32 3}
