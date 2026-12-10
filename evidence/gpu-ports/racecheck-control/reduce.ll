; Khan experimental collective-nvptx-0, no device qualification.
target triple = "nvptx64-nvidia-cuda"
declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()
declare token @llvm.experimental.convergence.entry()
declare void @llvm.nvvm.barrier.cta.sync.aligned.all(i32)
@values = internal addrspace(3) global [64 x i32] undef, align 4
define ptx_kernel void @khan_native_reduce_u32_w64(ptr addrspace(1) %b0, i64 %len0, ptr addrspace(1) %b1, i64 %len1, i32 %length, ptr addrspace(1) %fault) convergent "nvvm.reqntid"="64,1,1" {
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
  %left1 = mul i32 %tid, 2
  %active1 = icmp ult i32 %left1, 64
  br i1 %active1, label %combine1, label %joined1
combine1:
  %lp1 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %left1
  %rightindex1 = add i32 %left1, 1
  %rp1 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %rightindex1
  %lv1 = load i32, ptr addrspace(3) %lp1, align 4
  %rv1 = load i32, ptr addrspace(3) %rp1, align 4
  %sum1 = add i32 %lv1, %rv1
  store i32 %sum1, ptr addrspace(3) %lp1, align 4
  br label %joined1
joined1:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %left2 = mul i32 %tid, 4
  %active2 = icmp ult i32 %left2, 64
  br i1 %active2, label %combine2, label %joined2
combine2:
  %lp2 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %left2
  %rightindex2 = add i32 %left2, 2
  %rp2 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %rightindex2
  %lv2 = load i32, ptr addrspace(3) %lp2, align 4
  %rv2 = load i32, ptr addrspace(3) %rp2, align 4
  %sum2 = add i32 %lv2, %rv2
  store i32 %sum2, ptr addrspace(3) %lp2, align 4
  br label %joined2
joined2:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %left4 = mul i32 %tid, 8
  %active4 = icmp ult i32 %left4, 64
  br i1 %active4, label %combine4, label %joined4
combine4:
  %lp4 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %left4
  %rightindex4 = add i32 %left4, 4
  %rp4 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %rightindex4
  %lv4 = load i32, ptr addrspace(3) %lp4, align 4
  %rv4 = load i32, ptr addrspace(3) %rp4, align 4
  %sum4 = add i32 %lv4, %rv4
  store i32 %sum4, ptr addrspace(3) %lp4, align 4
  br label %joined4
joined4:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %left8 = mul i32 %tid, 16
  %active8 = icmp ult i32 %left8, 64
  br i1 %active8, label %combine8, label %joined8
combine8:
  %lp8 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %left8
  %rightindex8 = add i32 %left8, 8
  %rp8 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %rightindex8
  %lv8 = load i32, ptr addrspace(3) %lp8, align 4
  %rv8 = load i32, ptr addrspace(3) %rp8, align 4
  %sum8 = add i32 %lv8, %rv8
  store i32 %sum8, ptr addrspace(3) %lp8, align 4
  br label %joined8
joined8:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %left16 = mul i32 %tid, 32
  %active16 = icmp ult i32 %left16, 64
  br i1 %active16, label %combine16, label %joined16
combine16:
  %lp16 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %left16
  %rightindex16 = add i32 %left16, 16
  %rp16 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %rightindex16
  %lv16 = load i32, ptr addrspace(3) %lp16, align 4
  %rv16 = load i32, ptr addrspace(3) %rp16, align 4
  %sum16 = add i32 %lv16, %rv16
  store i32 %sum16, ptr addrspace(3) %lp16, align 4
  br label %joined16
joined16:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %left32 = mul i32 %tid, 64
  %active32 = icmp ult i32 %left32, 64
  br i1 %active32, label %combine32, label %joined32
combine32:
  %lp32 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %left32
  %rightindex32 = add i32 %left32, 32
  %rp32 = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 %rightindex32
  %lv32 = load i32, ptr addrspace(3) %lp32, align 4
  %rv32 = load i32, ptr addrspace(3) %rp32, align 4
  %sum32 = add i32 %lv32, %rv32
  store i32 %sum32, ptr addrspace(3) %lp32, align 4
  br label %joined32
joined32:
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %first = icmp eq i32 %tid, 0
  br i1 %first, label %publish, label %exit
publish:
  %oshort = icmp uge i64 %block64, %len1
  br i1 %oshort, label %ofault, label %store
ofault:
  %ofaultold = atomicrmw umin ptr addrspace(1) %fault, i32 %block monotonic, align 4
  br label %exit
store:
  %rootslot = getelementptr [64 x i32], ptr addrspace(3) @values, i32 0, i32 0
  %root = load i32, ptr addrspace(3) %rootslot, align 4
  %outslot = getelementptr i32, ptr addrspace(1) %b1, i64 %block64
  store i32 %root, ptr addrspace(1) %outslot, align 4
  br label %exit
exit:
  ret void
}
