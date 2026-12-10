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
  call void @khan_print_i64(i64 1, i8 1)
  %2 = call i64 @khan_checked_shr_i64(i64 1, i64 -1)
  call void @khan_print_i64(i64 %2, i8 1)
  ret void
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
