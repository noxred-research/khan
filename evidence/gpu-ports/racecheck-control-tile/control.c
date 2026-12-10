// Racecheck sensitivity control for the Khan tile-matmul kernel: launches the kernel image
// (original, or with every bar.sync deleted from its PTX) through the CUDA driver API.
// Shape M=9 K=11 N=10, grid (2,2,1), block 64, A and B filled with ones. Not part of the runtime.
#include <cuda.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
static CUdeviceptr alloc_fill(size_t words, float value) {
  CUdeviceptr p = 0; float *h = malloc(words * 4);
  for (size_t i = 0; i < words; i++) h[i] = value;
  cuMemAlloc(&p, words * 4); cuMemcpyHtoD(p, h, words * 4); free(h); return p;
}
#define CK(x) do { CUresult r_ = (x); if (r_) { printf("CUDA error %d at %s\n", r_, #x); return 1; } } while (0)
int main(int argc, char **argv) {
  if (argc < 3) return 2;
  CK(cuInit(0)); CUdevice dev; CK(cuDeviceGet(&dev, 0)); CUcontext ctx; CK(cuCtxCreate(&ctx, 0, dev));
  CUmodule mod; CK(cuModuleLoad(&mod, argv[1])); CUfunction fn; CK(cuModuleGetFunction(&fn, mod, argv[2]));
  uint32_t m = 9, k = 11, n = 10, length = m * n;
  CUdeviceptr a = alloc_fill(m * k, 1.0f), b = alloc_fill(k * n, 1.0f), c = alloc_fill(m * n, 0.0f);
  uint32_t fault_init = 0xffffffffu; CUdeviceptr fault; cuMemAlloc(&fault, 4); cuMemcpyHtoD(fault, &fault_init, 4);
  uint64_t alen = m * k, blen = k * n, clen = m * n;
  void *args[] = {&a, &alen, &b, &blen, &c, &clen, &m, &k, &n, &length, &fault};
  CK(cuLaunchKernel(fn, 2, 2, 1, 64, 1, 1, 0, 0, args, 0)); CK(cuCtxSynchronize());
  float out[90]; uint32_t f; CK(cuMemcpyDtoH(out, c, sizeof out)); CK(cuMemcpyDtoH(&f, fault, 4));
  int wrong = 0; for (int i = 0; i < 90; i++) if (out[i] != 11.0f) wrong++;
  printf("%s: fault=0x%08x elements-not-equal-11: %d of 90\n", argv[2], f, wrong);
  return 0;
}
