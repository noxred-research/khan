/* Independently written C port of khan/collatz-sum.kh. */
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
static int64_t steps(int64_t start) {
    int64_t count = 0, v = start;
    while (v != 1) {
        if (v % 2 == 0) v /= 2; else v = v * 3 + 1;
        ++count;
    }
    return count;
}
int main(void) {
    int64_t sum = 0;
    for (int64_t i = 1; i <= 600000; ++i) sum += steps(i);
    return printf("%" PRId64 "\n", sum) < 0 ? 1 : 0;
}
