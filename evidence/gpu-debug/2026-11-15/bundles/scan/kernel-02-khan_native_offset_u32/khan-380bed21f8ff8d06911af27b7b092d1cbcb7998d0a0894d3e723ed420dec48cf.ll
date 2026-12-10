; Khan experimental collective-nvptx-0, no device qualification.
target triple = "nvptx64-nvidia-cuda"
declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()
define ptx_kernel void @khan_native_offset_u32(ptr addrspace(1) %b0, i64 %len0, ptr addrspace(1) %b1, i64 %len1, i32 %length, ptr addrspace(1) %fault) "nvvm.reqntid"="64,1,1" {
entry:
  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()
  %block = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
  %tid64 = zext i32 %tid to i64
  %block64 = zext i32 %block to i64
  %base = mul i64 %block64, 64
  %lane = add i64 %base, %tid64
  %lane32 = trunc i64 %lane to i32
  %length64 = zext i32 %length to i64
  %outside = icmp uge i64 %lane, %length64
  br i1 %outside, label %exit, label %bounds
bounds:
  %offshort = icmp uge i64 %block64, %len0
  %outshort = icmp uge i64 %lane, %len1
  %anyshort = or i1 %offshort, %outshort
  br i1 %anyshort, label %faulted, label %body
faulted:
  %faultold = atomicrmw umin ptr addrspace(1) %fault, i32 %lane32 monotonic, align 4
  br label %exit
body:
  %outslot = getelementptr i32, ptr addrspace(1) %b1, i64 %lane
  %current = load i32, ptr addrspace(1) %outslot, align 4
  %offsetslot = getelementptr i32, ptr addrspace(1) %b0, i64 %block64
  %offset = load i32, ptr addrspace(1) %offsetslot, align 4
  %sum = add i32 %offset, %current
  store i32 %sum, ptr addrspace(1) %outslot, align 4
  br label %exit
exit:
  ret void
}
