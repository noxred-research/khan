; Khan experimental collective-nvptx-0, no device qualification.
target triple = "nvptx64-nvidia-cuda"
declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
declare token @llvm.experimental.convergence.entry()
declare void @llvm.nvvm.barrier.cta.sync.aligned.all(i32)
declare float @llvm.floor.f32(float)
@sm = internal addrspace(3) global [256 x float] undef, align 4
define ptx_kernel void @khan_native_softmax_f32_w256(ptr addrspace(1) %b0, i64 %len0, ptr addrspace(1) %b1, i64 %len1, i32 %p0, i32 %p1, i32 %length, ptr addrspace(1) %fault) convergent "nvvm.reqntid"="256,1,1" !dbg !2 {
entry:
  %conv = call token @llvm.experimental.convergence.entry(), !dbg !10
  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x(), !dbg !11
  %row = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x(), !dbg !12
  %row64 = zext i32 %row to i64, !dbg !13
  %cols64 = zext i32 %p1 to i64, !dbg !14
  %base = mul i64 %row64, %cols64, !dbg !15
  %smp = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %tid, !dbg !16
  br label %La, !dbg !17
La:
  %ac = phi i32 [ %tid, %entry ], [ %acn, %La2 ], !dbg !18
  %am = phi float [ 0xFFF0000000000000, %entry ], [ %amn, %La2 ], !dbg !19
  %ago = icmp ult i32 %ac, %p1, !dbg !20
  br i1 %ago, label %La1, label %Ladone, !dbg !21
La1:
  %ac64 = zext i32 %ac to i64, !dbg !22
  %ai = add i64 %base, %ac64, !dbg !23
  %ap = getelementptr i32, ptr addrspace(1) %b0, i64 %ai, !dbg !24
  %ab = load i32, ptr addrspace(1) %ap, align 4, !dbg !25
  %ne1 = and i32 %ab, 2139095040, !dbg !26
  %nn2 = icmp eq i32 %ne1, 2139095040, !dbg !27
  %ai32 = trunc i64 %ai to i32, !dbg !28
  br i1 %nn2, label %fla, label %fja, !dbg !29
fla:
  %foa = atomicrmw umin ptr addrspace(1) %fault, i32 %ai32 monotonic, align 4, !dbg !30
  br label %fja, !dbg !31
fja:
  %asb = select i1 %nn2, i32 0, i32 %ab, !dbg !32
  %av = bitcast i32 %asb to float, !dbg !33
  %agt = fcmp ogt float %av, %am, !dbg !34
  %amn = select i1 %agt, float %av, float %am, !dbg !35
  br label %La2, !dbg !36
La2:
  %acn = add i32 %ac, 256, !dbg !37
  br label %La, !dbg !38
Ladone:
  store float %am, ptr addrspace(3) %smp, align 4, !dbg !39
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !40
  %mc128 = icmp ult i32 %tid, 128, !dbg !41
  br i1 %mc128, label %mt128, label %mj128, !dbg !42
mt128:
  %mo128 = add i32 %tid, 128, !dbg !43
  %mq128 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo128, !dbg !44
  %mx128 = load float, ptr addrspace(3) %mq128, align 4, !dbg !45
  %my128 = load float, ptr addrspace(3) %smp, align 4, !dbg !46
  %mg128 = fcmp ogt float %mx128, %my128, !dbg !47
  %mn128 = select i1 %mg128, float %mx128, float %my128, !dbg !48
  store float %mn128, ptr addrspace(3) %smp, align 4, !dbg !49
  br label %mj128, !dbg !50
mj128:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !51
  %mc64 = icmp ult i32 %tid, 64, !dbg !52
  br i1 %mc64, label %mt64, label %mj64, !dbg !53
mt64:
  %mo64 = add i32 %tid, 64, !dbg !54
  %mq64 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo64, !dbg !55
  %mx64 = load float, ptr addrspace(3) %mq64, align 4, !dbg !56
  %my64 = load float, ptr addrspace(3) %smp, align 4, !dbg !57
  %mg64 = fcmp ogt float %mx64, %my64, !dbg !58
  %mn64 = select i1 %mg64, float %mx64, float %my64, !dbg !59
  store float %mn64, ptr addrspace(3) %smp, align 4, !dbg !60
  br label %mj64, !dbg !61
mj64:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !62
  %mc32 = icmp ult i32 %tid, 32, !dbg !63
  br i1 %mc32, label %mt32, label %mj32, !dbg !64
mt32:
  %mo32 = add i32 %tid, 32, !dbg !65
  %mq32 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo32, !dbg !66
  %mx32 = load float, ptr addrspace(3) %mq32, align 4, !dbg !67
  %my32 = load float, ptr addrspace(3) %smp, align 4, !dbg !68
  %mg32 = fcmp ogt float %mx32, %my32, !dbg !69
  %mn32 = select i1 %mg32, float %mx32, float %my32, !dbg !70
  store float %mn32, ptr addrspace(3) %smp, align 4, !dbg !71
  br label %mj32, !dbg !72
mj32:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !73
  %mc16 = icmp ult i32 %tid, 16, !dbg !74
  br i1 %mc16, label %mt16, label %mj16, !dbg !75
mt16:
  %mo16 = add i32 %tid, 16, !dbg !76
  %mq16 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo16, !dbg !77
  %mx16 = load float, ptr addrspace(3) %mq16, align 4, !dbg !78
  %my16 = load float, ptr addrspace(3) %smp, align 4, !dbg !79
  %mg16 = fcmp ogt float %mx16, %my16, !dbg !80
  %mn16 = select i1 %mg16, float %mx16, float %my16, !dbg !81
  store float %mn16, ptr addrspace(3) %smp, align 4, !dbg !82
  br label %mj16, !dbg !83
mj16:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !84
  %mc8 = icmp ult i32 %tid, 8, !dbg !85
  br i1 %mc8, label %mt8, label %mj8, !dbg !86
mt8:
  %mo8 = add i32 %tid, 8, !dbg !87
  %mq8 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo8, !dbg !88
  %mx8 = load float, ptr addrspace(3) %mq8, align 4, !dbg !89
  %my8 = load float, ptr addrspace(3) %smp, align 4, !dbg !90
  %mg8 = fcmp ogt float %mx8, %my8, !dbg !91
  %mn8 = select i1 %mg8, float %mx8, float %my8, !dbg !92
  store float %mn8, ptr addrspace(3) %smp, align 4, !dbg !93
  br label %mj8, !dbg !94
mj8:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !95
  %mc4 = icmp ult i32 %tid, 4, !dbg !96
  br i1 %mc4, label %mt4, label %mj4, !dbg !97
mt4:
  %mo4 = add i32 %tid, 4, !dbg !98
  %mq4 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo4, !dbg !99
  %mx4 = load float, ptr addrspace(3) %mq4, align 4, !dbg !100
  %my4 = load float, ptr addrspace(3) %smp, align 4, !dbg !101
  %mg4 = fcmp ogt float %mx4, %my4, !dbg !102
  %mn4 = select i1 %mg4, float %mx4, float %my4, !dbg !103
  store float %mn4, ptr addrspace(3) %smp, align 4, !dbg !104
  br label %mj4, !dbg !105
mj4:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !106
  %mc2 = icmp ult i32 %tid, 2, !dbg !107
  br i1 %mc2, label %mt2, label %mj2, !dbg !108
mt2:
  %mo2 = add i32 %tid, 2, !dbg !109
  %mq2 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo2, !dbg !110
  %mx2 = load float, ptr addrspace(3) %mq2, align 4, !dbg !111
  %my2 = load float, ptr addrspace(3) %smp, align 4, !dbg !112
  %mg2 = fcmp ogt float %mx2, %my2, !dbg !113
  %mn2 = select i1 %mg2, float %mx2, float %my2, !dbg !114
  store float %mn2, ptr addrspace(3) %smp, align 4, !dbg !115
  br label %mj2, !dbg !116
mj2:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !117
  %mc1 = icmp ult i32 %tid, 1, !dbg !118
  br i1 %mc1, label %mt1, label %mj1, !dbg !119
mt1:
  %mo1 = add i32 %tid, 1, !dbg !120
  %mq1 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo1, !dbg !121
  %mx1 = load float, ptr addrspace(3) %mq1, align 4, !dbg !122
  %my1 = load float, ptr addrspace(3) %smp, align 4, !dbg !123
  %mg1 = fcmp ogt float %mx1, %my1, !dbg !124
  %mn1 = select i1 %mg1, float %mx1, float %my1, !dbg !125
  store float %mn1, ptr addrspace(3) %smp, align 4, !dbg !126
  br label %mj1, !dbg !127
mj1:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !128
  %rmp = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 0, !dbg !129
  %rowmax = load float, ptr addrspace(3) %rmp, align 4, !dbg !130
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !131
  br label %Lb, !dbg !132
Lb:
  %bc = phi i32 [ %tid, %mj1 ], [ %bcn, %Lb2 ], !dbg !133
  %bs = phi float [ 0.0, %mj1 ], [ %bsn, %Lb2 ], !dbg !134
  %bgo = icmp ult i32 %bc, %p1, !dbg !135
  br i1 %bgo, label %Lb1, label %Lbdone, !dbg !136
Lb1:
  %bc64 = zext i32 %bc to i64, !dbg !137
  %bi = add i64 %base, %bc64, !dbg !138
  %bp = getelementptr i32, ptr addrspace(1) %b0, i64 %bi, !dbg !139
  %bb = load i32, ptr addrspace(1) %bp, align 4, !dbg !140
  %ne3 = and i32 %bb, 2139095040, !dbg !141
  %nn4 = icmp eq i32 %ne3, 2139095040, !dbg !142
  %bsb = select i1 %nn4, i32 0, i32 %bb, !dbg !143
  %bv = bitcast i32 %bsb to float, !dbg !144
  %bt = fsub float %bv, %rowmax, !dbg !145
  %btb = bitcast float %bt to i32, !dbg !146
  %ne5 = and i32 %btb, 2139095040, !dbg !147
  %nn6 = icmp eq i32 %ne5, 2139095040, !dbg !148
  %bi32 = trunc i64 %bi to i32, !dbg !149
  br i1 %nn6, label %flb, label %fjb, !dbg !150
flb:
  %fob = atomicrmw umin ptr addrspace(1) %fault, i32 %bi32 monotonic, align 4, !dbg !151
  br label %fjb, !dbg !152
fjb:
  %bts = select i1 %nn6, float 0.0, float %bt, !dbg !153
  %lt7 = fcmp olt float %bts, 0xC054000000000000, !dbg !154
  %ep8 = fmul float %bts, 0x3FF7154760000000, !dbg !155
  %es9 = fadd float %ep8, 0x3FE0000000000000, !dbg !156
  %nf10 = call float @llvm.floor.f32(float %es9), !dbg !157
  %ns11 = select i1 %lt7, float 0.0, float %nf10, !dbg !158
  %ni12 = fptosi float %ns11 to i32, !dbg !159
  %m113 = fmul float %ns11, 0x3FE62E4000000000, !dbg !160
  %r114 = fsub float %bts, %m113, !dbg !161
  %m215 = fmul float %ns11, 0x3EB7F7D1C0000000, !dbg !162
  %rr16 = fsub float %r114, %m215, !dbg !163
  %hm17 = fmul float 0x3F2A01A020000000, %rr16, !dbg !164
  %ha18 = fadd float %hm17, 0x3F56C16C20000000, !dbg !165
  %hm19 = fmul float %ha18, %rr16, !dbg !166
  %ha20 = fadd float %hm19, 0x3F81111120000000, !dbg !167
  %hm21 = fmul float %ha20, %rr16, !dbg !168
  %ha22 = fadd float %hm21, 0x3FA5555560000000, !dbg !169
  %hm23 = fmul float %ha22, %rr16, !dbg !170
  %ha24 = fadd float %hm23, 0x3FC5555560000000, !dbg !171
  %hm25 = fmul float %ha24, %rr16, !dbg !172
  %ha26 = fadd float %hm25, 0x3FE0000000000000, !dbg !173
  %hm27 = fmul float %ha26, %rr16, !dbg !174
  %ha28 = fadd float %hm27, 0x3FF0000000000000, !dbg !175
  %hm29 = fmul float %ha28, %rr16, !dbg !176
  %ha30 = fadd float %hm29, 0x3FF0000000000000, !dbg !177
  %eb31 = add i32 %ni12, 127, !dbg !178
  %ex32 = shl i32 %eb31, 23, !dbg !179
  %sc33 = bitcast i32 %ex32 to float, !dbg !180
  %ev34 = fmul float %ha30, %sc33, !dbg !181
  %er35 = select i1 %lt7, float 0.0, float %ev34, !dbg !182
  %bsn = fadd float %bs, %er35, !dbg !183
  br label %Lb2, !dbg !184
Lb2:
  %bcn = add i32 %bc, 256, !dbg !185
  br label %Lb, !dbg !186
Lbdone:
  store float %bs, ptr addrspace(3) %smp, align 4, !dbg !187
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !188
  %sc128 = icmp ult i32 %tid, 128, !dbg !189
  br i1 %sc128, label %st128, label %sj128, !dbg !190
st128:
  %so128 = add i32 %tid, 128, !dbg !191
  %sq128 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so128, !dbg !192
  %sx128 = load float, ptr addrspace(3) %sq128, align 4, !dbg !193
  %sy128 = load float, ptr addrspace(3) %smp, align 4, !dbg !194
  %sn128 = fadd float %sy128, %sx128, !dbg !195
  store float %sn128, ptr addrspace(3) %smp, align 4, !dbg !196
  br label %sj128, !dbg !197
sj128:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !198
  %sc64 = icmp ult i32 %tid, 64, !dbg !199
  br i1 %sc64, label %st64, label %sj64, !dbg !200
st64:
  %so64 = add i32 %tid, 64, !dbg !201
  %sq64 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so64, !dbg !202
  %sx64 = load float, ptr addrspace(3) %sq64, align 4, !dbg !203
  %sy64 = load float, ptr addrspace(3) %smp, align 4, !dbg !204
  %sn64 = fadd float %sy64, %sx64, !dbg !205
  store float %sn64, ptr addrspace(3) %smp, align 4, !dbg !206
  br label %sj64, !dbg !207
sj64:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !208
  %sc32 = icmp ult i32 %tid, 32, !dbg !209
  br i1 %sc32, label %st32, label %sj32, !dbg !210
st32:
  %so32 = add i32 %tid, 32, !dbg !211
  %sq32 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so32, !dbg !212
  %sx32 = load float, ptr addrspace(3) %sq32, align 4, !dbg !213
  %sy32 = load float, ptr addrspace(3) %smp, align 4, !dbg !214
  %sn32 = fadd float %sy32, %sx32, !dbg !215
  store float %sn32, ptr addrspace(3) %smp, align 4, !dbg !216
  br label %sj32, !dbg !217
sj32:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !218
  %sc16 = icmp ult i32 %tid, 16, !dbg !219
  br i1 %sc16, label %st16, label %sj16, !dbg !220
st16:
  %so16 = add i32 %tid, 16, !dbg !221
  %sq16 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so16, !dbg !222
  %sx16 = load float, ptr addrspace(3) %sq16, align 4, !dbg !223
  %sy16 = load float, ptr addrspace(3) %smp, align 4, !dbg !224
  %sn16 = fadd float %sy16, %sx16, !dbg !225
  store float %sn16, ptr addrspace(3) %smp, align 4, !dbg !226
  br label %sj16, !dbg !227
sj16:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !228
  %sc8 = icmp ult i32 %tid, 8, !dbg !229
  br i1 %sc8, label %st8, label %sj8, !dbg !230
st8:
  %so8 = add i32 %tid, 8, !dbg !231
  %sq8 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so8, !dbg !232
  %sx8 = load float, ptr addrspace(3) %sq8, align 4, !dbg !233
  %sy8 = load float, ptr addrspace(3) %smp, align 4, !dbg !234
  %sn8 = fadd float %sy8, %sx8, !dbg !235
  store float %sn8, ptr addrspace(3) %smp, align 4, !dbg !236
  br label %sj8, !dbg !237
sj8:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !238
  %sc4 = icmp ult i32 %tid, 4, !dbg !239
  br i1 %sc4, label %st4, label %sj4, !dbg !240
st4:
  %so4 = add i32 %tid, 4, !dbg !241
  %sq4 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so4, !dbg !242
  %sx4 = load float, ptr addrspace(3) %sq4, align 4, !dbg !243
  %sy4 = load float, ptr addrspace(3) %smp, align 4, !dbg !244
  %sn4 = fadd float %sy4, %sx4, !dbg !245
  store float %sn4, ptr addrspace(3) %smp, align 4, !dbg !246
  br label %sj4, !dbg !247
sj4:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !248
  %sc2 = icmp ult i32 %tid, 2, !dbg !249
  br i1 %sc2, label %st2, label %sj2, !dbg !250
st2:
  %so2 = add i32 %tid, 2, !dbg !251
  %sq2 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so2, !dbg !252
  %sx2 = load float, ptr addrspace(3) %sq2, align 4, !dbg !253
  %sy2 = load float, ptr addrspace(3) %smp, align 4, !dbg !254
  %sn2 = fadd float %sy2, %sx2, !dbg !255
  store float %sn2, ptr addrspace(3) %smp, align 4, !dbg !256
  br label %sj2, !dbg !257
sj2:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !258
  %sc1 = icmp ult i32 %tid, 1, !dbg !259
  br i1 %sc1, label %st1, label %sj1, !dbg !260
st1:
  %so1 = add i32 %tid, 1, !dbg !261
  %sq1 = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so1, !dbg !262
  %sx1 = load float, ptr addrspace(3) %sq1, align 4, !dbg !263
  %sy1 = load float, ptr addrspace(3) %smp, align 4, !dbg !264
  %sn1 = fadd float %sy1, %sx1, !dbg !265
  store float %sn1, ptr addrspace(3) %smp, align 4, !dbg !266
  br label %sj1, !dbg !267
sj1:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ], !dbg !268
  %total = load float, ptr addrspace(3) %rmp, align 4, !dbg !269
  br label %Lc, !dbg !270
