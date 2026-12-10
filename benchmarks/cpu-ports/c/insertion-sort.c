/* Independently written C port of khan/insertion-sort.kh: unchecked array indexing. */
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
int main(void) {
    const int64_t n = 9000;
    int64_t *a = calloc((size_t)n, sizeof *a);
    if (!a) return 1;
    int64_t state = 12345;
    for (int64_t i = 0; i < n; ++i) {
        state = (state * 1103515245 + 12345) % 2147483648;
        a[i] = state % 100003;
    }
    for (int64_t i = 1; i < n; ++i) {
        int64_t key = a[i], j = i - 1;
        while (j >= 0 && a[j] > key) { a[j + 1] = a[j]; --j; }
        a[j + 1] = key;
    }
    int64_t sum = 0;
    for (int64_t i = 0; i < n; ++i) sum += (i + 1) * a[i];
    free(a);
    return printf("%" PRId64 "\n", sum) < 0 ? 1 : 0;
}
