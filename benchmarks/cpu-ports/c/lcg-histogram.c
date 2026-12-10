/* Independently written C port of khan/lcg-histogram.kh. */
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
int main(void) {
    int64_t *buckets = calloc(4096, sizeof *buckets);
    if (!buckets) return 1;
    int64_t state = 12345;
    for (int64_t i = 0; i < 8000000; ++i) {
        state = (state * 1103515245 + 12345) % 2147483648;
        buckets[state / 65536 % 4096] += 1;
    }
    int64_t sum = 0;
    for (int64_t i = 0; i < 4096; ++i) sum += (i + 1) * buckets[i];
    free(buckets);
    return printf("%" PRId64 "\n", sum) < 0 ? 1 : 0;
}
