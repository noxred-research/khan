; Khan experimental collective-nvptx-0, no device qualification.
target triple = "nvptx64-nvidia-cuda"
declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()
define ptx_kernel void @khan_native_fill_u32(ptr addrspace(1) %b0, i64 %len0, i32 %length, ptr addrspace(1) %fault) "nvvm.reqntid"="64,1,1" {
entry:
  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()
  %block = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
  %tid64 = zext i32 %tid to i64
  %block64 = zext i32 %block to i64
  %base = mul i64 %block64, 64
  %lane = add i64 %base, %tid64
  %length64 = zext i32 %length to i64
  %outside = icmp uge i64 %lane, %length64
  br i1 %outside, label %exit, label %bounds
bounds:
  %short = icmp uge i64 %lane, %len0
  br i1 %short, label %faulted, label %body
faulted:
  %faultlane = trunc i64 %lane to i32
  %oldfault = atomicrmw umin ptr addrspace(1) %fault, i32 %faultlane monotonic, align 4
  br label %exit
body:
  %slot = getelementptr i32, ptr addrspace(1) %b0, i64 %lane
  store i32 0, ptr addrspace(1) %slot, align 4
  br label %exit
exit:
  ret void
}
