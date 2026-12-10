; Khan experimental collective-nvptx-0, no device qualification.
target triple = "nvptx64-nvidia-cuda"
declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()
declare token @llvm.experimental.convergence.entry()
declare void @llvm.nvvm.barrier.cta.sync.aligned.all(i32)
@tile_bits = internal addrspace(3) global [72 x i32] undef, align 4
@tile_valid = internal addrspace(3) global [64 x i32] undef, align 4
define ptx_kernel void @khan_native_transpose_f32_w8(ptr addrspace(1) %b0, i64 %len0, ptr addrspace(1) %b1, i64 %len1, i32 %p0, i32 %p1, i32 %length, ptr addrspace(1) %fault) convergent "nvvm.reqntid"="64,1,1" !dbg !2 {
entry:
  %conv = call token @llvm.experimental.convergence.entry(), !dbg !10
  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x(), !dbg !11
  %gx = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x(), !dbg !12
  %gy = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.y(), !dbg !13
  %lx = and i32 %tid, 7, !dbg !14
  %ly = lshr i32 %tid, 3, !dbg !15
  %gx8 = mul i32 %gx, 8, !dbg !16
  %gy8 = mul i32 %gy, 8, !dbg !17
  %sx = add i32 %gx8, %lx, !dbg !18
  %sy = add i32 %gy8, %ly, !dbg !19
  %yin = icmp ult i32 %sy, %p0, !dbg !20
  %xin = icmp ult i32 %sx, %p1, !dbg !21
  %inside = and i1 %yin, %xin, !dbg !22
  br i1 %inside, label %check, label %loaded, !dbg !23
check:
  %sx64 = zext i32 %sx to i64, !dbg !24
  %sy64 = zext i32 %sy to i64, !dbg !25
  %cols64 = zext i32 %p1 to i64, !dbg !26
  %row = mul i64 %sy64, %cols64, !dbg !27
  %source = add i64 %row, %sx64, !dbg !28
  %source32 = trunc i64 %source to i32, !dbg !29
  %short = icmp uge i64 %source, %len0, !dbg !30
  br i1 %short, label %faulted, label %load, !dbg !31
faulted:
  %faultedold = atomicrmw umin ptr addrspace(1) %fault, i32 %source32 monotonic, align 4, !dbg !32
  br label %loaded, !dbg !33
load:
  %inslot = getelementptr i32, ptr addrspace(1) %b0, i64 %source, !dbg !34
  %bits = load i32, ptr addrspace(1) %inslot, align 4, !dbg !35
  %exponent = and i32 %bits, 2139095040, !dbg !36
  %nonfinite = icmp eq i32 %exponent, 2139095040, !dbg !37
  br i1 %nonfinite, label %nffault, label %finite, !dbg !38
nffault:
  %nffaultold = atomicrmw umin ptr addrspace(1) %fault, i32 %source32 monotonic, align 4, !dbg !39
  br label %loaded, !dbg !40
finite:
  br label %loaded, !dbg !41
loaded:
  %bitsvalue = phi i32 [ 0, %entry ], [ 0, %faulted ], [ 0, %nffault ], [ %bits, %finite ], !dbg !42
  %validvalue = phi i32 [ 0, %entry ], [ 0, %faulted ], [ 0, %nffault ], [ 1, %finite ], !dbg !43
  %bitrow = mul i32 %ly, 9, !dbg !44
  %bitindex = add i32 %bitrow, %lx, !dbg !45
  %validrow = mul i32 %ly, 8, !dbg !46
  %validindex = add i32 %validrow, %lx, !dbg !47
  %bitslot = getelementptr [72 x i32], ptr addrspace(3) @tile_bits, i32 0, i32 %bitindex, !dbg !48
  %validslot = getelementptr [64 x i32], ptr addrspace(3) @tile_valid, i32 0, i32 %validindex, !dbg !49
  store i32 %bitsvalue, ptr addrspace(3) %bitslot, align 4, !dbg !50
  store i32 %validvalue, ptr addrspace(3) %validslot, align 4, !dbg !51
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !52
  %readvalidrow = mul i32 %lx, 8, !dbg !53
  %readvalidindex = add i32 %readvalidrow, %ly, !dbg !54
  %readbitrow = mul i32 %lx, 9, !dbg !55
  %readbitindex = add i32 %readbitrow, %ly, !dbg !56
  %readvalidslot = getelementptr [64 x i32], ptr addrspace(3) @tile_valid, i32 0, i32 %readvalidindex, !dbg !57
  %readvalid = load i32, ptr addrspace(3) %readvalidslot, align 4, !dbg !58
  %isvalid = icmp ne i32 %readvalid, 0, !dbg !59
  br i1 %isvalid, label %emit, label %exit, !dbg !60
emit:
  %readbitslot = getelementptr [72 x i32], ptr addrspace(3) @tile_bits, i32 0, i32 %readbitindex, !dbg !61
  %outbits = load i32, ptr addrspace(3) %readbitslot, align 4, !dbg !62
  %ox = add i32 %gy8, %lx, !dbg !63
  %oy = add i32 %gx8, %ly, !dbg !64
  %ox64 = zext i32 %ox to i64, !dbg !65
  %oy64 = zext i32 %oy to i64, !dbg !66
  %rows64 = zext i32 %p0 to i64, !dbg !67
  %orow = mul i64 %oy64, %rows64, !dbg !68
  %dest = add i64 %orow, %ox64, !dbg !69
  %dest32 = trunc i64 %dest to i32, !dbg !70
  %dshort = icmp uge i64 %dest, %len1, !dbg !71
  br i1 %dshort, label %dfault, label %store, !dbg !72
dfault:
  %dfaultold = atomicrmw umin ptr addrspace(1) %fault, i32 %dest32 monotonic, align 4, !dbg !73
  br label %exit, !dbg !74
store:
  %outslot = getelementptr i32, ptr addrspace(1) %b1, i64 %dest, !dbg !75
  store i32 %outbits, ptr addrspace(1) %outslot, align 4, !dbg !76
  br label %exit, !dbg !77
exit:
  ret void, !dbg !78
}
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!5, !6}
!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, producer: "Khan native program line correlation v1", isOptimized: true, runtimeVersion: 0, emissionKind: DebugDirectivesOnly)
!1 = !DIFile(filename: "khan-0d4dc15b21cc263ed1502c584e2271cae3e4a3de24b64f2db121309c8512443f.ll", directory: ".")
!2 = distinct !DISubprogram(name: "khan_native_transpose_f32_w8", linkageName: "khan_native_transpose_f32_w8", scope: !1, file: !1, line: 1, type: !3, scopeLine: 1, spFlags: DISPFlagDefinition | DISPFlagOptimized, unit: !0)
!3 = !DISubroutineType(types: !4)
!4 = !{}
!5 = !{i32 2, !"Debug Info Version", i32 3}
!6 = !{i32 2, !"Dwarf Version", i32 2}
!10 = !DILocation(line: 12, column: 3, scope: !2)
!11 = !DILocation(line: 13, column: 3, scope: !2)
!12 = !DILocation(line: 14, column: 3, scope: !2)
!13 = !DILocation(line: 15, column: 3, scope: !2)
!14 = !DILocation(line: 16, column: 3, scope: !2)
!15 = !DILocation(line: 17, column: 3, scope: !2)
!16 = !DILocation(line: 18, column: 3, scope: !2)
!17 = !DILocation(line: 19, column: 3, scope: !2)
!18 = !DILocation(line: 20, column: 3, scope: !2)
!19 = !DILocation(line: 21, column: 3, scope: !2)
!20 = !DILocation(line: 22, column: 3, scope: !2)
!21 = !DILocation(line: 23, column: 3, scope: !2)
!22 = !DILocation(line: 24, column: 3, scope: !2)
!23 = !DILocation(line: 25, column: 3, scope: !2)
!24 = !DILocation(line: 27, column: 3, scope: !2)
!25 = !DILocation(line: 28, column: 3, scope: !2)
!26 = !DILocation(line: 29, column: 3, scope: !2)
!27 = !DILocation(line: 30, column: 3, scope: !2)
!28 = !DILocation(line: 31, column: 3, scope: !2)
!29 = !DILocation(line: 32, column: 3, scope: !2)
!30 = !DILocation(line: 33, column: 3, scope: !2)
!31 = !DILocation(line: 34, column: 3, scope: !2)
!32 = !DILocation(line: 36, column: 3, scope: !2)
!33 = !DILocation(line: 37, column: 3, scope: !2)
!34 = !DILocation(line: 39, column: 3, scope: !2)
!35 = !DILocation(line: 40, column: 3, scope: !2)
!36 = !DILocation(line: 41, column: 3, scope: !2)
!37 = !DILocation(line: 42, column: 3, scope: !2)
!38 = !DILocation(line: 43, column: 3, scope: !2)
!39 = !DILocation(line: 45, column: 3, scope: !2)
!40 = !DILocation(line: 46, column: 3, scope: !2)
!41 = !DILocation(line: 48, column: 3, scope: !2)
!42 = !DILocation(line: 50, column: 3, scope: !2)
!43 = !DILocation(line: 51, column: 3, scope: !2)
!44 = !DILocation(line: 52, column: 3, scope: !2)
!45 = !DILocation(line: 53, column: 3, scope: !2)
!46 = !DILocation(line: 54, column: 3, scope: !2)
!47 = !DILocation(line: 55, column: 3, scope: !2)
!48 = !DILocation(line: 56, column: 3, scope: !2)
!49 = !DILocation(line: 57, column: 3, scope: !2)
!50 = !DILocation(line: 58, column: 3, scope: !2)
!51 = !DILocation(line: 59, column: 3, scope: !2)
!52 = !DILocation(line: 60, column: 3, scope: !2)
!53 = !DILocation(line: 61, column: 3, scope: !2)
!54 = !DILocation(line: 62, column: 3, scope: !2)
!55 = !DILocation(line: 63, column: 3, scope: !2)
!56 = !DILocation(line: 64, column: 3, scope: !2)
!57 = !DILocation(line: 65, column: 3, scope: !2)
!58 = !DILocation(line: 66, column: 3, scope: !2)
!59 = !DILocation(line: 67, column: 3, scope: !2)
!60 = !DILocation(line: 68, column: 3, scope: !2)
!61 = !DILocation(line: 70, column: 3, scope: !2)
!62 = !DILocation(line: 71, column: 3, scope: !2)
!63 = !DILocation(line: 72, column: 3, scope: !2)
!64 = !DILocation(line: 73, column: 3, scope: !2)
!65 = !DILocation(line: 74, column: 3, scope: !2)
!66 = !DILocation(line: 75, column: 3, scope: !2)
!67 = !DILocation(line: 76, column: 3, scope: !2)
!68 = !DILocation(line: 77, column: 3, scope: !2)
!69 = !DILocation(line: 78, column: 3, scope: !2)
!70 = !DILocation(line: 79, column: 3, scope: !2)
!71 = !DILocation(line: 80, column: 3, scope: !2)
!72 = !DILocation(line: 81, column: 3, scope: !2)
!73 = !DILocation(line: 83, column: 3, scope: !2)
!74 = !DILocation(line: 84, column: 3, scope: !2)
!75 = !DILocation(line: 86, column: 3, scope: !2)
!76 = !DILocation(line: 87, column: 3, scope: !2)
!77 = !DILocation(line: 88, column: 3, scope: !2)
!78 = !DILocation(line: 90, column: 3, scope: !2)
