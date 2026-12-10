// Independent hipcc (ROCm clang) stand-in for the sealed Khan `increment` kernel contract:
// storage pointer, storage length, logical length, fault pointer, 64-lane workgroups.
// It uses only clang builtins, so no HIP runtime headers are needed (`hipcc -nogpuinc
// -nohipwrapperinc`). Compile-time switches select deliberate contract violations:
//   -DWG=<n>   workgroup size (default 64)
//   -DHIDDEN   read the implicit argument block, which makes the compiler emit hidden arguments
//   -DLDS      use 512 bytes of static workgroup (LDS) memory
//   -DSECOND   emit a second kernel in the same module
//   -DARGSWAP  take the logical length before the storage length (changes the layout)
// -DENTRY=<symbol> names the kernel.
typedef unsigned int u32;
typedef unsigned long long u64;
#define GLOBAL __attribute__((address_space(1)))
#ifndef WG
#define WG 64
#endif
#define KERNEL \
  extern "C" __attribute__((global)) __attribute__((amdgpu_flat_work_group_size(WG, WG)))

#ifdef ARGSWAP
KERNEL void ENTRY(GLOBAL u32* y, u32 length, u64 len0, GLOBAL u32* fault) {
#else
KERNEL void ENTRY(GLOBAL u32* y, u64 len0, u32 length, GLOBAL u32* fault) {
#endif
  u64 lane = (u64)__builtin_amdgcn_workgroup_id_x() * WG + __builtin_amdgcn_workitem_id_x();
  if (lane >= length) return;
  if (lane >= len0) {
    __hip_atomic_fetch_min(fault, (u32)lane, __ATOMIC_RELAXED, __HIP_MEMORY_SCOPE_AGENT);
    return;
  }
  u32 value = y[lane];
#ifdef HIDDEN
  value += *(const GLOBAL u32*)__builtin_amdgcn_implicitarg_ptr();
#endif
#ifdef LDS
  __attribute__((shared)) u32 tile[128];
  tile[__builtin_amdgcn_workitem_id_x() & 127] = value;
  __builtin_amdgcn_s_barrier();
  value = tile[(__builtin_amdgcn_workitem_id_x() + 1) & 127];
#endif
  y[lane] = value + 1u;
}

#ifdef SECOND
KERNEL void khan_second_kernel(GLOBAL u32* y) { y[__builtin_amdgcn_workitem_id_x()] = 0u; }
#endif
