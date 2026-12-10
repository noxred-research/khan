; Khan experimental collective-nvptx-0, no device qualification.
target triple = "nvptx64-nvidia-cuda"
declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
declare token @llvm.experimental.convergence.entry()
declare void @llvm.nvvm.barrier.cta.sync.aligned.all(i32)
declare float @llvm.floor.f32(float)
@sm = internal addrspace(3) global [256 x float] undef, align 4
define ptx_kernel void @khan_native_softmax_f32_w256(ptr addrspace(1) %b0, i64 %len0, ptr addrspace(1) %b1, i64 %len1, i32 %p0, i32 %p1, i32 %length, ptr addrspace(1) %fault) convergent "nvvm.reqntid"="256,1,1" {
entry:
  %conv = call token @llvm.experimental.convergence.entry()
  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()
  %row = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
  %row64 = zext i32 %row to i64
  %cols64 = zext i32 %p1 to i64
  %base = mul i64 %row64, %cols64
  %smp = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %tid
  br label %La
La:
  %ac = phi i32 [ %tid, %entry ], [ %acn, %La2 ]
  %am = phi float [ 0xFFF0000000000000, %entry ], [ %amn, %La2 ]
  %ago = icmp ult i32 %ac, %p1
  br i1 %ago, label %La1, label %Ladone
La1:
  %ac64 = zext i32 %ac to i64
  %ai = add i64 %base, %ac64
  %ap = getelementptr i32, ptr addrspace(1) %b0, i64 %ai
  %ab = load i32, ptr addrspace(1) %ap, align 4
  %ne1 = and i32 %ab, 2139095040
  %nn2 = icmp eq i32 %ne1, 2139095040
  %ai32 = trunc i64 %ai to i32
  br i1 %nn2, label %fla, label %fja
fla:
  %foa = atomicrmw umin ptr addrspace(1) %fault, i32 %ai32 monotonic, align 4
  br label %fja
fja:
  %asb = select i1 %nn2, i32 0, i32 %ab
  %av = bitcast i32 %asb to float
  %agt = fcmp ogt float %av, %am
  %amn = select i1 %agt, float %av, float %am
  br label %La2
La2:
  %acn = add i32 %ac, 256
  br label %La
Ladone:
  store float %am, ptr addrspace(3) %smp, align 4
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %mc128 = icmp ult i32 %tid, 128
  br i1 %mc128, label %mt128, label %mj128
mt128:
  %mo128 = add i32 %tid, 128
  %mq128 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo128
  %mx128 = load float, ptr addrspace(3) %mq128, align 4
  %my128 = load float, ptr addrspace(3) %smp, align 4
  %mg128 = fcmp ogt float %mx128, %my128
  %mn128 = select i1 %mg128, float %mx128, float %my128
  store float %mn128, ptr addrspace(3) %smp, align 4
  br label %mj128
mj128:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %mc64 = icmp ult i32 %tid, 64
  br i1 %mc64, label %mt64, label %mj64
mt64:
  %mo64 = add i32 %tid, 64
  %mq64 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo64
  %mx64 = load float, ptr addrspace(3) %mq64, align 4
  %my64 = load float, ptr addrspace(3) %smp, align 4
  %mg64 = fcmp ogt float %mx64, %my64
  %mn64 = select i1 %mg64, float %mx64, float %my64
  store float %mn64, ptr addrspace(3) %smp, align 4
  br label %mj64
mj64:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %mc32 = icmp ult i32 %tid, 32
  br i1 %mc32, label %mt32, label %mj32
mt32:
  %mo32 = add i32 %tid, 32
  %mq32 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo32
  %mx32 = load float, ptr addrspace(3) %mq32, align 4
  %my32 = load float, ptr addrspace(3) %smp, align 4
  %mg32 = fcmp ogt float %mx32, %my32
  %mn32 = select i1 %mg32, float %mx32, float %my32
  store float %mn32, ptr addrspace(3) %smp, align 4
  br label %mj32
mj32:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %mc16 = icmp ult i32 %tid, 16
  br i1 %mc16, label %mt16, label %mj16
mt16:
  %mo16 = add i32 %tid, 16
  %mq16 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo16
  %mx16 = load float, ptr addrspace(3) %mq16, align 4
  %my16 = load float, ptr addrspace(3) %smp, align 4
  %mg16 = fcmp ogt float %mx16, %my16
  %mn16 = select i1 %mg16, float %mx16, float %my16
  store float %mn16, ptr addrspace(3) %smp, align 4
  br label %mj16
mj16:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %mc8 = icmp ult i32 %tid, 8
  br i1 %mc8, label %mt8, label %mj8
mt8:
  %mo8 = add i32 %tid, 8
  %mq8 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo8
  %mx8 = load float, ptr addrspace(3) %mq8, align 4
  %my8 = load float, ptr addrspace(3) %smp, align 4
  %mg8 = fcmp ogt float %mx8, %my8
  %mn8 = select i1 %mg8, float %mx8, float %my8
  store float %mn8, ptr addrspace(3) %smp, align 4
  br label %mj8
mj8:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %mc4 = icmp ult i32 %tid, 4
  br i1 %mc4, label %mt4, label %mj4
mt4:
  %mo4 = add i32 %tid, 4
  %mq4 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo4
  %mx4 = load float, ptr addrspace(3) %mq4, align 4
  %my4 = load float, ptr addrspace(3) %smp, align 4
  %mg4 = fcmp ogt float %mx4, %my4
  %mn4 = select i1 %mg4, float %mx4, float %my4
  store float %mn4, ptr addrspace(3) %smp, align 4
  br label %mj4
mj4:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %mc2 = icmp ult i32 %tid, 2
  br i1 %mc2, label %mt2, label %mj2
mt2:
  %mo2 = add i32 %tid, 2
  %mq2 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo2
  %mx2 = load float, ptr addrspace(3) %mq2, align 4
  %my2 = load float, ptr addrspace(3) %smp, align 4
  %mg2 = fcmp ogt float %mx2, %my2
  %mn2 = select i1 %mg2, float %mx2, float %my2
  store float %mn2, ptr addrspace(3) %smp, align 4
  br label %mj2
mj2:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %mc1 = icmp ult i32 %tid, 1
  br i1 %mc1, label %mt1, label %mj1
mt1:
  %mo1 = add i32 %tid, 1
  %mq1 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo1
  %mx1 = load float, ptr addrspace(3) %mq1, align 4
  %my1 = load float, ptr addrspace(3) %smp, align 4
  %mg1 = fcmp ogt float %mx1, %my1
  %mn1 = select i1 %mg1, float %mx1, float %my1
  store float %mn1, ptr addrspace(3) %smp, align 4
  br label %mj1
mj1:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %rmp = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 0
  %rowmax = load float, ptr addrspace(3) %rmp, align 4
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  br label %Lb
Lb:
  %bc = phi i32 [ %tid, %mj1 ], [ %bcn, %Lb2 ]
  %bs = phi float [ 0.0, %mj1 ], [ %bsn, %Lb2 ]
  %bgo = icmp ult i32 %bc, %p1
  br i1 %bgo, label %Lb1, label %Lbdone
Lb1:
  %bc64 = zext i32 %bc to i64
  %bi = add i64 %base, %bc64
  %bp = getelementptr i32, ptr addrspace(1) %b0, i64 %bi
  %bb = load i32, ptr addrspace(1) %bp, align 4
  %ne3 = and i32 %bb, 2139095040
  %nn4 = icmp eq i32 %ne3, 2139095040
  %bsb = select i1 %nn4, i32 0, i32 %bb
  %bv = bitcast i32 %bsb to float
  %bt = fsub float %bv, %rowmax
  %btb = bitcast float %bt to i32
  %ne5 = and i32 %btb, 2139095040
  %nn6 = icmp eq i32 %ne5, 2139095040
  %bi32 = trunc i64 %bi to i32
  br i1 %nn6, label %flb, label %fjb
flb:
  %fob = atomicrmw umin ptr addrspace(1) %fault, i32 %bi32 monotonic, align 4
  br label %fjb
fjb:
  %bts = select i1 %nn6, float 0.0, float %bt
  %lt7 = fcmp olt float %bts, 0xC054000000000000
  %ep8 = fmul float %bts, 0x3FF7154760000000
  %es9 = fadd float %ep8, 0x3FE0000000000000
  %nf10 = call float @llvm.floor.f32(float %es9)
  %ns11 = select i1 %lt7, float 0.0, float %nf10
  %ni12 = fptosi float %ns11 to i32
  %m113 = fmul float %ns11, 0x3FE62E4000000000
  %r114 = fsub float %bts, %m113
  %m215 = fmul float %ns11, 0x3EB7F7D1C0000000
  %rr16 = fsub float %r114, %m215
  %hm17 = fmul float 0x3F2A01A020000000, %rr16
  %ha18 = fadd float %hm17, 0x3F56C16C20000000
  %hm19 = fmul float %ha18, %rr16
  %ha20 = fadd float %hm19, 0x3F81111120000000
  %hm21 = fmul float %ha20, %rr16
  %ha22 = fadd float %hm21, 0x3FA5555560000000
  %hm23 = fmul float %ha22, %rr16
  %ha24 = fadd float %hm23, 0x3FC5555560000000
  %hm25 = fmul float %ha24, %rr16
  %ha26 = fadd float %hm25, 0x3FE0000000000000
  %hm27 = fmul float %ha26, %rr16
  %ha28 = fadd float %hm27, 0x3FF0000000000000
  %hm29 = fmul float %ha28, %rr16
  %ha30 = fadd float %hm29, 0x3FF0000000000000
  %eb31 = add i32 %ni12, 127
  %ex32 = shl i32 %eb31, 23
  %sc33 = bitcast i32 %ex32 to float
  %ev34 = fmul float %ha30, %sc33
  %er35 = select i1 %lt7, float 0.0, float %ev34
  %bsn = fadd float %bs, %er35
  br label %Lb2
Lb2:
  %bcn = add i32 %bc, 256
  br label %Lb
Lbdone:
  store float %bs, ptr addrspace(3) %smp, align 4
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %sc128 = icmp ult i32 %tid, 128
  br i1 %sc128, label %st128, label %sj128
st128:
  %so128 = add i32 %tid, 128
  %sq128 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so128
  %sx128 = load float, ptr addrspace(3) %sq128, align 4
  %sy128 = load float, ptr addrspace(3) %smp, align 4
  %sn128 = fadd float %sy128, %sx128
  store float %sn128, ptr addrspace(3) %smp, align 4
  br label %sj128
sj128:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %sc64 = icmp ult i32 %tid, 64
  br i1 %sc64, label %st64, label %sj64
st64:
  %so64 = add i32 %tid, 64
  %sq64 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so64
  %sx64 = load float, ptr addrspace(3) %sq64, align 4
  %sy64 = load float, ptr addrspace(3) %smp, align 4
  %sn64 = fadd float %sy64, %sx64
  store float %sn64, ptr addrspace(3) %smp, align 4
  br label %sj64
sj64:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %sc32 = icmp ult i32 %tid, 32
  br i1 %sc32, label %st32, label %sj32
st32:
  %so32 = add i32 %tid, 32
  %sq32 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so32
  %sx32 = load float, ptr addrspace(3) %sq32, align 4
  %sy32 = load float, ptr addrspace(3) %smp, align 4
  %sn32 = fadd float %sy32, %sx32
  store float %sn32, ptr addrspace(3) %smp, align 4
  br label %sj32
sj32:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %sc16 = icmp ult i32 %tid, 16
  br i1 %sc16, label %st16, label %sj16
st16:
  %so16 = add i32 %tid, 16
  %sq16 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so16
  %sx16 = load float, ptr addrspace(3) %sq16, align 4
  %sy16 = load float, ptr addrspace(3) %smp, align 4
  %sn16 = fadd float %sy16, %sx16
  store float %sn16, ptr addrspace(3) %smp, align 4
  br label %sj16
sj16:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %sc8 = icmp ult i32 %tid, 8
  br i1 %sc8, label %st8, label %sj8
st8:
  %so8 = add i32 %tid, 8
  %sq8 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so8
  %sx8 = load float, ptr addrspace(3) %sq8, align 4
  %sy8 = load float, ptr addrspace(3) %smp, align 4
  %sn8 = fadd float %sy8, %sx8
  store float %sn8, ptr addrspace(3) %smp, align 4
  br label %sj8
sj8:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %sc4 = icmp ult i32 %tid, 4
  br i1 %sc4, label %st4, label %sj4
st4:
  %so4 = add i32 %tid, 4
  %sq4 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so4
  %sx4 = load float, ptr addrspace(3) %sq4, align 4
  %sy4 = load float, ptr addrspace(3) %smp, align 4
  %sn4 = fadd float %sy4, %sx4
  store float %sn4, ptr addrspace(3) %smp, align 4
  br label %sj4
sj4:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %sc2 = icmp ult i32 %tid, 2
  br i1 %sc2, label %st2, label %sj2
st2:
  %so2 = add i32 %tid, 2
  %sq2 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so2
  %sx2 = load float, ptr addrspace(3) %sq2, align 4
  %sy2 = load float, ptr addrspace(3) %smp, align 4
  %sn2 = fadd float %sy2, %sx2
  store float %sn2, ptr addrspace(3) %smp, align 4
  br label %sj2
sj2:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %sc1 = icmp ult i32 %tid, 1
  br i1 %sc1, label %st1, label %sj1
st1:
  %so1 = add i32 %tid, 1
  %sq1 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so1
  %sx1 = load float, ptr addrspace(3) %sq1, align 4
  %sy1 = load float, ptr addrspace(3) %smp, align 4
  %sn1 = fadd float %sy1, %sx1
  store float %sn1, ptr addrspace(3) %smp, align 4
  br label %sj1
sj1:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %total = load float, ptr addrspace(3) %rmp, align 4
  br label %Lc
Lc:
  %cc = phi i32 [ %tid, %sj1 ], [ %ccn, %Lc2 ]
  %cgo = icmp ult i32 %cc, %p1
  br i1 %cgo, label %Lc1, label %Lcdone
Lc1:
  %cc64 = zext i32 %cc to i64
  %ci = add i64 %base, %cc64
  %cp = getelementptr i32, ptr addrspace(1) %b0, i64 %ci
  %cb = load i32, ptr addrspace(1) %cp, align 4
  %ne36 = and i32 %cb, 2139095040
  %nn37 = icmp eq i32 %ne36, 2139095040
  %csb = select i1 %nn37, i32 0, i32 %cb
  %cv = bitcast i32 %csb to float
  %ct = fsub float %cv, %rowmax
  %ctb = bitcast float %ct to i32
  %ne38 = and i32 %ctb, 2139095040
  %nn39 = icmp eq i32 %ne38, 2139095040
  %cts = select i1 %nn39, float 0.0, float %ct
  %lt40 = fcmp olt float %cts, 0xC054000000000000
  %ep41 = fmul float %cts, 0x3FF7154760000000
  %es42 = fadd float %ep41, 0x3FE0000000000000
  %nf43 = call float @llvm.floor.f32(float %es42)
  %ns44 = select i1 %lt40, float 0.0, float %nf43
  %ni45 = fptosi float %ns44 to i32
  %m146 = fmul float %ns44, 0x3FE62E4000000000
  %r147 = fsub float %cts, %m146
  %m248 = fmul float %ns44, 0x3EB7F7D1C0000000
  %rr49 = fsub float %r147, %m248
  %hm50 = fmul float 0x3F2A01A020000000, %rr49
  %ha51 = fadd float %hm50, 0x3F56C16C20000000
  %hm52 = fmul float %ha51, %rr49
  %ha53 = fadd float %hm52, 0x3F81111120000000
  %hm54 = fmul float %ha53, %rr49
  %ha55 = fadd float %hm54, 0x3FA5555560000000
  %hm56 = fmul float %ha55, %rr49
  %ha57 = fadd float %hm56, 0x3FC5555560000000
  %hm58 = fmul float %ha57, %rr49
  %ha59 = fadd float %hm58, 0x3FE0000000000000
  %hm60 = fmul float %ha59, %rr49
  %ha61 = fadd float %hm60, 0x3FF0000000000000
  %hm62 = fmul float %ha61, %rr49
  %ha63 = fadd float %hm62, 0x3FF0000000000000
  %eb64 = add i32 %ni45, 127
  %ex65 = shl i32 %eb64, 23
  %sc66 = bitcast i32 %ex65 to float
  %ev67 = fmul float %ha63, %sc66
  %er68 = select i1 %lt40, float 0.0, float %ev67
  %cq = fdiv float %er68, %total
  %co = getelementptr float, ptr addrspace(1) %b1, i64 %ci
  store float %cq, ptr addrspace(1) %co, align 4
  br label %Lc2
Lc2:
  %ccn = add i32 %cc, 256
  br label %Lc
Lcdone:
  ret void
}
