; Khan experimental collective-nvptx-0, no device qualification.
target triple = "nvptx64-nvidia-cuda"
declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()
declare token @llvm.experimental.convergence.entry()
declare void @llvm.nvvm.barrier.cta.sync.aligned.all(i32)
@values = internal addrspace(3) global [64 x i32] undef, align 4
define ptx_kernel void @khan_native_reduce_u32_w64(ptr addrspace(1) %b0, i64 %len0, ptr addrspace(1) %b1, i64 %len1, i32 %length, ptr addrspace(1) %fault) convergent "nvvm.reqntid"="64,1,1" !dbg !2 {
entry:
  %conv = call token @llvm.experimental.convergence.entry(), !dbg !10
  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x(), !dbg !11
  %block = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x(), !dbg !12
  %tid64 = zext i32 %tid to i64, !dbg !13
  %block64 = zext i32 %block to i64, !dbg !14
  %base = mul i64 %block64, 64, !dbg !15
  %lane = add i64 %base, %tid64, !dbg !16
  %lane32 = trunc i64 %lane to i32, !dbg !17
  %length64 = zext i32 %length to i64, !dbg !18
  %inside = icmp ult i64 %lane, %length64, !dbg !19
  br i1 %inside, label %check, label %loaded, !dbg !20
check:
  %short = icmp uge i64 %lane, %len0, !dbg !21
  br i1 %short, label %faulted, label %load, !dbg !22
faulted:
  %faultedold = atomicrmw umin ptr addrspace(1) %fault, i32 %lane32 monotonic, align 4, !dbg !23
  br label %loaded, !dbg !24
load:
  %inslot = getelementptr i32, ptr addrspace(1) %b0, i64 %lane, !dbg !25
  %loadedvalue = load i32, ptr addrspace(1) %inslot, align 4, !dbg !26
  br label %loaded, !dbg !27
loaded:
  %value = phi i32 [ 0, %entry ], [ 0, %faulted ], [ %loadedvalue, %load ], !dbg !28
  %mine = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %tid, !dbg !29
  store i32 %value, ptr addrspace(3) %mine, align 4, !dbg !30
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !31
  %left1 = mul i32 %tid, 2, !dbg !32
  %active1 = icmp ult i32 %left1, 64, !dbg !33
  br i1 %active1, label %combine1, label %joined1, !dbg !34
combine1:
  %lp1 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %left1, !dbg !35
  %rightindex1 = add i32 %left1, 1, !dbg !36
  %rp1 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %rightindex1, !dbg !37
  %lv1 = load i32, ptr addrspace(3) %lp1, align 4, !dbg !38
  %rv1 = load i32, ptr addrspace(3) %rp1, align 4, !dbg !39
  %sum1 = add i32 %lv1, %rv1, !dbg !40
  store i32 %sum1, ptr addrspace(3) %lp1, align 4, !dbg !41
  br label %joined1, !dbg !42
joined1:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !43
  %left2 = mul i32 %tid, 4, !dbg !44
  %active2 = icmp ult i32 %left2, 64, !dbg !45
  br i1 %active2, label %combine2, label %joined2, !dbg !46
combine2:
  %lp2 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %left2, !dbg !47
  %rightindex2 = add i32 %left2, 2, !dbg !48
  %rp2 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %rightindex2, !dbg !49
  %lv2 = load i32, ptr addrspace(3) %lp2, align 4, !dbg !50
  %rv2 = load i32, ptr addrspace(3) %rp2, align 4, !dbg !51
  %sum2 = add i32 %lv2, %rv2, !dbg !52
  store i32 %sum2, ptr addrspace(3) %lp2, align 4, !dbg !53
  br label %joined2, !dbg !54
joined2:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !55
  %left4 = mul i32 %tid, 8, !dbg !56
  %active4 = icmp ult i32 %left4, 64, !dbg !57
  br i1 %active4, label %combine4, label %joined4, !dbg !58
combine4:
  %lp4 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %left4, !dbg !59
  %rightindex4 = add i32 %left4, 4, !dbg !60
  %rp4 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %rightindex4, !dbg !61
  %lv4 = load i32, ptr addrspace(3) %lp4, align 4, !dbg !62
  %rv4 = load i32, ptr addrspace(3) %rp4, align 4, !dbg !63
  %sum4 = add i32 %lv4, %rv4, !dbg !64
  store i32 %sum4, ptr addrspace(3) %lp4, align 4, !dbg !65
  br label %joined4, !dbg !66
joined4:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !67
  %left8 = mul i32 %tid, 16, !dbg !68
  %active8 = icmp ult i32 %left8, 64, !dbg !69
  br i1 %active8, label %combine8, label %joined8, !dbg !70
combine8:
  %lp8 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %left8, !dbg !71
  %rightindex8 = add i32 %left8, 8, !dbg !72
  %rp8 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %rightindex8, !dbg !73
  %lv8 = load i32, ptr addrspace(3) %lp8, align 4, !dbg !74
  %rv8 = load i32, ptr addrspace(3) %rp8, align 4, !dbg !75
  %sum8 = add i32 %lv8, %rv8, !dbg !76
  store i32 %sum8, ptr addrspace(3) %lp8, align 4, !dbg !77
  br label %joined8, !dbg !78
joined8:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !79
  %left16 = mul i32 %tid, 32, !dbg !80
  %active16 = icmp ult i32 %left16, 64, !dbg !81
  br i1 %active16, label %combine16, label %joined16, !dbg !82
combine16:
  %lp16 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %left16, !dbg !83
  %rightindex16 = add i32 %left16, 16, !dbg !84
  %rp16 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %rightindex16, !dbg !85
  %lv16 = load i32, ptr addrspace(3) %lp16, align 4, !dbg !86
  %rv16 = load i32, ptr addrspace(3) %rp16, align 4, !dbg !87
  %sum16 = add i32 %lv16, %rv16, !dbg !88
  store i32 %sum16, ptr addrspace(3) %lp16, align 4, !dbg !89
  br label %joined16, !dbg !90
joined16:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !91
  %left32 = mul i32 %tid, 64, !dbg !92
  %active32 = icmp ult i32 %left32, 64, !dbg !93
  br i1 %active32, label %combine32, label %joined32, !dbg !94
combine32:
  %lp32 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %left32, !dbg !95
  %rightindex32 = add i32 %left32, 32, !dbg !96
  %rp32 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %rightindex32, !dbg !97
  %lv32 = load i32, ptr addrspace(3) %lp32, align 4, !dbg !98
  %rv32 = load i32, ptr addrspace(3) %rp32, align 4, !dbg !99
  %sum32 = add i32 %lv32, %rv32, !dbg !100
  store i32 %sum32, ptr addrspace(3) %lp32, align 4, !dbg !101
  br label %joined32, !dbg !102
joined32:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !103
  %first = icmp eq i32 %tid, 0, !dbg !104
  br i1 %first, label %publish, label %exit, !dbg !105
publish:
  %oshort = icmp uge i64 %block64, %len1, !dbg !106
  br i1 %oshort, label %ofault, label %store, !dbg !107
ofault:
  %ofaultold = atomicrmw umin ptr addrspace(1) %fault, i32 %block monotonic, align 4, !dbg !108
  br label %exit, !dbg !109
store:
  %rootslot = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 0, !dbg !110
  %root = load i32, ptr addrspace(3) %rootslot, align 4, !dbg !111
  %outslot = getelementptr i32, ptr addrspace(1) %b1, i64 %block64, !dbg !112
  store i32 %root, ptr addrspace(1) %outslot, align 4, !dbg !113
  br label %exit, !dbg !114
exit:
  ret void, !dbg !115
}
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!5, !6}
!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, producer: "Khan native program line correlation v1", isOptimized: true, runtimeVersion: 0, emissionKind: DebugDirectivesOnly)
!1 = !DIFile(filename: "khan-7f05847084980e15cd5d7fdc0405496857f51eb8e43e7cf1be5652916161b2db.ll", directory: ".")
!2 = distinct !DISubprogram(name: "khan_native_reduce_u32_w64", linkageName: "khan_native_reduce_u32_w64", scope: !1, file: !1, line: 1, type: !3, scopeLine: 1, spFlags: DISPFlagDefinition | DISPFlagOptimized, unit: !0)
!3 = !DISubroutineType(types: !4)
!4 = !{}
!5 = !{i32 2, !"Debug Info Version", i32 3}
!6 = !{i32 2, !"Dwarf Version", i32 2}
!10 = !DILocation(line: 11, column: 3, scope: !2)
!11 = !DILocation(line: 12, column: 3, scope: !2)
!12 = !DILocation(line: 13, column: 3, scope: !2)
!13 = !DILocation(line: 14, column: 3, scope: !2)
!14 = !DILocation(line: 15, column: 3, scope: !2)
!15 = !DILocation(line: 16, column: 3, scope: !2)
!16 = !DILocation(line: 17, column: 3, scope: !2)
!17 = !DILocation(line: 18, column: 3, scope: !2)
!18 = !DILocation(line: 19, column: 3, scope: !2)
!19 = !DILocation(line: 20, column: 3, scope: !2)
!20 = !DILocation(line: 21, column: 3, scope: !2)
!21 = !DILocation(line: 23, column: 3, scope: !2)
!22 = !DILocation(line: 24, column: 3, scope: !2)
!23 = !DILocation(line: 26, column: 3, scope: !2)
!24 = !DILocation(line: 27, column: 3, scope: !2)
!25 = !DILocation(line: 29, column: 3, scope: !2)
!26 = !DILocation(line: 30, column: 3, scope: !2)
!27 = !DILocation(line: 31, column: 3, scope: !2)
!28 = !DILocation(line: 33, column: 3, scope: !2)
!29 = !DILocation(line: 34, column: 3, scope: !2)
!30 = !DILocation(line: 35, column: 3, scope: !2)
!31 = !DILocation(line: 36, column: 3, scope: !2)
!32 = !DILocation(line: 37, column: 3, scope: !2)
!33 = !DILocation(line: 38, column: 3, scope: !2)
!34 = !DILocation(line: 39, column: 3, scope: !2)
!35 = !DILocation(line: 41, column: 3, scope: !2)
!36 = !DILocation(line: 42, column: 3, scope: !2)
!37 = !DILocation(line: 43, column: 3, scope: !2)
!38 = !DILocation(line: 44, column: 3, scope: !2)
!39 = !DILocation(line: 45, column: 3, scope: !2)
!40 = !DILocation(line: 46, column: 3, scope: !2)
!41 = !DILocation(line: 47, column: 3, scope: !2)
!42 = !DILocation(line: 48, column: 3, scope: !2)
!43 = !DILocation(line: 50, column: 3, scope: !2)
!44 = !DILocation(line: 51, column: 3, scope: !2)
!45 = !DILocation(line: 52, column: 3, scope: !2)
!46 = !DILocation(line: 53, column: 3, scope: !2)
!47 = !DILocation(line: 55, column: 3, scope: !2)
!48 = !DILocation(line: 56, column: 3, scope: !2)
!49 = !DILocation(line: 57, column: 3, scope: !2)
!50 = !DILocation(line: 58, column: 3, scope: !2)
!51 = !DILocation(line: 59, column: 3, scope: !2)
!52 = !DILocation(line: 60, column: 3, scope: !2)
!53 = !DILocation(line: 61, column: 3, scope: !2)
!54 = !DILocation(line: 62, column: 3, scope: !2)
!55 = !DILocation(line: 64, column: 3, scope: !2)
!56 = !DILocation(line: 65, column: 3, scope: !2)
!57 = !DILocation(line: 66, column: 3, scope: !2)
!58 = !DILocation(line: 67, column: 3, scope: !2)
!59 = !DILocation(line: 69, column: 3, scope: !2)
!60 = !DILocation(line: 70, column: 3, scope: !2)
!61 = !DILocation(line: 71, column: 3, scope: !2)
!62 = !DILocation(line: 72, column: 3, scope: !2)
!63 = !DILocation(line: 73, column: 3, scope: !2)
!64 = !DILocation(line: 74, column: 3, scope: !2)
!65 = !DILocation(line: 75, column: 3, scope: !2)
!66 = !DILocation(line: 76, column: 3, scope: !2)
!67 = !DILocation(line: 78, column: 3, scope: !2)
!68 = !DILocation(line: 79, column: 3, scope: !2)
!69 = !DILocation(line: 80, column: 3, scope: !2)
!70 = !DILocation(line: 81, column: 3, scope: !2)
!71 = !DILocation(line: 83, column: 3, scope: !2)
!72 = !DILocation(line: 84, column: 3, scope: !2)
!73 = !DILocation(line: 85, column: 3, scope: !2)
!74 = !DILocation(line: 86, column: 3, scope: !2)
!75 = !DILocation(line: 87, column: 3, scope: !2)
!76 = !DILocation(line: 88, column: 3, scope: !2)
!77 = !DILocation(line: 89, column: 3, scope: !2)
!78 = !DILocation(line: 90, column: 3, scope: !2)
!79 = !DILocation(line: 92, column: 3, scope: !2)
!80 = !DILocation(line: 93, column: 3, scope: !2)
!81 = !DILocation(line: 94, column: 3, scope: !2)
!82 = !DILocation(line: 95, column: 3, scope: !2)
!83 = !DILocation(line: 97, column: 3, scope: !2)
!84 = !DILocation(line: 98, column: 3, scope: !2)
!85 = !DILocation(line: 99, column: 3, scope: !2)
!86 = !DILocation(line: 100, column: 3, scope: !2)
!87 = !DILocation(line: 101, column: 3, scope: !2)
!88 = !DILocation(line: 102, column: 3, scope: !2)
!89 = !DILocation(line: 103, column: 3, scope: !2)
!90 = !DILocation(line: 104, column: 3, scope: !2)
!91 = !DILocation(line: 106, column: 3, scope: !2)
!92 = !DILocation(line: 107, column: 3, scope: !2)
!93 = !DILocation(line: 108, column: 3, scope: !2)
!94 = !DILocation(line: 109, column: 3, scope: !2)
!95 = !DILocation(line: 111, column: 3, scope: !2)
!96 = !DILocation(line: 112, column: 3, scope: !2)
!97 = !DILocation(line: 113, column: 3, scope: !2)
!98 = !DILocation(line: 114, column: 3, scope: !2)
!99 = !DILocation(line: 115, column: 3, scope: !2)
!100 = !DILocation(line: 116, column: 3, scope: !2)
!101 = !DILocation(line: 117, column: 3, scope: !2)
!102 = !DILocation(line: 118, column: 3, scope: !2)
!103 = !DILocation(line: 120, column: 3, scope: !2)
!104 = !DILocation(line: 121, column: 3, scope: !2)
!105 = !DILocation(line: 122, column: 3, scope: !2)
!106 = !DILocation(line: 124, column: 3, scope: !2)
!107 = !DILocation(line: 125, column: 3, scope: !2)
!108 = !DILocation(line: 127, column: 3, scope: !2)
!109 = !DILocation(line: 128, column: 3, scope: !2)
!110 = !DILocation(line: 130, column: 3, scope: !2)
!111 = !DILocation(line: 131, column: 3, scope: !2)
!112 = !DILocation(line: 132, column: 3, scope: !2)
!113 = !DILocation(line: 133, column: 3, scope: !2)
!114 = !DILocation(line: 134, column: 3, scope: !2)
!115 = !DILocation(line: 136, column: 3, scope: !2)
