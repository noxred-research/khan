; Khan experimental collective-nvptx-0, no device qualification.
target triple = "nvptx64-nvidia-cuda"
declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()
define ptx_kernel void @khan_native_offset_u32(ptr addrspace(1) %b0, i64 %len0, ptr addrspace(1) %b1, i64 %len1, i32 %length, ptr addrspace(1) %fault) "nvvm.reqntid"="64,1,1" !dbg !2 {
entry:
  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x(), !dbg !10
  %block = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x(), !dbg !11
  %tid64 = zext i32 %tid to i64, !dbg !12
  %block64 = zext i32 %block to i64, !dbg !13
  %base = mul i64 %block64, 64, !dbg !14
  %lane = add i64 %base, %tid64, !dbg !15
  %lane32 = trunc i64 %lane to i32, !dbg !16
  %length64 = zext i32 %length to i64, !dbg !17
  %outside = icmp uge i64 %lane, %length64, !dbg !18
  br i1 %outside, label %exit, label %bounds, !dbg !19
bounds:
  %offshort = icmp uge i64 %block64, %len0, !dbg !20
  %outshort = icmp uge i64 %lane, %len1, !dbg !21
  %anyshort = or i1 %offshort, %outshort, !dbg !22
  br i1 %anyshort, label %faulted, label %body, !dbg !23
faulted:
  %faultold = atomicrmw umin ptr addrspace(1) %fault, i32 %lane32 monotonic, align 4, !dbg !24
  br label %exit, !dbg !25
body:
  %outslot = getelementptr i32, ptr addrspace(1) %b1, i64 %lane, !dbg !26
  %current = load i32, ptr addrspace(1) %outslot, align 4, !dbg !27
  %offsetslot = getelementptr i32, ptr addrspace(1) %b0, i64 %block64, !dbg !28
  %offset = load i32, ptr addrspace(1) %offsetslot, align 4, !dbg !29
  %sum = add i32 %offset, %current, !dbg !30
  store i32 %sum, ptr addrspace(1) %outslot, align 4, !dbg !31
  br label %exit, !dbg !32
exit:
  ret void, !dbg !33
}
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!5, !6}
!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, producer: "Khan native program line correlation v1", isOptimized: true, runtimeVersion: 0, emissionKind: DebugDirectivesOnly)
!1 = !DIFile(filename: "khan-380bed21f8ff8d06911af27b7b092d1cbcb7998d0a0894d3e723ed420dec48cf.ll", directory: ".")
!2 = distinct !DISubprogram(name: "khan_native_offset_u32", linkageName: "khan_native_offset_u32", scope: !1, file: !1, line: 1, type: !3, scopeLine: 1, spFlags: DISPFlagDefinition | DISPFlagOptimized, unit: !0)
!3 = !DISubroutineType(types: !4)
!4 = !{}
!5 = !{i32 2, !"Debug Info Version", i32 3}
!6 = !{i32 2, !"Dwarf Version", i32 2}
!10 = !DILocation(line: 8, column: 3, scope: !2)
!11 = !DILocation(line: 9, column: 3, scope: !2)
!12 = !DILocation(line: 10, column: 3, scope: !2)
!13 = !DILocation(line: 11, column: 3, scope: !2)
!14 = !DILocation(line: 12, column: 3, scope: !2)
!15 = !DILocation(line: 13, column: 3, scope: !2)
!16 = !DILocation(line: 14, column: 3, scope: !2)
!17 = !DILocation(line: 15, column: 3, scope: !2)
!18 = !DILocation(line: 16, column: 3, scope: !2)
!19 = !DILocation(line: 17, column: 3, scope: !2)
!20 = !DILocation(line: 19, column: 3, scope: !2)
!21 = !DILocation(line: 20, column: 3, scope: !2)
!22 = !DILocation(line: 21, column: 3, scope: !2)
!23 = !DILocation(line: 22, column: 3, scope: !2)
!24 = !DILocation(line: 24, column: 3, scope: !2)
!25 = !DILocation(line: 25, column: 3, scope: !2)
!26 = !DILocation(line: 27, column: 3, scope: !2)
!27 = !DILocation(line: 28, column: 3, scope: !2)
!28 = !DILocation(line: 29, column: 3, scope: !2)
!29 = !DILocation(line: 30, column: 3, scope: !2)
!30 = !DILocation(line: 31, column: 3, scope: !2)
!31 = !DILocation(line: 32, column: 3, scope: !2)
!32 = !DILocation(line: 33, column: 3, scope: !2)
!33 = !DILocation(line: 35, column: 3, scope: !2)
