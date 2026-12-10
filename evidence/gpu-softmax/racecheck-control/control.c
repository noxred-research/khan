// Racecheck/synccheck sensitivity control for the native softmax kernel: launches the kernel image
// (original, or with every bar.sync deleted from its PTX) through the CUDA driver API.
// Usage: control image.cubin entry rows cols. Input is all ones, so every output is 1/cols.
#include <cuda.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#define CK(x) do { CUresult r_ = (x); if (r_) { printf("CUDA error %d at %s\n", r_, #x); return 1; } } while (0)
int main(int argc, char **argv) {
  if (argc < 5) return 2;
  uint32_t rows = atoi(argv[3]), cols = atoi(argv[4]); size_t n = (size_t)rows * cols;
  CK(cuInit(0)); CUdevice dev; CK(cuDeviceGet(&dev, 0)); CUcontext ctx; CK(cuCtxCreate(&ctx, 0, dev));
  CUmodule mod; CK(cuModuleLoad(&mod, argv[1])); CUfunction fn; CK(cuModuleGetFunction(&fn, mod, argv[2]));
  float *h = malloc(n * 4); for (size_t i = 0; i < n; i++) h[i] = (float)(i % cols % 7) * 0.5f;
  CUdeviceptr x, y, fault; CK(cuMemAlloc(&x, n * 4)); CK(cuMemAlloc(&y, n * 4)); CK(cuMemAlloc(&fault, 4));
  CK(cuMemcpyHtoD(x, h, n * 4)); uint32_t f0 = 0xffffffffu; CK(cuMemcpyHtoD(fault, &f0, 4));
  uint64_t len = n; uint32_t length = n; void *args[] = {&x, &len, &y, &len, &rows, &cols, &length, &fault};
  CK(cuLaunchKernel(fn, rows, 1, 1, 256, 1, 1, 0, 0, args, 0)); CK(cuCtxSynchronize());
  float *out = malloc(n * 4); uint32_t f; CK(cuMemcpyDtoH(out, y, n * 4)); CK(cuMemcpyDtoH(&f, fault, 4));
  // Reference row-sum check: each row of outputs must sum to 1 within 1e-4.
  int wrong = 0; for (uint32_t r = 0; r < rows; r++) { double s = 0; for (uint32_t c = 0; c < cols; c++) s += out[(size_t)r * cols + c]; if (fabs(s - 1.0) > 1e-4) wrong++; }
  printf("%s: fault=0x%08x rows-not-summing-to-one: %d of %u\n", argv[2], f, wrong, rows);
  return 0;
}
