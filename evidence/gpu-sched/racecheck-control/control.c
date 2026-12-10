// Racecheck/synccheck sensitivity control for the scheduled Khan tile-matmul kernels: launches a
// kernel image (original, or with every bar.sync deleted from its PTX) through the CUDA driver API.
// Usage: control image.cubin entry m k n gridx gridy block. A and B are filled with ones, so every
// correct output element equals K. Not part of the runtime.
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
  if (argc < 9) return 2;
  uint32_t m = atoi(argv[3]), k = atoi(argv[4]), n = atoi(argv[5]);
  unsigned gx = atoi(argv[6]), gy = atoi(argv[7]), block = atoi(argv[8]);
  CK(cuInit(0)); CUdevice dev; CK(cuDeviceGet(&dev, 0)); CUcontext ctx; CK(cuCtxCreate(&ctx, 0, dev));
  CUmodule mod; CK(cuModuleLoad(&mod, argv[1])); CUfunction fn; CK(cuModuleGetFunction(&fn, mod, argv[2]));
  uint32_t length = m * n;
  CUdeviceptr a = alloc_fill((size_t)m * k, 1.0f), b = alloc_fill((size_t)k * n, 1.0f), c = alloc_fill((size_t)m * n, 0.0f);
  uint32_t fault_init = 0xffffffffu; CUdeviceptr fault; cuMemAlloc(&fault, 4); cuMemcpyHtoD(fault, &fault_init, 4);
  uint64_t alen = (uint64_t)m * k, blen = (uint64_t)k * n, clen = (uint64_t)m * n;
  void *args[] = {&a, &alen, &b, &blen, &c, &clen, &m, &k, &n, &length, &fault};
  CK(cuLaunchKernel(fn, gx, gy, 1, block, 1, 1, 0, 0, args, 0)); CK(cuCtxSynchronize());
  float *out = malloc((size_t)m * n * 4); uint32_t f; CK(cuMemcpyDtoH(out, c, (size_t)m * n * 4)); CK(cuMemcpyDtoH(&f, fault, 4));
  int wrong = 0; for (size_t i = 0; i < (size_t)m * n; i++) if (out[i] != (float)k) wrong++;
  printf("%s: fault=0x%08x elements-not-equal-%u: %d of %u\n", argv[2], f, k, wrong, m * n);
  return 0;
}
