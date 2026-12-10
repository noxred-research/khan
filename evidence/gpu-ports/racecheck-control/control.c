// Racecheck sensitivity control: launches one Khan-emitted barrier kernel image (original or
// with every bar.sync deleted from its PTX) through the CUDA driver API so compute-sanitizer
// can observe it. Not part of the Khan runtime; the kernels, sizes and argument ABI are Khan's.
#include <cuda.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define CK(x) do { CUresult r_ = (x); if (r_) { printf("CUDA error %d at %s\n", r_, #x); return 1; } } while (0)
static CUdeviceptr alloc_fill(size_t words, uint32_t value) {
  CUdeviceptr p = 0; uint32_t *h = malloc(words * 4 + 4);
  for (size_t i = 0; i < words; i++) h[i] = value;
  cuMemAlloc(&p, words * 4 + 4); cuMemcpyHtoD(p, h, words * 4 + 4); free(h); return p;
}
int main(int argc, char **argv) {
  if (argc < 4) return 2;
  const char *cubin = argv[1], *entry = argv[2], *kind = argv[3];
  CK(cuInit(0)); CUdevice dev; CK(cuDeviceGet(&dev, 0)); CUcontext ctx; CK(cuCtxCreate(&ctx, 0, dev));
  CUmodule mod; CK(cuModuleLoad(&mod, cubin)); CUfunction fn; CK(cuModuleGetFunction(&fn, mod, entry));
  CUdeviceptr fault = alloc_fill(1, 0xffffffffu);
  uint64_t n1000 = 1000, n16 = 16, n81 = 81; uint32_t len1000 = 1000, len81 = 81, rows = 9, cols = 9;
  CUdeviceptr in, out, tot; unsigned gx = 1, gy = 1; void *args[10];
  if (!strcmp(kind, "reduce")) {
    in = alloc_fill(1000, 1); out = alloc_fill(16, 0); gx = 16;
    args[0] = &in; args[1] = &n1000; args[2] = &out; args[3] = &n16; args[4] = &len1000; args[5] = &fault;
  } else if (!strcmp(kind, "scan")) {
    in = alloc_fill(1000, 1); out = alloc_fill(1000, 0); tot = alloc_fill(16, 0); gx = 16;
    args[0] = &in; args[1] = &n1000; args[2] = &out; args[3] = &n1000; args[4] = &tot; args[5] = &n16;
    args[6] = &len1000; args[7] = &fault;
  } else {
    in = alloc_fill(81, 0x3f800000u); out = alloc_fill(81, 0); gx = 2; gy = 2;
    args[0] = &in; args[1] = &n81; args[2] = &out; args[3] = &n81; args[4] = &rows; args[5] = &cols;
    args[6] = &len81; args[7] = &fault;
  }
  CK(cuLaunchKernel(fn, gx, gy, 1, 64, 1, 1, 0, 0, args, 0)); CK(cuCtxSynchronize());
  uint32_t f = 0, first = 0; CK(cuMemcpyDtoH(&f, fault, 4)); CK(cuMemcpyDtoH(&first, out, 4));
  printf("%s %s: fault=0x%08x out[0]=%u\n", kind, entry, f, first);
  return 0;
}
