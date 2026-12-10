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
  %2 = call i32 @khan_cast_f64_i32(double 2.750000e+00)
  call void @khan_print_i32(i32 %2, i8 1)
  %3 = call i32 @khan_cast_f64_i32(double -2.750000e+00)
  call void @khan_print_i32(i32 %3, i8 1)
  %4 = call i64 @khan_cast_f32_i64(float 1.500000e+00)
  call void @khan_print_i64(i64 %4, i8 1)
  %5 = call i32 @khan_cast_f64_i32(double -5.000000e-01)
  call void @khan_print_i32(i32 %5, i8 1)
  %6 = call i32 @khan_cast_f64_i32(double 0x41DFFFFFFFF9999A)
  call void @khan_print_i32(i32 %6, i8 1)
  %7 = call i32 @khan_cast_f64_i32(double 0xC1E00000001CCCCD)
  call void @khan_print_i32(i32 %7, i8 1)
  %8 = call i64 @khan_cast_f64_i64(double 0x4340000000000000)
  call void @khan_print_i64(i64 %8, i8 1)
  ret void
}

define i64 @khan_cast_f32_i64(float %0) {
  %2 = call float @llvm.trunc.f32(float %0)
  %3 = fcmp oge float %2, 0xC3E0000000000000
  %4 = fcmp olt float %2, 0x43E0000000000000
  %5 = and i1 %3, %4
  %6 = xor i1 %5, true
  br i1 %6, label %7, label %8

7:                                                ; preds = %7, %1
  call void @khan_fail(i32 4)
  br label %7

8:                                                ; preds = %1
  %9 = fptosi float %2 to i64
  ret i64 %9
}

define i32 @khan_cast_f64_i32(double %0) {
  %2 = call double @llvm.trunc.f64(double %0)
  %3 = fcmp oge double %2, 0xC1E0000000000000
  %4 = fcmp olt double %2, 0x41E0000000000000
  %5 = and i1 %3, %4
  %6 = xor i1 %5, true
  br i1 %6, label %7, label %8

7:                                                ; preds = %7, %1
  call void @khan_fail(i32 4)
  br label %7

8:                                                ; preds = %1
  %9 = fptosi double %2 to i32
  ret i32 %9
}

define i64 @khan_cast_f64_i64(double %0) {
  %2 = call double @llvm.trunc.f64(double %0)
  %3 = fcmp oge double %2, 0xC3E0000000000000
  %4 = fcmp olt double %2, 0x43E0000000000000
  %5 = and i1 %3, %4
  %6 = xor i1 %5, true
  br i1 %6, label %7, label %8

7:                                                ; preds = %7, %1
  call void @khan_fail(i32 4)
  br label %7

8:                                                ; preds = %1
  %9 = fptosi double %2 to i64
  ret i64 %9
}

; Function Attrs: nocallback nocreateundeforpoison nofree nosync nounwind speculatable willreturn memory(none)
declare float @llvm.trunc.f32(float) #0

; Function Attrs: nocallback nocreateundeforpoison nofree nosync nounwind speculatable willreturn memory(none)
declare double @llvm.trunc.f64(double) #0

attributes #0 = { nocallback nocreateundeforpoison nofree nosync nounwind speculatable willreturn memory(none) }

!llvm.module.flags = !{!0}

!0 = !{i32 2, !"Debug Info Version", i32 3}
