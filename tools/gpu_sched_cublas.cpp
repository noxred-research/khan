// cuBLAS reference arm of the scheduled-matmul benchmark (tools/gpu_sched_bench.py).
//
// One process = one repetition: it reads the same row-major f32 operand files as the Khan arm,
// runs `warmup` untimed launches, times one region of `iterations` back-to-back
// "cublasSgemm + cudaStreamSynchronize" calls (a library dispatch, so its scope differs from the
// Khan production launch path, which also reads a private fault word; the harness records both
// scopes and never pools them) and writes the result matrix to `out=<path>` for the harness to
// validate. Default math mode, no TF32; library dispatch is the library's own heuristic.
//
//   g++ -O2 -std=c++17 -I/usr/local/cuda/include gpu_sched_cublas.cpp -L/usr/local/cuda/lib64 -lcublas -lcudart -o gpu_sched_cublas
// (host-only code: no device kernels, so no nvcc and no host-compiler version gate)
//   gpu_sched_cublas <batch> <m> <k> <n> <a.bin> <b.bin> <warmup> <iterations> out=<path>
#include <cublas_v2.h>
#include <cuda_runtime.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <vector>

#define CHECK(call)                                                              \
  do {                                                                           \
    cudaError_t status = (call);                                                 \
    if (status != cudaSuccess) {                                                 \
      fprintf(stderr, "%s:%d %s\n", __FILE__, __LINE__, cudaGetErrorString(status)); \
      exit(2);                                                                   \
    }                                                                            \
  } while (0)
#define CHECK_BLAS(call)                                                         \
  do {                                                                           \
    cublasStatus_t status = (call);                                              \
    if (status != CUBLAS_STATUS_SUCCESS) {                                       \
      fprintf(stderr, "%s:%d cublas status %d\n", __FILE__, __LINE__, (int)status); \
      exit(3);                                                                   \
    }                                                                            \
  } while (0)

static std::vector<float> read_floats(const char* path, size_t count) {
  FILE* file = fopen(path, "rb");
  if (!file) { perror(path); exit(4); }
  std::vector<float> values(count);
  if (fread(values.data(), sizeof(float), count, file) != count) { fprintf(stderr, "short read %s\n", path); exit(4); }
  fclose(file);
  return values;
}
static uint64_t now_ns() {
  timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

int main(int argc, char** argv) {
  if (argc < 10) { fprintf(stderr, "usage: batch m k n a.bin b.bin warmup iterations out=<path>\n"); return 1; }
  const long batch = atol(argv[1]), m = atol(argv[2]), k = atol(argv[3]), n = atol(argv[4]);
  const int warmup = atoi(argv[7]), iterations = atoi(argv[8]);
  const char* out = strncmp(argv[9], "out=", 4) == 0 ? argv[9] + 4 : nullptr;
  if (!out || iterations <= 0) return 1;
  const size_t a_count = (size_t)batch * m * k, b_count = (size_t)batch * k * n, c_count = (size_t)batch * m * n;
  std::vector<float> a = read_floats(argv[5], a_count), b = read_floats(argv[6], b_count);
  float *da, *db, *dc;
  CHECK(cudaMalloc(&da, a_count * 4));
  CHECK(cudaMalloc(&db, b_count * 4));
  CHECK(cudaMalloc(&dc, c_count * 4));
  CHECK(cudaMemcpy(da, a.data(), a_count * 4, cudaMemcpyHostToDevice));
  CHECK(cudaMemcpy(db, b.data(), b_count * 4, cudaMemcpyHostToDevice));
  CHECK(cudaMemset(dc, 0, c_count * 4));
  cublasHandle_t handle;
  CHECK_BLAS(cublasCreate(&handle));
  cudaStream_t stream;
  CHECK(cudaStreamCreate(&stream));
  CHECK_BLAS(cublasSetStream(handle, stream));
  const float one = 1.0f, zero = 0.0f;
  // Row-major C = A*B is column-major C^T = B^T * A^T: swap the operands.
  auto launch = [&]() {
    if (batch == 1)
      CHECK_BLAS(cublasSgemm(handle, CUBLAS_OP_N, CUBLAS_OP_N, (int)n, (int)m, (int)k, &one, db, (int)n, da, (int)k, &zero, dc, (int)n));
    else
      CHECK_BLAS(cublasSgemmStridedBatched(handle, CUBLAS_OP_N, CUBLAS_OP_N, (int)n, (int)m, (int)k, &one, db, (int)n, (long long)k * n, da, (int)k, (long long)m * k, &zero, dc, (int)n, (long long)m * n, (int)batch));
    CHECK(cudaStreamSynchronize(stream));
  };
  for (int i = 0; i < warmup; i++) launch();
  const uint64_t start = now_ns();
  for (int i = 0; i < iterations; i++) launch();
  const uint64_t elapsed = now_ns() - start;
  std::vector<float> c(c_count);
  CHECK(cudaMemcpy(c.data(), dc, c_count * 4, cudaMemcpyDeviceToHost));
  FILE* file = fopen(out, "wb");
  if (!file || fwrite(c.data(), 4, c_count, file) != c_count) return 5;
  fclose(file);
  int version = 0;
  cublasGetVersion(handle, &version);
  cudaDeviceProp props;
  CHECK(cudaGetDeviceProperties(&props, 0));
  printf("{\"schedule\":\"cublas-sgemm-default-math\",\"iterations\":%d,\"warmup\":%d,\"elapsedNs\":%llu,\"cublasVersion\":%d,\"device\":\"%s\"}\n",
         iterations, warmup, (unsigned long long)elapsed, version, props.name);
  cublasDestroy(handle);
  cudaStreamDestroy(stream);
  cudaFree(da); cudaFree(db); cudaFree(dc);
  return 0;
}
