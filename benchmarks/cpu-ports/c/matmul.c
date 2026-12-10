/* Independently written C port of khan/matmul.kh: unchecked flat row-major arrays. */
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#define N 256
int main(void) {
    int64_t *a = calloc(N * N, sizeof *a), *b = calloc(N * N, sizeof *b), *c = calloc(N * N, sizeof *c);
    if (!a || !b || !c) return 1;
    for (int64_t k = 0; k < N * N; ++k) {
        int64_t i = k / N, j = k % N;
        a[k] = (i * 31 + j * 17) % 101;
        b[k] = (i * 13 + j * 7) % 103;
    }
    for (int64_t i = 0; i < N; ++i)
        for (int64_t j = 0; j < N; ++j) {
            int64_t s = 0;
            for (int64_t k = 0; k < N; ++k) s += a[i * N + k] * b[k * N + j];
            c[i * N + j] = s;
        }
    int64_t total = 0, trace = 0;
    for (int64_t k = 0; k < N * N; ++k) total += c[k];
    for (int64_t k = 0; k < N; ++k) trace += c[k * N + k];
    free(a); free(b); free(c);
    return printf("%" PRId64 "\n%" PRId64 "\n", total, trace) < 0 ? 1 : 0;
}
