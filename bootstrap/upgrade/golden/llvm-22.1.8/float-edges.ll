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
  call void @khan_print_f64(double 0x3FD3333333333334, i8 1)
  call void @khan_print_f64(double 0x7FF0000000000000, i8 1)
  call void @khan_print_f64(double 0xFFF0000000000000, i8 1)
  call void @khan_print_f64(double 0x7FF8000000000000, i8 1)
  call void @khan_print_bool(i8 0, i8 1)
  call void @khan_print_bool(i8 1, i8 1)
  call void @khan_print_bool(i8 0, i8 1)
  call void @khan_print_bool(i8 0, i8 1)
  call void @khan_print_f64(double -0.000000e+00, i8 1)
  call void @khan_print_bool(i8 1, i8 1)
  call void @khan_print_f32(float 0x3FD3333340000000, i8 1)
  call void @khan_print_f32(float 0x4170000000000000, i8 1)
  call void @khan_print_f64(double 0x3FD5555555555555, i8 1)
  call void @khan_print_f32(float 0x3FD5555560000000, i8 1)
  ret void
}

!llvm.module.flags = !{!0}

!0 = !{i32 2, !"Debug Info Version", i32 3}
