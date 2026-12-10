// Barrier-deletion sensitivity control for the Proposed structured-workgroup-0 kernels.
// Launches one Khan-emitted native image (the original, or the same PTX with every bar.sync
// deleted) through the CUDA driver API so compute-sanitizer can observe it. It is not part of
// the Khan runtime; the kernels, sizes and argument ABI are Khan's:
//   (ptr, len64) per binding, then i32 scalars, then i32 logical length, then the fault pointer.
// Input binding words are x[i] = i * 2654435761 + 1; the last binding is the output, filled with
// 0xDEADBEEF. The harness prints the fault word and the FNV-1a hash of the first `length`
// output words so the original and mutant outputs can be compared with the CPU oracle.
#include <cuda.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#define CK(x) do { CUresult r_ = (x); if (r_) { printf("CUDA error %d at %s\n", r_, #x); return 1; } } while (0)
int main(int argc, char **argv) {
  if (argc < 7) { fprintf(stderr, "usage: control cubin entry wg length nbind nscalar [scalar...]\n"); return 2; }
  const char *cubin = argv[1], *entry = argv[2];
  unsigned wg = (unsigned)atoi(argv[3]), length = (unsigned)atoi(argv[4]);
  int nbind = atoi(argv[5]), nscalar = atoi(argv[6]);
  CK(cuInit(0)); CUdevice dev; CK(cuDeviceGet(&dev, 0)); CUcontext ctx; CK(cuCtxCreate(&ctx, 0, dev));
  CUmodule mod; CK(cuModuleLoad(&mod, cubin)); CUfunction fn; CK(cuModuleGetFunction(&fn, mod, entry));
  size_t words = length ? length : 1;
  CUdeviceptr bind[4]; uint64_t extent[4];
  for (int b = 0; b < nbind; b++) {
    uint32_t *h = malloc(words * 4);
    for (size_t i = 0; i < words; i++) h[i] = (b == nbind - 1) ? 0xDEADBEEFu : (uint32_t)(i * 2654435761u + 1u);
    CK(cuMemAlloc(&bind[b], words * 4)); CK(cuMemcpyHtoD(bind[b], h, words * 4)); free(h);
    extent[b] = words;
  }
  CUdeviceptr fault; uint32_t none = 0xffffffffu; CK(cuMemAlloc(&fault, 4)); CK(cuMemcpyHtoD(fault, &none, 4));
  void *args[32]; int n = 0; uint32_t scalar[8], len32 = length;
  for (int b = 0; b < nbind; b++) { args[n++] = &bind[b]; args[n++] = &extent[b]; }
  for (int s = 0; s < nscalar; s++) { scalar[s] = (uint32_t)strtoul(argv[7 + s], 0, 10); args[n++] = &scalar[s]; }
  args[n++] = &len32; args[n++] = &fault;
  unsigned groups = (length + wg - 1) / wg;
  if (groups) { CK(cuLaunchKernel(fn, groups, 1, 1, wg, 1, 1, 0, 0, args, 0)); CK(cuCtxSynchronize()); }
  uint32_t f = 0; CK(cuMemcpyDtoH(&f, fault, 4));
  uint32_t *out = malloc(words * 4); CK(cuMemcpyDtoH(out, bind[nbind - 1], words * 4));
  uint64_t h = 1469598103934665603ull;
  for (size_t i = 0; i < length; i++) for (int k = 0; k < 4; k++) { h ^= (out[i] >> (8 * k)) & 0xff; h *= 1099511628211ull; }
  printf("%s wg=%u length=%u fault=0x%08x outhash=%016llx out0=%u\n", entry, wg, length, f, (unsigned long long)h, length ? out[0] : 0);
  return 0;
}
