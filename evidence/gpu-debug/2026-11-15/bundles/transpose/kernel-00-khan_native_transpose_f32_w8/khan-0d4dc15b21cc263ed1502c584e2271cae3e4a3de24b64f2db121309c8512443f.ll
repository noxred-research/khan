; Khan experimental collective-nvptx-0, no device qualification.
target triple = "nvptx64-nvidia-cuda"
declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()
declare token @llvm.experimental.convergence.entry()
declare void @llvm.nvvm.barrier.cta.sync.aligned.all(i32)
@tile_bits = internal addrspace(3) global [72 x i32] undef, align 4
@tile_valid = internal addrspace(3) global [64 x i32] undef, align 4
define ptx_kernel void @khan_native_transpose_f32_w8(ptr addrspace(1) %b0, i64 %len0, ptr addrspace(1) %b1, i64 %len1, i32 %p0, i32 %p1, i32 %length, ptr addrspace(1) %fault) convergent "nvvm.reqntid"="64,1,1" {
entry:
  %conv = call token @llvm.experimental.convergence.entry()
  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()
  %gx = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
  %gy = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()
  %lx = and i32 %tid, 7
  %ly = lshr i32 %tid, 3
  %gx8 = mul i32 %gx, 8
  %gy8 = mul i32 %gy, 8
  %sx = add i32 %gx8, %lx
  %sy = add i32 %gy8, %ly
  %yin = icmp ult i32 %sy, %p0
  %xin = icmp ult i32 %sx, %p1
  %inside = and i1 %yin, %xin
  br i1 %inside, label %check, label %loaded
check:
  %sx64 = zext i32 %sx to i64
  %sy64 = zext i32 %sy to i64
  %cols64 = zext i32 %p1 to i64
  %row = mul i64 %sy64, %cols64
  %source = add i64 %row, %sx64
  %source32 = trunc i64 %source to i32
  %short = icmp uge i64 %source, %len0
  br i1 %short, label %faulted, label %load
faulted:
  %faultedold = atomicrmw umin ptr addrspace(1) %fault, i32 %source32 monotonic, align 4
  br label %loaded
load:
  %inslot = getelementptr i32, ptr addrspace(1) %b0, i64 %source
  %bits = load i32, ptr addrspace(1) %inslot, align 4
  %exponent = and i32 %bits, 2139095040
  %nonfinite = icmp eq i32 %exponent, 2139095040
  br i1 %nonfinite, label %nffault, label %finite
nffault:
  %nffaultold = atomicrmw umin ptr addrspace(1) %fault, i32 %source32 monotonic, align 4
  br label %loaded
finite:
  br label %loaded
loaded:
  %bitsvalue = phi i32 [ 0, %entry ], [ 0, %faulted ], [ 0, %nffault ], [ %bits, %finite ]
  %validvalue = phi i32 [ 0, %entry ], [ 0, %faulted ], [ 0, %nffault ], [ 1, %finite ]
  %bitrow = mul i32 %ly, 9
  %bitindex = add i32 %bitrow, %lx
  %validrow = mul i32 %ly, 8
  %validindex = add i32 %validrow, %lx
  %bitslot = getelementptr [72 x i32], ptr addrspace(3) @tile_bits, i32 0, i32 %bitindex
  %validslot = getelementptr [64 x i32], ptr addrspace(3) @tile_valid, i32 0, i32 %validindex
  store i32 %bitsvalue, ptr addrspace(3) %bitslot, align 4
  store i32 %validvalue, ptr addrspace(3) %validslot, align 4
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %conv) ]
  %readvalidrow = mul i32 %lx, 8
  %readvalidindex = add i32 %readvalidrow, %ly
  %readbitrow = mul i32 %lx, 9
  %readbitindex = add i32 %readbitrow, %ly
  %readvalidslot = getelementptr [64 x i32], ptr addrspace(3) @tile_valid, i32 0, i32 %readvalidindex
  %readvalid = load i32, ptr addrspace(3) %readvalidslot, align 4
  %isvalid = icmp ne i32 %readvalid, 0
  br i1 %isvalid, label %emit, label %exit
emit:
  %readbitslot = getelementptr [72 x i32], ptr addrspace(3) @tile_bits, i32 0, i32 %readbitindex
  %outbits = load i32, ptr addrspace(3) %readbitslot, align 4
  %ox = add i32 %gy8, %lx
  %oy = add i32 %gx8, %ly
  %ox64 = zext i32 %ox to i64
  %oy64 = zext i32 %oy to i64
  %rows64 = zext i32 %p0 to i64
  %orow = mul i64 %oy64, %rows64
  %dest = add i64 %orow, %ox64
  %dest32 = trunc i64 %dest to i32
  %dshort = icmp uge i64 %dest, %len1
  br i1 %dshort, label %dfault, label %store
dfault:
  %dfaultold = atomicrmw umin ptr addrspace(1) %fault, i32 %dest32 monotonic, align 4
  br label %exit
store:
  %outslot = getelementptr i32, ptr addrspace(1) %b1, i64 %dest
  store i32 %outbits, ptr addrspace(1) %outslot, align 4
  br label %exit
exit:
  ret void
}
