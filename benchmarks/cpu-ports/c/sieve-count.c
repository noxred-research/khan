/* Independently written C port of khan/sieve-count.kh: int64_t flag array, no bounds checks. */
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
static int64_t count(int64_t n) {
    int64_t *flags = calloc((size_t)n + 1, sizeof *flags);
    if (!flags) return -1;
    int64_t primes = 0;
    for (int64_t p = 2; p <= n; ++p) {
        if (flags[p] == 0) {
            ++primes;
            for (int64_t m = p * p; m <= n; m += p) flags[m] = 1;
        }
    }
    free(flags);
    return primes;
}
int main(void) {
    return printf("%" PRId64 "\n", count(2000000)) < 0 ? 1 : 0;
}
