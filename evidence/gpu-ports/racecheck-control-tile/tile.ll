; Khan experimental collective-nvptx-0, no device qualification.
target triple = "nvptx64-nvidia-cuda"
declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.z()
declare token @llvm.experimental.convergence.entry()
declare token @llvm.experimental.convergence.loop()
declare void @llvm.nvvm.barrier.cta.sync.aligned.all(i32)
@tile1 = internal addrspace(3) global [64 x float] undef, align 4
@tile3 = internal addrspace(3) global [64 x float] undef, align 4
define ptx_kernel void @khan_native_tile_matmul_b590955914306050(ptr addrspace(1) %b0, i64 %len0, ptr addrspace(1) %b1, i64 %len1, ptr addrspace(1) %b2, i64 %len2, i32 %p0, i32 %p1, i32 %p2, i32 %length, ptr addrspace(1) %fault) convergent "nvvm.reqntid"="64,1,1" {
entry:
  %conv = call token @llvm.experimental.convergence.entry()
  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()
  %bx = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
  %by = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()
  %bz = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.z()
  %lx = and i32 %tid, 7
  %ly = lshr i32 %tid, 3
  %bx8 = mul i32 %bx, 8
  %by8 = mul i32 %by, 8
  %bz64 = zext i32 %bz to i64
  %m64 = zext i32 %p0 to i64
  %k64 = zext i32 %p1 to i64
  %n64 = zext i32 %p2 to i64
  %kplus = add i32 %p1, 7
  %kblocks = lshr i32 %kplus, 3
  %hasloop = icmp ne i32 %kblocks, 0
  br i1 %hasloop, label %loop, label %after
loop:
  %kb = phi i32 [ 0, %entry ], [ %kbnext, %mj ]
  %acc = phi float [ 0.0, %entry ], [ %accnext, %mj ]
  %tok = call token @llvm.experimental.convergence.loop() [ "convergencectrl"(token %conv) ]
  %kbase = mul i32 %kb, 8
  %r0 = add i32 %by8, %ly
  %c0 = add i32 %kbase, %lx
  %rv0 = icmp ult i32 %r0, %p0
  %cv0 = icmp ult i32 %c0, %p1
  %mk0 = and i1 %rv0, %cv0
  br i1 %mk0, label %ld1, label %ldj1
ld1:
  %lr1 = zext i32 %r0 to i64
  %lc1 = zext i32 %c0 to i64
  %le01 = mul i64 %bz64, %m64
  %le11 = add i64 %le01, %lr1
  %le21 = mul i64 %le11, %k64
  %li1 = add i64 %le21, %lc1
  %lp1 = getelementptr i32, ptr addrspace(1) %b0, i64 %li1
  %lbits1 = load i32, ptr addrspace(1) %lp1, align 4
  %lex1 = and i32 %lbits1, 2139095040
  %lnf1 = icmp eq i32 %lex1, 2139095040
  %lsafe1 = select i1 %lnf1, i32 0, i32 %lbits1
  br label %ldj1
ldj1:
  %vb1 = phi i32 [ 0, %loop ], [ %lsafe1, %ld1 ]
  %nfp1 = phi i1 [ false, %loop ], [ %lnf1, %ld1 ]
  br i1 %nfp1, label %lf1, label %ls1
lf1:
  %fr1 = zext i32 %r0 to i64
  %fc1 = zext i32 %c0 to i64
  %fm1 = mul i64 %bz64, %m64
  %fa1 = add i64 %fm1, %fr1
  %fk1 = mul i64 %fa1, %n64
  %fk321 = trunc i64 %fk1 to i32
  %fo1 = atomicrmw umin ptr addrspace(1) %fault, i32 %fk321 monotonic, align 4
  br label %ls1
ls1:
  %vf1 = bitcast i32 %vb1 to float
  %sp1 = getelementptr [64 x float], ptr addrspace(3) @tile1, i32 0, i32 %tid
  store float %vf1, ptr addrspace(3) %sp1, align 4
  %r2 = add i32 %kbase, %ly
  %c2 = add i32 %bx8, %lx
  %rv2 = icmp ult i32 %r2, %p1
  %cv2 = icmp ult i32 %c2, %p2
  %mk2 = and i1 %rv2, %cv2
  br i1 %mk2, label %ld3, label %ldj3
ld3:
  %lr3 = zext i32 %r2 to i64
  %lc3 = zext i32 %c2 to i64
  %le03 = mul i64 %bz64, %k64
  %le13 = add i64 %le03, %lr3
  %le23 = mul i64 %le13, %n64
  %li3 = add i64 %le23, %lc3
  %lp3 = getelementptr i32, ptr addrspace(1) %b1, i64 %li3
  %lbits3 = load i32, ptr addrspace(1) %lp3, align 4
  %lex3 = and i32 %lbits3, 2139095040
  %lnf3 = icmp eq i32 %lex3, 2139095040
  %lsafe3 = select i1 %lnf3, i32 0, i32 %lbits3
  br label %ldj3
ldj3:
  %vb3 = phi i32 [ 0, %ls1 ], [ %lsafe3, %ld3 ]
  %nfp3 = phi i1 [ false, %ls1 ], [ %lnf3, %ld3 ]
  br i1 %nfp3, label %lf3, label %ls3
lf3:
  %fr3 = zext i32 %r2 to i64
  %fc3 = zext i32 %c2 to i64
  %fm3 = mul i64 %bz64, %m64
  %fa3 = mul i64 %fm3, %n64
  %fk3 = add i64 %fa3, %fc3
  %fk323 = trunc i64 %fk3 to i32
  %fo3 = atomicrmw umin ptr addrspace(1) %fault, i32 %fk323 monotonic, align 4
  br label %ls3
ls3:
  %vf3 = bitcast i32 %vb3 to float
  %sp3 = getelementptr [64 x float], ptr addrspace(3) @tile3, i32 0, i32 %tid
  store float %vf3, ptr addrspace(3) %sp3, align 4
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %tok) ]
  %orow = add i32 %by8, %ly
  %ocol = add i32 %bx8, %lx
  %orow64 = zext i32 %orow to i64
  %ocol64 = zext i32 %ocol to i64
  %ok0 = mul i64 %bz64, %m64
  %ok1 = add i64 %ok0, %orow64
  %ok2 = mul i64 %ok1, %n64
  %ok3 = add i64 %ok2, %ocol64
  %okey = trunc i64 %ok3 to i32
  %ma0i0 = mul i32 %ly, 8
  %ma0i = add i32 %ma0i0, 0
  %ma0p = getelementptr [64 x float], ptr addrspace(3) @tile1, i32 0, i32 %ma0i
  %ma0 = load float, ptr addrspace(3) %ma0p, align 4
  %mb0i0 = mul i32 0, 8
  %mb0i = add i32 %mb0i0, %lx
  %mb0p = getelementptr [64 x float], ptr addrspace(3) @tile3, i32 0, i32 %mb0i
  %mb0 = load float, ptr addrspace(3) %mb0p, align 4
  %mp0 = fmul float %ma0, %mb0
  %ms0 = fadd float %acc, %mp0
  %mxp0 = bitcast float %mp0 to i32
  %mep0 = and i32 %mxp0, 2139095040
  %mnp0 = icmp eq i32 %mep0, 2139095040
  %mop0 = or i1 false, %mnp0
  %mxs0 = bitcast float %ms0 to i32
  %mes0 = and i32 %mxs0, 2139095040
  %mns0 = icmp eq i32 %mes0, 2139095040
  %mos0 = or i1 %mop0, %mns0
  %ma1i0 = mul i32 %ly, 8
  %ma1i = add i32 %ma1i0, 1
  %ma1p = getelementptr [64 x float], ptr addrspace(3) @tile1, i32 0, i32 %ma1i
  %ma1 = load float, ptr addrspace(3) %ma1p, align 4
  %mb1i0 = mul i32 1, 8
  %mb1i = add i32 %mb1i0, %lx
  %mb1p = getelementptr [64 x float], ptr addrspace(3) @tile3, i32 0, i32 %mb1i
  %mb1 = load float, ptr addrspace(3) %mb1p, align 4
  %mp1 = fmul float %ma1, %mb1
  %ms1 = fadd float %ms0, %mp1
  %mxp1 = bitcast float %mp1 to i32
  %mep1 = and i32 %mxp1, 2139095040
  %mnp1 = icmp eq i32 %mep1, 2139095040
  %mop1 = or i1 %mos0, %mnp1
  %mxs1 = bitcast float %ms1 to i32
  %mes1 = and i32 %mxs1, 2139095040
  %mns1 = icmp eq i32 %mes1, 2139095040
  %mos1 = or i1 %mop1, %mns1
  %ma2i0 = mul i32 %ly, 8
  %ma2i = add i32 %ma2i0, 2
  %ma2p = getelementptr [64 x float], ptr addrspace(3) @tile1, i32 0, i32 %ma2i
  %ma2 = load float, ptr addrspace(3) %ma2p, align 4
  %mb2i0 = mul i32 2, 8
  %mb2i = add i32 %mb2i0, %lx
  %mb2p = getelementptr [64 x float], ptr addrspace(3) @tile3, i32 0, i32 %mb2i
  %mb2 = load float, ptr addrspace(3) %mb2p, align 4
  %mp2 = fmul float %ma2, %mb2
  %ms2 = fadd float %ms1, %mp2
  %mxp2 = bitcast float %mp2 to i32
  %mep2 = and i32 %mxp2, 2139095040
  %mnp2 = icmp eq i32 %mep2, 2139095040
  %mop2 = or i1 %mos1, %mnp2
  %mxs2 = bitcast float %ms2 to i32
  %mes2 = and i32 %mxs2, 2139095040
  %mns2 = icmp eq i32 %mes2, 2139095040
  %mos2 = or i1 %mop2, %mns2
  %ma3i0 = mul i32 %ly, 8
  %ma3i = add i32 %ma3i0, 3
  %ma3p = getelementptr [64 x float], ptr addrspace(3) @tile1, i32 0, i32 %ma3i
  %ma3 = load float, ptr addrspace(3) %ma3p, align 4
  %mb3i0 = mul i32 3, 8
  %mb3i = add i32 %mb3i0, %lx
  %mb3p = getelementptr [64 x float], ptr addrspace(3) @tile3, i32 0, i32 %mb3i
  %mb3 = load float, ptr addrspace(3) %mb3p, align 4
  %mp3 = fmul float %ma3, %mb3
  %ms3 = fadd float %ms2, %mp3
  %mxp3 = bitcast float %mp3 to i32
  %mep3 = and i32 %mxp3, 2139095040
  %mnp3 = icmp eq i32 %mep3, 2139095040
  %mop3 = or i1 %mos2, %mnp3
  %mxs3 = bitcast float %ms3 to i32
  %mes3 = and i32 %mxs3, 2139095040
  %mns3 = icmp eq i32 %mes3, 2139095040
  %mos3 = or i1 %mop3, %mns3
  %ma4i0 = mul i32 %ly, 8
  %ma4i = add i32 %ma4i0, 4
  %ma4p = getelementptr [64 x float], ptr addrspace(3) @tile1, i32 0, i32 %ma4i
  %ma4 = load float, ptr addrspace(3) %ma4p, align 4
  %mb4i0 = mul i32 4, 8
  %mb4i = add i32 %mb4i0, %lx
  %mb4p = getelementptr [64 x float], ptr addrspace(3) @tile3, i32 0, i32 %mb4i
  %mb4 = load float, ptr addrspace(3) %mb4p, align 4
  %mp4 = fmul float %ma4, %mb4
  %ms4 = fadd float %ms3, %mp4
  %mxp4 = bitcast float %mp4 to i32
  %mep4 = and i32 %mxp4, 2139095040
  %mnp4 = icmp eq i32 %mep4, 2139095040
  %mop4 = or i1 %mos3, %mnp4
  %mxs4 = bitcast float %ms4 to i32
  %mes4 = and i32 %mxs4, 2139095040
  %mns4 = icmp eq i32 %mes4, 2139095040
  %mos4 = or i1 %mop4, %mns4
  %ma5i0 = mul i32 %ly, 8
  %ma5i = add i32 %ma5i0, 5
  %ma5p = getelementptr [64 x float], ptr addrspace(3) @tile1, i32 0, i32 %ma5i
  %ma5 = load float, ptr addrspace(3) %ma5p, align 4
  %mb5i0 = mul i32 5, 8
  %mb5i = add i32 %mb5i0, %lx
  %mb5p = getelementptr [64 x float], ptr addrspace(3) @tile3, i32 0, i32 %mb5i
  %mb5 = load float, ptr addrspace(3) %mb5p, align 4
  %mp5 = fmul float %ma5, %mb5
  %ms5 = fadd float %ms4, %mp5
  %mxp5 = bitcast float %mp5 to i32
  %mep5 = and i32 %mxp5, 2139095040
  %mnp5 = icmp eq i32 %mep5, 2139095040
  %mop5 = or i1 %mos4, %mnp5
  %mxs5 = bitcast float %ms5 to i32
  %mes5 = and i32 %mxs5, 2139095040
  %mns5 = icmp eq i32 %mes5, 2139095040
  %mos5 = or i1 %mop5, %mns5
  %ma6i0 = mul i32 %ly, 8
  %ma6i = add i32 %ma6i0, 6
  %ma6p = getelementptr [64 x float], ptr addrspace(3) @tile1, i32 0, i32 %ma6i
  %ma6 = load float, ptr addrspace(3) %ma6p, align 4
  %mb6i0 = mul i32 6, 8
  %mb6i = add i32 %mb6i0, %lx
  %mb6p = getelementptr [64 x float], ptr addrspace(3) @tile3, i32 0, i32 %mb6i
  %mb6 = load float, ptr addrspace(3) %mb6p, align 4
  %mp6 = fmul float %ma6, %mb6
  %ms6 = fadd float %ms5, %mp6
  %mxp6 = bitcast float %mp6 to i32
  %mep6 = and i32 %mxp6, 2139095040
  %mnp6 = icmp eq i32 %mep6, 2139095040
  %mop6 = or i1 %mos5, %mnp6
  %mxs6 = bitcast float %ms6 to i32
  %mes6 = and i32 %mxs6, 2139095040
  %mns6 = icmp eq i32 %mes6, 2139095040
  %mos6 = or i1 %mop6, %mns6
  %ma7i0 = mul i32 %ly, 8
  %ma7i = add i32 %ma7i0, 7
  %ma7p = getelementptr [64 x float], ptr addrspace(3) @tile1, i32 0, i32 %ma7i
  %ma7 = load float, ptr addrspace(3) %ma7p, align 4
  %mb7i0 = mul i32 7, 8
  %mb7i = add i32 %mb7i0, %lx
  %mb7p = getelementptr [64 x float], ptr addrspace(3) @tile3, i32 0, i32 %mb7i
  %mb7 = load float, ptr addrspace(3) %mb7p, align 4
  %mp7 = fmul float %ma7, %mb7
  %accnext = fadd float %ms6, %mp7
  %mxp7 = bitcast float %mp7 to i32
  %mep7 = and i32 %mxp7, 2139095040
  %mnp7 = icmp eq i32 %mep7, 2139095040
  %mop7 = or i1 %mos6, %mnp7
  %mxs7 = bitcast float %accnext to i32
  %mes7 = and i32 %mxs7, 2139095040
  %mns7 = icmp eq i32 %mes7, 2139095040
  %mos7 = or i1 %mop7, %mns7
  br i1 %mos7, label %mf, label %mj
