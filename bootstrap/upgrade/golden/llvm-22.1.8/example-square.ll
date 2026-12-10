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

define i64 @khan_737175617265(i64 %0) {
  br label %2

2:                                                ; preds = %1
  %3 = phi i64 [ %0, %1 ]
  %4 = mul i64 %3, %3
  ret i64 %4
}

define i64 @khan_7477696365(i64 %0) {
  br label %2

2:                                                ; preds = %1
  %3 = phi i64 [ %0, %1 ]
  %4 = add i64 %3, %3
  ret i64 %4
}

define void @khan_6d61696e() {
  br label %1

1:                                                ; preds = %0
  %2 = call i64 @khan_737175617265(i64 12)
  %3 = call i64 @khan_7477696365(i64 %2)
  call void @khan_print_i64(i64 %3, i8 1)
  ret void
}

!llvm.module.flags = !{!0}

!0 = !{i32 2, !"Debug Info Version", i32 3}
