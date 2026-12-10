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
  call void @khan_print_f32(float 0x4170000000000000, i8 1)
  call void @khan_print_f64(double 0x4170000000000000, i8 1)
  call void @khan_print_f64(double 0x4340000000000000, i8 1)
  call void @khan_print_f64(double 1.500000e+00, i8 1)
  call void @khan_print_f32(float -1.000000e+00, i8 1)
  %2 = call float @khan_cast_f64_f32(double 2.500000e+00)
  call void @khan_print_f32(float %2, i8 1)
  %3 = call float @khan_cast_f64_f32(double 1.000000e-01)
  %4 = fpext float %3 to double
  call void @khan_print_f64(double %4, i8 1)
  ret void
}

define float @khan_cast_f64_f32(double %0) {
  %2 = call double @llvm.fabs.f64(double %0)
  %3 = fcmp ogt double %2, 0x47EFFFFFE0000000
  %4 = fcmp olt double %2, 0x7FF0000000000000
  %5 = and i1 %3, %4
  br i1 %5, label %6, label %7

6:                                                ; preds = %6, %1
  call void @khan_fail(i32 4)
  br label %6

7:                                                ; preds = %1
  %8 = fptrunc double %0 to float
  ret float %8
}

; Function Attrs: nocallback nocreateundeforpoison nofree nosync nounwind speculatable willreturn memory(none)
declare double @llvm.fabs.f64(double) #0

attributes #0 = { nocallback nocreateundeforpoison nofree nosync nounwind speculatable willreturn memory(none) }

!llvm.module.flags = !{!0}

!0 = !{i32 2, !"Debug Info Version", i32 3}
