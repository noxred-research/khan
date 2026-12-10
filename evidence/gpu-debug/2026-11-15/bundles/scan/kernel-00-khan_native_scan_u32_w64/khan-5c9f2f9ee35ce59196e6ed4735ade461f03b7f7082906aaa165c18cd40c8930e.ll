; Khan experimental collective-nvptx-0, no device qualification.
target triple = "nvptx64-nvidia-cuda"
declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()
declare token @llvm.experimental.convergence.entry()
declare void @llvm.nvvm.barrier.cta.sync.aligned.all(i32)
@values = internal addrspace(3) global [64 x i32] undef, align 4
define ptx_kernel void @khan_native_scan_u32_w64(ptr addrspace(1) %b0, i64 %len0, ptr addrspace(1) %b1, i64 %len1, ptr addrspace(1) %b2, i64 %len2, i32 %length, ptr addrspace(1) %fault) convergent "nvvm.reqntid"="64,1,1" {
entry:
  %conv = call token @llvm.experimental.convergence.entry()
  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()
  %block = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
  %tid64 = zext i32 %tid to i64
  %block64 = zext i32 %block to i64
  %base = mul i64 %block64, 64
  %lane = add i64 %base, %tid64
  %lane32 = trunc i64 %lane to i32
  %length64 = zext i32 %length to i64
  %inside = icmp ult i64 %lane, %length64
  br i1 %inside, label %check, label %loaded
check:
  %short = icmp uge i64 %lane, %len0
  br i1 %short, label %faulted, label %load
faulted:
  %faultedold = atomicrmw umin ptr addrspace(1) %fault, i32 %lane32 monotonic, align 4
  br label %loaded
load:
  %inslot = getelementptr i32, ptr addrspace(1) %b0, i64 %lane
  %loadedvalue = load i32, ptr addrspace(1) %inslot, align 4
  br label %loaded
loaded:
  %value = phi i32 [ 0, %entry ], [ 0, %faulted ], [ %loadedvalue, %load ]
  %mine = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %tid
  store i32 %value, ptr addrspace(3) %mine, align 4
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %ut1 = add i32 %tid, 1
  %um1 = mul i32 %ut1, 2
  %uright1 = sub i32 %um1, 1
  %uactive1 = icmp ult i32 %uright1, 64
  br i1 %uactive1, label %up1, label %joined1
up1:
  %leftindex1 = sub i32 %uright1, 1
  %lp1 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %leftindex1
  %rp1 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %uright1
  %lv1 = load i32, ptr addrspace(3) %lp1, align 4
  %rv1 = load i32, ptr addrspace(3) %rp1, align 4
  %sum1 = add i32 %lv1, %rv1
  store i32 %sum1, ptr addrspace(3) %rp1, align 4
  br label %joined1
joined1:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %ut2 = add i32 %tid, 1
  %um2 = mul i32 %ut2, 4
  %uright2 = sub i32 %um2, 1
  %uactive2 = icmp ult i32 %uright2, 64
  br i1 %uactive2, label %up2, label %joined2
up2:
  %leftindex2 = sub i32 %uright2, 2
  %lp2 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %leftindex2
  %rp2 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %uright2
  %lv2 = load i32, ptr addrspace(3) %lp2, align 4
  %rv2 = load i32, ptr addrspace(3) %rp2, align 4
  %sum2 = add i32 %lv2, %rv2
  store i32 %sum2, ptr addrspace(3) %rp2, align 4
  br label %joined2
joined2:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %ut4 = add i32 %tid, 1
  %um4 = mul i32 %ut4, 8
  %uright4 = sub i32 %um4, 1
  %uactive4 = icmp ult i32 %uright4, 64
  br i1 %uactive4, label %up4, label %joined4
up4:
  %leftindex4 = sub i32 %uright4, 4
  %lp4 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %leftindex4
  %rp4 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %uright4
  %lv4 = load i32, ptr addrspace(3) %lp4, align 4
  %rv4 = load i32, ptr addrspace(3) %rp4, align 4
  %sum4 = add i32 %lv4, %rv4
  store i32 %sum4, ptr addrspace(3) %rp4, align 4
  br label %joined4
joined4:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %ut8 = add i32 %tid, 1
  %um8 = mul i32 %ut8, 16
  %uright8 = sub i32 %um8, 1
  %uactive8 = icmp ult i32 %uright8, 64
  br i1 %uactive8, label %up8, label %joined8
up8:
  %leftindex8 = sub i32 %uright8, 8
  %lp8 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %leftindex8
  %rp8 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %uright8
  %lv8 = load i32, ptr addrspace(3) %lp8, align 4
  %rv8 = load i32, ptr addrspace(3) %rp8, align 4
  %sum8 = add i32 %lv8, %rv8
  store i32 %sum8, ptr addrspace(3) %rp8, align 4
  br label %joined8
joined8:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %ut16 = add i32 %tid, 1
  %um16 = mul i32 %ut16, 32
  %uright16 = sub i32 %um16, 1
  %uactive16 = icmp ult i32 %uright16, 64
  br i1 %uactive16, label %up16, label %joined16
up16:
  %leftindex16 = sub i32 %uright16, 16
  %lp16 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %leftindex16
  %rp16 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %uright16
  %lv16 = load i32, ptr addrspace(3) %lp16, align 4
  %rv16 = load i32, ptr addrspace(3) %rp16, align 4
  %sum16 = add i32 %lv16, %rv16
  store i32 %sum16, ptr addrspace(3) %rp16, align 4
  br label %joined16
joined16:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %ut32 = add i32 %tid, 1
  %um32 = mul i32 %ut32, 64
  %uright32 = sub i32 %um32, 1
  %uactive32 = icmp ult i32 %uright32, 64
  br i1 %uactive32, label %up32, label %joined32
up32:
  %leftindex32 = sub i32 %uright32, 32
  %lp32 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %leftindex32
  %rp32 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %uright32
  %lv32 = load i32, ptr addrspace(3) %lp32, align 4
  %rv32 = load i32, ptr addrspace(3) %rp32, align 4
  %sum32 = add i32 %lv32, %rv32
  store i32 %sum32, ptr addrspace(3) %rp32, align 4
  br label %joined32
joined32:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %first = icmp eq i32 %tid, 0
  br i1 %first, label %root, label %rooted
root:
  %lastslot = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 63
  %total = load i32, ptr addrspace(3) %lastslot, align 4
  %tshort = icmp uge i64 %block64, %len2
  br i1 %tshort, label %totalfault, label %totalstore
totalfault:
  %totalfaultold = atomicrmw umin ptr addrspace(1) %fault, i32 %block monotonic, align 4
  br label %zero
totalstore:
  %totalslot = getelementptr i32, ptr addrspace(1) %b2, i64 %block64
  store i32 %total, ptr addrspace(1) %totalslot, align 4
  br label %zero
zero:
  store i32 0, ptr addrspace(3) %lastslot, align 4
  br label %rooted
rooted:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %dt32 = add i32 %tid, 1
  %dm32 = mul i32 %dt32, 64
  %dright32 = sub i32 %dm32, 1
  %dactive32 = icmp ult i32 %dright32, 64
  br i1 %dactive32, label %down32, label %downjoined32
down32:
  %dl32 = sub i32 %dright32, 32
  %dlp32 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %dl32
  %drp32 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %dright32
  %lefttotal32 = load i32, ptr addrspace(3) %dlp32, align 4
  %parent32 = load i32, ptr addrspace(3) %drp32, align 4
  store i32 %parent32, ptr addrspace(3) %dlp32, align 4
  %child32 = add i32 %parent32, %lefttotal32
  store i32 %child32, ptr addrspace(3) %drp32, align 4
  br label %downjoined32
downjoined32:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %dt16 = add i32 %tid, 1
  %dm16 = mul i32 %dt16, 32
  %dright16 = sub i32 %dm16, 1
  %dactive16 = icmp ult i32 %dright16, 64
  br i1 %dactive16, label %down16, label %downjoined16
down16:
  %dl16 = sub i32 %dright16, 16
  %dlp16 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %dl16
  %drp16 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %dright16
  %lefttotal16 = load i32, ptr addrspace(3) %dlp16, align 4
  %parent16 = load i32, ptr addrspace(3) %drp16, align 4
  store i32 %parent16, ptr addrspace(3) %dlp16, align 4
  %child16 = add i32 %parent16, %lefttotal16
  store i32 %child16, ptr addrspace(3) %drp16, align 4
  br label %downjoined16
downjoined16:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %dt8 = add i32 %tid, 1
  %dm8 = mul i32 %dt8, 16
  %dright8 = sub i32 %dm8, 1
  %dactive8 = icmp ult i32 %dright8, 64
  br i1 %dactive8, label %down8, label %downjoined8
down8:
  %dl8 = sub i32 %dright8, 8
  %dlp8 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %dl8
  %drp8 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %dright8
  %lefttotal8 = load i32, ptr addrspace(3) %dlp8, align 4
  %parent8 = load i32, ptr addrspace(3) %drp8, align 4
  store i32 %parent8, ptr addrspace(3) %dlp8, align 4
  %child8 = add i32 %parent8, %lefttotal8
  store i32 %child8, ptr addrspace(3) %drp8, align 4
  br label %downjoined8
downjoined8:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %dt4 = add i32 %tid, 1
  %dm4 = mul i32 %dt4, 8
  %dright4 = sub i32 %dm4, 1
  %dactive4 = icmp ult i32 %dright4, 64
  br i1 %dactive4, label %down4, label %downjoined4
down4:
  %dl4 = sub i32 %dright4, 4
  %dlp4 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %dl4
  %drp4 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %dright4
  %lefttotal4 = load i32, ptr addrspace(3) %dlp4, align 4
  %parent4 = load i32, ptr addrspace(3) %drp4, align 4
  store i32 %parent4, ptr addrspace(3) %dlp4, align 4
  %child4 = add i32 %parent4, %lefttotal4
  store i32 %child4, ptr addrspace(3) %drp4, align 4
  br label %downjoined4
downjoined4:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %dt2 = add i32 %tid, 1
  %dm2 = mul i32 %dt2, 4
  %dright2 = sub i32 %dm2, 1
  %dactive2 = icmp ult i32 %dright2, 64
  br i1 %dactive2, label %down2, label %downjoined2
down2:
  %dl2 = sub i32 %dright2, 2
  %dlp2 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %dl2
  %drp2 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %dright2
  %lefttotal2 = load i32, ptr addrspace(3) %dlp2, align 4
  %parent2 = load i32, ptr addrspace(3) %drp2, align 4
  store i32 %parent2, ptr addrspace(3) %dlp2, align 4
  %child2 = add i32 %parent2, %lefttotal2
  store i32 %child2, ptr addrspace(3) %drp2, align 4
  br label %downjoined2
downjoined2:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %dt1 = add i32 %tid, 1
  %dm1 = mul i32 %dt1, 2
  %dright1 = sub i32 %dm1, 1
  %dactive1 = icmp ult i32 %dright1, 64
  br i1 %dactive1, label %down1, label %downjoined1
down1:
  %dl1 = sub i32 %dright1, 1
  %dlp1 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %dl1
  %drp1 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %dright1
  %lefttotal1 = load i32, ptr addrspace(3) %dlp1, align 4
  %parent1 = load i32, ptr addrspace(3) %drp1, align 4
  store i32 %parent1, ptr addrspace(3) %dlp1, align 4
  %child1 = add i32 %parent1, %lefttotal1
  store i32 %child1, ptr addrspace(3) %drp1, align 4
  br label %downjoined1
downjoined1:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %emitlane = icmp ult i64 %lane, %length64
  br i1 %emitlane, label %emit, label %exit
emit:
  %oshort = icmp uge i64 %lane, %len1
  br i1 %oshort, label %ofault, label %ostore
ofault:
  %ofaultold = atomicrmw umin ptr addrspace(1) %fault, i32 %lane32 monotonic, align 4
  br label %exit
ostore:
  %resultslot = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %tid
  %result = load i32, ptr addrspace(3) %resultslot, align 4
  %outslot = getelementptr i32, ptr addrspace(1) %b1, i64 %lane
  store i32 %result, ptr addrspace(1) %outslot, align 4
  br label %exit
exit:
  ret void
}
