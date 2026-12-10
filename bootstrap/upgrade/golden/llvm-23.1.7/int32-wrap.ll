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
  call void @khan_print_i32(i32 -2147483648, i8 1)
  call void @khan_print_i32(i32 2147483647, i8 1)
  call void @khan_print_i32(i32 0, i8 1)
  call void @khan_print_i32(i32 -2, i8 1)
  call void @khan_print_i32(i32 -2147483648, i8 1)
  call void @khan_print_i64(i64 2147483648, i8 1)
  call void @khan_print_i64(i64 -1, i8 1)
  %2 = call i32 @khan_cast_i64_i32(i64 3000)
  call void @khan_print_i32(i32 %2, i8 1)
  ret void
}

define i32 @khan_cast_i64_i32(i64 %0) {
  %2 = icmp slt i64 %0, -2147483648
  %3 = icmp sgt i64 %0, 2147483647
  %4 = or i1 %2, %3
  br i1 %4, label %5, label %6

5:                                                ; preds = %5, %1
  call void @khan_fail(i32 4)
  br label %5

6:                                                ; preds = %1
  %7 = trunc i64 %0 to i32
  ret i32 %7
}

!llvm.module.flags = !{!0}

!0 = !{i32 2, !"Debug Info Version", i32 3}