Lc:
  %cc = phi i32 [ %tid, %sj1 ], [ %ccn, %Lc2 ], !dbg !271
  %cgo = icmp ult i32 %cc, %p1, !dbg !272
  br i1 %cgo, label %Lc1, label %Lcdone, !dbg !273
Lc1:
  %cc64 = zext i32 %cc to i64, !dbg !274
  %ci = add i64 %base, %cc64, !dbg !275
  %cp = getelementptr i32, ptr addrspace(1) %b0, i64 %ci, !dbg !276
  %cb = load i32, ptr addrspace(1) %cp, align 4, !dbg !277
  %ne36 = and i32 %cb, 2139095040, !dbg !278
  %nn37 = icmp eq i32 %ne36, 2139095040, !dbg !279
  %csb = select i1 %nn37, i32 0, i32 %cb, !dbg !280
  %cv = bitcast i32 %csb to float, !dbg !281
  %ct = fsub float %cv, %rowmax, !dbg !282
  %ctb = bitcast float %ct to i32, !dbg !283
  %ne38 = and i32 %ctb, 2139095040, !dbg !284
  %nn39 = icmp eq i32 %ne38, 2139095040, !dbg !285
  %cts = select i1 %nn39, float 0.0, float %ct, !dbg !286
  %lt40 = fcmp olt float %cts, 0xC054000000000000, !dbg !287
  %ep41 = fmul float %cts, 0x3FF7154760000000, !dbg !288
  %es42 = fadd float %ep41, 0x3FE0000000000000, !dbg !289
  %nf43 = call float @llvm.floor.f32(float %es42), !dbg !290
  %ns44 = select i1 %lt40, float 0.0, float %nf43, !dbg !291
  %ni45 = fptosi float %ns44 to i32, !dbg !292
  %m146 = fmul float %ns44, 0x3FE62E4000000000, !dbg !293
  %r147 = fsub float %cts, %m146, !dbg !294
  %m248 = fmul float %ns44, 0x3EB7F7D1C0000000, !dbg !295
  %rr49 = fsub float %r147, %m248, !dbg !296
  %hm50 = fmul float 0x3F2A01A020000000, %rr49, !dbg !297
  %ha51 = fadd float %hm50, 0x3F56C16C20000000, !dbg !298
  %hm52 = fmul float %ha51, %rr49, !dbg !299
  %ha53 = fadd float %hm52, 0x3F81111120000000, !dbg !300
  %hm54 = fmul float %ha53, %rr49, !dbg !301
  %ha55 = fadd float %hm54, 0x3FA5555560000000, !dbg !302
  %hm56 = fmul float %ha55, %rr49, !dbg !303
  %ha57 = fadd float %hm56, 0x3FC5555560000000, !dbg !304
  %hm58 = fmul float %ha57, %rr49, !dbg !305
  %ha59 = fadd float %hm58, 0x3FE0000000000000, !dbg !306
  %hm60 = fmul float %ha59, %rr49, !dbg !307
  %ha61 = fadd float %hm60, 0x3FF0000000000000, !dbg !308
  %hm62 = fmul float %ha61, %rr49, !dbg !309
  %ha63 = fadd float %hm62, 0x3FF0000000000000, !dbg !310
  %eb64 = add i32 %ni45, 127, !dbg !311
  %ex65 = shl i32 %eb64, 23, !dbg !312
  %sc66 = bitcast i32 %ex65 to float, !dbg !313
  %ev67 = fmul float %ha63, %sc66, !dbg !314
  %er68 = select i1 %lt40, float 0.0, float %ev67, !dbg !315
  %cq = fdiv float %er68, %total, !dbg !316
  %co = getelementptr float, ptr addrspace(1) %b1, i64 %ci, !dbg !317
  store float %cq, ptr addrspace(1) %co, align 4, !dbg !318
  br label %Lc2, !dbg !319