mf:
  %mfo = atomicrmw umin ptr addrspace(1) %fault, i32 %okey monotonic, align 4
  br label %mj
mj:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %tok) ]
  %kbnext = add i32 %kb, 1
  %again = icmp ult i32 %kbnext, %kblocks
  br i1 %again, label %loop, label %after
after:
  %accfinal = phi float [ 0.0, %entry ], [ %accnext, %mj ]
  %reluc = fcmp ogt float %accfinal, 0.0
  %reluv = select i1 %reluc, float %accfinal, float 0.0
  %r4 = add i32 %by8, %ly
  %c4 = add i32 %bx8, %lx
  %rv4 = icmp ult i32 %r4, %p0
  %cv4 = icmp ult i32 %c4, %p2
  %mk4 = and i1 %rv4, %cv4
  br i1 %mk4, label %store, label %exit
store:
  %sr = zext i32 %r4 to i64
  %sc = zext i32 %c4 to i64
  %se0 = mul i64 %bz64, %m64
  %se1 = add i64 %se0, %sr
  %se2 = mul i64 %se1, %n64
  %si = add i64 %se2, %sc
  %sp = getelementptr float, ptr addrspace(1) %b2, i64 %si
  store float %reluv, ptr addrspace(1) %sp, align 4
  br label %exit
exit:
  ret void
}
