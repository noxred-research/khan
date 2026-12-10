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
  %2 = call i32 @khan_cast_f64_i32(double f0x41E65A0BC0100000)
  call void @khan_print_i32(i32 %2, i8 1)
  ret void
}

define i32 @khan_cast_f64_i32(double %0) {
  %2 = call double @llvm.trunc.f64(double %0)
  %3 = fcmp oge double %2, f0xC1E0000000000000
  %4 = fcmp olt double %2, f0x41E0000000000000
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

; Function Attrs: nocallback nocreateundeforpoison nofree nosync nounwind speculatable willreturn memory(none)
declare double @llvm.trunc.f64(double) #0

attributes #0 = { nocallback nocreateundeforpoison nofree nosync nounwind speculatable willreturn memory(none) }

!llvm.module.flags = !{!0}

!0 = !{i32 2, !"Debug Info Version", i32 3}