Lc2:
  %ccn = add i32 %cc, 256, !dbg !320
  br label %Lc, !dbg !321
Lcdone:
  ret void, !dbg !322
}
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!5, !6}
!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, producer: "Khan native program line correlation v1", isOptimized: true, runtimeVersion: 0, emissionKind: DebugDirectivesOnly)
!1 = !DIFile(filename: "khan-a71813ed078b87d3b3325917497744121e3c470eb22cca1132cbd475630a3bd8.ll", directory: ".")
!2 = distinct !DISubprogram(name: "khan_native_softmax_f32_w256", linkageName: "khan_native_softmax_f32_w256", scope: !1, file: !1, line: 1, type: !3, scopeLine: 1, spFlags: DISPFlagDefinition | DISPFlagOptimized, unit: !0)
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
!18 = !DILocation(line: 20, column: 3, scope: !2)
!19 = !DILocation(line: 21, column: 3, scope: !2)
!20 = !DILocation(line: 22, column: 3, scope: !2)
!21 = !DILocation(line: 23, column: 3, scope: !2)
!22 = !DILocation(line: 25, column: 3, scope: !2)
!23 = !DILocation(line: 26, column: 3, scope: !2)
!24 = !DILocation(line: 27, column: 3, scope: !2)
!25 = !DILocation(line: 28, column: 3, scope: !2)
!26 = !DILocation(line: 29, column: 3, scope: !2)
!27 = !DILocation(line: 30, column: 3, scope: !2)
!28 = !DILocation(line: 31, column: 3, scope: !2)
!29 = !DILocation(line: 32, column: 3, scope: !2)
!30 = !DILocation(line: 34, column: 3, scope: !2)
!31 = !DILocation(line: 35, column: 3, scope: !2)
!32 = !DILocation(line: 37, column: 3, scope: !2)
!33 = !DILocation(line: 38, column: 3, scope: !2)
!34 = !DILocation(line: 39, column: 3, scope: !2)
!35 = !DILocation(line: 40, column: 3, scope: !2)
!36 = !DILocation(line: 41, column: 3, scope: !2)
!37 = !DILocation(line: 43, column: 3, scope: !2)
!38 = !DILocation(line: 44, column: 3, scope: !2)
!39 = !DILocation(line: 46, column: 3, scope: !2)
!40 = !DILocation(line: 47, column: 3, scope: !2)
!41 = !DILocation(line: 48, column: 3, scope: !2)
!42 = !DILocation(line: 49, column: 3, scope: !2)
!43 = !DILocation(line: 51, column: 3, scope: !2)
!44 = !DILocation(line: 52, column: 3, scope: !2)
!45 = !DILocation(line: 53, column: 3, scope: !2)
!46 = !DILocation(line: 54, column: 3, scope: !2)
!47 = !DILocation(line: 55, column: 3, scope: !2)
!48 = !DILocation(line: 56, column: 3, scope: !2)
!49 = !DILocation(line: 57, column: 3, scope: !2)
!50 = !DILocation(line: 58, column: 3, scope: !2)
!51 = !DILocation(line: 60, column: 3, scope: !2)
!52 = !DILocation(line: 61, column: 3, scope: !2)
!53 = !DILocation(line: 62, column: 3, scope: !2)
!54 = !DILocation(line: 64, column: 3, scope: !2)
!55 = !DILocation(line: 65, column: 3, scope: !2)
!56 = !DILocation(line: 66, column: 3, scope: !2)
!57 = !DILocation(line: 67, column: 3, scope: !2)
!58 = !DILocation(line: 68, column: 3, scope: !2)
!59 = !DILocation(line: 69, column: 3, scope: !2)
!60 = !DILocation(line: 70, column: 3, scope: !2)
!61 = !DILocation(line: 71, column: 3, scope: !2)
!62 = !DILocation(line: 73, column: 3, scope: !2)
!63 = !DILocation(line: 74, column: 3, scope: !2)
!64 = !DILocation(line: 75, column: 3, scope: !2)
!65 = !DILocation(line: 77, column: 3, scope: !2)
!66 = !DILocation(line: 78, column: 3, scope: !2)
!67 = !DILocation(line: 79, column: 3, scope: !2)
!68 = !DILocation(line: 80, column: 3, scope: !2)
!69 = !DILocation(line: 81, column: 3, scope: !2)
!70 = !DILocation(line: 82, column: 3, scope: !2)
!71 = !DILocation(line: 83, column: 3, scope: !2)
!72 = !DILocation(line: 84, column: 3, scope: !2)
!73 = !DILocation(line: 86, column: 3, scope: !2)
!74 = !DILocation(line: 87, column: 3, scope: !2)
!75 = !DILocation(line: 88, column: 3, scope: !2)
!76 = !DILocation(line: 90, column: 3, scope: !2)
!77 = !DILocation(line: 91, column: 3, scope: !2)
!78 = !DILocation(line: 92, column: 3, scope: !2)
!79 = !DILocation(line: 93, column: 3, scope: !2)
!80 = !DILocation(line: 94, column: 3, scope: !2)
!81 = !DILocation(line: 95, column: 3, scope: !2)
!82 = !DILocation(line: 96, column: 3, scope: !2)
!83 = !DILocation(line: 97, column: 3, scope: !2)
!84 = !DILocation(line: 99, column: 3, scope: !2)
!85 = !DILocation(line: 100, column: 3, scope: !2)
!86 = !DILocation(line: 101, column: 3, scope: !2)
!87 = !DILocation(line: 103, column: 3, scope: !2)
!88 = !DILocation(line: 104, column: 3, scope: !2)
!89 = !DILocation(line: 105, column: 3, scope: !2)
!90 = !DILocation(line: 106, column: 3, scope: !2)
!91 = !DILocation(line: 107, column: 3, scope: !2)
!92 = !DILocation(line: 108, column: 3, scope: !2)
!93 = !DILocation(line: 109, column: 3, scope: !2)
!94 = !DILocation(line: 110, column: 3, scope: !2)
!95 = !DILocation(line: 112, column: 3, scope: !2)
!96 = !DILocation(line: 113, column: 3, scope: !2)
!97 = !DILocation(line: 114, column: 3, scope: !2)
!98 = !DILocation(line: 116, column: 3, scope: !2)
!99 = !DILocation(line: 117, column: 3, scope: !2)
!100 = !DILocation(line: 118, column: 3, scope: !2)
!101 = !DILocation(line: 119, column: 3, scope: !2)
!102 = !DILocation(line: 120, column: 3, scope: !2)
!103 = !DILocation(line: 121, column: 3, scope: !2)
!104 = !DILocation(line: 122, column: 3, scope: !2)
!105 = !DILocation(line: 123, column: 3, scope: !2)
!106 = !DILocation(line: 125, column: 3, scope: !2)
!107 = !DILocation(line: 126, column: 3, scope: !2)
!108 = !DILocation(line: 127, column: 3, scope: !2)
!109 = !DILocation(line: 129, column: 3, scope: !2)
!110 = !DILocation(line: 130, column: 3, scope: !2)
!111 = !DILocation(line: 131, column: 3, scope: !2)
!112 = !DILocation(line: 132, column: 3, scope: !2)
!113 = !DILocation(line: 133, column: 3, scope: !2)
!114 = !DILocation(line: 134, column: 3, scope: !2)
!115 = !DILocation(line: 135, column: 3, scope: !2)
!116 = !DILocation(line: 136, column: 3, scope: !2)
!117 = !DILocation(line: 138, column: 3, scope: !2)
!118 = !DILocation(line: 139, column: 3, scope: !2)
!119 = !DILocation(line: 140, column: 3, scope: !2)
!120 = !DILocation(line: 142, column: 3, scope: !2)
!121 = !DILocation(line: 143, column: 3, scope: !2)
!122 = !DILocation(line: 144, column: 3, scope: !2)
!123 = !DILocation(line: 145, column: 3, scope: !2)
!124 = !DILocation(line: 146, column: 3, scope: !2)
!125 = !DILocation(line: 147, column: 3, scope: !2)
!126 = !DILocation(line: 148, column: 3, scope: !2)
!127 = !DILocation(line: 149, column: 3, scope: !2)
!128 = !DILocation(line: 151, column: 3, scope: !2)
!129 = !DILocation(line: 152, column: 3, scope: !2)
!130 = !DILocation(line: 153, column: 3, scope: !2)
!131 = !DILocation(line: 154, column: 3, scope: !2)
!132 = !DILocation(line: 155, column: 3, scope: !2)
!133 = !DILocation(line: 157, column: 3, scope: !2)
!134 = !DILocation(line: 158, column: 3, scope: !2)
!135 = !DILocation(line: 159, column: 3, scope: !2)
!136 = !DILocation(line: 160, column: 3, scope: !2)
!137 = !DILocation(line: 162, column: 3, scope: !2)
!138 = !DILocation(line: 163, column: 3, scope: !2)
!139 = !DILocation(line: 164, column: 3, scope: !2)
!140 = !DILocation(line: 165, column: 3, scope: !2)
!141 = !DILocation(line: 166, column: 3, scope: !2)
!142 = !DILocation(line: 167, column: 3, scope: !2)
!143 = !DILocation(line: 168, column: 3, scope: !2)
!144 = !DILocation(line: 169, column: 3, scope: !2)
!145 = !DILocation(line: 170, column: 3, scope: !2)
!146 = !DILocation(line: 171, column: 3, scope: !2)
!147 = !DILocation(line: 172, column: 3, scope: !2)
!148 = !DILocation(line: 173, column: 3, scope: !2)
!149 = !DILocation(line: 174, column: 3, scope: !2)
!150 = !DILocation(line: 175, column: 3, scope: !2)
!151 = !DILocation(line: 177, column: 3, scope: !2)
!152 = !DILocation(line: 178, column: 3, scope: !2)
!153 = !DILocation(line: 180, column: 3, scope: !2)
!154 = !DILocation(line: 181, column: 3, scope: !2)
!155 = !DILocation(line: 182, column: 3, scope: !2)
!156 = !DILocation(line: 183, column: 3, scope: !2)
!157 = !DILocation(line: 184, column: 3, scope: !2)
!158 = !DILocation(line: 185, column: 3, scope: !2)
!159 = !DILocation(line: 186, column: 3, scope: !2)
!160 = !DILocation(line: 187, column: 3, scope: !2)
!161 = !DILocation(line: 188, column: 3, scope: !2)
!162 = !DILocation(line: 189, column: 3, scope: !2)
!163 = !DILocation(line: 190, column: 3, scope: !2)
!164 = !DILocation(line: 191, column: 3, scope: !2)
!165 = !DILocation(line: 192, column: 3, scope: !2)
!166 = !DILocation(line: 193, column: 3, scope: !2)
!167 = !DILocation(line: 194, column: 3, scope: !2)
!168 = !DILocation(line: 195, column: 3, scope: !2)
!169 = !DILocation(line: 196, column: 3, scope: !2)
!170 = !DILocation(line: 197, column: 3, scope: !2)
!171 = !DILocation(line: 198, column: 3, scope: !2)
!172 = !DILocation(line: 199, column: 3, scope: !2)
!173 = !DILocation(line: 200, column: 3, scope: !2)
!174 = !DILocation(line: 201, column: 3, scope: !2)
!175 = !DILocation(line: 202, column: 3, scope: !2)
!176 = !DILocation(line: 203, column: 3, scope: !2)
!177 = !DILocation(line: 204, column: 3, scope: !2)
!178 = !DILocation(line: 205, column: 3, scope: !2)
!179 = !DILocation(line: 206, column: 3, scope: !2)
!180 = !DILocation(line: 207, column: 3, scope: !2)
!181 = !DILocation(line: 208, column: 3, scope: !2)
!182 = !DILocation(line: 209, column: 3, scope: !2)
!183 = !DILocation(line: 210, column: 3, scope: !2)
!184 = !DILocation(line: 211, column: 3, scope: !2)
!185 = !DILocation(line: 213, column: 3, scope: !2)
!186 = !DILocation(line: 214, column: 3, scope: !2)
!187 = !DILocation(line: 216, column: 3, scope: !2)
!188 = !DILocation(line: 217, column: 3, scope: !2)
!189 = !DILocation(line: 218, column: 3, scope: !2)
!190 = !DILocation(line: 219, column: 3, scope: !2)
!191 = !DILocation(line: 221, column: 3, scope: !2)
!192 = !DILocation(line: 222, column: 3, scope: !2)
!193 = !DILocation(line: 223, column: 3, scope: !2)
!194 = !DILocation(line: 224, column: 3, scope: !2)
!195 = !DILocation(line: 225, column: 3, scope: !2)
!196 = !DILocation(line: 226, column: 3, scope: !2)
!197 = !DILocation(line: 227, column: 3, scope: !2)
!198 = !DILocation(line: 229, column: 3, scope: !2)
!199 = !DILocation(line: 230, column: 3, scope: !2)
!200 = !DILocation(line: 231, column: 3, scope: !2)
!201 = !DILocation(line: 233, column: 3, scope: !2)
!202 = !DILocation(line: 234, column: 3, scope: !2)
!203 = !DILocation(line: 235, column: 3, scope: !2)
!204 = !DILocation(line: 236, column: 3, scope: !2)
!205 = !DILocation(line: 237, column: 3, scope: !2)
!206 = !DILocation(line: 238, column: 3, scope: !2)
!207 = !DILocation(line: 239, column: 3, scope: !2)
!208 = !DILocation(line: 241, column: 3, scope: !2)
!209 = !DILocation(line: 242, column: 3, scope: !2)
!210 = !DILocation(line: 243, column: 3, scope: !2)
!211 = !DILocation(line: 245, column: 3, scope: !2)
!212 = !DILocation(line: 246, column: 3, scope: !2)
!213 = !DILocation(line: 247, column: 3, scope: !2)
!214 = !DILocation(line: 248, column: 3, scope: !2)
!215 = !DILocation(line: 249, column: 3, scope: !2)
!216 = !DILocation(line: 250, column: 3, scope: !2)
!217 = !DILocation(line: 251, column: 3, scope: !2)
!218 = !DILocation(line: 253, column: 3, scope: !2)
!219 = !DILocation(line: 254, column: 3, scope: !2)
!220 = !DILocation(line: 255, column: 3, scope: !2)
!221 = !DILocation(line: 257, column: 3, scope: !2)
!222 = !DILocation(line: 258, column: 3, scope: !2)
!223 = !DILocation(line: 259, column: 3, scope: !2)
!224 = !DILocation(line: 260, column: 3, scope: !2)
!225 = !DILocation(line: 261, column: 3, scope: !2)
!226 = !DILocation(line: 262, column: 3, scope: !2)
!227 = !DILocation(line: 263, column: 3, scope: !2)
!228 = !DILocation(line: 265, column: 3, scope: !2)
!229 = !DILocation(line: 266, column: 3, scope: !2)
!230 = !DILocation(line: 267, column: 3, scope: !2)
!231 = !DILocation(line: 269, column: 3, scope: !2)
!232 = !DILocation(line: 270, column: 3, scope: !2)
!233 = !DILocation(line: 271, column: 3, scope: !2)
!234 = !DILocation(line: 272, column: 3, scope: !2)
!235 = !DILocation(line: 273, column: 3, scope: !2)
!236 = !DILocation(line: 274, column: 3, scope: !2)
!237 = !DILocation(line: 275, column: 3, scope: !2)
!238 = !DILocation(line: 277, column: 3, scope: !2)
!239 = !DILocation(line: 278, column: 3, scope: !2)
!240 = !DILocation(line: 279, column: 3, scope: !2)
!241 = !DILocation(line: 281, column: 3, scope: !2)
!242 = !DILocation(line: 282, column: 3, scope: !2)
!243 = !DILocation(line: 283, column: 3, scope: !2)
!244 = !DILocation(line: 284, column: 3, scope: !2)
!245 = !DILocation(line: 285, column: 3, scope: !2)
!246 = !DILocation(line: 286, column: 3, scope: !2)
!247 = !DILocation(line: 287, column: 3, scope: !2)
!248 = !DILocation(line: 289, column: 3, scope: !2)
!249 = !DILocation(line: 290, column: 3, scope: !2)
!250 = !DILocation(line: 291, column: 3, scope: !2)
!251 = !DILocation(line: 293, column: 3, scope: !2)
!252 = !DILocation(line: 294, column: 3, scope: !2)
!253 = !DILocation(line: 295, column: 3, scope: !2)
!254 = !DILocation(line: 296, column: 3, scope: !2)
!255 = !DILocation(line: 297, column: 3, scope: !2)
!256 = !DILocation(line: 298, column: 3, scope: !2)
!257 = !DILocation(line: 299, column: 3, scope: !2)
!258 = !DILocation(line: 301, column: 3, scope: !2)
!259 = !DILocation(line: 302, column: 3, scope: !2)
!260 = !DILocation(line: 303, column: 3, scope: !2)
!261 = !DILocation(line: 305, column: 3, scope: !2)
!262 = !DILocation(line: 306, column: 3, scope: !2)
!263 = !DILocation(line: 307, column: 3, scope: !2)
!264 = !DILocation(line: 308, column: 3, scope: !2)
!265 = !DILocation(line: 309, column: 3, scope: !2)
!266 = !DILocation(line: 310, column: 3, scope: !2)
!267 = !DILocation(line: 311, column: 3, scope: !2)
!268 = !DILocation(line: 313, column: 3, scope: !2)
!269 = !DILocation(line: 314, column: 3, scope: !2)
!270 = !DILocation(line: 315, column: 3, scope: !2)
!271 = !DILocation(line: 317, column: 3, scope: !2)
!272 = !DILocation(line: 318, column: 3, scope: !2)
!273 = !DILocation(line: 319, column: 3, scope: !2)
!274 = !DILocation(line: 321, column: 3, scope: !2)
!275 = !DILocation(line: 322, column: 3, scope: !2)
!276 = !DILocation(line: 323, column: 3, scope: !2)
!277 = !DILocation(line: 324, column: 3, scope: !2)
!278 = !DILocation(line: 325, column: 3, scope: !2)
!279 = !DILocation(line: 326, column: 3, scope: !2)
!280 = !DILocation(line: 327, column: 3, scope: !2)
!281 = !DILocation(line: 328, column: 3, scope: !2)
!282 = !DILocation(line: 329, column: 3, scope: !2)
!283 = !DILocation(line: 330, column: 3, scope: !2)
!284 = !DILocation(line: 331, column: 3, scope: !2)
!285 = !DILocation(line: 332, column: 3, scope: !2)
!286 = !DILocation(line: 333, column: 3, scope: !2)
!287 = !DILocation(line: 334, column: 3, scope: !2)
!288 = !DILocation(line: 335, column: 3, scope: !2)
!289 = !DILocation(line: 336, column: 3, scope: !2)
!290 = !DILocation(line: 337, column: 3, scope: !2)
!291 = !DILocation(line: 338, column: 3, scope: !2)
!292 = !DILocation(line: 339, column: 3, scope: !2)
!293 = !DILocation(line: 340, column: 3, scope: !2)
!294 = !DILocation(line: 341, column: 3, scope: !2)
!295 = !DILocation(line: 342, column: 3, scope: !2)
!296 = !DILocation(line: 343, column: 3, scope: !2)
!297 = !DILocation(line: 344, column: 3, scope: !2)
!298 = !DILocation(line: 345, column: 3, scope: !2)
!299 = !DILocation(line: 346, column: 3, scope: !2)
!300 = !DILocation(line: 347, column: 3, scope: !2)
!301 = !DILocation(line: 348, column: 3, scope: !2)
!302 = !DILocation(line: 349, column: 3, scope: !2)
!303 = !DILocation(line: 350, column: 3, scope: !2)
!304 = !DILocation(line: 351, column: 3, scope: !2)
!305 = !DILocation(line: 352, column: 3, scope: !2)
!306 = !DILocation(line: 353, column: 3, scope: !2)
!307 = !DILocation(line: 354, column: 3, scope: !2)
!308 = !DILocation(line: 355, column: 3, scope: !2)
!309 = !DILocation(line: 356, column: 3, scope: !2)
!310 = !DILocation(line: 357, column: 3, scope: !2)
!311 = !DILocation(line: 358, column: 3, scope: !2)
!312 = !DILocation(line: 359, column: 3, scope: !2)
!313 = !DILocation(line: 360, column: 3, scope: !2)
!314 = !DILocation(line: 361, column: 3, scope: !2)
!315 = !DILocation(line: 362, column: 3, scope: !2)
!316 = !DILocation(line: 363, column: 3, scope: !2)
!317 = !DILocation(line: 364, column: 3, scope: !2)
!318 = !DILocation(line: 365, column: 3, scope: !2)
!319 = !DILocation(line: 366, column: 3, scope: !2)
!320 = !DILocation(line: 368, column: 3, scope: !2)
!321 = !DILocation(line: 369, column: 3, scope: !2)
!322 = !DILocation(line: 371, column: 3, scope: !2)
